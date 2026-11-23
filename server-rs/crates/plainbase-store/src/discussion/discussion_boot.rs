//! Port of `server/src/main/kotlin/com/plainbase/frameworks/discussion/DiscussionBoot.kt`.

use std::error::Error;
use std::fmt;
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use plainbase_domain::content::{TreePath, TreePathError};
use plainbase_domain::discussion::{
    BootTombstone, COLLECTION_DIR, CollectionVisit, DiscussionId, DiscussionPersistenceFailure,
    DiscussionRows, DiscussionStore, EntriesRead, RESERVED_COLLECTION_ROOT, RowBodyNotRun,
    RowWriteError, StoreWrite,
};
use plainbase_domain::history::{
    CommitIdentity, CommitOutcome, HistoryChange, HistoryError, HistoryProvider, HistoryProviders,
    MissingHistoryProvider,
};
use plainbase_domain::kt::Clock;
use plainbase_domain::root::{RootAvailability, RootName, RootRegistry};
use plainbase_domain::service::{
    ContentWriteMonitor, DiscussionFullReads, DiscussionReparser, DiscussionSyncState,
    DiscussionSyncStateError, ReparseRootResult, RootStoreError, RootUnavailable, ServiceError,
};

const HEAD_BATCH_SIZE: usize = 64;
const BOOT_FAILURE: &str = "discussion boot reconciliation failed";

/// Restores committed discussion files and reconciles working-tree puts before a boot reparse.
pub struct DiscussionBoot {
    store: Arc<dyn DiscussionStore>,
    full_reads: Arc<DiscussionFullReads>,
    monitor: Arc<ContentWriteMonitor>,
    identity: CommitIdentity,
}

impl fmt::Debug for DiscussionBoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionBoot").finish_non_exhaustive()
    }
}

/// Failures during boot that retain the original error and cause.
#[derive(Debug, thiserror::Error)]
pub enum DiscussionBootError {
    #[error(transparent)]
    Persistence(#[from] DiscussionPersistenceFailure),
    #[error(transparent)]
    RowBody(#[from] RowBodyNotRun),
    #[error(transparent)]
    Sync(#[from] DiscussionSyncStateError),
    #[error(transparent)]
    Unavailable(#[from] RootUnavailable),
    #[error(transparent)]
    Store(RootStoreError),
    #[error(transparent)]
    History(#[from] HistoryError),
    #[error(transparent)]
    Path(#[from] TreePathError),
    #[error(transparent)]
    Reparse(ServiceError),
    #[error(transparent)]
    MissingHistory(#[from] MissingHistoryProvider),
}

/// The configured roots and their shared services for rebuilding the discussion index at boot.
pub struct DiscussionBootInputs<'a> {
    /// Derived rows to truncate before reparsing.
    pub rows: &'a dyn DiscussionRows,
    /// Strict reparser over the same rows and store.
    pub reparser: &'a DiscussionReparser,
    /// Per-root state consulted by discussion readers.
    pub sync: &'a DiscussionSyncState,
    /// Reports whether each configured root is still available.
    pub availability: &'a RootAvailability,
    /// Supplies the boot order and discussion eligibility.
    pub registry: &'a RootRegistry,
    /// Supplies the cutoff time for temporary files.
    pub clock: &'a dyn Clock,
    /// Providers keyed by root, looked up fallibly so a wiring failure can be recorded for that root.
    pub histories: &'a HistoryProviders,
}

impl fmt::Debug for DiscussionBootInputs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionBootInputs")
            .finish_non_exhaustive()
    }
}

impl From<RootStoreError> for DiscussionBootError {
    fn from(error: RootStoreError) -> Self {
        match error {
            RootStoreError::Unavailable(unavailable) => Self::Unavailable(unavailable),
            error => Self::Store(error),
        }
    }
}

impl DiscussionBoot {
    /// Uses the server's default identity for reconciliation commits.
    pub fn new(
        store: Arc<dyn DiscussionStore>,
        full_reads: Arc<DiscussionFullReads>,
        monitor: Arc<ContentWriteMonitor>,
    ) -> Self {
        Self::with_identity(
            store,
            full_reads,
            monitor,
            CommitIdentity {
                name: "Plainbase".into(),
                email: "plainbase@localhost".into(),
            },
        )
    }

    /// Uses an explicit author and committer identity for reconciliation commits.
    pub fn with_identity(
        store: Arc<dyn DiscussionStore>,
        full_reads: Arc<DiscussionFullReads>,
        monitor: Arc<ContentWriteMonitor>,
        identity: CommitIdentity,
    ) -> Self {
        Self {
            store,
            full_reads,
            monitor,
            identity,
        }
    }

    /// The full-read permit shared with the discussion services.
    pub fn full_reads(&self) -> &Arc<DiscussionFullReads> {
        &self.full_reads
    }

    /// Discards derived rows, then reconciles files and strictly reparses each enabled root in registry order.
    /// A failed truncate aborts startup. Failures in a root are contained by marking that root unsynced.
    pub fn run(&self, inputs: &DiscussionBootInputs<'_>) -> Result<(), DiscussionBootError> {
        // Removed and disabled roots can still have stale rows, even when there is no enabled root to visit.
        inputs
            .rows
            .writing(|writer| writer.truncate())
            .map_err(|failure| match failure {
                RowWriteError::Failed(failure) => DiscussionBootError::from(failure),
                RowWriteError::BodyNotRun(failure) => DiscussionBootError::from(failure),
            })?;
        for root in inputs
            .registry
            .roots()
            .iter()
            .filter(|root| root.supports_discussions())
        {
            let root = &root.name;
            // Keep a bug in one root from withholding other roots' indexes. The server never interrupts threads;
            // startup shutdown is handled by the server lifecycle.
            let (cause, detail) =
                match catch_unwind(AssertUnwindSafe(|| self.run_root(root, inputs))) {
                    Ok(Ok(())) => continue,
                    Ok(Err(failure)) => (failure.to_string(), error_chain(&failure)),
                    Err(payload) => {
                        let message = payload
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
                        let cause = message.unwrap_or(BOOT_FAILURE).to_owned();
                        (
                            cause,
                            format!(
                                "panicked: {}",
                                message.unwrap_or("a panic without a message")
                            ),
                        )
                    }
                };
            tracing::warn!(error = %detail, "{BOOT_FAILURE} for root {root}");
            // The sweep's symlink path is diagnostic detail; readers use the stable cause.
            let cause = if cause.starts_with("symlink:") {
                "symlink"
            } else {
                &cause
            };
            inputs.sync.enter(root, cause)?;
        }
        Ok(())
    }

    fn run_root(
        &self,
        root: &RootName,
        inputs: &DiscussionBootInputs<'_>,
    ) -> Result<(), DiscussionBootError> {
        if !inputs.availability.current().is_available(root) {
            inputs.sync.enter(root, "not available at boot")?;
            return Ok(());
        }
        let tombstones = self.store.sweep_boot_residue(
            root,
            inputs.clock.now(),
            Duration::from_secs(24 * 60 * 60),
        )?;
        let history = inputs.histories.get(root)?;
        if history.enabled() {
            self.restore_tombstones(root, history.as_ref(), &tombstones)?;
            self.reconcile_puts(root, history.as_ref(), inputs.sync)?;
        }
        let result = inputs
            .reparser
            .reparse_root(root, true)
            .map_err(|error| match error {
                ServiceError::RootUnavailable(unavailable) => {
                    DiscussionBootError::Unavailable(unavailable)
                }
                error => DiscussionBootError::Reparse(error),
            })?;
        if let ReparseRootResult::Failed { cause } = result {
            inputs.sync.enter(root, &cause)?;
        }
        Ok(())
    }

    /// Restores each absent entry whose tombstone bytes still match the committed blob at that path.
    fn restore_tombstones(
        &self,
        root: &RootName,
        history: &dyn HistoryProvider,
        tombstones: &[BootTombstone],
    ) -> Result<(), DiscussionBootError> {
        for item in tombstones {
            let entry = &item.tombstone.entry;
            let id = entry.id.value();
            if !item.target_missing {
                tracing::warn!("kept discussion tombstone for {id}: target is still present");
                continue;
            }

            let directory = discussion_directory(&entry.id)?;
            let head = history.head_blobs(std::slice::from_ref(&directory));
            let target = directory.resolve_child(&entry.name.file_name())?;
            // Read and hash even when HEAD lookup was inconclusive, so a store read error still reaches boot.
            let tombstone_blob = self
                .store
                .tombstone_bytes(root, &item.tombstone)?
                .and_then(|bytes| history.blob_id(&bytes));
            let head_blob = head.as_ref().and_then(|head| head.get(&target));
            // A filename match alone cannot prove that residue belongs to the committed entry.
            if tombstone_blob.is_none() || head_blob != tombstone_blob.as_ref() {
                tracing::warn!("kept discussion tombstone for {id}: HEAD blob does not match");
                continue;
            }

            // The store checks absence again when it moves the tombstone because the target may have reappeared.
            log_restoration(&target, self.store.restore(root, &item.tombstone)?);
        }
        Ok(())
    }

    fn reconcile_puts(
        &self,
        root: &RootName,
        history: &dyn HistoryProvider,
        sync: &DiscussionSyncState,
    ) -> Result<(), DiscussionBootError> {
        let mut batch = Vec::with_capacity(HEAD_BATCH_SIZE);
        let mut retained = None;
        let visit = self.store.visit(root, &mut |id, _| {
            batch.push(id.clone());
            if batch.len() == HEAD_BATCH_SIZE {
                match self.reconcile_batch(root, history, &batch) {
                    Ok(()) => batch.clear(),
                    // The walk turns visitor I/O into a failed outcome. Leave the batch pending so
                    // boot retries it before acting on the walk's outcome.
                    Err(
                        DiscussionBootError::Store(RootStoreError::Io(error))
                        | DiscussionBootError::History(HistoryError::Io(error)),
                    ) => return Err(error),
                    Err(failure) => {
                        retained = Some(failure);
                        return Ok(ControlFlow::Break(()));
                    }
                }
            }
            Ok(ControlFlow::Continue(()))
        });
        // A non-I/O visitor failure leaves the walk directly, skipping the trailing batch.
        if let Some(failure) = retained {
            return Err(failure);
        }
        let visit = visit?;
        if !batch.is_empty() {
            self.reconcile_batch(root, history, &batch)?;
        }
        match visit {
            CollectionVisit::Visited { .. } | CollectionVisit::Absent => {}
            CollectionVisit::Symlinked => {
                tracing::warn!("discussion collection is symlinked at boot for root {root}");
            }
            CollectionVisit::Failed { cause } => {
                tracing::warn!(
                    "discussion collection visit failed at boot for root {root}: {cause}"
                );
                sync.enter(root, &cause)?;
            }
        }
        Ok(())
    }

    /// Checks one HEAD snapshot for a batch and commits changed, complete entries once per discussion.
    fn reconcile_batch(
        &self,
        root: &RootName,
        history: &dyn HistoryProvider,
        ids: &[DiscussionId],
    ) -> Result<(), DiscussionBootError> {
        let directories = ids
            .iter()
            .map(discussion_directory)
            .collect::<Result<Vec<_>, _>>()?;
        let Some(head) = history.head_blobs(&directories) else {
            tracing::warn!(
                "could not verify discussion HEAD for root {}; skipping {} id(s)",
                root.value(),
                ids.len()
            );
            return Ok(());
        };

        // Keep both the visit order and each store read's entry order when building commits.
        for (id, directory) in ids.iter().zip(&directories) {
            let changes = self.full_reads().with_full_read(
                root,
                id,
                |read| -> Result<_, DiscussionBootError> {
                    let mut changes = Vec::new();
                    if let EntriesRead::Present { entries, .. } = read {
                        for mut entry in entries {
                            if !entry.complete {
                                continue;
                            }
                            let bytes = entry.take().map_err(RootStoreError::from)?;
                            let Some(object_id) = history.blob_id(&bytes) else {
                                continue;
                            };
                            let path = directory.resolve_child(&entry.name.file_name())?;
                            if head.get(&path) != Some(&object_id) {
                                changes.push(HistoryChange::Put { path, bytes });
                            }
                        }
                    }
                    Ok(changes)
                },
            )?;
            if changes.is_empty() {
                continue;
            }

            let id = id.value();
            let root = root.value();
            let message = format!("discussion: reconcile {id}");
            // Release the full-read permit before taking the shared write monitor. Only the commit needs it.
            let outcome = self.monitor.with_lock(|| {
                history.commit_changes(&changes, &message, &self.identity, &self.identity)
            })?;
            match outcome {
                CommitOutcome::Committed { .. } => {
                    tracing::info!("reconciled discussion {id} at boot for root {root}");
                }
                CommitOutcome::NotCommitted { cause } => {
                    tracing::warn!(error = %error_chain(&*cause), "discussion reconcile was not committed for root {root}, id {id}");
                }
                CommitOutcome::Unknown { cause } => {
                    tracing::warn!(error = %error_chain(&*cause), "discussion reconcile outcome is unknown for root {root}, id {id}");
                }
            }
        }
        Ok(())
    }
}

fn discussion_directory(id: &DiscussionId) -> Result<TreePath, TreePathError> {
    TreePath::require(&format!(
        "{RESERVED_COLLECTION_ROOT}/{COLLECTION_DIR}/{}",
        id.value()
    ))
}

fn log_restoration(target: &TreePath, outcome: StoreWrite) {
    // The JVM server writes store outcomes with their generated names and field text.
    let detail = match outcome {
        StoreWrite::Written(_) => {
            tracing::info!("restored committed discussion entry {}", target.value());
            return;
        }
        StoreWrite::Exists => "Exists".into(),
        StoreWrite::Missing => "Missing".into(),
        StoreWrite::Mismatch { current: None } => "Mismatch(current=null)".into(),
        StoreWrite::Mismatch {
            current: Some(current),
        } => {
            format!("Mismatch(current=EntryVersion(token={}))", current.token)
        }
        StoreWrite::Refused(refused) => format!("Refused(reason={})", refused.reason),
        StoreWrite::Failed(failed) => format!(
            "Failed(cause={}, residual={})",
            failed.cause, failed.residual
        ),
    };
    tracing::warn!(
        "could not restore committed discussion entry {}: {detail}",
        target.value()
    );
}

fn error_chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        text.push_str(": ");
        text.push_str(&error.to_string());
        cause = error.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use indexmap::{IndexMap, IndexSet};
    use plainbase_domain::discussion::{
        CollectionVisit, EntryListing, EntryName, EntryPath, EntryPut, EntryVersion, Failed,
        RawEntry, Refused, Stamp, Symlinked, Tombstone, TooMany, Written,
    };
    use plainbase_domain::history::{Commit, FileDiff, HistoryCommandException};
    use plainbase_domain::root::UnavailableCause;
    use time::OffsetDateTime;
    use tracing::Level;

    use super::*;
    use crate::test_support::Warnings;

    type Read = Box<dyn Fn(&DiscussionId) -> Result<EntriesRead, RootStoreError> + Send + Sync>;
    type TombstoneBytes =
        Box<dyn Fn(&Tombstone) -> Result<Option<Vec<u8>>, RootStoreError> + Send + Sync>;
    type Restore = Box<dyn Fn(&Tombstone) -> Result<StoreWrite, RootStoreError> + Send + Sync>;

    #[derive(Default)]
    struct FakeStore {
        read: Option<Read>,
        tombstone_bytes: Option<TombstoneBytes>,
        restore: Option<Restore>,
    }

    impl DiscussionStore for FakeStore {
        fn read(
            &self,
            root: &RootName,
            id: &DiscussionId,
            only: Option<&IndexSet<EntryName>>,
        ) -> Result<EntriesRead, RootStoreError> {
            assert_eq!(root.value(), "notes");
            assert!(only.is_none());
            self.read.as_ref().expect("unexpected full read")(id)
        }

        fn tombstone_bytes(
            &self,
            root: &RootName,
            tombstone: &Tombstone,
        ) -> Result<Option<Vec<u8>>, RootStoreError> {
            assert_eq!(root.value(), "notes");
            self.tombstone_bytes
                .as_ref()
                .expect("unexpected tombstone read")(tombstone)
        }

        fn restore(
            &self,
            root: &RootName,
            tombstone: &Tombstone,
        ) -> Result<StoreWrite, RootStoreError> {
            assert_eq!(root.value(), "notes");
            self.restore.as_ref().expect("unexpected restore")(tombstone)
        }

        fn visit(
            &self,
            _: &RootName,
            _: &mut dyn FnMut(&DiscussionId, bool) -> std::io::Result<ControlFlow<()>>,
        ) -> Result<CollectionVisit, RootStoreError> {
            panic!("unexpected visit")
        }

        fn stamp(&self, _: &RootName, _: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
            panic!("unexpected stamp")
        }

        fn sweep_boot_residue(
            &self,
            _: &RootName,
            _: OffsetDateTime,
            _: Duration,
        ) -> Result<Vec<BootTombstone>, RootStoreError> {
            panic!("unexpected sweep")
        }

        fn list_entries(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<EntryListing, RootStoreError> {
            panic!("unexpected listing")
        }

        fn create_files(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: Vec<EntryPut>,
        ) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected create")
        }

        fn replace(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
            _: &[u8],
        ) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected replace")
        }

        fn purge(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
        ) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected purge")
        }

        fn discard(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected discard")
        }
    }

    type Head = Box<dyn Fn(&[TreePath]) -> Option<IndexMap<TreePath, String>> + Send + Sync>;
    type BlobId = Box<dyn Fn(&[u8]) -> Option<String> + Send + Sync>;
    type CommitChanges = Box<
        dyn Fn(
                &[HistoryChange],
                &str,
                &CommitIdentity,
                &CommitIdentity,
            ) -> Result<CommitOutcome, HistoryError>
            + Send
            + Sync,
    >;

    #[derive(Default)]
    struct FakeHistory {
        head: Option<Head>,
        blob_id: Option<BlobId>,
        commit: Option<CommitChanges>,
    }

    impl HistoryProvider for FakeHistory {
        fn head_blobs(&self, dirs: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
            self.head.as_ref().expect("unexpected HEAD lookup")(dirs)
        }

        fn blob_id(&self, bytes: &[u8]) -> Option<String> {
            self.blob_id.as_ref().expect("unexpected blob lookup")(bytes)
        }

        fn commit_changes(
            &self,
            changes: &[HistoryChange],
            message: &str,
            author: &CommitIdentity,
            committer: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            self.commit.as_ref().expect("unexpected commit")(changes, message, author, committer)
        }

        fn enabled(&self) -> bool {
            panic!("unexpected enabled check")
        }

        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            panic!("unexpected single-file commit")
        }

        fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            panic!("unexpected last-commits lookup")
        }

        fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            panic!("unexpected log lookup")
        }

        fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
            panic!("unexpected diff")
        }

        fn prepare(&self) -> Result<(), HistoryError> {
            panic!("unexpected history preparation")
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            panic!("unexpected history gate check")
        }

        fn current_head(&self) -> Option<String> {
            panic!("unexpected current HEAD lookup")
        }

        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            panic!("unexpected ancestry check")
        }

        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            panic!("unexpected deleted-paths lookup")
        }
    }

    const ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const SECOND_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b";
    const THIRD_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c";
    const FOURTH_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d";
    const DIRECTORY: &str = ".plainbase/discussions/0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    fn root() -> RootName {
        RootName::require("notes").unwrap()
    }

    fn boot(store: FakeStore) -> DiscussionBoot {
        let store: Arc<dyn DiscussionStore> = Arc::new(store);
        let full_reads = Arc::new(DiscussionFullReads::new(Arc::clone(&store)));
        DiscussionBoot::new(store, full_reads, Arc::new(ContentWriteMonitor::default()))
    }

    fn marker_path() -> TreePath {
        TreePath::require(&format!("{DIRECTORY}/discussion.md")).unwrap()
    }

    fn marker_tombstone(target_missing: bool) -> BootTombstone {
        BootTombstone {
            tombstone: Tombstone {
                entry: EntryPath {
                    id: DiscussionId::require(ID).unwrap(),
                    name: EntryName::Marker,
                },
                file_name: ".pbpurge.discussion.md.0123456789abcdef".into(),
            },
            target_missing,
        }
    }

    fn written() -> StoreWrite {
        StoreWrite::Written(Written {
            versions: IndexMap::new(),
            tombstone: None,
        })
    }

    fn logs(block: impl FnOnce()) -> Vec<(Level, String, String)> {
        let recorder = Warnings::default();
        tracing::subscriber::with_default(recorder.clone(), block);
        std::mem::take(&mut *recorder.0.lock().unwrap())
    }

    fn matching_marker_history() -> FakeHistory {
        FakeHistory {
            head: Some(Box::new(|dirs| {
                assert_eq!(dirs, &[TreePath::require(DIRECTORY).unwrap()]);
                Some(IndexMap::from([(marker_path(), "committed-blob".into())]))
            })),
            blob_id: Some(Box::new(|bytes| {
                assert_eq!(bytes, b"committed bytes");
                Some("committed-blob".into())
            })),
            ..FakeHistory::default()
        }
    }

    #[test]
    fn a_tombstone_with_a_different_head_blob_is_never_restored() {
        let restores = Arc::new(AtomicUsize::new(0));
        let boot = boot(FakeStore {
            tombstone_bytes: Some(Box::new(|_| Ok(Some(b"uncommitted bytes".to_vec())))),
            restore: Some(Box::new({
                let restores = Arc::clone(&restores);
                move |_| {
                    restores.fetch_add(1, Ordering::Relaxed);
                    Ok(written())
                }
            })),
            ..FakeStore::default()
        });
        let history = FakeHistory {
            head: Some(Box::new(|dirs| {
                assert_eq!(dirs, &[TreePath::require(DIRECTORY).unwrap()]);
                Some(IndexMap::from([(marker_path(), "committed-blob".into())]))
            })),
            blob_id: Some(Box::new(|bytes| {
                assert_eq!(bytes, b"uncommitted bytes");
                Some("other-blob".into())
            })),
            ..FakeHistory::default()
        };

        let events = logs(|| {
            boot.restore_tombstones(&root(), &history, &[marker_tombstone(true)])
                .unwrap();
        });

        assert_eq!(
            restores.load(Ordering::Relaxed),
            0,
            "restored a mismatched tombstone"
        );
        assert_eq!(
            events,
            [(
                Level::WARN,
                format!("kept discussion tombstone for {ID}: HEAD blob does not match"),
                String::new()
            )]
        );
    }

    #[test]
    fn a_present_target_skips_history_and_store_entirely() {
        let boot = boot(FakeStore::default());
        let events = logs(|| {
            boot.restore_tombstones(&root(), &FakeHistory::default(), &[marker_tombstone(false)])
                .unwrap();
        });

        assert_eq!(
            events,
            [(
                Level::WARN,
                format!("kept discussion tombstone for {ID}: target is still present"),
                String::new()
            )]
        );
    }

    #[test]
    fn restore_continues_past_kept_and_written_tombstones_in_order() {
        let mut mismatch = marker_tombstone(true);
        mismatch.tombstone.file_name = ".pbpurge.discussion.md.123456789abcdef0".into();
        let mut comment = marker_tombstone(true);
        comment.tombstone.entry = EntryPath {
            id: DiscussionId::require(SECOND_ID).unwrap(),
            name: comment_name(THIRD_ID),
        };
        comment.tombstone.file_name = format!(".pbpurge.{THIRD_ID}.md.0123456789abcdef");
        let comment_directory = format!(".plainbase/discussions/{SECOND_ID}");
        let comment_path = format!("{comment_directory}/{THIRD_ID}.md");
        let restores = Arc::new(std::sync::Mutex::new(Vec::new()));
        let boot = boot(FakeStore {
            tombstone_bytes: Some(Box::new({
                let mismatched_name = mismatch.tombstone.file_name.clone();
                move |item| {
                    let bytes = if item.file_name == mismatched_name {
                        b"uncommitted bytes".as_slice()
                    } else {
                        b"committed bytes".as_slice()
                    };
                    Ok(Some(bytes.to_vec()))
                }
            })),
            restore: Some(Box::new({
                let restores = Arc::clone(&restores);
                move |item| {
                    restores.lock().unwrap().push(item.clone());
                    if item.entry.name == EntryName::Marker {
                        Ok(StoreWrite::Exists)
                    } else {
                        Ok(written())
                    }
                }
            })),
            ..FakeStore::default()
        });
        let history = FakeHistory {
            head: Some(Box::new({
                let comment_path = TreePath::require(&comment_path).unwrap();
                move |dirs| {
                    let path = match dirs[0].value().as_str() {
                        DIRECTORY => marker_path(),
                        directory if directory == comment_directory => comment_path.clone(),
                        _ => return None,
                    };
                    Some(IndexMap::from([(path, "committed-blob".into())]))
                }
            })),
            blob_id: Some(Box::new(|bytes| match bytes {
                b"committed bytes" => Some("committed-blob".into()),
                b"uncommitted bytes" => Some("other-blob".into()),
                _ => None,
            })),
            ..FakeHistory::default()
        };
        let marker = marker_tombstone(true);
        let events = logs(|| {
            boot.restore_tombstones(
                &root(),
                &history,
                &[
                    marker_tombstone(false),
                    mismatch,
                    comment.clone(),
                    marker.clone(),
                    comment.clone(),
                ],
            )
            .unwrap();
        });

        assert_eq!(
            *restores.lock().unwrap(),
            [
                comment.tombstone.clone(),
                marker.tombstone,
                comment.tombstone
            ]
        );
        assert_eq!(
            events,
            [
                (
                    Level::WARN,
                    format!("kept discussion tombstone for {ID}: target is still present"),
                    String::new()
                ),
                (
                    Level::WARN,
                    format!("kept discussion tombstone for {ID}: HEAD blob does not match"),
                    String::new()
                ),
                (
                    Level::INFO,
                    format!("restored committed discussion entry {comment_path}"),
                    String::new()
                ),
                (
                    Level::WARN,
                    format!(
                        "could not restore committed discussion entry {DIRECTORY}/discussion.md: Exists"
                    ),
                    String::new()
                ),
                (
                    Level::INFO,
                    format!("restored committed discussion entry {comment_path}"),
                    String::new()
                )
            ]
        );
    }

    #[test]
    fn every_unverifiable_proof_keeps_its_tombstone() {
        let target_head = IndexMap::from([(marker_path(), "committed-blob".into())]);
        let sibling_path = TreePath::require(&format!("{DIRECTORY}/{SECOND_ID}.md")).unwrap();
        let sibling_head = IndexMap::from([(sibling_path, "committed-blob".into())]);
        let cases = [
            ("missing bytes", Some(target_head.clone()), false, None),
            ("unknown blob", Some(target_head), true, None),
            (
                "missing target",
                Some(IndexMap::new()),
                true,
                Some("committed-blob"),
            ),
            ("unknown HEAD", None, true, Some("committed-blob")),
            ("unknown HEAD and blob", None, true, None),
            (
                "missing target and bytes",
                Some(IndexMap::new()),
                false,
                None,
            ),
            (
                "blob matches sibling only",
                Some(sibling_head),
                true,
                Some("committed-blob"),
            ),
        ];
        let mut actual = Vec::new();
        let mut expected = Vec::new();
        for (case, head, has_bytes, blob) in cases {
            let boot = boot(FakeStore {
                tombstone_bytes: Some(Box::new(move |_| {
                    Ok(has_bytes.then(|| b"committed bytes".to_vec()))
                })),
                ..FakeStore::default()
            });
            let history = FakeHistory {
                head: Some(Box::new(move |_| head.clone())),
                blob_id: Some(Box::new(move |bytes| {
                    assert!(has_bytes, "hashed missing tombstone bytes");
                    assert_eq!(bytes, b"committed bytes");
                    blob.map(str::to_owned)
                })),
                ..FakeHistory::default()
            };
            let events = logs(|| {
                boot.restore_tombstones(&root(), &history, &[marker_tombstone(true)])
                    .unwrap();
            });
            actual.push((case, events));
            expected.push((
                case,
                vec![(
                    Level::WARN,
                    format!("kept discussion tombstone for {ID}: HEAD blob does not match"),
                    String::new(),
                )],
            ));
        }
        assert_eq!(actual, expected);
    }

    #[test]
    fn a_restore_failure_propagates_and_stops_the_batch() {
        let heads = Arc::new(AtomicUsize::new(0));
        let history = FakeHistory {
            head: Some(Box::new({
                let heads = Arc::clone(&heads);
                move |_| {
                    heads.fetch_add(1, Ordering::Relaxed);
                    Some(IndexMap::from([(marker_path(), "committed-blob".into())]))
                }
            })),
            ..matching_marker_history()
        };
        let boot = boot(FakeStore {
            tombstone_bytes: Some(Box::new(|_| Ok(Some(b"committed bytes".to_vec())))),
            restore: Some(Box::new(|_| {
                Err(RootStoreError::Io(std::io::Error::other("restore failed")))
            })),
            ..FakeStore::default()
        });

        let mut next = marker_tombstone(true);
        next.tombstone.file_name = ".pbpurge.discussion.md.123456789abcdef0".into();
        let result = boot.restore_tombstones(&root(), &history, &[marker_tombstone(true), next]);

        assert!(
            matches!(&result, Err(DiscussionBootError::Store(RootStoreError::Io(error)))
                if error.to_string() == "restore failed"),
            "restore should return the store error, got {result:?}"
        );
        assert_eq!(
            heads.load(Ordering::Relaxed),
            1,
            "visited the next tombstone"
        );
    }

    #[test]
    fn restore_logs_each_refused_or_failed_store_outcome() {
        let cases = [
            (StoreWrite::Missing, "Missing"),
            (
                StoreWrite::Mismatch { current: None },
                "Mismatch(current=null)",
            ),
            (
                StoreWrite::Mismatch {
                    current: Some(EntryVersion { token: "t1".into() }),
                },
                "Mismatch(current=EntryVersion(token=t1))",
            ),
            (
                StoreWrite::Refused(Refused {
                    reason: "symlink".into(),
                }),
                "Refused(reason=symlink)",
            ),
            (
                StoreWrite::Failed(Failed {
                    cause: "io".into(),
                    residual: false,
                }),
                "Failed(cause=io, residual=false)",
            ),
            (
                StoreWrite::Failed(Failed {
                    cause: "io".into(),
                    residual: true,
                }),
                "Failed(cause=io, residual=true)",
            ),
        ];
        let history = matching_marker_history();
        for (outcome, detail) in cases {
            let boot = boot(FakeStore {
                tombstone_bytes: Some(Box::new(|_| Ok(Some(b"committed bytes".to_vec())))),
                restore: Some(Box::new(move |_| Ok(outcome.clone()))),
                ..FakeStore::default()
            });
            let events = logs(|| {
                boot.restore_tombstones(&root(), &history, &[marker_tombstone(true)])
                    .unwrap();
            });

            assert_eq!(
                events,
                [(
                    Level::WARN,
                    format!(
                        "could not restore committed discussion entry {DIRECTORY}/discussion.md: {detail}"
                    ),
                    String::new(),
                )]
            );
        }
    }

    #[test]
    fn a_tombstone_read_failure_propagates_even_when_head_is_unverifiable() {
        let boot = boot(FakeStore {
            tombstone_bytes: Some(Box::new(|_| {
                Err(RootStoreError::Unavailable(RootUnavailable {
                    root: root(),
                    reason: UnavailableCause::Vanished,
                }))
            })),
            ..FakeStore::default()
        });
        let history = FakeHistory {
            head: Some(Box::new(|_| None)),
            ..FakeHistory::default()
        };

        let error = boot
            .restore_tombstones(&root(), &history, &[marker_tombstone(true)])
            .unwrap_err();

        assert!(
            matches!(error, DiscussionBootError::Unavailable(unavailable) if unavailable.root == root() && unavailable.reason == UnavailableCause::Vanished)
        );
    }

    fn raw_entry(name: EntryName, bytes: &[u8], complete: bool) -> RawEntry {
        RawEntry::new(
            name,
            bytes.to_vec(),
            EntryVersion {
                token: "version".into(),
            },
            complete,
            None,
        )
    }

    fn comment_name(id: &str) -> EntryName {
        EntryName::parse(&format!("{id}.md")).unwrap()
    }

    fn changed_marker() -> EntriesRead {
        EntriesRead::Present {
            entries: vec![raw_entry(EntryName::Marker, b"new body", true)],
            comment_count: 0,
        }
    }

    #[test]
    fn reconcile_skips_all_reads_when_head_cannot_be_verified() {
        let boot = boot(FakeStore::default());
        let history = FakeHistory {
            head: Some(Box::new(|dirs| {
                assert_eq!(dirs, &[TreePath::require(DIRECTORY).unwrap()]);
                None
            })),
            ..FakeHistory::default()
        };
        let events = logs(|| {
            boot.reconcile_batch(&root(), &history, &[DiscussionId::require(ID).unwrap()])
                .unwrap();
        });

        assert_eq!(
            events,
            [(
                Level::WARN,
                "could not verify discussion HEAD for root notes; skipping 1 id(s)".into(),
                String::new()
            )]
        );
    }

    #[test]
    fn reconcile_compares_each_entry_with_its_own_head_path() {
        const MARKER: &[u8] = b"changed marker\r\n\0";
        let reads = AtomicUsize::new(0);
        let boot = boot(FakeStore {
            read: Some(Box::new(move |id| {
                match reads.fetch_add(1, Ordering::Relaxed) {
                    0 => {
                        assert_eq!(id.value(), SECOND_ID);
                        Ok(EntriesRead::Absent)
                    }
                    1 => {
                        assert_eq!(id.value(), ID);
                        Ok(EntriesRead::Present {
                            entries: vec![
                                raw_entry(comment_name(THIRD_ID), b"incomplete", false),
                                raw_entry(
                                    comment_name("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d"),
                                    b"unhashable",
                                    true,
                                ),
                                raw_entry(comment_name(ID), b"unchanged", true),
                                raw_entry(EntryName::Marker, MARKER, true),
                                raw_entry(comment_name(SECOND_ID), b"new comment", true),
                            ],
                            comment_count: 4,
                        })
                    }
                    _ => panic!("unexpected extra read"),
                }
            })),
            ..FakeStore::default()
        });
        let heads = AtomicUsize::new(0);
        let commits = AtomicUsize::new(0);
        let history = FakeHistory {
            head: Some(Box::new(move |dirs| {
                assert_eq!(heads.fetch_add(1, Ordering::Relaxed), 0);
                assert_eq!(dirs.len(), 2);
                assert_eq!(
                    dirs[0].value(),
                    format!(".plainbase/discussions/{SECOND_ID}")
                );
                assert_eq!(dirs[1].value(), DIRECTORY);
                Some(IndexMap::from([
                    (
                        TreePath::require(&format!("{DIRECTORY}/{ID}.md")).unwrap(),
                        "same".into(),
                    ),
                    (marker_path(), "old marker".into()),
                    (
                        TreePath::require(&format!(
                            ".plainbase/discussions/{SECOND_ID}/discussion.md"
                        ))
                        .unwrap(),
                        "added".into(),
                    ),
                ]))
            })),
            blob_id: Some(Box::new(|bytes| match bytes {
                b"new comment" => Some("added".into()),
                b"unchanged" => Some("same".into()),
                MARKER => Some("new marker".into()),
                b"unhashable" => None,
                _ => panic!("unexpected bytes to hash"),
            })),
            commit: Some(Box::new(move |changes, message, author, committer| {
                assert_eq!(commits.fetch_add(1, Ordering::Relaxed), 0);
                assert_eq!(
                    changes,
                    [
                        HistoryChange::Put {
                            path: marker_path(),
                            bytes: MARKER.to_vec(),
                        },
                        HistoryChange::Put {
                            path: TreePath::require(&format!("{DIRECTORY}/{SECOND_ID}.md"))
                                .unwrap(),
                            bytes: b"new comment".to_vec(),
                        },
                    ]
                );
                assert_eq!(message, format!("discussion: reconcile {ID}"));
                assert_eq!(author.name, "Plainbase");
                assert_eq!(author.email, "plainbase@localhost");
                assert_eq!(author, committer);
                Ok(CommitOutcome::Committed {
                    sha: None,
                    commit: None,
                })
            })),
        };
        let events = logs(|| {
            boot.reconcile_batch(
                &root(),
                &history,
                &[
                    DiscussionId::require(SECOND_ID).unwrap(),
                    DiscussionId::require(ID).unwrap(),
                ],
            )
            .unwrap();
        });

        assert_eq!(
            events,
            [(
                Level::INFO,
                format!("reconciled discussion {ID} at boot for root notes"),
                String::new()
            )]
        );
    }

    #[test]
    fn reconcile_continues_past_every_commit_outcome() {
        let boot = boot(FakeStore {
            read: Some(Box::new(|_| Ok(changed_marker()))),
            ..FakeStore::default()
        });
        let commits = AtomicUsize::new(0);
        let history = FakeHistory {
            head: Some(Box::new(|_| Some(IndexMap::new()))),
            blob_id: Some(Box::new(|_| Some("new".into()))),
            commit: Some(Box::new(move |_, _, _, _| {
                let cause = || {
                    Box::new(HistoryCommandException::with_source(
                        "ref update failed",
                        HistoryCommandException::with_source(
                            "git exited",
                            std::io::Error::other("backend detail"),
                        ),
                    ))
                };
                Ok(match commits.fetch_add(1, Ordering::Relaxed) {
                    0 | 3 => CommitOutcome::Committed {
                        sha: None,
                        commit: None,
                    },
                    1 => CommitOutcome::NotCommitted { cause: cause() },
                    2 => CommitOutcome::Unknown { cause: cause() },
                    _ => panic!("unexpected extra commit"),
                })
            })),
        };
        let events = logs(|| {
            boot.reconcile_batch(
                &root(),
                &history,
                &[
                    DiscussionId::require(ID).unwrap(),
                    DiscussionId::require(SECOND_ID).unwrap(),
                    DiscussionId::require(THIRD_ID).unwrap(),
                    DiscussionId::require(FOURTH_ID).unwrap(),
                ],
            )
            .unwrap();
        });

        let chain = "ref update failed: git exited: backend detail";
        assert_eq!(events.len(), 4);
        assert_eq!(
            events[0],
            (
                Level::INFO,
                format!("reconciled discussion {ID} at boot for root notes"),
                String::new()
            )
        );
        assert_eq!(
            events[1],
            (
                Level::WARN,
                format!("discussion reconcile was not committed for root notes, id {SECOND_ID}"),
                chain.into()
            )
        );
        assert_eq!(
            events[2],
            (
                Level::WARN,
                format!("discussion reconcile outcome is unknown for root notes, id {THIRD_ID}"),
                chain.into()
            )
        );
        assert_eq!(
            events[3],
            (
                Level::INFO,
                format!("reconciled discussion {FOURTH_ID} at boot for root notes"),
                String::new()
            )
        );
    }

    #[test]
    fn reconcile_uses_the_configured_author_and_committer() {
        let store: Arc<dyn DiscussionStore> = Arc::new(FakeStore {
            read: Some(Box::new(|_| Ok(changed_marker()))),
            ..FakeStore::default()
        });
        let identity = CommitIdentity {
            name: "Notes Maintainer".into(),
            email: "maintainer@example.test".into(),
        };
        let full_reads = Arc::new(DiscussionFullReads::new(Arc::clone(&store)));
        let boot = DiscussionBoot::with_identity(
            store,
            full_reads,
            Arc::new(ContentWriteMonitor::default()),
            identity.clone(),
        );
        let identities = Arc::new(std::sync::Mutex::new(Vec::new()));
        let history = FakeHistory {
            head: Some(Box::new(|_| Some(IndexMap::new()))),
            blob_id: Some(Box::new(|_| Some("new".into()))),
            commit: Some(Box::new({
                let identities = Arc::clone(&identities);
                move |_, _, author, committer| {
                    identities
                        .lock()
                        .unwrap()
                        .push((author.clone(), committer.clone()));
                    Ok(CommitOutcome::Committed {
                        sha: None,
                        commit: None,
                    })
                }
            })),
        };

        logs(|| {
            boot.reconcile_batch(&root(), &history, &[DiscussionId::require(ID).unwrap()])
                .unwrap();
        });

        assert_eq!(*identities.lock().unwrap(), [(identity.clone(), identity)]);
    }

    #[test]
    fn reconcile_skips_symlinked_failed_and_over_limit_reads_silently() {
        let boot = boot(FakeStore {
            read: Some(Box::new(|id| {
                Ok(match id.value().as_str() {
                    ID => EntriesRead::Symlinked(Symlinked {
                        entry: "discussion.md".into(),
                    }),
                    SECOND_ID => EntriesRead::Failed { cause: "io".into() },
                    THIRD_ID => EntriesRead::TooMany(TooMany {
                        count: 1_001,
                        marker: Some(raw_entry(EntryName::Marker, b"new body", true)),
                    }),
                    id => {
                        return Err(RootStoreError::Io(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            format!("unexpected discussion {id}"),
                        )));
                    }
                })
            })),
            ..FakeStore::default()
        });
        let hashes = Arc::new(AtomicUsize::new(0));
        let commits = Arc::new(AtomicUsize::new(0));
        let history = FakeHistory {
            head: Some(Box::new(|_| Some(IndexMap::new()))),
            blob_id: Some(Box::new({
                let hashes = Arc::clone(&hashes);
                move |_| {
                    hashes.fetch_add(1, Ordering::Relaxed);
                    Some("new".into())
                }
            })),
            commit: Some(Box::new({
                let commits = Arc::clone(&commits);
                move |_, _, _, _| {
                    commits.fetch_add(1, Ordering::Relaxed);
                    Ok(CommitOutcome::Committed {
                        sha: None,
                        commit: None,
                    })
                }
            })),
        };
        let ids = [ID, SECOND_ID, THIRD_ID].map(|id| DiscussionId::require(id).unwrap());

        let events = logs(|| {
            boot.reconcile_batch(&root(), &history, &ids).unwrap();
        });

        assert_eq!(
            (
                hashes.load(Ordering::Relaxed),
                commits.load(Ordering::Relaxed),
                events
            ),
            (0, 0, Vec::new()),
            "skipped reads must not hash, commit or log"
        );
    }

    #[test]
    fn reconcile_preserves_typed_store_and_commit_failures() {
        let mut history = FakeHistory {
            head: Some(Box::new(|_| Some(IndexMap::new()))),
            ..FakeHistory::default()
        };
        let id = DiscussionId::require(ID).unwrap();
        let failure = boot(FakeStore {
            read: Some(Box::new(|_| {
                Err(RootStoreError::Io(std::io::Error::other("symlink: notes")))
            })),
            ..FakeStore::default()
        })
        .reconcile_batch(&root(), &history, std::slice::from_ref(&id))
        .unwrap_err();
        assert!(matches!(
            failure,
            DiscussionBootError::Store(RootStoreError::Io(_))
        ));
        assert_eq!(failure.to_string(), "symlink: notes");

        history.blob_id = Some(Box::new(|_| Some("new".into())));
        history.commit = Some(Box::new(|_, _, _, _| {
            Err(HistoryError::Command(HistoryCommandException::with_source(
                "git commit failed",
                std::io::Error::other("detail"),
            )))
        }));
        let boot = boot(FakeStore {
            read: Some(Box::new(|_| Ok(changed_marker()))),
            ..FakeStore::default()
        });
        let events = logs(|| {
            let failure = boot.reconcile_batch(&root(), &history, &[id]).unwrap_err();
            assert!(matches!(
                failure,
                DiscussionBootError::History(HistoryError::Command(_))
            ));
            assert_eq!(error_chain(&failure), "git commit failed: detail");
        });
        assert!(events.is_empty());
    }

    #[test]
    fn reconcile_reads_from_the_store_owned_by_the_full_read_permit() {
        let permitted_reads = Arc::new(AtomicUsize::new(0));
        let permit_store = Arc::new(FakeStore {
            read: Some(Box::new({
                let permitted_reads = Arc::clone(&permitted_reads);
                move |_| {
                    permitted_reads.fetch_add(1, Ordering::Relaxed);
                    Ok(EntriesRead::Absent)
                }
            })),
            ..FakeStore::default()
        });
        let restore_store = Arc::new(FakeStore {
            read: Some(Box::new(|_| {
                Err(RootStoreError::Io(std::io::Error::other(
                    "reconcile bypassed the full-read permit's store",
                )))
            })),
            ..FakeStore::default()
        });
        let boot = DiscussionBoot::new(
            restore_store,
            Arc::new(DiscussionFullReads::new(permit_store)),
            Arc::new(ContentWriteMonitor::default()),
        );
        let history = FakeHistory {
            head: Some(Box::new(|_| Some(IndexMap::new()))),
            ..FakeHistory::default()
        };

        let result = boot.reconcile_batch(&root(), &history, &[DiscussionId::require(ID).unwrap()]);

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(permitted_reads.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn reconcile_reads_and_hashes_before_the_monitor_and_releases_the_permit_before_commit() {
        let boot = boot(FakeStore {
            read: Some(Box::new(|_| Ok(changed_marker()))),
            ..FakeStore::default()
        });
        let full_reads = Arc::clone(boot.full_reads());
        let monitor = Arc::clone(&boot.monitor);
        let (hashed, hash_finished) = mpsc::channel();
        let (committed, commit_finished) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let timeout = Duration::from_secs(10);
        let history = FakeHistory {
            head: Some(Box::new(|_| Some(IndexMap::new()))),
            blob_id: Some(Box::new({
                let full_reads = Arc::clone(&full_reads);
                move |_| {
                    let (attempting, attempt) = mpsc::sync_channel(0);
                    let (acquired, acquired_permit) = mpsc::channel();
                    let full_reads = Arc::clone(&full_reads);
                    let contender = std::thread::spawn(move || {
                        attempting.send(()).unwrap();
                        full_reads.with_permit(|| acquired.send(()).unwrap());
                    });
                    attempt.recv_timeout(timeout).unwrap();
                    let permit_during_hash =
                        acquired_permit.recv_timeout(Duration::from_millis(100));
                    hashed
                        .send((permit_during_hash, acquired_permit, contender))
                        .unwrap();
                    Some("new".into())
                }
            })),
            commit: Some(Box::new(move |_, _, _, _| {
                full_reads.with_permit(|| committed.send(()).unwrap());
                Ok(CommitOutcome::Committed {
                    sha: None,
                    commit: None,
                })
            })),
        };

        let (worker, hash_witness) = monitor.with_lock(|| {
            let worker = std::thread::spawn(move || {
                logs(|| {
                    let result = boot.reconcile_batch(
                        &root(),
                        &history,
                        &[DiscussionId::require(ID).unwrap()],
                    );
                    finished.send(result).unwrap();
                })
            });
            let hash_witness = hash_finished
                .recv_timeout(timeout)
                .expect("read and hash must run outside the monitor");
            assert_eq!(
                commit_finished.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            (worker, hash_witness)
        });
        done.recv_timeout(timeout)
            .expect("commit must run after the monitor is free and the read permit is released")
            .unwrap();
        let events = worker.join().unwrap();
        commit_finished.try_recv().unwrap();
        let (permit_during_hash, _acquired_permit, contender) = hash_witness;
        contender.join().unwrap();
        assert_eq!(
            permit_during_hash,
            Err(mpsc::RecvTimeoutError::Timeout),
            "a contender acquired the full-read permit during hashing"
        );
        assert_eq!(
            events,
            [(
                Level::INFO,
                format!("reconciled discussion {ID} at boot for root notes"),
                String::new()
            )],
            "the reconcile worker must capture its own event"
        );
    }

    #[test]
    fn matching_tombstones_restore_in_order_and_keep_the_store_outcome_in_the_log() {
        let calls = AtomicUsize::new(0);
        let boot = boot(FakeStore {
            tombstone_bytes: Some(Box::new(|_| Ok(Some(b"committed bytes".to_vec())))),
            restore: Some(Box::new(move |tombstone| {
                let call = calls.fetch_add(1, Ordering::Relaxed);
                match call {
                    0 => {
                        assert!(tombstone.file_name.ends_with("0123456789abcdef"));
                        Ok(StoreWrite::Exists)
                    }
                    1 => {
                        assert!(tombstone.file_name.ends_with("123456789abcdef0"));
                        Ok(written())
                    }
                    _ => panic!("unexpected extra restore"),
                }
            })),
            ..FakeStore::default()
        });
        let first = marker_tombstone(true);
        let mut second = first.clone();
        second.tombstone.file_name = ".pbpurge.discussion.md.123456789abcdef0".into();
        let events = logs(|| {
            boot.restore_tombstones(&root(), &matching_marker_history(), &[first, second])
                .unwrap();
        });

        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0],
            (
                Level::WARN,
                format!(
                    "could not restore committed discussion entry {DIRECTORY}/discussion.md: Exists"
                ),
                String::new()
            )
        );
        assert_eq!(
            events[1],
            (
                Level::INFO,
                format!("restored committed discussion entry {DIRECTORY}/discussion.md"),
                String::new()
            )
        );
    }

    #[test]
    fn unverifiable_tombstones_stay_in_place() {
        let history = matching_marker_history();
        let events = logs(|| {
            boot(FakeStore {
                tombstone_bytes: Some(Box::new(|_| Ok(None))),
                ..FakeStore::default()
            })
            .restore_tombstones(&root(), &history, &[marker_tombstone(true)])
            .unwrap();

            let boot = boot(FakeStore {
                tombstone_bytes: Some(Box::new(|_| Ok(Some(b"committed bytes".to_vec())))),
                ..FakeStore::default()
            });
            let unknown_blob = FakeHistory {
                blob_id: Some(Box::new(|_| None)),
                ..matching_marker_history()
            };
            boot.restore_tombstones(&root(), &unknown_blob, &[marker_tombstone(true)])
                .unwrap();

            let missing_path = FakeHistory {
                head: Some(Box::new(|_| Some(IndexMap::new()))),
                ..matching_marker_history()
            };
            boot.restore_tombstones(&root(), &missing_path, &[marker_tombstone(true)])
                .unwrap();

            let unverified_head = FakeHistory {
                head: Some(Box::new(|_| None)),
                ..matching_marker_history()
            };
            boot.restore_tombstones(&root(), &unverified_head, &[marker_tombstone(true)])
                .unwrap();
        });

        assert_eq!(events.len(), 4);
        let expected = format!("kept discussion tombstone for {ID}: HEAD blob does not match");
        assert!(events.iter().all(|(level, message, error)| {
            *level == Level::WARN && message == &expected && error.is_empty()
        }));
    }

    #[test]
    fn reconcile_batches_head_and_commits_exact_changed_bytes_in_entry_order() {
        const MARKER: &[u8] = b"changed marker\r\n\0";
        let reads = AtomicUsize::new(0);
        let boot = boot(FakeStore {
            read: Some(Box::new(move |id| {
                match reads.fetch_add(1, Ordering::Relaxed) {
                    0 => {
                        assert_eq!(id.value(), SECOND_ID);
                        Ok(EntriesRead::Absent)
                    }
                    1 => {
                        assert_eq!(id.value(), ID);
                        Ok(EntriesRead::Present {
                            entries: vec![
                                raw_entry(comment_name(SECOND_ID), b"new comment", true),
                                raw_entry(comment_name(ID), b"unchanged", true),
                                raw_entry(EntryName::Marker, MARKER, true),
                                raw_entry(comment_name(THIRD_ID), b"incomplete", false),
                                raw_entry(
                                    comment_name("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d"),
                                    b"unhashable",
                                    true,
                                ),
                            ],
                            comment_count: 4,
                        })
                    }
                    _ => panic!("unexpected extra read"),
                }
            })),
            ..FakeStore::default()
        });
        let heads = AtomicUsize::new(0);
        let commits = AtomicUsize::new(0);
        let history = FakeHistory {
            head: Some(Box::new(move |dirs| {
                assert_eq!(heads.fetch_add(1, Ordering::Relaxed), 0);
                assert_eq!(dirs.len(), 2);
                assert_eq!(
                    dirs[0].value(),
                    format!(".plainbase/discussions/{SECOND_ID}")
                );
                assert_eq!(dirs[1].value(), DIRECTORY);
                Some(IndexMap::from([
                    (
                        TreePath::require(&format!("{DIRECTORY}/{ID}.md")).unwrap(),
                        "same".into(),
                    ),
                    (marker_path(), "old marker".into()),
                ]))
            })),
            blob_id: Some(Box::new(|bytes| match bytes {
                b"new comment" => Some("added".into()),
                b"unchanged" => Some("same".into()),
                MARKER => Some("new marker".into()),
                b"unhashable" => None,
                _ => panic!("unexpected bytes to hash"),
            })),
            commit: Some(Box::new(move |changes, message, author, committer| {
                assert_eq!(commits.fetch_add(1, Ordering::Relaxed), 0);
                assert_eq!(changes.len(), 2);
                assert_eq!(
                    changes[0],
                    HistoryChange::Put {
                        path: TreePath::require(&format!("{DIRECTORY}/{SECOND_ID}.md")).unwrap(),
                        bytes: b"new comment".to_vec(),
                    }
                );
                assert_eq!(
                    changes[1],
                    HistoryChange::Put {
                        path: marker_path(),
                        bytes: MARKER.to_vec()
                    }
                );
                assert_eq!(message, format!("discussion: reconcile {ID}"));
                assert_eq!(author.name, "Plainbase");
                assert_eq!(author.email, "plainbase@localhost");
                assert_eq!(author, committer);
                Ok(CommitOutcome::Committed {
                    sha: None,
                    commit: None,
                })
            })),
        };
        let events = logs(|| {
            boot.reconcile_batch(
                &root(),
                &history,
                &[
                    DiscussionId::require(SECOND_ID).unwrap(),
                    DiscussionId::require(ID).unwrap(),
                ],
            )
            .unwrap();
        });

        assert_eq!(
            events,
            [(
                Level::INFO,
                format!("reconciled discussion {ID} at boot for root notes"),
                String::new()
            )]
        );
    }

    #[test]
    fn reconcile_logs_both_failed_outcomes_with_their_sources_and_continues() {
        let boot = boot(FakeStore {
            read: Some(Box::new(|_| Ok(changed_marker()))),
            ..FakeStore::default()
        });
        let commits = AtomicUsize::new(0);
        let history = FakeHistory {
            head: Some(Box::new(|_| Some(IndexMap::new()))),
            blob_id: Some(Box::new(|_| Some("new".into()))),
            commit: Some(Box::new(move |_, _, _, _| {
                let cause = || {
                    Box::new(HistoryCommandException::with_source(
                        "ref update failed",
                        HistoryCommandException::with_source(
                            "git exited",
                            std::io::Error::other("backend detail"),
                        ),
                    ))
                };
                Ok(match commits.fetch_add(1, Ordering::Relaxed) {
                    0 => CommitOutcome::NotCommitted { cause: cause() },
                    1 => CommitOutcome::Unknown { cause: cause() },
                    2 => CommitOutcome::Committed {
                        sha: None,
                        commit: None,
                    },
                    _ => panic!("unexpected extra commit"),
                })
            })),
        };
        let events = logs(|| {
            boot.reconcile_batch(
                &root(),
                &history,
                &[
                    DiscussionId::require(ID).unwrap(),
                    DiscussionId::require(SECOND_ID).unwrap(),
                    DiscussionId::require(THIRD_ID).unwrap(),
                ],
            )
            .unwrap();
        });

        let chain = "ref update failed: git exited: backend detail";
        assert_eq!(events.len(), 3);
        assert_eq!(
            events[0],
            (
                Level::WARN,
                format!("discussion reconcile was not committed for root notes, id {ID}"),
                chain.into()
            )
        );
        assert_eq!(
            events[1],
            (
                Level::WARN,
                format!("discussion reconcile outcome is unknown for root notes, id {SECOND_ID}"),
                chain.into()
            )
        );
        assert_eq!(
            events[2],
            (
                Level::INFO,
                format!("reconciled discussion {THIRD_ID} at boot for root notes"),
                String::new()
            )
        );
    }
}
