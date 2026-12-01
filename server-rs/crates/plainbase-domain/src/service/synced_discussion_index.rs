//! Port of `server/src/main/kotlin/com/plainbase/domain/service/SyncedDiscussionIndex.kt`.

use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use crate::discussion::{
    ApplicableUpdate, DiscussionCountError, DiscussionId, DiscussionIndex,
    DiscussionPersistenceFailure, DiscussionRows, DiscussionStore, EntriesRead, RowDerivation,
    RowWriteError,
};
use crate::page::PageId;
use crate::root::RootName;
use crate::service::{
    DiscussionFullReads, DiscussionReadFailed, DiscussionSyncState, RootStoreError,
};

/// The discussion index over the discussions.db rows, trusted for a root only while that root is synced.
pub struct SyncedDiscussionIndex {
    rows: Arc<dyn DiscussionRows>,
    store: Arc<dyn DiscussionStore>,
    full_reads: Arc<DiscussionFullReads>,
    sync: Arc<DiscussionSyncState>,
}

impl std::fmt::Debug for SyncedDiscussionIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncedDiscussionIndex")
            .finish_non_exhaustive()
    }
}

impl SyncedDiscussionIndex {
    pub fn new(
        rows: Arc<dyn DiscussionRows>,
        store: Arc<dyn DiscussionStore>,
        full_reads: Arc<DiscussionFullReads>,
        sync: Arc<DiscussionSyncState>,
    ) -> Self {
        Self {
            rows,
            store,
            full_reads,
            sync,
        }
    }

    /// Kotlin's `internal val fullReads`: the one limiter the boot reconciliation and the readers share.
    pub fn full_reads(&self) -> &Arc<DiscussionFullReads> {
        &self.full_reads
    }
}

/// What can fail inside `publish`'s write: the store, the caller's read, or the rows writer.
enum PublishFailure {
    Store(RootStoreError),
    Rows(DiscussionPersistenceFailure),
    /// A read that derives to `RowUpdate::Unknown`, with its cause text.
    Unknown(String),
}

impl From<RootStoreError> for PublishFailure {
    fn from(failure: RootStoreError) -> Self {
        Self::Store(failure)
    }
}

impl From<DiscussionPersistenceFailure> for PublishFailure {
    fn from(failure: DiscussionPersistenceFailure) -> Self {
        Self::Rows(failure)
    }
}

impl DiscussionIndex for SyncedDiscussionIndex {
    fn page_discussion_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionCountError> {
        // Scope is checked before the row-count catch, so a refusal reaches the request catch-all.
        if self.sync.is_unsynced(root)? {
            // The request edge maps this discussion read failure to 503 `content_unreadable`.
            return Err(DiscussionReadFailed::new(root.clone(), "unsynced").into());
        }
        // A row-count persistence failure becomes `DiscussionReadFailed`, handled as above. Adapter panics
        // are not caught here.
        match self.rows.page_count(root, page_id) {
            Ok(count) => Ok(count),
            Err(failure) => {
                // Kotlin falls back to "discussion row count failed" when a failure has no message.
                // A persistence failure always has a message.
                let reason = failure.to_string();
                self.sync.enter(root, &reason)?;
                Err(DiscussionReadFailed::with_cause(root.clone(), reason, failure).into())
            }
        }
    }

    fn publish(
        &self,
        root: &RootName,
        id: &DiscussionId,
        marker_changed: bool,
        read: &mut dyn FnMut() -> Result<EntriesRead, RootStoreError>,
    ) -> Result<(), RootStoreError> {
        // An out-of-scope refusal is returned as `Other` with the same text, before any row write.
        // The discussion writer contains it through `publish_failed`, like other publication failures.
        self.sync
            .current(root)
            .map_err(|refused| RootStoreError::Other(Box::new(refused)))?;
        // Take the rows write lock before the full-read permit, matching the discussion reparser lock order.
        self.rows
            .writing(|writer| -> Result<(), PublishFailure> {
                let stamp = self.store.stamp(root, id)?;
                let derived = self.full_reads.with_permit(|| {
                    Ok::<_, RootStoreError>(RowDerivation::derive(id, &mut read()?)?)
                })?;
                let update = ApplicableUpdate::try_from(&derived.update)
                    .map_err(|cause| PublishFailure::Unknown(cause.to_owned()))?;
                writer.apply(root, id, update, stamp.as_ref(), marker_changed)?;
                Ok(())
            })
            .map_err(|failure| match failure {
                // Keep `Unavailable` distinct because the discussion writer propagates it.
                RowWriteError::Failed(PublishFailure::Store(failure)) => failure,
                RowWriteError::Failed(PublishFailure::Rows(failure)) => {
                    RootStoreError::Other(Box::new(failure))
                }
                // The discussion writer contains this failure through `publish_failed`.
                // Preserve the derived update cause as the entire error text.
                RowWriteError::Failed(PublishFailure::Unknown(cause)) => {
                    RootStoreError::Other(cause.into())
                }
                RowWriteError::BodyNotRun(failure) => RootStoreError::Other(Box::new(failure)),
            })
    }

    fn publish_failed(&self, root: &RootName, cause: &dyn Error) {
        // Rust errors always have text. The JVM fallback "discussion publish failed" also covers interruption,
        // which Rust threads cannot receive, and bug-class failures; the caller's unwind catch chooses the error
        // for those panics.
        let cause = cause.to_string();
        // Publication failure reporting must not obscure the write result.
        // Suppress both a scope refusal and a panic from the attached callback so failure reporting cannot
        // obscure the write result.
        let _ = panic::catch_unwind(AssertUnwindSafe(|| self.sync.enter(root, &cause)));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread::{self, ThreadId};

    use super::*;
    use crate::content::TreePath;
    use crate::discussion::{
        AnchorMatch, CachedMatch, DiscussionRow, DiscussionRowWriter, EntryName, EntryRow,
        RowReadError, RowUpdate, RowWriterBody, Stamp,
    };
    use crate::root::UnavailableCause;
    use crate::service::discussion_full_reads::tests::{FakeStore, full_permits_available};
    use crate::service::{DiscussionSyncStateError, RootSync, RootUnavailable, ServiceError};

    #[derive(Debug, Clone, PartialEq)]
    struct Applied {
        root: RootName,
        id: DiscussionId,
        update: RowUpdate,
        stamp: Option<Stamp>,
        drop_match: bool,
    }

    /// The rows port: `write` runs its body under a lock and records the holding thread, `apply` records each call,
    /// and the `fail_*` flags make the lock call, `apply` or `page_count` fail. Any other call fails the test.
    #[derive(Default)]
    struct FakeRows {
        applied: Mutex<Vec<Applied>>,
        lock: Mutex<()>,
        holder: Mutex<Option<ThreadId>>,
        writes: AtomicUsize,
        page_counts: AtomicUsize,
        fail_write: bool,
        fail_apply: bool,
        fail_page_count: bool,
    }

    impl FakeRows {
        fn held_by_current_thread(&self) -> bool {
            *self.holder.lock().unwrap() == Some(thread::current().id())
        }

        fn applied(&self) -> Vec<Applied> {
            self.applied.lock().unwrap().clone()
        }
    }

    fn persistence_failure(text: &str) -> DiscussionPersistenceFailure {
        DiscussionPersistenceFailure::new(std::io::Error::other(text.to_owned()))
    }

    struct Writer<'a>(&'a FakeRows);

    impl DiscussionRowWriter for Writer<'_> {
        fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("truncate")
        }

        fn apply(
            &mut self,
            root: &RootName,
            id: &DiscussionId,
            update: ApplicableUpdate<'_>,
            stamp: Option<&Stamp>,
            drop_match: bool,
        ) -> Result<(), DiscussionPersistenceFailure> {
            if self.0.fail_apply {
                return Err(persistence_failure("disk I/O error"));
            }
            self.0.applied.lock().unwrap().push(Applied {
                root: root.clone(),
                id: id.clone(),
                update: update.as_update().clone(),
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
            unreachable!("try_write")
        }

        fn page_count(&self, _: &RootName, _: PageId) -> Result<i32, DiscussionPersistenceFailure> {
            self.page_counts.fetch_add(1, Ordering::SeqCst);
            if self.fail_page_count {
                return Err(persistence_failure("disk I/O error"));
            }
            Ok(3)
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
            _: &DiscussionId,
        ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
            unreachable!("cached")
        }
    }

    fn root() -> RootName {
        RootName::require("docs").unwrap()
    }

    fn archive() -> RootName {
        RootName::require("archive").unwrap()
    }

    fn discussion() -> DiscussionId {
        DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap()
    }

    fn page_id() -> PageId {
        PageId::require("01900000-0000-4000-8000-000000000001").unwrap()
    }

    fn stamp() -> Stamp {
        Stamp::new("stamp-1")
    }

    fn vanished() -> RootStoreError {
        RootStoreError::Unavailable(RootUnavailable {
            root: root(),
            reason: UnavailableCause::Vanished,
        })
    }

    /// A store whose `read` gives `read` and whose `stamp` gives `stamp()`.
    fn store_reading(
        read: impl Fn() -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static,
    ) -> Arc<FakeStore> {
        Arc::new(FakeStore::new(read, || Ok(Some(stamp()))))
    }

    fn sync() -> Arc<DiscussionSyncState> {
        Arc::new(DiscussionSyncState::new([root()]))
    }

    fn index(
        rows: &Arc<FakeRows>,
        store: &Arc<FakeStore>,
        sync: &Arc<DiscussionSyncState>,
    ) -> SyncedDiscussionIndex {
        SyncedDiscussionIndex::new(
            rows.clone(),
            store.clone(),
            Arc::new(DiscussionFullReads::new(store.clone())),
            sync.clone(),
        )
    }

    fn read_from(store: &FakeStore) -> Result<EntriesRead, RootStoreError> {
        store.read(&root(), &discussion(), None)
    }

    // These tests make the corresponding JVM test assertions over fake ports; the JVM tests use real adapters.

    // DiscussionUnsyncedTest: an unsynced page discussion count is refused before reading marker files.
    #[test]
    fn an_unsynced_count_is_refused_before_any_row_or_store_call() {
        let (rows, store, sync) = (
            Arc::new(FakeRows::default()),
            Arc::new(FakeStore::unused()),
            sync(),
        );
        sync.enter(&root(), "previous write failed").unwrap();
        let index = index(&rows, &store, &sync);

        let failure = index.page_discussion_count(&root(), page_id()).unwrap_err();

        assert!(
            matches!(ServiceError::from(failure), ServiceError::DiscussionReadFailed(failure) if failure.reason == "unsynced")
        );
        assert_eq!(store.full_reads.load(Ordering::SeqCst), 0);
        assert_eq!(rows.page_counts.load(Ordering::SeqCst), 0);
        assert_eq!(sync.is_unsynced(&root()), Ok(true));
    }

    #[test]
    fn a_synced_count_answers_from_the_rows() {
        let (rows, store, sync) = (
            Arc::new(FakeRows::default()),
            Arc::new(FakeStore::unused()),
            sync(),
        );

        assert_eq!(
            index(&rows, &store, &sync)
                .page_discussion_count(&root(), page_id())
                .unwrap(),
            3
        );
        assert_eq!(sync.is_unsynced(&root()), Ok(false));
    }

    // DiscussionUnsyncedTest: a page count database failure enters unsynced and surfaces as a discussion read failure.
    #[test]
    fn a_page_count_failure_enters_unsynced_with_its_text_and_keeps_the_cause() {
        let rows = Arc::new(FakeRows {
            fail_page_count: true,
            ..FakeRows::default()
        });
        let (store, sync) = (Arc::new(FakeStore::unused()), sync());

        let failure = index(&rows, &store, &sync)
            .page_discussion_count(&root(), page_id())
            .unwrap_err();
        let DiscussionCountError::Read(failure) = failure else {
            panic!("expected a discussion read failure, got {failure:?}");
        };

        assert_eq!(failure.root, root());
        assert_eq!(failure.reason, "discussion persistence failed");
        assert_eq!(
            failure.to_string(),
            "discussion read failed for root docs: discussion persistence failed"
        );
        let cause = failure
            .source()
            .expect("the persistence failure is the source");
        assert_eq!(cause.to_string(), "discussion persistence failed");
        assert_eq!(
            cause.source().map(ToString::to_string).as_deref(),
            Some("disk I/O error")
        );
        assert_eq!(
            sync.current(&root()),
            Ok(RootSync::Unsynced {
                generation: 1,
                cause: "discussion persistence failed".to_owned()
            })
        );
    }

    #[test]
    fn an_unscoped_page_count_returns_the_scope_refusal_before_reading_rows() {
        let (rows, store, sync) = (
            Arc::new(FakeRows::default()),
            Arc::new(FakeStore::unused()),
            sync(),
        );
        let failure = index(&rows, &store, &sync)
            .page_discussion_count(&archive(), page_id())
            .unwrap_err();

        assert_eq!(failure.to_string(), "not a discussion root: archive");
        assert!(
            matches!(failure, DiscussionCountError::Scope(DiscussionSyncStateError::NotADiscussionRoot(ref root))
            if *root == archive())
        );
        assert!(
            matches!(ServiceError::from(failure), ServiceError::Internal(cause)
            if cause.downcast_ref::<DiscussionSyncStateError>()
                == Some(&DiscussionSyncStateError::NotADiscussionRoot(archive())))
        );
        assert_eq!(rows.page_counts.load(Ordering::SeqCst), 0);
    }

    // DiscussionUnsyncedTest: a direct publish of a failed read throws without publish failed.
    #[test]
    fn a_failed_read_is_an_error_with_its_cause_and_publishes_nothing() {
        let store = store_reading(|| {
            Ok(EntriesRead::Failed {
                cause: "read failed".to_owned(),
            })
        });
        let (rows, sync) = (Arc::new(FakeRows::default()), sync());
        let index = index(&rows, &store, &sync);

        let failure = index
            .publish(&root(), &discussion(), false, &mut || read_from(&store))
            .unwrap_err();

        assert!(matches!(failure, RootStoreError::Other(_)));
        assert_eq!(failure.to_string(), "read failed");
        assert!(rows.applied().is_empty());
        assert_eq!(sync.is_unsynced(&root()), Ok(false));
        assert_eq!(full_permits_available(index.full_reads()), 1);
    }

    // DiscussionUnsyncedTest: a non scope root is refused by the discussion index.
    #[test]
    fn a_root_outside_the_scope_is_refused_by_publish_before_the_write() {
        let (rows, store, sync) = (
            Arc::new(FakeRows::default()),
            Arc::new(FakeStore::unused()),
            sync(),
        );

        let failure = index(&rows, &store, &sync)
            .publish(&archive(), &discussion(), false, &mut || {
                Ok(EntriesRead::Absent)
            })
            .unwrap_err();

        assert_eq!(failure.to_string(), "not a discussion root: archive");
        let RootStoreError::Other(refused) = failure else {
            panic!("expected Other, got {failure:?}");
        };
        assert_eq!(
            refused.downcast_ref::<DiscussionSyncStateError>(),
            Some(&DiscussionSyncStateError::NotADiscussionRoot(archive()))
        );
        assert_eq!(rows.writes.load(Ordering::SeqCst), 0);
        assert!(rows.applied().is_empty());
    }

    // DiscussionUnsyncedTest: publishing reads under the writer lock.
    #[test]
    fn publish_reads_after_the_stamp_under_the_write_lock_and_the_full_read_permit() {
        let rows = Arc::new(FakeRows::default());
        // `publish` takes only the permit, never a full read, so the permits need not read `store`.
        let full_reads = Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused())));
        let store = {
            let (rows, full_reads) = (Arc::clone(&rows), Arc::clone(&full_reads));
            Arc::new(FakeStore::new(
                || Ok(EntriesRead::Absent),
                move || {
                    // Under the write lock and before the permit: a permit taken around the write lock reverses the
                    // reparser's order.
                    assert!(
                        rows.held_by_current_thread(),
                        "stamp outside the write lock"
                    );
                    assert_eq!(
                        full_permits_available(&full_reads),
                        1,
                        "stamp under the full-read permit"
                    );
                    Ok(Some(stamp()))
                },
            ))
        };
        let index = SyncedDiscussionIndex::new(rows.clone(), store.clone(), full_reads, sync());

        index
            .publish(&root(), &discussion(), false, &mut || {
                assert!(rows.held_by_current_thread());
                assert_eq!(full_permits_available(index.full_reads()), 0);
                assert_eq!(store.stamps.load(Ordering::SeqCst), 1);
                read_from(&store)
            })
            .unwrap();

        assert_eq!(
            rows.applied(),
            [Applied {
                root: root(),
                id: discussion(),
                update: RowUpdate::Delete,
                stamp: Some(stamp()),
                drop_match: false,
            }]
        );
        assert_eq!(full_permits_available(index.full_reads()), 1);
    }

    // DiscussionUnsyncedTest: publishing reads the files once.
    #[test]
    fn publish_calls_the_read_once_and_drops_the_match_when_the_marker_changed() {
        let store = store_reading(|| Ok(EntriesRead::Absent));
        let (rows, sync) = (Arc::new(FakeRows::default()), sync());
        let thunk_calls = AtomicUsize::new(0);

        index(&rows, &store, &sync)
            .publish(&root(), &discussion(), true, &mut || {
                thunk_calls.fetch_add(1, Ordering::SeqCst);
                read_from(&store)
            })
            .unwrap();

        assert_eq!(thunk_calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.full_reads.load(Ordering::SeqCst), 1);
        assert!(rows.applied()[0].drop_match);
    }

    #[test]
    fn a_store_failure_in_publish_keeps_its_variant_and_releases_the_permit() {
        let failing_stamp = Arc::new(FakeStore::new(
            || unreachable!("no read after a failed stamp"),
            || Err(vanished()),
        ));
        let (rows, sync) = (Arc::new(FakeRows::default()), sync());
        let failure = index(&rows, &failing_stamp, &sync)
            .publish(&root(), &discussion(), false, &mut || {
                read_from(&failing_stamp)
            })
            .unwrap_err();
        assert!(matches!(failure, RootStoreError::Unavailable(_)));

        let store = store_reading(|| Err(RootStoreError::Io(std::io::Error::other("EIO"))));
        let index = index(&rows, &store, &sync);
        let failure = index
            .publish(&root(), &discussion(), false, &mut || read_from(&store))
            .unwrap_err();
        assert!(matches!(failure, RootStoreError::Io(_)));
        assert_eq!(full_permits_available(index.full_reads()), 1);

        let failure = index
            .publish(&root(), &discussion(), false, &mut || Err(vanished()))
            .unwrap_err();
        assert!(matches!(failure, RootStoreError::Unavailable(_)));
        assert!(rows.applied().is_empty());
    }

    #[test]
    fn a_rows_failure_in_publish_is_other_with_the_persistence_text_and_its_source() {
        let store = store_reading(|| Ok(EntriesRead::Absent));
        let sync = sync();
        for (rows, source) in [
            (
                FakeRows {
                    fail_apply: true,
                    ..FakeRows::default()
                },
                "disk I/O error",
            ),
            (
                FakeRows {
                    fail_write: true,
                    ..FakeRows::default()
                },
                "database is locked",
            ),
        ] {
            let rows = Arc::new(rows);
            let failure = index(&rows, &store, &sync)
                .publish(&root(), &discussion(), false, &mut || read_from(&store))
                .unwrap_err();

            assert!(matches!(failure, RootStoreError::Other(_)));
            assert_eq!(failure.to_string(), "discussion persistence failed");
            assert_eq!(
                failure.source().map(ToString::to_string).as_deref(),
                Some(source)
            );
        }
    }

    // `publish_failed` stores the message of the failure returned by `publish`.
    #[test]
    fn publish_failed_stores_the_text_of_the_publish_failure() {
        let failed_read = store_reading(|| {
            Ok(EntriesRead::Failed {
                cause: "read failed".to_owned(),
            })
        });
        let absent = store_reading(|| Ok(EntriesRead::Absent));
        let failing_rows = Arc::new(FakeRows {
            fail_apply: true,
            ..FakeRows::default()
        });
        for (rows, store, expected) in [
            (Arc::new(FakeRows::default()), &failed_read, "read failed"),
            (failing_rows, &absent, "discussion persistence failed"),
        ] {
            let sync = sync();
            let index = index(&rows, store, &sync);
            let failure = index
                .publish(&root(), &discussion(), false, &mut || read_from(store))
                .unwrap_err();

            index.publish_failed(&root(), &failure);

            assert_eq!(
                sync.current(&root()),
                Ok(RootSync::Unsynced {
                    generation: 1,
                    cause: expected.to_owned()
                })
            );
        }
    }

    #[test]
    fn publish_failed_swallows_a_scope_refusal_and_a_panicking_callback() {
        let (rows, store, sync) = (
            Arc::new(FakeRows::default()),
            Arc::new(FakeStore::unused()),
            sync(),
        );
        let index = index(&rows, &store, &sync);
        let failure = vanished();

        index.publish_failed(&archive(), &failure);
        assert_eq!(
            sync.current(&root()),
            Ok(RootSync::Synced { generation: 0 })
        );

        sync.attach(|_| panic!("recovery scheduling failed"));
        index.publish_failed(&root(), &failure);
        assert_eq!(
            sync.current(&root()),
            Ok(RootSync::Unsynced {
                generation: 1,
                cause: "root 'docs' is not serving (VANISHED)".to_owned()
            })
        );
    }
}
