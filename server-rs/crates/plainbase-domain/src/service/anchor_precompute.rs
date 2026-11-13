//! Port of `server/src/main/kotlin/com/plainbase/domain/service/AnchorPrecompute.kt`.

use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use indexmap::{IndexMap, IndexSet};

use super::rebuild_scheduler::panic_message;
use super::support::source_chain;
use crate::content::{ContentRead, ContentStore};
use crate::discussion::{
    DiscussionAssembly, DiscussionId, DiscussionPersistenceFailure, DiscussionRead, DiscussionRow,
    DiscussionRows, DiscussionStore, EntryName, PageAttachment, PageBytes, Reanchor, RowReadError,
    UnreadableReason, effective_anchor,
};
use crate::page::{IndexedPage, PageIndex};
use crate::root::{RootAvailability, RootName, RootedPageId, RootedPath};
use crate::service::{
    AbsenceClassifier, Alarm, AlarmAction, DiscussionFullReads, DiscussionReadFailed,
    DiscussionSyncState, DiscussionSyncStateError, RootStoreError, RootUnavailable,
};

/// Told about each page a targeted reindex published. The page is the snapshot's own `Arc`, so a listener that queues
/// it copies nothing.
/// It runs under the index builder's monitor, so it must not call back into a serialized `IndexBuilder` entry.
pub trait PageReindexListener: Send + Sync {
    fn reindexed(&self, root: &RootName, page: &Arc<IndexedPage>);
}

/// The content store of a root. Kotlin's composition root refuses a root without one (`requireNotNull`), and the
/// precompute retries that refusal like any other failure; it is the `Err` here.
pub type RootContents = Box<
    dyn Fn(&RootName) -> Result<Arc<dyn ContentStore>, Box<dyn Error + Send + Sync>> + Send + Sync,
>;

/// The published page index. Called without the precompute's state lock so the provider can reenter it.
pub type CurrentIndex = Box<dyn Fn() -> Arc<PageIndex> + Send + Sync>;

/// What [`AnchorPrecompute::new`] wires together. Kotlin's constructor parameters become fields here, because that many
/// positional parameters fail the `too_many_arguments` lint.
pub struct AnchorPrecomputePorts {
    pub rows: Arc<dyn DiscussionRows>,
    pub discussions: Arc<dyn DiscussionStore>,
    pub contents: RootContents,
    pub full_reads: Arc<DiscussionFullReads>,
    pub absence: Arc<AbsenceClassifier>,
    pub sync: Arc<DiscussionSyncState>,
    pub availability: Arc<RootAvailability>,
    pub current: CurrentIndex,
    pub alarm: Arc<dyn Alarm>,
}

/// Precomputes every missing quote match after an index publication, with page reindexes taking priority. Page
/// processing stays synchronous and measures about 5.7 seconds for 200 discussions on an 8 MiB page. A page remains the
/// work unit so its freshness checks can bracket each bounded row batch.
pub struct AnchorPrecompute {
    ports: AnchorPrecomputePorts,
    /// The handle each alarm action holds, so a pending action does not keep the precompute alive.
    this: Weak<AnchorPrecompute>,
    state: Mutex<State>,
}

impl std::fmt::Debug for AnchorPrecomputePorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnchorPrecomputePorts")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for AnchorPrecompute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnchorPrecompute").finish_non_exhaustive()
    }
}

/// Everything Kotlin guards with `synchronized(lock)`.
struct State {
    // hazard 3: Kotlin's `LinkedHashMap` (AnchorPrecompute.kt:48). `take_targeted_locked` takes the first eligible entry,
    // so the order is observable; removals use `shift_remove` and `retain`, which keep it.
    targeted: IndexMap<RootedPageId, Arc<IndexedPage>>,
    // hazard 3: Kotlin's `mutableMapOf` is a LinkedHashMap (:49), and `take_ready_retry_locked` takes the first ready
    // entry; kept the same way.
    retries: IndexMap<RootedPageId, Retry>,
    full_pass: Option<FullPass>,
    full_pass_generation: u64,
    retry_token: i64,
    wake_token: i64,
    wake_delay: Option<i64>,
    running: bool,
    closed: bool,
}

/// Kotlin's `Triple<IndexedPage, Int, Long>` in `retries`: the page, its failure count and its alarm token.
struct Retry {
    page: Arc<IndexedPage>,
    failures: i32,
    token: i64,
}

/// Kotlin's lazy `snapshot.sections.flatMap { it.pages }` iterator: the snapshot and the next position in its `pages()`,
/// which is the same flattening.
struct FullPass {
    snapshot: Arc<PageIndex>,
    next: usize,
}

impl FullPass {
    fn has_next(&self) -> bool {
        self.next < self.snapshot.pages().len()
    }
}

/// Kotlin's `Pair<PageIndex, IndexedPage>` from `currentPage`.
type LivePage = (Arc<PageIndex>, Arc<IndexedPage>);

/// Kotlin's `Triple<RootedPageId, IndexedPage, Int>`: one page to precompute and its earlier failures.
struct Work {
    key: RootedPageId,
    page: Arc<IndexedPage>,
    failures: i32,
}

/// What one precompute run can fail with, split as Kotlin's catch arms route it (AnchorPrecompute.kt:150-159).
#[derive(Debug, thiserror::Error)]
enum PrecomputeFailure {
    /// `catch (RootUnavailable)`: the root is marked unavailable and its queued pages dropped.
    #[error(transparent)]
    Unavailable(RootUnavailable),
    /// `catch (DiscussionPersistenceFailure)`: the root enters unsynced with the failure's text.
    #[error(transparent)]
    Persistence(#[from] DiscussionPersistenceFailure),
    /// `catch (Exception)`, as `Other`: a retry with backoff.
    #[error(transparent)]
    ReadFailed(#[from] DiscussionReadFailed),
    /// `catch (Exception)`: a retry with backoff. A caught panic lands here too, standing for a Kotlin RuntimeException.
    #[error(transparent)]
    Other(#[from] Box<dyn Error + Send + Sync>),
}

impl From<RootStoreError> for PrecomputeFailure {
    fn from(failure: RootStoreError) -> Self {
        match failure {
            RootStoreError::Unavailable(unavailable) => Self::Unavailable(unavailable),
            // An IOException, and the id map's failure from `absence.read`: Kotlin's `catch (Exception)`.
            other => Self::Other(Box::new(other)),
        }
    }
}

impl From<RowReadError> for PrecomputeFailure {
    fn from(failure: RowReadError) -> Self {
        match failure {
            RowReadError::Persistence(failure) => Self::Persistence(failure),
            // A stored value that no longer parses is Kotlin's IllegalArgumentException, outside the SQL wrappers.
            decode @ RowReadError::Decode(_) => Self::Other(Box::new(decode)),
        }
    }
}

impl From<DiscussionSyncStateError> for PrecomputeFailure {
    // Kotlin's IllegalArgumentException for a root outside the scope. A run starts only for a scope root, so this is
    // never reached.
    fn from(refused: DiscussionSyncStateError) -> Self {
        Self::Other(Box::new(refused))
    }
}

impl From<crate::discussion::PageAttachmentError> for PrecomputeFailure {
    fn from(failure: crate::discussion::PageAttachmentError) -> Self {
        match failure {
            crate::discussion::PageAttachmentError::Read(failure) => failure.into(),
            crate::discussion::PageAttachmentError::InvalidLimit(failure) => {
                Self::Other(Box::new(failure))
            }
        }
    }
}

const PAGE_BATCH_SIZE: i32 = 200;
// Keeps each batch inside the limits `PageAttachment::rows` accepts.
const _: () = assert!(1 <= PAGE_BATCH_SIZE && PAGE_BATCH_SIZE <= 200);
const RETRY_BASE_MILLIS: i64 = 1_000;
const RETRY_CAP_MILLIS: i64 = 300_000;
const READY_RETRY_TOKEN: i64 = 0;

impl AnchorPrecompute {
    pub fn new(ports: AnchorPrecomputePorts) -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            ports,
            this: Weak::clone(this),
            state: Mutex::new(State {
                targeted: IndexMap::new(),
                retries: IndexMap::new(),
                full_pass: None,
                full_pass_generation: 0,
                retry_token: 0,
                wake_token: 0,
                wake_delay: None,
                running: false,
                closed: false,
            }),
        })
    }

    pub fn published(&self, snapshot: &Arc<PageIndex>, retired: &IndexSet<RootedPageId>) {
        // hazard 12: Kotlin `synchronized(lock)` (AnchorPrecompute.kt:58); see `lock`.
        let mut state = self.lock();
        self.drop_unavailable_locked(&mut state);
        for key in retired {
            state.targeted.shift_remove(key);
            state.retries.shift_remove(key);
        }
        state.full_pass_generation = state.full_pass_generation.wrapping_add(1);
        state.full_pass = Some(FullPass {
            snapshot: Arc::clone(snapshot),
            next: 0,
        });
        self.arm_locked(&mut state, 0);
    }

    pub fn reindexed(&self, root: &RootName, page: &Arc<IndexedPage>) {
        // hazard 12: Kotlin `synchronized(lock)` (AnchorPrecompute.kt:70).
        let mut state = self.lock();
        self.drop_unavailable_locked(&mut state);
        if state.closed || !self.accepts(root) {
            return;
        }
        let key = RootedPageId {
            root: root.clone(),
            id: page.id,
        };
        state.retries.shift_remove(&key);
        state.targeted.insert(key, Arc::clone(page));
        self.arm_locked(&mut state, 0);
    }

    pub fn root_synced(&self, root: &RootName) {
        let mut state = self.lock();
        self.drop_unavailable_locked(&mut state);
        if state.closed || !self.accepts(root) {
            return;
        }
        state.targeted.retain(|key, _| key.root != *root);
        state.retries.retain(|key, _| key.root != *root);
        state.full_pass_generation = state.full_pass_generation.wrapping_add(1);
        let generation = state.full_pass_generation;
        drop(state);
        let snapshot = (self.ports.current)();
        let mut state = self.lock();
        // A publication or another sync signal during the read owns the newer full pass. Acceptance is not
        // re-checked: a root lost during the read would otherwise cancel the pass an overlapping sync handed over.
        if state.closed || state.full_pass_generation != generation {
            return;
        }
        state.full_pass = Some(FullPass { snapshot, next: 0 });
        self.arm_locked(&mut state, 0);
    }

    // hazard 11: Kotlin's `close` throws whatever the alarm's `close` throws, after the state is cleared.
    pub fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        {
            // hazard 12: Kotlin `synchronized(lock)` (AnchorPrecompute.kt:92).
            let mut state = self.lock();
            state.closed = true;
            state.targeted.clear();
            state.retries.clear();
            state.full_pass = None;
            state.wake_delay = None;
            // hazard 14: Kotlin `Long` increment wraps.
            state.wake_token = state.wake_token.wrapping_add(1);
        }
        // hazard 13: Kotlin's `(alarm as? AutoCloseable)?.close()` is a type test; `Alarm::close` defaults to doing
        // nothing. It runs after the lock is released, as in Kotlin: an owned alarm thread's close waits for a running
        // action, which may be waiting for the lock.
        self.ports.alarm.close()
    }

    /// `reindexed` and `root_synced` take work only for a scope root that is available.
    // Safe under State: scope roots are immutable and availability loads an ArcSwap snapshot; neither calls back.
    fn accepts(&self, root: &RootName) -> bool {
        self.ports.sync.scope_roots().contains(root)
            && self.ports.availability.current().is_available(root)
    }

    fn arm_locked(&self, state: &mut State, delay: i64) {
        if state.closed || state.running || !self.has_immediate_work_locked(state) {
            return;
        }
        let safe_delay = delay.max(0);
        if state
            .wake_delay
            .is_some_and(|scheduled| scheduled <= safe_delay)
        {
            return;
        }
        // hazard 14: Kotlin `Long` increment wraps.
        state.wake_token = state.wake_token.wrapping_add(1);
        let token = state.wake_token;
        state.wake_delay = Some(safe_delay);
        let this = Weak::clone(&self.this);
        let action: AlarmAction = Box::new(move || {
            if let Some(this) = this.upgrade() {
                this.run_next(token);
            }
        });
        // hazard 11: Kotlin's `catch (Exception)` (:116) clears the wake slot and logs (:118), so a later signal can arm
        // again. A panicking alarm takes the same arm (`schedule_on`), since a stuck `wake_delay` would stop every arm.
        if let Err(failure) = schedule_on(&*self.ports.alarm, safe_delay, action) {
            if state.wake_token == token {
                state.wake_delay = None;
            }
            tracing::error!(error = %source_chain(&*failure), "could not schedule anchor pre-compute work");
        }
    }

    fn has_immediate_work_locked(&self, state: &State) -> bool {
        state
            .targeted
            .keys()
            .any(|key| self.can_precompute(&key.root))
            || state.retries.iter().any(|(key, retry)| {
                retry.token == READY_RETRY_TOKEN && self.can_precompute(&key.root)
            })
            || state.full_pass.as_ref().is_some_and(FullPass::has_next)
    }

    fn run_next(&self, token: i64) {
        let work = {
            // hazard 12: Kotlin `synchronized(lock)` (AnchorPrecompute.kt:128). The guard is dropped before the page
            // work: `reindexed` is called from inside it (:143) and locks again.
            let mut state = self.lock();
            if state.closed || token != state.wake_token {
                return;
            }
            state.wake_delay = None;
            let Some(next) = self.take_next_locked(&mut state) else {
                return;
            };
            state.running = true;
            next
        };
        // hazard 11: the try (AnchorPrecompute.kt:136-146) runs under `catch_unwind`, because `running` is a liveness
        // flag: a panic stands for a Kotlin RuntimeException, which `catch (Exception)` (:158) retries.
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| self.precompute(&work)))
            .unwrap_or_else(|payload| Err(PrecomputeFailure::Other(panic_message(payload))));
        // hazard 11: Kotlin's `finally` (:160) also runs after a catch arm throws, so the arms run under `catch_unwind`;
        // a panic from one (the sync state's callback) is resumed after the reset, as Kotlin's exception leaves after its
        // `finally`.
        let arms = panic::catch_unwind(AssertUnwindSafe(|| match outcome {
            Ok(()) => {}
            // hazard 11: `catch (RootUnavailable)` (:150).
            Err(PrecomputeFailure::Unavailable(failure)) => {
                self.ports
                    .availability
                    .mark_unavailable(&work.key.root, failure.reason);
                // hazard 12: Kotlin `synchronized(lock)` (:152).
                let mut state = self.lock();
                state.targeted.retain(|key, _| key.root != work.key.root);
                state.retries.retain(|key, _| key.root != work.key.root);
            }
            // hazard 11: `catch (DiscussionPersistenceFailure)` (:156). Kotlin stores `failure.message`, which is always
            // "discussion persistence failed", so its fallback text is unreachable; this stores the same `to_string()`.
            Err(PrecomputeFailure::Persistence(failure)) => {
                // The run started for a scope root, so `enter` cannot refuse it.
                if let Err(refused) = self.ports.sync.enter(&work.key.root, &failure.to_string()) {
                    panic!("{refused}");
                }
            }
            // hazard 11: `catch (Exception)` (:158).
            Err(failure @ (PrecomputeFailure::ReadFailed(_) | PrecomputeFailure::Other(_))) => {
                self.retry(work, &failure);
            }
        }));
        {
            // hazard 12: Kotlin `synchronized(lock)` in the `finally` (:161).
            let mut state = self.lock();
            state.running = false;
            // Rust threads cannot be interrupted, so re-arm unless the scheduler is closed.
            self.arm_locked(&mut state, 0);
        }
        if let Err(payload) = arms {
            panic::resume_unwind(payload);
        }
    }

    /// The try body of Kotlin's `runNext` (AnchorPrecompute.kt:137-146).
    fn precompute(&self, work: &Work) -> Result<(), PrecomputeFailure> {
        let root = &work.key.root;
        if !self.can_precompute(root) {
            return Ok(());
        }
        let Some(latest) = (self.ports.current)().page_at(&work.key).cloned() else {
            return Ok(());
        };
        if latest.content_hash != work.page.content_hash || latest.path != work.page.path {
            self.reindexed(root, &latest);
            return Ok(());
        }
        self.precompute_page(root, &latest)
    }

    fn take_next_locked(&self, state: &mut State) -> Option<Work> {
        self.drop_unavailable_locked(state);
        self.take_targeted_locked(state)
            .or_else(|| self.take_ready_retry_locked(state))
            .or_else(|| self.take_full_pass_page_locked(state))
    }

    fn drop_unavailable_locked(&self, state: &mut State) {
        // This concrete availability read only loads an ArcSwap snapshot and never calls back.
        let roots = self.ports.availability.current();
        state
            .targeted
            .retain(|key, _| roots.is_available(&key.root));
        state.retries.retain(|key, _| roots.is_available(&key.root));
    }

    fn take_targeted_locked(&self, state: &mut State) -> Option<Work> {
        let index = state
            .targeted
            .keys()
            .position(|key| self.can_precompute(&key.root))?;
        let (key, page) = state.targeted.shift_remove_index(index)?;
        Some(Work {
            key,
            page,
            failures: 0,
        })
    }

    fn take_ready_retry_locked(&self, state: &mut State) -> Option<Work> {
        let index = state.retries.iter().position(|(key, retry)| {
            retry.token == READY_RETRY_TOKEN && self.can_precompute(&key.root)
        })?;
        let (key, retry) = state.retries.shift_remove_index(index)?;
        Some(Work {
            key,
            page: retry.page,
            failures: retry.failures,
        })
    }

    fn take_full_pass_page_locked(&self, state: &mut State) -> Option<Work> {
        let State {
            full_pass,
            targeted,
            retries,
            ..
        } = state;
        if let Some(pass) = full_pass.as_mut() {
            while pass.has_next() {
                let page = Arc::clone(&pass.snapshot.pages()[pass.next]);
                pass.next += 1;
                if let Some(work) = self.full_pass_work(targeted, retries, page) {
                    return Some(work);
                }
            }
        }
        *full_pass = None;
        None
    }

    fn full_pass_work(
        &self,
        targeted: &IndexMap<RootedPageId, Arc<IndexedPage>>,
        retries: &IndexMap<RootedPageId, Retry>,
        page: Arc<IndexedPage>,
    ) -> Option<Work> {
        let key = page.rooted();
        if targeted.contains_key(&key)
            || retries.contains_key(&key)
            || !self.ports.sync.scope_roots().contains(&key.root)
        {
            return None;
        }
        if !self.can_precompute(&key.root) {
            return None;
        }
        Some(Work {
            key,
            page,
            failures: 0,
        })
    }

    fn can_precompute(&self, root: &RootName) -> bool {
        // Safe under State: scope roots are immutable, availability is an ArcSwap read, and sync releases its
        // per-root mutex before invoking callbacks, so no reverse lock path exists.
        // The scope test comes first, so `is_unsynced` is only asked about a root it accepts.
        self.ports.sync.scope_roots().contains(root)
            && self.ports.availability.current().is_available(root)
            && self.ports.sync.is_unsynced(root) == Ok(false)
    }

    fn precompute_page(
        &self,
        root: &RootName,
        page: &Arc<IndexedPage>,
    ) -> Result<(), PrecomputeFailure> {
        let content = (self.ports.contents)(root)?;
        let mut page_bytes: Option<PageBytes> = None;
        let mut after: Option<DiscussionId> = None;
        loop {
            let Some((snapshot, live_page)) = self.current_page(root, page)? else {
                return Ok(());
            };
            let batch = PageAttachment::rows(
                &*self.ports.rows,
                root,
                &live_page,
                &snapshot,
                after.as_ref(),
                PAGE_BATCH_SIZE,
            )?;
            let missing = self.missing_matches(root, page, &batch.rows)?;
            if !missing.is_empty() {
                let bytes = match page_bytes.take() {
                    Some(bytes) => bytes,
                    None => match self.read_page_bytes(&*content, root, &live_page)? {
                        Some(bytes) => bytes,
                        None => return Ok(()),
                    },
                };
                self.precompute_rows(root, &live_page, &batch.rows, &missing, &bytes)?;
                page_bytes = Some(bytes);
            }
            match batch.next {
                Some(next) => after = Some(next),
                None => return Ok(()),
            }
        }
    }

    /// The current snapshot and the page in it, while the page is unchanged and its root synced.
    fn current_page(
        &self,
        root: &RootName,
        page: &IndexedPage,
    ) -> Result<Option<LivePage>, PrecomputeFailure> {
        if self.ports.sync.is_unsynced(root)? {
            return Ok(None);
        }
        let snapshot = (self.ports.current)();
        let Some(latest) = snapshot
            .page_at(&RootedPageId {
                root: root.clone(),
                id: page.id,
            })
            .cloned()
        else {
            return Ok(None);
        };
        if latest.content_hash != page.content_hash || latest.path != page.path {
            return Ok(None);
        }
        Ok(Some((snapshot, latest)))
    }

    fn missing_matches<'a>(
        &self,
        root: &RootName,
        page: &IndexedPage,
        batch: &'a [DiscussionRow],
    ) -> Result<Vec<&'a DiscussionRow>, PrecomputeFailure> {
        let mut missing = Vec::new();
        for row in batch {
            if row.anchor_kind.as_deref() == Some("quote")
                && row.state == "ok"
                && !self.has_current_match(
                    root,
                    &row.id,
                    row.anchor_hash.as_deref(),
                    &page.content_hash,
                )?
            {
                missing.push(row);
            }
        }
        Ok(missing)
    }

    fn read_page_bytes(
        &self,
        content: &dyn ContentStore,
        root: &RootName,
        page: &IndexedPage,
    ) -> Result<Option<PageBytes>, PrecomputeFailure> {
        let target = RootedPath {
            root: root.clone(),
            path: page.path.clone(),
        };
        let raw = match self.ports.absence.read(content, &target)? {
            ContentRead::Bytes(bytes) => bytes,
            ContentRead::ConfirmedAbsent | ContentRead::AbsenceUnknown | ContentRead::RootDown => {
                return Ok(None);
            }
        };
        let bytes = PageBytes::of(raw, page.headings.clone());
        Ok((bytes.hash() == page.content_hash).then_some(bytes))
    }

    fn precompute_rows(
        &self,
        root: &RootName,
        page: &IndexedPage,
        rows_for_page: &[DiscussionRow],
        missing: &[&DiscussionRow],
        bytes: &PageBytes,
    ) -> Result<(), PrecomputeFailure> {
        for row in rows_for_page {
            if self.ports.sync.is_unsynced(root)? {
                return Ok(());
            }
            if missing.contains(&row) {
                self.precompute_row(root, page, row, bytes)?;
            }
        }
        Ok(())
    }

    fn precompute_row(
        &self,
        root: &RootName,
        page: &IndexedPage,
        row: &DiscussionRow,
        bytes: &PageBytes,
    ) -> Result<(), PrecomputeFailure> {
        let assembled = self.ports.full_reads.with_narrowed(|| {
            // hazard 3: Kotlin's `setOf(EntryName.Marker)` (AnchorPrecompute.kt:269); one element, so no order to keep.
            let only = IndexSet::from([EntryName::Marker]);
            self.ports
                .discussions
                .read(root, &row.id, Some(&only))
                .map(|mut read| {
                    DiscussionAssembly::assemble(&row.id, &mut read, &|_| false, &mut |_| {})
                })
        })?;
        let marker = match assembled {
            DiscussionRead::Ok { files } => files.marker,
            // hazard 11: Kotlin throws `DiscussionReadFailed` (AnchorPrecompute.kt:273), which `catch (Exception)` (:158)
            // retries.
            DiscussionRead::Failed { cause } => {
                return Err(DiscussionReadFailed::new(root.clone(), cause).into());
            }
            DiscussionRead::Unreadable(unreadable) => {
                if unreadable.reason == UnreadableReason::Symlink
                    && unreadable.entry == EntryName::Marker.file_name()
                {
                    // hazard 11: thrown at :276 and retried like :273.
                    return Err(DiscussionReadFailed::new(
                        root.clone(),
                        format!("anchor marker unavailable for {}", row.id.value()),
                    )
                    .into());
                }
                return Ok(());
            }
            DiscussionRead::Absent | DiscussionRead::Incomplete { .. } => return Ok(()),
        };
        let fields = marker.value.fields();
        let matched = Reanchor::r#match(
            &effective_anchor(&fields.anchor, fields.reattachment.as_ref()),
            bytes.page(),
        )
        .map_err(|failure| PrecomputeFailure::Other(Box::new(failure)))?;
        if !self.still_current(root, page) {
            return Ok(());
        }
        self.ports.rows.writing(|writer| {
            writer.store_match(root, &row.id, &marker.version.token, bytes.hash(), &matched)
        })?;
        Ok(())
    }

    fn has_current_match(
        &self,
        root: &RootName,
        id: &DiscussionId,
        anchor_hash: Option<&str>,
        page_hash: &str,
    ) -> Result<bool, PrecomputeFailure> {
        Ok(self.ports.rows.cached(root, id)?.is_some_and(|cached| {
            Some(cached.anchor_hash.as_str()) == anchor_hash && cached.page_hash == page_hash
        }))
    }

    fn still_current(&self, root: &RootName, page: &IndexedPage) -> bool {
        (self.ports.current)()
            .page_at(&RootedPageId {
                root: root.clone(),
                id: page.id,
            })
            .is_some_and(|it| it.path == page.path && it.content_hash == page.content_hash)
    }

    fn retry(&self, work: Work, failure: &(dyn Error + 'static)) {
        let Work {
            key,
            page,
            failures: prior_failures,
        } = work;
        tracing::warn!(
            error = %source_chain(failure),
            "anchor pre-compute failed for root {}, page {}",
            key.root.value(),
            page.id.value()
        );
        // hazard 14: Kotlin `Int` addition wraps.
        let failures = prior_failures.wrapping_add(1);
        let token = {
            // hazard 12: Kotlin `synchronized(lock)` (AnchorPrecompute.kt:296).
            let mut state = self.lock();
            // hazard 14: Kotlin `Long` increment wraps.
            state.retry_token = state.retry_token.wrapping_add(1);
            let token = state.retry_token;
            state.retries.insert(
                key.clone(),
                Retry {
                    page: Arc::clone(&page),
                    failures,
                    token,
                },
            );
            token
        };
        let delay = retry_delay(failures);
        let this = Weak::clone(&self.this);
        let ready_key = key.clone();
        let action: AlarmAction = Box::new(move || {
            if let Some(this) = this.upgrade() {
                this.retry_ready(&ready_key, token);
            }
        });
        // hazard 11: Kotlin's `catch (Exception)` (:310) makes the slot ready at once, so the page runs again on the next
        // arm instead of waiting for an alarm that will never fire, and logs (:316). A panicking alarm takes the same arm.
        if let Err(schedule_failure) = schedule_on(&*self.ports.alarm, delay, action) {
            {
                // hazard 12: Kotlin `synchronized(lock)` (:311).
                let mut state = self.lock();
                if !state.closed
                    && state
                        .retries
                        .get(&key)
                        .is_some_and(|retry| retry.token == token)
                {
                    state.retries.insert(
                        key,
                        Retry {
                            page: Arc::clone(&page),
                            failures,
                            token: READY_RETRY_TOKEN,
                        },
                    );
                }
            }
            tracing::error!(
                error = %source_chain(&*schedule_failure),
                "could not schedule anchor pre-compute retry for page {}",
                page.id.value()
            );
        }
    }

    fn retry_ready(&self, key: &RootedPageId, token: i64) {
        // hazard 12: Kotlin `synchronized(lock)` (AnchorPrecompute.kt:321).
        let mut guard = self.lock();
        self.drop_unavailable_locked(&mut guard);
        let state = &mut *guard;
        let Some(retry) = state.retries.get_mut(key) else {
            return;
        };
        if state.closed || retry.token != token {
            return;
        }
        // Zero marks a retry whose own delay elapsed; positive tokens reject stale callbacks.
        retry.token = READY_RETRY_TOKEN;
        self.arm_locked(state, 0);
    }

    // Availability reads and alarm scheduling cannot re-enter while this lock is held.
    // Page work and callbacks run after release, so they can schedule more work safely.
    fn lock(&self) -> MutexGuard<'_, State> {
        super::support::lock_unpoisoned(&self.state)
    }
}

/// `alarm.after`, with a panic treated like the failure Kotlin's `catch (Exception)` takes.
fn schedule_on(
    alarm: &dyn Alarm,
    delay: i64,
    action: AlarmAction,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    panic::catch_unwind(AssertUnwindSafe(|| alarm.after(delay, action)))
        .unwrap_or_else(|payload| Err(panic_message(payload)))
}

/// One second, doubled per further failure, capped at five minutes.
fn retry_delay(failures: i32) -> i64 {
    let mut delay = RETRY_BASE_MILLIS;
    // hazard 14: Kotlin `Int` subtraction wraps; `repeat` runs no times for a negative count, as an empty range does.
    for _ in 0..failures.wrapping_sub(1).min(30) {
        delay = (delay * 2).min(RETRY_CAP_MILLIS);
    }
    delay.min(RETRY_CAP_MILLIS)
}

// AnchorPrecomputeTest needs real discussion adapters and IndexHarness, so these Rust-only tests run the same flows over
// in-crate fakes: one per catch arm and alarm failure, plus the scheduling rules they lean on.
#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use time::{Date, Month, OffsetDateTime};

    use super::*;
    use crate::content::{ContentPathPolicy, TreePath};
    use crate::discussion::{
        Actor, Anchor, AnchorMatch, AnchorSelection, Author, AuthorKind, CachedMatch,
        DiscussionCodec, DiscussionRecord, DiscussionRecordFields, DiscussionRowWriter,
        DiscussionStatus, EntriesRead, EntryRow, EntryVersion, FrontmatterExtras, MatchRange,
        PageRef, Quote, QuoteCapture, RawEntry, RowUpdate, RowWriterBody, Stamp, Symlinked,
        TooMany,
    };
    use crate::page::{Frontmatter, PageId, RootSection};
    use crate::principal::SubjectKey;
    use crate::root::UnavailableCause;
    use crate::service::RootSync;
    use crate::service::absence_classifier::tests::{FakeContentStore, FakeRead, MemIdMap};
    use crate::service::discussion_full_reads::tests::FakeStore;

    const PAGE_TEXT: &[u8] = b"# Guide\n\nfirst distinct quote.\n";
    const QUOTE: &str = "first distinct quote";
    const MARKER_VERSION: &str = "marker-v1";
    const PERSISTENCE_TEXT: &str = "discussion persistence failed";

    fn root() -> RootName {
        RootName::PRIMARY
    }

    /// Kotlin's `discussionId(value)` in AnchorPrecomputeTest.
    fn discussion_id(value: u32) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }

    fn page_id() -> PageId {
        PageId::require("01900000-0000-4000-8000-000000000001").unwrap()
    }

    fn guide() -> TreePath {
        TreePath::require("guide.md").unwrap()
    }

    fn page_hash() -> String {
        PageBytes::of(PAGE_TEXT.to_vec(), Vec::new())
            .hash()
            .to_owned()
    }

    fn page_with_hash(content_hash: String) -> Arc<IndexedPage> {
        Arc::new(IndexedPage {
            id: page_id(),
            root: root(),
            path: guide(),
            slug: "guide".to_owned(),
            url_path: Some(guide()),
            title: "Guide".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash,
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        })
    }

    fn index_of(page: &Arc<IndexedPage>) -> Arc<PageIndex> {
        Arc::new(
            PageIndex::new(vec![RootSection {
                root: root(),
                pages: vec![Arc::clone(page)],
                folders: Vec::new(),
                assets: IndexSet::new(),
            }])
            .unwrap(),
        )
    }

    fn quote_start() -> usize {
        PAGE_TEXT
            .windows(QUOTE.len())
            .position(|window| window == QUOTE.as_bytes())
            .unwrap()
    }

    /// The marker AnchorPrecomputeTest's `addQuote` writes: a narrowed quote of `QUOTE` on the page.
    fn marker_bytes(id: DiscussionId) -> Vec<u8> {
        let start = quote_start();
        let capture = QuoteCapture::at(
            PAGE_TEXT,
            start,
            start + QUOTE.len(),
            &[],
            AnchorSelection::Narrowed,
        )
        .unwrap();
        let created: OffsetDateTime = Date::from_calendar_date(2026, Month::September, 26)
            .unwrap()
            .with_hms(10, 0, 0)
            .unwrap()
            .assume_utc();
        let record = DiscussionRecord::new(DiscussionRecordFields {
            id,
            page: PageRef {
                page_id: page_id(),
                path: guide(),
            },
            status: DiscussionStatus::Open,
            created,
            started_by: Author {
                actor: Actor {
                    subject: SubjectKey::new("issuer", "precompute-starter").unwrap(),
                    label: "Precompute".to_owned(),
                },
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor: Anchor::Quote(Quote {
                content_hash: page_hash(),
                commit: None,
                capture,
            }),
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap();
        DiscussionCodec::encode_discussion(&record).unwrap()
    }

    fn marker_read(id: DiscussionId) -> Result<EntriesRead, RootStoreError> {
        Ok(EntriesRead::Present {
            entries: vec![RawEntry::new(
                EntryName::Marker,
                marker_bytes(id),
                EntryVersion {
                    token: MARKER_VERSION.to_owned(),
                },
                true,
                None,
            )],
            comment_count: 0,
        })
    }

    /// A quote discussion on the page whose stored anchor hash is the marker version, as `SyncedDiscussionIndex.publish`
    /// derives it.
    fn quote_row(id: DiscussionId) -> DiscussionRow {
        DiscussionRow {
            root: root(),
            id,
            state: "ok".to_owned(),
            reason: None,
            stamp: None,
            page_id: Some(page_id()),
            page_path: Some(guide()),
            status: Some("open".to_owned()),
            anchor_kind: Some("quote".to_owned()),
            anchor_hash: Some(MARKER_VERSION.to_owned()),
            starter_key: None,
            created: Some(1),
            updated: Some(2),
            comment_count: 0,
            starter_kind: None,
            starter_label: None,
            quote_preview: None,
        }
    }

    fn persistence_failure(text: &str) -> DiscussionPersistenceFailure {
        DiscussionPersistenceFailure::new(std::io::Error::other(text.to_owned()))
    }

    #[derive(Clone, Copy)]
    enum RawFault {
        Persistence,
        Decode,
    }

    #[derive(Debug, Clone, PartialEq)]
    struct StoredMatch {
        id: DiscussionId,
        anchor_hash: String,
        page_hash: String,
        matched: AnchorMatch,
    }

    /// Stands in for `JdbcDiscussionRows`: `on_page_raw` answers one batch of `rows`, `cached` reads back what
    /// `store_match` wrote, and each fault fails its call as a SQL failure (or, for `Decode`, a stored value) would.
    #[derive(Default)]
    struct FakeRows {
        rows: Vec<DiscussionRow>,
        raw_fault: Option<RawFault>,
        cached_fault: bool,
        write_fault: bool,
        stored: Mutex<Vec<StoredMatch>>,
    }

    impl FakeRows {
        fn of(rows: Vec<DiscussionRow>) -> Self {
            Self {
                rows,
                ..Self::default()
            }
        }

        fn stored(&self) -> Vec<StoredMatch> {
            self.stored.lock().unwrap().clone()
        }
    }

    impl DiscussionRows for FakeRows {
        fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
            if self.write_fault {
                return Err(persistence_failure("fixture anchor cache failure"));
            }
            body(&mut Recorder(&self.stored));
            Ok(())
        }

        fn try_write(&self, _: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
            unreachable!("the precompute stores matches with the blocking writer")
        }

        fn page_count(&self, _: &RootName, _: PageId) -> Result<i32, DiscussionPersistenceFailure> {
            unreachable!("page_count")
        }

        fn row(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<DiscussionRow>, RowReadError> {
            unreachable!("row")
        }

        fn entry(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: &EntryName,
        ) -> Result<Option<EntryRow>, RowReadError> {
            unreachable!("entry")
        }

        fn on_page_raw(
            &self,
            _: &RootName,
            _: PageId,
            _: &TreePath,
            after: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            match self.raw_fault {
                Some(RawFault::Persistence) => {
                    Err(persistence_failure("fixture row read failure").into())
                }
                Some(RawFault::Decode) => {
                    Err(RowReadError::Decode("fixture undecodable root name".into()))
                }
                None => Ok(if after.is_none() {
                    self.rows.clone()
                } else {
                    Vec::new()
                }),
            }
        }

        fn ids(
            &self,
            _: &RootName,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionId>, RowReadError> {
            unreachable!("ids")
        }

        fn rows_after(
            &self,
            _: &RootName,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            unreachable!("rows_after")
        }

        fn cached(
            &self,
            _: &RootName,
            id: &DiscussionId,
        ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
            if self.cached_fault {
                return Err(persistence_failure("fixture cache read failure"));
            }
            Ok(self
                .stored
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|stored| stored.id == *id)
                .map(|stored| CachedMatch {
                    anchor_hash: stored.anchor_hash.clone(),
                    page_hash: stored.page_hash.clone(),
                    r#match: stored.matched.clone(),
                }))
        }
    }

    struct Recorder<'a>(&'a Mutex<Vec<StoredMatch>>);

    impl DiscussionRowWriter for Recorder<'_> {
        fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("truncate")
        }

        fn apply(
            &mut self,
            _: &RootName,
            _: &DiscussionId,
            _: &RowUpdate,
            _: Option<&Stamp>,
            _: bool,
        ) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("apply")
        }

        fn store_match(
            &mut self,
            _: &RootName,
            id: &DiscussionId,
            anchor_hash: &str,
            page_hash: &str,
            r#match: &AnchorMatch,
        ) -> Result<(), DiscussionPersistenceFailure> {
            self.0.lock().unwrap().push(StoredMatch {
                id: id.clone(),
                anchor_hash: anchor_hash.to_owned(),
                page_hash: page_hash.to_owned(),
                matched: r#match.clone(),
            });
            Ok(())
        }
    }

    /// Kotlin's `TestAlarm`: records each delay and holds its action until `run_next`. It can fail its first delayed
    /// call (Kotlin's `failFirstDelayed`), or fail or panic on its next call.
    #[derive(Default)]
    struct TestAlarm {
        actions: Mutex<Vec<(i64, AlarmAction)>>,
        delays: Mutex<Vec<i64>>,
        calls: AtomicUsize,
        fail_first_delayed: AtomicBool,
        fail_next: AtomicBool,
        panic_next: AtomicBool,
        closes: AtomicUsize,
    }

    impl Alarm for TestAlarm {
        fn after(
            &self,
            delay_millis: i64,
            action: AlarmAction,
        ) -> Result<(), Box<dyn Error + Send + Sync>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if delay_millis > 0 && self.fail_first_delayed.swap(false, Ordering::SeqCst) {
                return Err("fixture retry alarm failure".into());
            }
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return Err("fixture alarm failure".into());
            }
            // Checked before either lock is taken, so the panic poisons nothing of this fake's.
            assert!(
                !self.panic_next.swap(false, Ordering::SeqCst),
                "fixture alarm panic"
            );
            self.delays.lock().unwrap().push(delay_millis);
            self.actions.lock().unwrap().push((delay_millis, action));
            Ok(())
        }

        fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    impl TestAlarm {
        fn delays(&self) -> Vec<i64> {
            self.delays.lock().unwrap().clone()
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        /// Runs the first pending action with the smallest delay, with this fake's lock released.
        fn run_next(&self) {
            let action = {
                let mut actions = self.actions.lock().unwrap();
                let index = actions
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (delay, _))| *delay)
                    .map(|(index, _)| index)
                    .expect("an alarm action is pending");
                actions.remove(index).1
            };
            action();
        }
    }

    /// One root (`docs`) with one indexed page, its bytes in a fake content store, and the precompute's other ports.
    struct World {
        rows: Arc<FakeRows>,
        content: Arc<FakeContentStore>,
        sync: Arc<DiscussionSyncState>,
        availability: Arc<RootAvailability>,
        alarm: Arc<TestAlarm>,
        page: Arc<IndexedPage>,
        index: Arc<Mutex<Arc<PageIndex>>>,
        contents_calls: Arc<AtomicUsize>,
        missing_contents: bool,
    }

    impl World {
        fn new(rows: FakeRows) -> Self {
            Self::with_content(
                rows,
                FakeContentStore::new().with("guide.md", FakeRead::Bytes(PAGE_TEXT.to_vec())),
            )
        }

        fn with_content(rows: FakeRows, content: FakeContentStore) -> Self {
            let page = page_with_hash(page_hash());
            Self {
                rows: Arc::new(rows),
                content: Arc::new(content),
                sync: Arc::new(DiscussionSyncState::new([root()])),
                availability: Arc::new(RootAvailability::new(Arc::new(crate::kt::SystemClock))),
                alarm: Arc::new(TestAlarm::default()),
                index: Arc::new(Mutex::new(index_of(&page))),
                page,
                contents_calls: Arc::new(AtomicUsize::new(0)),
                missing_contents: false,
            }
        }

        fn index(&self) -> Arc<PageIndex> {
            Arc::clone(&self.index.lock().unwrap())
        }

        /// A precompute whose discussion store answers every marker read with `read`.
        fn precompute(
            &self,
            read: impl Fn() -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static,
        ) -> Arc<AnchorPrecompute> {
            let index = Arc::clone(&self.index);
            self.precompute_with_current(read, Box::new(move || Arc::clone(&index.lock().unwrap())))
        }

        fn precompute_with_current(
            &self,
            read: impl Fn() -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static,
            current: CurrentIndex,
        ) -> Arc<AnchorPrecompute> {
            let store = Arc::new(FakeStore::new(read, || {
                unreachable!("the precompute never reads a stamp")
            }));
            let contents: RootContents = {
                let (content, calls, missing) = (
                    Arc::clone(&self.content),
                    Arc::clone(&self.contents_calls),
                    self.missing_contents,
                );
                Box::new(move |root: &RootName| -> Result<Arc<dyn ContentStore>, Box<dyn Error + Send + Sync>> {
                    calls.fetch_add(1, Ordering::SeqCst);
                    if missing {
                        return Err(format!("no content store for root '{}'", root.value()).into());
                    }
                    Ok(Arc::clone(&content) as Arc<dyn ContentStore>)
                })
            };
            AnchorPrecompute::new(AnchorPrecomputePorts {
                rows: Arc::clone(&self.rows) as Arc<dyn DiscussionRows>,
                discussions: Arc::clone(&store) as Arc<dyn DiscussionStore>,
                contents,
                full_reads: Arc::new(DiscussionFullReads::new(store)),
                absence: Arc::new(AbsenceClassifier::new(
                    Arc::new(MemIdMap::default()),
                    IndexMap::from([(root(), ContentPathPolicy::all())]),
                )),
                sync: Arc::clone(&self.sync),
                availability: Arc::clone(&self.availability),
                current,
                alarm: Arc::clone(&self.alarm) as Arc<dyn Alarm>,
            })
        }

        fn publish(&self, precompute: &AnchorPrecompute) {
            precompute.published(&self.index(), &IndexSet::new());
        }

        fn unsynced_cause(&self) -> Option<String> {
            match self.sync.current(&root()).unwrap() {
                RootSync::Unsynced { cause, .. } => Some(cause),
                RootSync::Synced { .. } => None,
            }
        }
    }

    /// The match a precompute stores for `id` on the unchanged page.
    fn stored_match(id: DiscussionId) -> StoredMatch {
        let start = quote_start();
        StoredMatch {
            id,
            anchor_hash: MARKER_VERSION.to_owned(),
            page_hash: page_hash(),
            matched: AnchorMatch::Exact {
                range: MatchRange {
                    byte_start: start,
                    byte_end: start + QUOTE.len(),
                },
            },
        }
    }

    /// A store read that answers `first` once, then the marker of `id`.
    fn failing_once(
        id: DiscussionId,
        first: impl Fn() -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static,
    ) -> impl Fn() -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static {
        let failed = AtomicBool::new(false);
        move || {
            if failed.swap(true, Ordering::SeqCst) {
                marker_read(id.clone())
            } else {
                first()
            }
        }
    }

    fn failed_read() -> Result<EntriesRead, RootStoreError> {
        Ok(EntriesRead::Failed {
            cause: "transient marker read".to_owned(),
        })
    }

    #[test]
    fn root_synced_reads_the_current_index_without_holding_state() {
        let world = World::new(FakeRows::of(Vec::new()));
        let owner: Arc<std::sync::OnceLock<Weak<AnchorPrecompute>>> = Arc::default();
        let handle = Arc::clone(&owner);
        let snapshot = world.index();
        let current = Arc::clone(&snapshot);
        let precompute = world.precompute_with_current(
            || unreachable!("no alarm is run"),
            Box::new(move || {
                let precompute = handle.get().unwrap().upgrade().unwrap();
                assert!(
                    precompute.state.try_lock().is_ok(),
                    "current called while State is locked"
                );
                precompute.reindexed(&root(), &current.pages()[0]);
                Arc::clone(&current)
            }),
        );
        owner.set(Arc::downgrade(&precompute)).unwrap();

        precompute.root_synced(&root());

        let state = precompute.lock();
        assert_eq!(state.targeted.len(), 1);
        assert!(Arc::ptr_eq(
            &state.full_pass.as_ref().unwrap().snapshot,
            &snapshot
        ));
    }

    #[test]
    fn root_synced_preserves_a_publication_during_the_current_index_read() {
        let world = World::new(FakeRows::of(Vec::new()));
        let owner: Arc<std::sync::OnceLock<Weak<AnchorPrecompute>>> = Arc::default();
        let handle = Arc::clone(&owner);
        let old = world.index();
        let newer = index_of(&page_with_hash("newer".to_owned()));
        let published = Arc::clone(&newer);
        let precompute = world.precompute_with_current(
            || unreachable!("no alarm is run"),
            Box::new(move || {
                handle
                    .get()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .published(&published, &IndexSet::new());
                Arc::clone(&old)
            }),
        );
        owner.set(Arc::downgrade(&precompute)).unwrap();

        precompute.root_synced(&root());

        let state = precompute.lock();
        assert!(Arc::ptr_eq(
            &state.full_pass.as_ref().unwrap().snapshot,
            &newer
        ));
    }

    #[test]
    fn root_synced_keeps_its_pass_when_an_overlapping_sync_loses_its_root() {
        let mut world = World::new(FakeRows::of(Vec::new()));
        let extra = RootName::require("extra").unwrap();
        world.sync = Arc::new(DiscussionSyncState::new([root(), extra.clone()]));
        let availability = Arc::clone(&world.availability);
        let owner: Arc<std::sync::OnceLock<Weak<AnchorPrecompute>>> = Arc::default();
        let handle = Arc::clone(&owner);
        let calls = Arc::new(AtomicUsize::new(0));
        let snapshot = world.index();
        let precompute = world.precompute_with_current(
            || unreachable!("no alarm is run"),
            Box::new(move || {
                match calls.fetch_add(1, Ordering::SeqCst) {
                    0 => handle.get().unwrap().upgrade().unwrap().root_synced(&extra),
                    _ => availability.mark_unavailable(&extra, UnavailableCause::Vanished),
                }
                Arc::clone(&snapshot)
            }),
        );
        owner.set(Arc::downgrade(&precompute)).unwrap();

        precompute.root_synced(&root());

        assert!(precompute.lock().full_pass.is_some());
    }

    #[test]
    fn a_precompute_stores_the_match_under_the_marker_version_and_the_page_hash() {
        let id = discussion_id(101);
        let world = World::new(FakeRows::of(vec![quote_row(id.clone())]));
        let precompute = world.precompute({
            let id = id.clone();
            move || marker_read(id.clone())
        });

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.rows.stored(), [stored_match(id.clone())]);
        assert_eq!(world.alarm.delays(), [0]);
        // The next publication finds the match cached and reads no page bytes.
        world.publish(&precompute);
        world.alarm.run_next();
        assert_eq!(world.content.reads(), 1);
        assert_eq!(world.rows.stored().len(), 1);
        assert_eq!(world.alarm.delays(), [0, 0]);
    }

    // AnchorPrecompute.kt:156-157: the stored cause is the failure's own text, never a wrapper's.
    #[test]
    fn a_persistence_failure_reading_the_match_cache_unsyncs_the_root_with_its_text() {
        let id = discussion_id(144);
        let world = World::new(FakeRows {
            cached_fault: true,
            ..FakeRows::of(vec![quote_row(id.clone())])
        });
        let precompute = world.precompute(move || marker_read(id.clone()));

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.unsynced_cause().as_deref(), Some(PERSISTENCE_TEXT));
        assert_eq!(world.sync.current(&root()).unwrap().generation(), 1);
        assert_eq!(world.content.reads(), 0);
        assert_eq!(world.alarm.delays(), [0]);
    }

    #[test]
    fn a_persistence_failure_writing_the_match_unsyncs_the_root() {
        let id = discussion_id(144);
        let world = World::new(FakeRows {
            write_fault: true,
            ..FakeRows::of(vec![quote_row(id.clone())])
        });
        let precompute = world.precompute(move || marker_read(id.clone()));

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.unsynced_cause().as_deref(), Some(PERSISTENCE_TEXT));
        assert!(world.rows.stored().is_empty());
        assert_eq!(world.alarm.delays(), [0]);
    }

    // AnchorPrecompute.kt:160: Kotlin's `finally` also runs when a catch arm throws. Here the sync state's callback panics
    // inside the persistence arm: `running` is still reset, and the panic then leaves the run.
    #[test]
    fn a_panicking_unsynced_callback_still_resets_running_and_then_leaves_the_run() {
        let id = discussion_id(145);
        let world = World::new(FakeRows {
            cached_fault: true,
            ..FakeRows::of(vec![quote_row(id)])
        });
        world
            .sync
            .attach(|_| panic!("fixture recovery callback panic"));
        let precompute = world.precompute(|| unreachable!("no match missing, no marker read"));

        world.publish(&precompute);
        let escaped = panic::catch_unwind(AssertUnwindSafe(|| world.alarm.run_next()));

        assert!(escaped.is_err());
        assert_eq!(world.unsynced_cause().as_deref(), Some(PERSISTENCE_TEXT));
        assert!(!precompute.lock().running);
    }

    // `RowReadError::Persistence` from the page's rows takes the persistence arm.
    #[test]
    fn a_persistence_failure_reading_the_page_rows_unsyncs_the_root() {
        let world = World::new(FakeRows {
            raw_fault: Some(RawFault::Persistence),
            ..FakeRows::default()
        });
        let precompute = world.precompute(|| unreachable!("no row, no marker read"));

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.unsynced_cause().as_deref(), Some(PERSISTENCE_TEXT));
        assert_eq!(world.alarm.delays(), [0]);
    }

    // `RowReadError::Decode` is Kotlin's IllegalArgumentException from a stored value: `catch (Exception)`, a retry.
    #[test]
    fn an_undecodable_row_is_retried_with_backoff_and_the_root_stays_synced() {
        let world = World::new(FakeRows {
            raw_fault: Some(RawFault::Decode),
            ..FakeRows::default()
        });
        let precompute = world.precompute(|| unreachable!("no row, no marker read"));

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.unsynced_cause(), None);
        assert_eq!(world.alarm.delays(), [0, 1_000]);
    }

    // AnchorPrecompute.kt:273 into :158, then the retry: the same flow as Kotlin's "a failed pre-compute page is retried
    // with backoff".
    #[test]
    fn a_failed_marker_read_is_retried_with_backoff_and_then_stores_the_match() {
        let id = discussion_id(103);
        let world = World::new(FakeRows::of(vec![quote_row(id.clone())]));
        let precompute = world.precompute(failing_once(id.clone(), failed_read));

        world.publish(&precompute);
        world.alarm.run_next();

        assert!(world.rows.stored().is_empty());
        assert_eq!(world.alarm.delays(), [0, 1_000]);
        world.alarm.run_next(); // the backoff elapses: the retry is ready and arms at once
        assert_eq!(world.alarm.delays(), [0, 1_000, 0]);
        world.alarm.run_next();
        assert_eq!(world.rows.stored(), [stored_match(id)]);
    }

    // AnchorPrecompute.kt:274-277: a symlinked marker is a read failure, retried.
    #[test]
    fn a_symlinked_marker_fails_the_page_into_a_retry() {
        let id = discussion_id(142);
        let world = World::new(FakeRows::of(vec![quote_row(id)]));
        let precompute = world.precompute(|| {
            Ok(EntriesRead::Symlinked(Symlinked {
                entry: EntryName::Marker.file_name(),
            }))
        });

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.alarm.delays(), [0, 1_000]);
        assert_eq!(world.unsynced_cause(), None);
    }

    // AnchorPrecompute.kt:278-280: an absent, incomplete or otherwise unreadable marker skips its row only.
    #[test]
    fn skipped_markers_leave_the_later_rows_of_the_page_to_run() {
        let ids = [140, 141, 142, 143].map(discussion_id);
        let world = World::new(FakeRows::of(ids.iter().cloned().map(quote_row).collect()));
        let reads = AtomicUsize::new(0);
        let good = ids[3].clone();
        let precompute = world.precompute(move || match reads.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(EntriesRead::Absent),
            1 => Ok(EntriesRead::Present {
                entries: Vec::new(),
                comment_count: 0,
            }),
            2 => Ok(EntriesRead::TooMany(TooMany {
                count: 301,
                marker: None,
            })),
            _ => marker_read(good.clone()),
        });

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.rows.stored(), [stored_match(ids[3].clone())]);
        assert_eq!(world.alarm.delays(), [0]);
    }

    // AnchorPrecompute.kt:150-155: the root is marked unavailable, and nothing retries or re-queues it.
    #[test]
    fn an_unavailable_root_is_marked_and_its_page_is_not_retried() {
        let world = World::new(FakeRows::of(vec![quote_row(discussion_id(113))]));
        let precompute = world.precompute(|| {
            Err(RootUnavailable {
                root: root(),
                reason: UnavailableCause::Vanished,
            }
            .into())
        });

        world.publish(&precompute);
        world.alarm.run_next();
        precompute.reindexed(&root(), &world.page);

        assert_eq!(
            world
                .availability
                .current()
                .unavailable()
                .get(&root())
                .map(|it| it.cause),
            Some(UnavailableCause::Vanished)
        );
        assert_eq!(world.alarm.delays(), [0]);
        assert!(world.rows.stored().is_empty());
    }

    // An IOException from the content store reaches `catch (Exception)`.
    #[test]
    fn a_content_store_io_failure_is_retried() {
        let world = World::with_content(
            FakeRows::of(vec![quote_row(discussion_id(115))]),
            FakeContentStore::new().with("guide.md", FakeRead::Io("disk gone".to_owned())),
        );
        let precompute = world.precompute(|| unreachable!("no bytes, no marker read"));

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.alarm.delays(), [0, 1_000]);
        assert!(world.availability.current().is_available(&root()));
        assert_eq!(world.unsynced_cause(), None);
    }

    // The composition root's `requireNotNull` for a root without a content store is retried, as in Kotlin.
    #[test]
    fn a_missing_content_store_is_retried() {
        let mut world = World::new(FakeRows::of(vec![quote_row(discussion_id(116))]));
        world.missing_contents = true;
        let precompute = world.precompute(|| unreachable!("no content store, no marker read"));

        world.publish(&precompute);
        world.alarm.run_next();

        assert_eq!(world.contents_calls.load(Ordering::SeqCst), 1);
        assert_eq!(world.alarm.delays(), [0, 1_000]);
    }

    // A panic in the run stands for a Kotlin RuntimeException: retried, and `running` is reset so later work arms.
    #[test]
    fn a_panic_in_the_run_is_retried_and_later_work_still_arms() {
        let world = World::new(FakeRows::of(vec![quote_row(discussion_id(117))]));
        let precompute = world.precompute(|| panic!("fixture marker read panic"));

        world.publish(&precompute);
        world.alarm.run_next();
        assert_eq!(world.alarm.delays(), [0, 1_000]);
        precompute.reindexed(&root(), &world.page);

        assert_eq!(world.alarm.delays(), [0, 1_000, 0]);
    }

    // AnchorPrecompute.kt:116-119: a failed wake alarm clears the wake slot, so the next signal arms again.
    #[test]
    fn a_failed_wake_alarm_lets_the_next_signal_arm_again() {
        let world = World::new(FakeRows::default());
        let precompute = world.precompute(|| unreachable!("nothing runs"));
        world.alarm.fail_next.store(true, Ordering::SeqCst);

        precompute.reindexed(&root(), &world.page);
        assert_eq!((world.alarm.calls(), world.alarm.delays()), (1, Vec::new()));
        precompute.reindexed(&root(), &world.page);

        assert_eq!((world.alarm.calls(), world.alarm.delays()), (2, vec![0]));
    }

    #[test]
    fn a_panicking_wake_alarm_is_handled_like_a_failed_one() {
        let world = World::new(FakeRows::default());
        let precompute = world.precompute(|| unreachable!("nothing runs"));
        world.alarm.panic_next.store(true, Ordering::SeqCst);

        precompute.reindexed(&root(), &world.page);
        assert_eq!((world.alarm.calls(), world.alarm.delays()), (1, Vec::new()));
        precompute.reindexed(&root(), &world.page);

        assert_eq!((world.alarm.calls(), world.alarm.delays()), (2, vec![0]));
    }

    // AnchorPrecompute.kt:310-316: the same flow as Kotlin's "a failed retry alarm leaves the page eligible again".
    #[test]
    fn a_failed_retry_alarm_makes_the_page_ready_at_once() {
        let id = discussion_id(126);
        let world = World::new(FakeRows::of(vec![quote_row(id.clone())]));
        let precompute = world.precompute(failing_once(id.clone(), failed_read));
        world.alarm.fail_first_delayed.store(true, Ordering::SeqCst);

        world.publish(&precompute);
        world.alarm.run_next();
        assert_eq!((world.alarm.calls(), world.alarm.delays()), (3, vec![0, 0]));
        world.alarm.run_next();

        assert_eq!(world.rows.stored(), [stored_match(id)]);
    }

    // The retry slot counts failures: a second failure backs off two seconds.
    #[test]
    fn a_page_that_fails_again_backs_off_longer() {
        let world = World::new(FakeRows::of(vec![quote_row(discussion_id(127))]));
        let precompute = world.precompute(failed_read);

        world.publish(&precompute);
        world.alarm.run_next();
        world.alarm.run_next();
        world.alarm.run_next();

        assert_eq!(world.alarm.delays(), [0, 1_000, 0, 2_000]);
    }

    // AnchorPrecompute.kt:142-144: a page that changed is re-queued from inside the run, which takes the lock again.
    #[test]
    fn a_changed_page_is_requeued_from_inside_the_run() {
        let id = discussion_id(102);
        let world = World::new(FakeRows::of(vec![quote_row(id.clone())]));
        let precompute = world.precompute(move || marker_read(id.clone()));
        let stale = page_with_hash("sha256:stale".to_owned());

        precompute.reindexed(&root(), &stale);
        world.alarm.run_next();
        assert_eq!(world.alarm.delays(), [0, 0]);
        assert_eq!(world.content.reads(), 0);
        world.alarm.run_next();

        assert_eq!(world.rows.stored(), [stored_match(discussion_id(102))]);
    }

    // AnchorPrecompute.kt:80-89: an unsynced root defers its pages, and `root_synced` runs a fresh full pass.
    #[test]
    fn an_unsynced_root_defers_its_pages_until_root_synced() {
        let id = discussion_id(126);
        let world = World::new(FakeRows::of(vec![quote_row(id.clone())]));
        let precompute = world.precompute({
            let id = id.clone();
            move || marker_read(id.clone())
        });
        world.sync.enter(&root(), "fixture unsynced").unwrap();

        world.publish(&precompute);
        world.alarm.run_next();
        assert_eq!(world.content.reads(), 0);
        assert!(world.sync.clear_if(&root(), 1).unwrap());
        precompute.root_synced(&root());
        world.alarm.run_next();

        assert_eq!(world.content.reads(), 1);
        assert_eq!(world.rows.stored(), [stored_match(id)]);
    }

    // The same flows as Kotlin's "publication and reindex exclude disabled scope even with seeded derived rows" and "a
    // full pass skips an unavailable scope root".
    #[test]
    fn a_root_outside_the_scope_or_unavailable_is_never_precomputed() {
        let mut world = World::new(FakeRows::of(vec![quote_row(discussion_id(199))]));
        world.sync = Arc::new(DiscussionSyncState::new([]));
        let precompute = world.precompute(|| unreachable!("an excluded root reads no marker"));

        precompute.reindexed(&root(), &world.page);
        assert!(world.alarm.delays().is_empty());
        world.publish(&precompute);
        world.alarm.run_next();
        assert_eq!(world.contents_calls.load(Ordering::SeqCst), 0);

        let world = World::new(FakeRows::of(vec![quote_row(discussion_id(112))]));
        let precompute = world.precompute(|| unreachable!("an unavailable root reads no marker"));
        world
            .availability
            .mark_unavailable(&root(), UnavailableCause::Vanished);
        world.publish(&precompute);
        world.alarm.run_next();
        assert_eq!(world.content.reads(), 0);
        assert!(world.rows.stored().is_empty());
    }

    // `close` clears the queue, makes a pending wake stale, and closes the alarm (hazard 13).
    #[test]
    fn close_drops_pending_work_and_closes_the_alarm() {
        let world = World::new(FakeRows::of(vec![quote_row(discussion_id(130))]));
        let precompute = world.precompute(|| unreachable!("a closed precompute reads no marker"));

        precompute.reindexed(&root(), &world.page);
        precompute.close().unwrap();
        world.alarm.run_next();
        precompute.reindexed(&root(), &world.page);

        assert_eq!(world.alarm.closes.load(Ordering::SeqCst), 1);
        assert_eq!(world.alarm.calls(), 1);
        assert_eq!(world.content.reads(), 0);
    }

    #[test]
    fn the_retry_delay_doubles_from_one_second_to_a_five_minute_cap() {
        let delays: Vec<i64> = [0, 1, 2, 3, 9, 10, 31, i32::MAX, i32::MIN]
            .into_iter()
            .map(retry_delay)
            .collect();
        assert_eq!(
            delays,
            [
                1_000, 1_000, 2_000, 4_000, 256_000, 300_000, 300_000, 300_000, 300_000
            ]
        );
    }

    // Each failure converts to the arm Kotlin's catch takes it in; `RootUnavailable` stays a top-level variant.
    #[test]
    fn each_failure_converts_to_the_arm_kotlin_catches_it_in() {
        let unavailable = RootUnavailable {
            root: root(),
            reason: UnavailableCause::Vanished,
        };
        assert!(matches!(
            PrecomputeFailure::from(RootStoreError::Unavailable(unavailable)),
            PrecomputeFailure::Unavailable(_)
        ));
        assert!(matches!(
            PrecomputeFailure::from(RootStoreError::Io(std::io::Error::other("eio"))),
            PrecomputeFailure::Other(_)
        ));
        assert!(matches!(
            PrecomputeFailure::from(RootStoreError::Other("id map".into())),
            PrecomputeFailure::Other(_)
        ));
        assert!(matches!(
            PrecomputeFailure::from(RowReadError::from(persistence_failure("sql"))),
            PrecomputeFailure::Persistence(_)
        ));
        assert!(matches!(
            PrecomputeFailure::from(RowReadError::Decode("root name".into())),
            PrecomputeFailure::Other(_)
        ));
        assert!(matches!(
            PrecomputeFailure::from(persistence_failure("sql")),
            PrecomputeFailure::Persistence(_)
        ));
        assert!(matches!(
            PrecomputeFailure::from(DiscussionReadFailed::new(root(), "marker")),
            PrecomputeFailure::ReadFailed(_)
        ));
        assert!(matches!(
            PrecomputeFailure::from(DiscussionSyncStateError::NotADiscussionRoot(root())),
            PrecomputeFailure::Other(_)
        ));
        // The persistence text survives the conversion, so the unsynced cause is the failure's own text.
        assert_eq!(
            PrecomputeFailure::from(RowReadError::from(persistence_failure("sql"))).to_string(),
            PERSISTENCE_TEXT
        );
    }
}
