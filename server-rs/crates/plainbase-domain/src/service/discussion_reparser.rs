//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionReparser.kt`.
//!
//! Every Kotlin `catch (failure: InterruptedException)` arm here sets the thread's interrupt flag again and rethrows
//! (hazard 12). Rust threads cannot be interrupted, so none is ported; each site carries a `// D5:` marker.

use std::error::Error;
use std::ops::ControlFlow;
use std::sync::Arc;

use indexmap::IndexSet;

use super::rebuild_scheduler::source_chain;
use crate::discussion::{
    CollectionVisit, DiscussionId, DiscussionPersistenceFailure, DiscussionRowWriter,
    DiscussionRows, DiscussionStore, EntriesRead, RowDerivation, RowReadError, RowUpdate, Stamp,
};
use crate::root::RootName;
use crate::service::{DiscussionFullReads, RootStoreError, RootUnavailable, ServiceError};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReparseOutcome {
    Applied { state: String, stamp: Option<Stamp> },
    Failed { cause: String },
}

impl ReparseOutcome {
    fn was_successfully_applied(&self) -> bool {
        matches!(self, Self::Applied { state, .. } if state != "failed")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReparseRootResult {
    Complete { applied: bool },
    Failed { cause: String },
}

/// Why a [`DiscussionReparser`] call was refused. Kotlin throws `IllegalArgumentException` with this message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscussionReparserError {
    #[error("not a discussion root: {}", .0.value())]
    NotADiscussionRoot(RootName),
}

/// What a re-parse body can fail with, split as Kotlin's catch arms route it (DiscussionReparser.kt:37-46, :108-116,
/// :140-148).
#[derive(Debug, thiserror::Error)]
enum ReparseFailure {
    /// `catch (RootUnavailable)`: rethrown by every catch here.
    #[error(transparent)]
    Unavailable(RootUnavailable),
    /// `catch (DiscussionPersistenceFailure)`: rethrown by `reparseOne` and `reparseLocked`. `reparseRoot` has no such
    /// arm, so its catch-all makes it an outcome.
    #[error(transparent)]
    Persistence(#[from] DiscussionPersistenceFailure),
    /// `catch (Exception)`: an outcome with its text.
    #[error(transparent)]
    Other(Box<dyn Error + Send + Sync>),
}

impl From<RootStoreError> for ReparseFailure {
    fn from(failure: RootStoreError) -> Self {
        match failure {
            RootStoreError::Unavailable(unavailable) => Self::Unavailable(unavailable),
            other => Self::Other(Box::new(other)),
        }
    }
}

impl From<RowReadError> for ReparseFailure {
    fn from(failure: RowReadError) -> Self {
        match failure {
            RowReadError::Persistence(failure) => Self::Persistence(failure),
            // A stored value that no longer parses is Kotlin's IllegalArgumentException, outside the SQL wrappers.
            decode @ RowReadError::Decode(_) => Self::Other(Box::new(decode)),
        }
    }
}

/// A failure that leaves the reparser, as Kotlin's would: a lost root keeps its variant, and the rest are `Internal`
/// with their text, which every caller stores as Kotlin stores `failure.message`.
// hazard 11: Kotlin throws `RootUnavailable` and `DiscussionPersistenceFailure` out of `reparseOne` and `settle`,
// `RootUnavailable` out of `reparseRoot`, and the scope refusal out of all three. Callers contain them:
// DiscussionReparseExecutor.kt:222-232, :336-342, :366-371 and :471-477 mark the root unsynced with the message (its
// `RootUnavailable` arm first, then its catch-all), and DiscussionBoot.kt:66-73 does the same in its catch-all.
impl From<ReparseFailure> for ServiceError {
    fn from(failure: ReparseFailure) -> Self {
        match failure {
            ReparseFailure::Unavailable(unavailable) => Self::RootUnavailable(unavailable),
            ReparseFailure::Persistence(failure) => Self::from(failure),
            ReparseFailure::Other(failure) => Self::Internal(failure),
        }
    }
}

const ID_BATCH_SIZE: i32 = 500;

/// Re-derives discussions.db rows from the discussion files, one discussion or a whole root.
///
/// Lock trace. A re-parse of one discussion holds the rows write lock and takes the full-read permit inside it
/// (`reparse_locked`), the order `SyncedDiscussionIndex::publish` uses. The first `stamp` runs under the write lock
/// alone; the store's `read`, the second `stamp` and the row derivation run under both; the `apply` that follows runs
/// under the write lock alone. `settle` takes the write lock twice, one hold after the other, never nested, so a
/// concurrent writer may run between them. `reparse_root` holds nothing across the walk: its visitor and its row pass
/// take the write lock per discussion, and the visitor calls the store's `stamp` and `read` from inside `visit`, so a
/// store must not hold a lock across the visitor that those calls take. Nothing here calls `DiscussionSyncState`.
/// `with_rows_write` runs the caller's block under the write lock.
pub struct DiscussionReparser {
    // hazard 3: Kotlin's `Set` is only probed.
    scope_roots: IndexSet<RootName>,
    rows: Arc<dyn DiscussionRows>,
    store: Arc<dyn DiscussionStore>,
    full_reads: Arc<DiscussionFullReads>,
}

impl DiscussionReparser {
    pub fn new(
        scope_roots: IndexSet<RootName>,
        rows: Arc<dyn DiscussionRows>,
        store: Arc<dyn DiscussionStore>,
        full_reads: Arc<DiscussionFullReads>,
    ) -> Self {
        Self {
            scope_roots,
            rows,
            store,
            full_reads,
        }
    }

    pub fn reparse_one(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<ReparseOutcome, ServiceError> {
        Ok(self.reparse_one_routed(root, id)?)
    }

    /// Re-parses `id` and, when that fails twice, records the second failure as a `failed` row.
    pub fn settle(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<ReparseOutcome, ServiceError> {
        Ok(self.settle_routed(root, id)?)
    }

    // hazard 11: Kotlin throws the lock's `DiscussionPersistenceFailure` and whatever the block throws. Its one caller,
    // DiscussionReparseExecutor.kt:461, is inside `runRecovery`'s catch-all (:476-477), which marks the root unsynced with
    // the message.
    pub fn with_rows_write<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&mut dyn DiscussionRowWriter) -> Result<T, E>,
    ) -> Result<T, E> {
        self.rows.writing(block)
    }

    /// Re-parses every discussion of `root`: each directory the store visits, then each row whose directory is gone. A
    /// non-strict pass skips a discussion whose stored stamp still matches its files.
    pub fn reparse_root(
        &self,
        root: &RootName,
        strict: bool,
    ) -> Result<ReparseRootResult, ServiceError> {
        self.require_root(root)?;
        match self.reparse_root_body(root, strict) {
            Ok(result) => Ok(result),
            // hazard 11: Kotlin rethrows `RootUnavailable` (:108-109); contained as `ServiceError::from` says.
            Err(ReparseFailure::Unavailable(unavailable)) => Err(unavailable.into()),
            // D5: DiscussionReparser.kt:110 interruption arm not ported
            // hazard 11: Kotlin's catch-all (:113-115) logs and makes any other failure an outcome with its message, a
            // persistence failure included. Its fallback text "discussion re-parse failed" is for a failure without a
            // message; a Rust error always has one.
            Err(failure) => {
                tracing::warn!(
                    error = %source_chain(&failure),
                    "discussion re-parse failed for root {}",
                    root.value()
                );
                Ok(ReparseRootResult::Failed {
                    cause: failure.to_string(),
                })
            }
        }
    }

    fn reparse_one_routed(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<ReparseOutcome, ReparseFailure> {
        self.require_root(root)?;
        match self
            .rows
            .writing(|writer| self.reparse_locked(root, id, writer))
        {
            Ok(outcome) => Ok(outcome),
            // hazard 11: Kotlin rethrows `RootUnavailable` (:37-38) and `DiscussionPersistenceFailure` (:39-40).
            Err(rethrown @ (ReparseFailure::Unavailable(_) | ReparseFailure::Persistence(_))) => {
                Err(rethrown)
            }
            // D5: DiscussionReparser.kt:41 interruption arm not ported
            // hazard 11: Kotlin's catch-all (:44-45). `reparse_locked` already makes every other failure an outcome, so
            // nothing reaches this arm; it keeps Kotlin's routing. Its fallback text "discussion read or apply failed" is
            // for a failure without a message; a Rust error always has one.
            Err(ReparseFailure::Other(failure)) => Ok(ReparseOutcome::Failed {
                cause: failure.to_string(),
            }),
        }
    }

    fn settle_routed(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<ReparseOutcome, ReparseFailure> {
        let first = self.reparse_one_routed(root, id)?;
        if matches!(first, ReparseOutcome::Applied { .. }) {
            return Ok(first);
        }
        let mut reason = None;
        // hazard 11: Kotlin catches nothing here, so a lost root, a persistence failure of `reparseLocked` and a failure
        // of the `apply` below all leave `settle`.
        let second =
            self.rows
                .writing(|writer| match self.reparse_locked(root, id, writer)? {
                    applied @ ReparseOutcome::Applied { .. } => Ok(applied),
                    ReparseOutcome::Failed { cause } => {
                        reason = Some(cause.clone());
                        writer.apply(
                            root,
                            id,
                            &RowUpdate::Failed { reason: cause },
                            None,
                            false,
                        )?;
                        Ok::<_, ReparseFailure>(ReparseOutcome::Applied {
                            state: "failed".to_owned(),
                            stamp: None,
                        })
                    }
                })?;
        if let Some(failed_reason) = reason {
            tracing::error!(
                "discussion re-parse failed twice for root {}, discussion {}: {failed_reason}",
                root.value(),
                id.value()
            );
        }
        Ok(second)
    }

    /// The try body of Kotlin's `reparseRoot` (DiscussionReparser.kt:73-107).
    fn reparse_root_body(
        &self,
        root: &RootName,
        strict: bool,
    ) -> Result<ReparseRootResult, ReparseFailure> {
        let mut applied = false;
        let mut kept = None;
        let visit = self
            .store
            .visit(root, &mut |id, _| match self.visit_one(root, id, strict) {
                Ok(settled) => {
                    applied |= settled;
                    ControlFlow::Continue(())
                }
                Err(failure) => {
                    kept = Some(failure);
                    ControlFlow::Break(())
                }
            });
        // A visitor failure skips the walk-result check and the row pass, as Kotlin's throw out of the visitor did, and
        // goes to the caller's catch before the store's own answer is looked at.
        if let Some(failure) = kept {
            return Err(failure);
        }
        match visit? {
            CollectionVisit::Symlinked => {
                return Ok(ReparseRootResult::Failed {
                    cause: "symlink".to_owned(),
                });
            }
            CollectionVisit::Failed { cause } => return Ok(ReparseRootResult::Failed { cause }),
            CollectionVisit::Visited { .. } | CollectionVisit::Absent => {}
        }
        let mut after: Option<DiscussionId> = None;
        loop {
            let batch = self.rows.ids(root, after.as_ref(), ID_BATCH_SIZE)?;
            let Some(last) = batch.last().cloned() else {
                break;
            };
            for id in &batch {
                // hazard 3: Kotlin's `emptySet()` reads no entry and only probes the directory; `None` would be a full
                // read.
                let probe = self.store.read(root, id, Some(&IndexSet::new()))?;
                if !matches!(probe, EntriesRead::Present { .. })
                    && self.settle_routed(root, id)?.was_successfully_applied()
                {
                    applied = true;
                }
            }
            after = Some(last);
        }
        Ok(ReparseRootResult::Complete { applied })
    }

    /// Kotlin's visitor (DiscussionReparser.kt:74-91): whether settling `id` applied a row.
    fn visit_one(
        &self,
        root: &RootName,
        id: &DiscussionId,
        strict: bool,
    ) -> Result<bool, ReparseFailure> {
        let current_stamp = if strict {
            None
        } else {
            match self.store.stamp(root, id) {
                Ok(stamp) => stamp,
                // hazard 11: Kotlin rethrows `RootUnavailable` (:80-81) out of the visitor, to `reparseRoot`'s catch.
                Err(RootStoreError::Unavailable(unavailable)) => {
                    return Err(ReparseFailure::Unavailable(unavailable));
                }
                // D5: DiscussionReparser.kt:82 interruption arm not ported
                // hazard 11: Kotlin's catch-all (:85-86) reads any other stamp failure as no stamp, so the discussion is
                // settled.
                Err(_) => None,
            }
        };
        if let Some(current) = &current_stamp
            && !current.racy
            && self.rows.row(root, id)?.and_then(|row| row.stamp).as_ref() == Some(current)
        {
            return Ok(false);
        }
        Ok(self.settle_routed(root, id)?.was_successfully_applied())
    }

    fn require_root(&self, root: &RootName) -> Result<(), ReparseFailure> {
        if self.scope_roots.contains(root) {
            return Ok(());
        }
        // hazard 11: Kotlin's `require` throws IllegalArgumentException, outside every try here; contained as
        // `ServiceError::from` says.
        Err(ReparseFailure::Other(Box::new(
            DiscussionReparserError::NotADiscussionRoot(root.clone()),
        )))
    }

    /// Kotlin's `reparseLocked` (DiscussionReparser.kt:126-149), run under the rows write lock.
    fn reparse_locked(
        &self,
        root: &RootName,
        id: &DiscussionId,
        writer: &mut dyn DiscussionRowWriter,
    ) -> Result<ReparseOutcome, ReparseFailure> {
        let mut body = || -> Result<ReparseOutcome, ReparseFailure> {
            let before_read_stamp = self.store.stamp(root, id)?;
            let (stamp, derived) = self.full_reads.with_permit(|| {
                let mut read = self.store.read(root, id, None)?;
                let after_read_stamp = self.store.stamp(root, id)?;
                // Kotlin's `takeIf` compares the two nullable stamps, `racy` included.
                let stamp = if before_read_stamp == after_read_stamp {
                    before_read_stamp
                } else {
                    None
                };
                Ok::<_, ReparseFailure>((stamp, RowDerivation::derive(id, &mut read)))
            })?;
            let update = derived.update;
            if let RowUpdate::Unknown { cause } = update {
                return Ok(ReparseOutcome::Failed { cause });
            }
            writer.apply(root, id, &update, stamp.as_ref(), false)?;
            Ok(ReparseOutcome::Applied {
                state: update.state().unwrap_or("absent").to_owned(),
                stamp,
            })
        };
        match body() {
            Ok(outcome) => Ok(outcome),
            // hazard 11: Kotlin rethrows `RootUnavailable` (:140-141) and `DiscussionPersistenceFailure` (:142-143).
            Err(rethrown @ (ReparseFailure::Unavailable(_) | ReparseFailure::Persistence(_))) => {
                Err(rethrown)
            }
            // D5: DiscussionReparser.kt:144 interruption arm not ported
            // hazard 11: Kotlin's catch-all (:147-148) makes any other failure, here a store `Io` or `Other`, an outcome
            // with its message. Its fallback text "discussion read or apply failed" is for a failure without a message;
            // a Rust error always has one.
            Err(ReparseFailure::Other(failure)) => Ok(ReparseOutcome::Failed {
                cause: failure.to_string(),
            }),
        }
    }
}

// The Kotlin tests that call the reparser build it over `DiscussionWorld` or `DiscussionDb`, `JdbcDiscussionRows` and
// `LocalDiscussionStore`, the real adapters. These Rust-only tests run the same routing over in-crate fakes, one per catch arm; a comment
// names the Kotlin test whose flow a test follows.
#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread::{self, ThreadId};
    use std::time::Duration;

    use indexmap::IndexMap;
    use time::OffsetDateTime;

    use super::*;
    use crate::content::TreePath;
    use crate::discussion::{
        AnchorMatch, BootTombstone, CachedMatch, DiscussionRow, EntryListing, EntryName, EntryPath,
        EntryPut, EntryRow, EntryVersion, RowWriterBody, StoreWrite, Tombstone,
    };
    use crate::page::PageId;
    use crate::root::UnavailableCause;
    use crate::service::discussion_full_reads::tests::{FakeStore, full_permits_available};

    const PERSISTENCE_TEXT: &str = "discussion persistence failed";

    fn root() -> RootName {
        RootName::require("docs").unwrap()
    }

    fn archive() -> RootName {
        RootName::require("archive").unwrap()
    }

    fn discussion_id(value: u32) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }

    fn vanished() -> RootStoreError {
        RootStoreError::Unavailable(RootUnavailable {
            root: root(),
            reason: UnavailableCause::Vanished,
        })
    }

    fn io(text: &str) -> RootStoreError {
        RootStoreError::Io(std::io::Error::other(text.to_owned()))
    }

    fn persistence_failure(text: &str) -> DiscussionPersistenceFailure {
        DiscussionPersistenceFailure::new(std::io::Error::other(text.to_owned()))
    }

    /// No entries: the derivation writes an `incomplete` row.
    fn empty_read() -> EntriesRead {
        EntriesRead::Present {
            entries: Vec::new(),
            comment_count: 0,
        }
    }

    fn incomplete_update() -> RowUpdate {
        RowDerivation::derive(&discussion_id(1), &mut empty_read()).update
    }

    type StampAnswer =
        Box<dyn Fn(&DiscussionId) -> Result<Option<Stamp>, RootStoreError> + Send + Sync>;
    type ReadAnswer =
        Box<dyn Fn(&DiscussionId) -> Result<EntriesRead, RootStoreError> + Send + Sync>;
    type WalkAnswer = fn(i32) -> Result<CollectionVisit, RootStoreError>;

    /// A discussion store scripted per call: `visit` hands out `visited` and then answers `walk` with the count; `stamp`,
    /// a full `read` and an empty-set probe answer their closures and are counted. Any other call fails the test.
    struct ScriptedStore {
        visited: Vec<DiscussionId>,
        walk: WalkAnswer,
        stamp: StampAnswer,
        read: ReadAnswer,
        probe: ReadAnswer,
        visits: AtomicUsize,
        stamps: AtomicUsize,
        full_reads: AtomicUsize,
        probes: AtomicUsize,
    }

    impl ScriptedStore {
        /// Stamps are `stamp-1`, a full read has no entries, and a probe finds the directory.
        fn new() -> Self {
            Self {
                visited: Vec::new(),
                walk: |count| Ok(CollectionVisit::Visited { count }),
                stamp: Box::new(|_| Ok(Some(Stamp::new("stamp-1")))),
                read: Box::new(|_| Ok(empty_read())),
                probe: Box::new(|_| Ok(empty_read())),
                visits: AtomicUsize::new(0),
                stamps: AtomicUsize::new(0),
                full_reads: AtomicUsize::new(0),
                probes: AtomicUsize::new(0),
            }
        }

        fn visiting(mut self, ids: Vec<DiscussionId>) -> Self {
            self.visited = ids;
            self
        }

        fn walking(mut self, walk: WalkAnswer) -> Self {
            self.walk = walk;
            self
        }

        fn stamping(
            mut self,
            stamp: impl Fn(&DiscussionId) -> Result<Option<Stamp>, RootStoreError>
            + Send
            + Sync
            + 'static,
        ) -> Self {
            self.stamp = Box::new(stamp);
            self
        }

        fn reading(
            mut self,
            read: impl Fn(&DiscussionId) -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static,
        ) -> Self {
            self.read = Box::new(read);
            self
        }

        fn probing(
            mut self,
            probe: impl Fn(&DiscussionId) -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static,
        ) -> Self {
            self.probe = Box::new(probe);
            self
        }

        fn count(counter: &AtomicUsize) -> usize {
            counter.load(Ordering::SeqCst)
        }
    }

    impl DiscussionStore for ScriptedStore {
        fn visit(
            &self,
            _: &RootName,
            visitor: &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
        ) -> Result<CollectionVisit, RootStoreError> {
            let mut count = 0;
            for id in &self.visited {
                self.visits.fetch_add(1, Ordering::SeqCst);
                count += 1;
                if visitor(id, false).is_break() {
                    return Ok(CollectionVisit::Visited { count });
                }
            }
            (self.walk)(count)
        }

        fn stamp(&self, _: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
            self.stamps.fetch_add(1, Ordering::SeqCst);
            (self.stamp)(id)
        }

        fn sweep_boot_residue(
            &self,
            _: &RootName,
            _: OffsetDateTime,
            _: Duration,
        ) -> Result<Vec<BootTombstone>, RootStoreError> {
            unreachable!("sweep_boot_residue")
        }

        fn read(
            &self,
            _: &RootName,
            id: &DiscussionId,
            only: Option<&IndexSet<EntryName>>,
        ) -> Result<EntriesRead, RootStoreError> {
            match only {
                None => {
                    self.full_reads.fetch_add(1, Ordering::SeqCst);
                    (self.read)(id)
                }
                Some(only) => {
                    assert!(
                        only.is_empty(),
                        "the reparser only probes with an empty set"
                    );
                    self.probes.fetch_add(1, Ordering::SeqCst);
                    (self.probe)(id)
                }
            }
        }

        fn list_entries(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<EntryListing, RootStoreError> {
            unreachable!("list_entries")
        }

        fn create_files(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: Vec<EntryPut>,
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("create_files")
        }

        fn replace(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
            _: &[u8],
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("replace")
        }

        fn purge(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("purge")
        }

        fn restore(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            unreachable!("restore")
        }

        fn discard(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            unreachable!("discard")
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    struct Applied {
        id: DiscussionId,
        update: RowUpdate,
        stamp: Option<Stamp>,
        drop_match: bool,
    }

    #[derive(Clone, Copy)]
    enum RawFault {
        Persistence,
        Decode,
    }

    impl RawFault {
        fn error(self) -> RowReadError {
            match self {
                RawFault::Persistence => persistence_failure("fixture row read failure").into(),
                RawFault::Decode => {
                    RowReadError::Decode("fixture undecodable discussion id".into())
                }
            }
        }
    }

    /// Stands in for `JdbcDiscussionRows`: `row` answers the stamps in `stamps`, `ids` pages through `ids` in order,
    /// `write` runs its body under a lock and records the holder, and `apply` records each call. The fault fields fail
    /// their call as a SQL failure (or, for `Decode`, a stored value) would.
    #[derive(Default)]
    struct FakeRows {
        stamps: IndexMap<DiscussionId, Option<Stamp>>,
        ids: Vec<DiscussionId>,
        row_fault: Option<RawFault>,
        ids_fault: Option<RawFault>,
        fail_write: bool,
        fail_apply: bool,
        applied: Mutex<Vec<Applied>>,
        id_calls: Mutex<Vec<(Option<DiscussionId>, i32)>>,
        lock: Mutex<()>,
        holder: Mutex<Option<ThreadId>>,
        writes: AtomicUsize,
    }

    impl FakeRows {
        fn held_by_current_thread(&self) -> bool {
            *self.holder.lock().unwrap() == Some(thread::current().id())
        }

        fn applied(&self) -> Vec<Applied> {
            self.applied.lock().unwrap().clone()
        }

        fn id_calls(&self) -> Vec<(Option<DiscussionId>, i32)> {
            self.id_calls.lock().unwrap().clone()
        }
    }

    struct Writer<'a>(&'a FakeRows);

    impl DiscussionRowWriter for Writer<'_> {
        fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("truncate")
        }

        fn apply(
            &mut self,
            _: &RootName,
            id: &DiscussionId,
            update: &RowUpdate,
            stamp: Option<&Stamp>,
            drop_match: bool,
        ) -> Result<(), DiscussionPersistenceFailure> {
            assert!(
                self.0.held_by_current_thread(),
                "apply outside the write lock"
            );
            if self.0.fail_apply {
                return Err(persistence_failure("disk I/O error"));
            }
            self.0.applied.lock().unwrap().push(Applied {
                id: id.clone(),
                update: update.clone(),
                stamp: stamp.cloned(),
                drop_match,
            });
            Ok(())
        }

        fn store_match(
            &mut self,
            _: &RootName,
            _: &DiscussionId,
            _: &str,
            _: &str,
            _: &AnchorMatch,
        ) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("store_match")
        }
    }

    impl DiscussionRows for FakeRows {
        fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            if self.fail_write {
                return Err(persistence_failure("database is locked"));
            }
            let _held = self.lock.lock().unwrap();
            *self.holder.lock().unwrap() = Some(thread::current().id());
            body(&mut Writer(self));
            *self.holder.lock().unwrap() = None;
            Ok(())
        }

        fn try_write(&self, _: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
            unreachable!("the reparser writes with the blocking writer")
        }

        fn page_count(&self, _: &RootName, _: PageId) -> Result<i32, DiscussionPersistenceFailure> {
            unreachable!("page_count")
        }

        fn row(
            &self,
            root: &RootName,
            id: &DiscussionId,
        ) -> Result<Option<DiscussionRow>, RowReadError> {
            if let Some(fault) = self.row_fault {
                return Err(fault.error());
            }
            Ok(self.stamps.get(id).map(|stamp| DiscussionRow {
                root: root.clone(),
                id: id.clone(),
                state: "ok".to_owned(),
                reason: None,
                stamp: stamp.clone(),
                page_id: None,
                page_path: None,
                status: Some("open".to_owned()),
                anchor_kind: Some("quote".to_owned()),
                anchor_hash: Some("anchor".to_owned()),
                starter_key: Some("sha256:starter".to_owned()),
                created: Some(1),
                updated: Some(2),
                comment_count: 1,
                starter_kind: None,
                starter_label: None,
                quote_preview: None,
            }))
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
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            unreachable!("on_page_raw")
        }

        fn ids(
            &self,
            _: &RootName,
            after: Option<&DiscussionId>,
            limit: i32,
        ) -> Result<Vec<DiscussionId>, RowReadError> {
            self.id_calls.lock().unwrap().push((after.cloned(), limit));
            if let Some(fault) = self.ids_fault {
                return Err(fault.error());
            }
            let start = after.map_or(0, |after| {
                self.ids.iter().position(|id| id == after).unwrap() + 1
            });
            Ok(self.ids[start..]
                .iter()
                .take(usize::try_from(limit).unwrap())
                .cloned()
                .collect())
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
            _: &DiscussionId,
        ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
            unreachable!("cached")
        }
    }

    fn reparser(rows: &Arc<FakeRows>, store: &Arc<ScriptedStore>) -> DiscussionReparser {
        // The reparser takes only the permit, never a full read through the limiter, so it need not read `store`.
        DiscussionReparser::new(
            IndexSet::from([root()]),
            Arc::clone(rows) as Arc<dyn DiscussionRows>,
            Arc::clone(store) as Arc<dyn DiscussionStore>,
            Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused()))),
        )
    }

    fn applied(id: &DiscussionId, update: RowUpdate, stamp: Option<Stamp>) -> Applied {
        Applied {
            id: id.clone(),
            update,
            stamp,
            drop_match: false,
        }
    }

    fn failed_row(id: &DiscussionId, reason: &str) -> Applied {
        applied(
            id,
            RowUpdate::Failed {
                reason: reason.to_owned(),
            },
            None,
        )
    }

    fn assert_persistence(failure: &ServiceError) {
        let ServiceError::Internal(inner) = failure else {
            panic!("expected Internal, got {failure:?}");
        };
        assert!(
            inner
                .downcast_ref::<DiscussionPersistenceFailure>()
                .is_some()
        );
        assert_eq!(failure.to_string(), PERSISTENCE_TEXT);
    }

    // ---- reparse_one and reparse_locked ----

    // DiscussionReparseInterleavingTest: a re-parse reads under the row lock.
    #[test]
    fn a_re_parse_stamps_and_reads_under_the_write_lock_and_the_read_under_the_permit() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows::default());
        let full_reads = Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused())));
        let permits_at_stamp = Arc::new(Mutex::new(Vec::new()));
        let store = {
            let (stamp_rows, read_rows) = (Arc::clone(&rows), Arc::clone(&rows));
            let (stamp_reads, read_reads) = (Arc::clone(&full_reads), Arc::clone(&full_reads));
            let seen = Arc::clone(&permits_at_stamp);
            Arc::new(
                ScriptedStore::new()
                    .stamping(move |_| {
                        assert!(
                            stamp_rows.held_by_current_thread(),
                            "stamp outside the write lock"
                        );
                        seen.lock()
                            .unwrap()
                            .push(full_permits_available(&stamp_reads));
                        Ok(Some(Stamp::new("stamp-1")))
                    })
                    .reading(move |_| {
                        assert!(
                            read_rows.held_by_current_thread(),
                            "read outside the write lock"
                        );
                        assert_eq!(
                            full_permits_available(&read_reads),
                            0,
                            "read outside the permit"
                        );
                        Ok(empty_read())
                    }),
            )
        };
        let reparser = DiscussionReparser::new(
            IndexSet::from([root()]),
            Arc::clone(&rows) as Arc<dyn DiscussionRows>,
            Arc::clone(&store) as Arc<dyn DiscussionStore>,
            Arc::clone(&full_reads),
        );

        let outcome = reparser.reparse_one(&root(), &id).unwrap();

        assert_eq!(
            outcome,
            ReparseOutcome::Applied {
                state: "incomplete".to_owned(),
                stamp: Some(Stamp::new("stamp-1"))
            }
        );
        // The first stamp is taken before the permit, the second inside it.
        assert_eq!(*permits_at_stamp.lock().unwrap(), [1, 0]);
        assert_eq!(
            rows.applied(),
            [applied(
                &id,
                incomplete_update(),
                Some(Stamp::new("stamp-1"))
            )]
        );
        assert_eq!(full_permits_available(&full_reads), 1);
    }

    // DiscussionReparseInterleavingTest: a stamp taken before the read never hides a later change.
    #[test]
    fn a_stamp_that_changes_during_the_read_is_not_stored() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows::default());
        let calls = AtomicUsize::new(0);
        let store = Arc::new(ScriptedStore::new().stamping(move |_| {
            let value = if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                "before"
            } else {
                "after"
            };
            Ok(Some(Stamp::new(value)))
        }));

        let outcome = reparser(&rows, &store).reparse_one(&root(), &id).unwrap();

        assert_eq!(
            outcome,
            ReparseOutcome::Applied {
                state: "incomplete".to_owned(),
                stamp: None
            }
        );
        assert_eq!(rows.applied(), [applied(&id, incomplete_update(), None)]);
    }

    // Kotlin's `takeIf` compares the stamps whole: the same value with a different `racy` flag is a change.
    #[test]
    fn a_stamp_whose_racy_flag_changed_is_not_stored() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows::default());
        let calls = AtomicUsize::new(0);
        let store = Arc::new(ScriptedStore::new().stamping(move |_| {
            let racy = calls.fetch_add(1, Ordering::SeqCst) == 0;
            Ok(Some(Stamp {
                value: "same".to_owned(),
                racy,
            }))
        }));

        reparser(&rows, &store).reparse_one(&root(), &id).unwrap();

        assert_eq!(rows.applied()[0].stamp, None);
    }

    #[test]
    fn an_absent_discussion_applies_a_delete_reported_as_absent() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows::default());
        let store = Arc::new(
            ScriptedStore::new()
                .stamping(|_| Ok(None))
                .reading(|_| Ok(EntriesRead::Absent)),
        );

        let outcome = reparser(&rows, &store).reparse_one(&root(), &id).unwrap();

        assert_eq!(
            outcome,
            ReparseOutcome::Applied {
                state: "absent".to_owned(),
                stamp: None
            }
        );
        assert_eq!(rows.applied(), [applied(&id, RowUpdate::Delete, None)]);
    }

    // DiscussionReparser.kt:134-135: an unknown read is an outcome and writes no row.
    #[test]
    fn an_unknown_read_is_a_failed_outcome_and_applies_nothing() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows::default());
        let store = Arc::new(ScriptedStore::new().reading(|_| {
            Ok(EntriesRead::Failed {
                cause: "read failed".to_owned(),
            })
        }));

        let outcome = reparser(&rows, &store).reparse_one(&root(), &id).unwrap();

        assert_eq!(
            outcome,
            ReparseOutcome::Failed {
                cause: "read failed".to_owned()
            }
        );
        assert!(rows.applied().is_empty());
    }

    // DiscussionReparser.kt:147-148: a store failure other than a lost root is an outcome with its text.
    #[test]
    fn a_store_failure_is_a_failed_outcome_with_its_text() {
        let id = discussion_id(1);
        for store in [
            ScriptedStore::new().stamping(|_| Err(io("stat failed"))),
            ScriptedStore::new().reading(|_| Err(io("stat failed"))),
            ScriptedStore::new().reading(|_| Err(RootStoreError::Other("stat failed".into()))),
        ] {
            let (rows, store) = (Arc::new(FakeRows::default()), Arc::new(store));

            let outcome = reparser(&rows, &store).reparse_one(&root(), &id).unwrap();

            assert_eq!(
                outcome,
                ReparseOutcome::Failed {
                    cause: "stat failed".to_owned()
                }
            );
            assert!(rows.applied().is_empty());
        }
    }

    // DiscussionReparser.kt:37-38 and :140-141: a lost root is rethrown and changes no row.
    #[test]
    fn a_lost_root_is_rethrown_by_reparse_one_and_settle() {
        let id = discussion_id(1);
        for store in [
            ScriptedStore::new().stamping(|_| Err(vanished())),
            ScriptedStore::new().reading(|_| Err(vanished())),
        ] {
            let (rows, store) = (Arc::new(FakeRows::default()), Arc::new(store));
            let reparser = reparser(&rows, &store);

            let one = reparser.reparse_one(&root(), &id).unwrap_err();
            let settled = reparser.settle(&root(), &id).unwrap_err();

            assert!(matches!(one, ServiceError::RootUnavailable(_)));
            assert!(matches!(settled, ServiceError::RootUnavailable(_)));
            assert!(rows.applied().is_empty());
        }
    }

    // DiscussionReparser.kt:39-40 and :142-143: a persistence failure is rethrown, never an outcome.
    #[test]
    fn a_persistence_failure_of_the_apply_or_the_lock_is_rethrown() {
        let id = discussion_id(1);
        for rows in [
            FakeRows {
                fail_apply: true,
                ..FakeRows::default()
            },
            FakeRows {
                fail_write: true,
                ..FakeRows::default()
            },
        ] {
            let (rows, store) = (Arc::new(rows), Arc::new(ScriptedStore::new()));
            let reparser = reparser(&rows, &store);

            assert_persistence(&reparser.reparse_one(&root(), &id).unwrap_err());
            assert_persistence(&reparser.settle(&root(), &id).unwrap_err());
        }
    }

    #[test]
    fn a_root_outside_the_scope_is_refused_by_every_entry_point_before_any_call() {
        let id = discussion_id(1);
        let (rows, store) = (
            Arc::new(FakeRows::default()),
            Arc::new(ScriptedStore::new()),
        );
        let reparser = reparser(&rows, &store);

        let failures = [
            reparser.reparse_one(&archive(), &id).unwrap_err(),
            reparser.settle(&archive(), &id).unwrap_err(),
            reparser.reparse_root(&archive(), true).unwrap_err(),
        ];

        for failure in failures {
            assert_eq!(failure.to_string(), "not a discussion root: archive");
            let ServiceError::Internal(inner) = failure else {
                panic!("expected Internal");
            };
            assert_eq!(
                inner.downcast_ref::<DiscussionReparserError>(),
                Some(&DiscussionReparserError::NotADiscussionRoot(archive()))
            );
        }
        assert_eq!(rows.writes.load(Ordering::SeqCst), 0);
        assert_eq!(ScriptedStore::count(&store.stamps), 0);
        assert_eq!(ScriptedStore::count(&store.visits), 0);
    }

    // ---- settle ----

    #[test]
    fn settle_returns_the_first_applied_outcome_after_one_write() {
        let id = discussion_id(1);
        let (rows, store) = (
            Arc::new(FakeRows::default()),
            Arc::new(ScriptedStore::new()),
        );

        let outcome = reparser(&rows, &store).settle(&root(), &id).unwrap();

        assert!(outcome.was_successfully_applied());
        assert_eq!(rows.writes.load(Ordering::SeqCst), 1);
    }

    // DiscussionReparser.kt:53-60: the second failure is applied as a `failed` row with no stamp.
    #[test]
    fn settle_records_a_second_failure_as_a_failed_row() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows::default());
        let store = Arc::new(ScriptedStore::new().reading(|_| {
            Ok(EntriesRead::Failed {
                cause: "read failed".to_owned(),
            })
        }));

        let outcome = reparser(&rows, &store).settle(&root(), &id).unwrap();

        assert_eq!(
            outcome,
            ReparseOutcome::Applied {
                state: "failed".to_owned(),
                stamp: None
            }
        );
        assert!(!outcome.was_successfully_applied());
        assert_eq!(rows.applied(), [failed_row(&id, "read failed")]);
        assert_eq!(rows.writes.load(Ordering::SeqCst), 2);
        assert_eq!(ScriptedStore::count(&store.full_reads), 2);
    }

    #[test]
    fn settle_applies_a_retry_that_succeeds() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows::default());
        let reads = AtomicUsize::new(0);
        let store = Arc::new(ScriptedStore::new().reading(move |_| {
            if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(EntriesRead::Failed {
                    cause: "retry read failed".to_owned(),
                })
            } else {
                Ok(empty_read())
            }
        }));

        let outcome = reparser(&rows, &store).settle(&root(), &id).unwrap();

        assert_eq!(
            outcome,
            ReparseOutcome::Applied {
                state: "incomplete".to_owned(),
                stamp: Some(Stamp::new("stamp-1"))
            }
        );
        assert_eq!(
            rows.applied(),
            [applied(
                &id,
                incomplete_update(),
                Some(Stamp::new("stamp-1"))
            )]
        );
    }

    // `settle` has no catch: a failure writing the `failed` row leaves it.
    #[test]
    fn settle_rethrows_a_failed_write_of_the_failed_row() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows {
            fail_apply: true,
            ..FakeRows::default()
        });
        let store = Arc::new(ScriptedStore::new().reading(|_| {
            Ok(EntriesRead::Failed {
                cause: "read failed".to_owned(),
            })
        }));

        assert_persistence(&reparser(&rows, &store).settle(&root(), &id).unwrap_err());
        assert_eq!(rows.writes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn with_rows_write_runs_the_block_under_the_write_lock() {
        let (rows, store) = (
            Arc::new(FakeRows::default()),
            Arc::new(ScriptedStore::new()),
        );
        let held: Result<bool, DiscussionPersistenceFailure> =
            reparser(&rows, &store).with_rows_write(|_| Ok(rows.held_by_current_thread()));
        assert!(held.unwrap());

        let failing = Arc::new(FakeRows {
            fail_write: true,
            ..FakeRows::default()
        });
        let failed: Result<(), DiscussionPersistenceFailure> =
            reparser(&failing, &store).with_rows_write(|_| Ok(()));
        assert_eq!(failed.unwrap_err().to_string(), PERSISTENCE_TEXT);
    }

    // ---- reparse_root ----

    #[test]
    fn a_rescan_skips_a_discussion_whose_stored_stamp_is_current_and_settles_the_rest() {
        let (current, changed) = (discussion_id(1), discussion_id(2));
        let rows = Arc::new(FakeRows {
            stamps: IndexMap::from([
                (current.clone(), Some(Stamp::new("stamp-1"))),
                (changed.clone(), Some(Stamp::new("old"))),
            ]),
            ids: vec![current.clone(), changed.clone()],
            ..FakeRows::default()
        });
        let store = Arc::new(ScriptedStore::new().visiting(vec![current.clone(), changed.clone()]));

        let result = reparser(&rows, &store)
            .reparse_root(&root(), false)
            .unwrap();

        assert_eq!(result, ReparseRootResult::Complete { applied: true });
        assert_eq!(
            rows.applied(),
            [applied(
                &changed,
                incomplete_update(),
                Some(Stamp::new("stamp-1"))
            )]
        );
        // Both rows' directories are present, so the row pass settles nothing.
        assert_eq!(ScriptedStore::count(&store.probes), 2);
        assert_eq!(ScriptedStore::count(&store.full_reads), 1);
    }

    // DiscussionReparseInterleavingTest: a racy stamp is stored null and re-parsed on the next rescan.
    #[test]
    fn a_racy_stamp_is_settled_even_when_the_row_holds_it() {
        let id = discussion_id(1);
        let racy = Stamp {
            value: "stamp-1".to_owned(),
            racy: true,
        };
        let rows = Arc::new(FakeRows {
            stamps: IndexMap::from([(id.clone(), Some(racy.clone()))]),
            ..FakeRows::default()
        });
        let store = Arc::new(
            ScriptedStore::new()
                .visiting(vec![id.clone()])
                .stamping(move |_| Ok(Some(racy.clone()))),
        );

        let result = reparser(&rows, &store)
            .reparse_root(&root(), false)
            .unwrap();

        assert_eq!(result, ReparseRootResult::Complete { applied: true });
        assert_eq!(ScriptedStore::count(&store.full_reads), 1);
    }

    // DiscussionReparseInterleavingTest: strict recovery re-reads every id and never trusts stamps.
    #[test]
    fn a_strict_rescan_settles_every_discussion_without_reading_its_row() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows {
            stamps: IndexMap::from([(id.clone(), Some(Stamp::new("stamp-1")))]),
            row_fault: Some(RawFault::Decode),
            ..FakeRows::default()
        });
        let store = Arc::new(ScriptedStore::new().visiting(vec![id.clone()]));

        let result = reparser(&rows, &store).reparse_root(&root(), true).unwrap();

        assert_eq!(result, ReparseRootResult::Complete { applied: true });
        // Only `reparse_locked`'s two stamps: the visitor reads none, so the faulty `row` is never asked.
        assert_eq!(ScriptedStore::count(&store.stamps), 2);
    }

    // DiscussionReparseInterleavingTest: a stamp failure in a rescan settles the id. Kotlin also asserts the JDBC row
    // keeps its page id, which is the adapter's.
    #[test]
    fn a_stamp_failure_in_a_rescan_settles_the_id_into_a_failed_row() {
        let id = discussion_id(1);
        // Kotlin's catch-all (:85-86) takes every non-root-loss failure, so both store classes settle the id.
        let faults: [fn() -> RootStoreError; 2] = [
            || io("stat failed"),
            || RootStoreError::Other("stat failed".into()),
        ];
        for fault in faults {
            let rows = Arc::new(FakeRows {
                stamps: IndexMap::from([(id.clone(), Some(Stamp::new("old")))]),
                ids: vec![id.clone()],
                ..FakeRows::default()
            });
            let store = Arc::new(
                ScriptedStore::new()
                    .visiting(vec![id.clone()])
                    .stamping(move |_| Err(fault()))
                    .reading(|_| {
                        Ok(EntriesRead::Failed {
                            cause: "read failed".to_owned(),
                        })
                    }),
            );

            let result = reparser(&rows, &store)
                .reparse_root(&root(), false)
                .unwrap();

            assert_eq!(result, ReparseRootResult::Complete { applied: false });
            assert_eq!(ScriptedStore::count(&store.stamps), 3);
            assert_eq!(rows.applied(), [failed_row(&id, "stat failed")]);
        }
    }

    // DiscussionReparseInterleavingTest: a present pass two probe is never a delete.
    #[test]
    fn a_row_whose_directory_is_present_is_never_settled_by_the_row_pass() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows {
            ids: vec![id.clone()],
            ..FakeRows::default()
        });
        let store = Arc::new(ScriptedStore::new().walking(|_| Ok(CollectionVisit::Absent)));

        let result = reparser(&rows, &store).reparse_root(&root(), true).unwrap();

        assert_eq!(result, ReparseRootResult::Complete { applied: false });
        assert_eq!(ScriptedStore::count(&store.full_reads), 0);
        assert!(rows.applied().is_empty());
    }

    #[test]
    fn a_row_whose_directory_is_gone_is_settled_by_the_row_pass() {
        let id = discussion_id(1);
        let rows = Arc::new(FakeRows {
            ids: vec![id.clone()],
            ..FakeRows::default()
        });
        let store = Arc::new(
            ScriptedStore::new()
                .walking(|_| Ok(CollectionVisit::Absent))
                .stamping(|_| Ok(None))
                .reading(|_| Ok(EntriesRead::Absent))
                .probing(|_| Ok(EntriesRead::Absent)),
        );

        let result = reparser(&rows, &store)
            .reparse_root(&root(), false)
            .unwrap();

        assert_eq!(result, ReparseRootResult::Complete { applied: true });
        assert_eq!(rows.applied(), [applied(&id, RowUpdate::Delete, None)]);
    }

    #[test]
    fn the_row_pass_pages_through_every_batch_of_five_hundred() {
        let ids: Vec<DiscussionId> = (1..=501).map(discussion_id).collect();
        let rows = Arc::new(FakeRows {
            ids: ids.clone(),
            ..FakeRows::default()
        });
        let store = Arc::new(ScriptedStore::new().walking(|_| Ok(CollectionVisit::Absent)));

        let result = reparser(&rows, &store).reparse_root(&root(), true).unwrap();

        assert_eq!(result, ReparseRootResult::Complete { applied: false });
        assert_eq!(
            rows.id_calls(),
            [
                (None, 500),
                (Some(ids[499].clone()), 500),
                (Some(ids[500].clone()), 500)
            ]
        );
        assert_eq!(ScriptedStore::count(&store.probes), 501);
    }

    // DiscussionReparser.kt:92-94: a symlinked or failed walk is an outcome, logged by no one, and skips the row pass.
    #[test]
    fn a_symlinked_or_failed_walk_is_a_failed_result_and_skips_the_row_pass() {
        let walks: [(WalkAnswer, &str); 2] = [
            (|_| Ok(CollectionVisit::Symlinked), "symlink"),
            (
                |_| {
                    Ok(CollectionVisit::Failed {
                        cause: "walk failed".to_owned(),
                    })
                },
                "walk failed",
            ),
        ];
        for (walk, cause) in walks {
            let rows = Arc::new(FakeRows {
                ids: vec![discussion_id(1)],
                ..FakeRows::default()
            });
            let store = Arc::new(ScriptedStore::new().walking(walk));

            let result = reparser(&rows, &store).reparse_root(&root(), true).unwrap();

            assert_eq!(
                result,
                ReparseRootResult::Failed {
                    cause: cause.to_owned()
                }
            );
            assert!(rows.id_calls().is_empty());
        }
    }

    // Kotlin's throw out of the visitor: a visitor failure stops the walk and skips the walk-result check and the row
    // pass, and the store's `Visited` answer is ignored.
    #[test]
    fn a_visitor_failure_stops_the_walk_and_skips_the_row_pass() {
        let (first, second, third) = (discussion_id(1), discussion_id(2), discussion_id(3));
        let rows = Arc::new(FakeRows {
            row_fault: Some(RawFault::Decode),
            ids: vec![first.clone()],
            ..FakeRows::default()
        });
        let store = Arc::new(ScriptedStore::new().visiting(vec![first, second, third]));

        let result = reparser(&rows, &store)
            .reparse_root(&root(), false)
            .unwrap();

        assert_eq!(
            result,
            ReparseRootResult::Failed {
                cause: "fixture undecodable discussion id".to_owned()
            }
        );
        assert_eq!(ScriptedStore::count(&store.visits), 1);
        assert!(rows.id_calls().is_empty());
        assert!(rows.applied().is_empty());
    }

    #[test]
    fn a_lost_root_in_the_visitor_or_the_walk_leaves_reparse_root() {
        let id = discussion_id(1);
        // The visitor's own stamp is the only one when it fails: Kotlin rethrows from the visitor (:80-81) before
        // `settle` could stamp again. `None` leaves the count unchecked.
        let stores = [
            (
                ScriptedStore::new()
                    .visiting(vec![id.clone()])
                    .stamping(|_| Err(vanished())),
                Some(1),
            ),
            (
                ScriptedStore::new()
                    .visiting(vec![id.clone()])
                    .reading(|_| Err(vanished())),
                None,
            ),
            (ScriptedStore::new().walking(|_| Err(vanished())), Some(0)),
        ];
        for (store, stamps) in stores {
            let rows = Arc::new(FakeRows {
                ids: vec![id.clone()],
                ..FakeRows::default()
            });
            let store = Arc::new(store);

            let failure = reparser(&rows, &store)
                .reparse_root(&root(), false)
                .unwrap_err();

            assert!(matches!(failure, ServiceError::RootUnavailable(_)));
            assert!(rows.id_calls().is_empty());
            assert!(rows.applied().is_empty());
            if let Some(stamps) = stamps {
                assert_eq!(ScriptedStore::count(&store.stamps), stamps);
            }
        }
    }

    // `reparseRoot` has no persistence arm: unlike `reparseOne` and `settle`, it makes a persistence failure an outcome.
    #[test]
    fn a_persistence_failure_inside_reparse_root_is_a_failed_result() {
        let id = discussion_id(1);
        let settle_fails = Arc::new(FakeRows {
            fail_apply: true,
            ..FakeRows::default()
        });
        let ids_fail = Arc::new(FakeRows {
            ids_fault: Some(RawFault::Persistence),
            ..FakeRows::default()
        });
        let row_fails = Arc::new(FakeRows {
            row_fault: Some(RawFault::Persistence),
            ..FakeRows::default()
        });
        let visiting = || Arc::new(ScriptedStore::new().visiting(vec![id.clone()]));
        let cases = [
            (settle_fails, visiting()),
            (ids_fail, Arc::new(ScriptedStore::new())),
            (row_fails, visiting()),
        ];
        for (rows, store) in cases {
            let result = reparser(&rows, &store)
                .reparse_root(&root(), false)
                .unwrap();

            assert_eq!(
                result,
                ReparseRootResult::Failed {
                    cause: PERSISTENCE_TEXT.to_owned()
                }
            );
        }
    }

    // DiscussionReparser.kt:113-115: any other failure of the walk or the row pass is an outcome with its text.
    #[test]
    fn a_store_failure_of_the_walk_or_the_probe_is_a_failed_result_with_its_text() {
        let id = discussion_id(1);
        let cases = [
            (
                FakeRows::default(),
                ScriptedStore::new().walking(|_| Err(io("EIO"))),
                "EIO",
            ),
            (
                FakeRows {
                    ids: vec![id.clone()],
                    ..FakeRows::default()
                },
                ScriptedStore::new().probing(|_| Err(io("EIO"))),
                "EIO",
            ),
            (
                FakeRows {
                    ids_fault: Some(RawFault::Decode),
                    ..FakeRows::default()
                },
                ScriptedStore::new(),
                "fixture undecodable discussion id",
            ),
        ];
        for (rows, store, cause) in cases {
            let (rows, store) = (Arc::new(rows), Arc::new(store));
            let result = reparser(&rows, &store)
                .reparse_root(&root(), false)
                .unwrap();

            assert_eq!(
                result,
                ReparseRootResult::Failed {
                    cause: cause.to_owned()
                }
            );
        }
    }

    // Each `From` sends a failure to the arm Kotlin catches it in.
    #[test]
    fn each_failure_converts_to_the_arm_kotlin_catches_it_in() {
        assert!(matches!(
            ReparseFailure::from(vanished()),
            ReparseFailure::Unavailable(_)
        ));
        assert!(matches!(
            ReparseFailure::from(io("EIO")),
            ReparseFailure::Other(_)
        ));
        assert!(matches!(
            ReparseFailure::from(RawFault::Persistence.error()),
            ReparseFailure::Persistence(_)
        ));
        assert!(matches!(
            ReparseFailure::from(RawFault::Decode.error()),
            ReparseFailure::Other(_)
        ));
        assert!(matches!(
            ServiceError::from(ReparseFailure::from(vanished())),
            ServiceError::RootUnavailable(_)
        ));
        assert_persistence(&ServiceError::from(ReparseFailure::from(
            persistence_failure("disk I/O error"),
        )));
        let other = ServiceError::from(ReparseFailure::from(io("EIO")));
        assert!(matches!(other, ServiceError::Internal(_)));
        assert_eq!(other.to_string(), "EIO");
    }
}
