//! Port of `server/src/main/kotlin/com/plainbase/domain/service/AnchorMatches.kt`.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use indexmap::IndexSet;

use super::rebuild_scheduler::source_chain;
use crate::discussion::{
    AnchorMatch, DiscussionAssembly, DiscussionId, DiscussionRead, DiscussionRecord, DiscussionRow,
    DiscussionRows, DiscussionStore, EntryName, PageBytes, Reanchor, Stored, UnreadableReason,
    effective_anchor,
};
use crate::page::PageId;
use crate::root::RootName;
use crate::service::{
    DiscussionFullReads, DiscussionReadFailed, DiscussionSyncState, DiscussionSyncStateError,
    RootStoreError, ServiceError,
};

/// Kotlin defaults `page_hash` to null; every construction here writes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionAnchorMatch {
    pub page_id: PageId,
    pub id: DiscussionId,
    pub r#match: AnchorMatch,
    pub page_hash: Option<String>,
}

/// The anchor matches of one page's discussions: from the discussions.db match cache while the root is synced and the
/// cached entry is current, otherwise re-anchored against the page bytes and written back to the cache.
pub struct AnchorMatches {
    rows: Arc<dyn DiscussionRows>,
    discussions: Arc<dyn DiscussionStore>,
    full_reads: Arc<DiscussionFullReads>,
    sync: Arc<DiscussionSyncState>,
    // hazard 12: Kotlin's `AtomicInteger` counters (AnchorMatches.kt:20, :31-33), sequentially consistent like a
    // volatile; `SeqCst` keeps that. hazard 14: `incrementAndGet` wraps on overflow, as `fetch_add` does.
    hit_count: AtomicI32,
    computation_count: AtomicI32,
    page_read_count: AtomicI32,
}

impl AnchorMatches {
    pub fn new(
        rows: Arc<dyn DiscussionRows>,
        discussions: Arc<dyn DiscussionStore>,
        full_reads: Arc<DiscussionFullReads>,
        sync: Arc<DiscussionSyncState>,
    ) -> Self {
        Self {
            rows,
            discussions,
            full_reads,
            sync,
            hit_count: AtomicI32::new(0),
            computation_count: AtomicI32::new(0),
            page_read_count: AtomicI32::new(0),
        }
    }

    pub fn hits(&self) -> i32 {
        self.hit_count.load(Ordering::SeqCst)
    }

    pub fn computations(&self) -> i32 {
        self.computation_count.load(Ordering::SeqCst)
    }

    pub fn page_reads(&self) -> i32 {
        self.page_read_count.load(Ordering::SeqCst)
    }

    /// The matches of `page_rows` on the page `page_id`, whose current content hash is `content_hash`. `bytes` is called
    /// at most once, and only when some quote row misses the cache.
    ///
    /// Lock trace: no lock of this type exists. `sync` takes its own short per-root lock per call. The narrowed read
    /// permit covers only the marker read and its assembly (`read_marker`). The rows write lock, when `try_writing` gets
    /// it, covers only `store_match`, and is released before `sync.enter`, whose attached callback runs on this thread
    /// with nothing of this type held. `bytes` runs with nothing held.
    // hazard 11: Kotlin throws `RootUnavailable` and `DiscussionReadFailed` from `readMarker` and from the caller's `bytes`
    // (DiscussionReadProjection.kt:259-260). Its one caller, DiscussionReadProjection.kt:247, catches neither, so they reach
    // `guarded` (RouteSupport.kt:401 answers 503 `root_unavailable`, :453 answers 503 `content_unreadable`) and MCP's
    // `catchingDiscussionErrors` (PlainbaseMcpServer.kt:219-226). Here they are the matching `ServiceError` variants.
    pub fn for_page(
        &self,
        root: &RootName,
        page_id: PageId,
        content_hash: &str,
        page_rows: &[DiscussionRow],
        bytes: impl FnOnce() -> Result<PageBytes, ServiceError>,
    ) -> Result<Vec<DiscussionAnchorMatch>, ServiceError> {
        in_scope(self.sync.current(root));
        let mut result = Vec::with_capacity(page_rows.len());
        let mut misses = Vec::new();
        for row in page_rows {
            if row.root != *root || row.state != "ok" {
                continue;
            }
            match row.anchor_kind.as_deref() {
                Some("page") => result.push(DiscussionAnchorMatch {
                    page_id,
                    id: row.id.clone(),
                    r#match: AnchorMatch::PageLevel,
                    page_hash: None,
                }),
                Some("quote") => {
                    // Asked per row: a cache failure on an earlier row makes the later ones skip the cache.
                    let cached = if in_scope(self.sync.is_unsynced(root)) {
                        None
                    } else {
                        match self.rows.cached(root, &row.id) {
                            Ok(cached) => cached,
                            // D5: AnchorMatches.kt:59 interruption arm not ported
                            // hazard 11 and hazard 12: that arm (:59) restores the thread's interrupt flag (:60) and
                            // rethrows (:61); Rust threads have none.
                            // hazard 11: Kotlin's catch-all (:62-64) marks the root unsynced with the failure's message
                            // and falls back to a cache miss. Its fallback text "discussion anchor cache query failed" is
                            // for a failure without a message; a persistence failure always has one.
                            Err(failure) => {
                                in_scope(self.sync.enter(root, &failure.to_string()));
                                None
                            }
                        }
                    };
                    match cached {
                        Some(cached)
                            if Some(cached.anchor_hash.as_str()) == row.anchor_hash.as_deref()
                                && cached.page_hash == content_hash =>
                        {
                            self.hit_count.fetch_add(1, Ordering::SeqCst);
                            result.push(DiscussionAnchorMatch {
                                page_id,
                                id: row.id.clone(),
                                r#match: cached.r#match,
                                page_hash: Some(cached.page_hash),
                            });
                        }
                        _ => misses.push(row),
                    }
                }
                _ => {}
            }
        }
        if misses.is_empty() {
            return Ok(result);
        }

        self.page_read_count.fetch_add(1, Ordering::SeqCst);
        let page = bytes()?;
        for row in misses {
            let Some(marker) = self.read_marker(root, &row.id)? else {
                continue;
            };
            let fields = marker.value.fields();
            let matched = Reanchor::r#match(
                &effective_anchor(&fields.anchor, fields.reattachment.as_ref()),
                page.page(),
            );
            self.computation_count.fetch_add(1, Ordering::SeqCst);
            // `Ok(None)` is a busy write lock: the cache write is skipped, as Kotlin's `tryWriting` returns null.
            // hazard 12: Kotlin's `tryLock` on the `ReentrantLock` (DiscussionDb.kt:24, :53) also succeeds for a thread
            // that already holds it, where a non-reentrant lock answers busy. No caller holds the rows write lock here:
            // the one caller, DiscussionReadProjection.kt:247, is a request-path read.
            let stored = self.rows.try_writing(|writer| {
                writer.store_match(root, &row.id, &marker.version.token, page.hash(), &matched)
            });
            // D5: AnchorMatches.kt:88 interruption arm not ported
            // hazard 11 and hazard 12: that arm (:88) restores the thread's interrupt flag (:89) and rethrows (:90); Rust
            // threads have none.
            // hazard 11: Kotlin's catch-all (:91-95) logs the failure, marks the root unsynced with its message and still
            // serves the computed match. Its fallback text "discussion match cache write failed" is for a failure without
            // a message; a persistence failure always has one.
            if let Err(failure) = stored {
                tracing::warn!(
                    error = %source_chain(&failure),
                    "discussion match cache write failed for root {}, discussion {}",
                    root.value(),
                    row.id.value()
                );
                in_scope(self.sync.enter(root, &failure.to_string()));
            }
            result.push(DiscussionAnchorMatch {
                page_id,
                id: row.id.clone(),
                r#match: matched,
                page_hash: Some(page.hash().to_owned()),
            });
        }
        Ok(result)
    }

    fn read_marker(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<Stored<DiscussionRecord>>, ServiceError> {
        // D5: AnchorMatches.kt:116 interruption arm not ported
        // hazard 11 and hazard 12: that arm (:116) catches an interrupted permit wait or read, restores the thread's
        // interrupt flag (:117) and rethrows (:118); Rust threads have none, and `with_narrowed` cannot be interrupted.
        let assembled = self.full_reads.with_narrowed(|| {
            // hazard 3: Kotlin's `setOf(EntryName.Marker)` (:106) has one element, so no order to keep.
            let only = IndexSet::from([EntryName::Marker]);
            let mut read = match self.discussions.read(root, id, Some(&only)) {
                Ok(read) => read,
                // hazard 11: Kotlin rethrows `RootUnavailable` (:107-108); contained as on `for_page`.
                Err(RootStoreError::Unavailable(unavailable)) => return Err(unavailable.into()),
                // D5: AnchorMatches.kt:109 interruption arm not ported
                // hazard 11: Kotlin's catch-all (:111-112) throws `DiscussionReadFailed` with the failure's message and
                // no cause; contained as on `for_page`. Its fallback text "anchor marker read failed" is for a failure
                // without a message; a Rust error always has one.
                Err(failure) => {
                    return Err(DiscussionReadFailed::new(root.clone(), failure.to_string()).into());
                }
            };
            Ok::<_, ServiceError>(DiscussionAssembly::assemble(
                id,
                &mut read,
                &|_| false,
                &mut |_| {},
            ))
        })?;
        match assembled {
            DiscussionRead::Ok { files } => Ok(Some(files.marker)),
            // hazard 11: Kotlin throws `DiscussionReadFailed` (:122-125), contained as on `for_page`. The reason is
            // fixed, not the read's cause.
            DiscussionRead::Failed { .. } => Err(marker_unavailable(root, id)),
            DiscussionRead::Unreadable(unreadable) => {
                if unreadable.reason == UnreadableReason::Symlink
                    && unreadable.entry == EntryName::Marker.file_name()
                {
                    // hazard 11: thrown at :128 and contained as at :122.
                    return Err(marker_unavailable(root, id));
                }
                Ok(None)
            }
            DiscussionRead::Absent | DiscussionRead::Incomplete { .. } => Ok(None),
        }
    }
}

fn marker_unavailable(root: &RootName, id: &DiscussionId) -> ServiceError {
    DiscussionReadFailed::new(
        root.clone(),
        format!("anchor marker unavailable for {}", id.value()),
    )
    .into()
}

/// A sync-state answer for a root that must be in the scope.
// hazard 11: Kotlin's refusal is an IllegalArgumentException from the `current` call at AnchorMatches.kt:46, outside every
// try. DiscussionReadProjection.kt:247 and GuardedDiscussionFacade do not catch it, so it reaches the StatusPages catch-all
// 500 (KtorServer.kt:605), and MCP's `catchingDiscussionErrors` answers it `internal`, as each edge answers a panic. It
// marks a bug, so this panics with the same message. The later `isUnsynced` and `enter` calls cannot refuse: the scope
// never changes and `current` already passed for the same root.
fn in_scope<T>(answer: Result<T, DiscussionSyncStateError>) -> T {
    answer.unwrap_or_else(|refused| panic!("{refused}"))
}

// DiscussionAnchorMatchesTest builds its world over the real adapters `DiscussionDb`, `JdbcDiscussionRows` and
// `LocalDiscussionStore`. Three of its tests read nothing from those adapters that the fakes below cannot give exactly, and are ported by name.
// The others are Rust-only tests over the fakes, each naming the Kotlin test whose flow it follows.
#[cfg(test)]
pub(super) mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::thread::{self, ThreadId};

    use time::{Date, Month, OffsetDateTime};

    use super::*;
    use crate::content::TreePath;
    use crate::discussion::{
        Actor, Anchor, AnchorSelection, Author, AuthorKind, CachedMatch, DiscussionCodec,
        DiscussionPersistenceFailure, DiscussionRecordFields, DiscussionRowWriter,
        DiscussionStatus, EntriesRead, EntryRow, EntryVersion, FrontmatterExtras, MatchRange,
        PageRef, Quote, QuoteCapture, RawEntry, RowReadError, RowUpdate, RowWriterBody, Stamp,
        Symlinked,
    };
    use crate::principal::SubjectKey;
    use crate::root::UnavailableCause;
    use crate::service::discussion_full_reads::tests::FakeStore;
    use crate::service::{CitationFactory, RootSync, RootUnavailable};

    const RAW: &[u8] = b"A quote in the page";
    const MARKER_VERSION: &str = "marker-v1";
    const PERSISTENCE_TEXT: &str = "discussion persistence failed";

    fn root() -> RootName {
        RootName::require("docs").unwrap()
    }

    fn page() -> PageId {
        PageId::require("01900000-0000-4000-8000-000000000001").unwrap()
    }

    /// Kotlin's `discussionId(value)` in DiscussionAnchorMatchesTest.
    fn discussion_id(value: u32) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }

    fn content_hash(raw: &[u8]) -> String {
        CitationFactory.content_hash(raw)
    }

    fn page_bytes(raw: &[u8]) -> PageBytes {
        PageBytes::of(raw.to_vec(), Vec::new())
    }

    fn exact(start: usize, end: usize) -> AnchorMatch {
        AnchorMatch::Exact {
            range: MatchRange {
                byte_start: start,
                byte_end: end,
            },
        }
    }

    /// Kotlin's `quoteMarker(id, hash, raw, text)`: a narrowed quote of `text` in `raw`, anchored to `hash`.
    fn quote_marker(id: &DiscussionId, hash: &str, raw: &[u8], text: &str) -> Vec<u8> {
        let start = raw
            .windows(text.len())
            .position(|window| window == text.as_bytes())
            .unwrap();
        let capture = QuoteCapture::at(
            raw,
            start,
            start + text.len(),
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
            id: id.clone(),
            page: PageRef {
                page_id: page(),
                path: TreePath::require("guide.md").unwrap(),
            },
            status: DiscussionStatus::Open,
            created,
            started_by: Author {
                actor: Actor {
                    subject: SubjectKey::new("issuer", "starter").unwrap(),
                    label: "Starter".to_owned(),
                },
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor: Anchor::Quote(Quote {
                content_hash: hash.to_owned(),
                commit: None,
                capture,
            }),
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap();
        DiscussionCodec::encode_discussion(&record).unwrap()
    }

    /// The marker read the store answers: the marker of `quote_marker` under `version`.
    fn marker_read(
        id: &DiscussionId,
        hash: &str,
        version: &str,
    ) -> Result<EntriesRead, RootStoreError> {
        Ok(EntriesRead::Present {
            entries: vec![RawEntry::new(
                EntryName::Marker,
                quote_marker(id, hash, RAW, "quote"),
                EntryVersion {
                    token: version.to_owned(),
                },
                true,
                None,
            )],
            comment_count: 0,
        })
    }

    /// A store whose every marker read answers the marker of `id` anchored to the hash of `RAW`, at `MARKER_VERSION`.
    fn marker_store(id: &DiscussionId) -> Arc<FakeStore> {
        let id = id.clone();
        Arc::new(FakeStore::new(
            move || marker_read(&id, &content_hash(RAW), MARKER_VERSION),
            || unreachable!("anchor matching never reads a stamp"),
        ))
    }

    /// The row `SyncedDiscussionIndex.publish` derives for a quote marker: state `ok` and the marker version as its
    /// anchor hash.
    fn quote_row(id: &DiscussionId) -> DiscussionRow {
        DiscussionRow {
            root: root(),
            id: id.clone(),
            state: "ok".to_owned(),
            reason: None,
            stamp: None,
            page_id: Some(page()),
            page_path: Some(TreePath::require("guide.md").unwrap()),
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

    #[derive(Debug, Clone, PartialEq)]
    struct StoredMatch {
        id: DiscussionId,
        anchor_hash: String,
        page_hash: String,
        matched: AnchorMatch,
    }

    /// Stands in for `JdbcDiscussionRows`: `cached` reads back the latest `store_match`. `cached_fault` and
    /// `try_write_fault` fail those calls as a SQL failure would; `busy` makes `try_write` find the lock taken.
    #[derive(Default)]
    pub(crate) struct FakeRows {
        stored: Mutex<Vec<StoredMatch>>,
        holder: Mutex<Option<ThreadId>>,
        cache_reads: AtomicUsize,
        cached_fault: bool,
        try_write_fault: bool,
        busy: bool,
    }

    impl FakeRows {
        fn stored(&self) -> Vec<StoredMatch> {
            self.stored.lock().unwrap().clone()
        }

        fn cached_now(&self, id: &DiscussionId) -> Option<CachedMatch> {
            self.stored
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|stored| stored.id == *id)
                .map(|stored| CachedMatch {
                    anchor_hash: stored.anchor_hash.clone(),
                    page_hash: stored.page_hash.clone(),
                    r#match: stored.matched.clone(),
                })
        }

        fn run(&self, body: RowWriterBody<'_>) {
            *self.holder.lock().unwrap() = Some(thread::current().id());
            body(&mut Recorder(self));
            *self.holder.lock().unwrap() = None;
        }
    }

    struct Recorder<'a>(&'a FakeRows);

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
            self.0.stored.lock().unwrap().push(StoredMatch {
                id: id.clone(),
                anchor_hash: anchor_hash.to_owned(),
                page_hash: page_hash.to_owned(),
                matched: r#match.clone(),
            });
            Ok(())
        }
    }

    impl DiscussionRows for FakeRows {
        fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
            self.run(body);
            Ok(())
        }

        fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
            if self.try_write_fault {
                return Err(persistence_failure("cache write failed"));
            }
            if self.busy {
                return Ok(false);
            }
            self.run(body);
            Ok(true)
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
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            unreachable!("on_page_raw")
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
            self.cache_reads.fetch_add(1, Ordering::SeqCst);
            if self.cached_fault {
                return Err(persistence_failure("fixture cache read failure"));
            }
            Ok(self.cached_now(id))
        }
    }

    struct World {
        rows: Arc<FakeRows>,
        store: Arc<FakeStore>,
        sync: Arc<DiscussionSyncState>,
    }

    impl World {
        fn new(rows: FakeRows, store: Arc<FakeStore>) -> Self {
            Self {
                rows: Arc::new(rows),
                store,
                sync: Arc::new(DiscussionSyncState::new([root()])),
            }
        }

        fn matches(&self) -> AnchorMatches {
            AnchorMatches::new(
                Arc::clone(&self.rows) as Arc<dyn DiscussionRows>,
                Arc::clone(&self.store) as Arc<dyn DiscussionStore>,
                Arc::new(DiscussionFullReads::new(
                    Arc::clone(&self.store) as Arc<dyn DiscussionStore>
                )),
                Arc::clone(&self.sync),
            )
        }
    }

    fn unsynced(cause: &str) -> RootSync {
        RootSync::Unsynced {
            generation: 1,
            cause: cause.to_owned(),
        }
    }

    // ---- ported by name ----

    // Kotlin asserts the refusal message by equality (DiscussionAnchorMatchesTest.kt:315), so this compares the whole
    // panic payload rather than a `should_panic` substring.
    #[test]
    fn a_non_scope_root_is_refused_by_the_anchor_matcher() {
        let world = World::new(FakeRows::default(), Arc::new(FakeStore::unused()));
        let matches = world.matches();
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            matches.for_page(
                &RootName::require("archive").unwrap(),
                page(),
                "hash",
                &[],
                || panic!("a non-scope root should be rejected before reading page bytes"),
            )
        }))
        .unwrap_err();
        assert_eq!(
            refused.downcast_ref::<String>().map(String::as_str),
            Some("not a discussion root: archive")
        );
    }

    #[test]
    fn a_failed_marker_read_in_a_match_throws() {
        let id = discussion_id(4);
        let store = Arc::new(FakeStore::new(
            || {
                Ok(EntriesRead::Failed {
                    cause: "marker failed".to_owned(),
                })
            },
            || unreachable!("anchor matching never reads a stamp"),
        ));
        let world = World::new(FakeRows::default(), store);
        let hash = content_hash(RAW);

        let failure = world
            .matches()
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap_err();

        assert!(matches!(failure, ServiceError::DiscussionReadFailed(_)));
        assert_eq!(
            failure.to_string(),
            format!(
                "discussion read failed for root docs: anchor marker unavailable for {}",
                id.value()
            )
        );
    }

    #[test]
    fn absent_incomplete_and_unreadable_marker_reads_are_omitted() {
        let id = discussion_id(14);
        let hash = content_hash(RAW);
        let reads: [fn() -> EntriesRead; 3] = [
            || EntriesRead::Absent,
            || EntriesRead::Present {
                entries: Vec::new(),
                comment_count: 0,
            },
            || {
                EntriesRead::Symlinked(Symlinked {
                    entry: "comment.md".to_owned(),
                })
            },
        ];
        for read in reads {
            let store = Arc::new(FakeStore::new(
                move || Ok(read()),
                || unreachable!("anchor matching never reads a stamp"),
            ));
            let world = World::new(FakeRows::default(), store);

            let result = world
                .matches()
                .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                    Ok(page_bytes(RAW))
                })
                .unwrap();

            assert!(result.is_empty());
        }
    }

    // ---- Rust-only: DiscussionAnchorMatchesTest flows over the fakes ----

    // DiscussionAnchorMatchesTest: a computed match carries actual bytes hash rather than the stale index hash.
    #[test]
    fn a_miss_carries_the_hash_of_the_bytes_it_read_and_the_next_call_hits_the_cache() {
        let id = discussion_id(1);
        let indexed_hash = content_hash(RAW);
        let world = World::new(FakeRows::default(), marker_store(&id));
        let matches = world.matches();
        let current = page_bytes(b"Added before. A quote in the page");
        let current_hash = current.hash().to_owned();

        let result = matches
            .for_page(&root(), page(), &indexed_hash, &[quote_row(&id)], || {
                Ok(current)
            })
            .unwrap();

        assert_eq!(result.len(), 1);
        assert!(matches!(result[0].r#match, AnchorMatch::Moved { .. }));
        assert_eq!(result[0].page_hash.as_deref(), Some(current_hash.as_str()));
        assert_ne!(result[0].page_hash.as_deref(), Some(indexed_hash.as_str()));
        let cached = matches
            .for_page(&root(), page(), &current_hash, &[quote_row(&id)], || {
                panic!("cached current result must not reread the page")
            })
            .unwrap();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].page_hash.as_deref(), Some(current_hash.as_str()));
        assert_eq!(cached[0].r#match, result[0].r#match);
        assert_eq!(
            (matches.hits(), matches.computations(), matches.page_reads()),
            (1, 1, 1)
        );
    }

    // DiscussionAnchorMatchesTest: a cache hit reuses its match without reading page bytes.
    #[test]
    fn a_cache_hit_answers_the_stored_match_without_the_page_or_the_marker() {
        let id = discussion_id(1);
        let hash = content_hash(RAW);
        let world = World::new(FakeRows::default(), Arc::new(FakeStore::unused()));
        let expected = exact(2, 7);
        let rows: &dyn DiscussionRows = &*world.rows;
        rows.writing(|writer| writer.store_match(&root(), &id, MARKER_VERSION, &hash, &expected))
            .unwrap();
        let matches = world.matches();

        let result = matches
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                panic!("a cache hit must not read page bytes")
            })
            .unwrap();

        assert_eq!(
            result,
            [DiscussionAnchorMatch {
                page_id: page(),
                id,
                r#match: expected,
                page_hash: Some(hash),
            }]
        );
        assert_eq!(
            (matches.hits(), matches.computations(), matches.page_reads()),
            (1, 0, 0)
        );
    }

    // DiscussionAnchorMatchesTest: a cache read failure enters unsynced and still serves the file backed match.
    #[test]
    fn a_cache_read_failure_unsyncs_the_root_with_its_text_and_still_serves_the_file_match() {
        let id = discussion_id(12);
        let hash = content_hash(RAW);
        let world = World::new(
            FakeRows {
                cached_fault: true,
                ..FakeRows::default()
            },
            marker_store(&id),
        );

        let result = world
            .matches()
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap();

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].r#match, exact(2, 7));
        // The stored cause is the failure's `to_string()`, as Kotlin stores `failure.message`.
        assert_eq!(world.sync.current(&root()), Ok(unsynced(PERSISTENCE_TEXT)));
    }

    // DiscussionAnchorMatchesTest: an already unsynced root skips anchor cache reads.
    #[test]
    fn an_unsynced_root_skips_the_cache_and_serves_the_file_match() {
        let id = discussion_id(13);
        let hash = content_hash(RAW);
        let world = World::new(FakeRows::default(), marker_store(&id));
        world.sync.enter(&root(), "fixture unsynced").unwrap();

        let result = world
            .matches()
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap();

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].r#match, exact(2, 7));
        assert_eq!(world.rows.cache_reads.load(Ordering::SeqCst), 0);
    }

    // A first cache failure makes the later quote rows of the same call skip the cache.
    #[test]
    fn after_a_cache_failure_the_later_rows_skip_the_cache() {
        let (first, second) = (discussion_id(1), discussion_id(2));
        let hash = content_hash(RAW);
        let world = World::new(
            FakeRows {
                cached_fault: true,
                ..FakeRows::default()
            },
            marker_store(&first),
        );

        world
            .matches()
            .for_page(
                &root(),
                page(),
                &hash,
                &[quote_row(&first), quote_row(&second)],
                || Ok(page_bytes(RAW)),
            )
            .unwrap();

        assert_eq!(world.rows.cache_reads.load(Ordering::SeqCst), 1);
        assert_eq!(world.sync.current(&root()), Ok(unsynced(PERSISTENCE_TEXT)));
    }

    // DiscussionAnchorMatchesTest: a page edit invalidates.
    #[test]
    fn a_new_page_hash_misses_the_cache_and_stores_the_new_match() {
        let id = discussion_id(12);
        let hash = content_hash(RAW);
        let world = World::new(FakeRows::default(), marker_store(&id));
        let matches = world.matches();
        matches
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap();
        let edited: &[u8] = b"A revised quote in the page";
        let edited_hash = content_hash(edited);

        let recomputed = matches
            .for_page(&root(), page(), &edited_hash, &[quote_row(&id)], || {
                Ok(page_bytes(edited))
            })
            .unwrap();

        // "A revised quote in the page" holds "quote" at bytes 10 to 15.
        assert_eq!(
            recomputed[0].r#match,
            AnchorMatch::Moved {
                range: MatchRange {
                    byte_start: 10,
                    byte_end: 15
                }
            }
        );
        assert_eq!(matches.computations(), 2);
        assert_eq!(
            world.rows.cached_now(&id).map(|cached| cached.page_hash),
            Some(edited_hash)
        );
    }

    // DiscussionAnchorMatchesTest: a cache miss matches once and stores the marker hash.
    #[test]
    fn a_changed_marker_misses_and_stores_the_version_it_matched() {
        let id = discussion_id(2);
        let hash = content_hash(RAW);
        let store = {
            let id = id.clone();
            Arc::new(FakeStore::new(
                move || marker_read(&id, &content_hash(RAW), "marker-v2"),
                || unreachable!("anchor matching never reads a stamp"),
            ))
        };
        let world = World::new(FakeRows::default(), store);
        let matches = world.matches();
        let row = quote_row(&id);
        let mut page_reads = 0;

        let result = matches
            .for_page(&root(), page(), &hash, std::slice::from_ref(&row), || {
                page_reads += 1;
                Ok(page_bytes(RAW))
            })
            .unwrap();

        assert_eq!(result[0].r#match, exact(2, 7));
        assert_eq!(page_reads, 1);
        assert_eq!(matches.computations(), 1);
        let cached = world.rows.cached_now(&id).unwrap();
        assert_eq!(cached.anchor_hash, "marker-v2");
        assert_ne!(Some(cached.anchor_hash), row.anchor_hash);
        assert_eq!(cached.page_hash, hash);
        // The marker read is narrowed to the marker, never a full read.
        assert_eq!(world.store.full_reads.load(Ordering::SeqCst), 0);
    }

    // DiscussionAnchorMatchesTest: a cache store failure still serves the computed match. Its WARN log line is not
    // asserted: the crate has no log capture.
    #[test]
    fn a_cache_write_failure_unsyncs_the_root_with_its_text_and_still_serves_the_match() {
        let id = discussion_id(3);
        let hash = content_hash(RAW);
        let world = World::new(
            FakeRows {
                try_write_fault: true,
                ..FakeRows::default()
            },
            marker_store(&id),
        );

        let result = world
            .matches()
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap();

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].r#match, exact(2, 7));
        assert_eq!(world.sync.current(&root()), Ok(unsynced(PERSISTENCE_TEXT)));
    }

    #[test]
    fn a_busy_write_lock_skips_the_cache_write_and_keeps_the_root_synced() {
        let id = discussion_id(3);
        let hash = content_hash(RAW);
        let world = World::new(
            FakeRows {
                busy: true,
                ..FakeRows::default()
            },
            marker_store(&id),
        );

        let result = world
            .matches()
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap();

        assert_eq!(result[0].r#match, exact(2, 7));
        assert!(world.rows.stored().is_empty());
        assert_eq!(world.sync.is_unsynced(&root()), Ok(false));
    }

    #[test]
    fn a_stored_match_is_written_under_the_write_lock_with_the_marker_version_and_page_hash() {
        let id = discussion_id(5);
        let hash = content_hash(RAW);
        let world = World::new(FakeRows::default(), marker_store(&id));

        world
            .matches()
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap();

        assert_eq!(
            world.rows.stored(),
            [StoredMatch {
                id,
                anchor_hash: MARKER_VERSION.to_owned(),
                page_hash: page_bytes(RAW).hash().to_owned(),
                matched: exact(2, 7),
            }]
        );
        assert_eq!(*world.rows.holder.lock().unwrap(), None);
    }

    #[test]
    fn a_symlinked_marker_fails_the_match_and_a_symlinked_comment_is_omitted() {
        let id = discussion_id(6);
        let hash = content_hash(RAW);
        for (entry, fails) in [
            (EntryName::Marker.file_name(), true),
            ("comment.md".to_owned(), false),
        ] {
            let store = Arc::new(FakeStore::new(
                move || {
                    Ok(EntriesRead::Symlinked(Symlinked {
                        entry: entry.clone(),
                    }))
                },
                || unreachable!("anchor matching never reads a stamp"),
            ));
            let world = World::new(FakeRows::default(), store);

            let result =
                world
                    .matches()
                    .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                        Ok(page_bytes(RAW))
                    });

            if fails {
                let failure = result.unwrap_err();
                assert!(matches!(failure, ServiceError::DiscussionReadFailed(_)));
                assert_eq!(
                    failure.to_string(),
                    format!(
                        "discussion read failed for root docs: anchor marker unavailable for {}",
                        id.value()
                    )
                );
            } else {
                assert!(result.unwrap().is_empty());
            }
        }
    }

    // AnchorMatches.kt:107-112: a lost root is rethrown; any other store failure becomes `DiscussionReadFailed` with its
    // text and no cause.
    #[test]
    fn a_marker_store_failure_keeps_a_lost_root_and_makes_the_rest_a_read_failure() {
        let id = discussion_id(7);
        let hash = content_hash(RAW);
        let lost = Arc::new(FakeStore::new(
            || {
                Err(RootStoreError::Unavailable(RootUnavailable {
                    root: root(),
                    reason: UnavailableCause::Vanished,
                }))
            },
            || unreachable!("anchor matching never reads a stamp"),
        ));
        let failure = World::new(FakeRows::default(), lost)
            .matches()
            .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                Ok(page_bytes(RAW))
            })
            .unwrap_err();
        assert!(matches!(failure, ServiceError::RootUnavailable(_)));

        let faults: [fn() -> RootStoreError; 2] = [
            || RootStoreError::Io(std::io::Error::other("EIO")),
            || RootStoreError::Other("EIO".into()),
        ];
        for fault in faults {
            let broken = Arc::new(FakeStore::new(
                move || Err(fault()),
                || unreachable!("anchor matching never reads a stamp"),
            ));
            let failure = World::new(FakeRows::default(), broken)
                .matches()
                .for_page(&root(), page(), &hash, &[quote_row(&id)], || {
                    Ok(page_bytes(RAW))
                })
                .unwrap_err();
            let ServiceError::DiscussionReadFailed(read_failed) = &failure else {
                panic!("expected DiscussionReadFailed, got {failure:?}");
            };
            assert_eq!(read_failed.reason, "EIO");
            assert!(std::error::Error::source(read_failed).is_none());
        }
    }

    #[test]
    fn a_failed_page_read_is_returned_after_the_page_read_is_counted() {
        let id = discussion_id(8);
        let world = World::new(FakeRows::default(), Arc::new(FakeStore::unused()));
        let matches = world.matches();

        let failure = matches
            .for_page(&root(), page(), "stale", &[quote_row(&id)], || {
                Err(RootUnavailable {
                    root: root(),
                    reason: UnavailableCause::Vanished,
                }
                .into())
            })
            .unwrap_err();

        assert!(matches!(failure, ServiceError::RootUnavailable(_)));
        assert_eq!((matches.page_reads(), matches.computations()), (1, 0));
    }

    #[test]
    fn page_level_rows_match_without_the_page_and_other_rows_are_skipped() {
        let id = discussion_id(9);
        let world = World::new(FakeRows::default(), Arc::new(FakeStore::unused()));
        let page_level = DiscussionRow {
            anchor_kind: Some("page".to_owned()),
            ..quote_row(&id)
        };
        let skipped = [
            DiscussionRow {
                root: RootName::require("archive").unwrap(),
                ..quote_row(&discussion_id(10))
            },
            DiscussionRow {
                state: "failed".to_owned(),
                ..quote_row(&discussion_id(11))
            },
            DiscussionRow {
                anchor_kind: None,
                ..quote_row(&discussion_id(12))
            },
            DiscussionRow {
                anchor_kind: Some("heading".to_owned()),
                ..quote_row(&discussion_id(13))
            },
        ];
        let mut rows = vec![page_level];
        rows.extend(skipped);
        let matches = world.matches();

        let result = matches
            .for_page(&root(), page(), "hash", &rows, || {
                panic!("no quote row misses, so the page is never read")
            })
            .unwrap();

        assert_eq!(
            result,
            [DiscussionAnchorMatch {
                page_id: page(),
                id,
                r#match: AnchorMatch::PageLevel,
                page_hash: None,
            }]
        );
        assert_eq!(world.rows.cache_reads.load(Ordering::SeqCst), 0);
        assert_eq!(matches.page_reads(), 0);
    }

    // Kotlin's `incrementAndGet` wraps at `Int.MAX_VALUE`.
    #[test]
    fn a_counter_wraps_like_a_kotlin_int() {
        let world = World::new(FakeRows::default(), Arc::new(FakeStore::unused()));
        let matches = world.matches();
        matches.page_read_count.store(i32::MAX, Ordering::SeqCst);
        let outcome = matches.for_page(
            &root(),
            page(),
            "stale",
            &[quote_row(&discussion_id(1))],
            || Err(DiscussionReadFailed::new(root(), "page unavailable").into()),
        );
        assert!(matches!(
            outcome,
            Err(ServiceError::DiscussionReadFailed(_))
        ));
        assert_eq!(matches.page_reads(), i32::MIN);
    }
}
