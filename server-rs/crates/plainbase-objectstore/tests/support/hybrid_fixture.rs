//! Test fixture combining an in-memory bucket with an on-disk mirror.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_domain::content::{ContentPathPolicy, TreePath, WatchCallbackResult, WatchCallbacks};
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::RootBinding;
use plainbase_domain::service::RootStoreError;
use plainbase_fs::{FileAtomics, IgnoreRules, LocalContentStore, RealFileAtomics};
use plainbase_objectstore::{
    FETCH_BYTE_BUDGET, FETCH_PARALLELISM, MirrorState, ObjectContentStore,
    ObjectContentStoreOptions, ObjectDirtyCheck, ObjectHydrateError, ObjectIo, ObjectPollError,
    ObjectWatchHandle, RowsAtStartProvider,
};

use super::fake_object_store::FakeObjectStore;

/// Inputs for the shared hybrid fixture. Mirror and state flush faults are independent.
pub struct HybridFixtureOptions {
    pub conflict_status: i32,
    pub mirror_atomics: Arc<FailableFileAtomics>,
    pub state_atomics: Arc<FailableFileAtomics>,
    pub key_prefix: String,
    pub binding: RootBinding,
    /// An optional fresh read of the index boundary at the start of each LIST.
    pub rows_at_start: Option<Arc<RowsAtStartProvider>>,
    /// A tiny actual byte budget forces deferral without a large corpus.
    pub fetch_byte_budget: i64,
    /// A single fetch permit makes budget deferral independent of scheduling.
    pub fetch_parallelism: usize,
    pub poll_interval: Duration,
    /// Override membership to count or fail individual path lookups.
    pub is_dirty: Option<Arc<ObjectDirtyCheck>>,
    /// Builds the mirror and the store with these rules, as production does.
    pub ignore_rules: Option<IgnoreRules>,
}

impl Default for HybridFixtureOptions {
    fn default() -> Self {
        Self {
            conflict_status: 412,
            mirror_atomics: Arc::new(FailableFileAtomics::default()),
            state_atomics: Arc::new(FailableFileAtomics::default()),
            key_prefix: String::new(),
            binding: RootBinding::new("https://fake|bucket|"),
            rows_at_start: None,
            fetch_byte_budget: FETCH_BYTE_BUDGET,
            fetch_parallelism: FETCH_PARALLELISM,
            poll_interval: Duration::from_secs(3600),
            is_dirty: None,
            ignore_rules: None,
        }
    }
}

impl fmt::Debug for HybridFixtureOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HybridFixtureOptions")
            .finish_non_exhaustive()
    }
}

/// A private mirror and a fresh in-memory bucket for one test. The temp tree owns cleanup.
#[derive(Debug)]
pub struct HybridFixture {
    pub store: Arc<ObjectContentStore<FakeObjectStore>>,
    pub mirror_root: PathBuf,
    pub state_file: PathBuf,
    pub fake: Arc<FakeObjectStore>,
    pub mirror: Arc<LocalContentStore>,
    pub state: Arc<MirrorState>,
    pub mirror_atomics: Arc<FailableFileAtomics>,
    pub state_atomics: Arc<FailableFileAtomics>,
    pub dirty_paths: Arc<Mutex<IndexSet<TreePath>>>,
    pub temp: tempfile::TempDir,
}

impl Default for HybridFixture {
    fn default() -> Self {
        Self::with_options(HybridFixtureOptions::default())
    }
}

impl HybridFixture {
    pub fn with_options(options: HybridFixtureOptions) -> Self {
        let temp = tempfile::Builder::new()
            .prefix("pb-hybrid-")
            .tempdir()
            .unwrap();
        let mirror_root = temp.path().join("mirror");
        fs::create_dir(&mirror_root).unwrap();
        let state_file = temp.path().join("mirror-state.json");
        let fake = Arc::new(FakeObjectStore::new(options.conflict_status));
        let mirror_atomics = options.mirror_atomics;
        let state_atomics = options.state_atomics;
        // Local writes and hybrid apply share the same mirror write fault seam.
        let mirror = match &options.ignore_rules {
            None => LocalContentStore::new(mirror_root.clone()),
            Some(rules) => LocalContentStore::with_options(
                mirror_root.clone(),
                rules.clone(),
                &[],
                Arc::new(ContentPathPolicy::legacy()),
            ),
        };
        let mirror = Arc::new(mirror.unwrap().with_atomics(mirror_atomics.clone()));
        let state = Arc::new(MirrorState::with_atomics(
            state_file.clone(),
            state_atomics.clone(),
        ));
        let dirty_paths = Arc::new(Mutex::new(IndexSet::new()));
        let poll_journal = Arc::clone(&dirty_paths);
        let is_dirty = options.is_dirty.unwrap_or_else(|| {
            Arc::new(move |path| {
                poll_journal
                    .lock()
                    .map(|paths| paths.contains(path))
                    .map_err(|_| StoreError::new("fixture dirty journal lock poisoned"))
            })
        });
        let mut store_options = ObjectContentStoreOptions::new(
            mirror_root.clone(),
            options.binding,
            options.key_prefix,
            options.poll_interval,
            is_dirty,
        );
        store_options.atomics = mirror_atomics.clone();
        store_options.fetch_byte_budget = options.fetch_byte_budget;
        store_options.fetch_parallelism = options.fetch_parallelism;
        if let Some(rules) = options.ignore_rules {
            store_options.ignore_rules = rules;
        }
        if let Some(rows_at_start) = options.rows_at_start {
            store_options.rows_at_start = rows_at_start;
        }
        let io = Arc::new(ObjectIo::new().unwrap());
        let store = ObjectContentStore::new(
            fake.clone(),
            io,
            mirror.clone(),
            state.clone(),
            store_options,
        )
        .unwrap();
        Self {
            store: Arc::new(store),
            mirror_root,
            state_file,
            fake,
            mirror,
            state,
            mirror_atomics,
            state_atomics,
            dirty_paths,
            temp,
        }
    }

    /// Runs a deterministic poll against the live dirty journal.
    pub fn poll_once(
        &self,
        on_change: impl FnMut(&TreePath) -> WatchCallbackResult,
    ) -> Result<(), ObjectPollError> {
        self.store.poll_once(on_change)
    }

    /// Starts an interval-driven poll against the live dirty journal.
    pub fn watch(&self, callbacks: WatchCallbacks) -> Result<ObjectWatchHandle, RootStoreError> {
        self.store.watch(callbacks)
    }

    /// Runs boot hydration with the fixture's current dirty journal.
    pub fn hydrate(&self, strict: bool) -> Result<(), ObjectHydrateError> {
        self.store.hydrate(strict, || {
            self.dirty_paths
                .lock()
                .map(|paths| paths.clone())
                .map_err(|_| StoreError::new("fixture dirty journal lock poisoned"))
        })
    }

    /// Seeds confirmed bytes in both stores and refreshes the mirror's read snapshot.
    pub fn seed_existing(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        let etag = self
            .fake
            .seed(&self.mirror.resolve_repo_relative_path(path), bytes);
        self.write_mirror_file(path, bytes)
            .map_err(RootStoreError::Io)?;
        self.state.record_confirmed(path.clone(), etag);
        self.state.persist();
        self.mirror.scan()?;
        Ok(())
    }

    /// Writes mirror bytes directly where the last scan places `path`, bypassing the store.
    pub fn write_mirror_file(&self, path: &TreePath, bytes: &[u8]) -> io::Result<()> {
        let target = self.mirror.on_disk_target(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(target, bytes)
    }
}

pub const CAFE_COMPOSED: &str = "caf\u{e9}";
pub const CAFE_DECOMPOSED: &str = "cafe\u{301}";
pub const RESUME_COMPOSED: &str = "r\u{e9}sum\u{e9}";
pub const RESUME_DECOMPOSED: &str = "re\u{301}sume\u{301}";

/// Restores a path's permissions when dropped, so a failing test leaves a removable tree.
pub struct RestorePermissions<'a>(pub &'a Path, pub fs::Permissions);

impl Drop for RestorePermissions<'_> {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0, self.1.clone());
    }
}

/// The message of a twin refusal. Any other hydrate failure panics.
pub fn twin_refusal(failure: ObjectHydrateError) -> String {
    let ObjectHydrateError::Twins(refusal) = failure else {
        panic!("expected a twin refusal, got {failure:?}");
    };
    refusal.to_string()
}

/// Whether the filesystem folds NFC and NFD names into one entry.
pub fn folds_nfc_names(dir: &Path) -> bool {
    let probe = dir.join("nfc-probe");
    fs::create_dir(&probe).unwrap();
    fs::create_dir(probe.join(CAFE_COMPOSED)).unwrap();
    match fs::create_dir(probe.join(CAFE_DECOMPOSED)) {
        Ok(()) => false,
        Err(error) => {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            true
        }
    }
}

/// False, after saying so, where the filesystem folds NFC and NFD names into one entry.
pub fn keeps_nfc_twins_apart(dir: &Path) -> bool {
    let folds = folds_nfc_names(dir);
    if folds {
        eprintln!("skipping NFC twin assertion: this filesystem folds NFC and NFD names");
    }
    !folds
}

/// The entries of `dir`, lossily decoded, in byte order.
pub fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

type Fail = dyn Fn() -> bool + Send + Sync;
type FailForTarget = dyn Fn(&Path) -> bool + Send + Sync;

/// Injects atomic, copy and sync failures without changing the operations that succeed.
pub struct FailableFileAtomics {
    delegate: Arc<dyn FileAtomics>,
    should_fail: Mutex<Option<Arc<Fail>>>,
    should_fail_for_target: Mutex<Option<Arc<FailForTarget>>>,
    should_fail_fsync: Mutex<Option<Arc<FailForTarget>>>,
    /// Exercises the fallback on a filesystem where atomic rename is unavailable.
    pub atomic_move_unsupported: AtomicBool,
    pub copy_replace_calls: AtomicI32,
}

impl fmt::Debug for FailableFileAtomics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FailableFileAtomics")
            .finish_non_exhaustive()
    }
}

impl Default for FailableFileAtomics {
    fn default() -> Self {
        Self::new(Arc::new(RealFileAtomics))
    }
}

impl FailableFileAtomics {
    pub fn new(delegate: Arc<dyn FileAtomics>) -> Self {
        Self {
            delegate,
            should_fail: Mutex::default(),
            should_fail_for_target: Mutex::default(),
            should_fail_fsync: Mutex::default(),
            atomic_move_unsupported: AtomicBool::default(),
            copy_replace_calls: AtomicI32::default(),
        }
    }

    pub fn set_should_fail(&self, predicate: impl Fn() -> bool + Send + Sync + 'static) {
        *self.should_fail.lock().unwrap() = Some(Arc::new(predicate));
    }

    /// Singles out one target in a batch of writes.
    pub fn set_should_fail_for_target(
        &self,
        predicate: impl Fn(&Path) -> bool + Send + Sync + 'static,
    ) {
        *self.should_fail_for_target.lock().unwrap() = Some(Arc::new(predicate));
    }

    /// Fails each sync of a path the predicate selects. Moves and copies are unaffected.
    pub fn fail_fsync_of(&self, predicate: impl Fn(&Path) -> bool + Send + Sync + 'static) {
        *self.should_fail_fsync.lock().unwrap() = Some(Arc::new(predicate));
    }

    /// Lets a later reconcile heal an initially failed write.
    pub fn fail_first(&self, times: i32) {
        let remaining = AtomicI32::new(times);
        self.set_should_fail(move || remaining.fetch_sub(1, Ordering::SeqCst) > 0);
    }

    /// Keeps retries failing so no confirmed ETag can be recorded.
    pub fn fail_always(&self) {
        self.set_should_fail(|| true);
    }

    fn fails(&self, target: &Path) -> bool {
        let should_fail = self.should_fail.lock().unwrap().clone();
        if should_fail.is_some_and(|predicate| predicate()) {
            return true;
        }
        let should_fail_for_target = self.should_fail_for_target.lock().unwrap().clone();
        should_fail_for_target.is_some_and(|predicate| predicate(target))
    }
}

impl FileAtomics for FailableFileAtomics {
    fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
        self.delegate.create_link(link, existing)
    }

    fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
        if self.atomic_move_unsupported.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::CrossesDevices,
                format!(
                    "{} -> {}: simulated unsupported atomic move",
                    source.display(),
                    target.display()
                ),
            ));
        }
        if self.fails(target) {
            return Err(io::Error::other(
                "simulated mirror write failure (atomicMove)",
            ));
        }
        self.delegate.atomic_move(source, target)
    }

    fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
        self.copy_replace_calls.fetch_add(1, Ordering::SeqCst);
        if self.fails(target) {
            return Err(io::Error::other(
                "simulated mirror write failure (copyReplace)",
            ));
        }
        self.delegate.copy_replace(source, target)
    }

    fn fsync(&self, path: &Path) -> io::Result<()> {
        let should_fail = self.should_fail_fsync.lock().unwrap().clone();
        if should_fail.is_some_and(|predicate| predicate(path)) {
            return Err(io::Error::other("simulated fsync failure"));
        }
        self.delegate.fsync(path)
    }
}
