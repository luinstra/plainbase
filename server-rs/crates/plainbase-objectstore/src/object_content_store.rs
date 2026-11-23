//! Port of `server/src/main/kotlin/com/plainbase/frameworks/objectstore/ObjectContentStore.kt`.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arc_swap::ArcSwapOption;
use indexmap::IndexSet;
use plainbase_domain::content::{ContentEntry, ContentStat, ScanResult, StoreRead, TreePath};
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{
    BindingEpoch, ObjectManifest, ObjectManifestProvider, RootBinding, RowsAtStart,
};
use plainbase_domain::service::RootStoreError;
use plainbase_fs::{
    FileAtomics, GlobPathError, IgnoreRules, LocalContentStore, RealFileAtomics,
    absolute_normalized, is_blank,
};
use tokio_util::sync::CancellationToken;

use crate::{
    ClientError, Listing, MirrorState, ObjectBucketLister, ObjectGeneration,
    ObjectHistoryBundleStore, ObjectIo, ObjectListError, ObjectMirrorFiles, ObjectStoreClient,
};

/// Large recovery transfers need more time than page operations. Keep a finite whole-request
/// deadline so a hung endpoint cannot block boot forever, and retain the ordinary connect bound.
pub const BUNDLE_TRANSFER_TIMEOUT_MILLIS: u64 = 10 * 60 * 1000;

/// Default number of concurrent fetches while hydrating. Polling fetches sequentially.
pub const FETCH_PARALLELISM: usize = 64;

/// Default per-chunk bound on bytes actually fetched while hydrating or polling.
pub const FETCH_BYTE_BUDGET: i64 = 64 * 1024 * 1024;

/// Reads the durable rows and their epoch together, before a generation's first LIST page.
pub type RowsAtStartProvider = dyn Fn() -> Result<RowsAtStart, StoreError> + Send + Sync;

/// Configuration shared by the mirror, bucket lister and history transfer.
pub struct ObjectContentStoreOptions {
    /// The derived mirror's local path. Construction never creates it.
    pub mirror_root: PathBuf,
    /// The endpoint, bucket and prefix identity stamped into each observed generation.
    pub binding: RootBinding,
    /// Empty, or the configured object prefix followed by a slash.
    pub key_prefix: String,
    /// Captures the rows and epoch together so the proof cannot borrow a newer epoch.
    pub rows_at_start: Arc<RowsAtStartProvider>,
    /// The same eligibility rules used by the local mirror.
    pub ignore_rules: IgnoreRules,
    /// Filesystem operations for applying raw bucket files.
    pub atomics: Arc<dyn FileAtomics>,
}

impl ObjectContentStoreOptions {
    /// Supplies ordinary mirror defaults. An offline store without an index has no rows to
    /// cover and its observations cannot establish that any indexed binding is gone.
    pub fn new(mirror_root: PathBuf, binding: RootBinding, key_prefix: String) -> Self {
        Self {
            mirror_root,
            binding,
            key_prefix,
            rows_at_start: Arc::new(|| {
                Ok(RowsAtStart {
                    rows: IndexSet::new(),
                    binding_epoch: BindingEpoch::new(0),
                })
            }),
            ignore_rules: IgnoreRules::default(),
            atomics: Arc::new(RealFileAtomics),
        }
    }
}

impl fmt::Debug for ObjectContentStoreOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectContentStoreOptions")
            .finish_non_exhaustive()
    }
}

type MirrorProbe = Box<dyn Fn(&Path) -> bool + Send + Sync>;

/// The bucket owns the content. The local mirror is derived, deletable read state. Its reads
/// retain the local store's snapshot gates, NFC collision policy and retained raw filenames.
/// Git uses the same local tree for working paths. A network outage does not make it unavailable.
///
/// Writes must land in the bucket before they are applied locally. A recorded ETag means the
/// mirror bytes equal that bucket generation. Missing state requires a bucket read-back. Network
/// work uses the private runtime on the calling thread, outside the local apply lock.
/// Polling rechecks the recorded generation and live dirty state before applying a fetched key,
/// so a concurrent write or pending recovery keeps its bytes. Boot hydrates under the data
/// directory lock, with the first LIST serving as the credential and TLS self-check. Construction
/// leaves hydration explicit so a preview never creates the mirror.
pub struct ObjectContentStore<C: ObjectStoreClient + ?Sized> {
    client: Arc<C>,
    // Writers already serialize on the pipeline monitor, so blocking the caller stalls one save at a time.
    io: Arc<ObjectIo>,
    mirror: Arc<LocalContentStore>,
    state: Arc<MirrorState>,
    binding: RootBinding,
    rows_at_start: Arc<RowsAtStartProvider>,
    key_prefix: String,
    mirror_root: PathBuf,
    ignore_rules: IgnoreRules,
    atomics: Arc<dyn FileAtomics>,
    // Publish only full, live LIST observations as immutable values. A failed page leaves the
    // previous generation in place, and a restarted store has no observation until it lists.
    generation: ArcSwapOption<ObjectGeneration>,
    // Bound by hydration to the tree it materializes. Before that, preview can read whatever is
    // present without claiming that there is a tree to lose.
    mirror_probe: ArcSwapOption<MirrorProbe>,
    // Serialize short mirror writes and their ETag updates and persistence, including per-key
    // rechecks after network work. Never hold this lock across a network call.
    apply_lock: Mutex<()>,
}

impl<C: ObjectStoreClient + ?Sized> fmt::Debug for ObjectContentStore<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectContentStore").finish_non_exhaustive()
    }
}

impl<C: ObjectStoreClient + ?Sized> ObjectContentStore<C> {
    /// Creates a store without listing the bucket, materializing the mirror or attesting to it.
    pub fn new(
        client: Arc<C>,
        io: Arc<ObjectIo>,
        mirror: Arc<LocalContentStore>,
        state: Arc<MirrorState>,
        options: ObjectContentStoreOptions,
    ) -> io::Result<Self> {
        Ok(Self {
            client,
            io,
            mirror,
            state,
            binding: options.binding,
            rows_at_start: options.rows_at_start,
            key_prefix: options.key_prefix,
            mirror_root: absolute_normalized(&options.mirror_root)?,
            ignore_rules: options.ignore_rules,
            atomics: options.atomics,
            generation: ArcSwapOption::empty(),
            mirror_probe: ArcSwapOption::empty(),
            apply_lock: Mutex::new(()),
        })
    }

    /// The served mirror adapter, also used to resolve retained repository paths for Git.
    pub fn mirror(&self) -> &Arc<LocalContentStore> {
        &self.mirror
    }

    /// Identifies the bucket named by the durable binding latch.
    pub fn binding(&self) -> &RootBinding {
        &self.binding
    }

    /// Checks the served tree. Before hydration a missing mirror is honest empty preview state.
    /// Afterwards a lost mirror must not make indexed pages disappear. A directory inode can be
    /// reused, so reject a blank mirror too when the latest LIST held pages. The live LIST lets a
    /// drained bucket become legitimately empty and covers pages first populated by a poll.
    #[must_use = "mirror availability determines whether a missing read can report no bytes"]
    pub fn available(&self) -> Result<bool, RootStoreError> {
        let probe = self.mirror_probe.load();
        let Some(probe) = probe.as_ref() else {
            return Ok(true);
        };
        // The mirror is app-owned derived state that nobody intentionally empties. A blank mirror
        // is lost if the live LIST still has pages. Operators can empty a local root, so it stays available.
        let bucket_holds_pages = self
            .generation
            .load()
            .as_ref()
            .is_some_and(|generation| !generation.listed.is_empty());
        Ok(probe(&self.mirror_root) && !(bucket_holds_pages && is_blank(&self.mirror_root)))
    }

    /// Scans only the mirror. Before hydration, a missing tree is empty with no walk authority.
    /// After hydration, a missing tree yields the local I/O failure so root-loss classification
    /// can skip it and carry the old snapshot forward.
    pub fn scan(&self) -> Result<ScanResult, RootStoreError> {
        if self.mirror_probe.load().is_none() && !self.mirror_root.is_dir() {
            return Ok(ScanResult {
                files: Vec::new(),
                folders: Vec::new(),
                issues: Vec::new(),
                complete: false,
            });
        }
        let mut scanned = self.mirror.scan()?;
        // A complete walk is only one prerequisite for an absence proof. The index also
        // requires selected page bytes and passing binding and proof checks. An incomplete scan
        // still serves the files it did find and supplies no new retirement evidence.
        scanned.complete = self.mirror_holds_generation()?;
        Ok(scanned)
    }

    fn mirror_holds_generation(&self) -> Result<bool, RootStoreError> {
        let current = self.generation.load();
        let Some(current) = current.as_ref() else {
            return Ok(false);
        };
        for (path, entry) in &current.listed {
            // A directory, a stale ETag, or a missing file after a failed GET cannot witness bytes.
            if !self
                .mirror_has_raw(&entry.raw_relative)
                .map_err(|error| RootStoreError::Other(Box::new(error)))?
                || self.state.etag_of(path).as_ref() != Some(&entry.etag)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The most recent complete bucket observation, if this store has made one.
    #[must_use]
    pub fn latest_manifest(&self) -> Option<ObjectManifest> {
        self.generation
            .load()
            .as_ref()
            .map(|current| ObjectManifest {
                binding: current.binding.clone(),
                listed: current.listed.keys().cloned().collect(),
                rows_at_start: current.rows_at_start.clone(),
                binding_epoch: current.binding_epoch,
            })
    }

    /// Forgets old ETags before hydrating an untrusted binding. Equal opaque tokens from two
    /// buckets do not prove equal bytes. Refetch so the binding latch witnesses bytes from the
    /// new bucket, and invalidate paths through the same seam as ordinary mirror updates.
    pub fn rebind(&self) {
        let known = self.state.snapshot();
        if known.is_empty() {
            return;
        }
        {
            let _apply = self
                .apply_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for path in known.keys() {
                self.state.invalidate(path);
            }
            self.state.persist();
        }
        tracing::warn!(
            "root binding {} is not TRUSTED: forgetting the recorded generation of all {} mirror file(s) so the next hydrate re-fetches every one of them FROM THIS BUCKET. A binding is witnessed with bytes we fetched from it, never with bytes we happen to still be holding",
            self.binding.value(),
            known.len()
        );
    }

    /// Serves retained local bytes, even when the bucket cannot be reached.
    pub fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.mirror.read(path)
    }

    /// Probes availability only on a miss. Use the hybrid's probe so an absent preview mirror
    /// reports no bytes. The durable index decides whether any page was deleted.
    pub fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        match self.read(path)? {
            Some(bytes) => Ok(StoreRead::Bytes(bytes)),
            None if self.available()? => Ok(StoreRead::NoBytes),
            None => Ok(StoreRead::RootDown),
        }
    }

    /// Lists immediate children from the mirror's current snapshot.
    pub fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.mirror.list(dir)
    }

    /// Stats an entry through the local mirror.
    #[must_use]
    pub fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.mirror.stat(path)
    }

    /// Closes the owned client at command exit or server shutdown. The mirror is plain files.
    pub fn close(&self) {
        self.client.close();
    }

    /// Borrows the file operations shared by scan, hydration and polling.
    fn mirror_files(&self) -> ObjectMirrorFiles<'_> {
        ObjectMirrorFiles::new(
            &self.mirror_root,
            &self.mirror,
            &self.ignore_rules,
            &*self.atomics,
        )
    }

    /// Captures a complete bucket generation for the caller to publish. The caller supplies the
    /// page bridge so a poll can cancel an in-flight request independently of boot hydration.
    pub fn list_bucket(
        &self,
        list_page: impl FnMut(&str, Option<&str>) -> Result<Listing, ClientError>,
    ) -> Result<ObjectGeneration, ObjectListError> {
        let files = self.mirror_files();
        ObjectBucketLister::new(&self.key_prefix, &self.binding, &files)
            .list_generation(&*self.rows_at_start, list_page)
    }

    /// Checks for a regular file at the retained raw spelling before trusting an ETag.
    #[must_use = "a recorded ETag alone does not establish mirror presence"]
    fn mirror_has_raw(&self, raw_relative: &str) -> Result<bool, GlobPathError> {
        self.mirror_files().holds_raw(raw_relative)
    }

    /// Enumerates the mirror, including folder sidecars. Git reconciles against these paths only after strict hydration, so
    /// its remove set follows the bucket view, never raw disk absence.
    pub fn authoritative_mirror_paths(&self) -> Result<IndexSet<TreePath>, RootStoreError> {
        self.mirror_files().paths(|| self.scan())
    }

    /// Streams a history bundle to the target. Only a missing bundle returns false.
    #[must_use = "a missing bundle must not be treated as a successful download"]
    pub fn fetch_history_bundle_to(&self, target: &Path) -> Result<bool, ClientError> {
        self.history_bundles().fetch_to(target)
    }

    /// Writes an in-memory history bundle unconditionally to its reserved key.
    pub fn put_history_bundle(&self, bytes: &[u8]) -> Result<(), ClientError> {
        self.history_bundles().put(bytes)
    }

    /// Streams an unconditional history bundle upload, including for the final flush.
    pub fn put_history_bundle_from(&self, source: &Path) -> Result<(), ClientError> {
        self.history_bundles().put_from(source)
    }

    /// Streams a scheduled upload that the history shipper may cancel during shutdown.
    pub fn put_history_bundle_from_cancellable(
        &self,
        source: &Path,
        token: &CancellationToken,
    ) -> Result<(), ClientError> {
        self.history_bundles().put_from_cancellable(source, token)
    }

    fn history_bundles(&self) -> ObjectHistoryBundleStore<'_, C> {
        ObjectHistoryBundleStore::new(&*self.client, &self.io, &self.key_prefix)
    }
}

impl<C: ObjectStoreClient + ?Sized> ObjectManifestProvider for ObjectContentStore<C> {
    fn latest_manifest(&self) -> Option<ObjectManifest> {
        Self::latest_manifest(self)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use plainbase_domain::content::PercentCoding;
    use plainbase_fs::root_liveness_probe;

    use super::*;
    use crate::{Entry, S3ClientConfig, S3ObjectClient};

    fn mirror_store() -> (tempfile::TempDir, ObjectContentStore<S3ObjectClient>) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mirror");
        fs::create_dir(&root).unwrap();
        let mirror = Arc::new(LocalContentStore::new(root.clone()).unwrap());
        let state = Arc::new(MirrorState::new(temp.path().join("mirror-state.json")));
        let io = Arc::new(ObjectIo::new().unwrap());
        let client = S3ObjectClient::new(
            S3ClientConfig::new(
                "https://localhost".into(),
                "us-east-1".into(),
                "bucket".into(),
                "test".into(),
                "test".into(),
            ),
            Arc::clone(&io),
        )
        .unwrap();
        let mut options = ObjectContentStoreOptions::new(
            root,
            RootBinding::new("https://localhost|bucket|"),
            String::new(),
        );
        options.rows_at_start = Arc::new(|| {
            Ok(RowsAtStart {
                rows: IndexSet::new(),
                binding_epoch: BindingEpoch::new(17),
            })
        });
        let store = ObjectContentStore::new(Arc::new(client), io, mirror, state, options).unwrap();
        (temp, store)
    }

    fn publish_list(store: &ObjectContentStore<S3ObjectClient>, entry: Option<(&str, &str)>) {
        let generation = store
            .list_bucket(|prefix, token| {
                assert_eq!(prefix, "");
                assert_eq!(token, None);
                Ok(Listing {
                    contents: entry
                        .into_iter()
                        .map(|(path, etag)| Entry {
                            key: PercentCoding::encode_segment(path),
                            etag: etag.into(),
                            size: None,
                        })
                        .collect(),
                    is_truncated: false,
                    next_continuation_token: None,
                })
            })
            .unwrap();
        store.generation.store(Some(Arc::new(generation)));
    }

    #[test]
    fn a_complete_listing_requires_a_regular_file_at_the_recorded_etag() {
        let (_temp, store) = mirror_store();
        let path = TreePath::require("café.md").unwrap();
        let raw = "cafe\u{301}.md";
        let file = store.mirror_root.join(raw);
        store.mirror_files().write_raw(raw, b"body", false).unwrap();
        store.state.record_confirmed(path.clone(), "old".into());
        publish_list(&store, Some((raw, "current")));

        let manifest = ObjectManifestProvider::latest_manifest(&store).unwrap();
        assert_eq!(manifest.binding, store.binding);
        assert_eq!(manifest.listed, [path.clone()].into_iter().collect());
        assert!(manifest.rows_at_start.is_empty());
        assert_eq!(manifest.binding_epoch, BindingEpoch::new(17));
        let stale = store.scan().unwrap();
        assert!(!stale.complete);
        assert_eq!(stale.files[0].path, path);
        assert_eq!(
            store.read(&path).unwrap().as_deref(),
            Some(b"body".as_slice())
        );

        store.state.record_confirmed(path, "current".into());
        assert!(store.scan().unwrap().complete);
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(!store.scan().unwrap().complete);
    }

    #[test]
    fn a_bound_blank_mirror_uses_the_live_listing_and_a_lost_root_keeps_its_io_error() {
        let (_temp, store) = mirror_store();
        let path = TreePath::require("deploy.md").unwrap();
        store.mirror.write_mirror(&path, b"body").unwrap();
        store
            .mirror_probe
            .store(Some(Arc::new(Box::new(root_liveness_probe(
                &store.mirror_root,
                || {},
            )))));
        publish_list(&store, Some(("deploy.md", "current")));
        store.scan().unwrap();
        assert!(store.available().unwrap());

        // Empty the existing directory so inode allocation cannot hide the test's cause.
        fs::remove_file(store.mirror_root.join("deploy.md")).unwrap();
        assert!(!store.available().unwrap());
        assert_eq!(store.read_classified(&path).unwrap(), StoreRead::RootDown);
        publish_list(&store, None);
        assert!(store.available().unwrap());
        assert!(store.scan().unwrap().complete);

        fs::remove_dir(&store.mirror_root).unwrap();
        assert!(!store.available().unwrap());
        assert!(
            matches!(store.scan(), Err(RootStoreError::Io(error)) if error.kind() == io::ErrorKind::NotFound)
        );
        assert_eq!(store.read_classified(&path).unwrap(), StoreRead::RootDown);
    }
}
