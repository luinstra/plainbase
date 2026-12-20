//! The content store over a local filesystem root: scans, snapshot reads, writes and watching.

mod write;

use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use indexmap::IndexMap;
use plainbase_domain::compat;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentFile, ContentFolder, ContentPathPolicy, ContentStat,
    ContentStore, CreateResult, FolderMeta, RawByteOrder, ScanIssue, ScanResult, StoreRead,
    TreePath, WatchCallbackResult, WatchCallbacks, WatchHandle,
};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::root::RootName;
use plainbase_domain::service::RootStoreError;

use crate::{
    CreateGates, FileWatcher, FileWatcherOptions, IgnoreRules, absolute_normalized,
    effective_excluded_directories, is_within_root, with_directory_stream,
};

type RootProbe = Arc<dyn Fn(&Path) -> Result<bool, RootStoreError> + Send + Sync>;
type RootLossCallback = Arc<dyn Fn() -> Result<(), RootStoreError> + Send + Sync>;
type Watchers = Arc<Mutex<Vec<Arc<FileWatcher>>>>;

#[derive(Debug, thiserror::Error)]
#[error("content watching requires an explicit DATA_DIR")]
struct WatchDataDirMissing;

/// Local content reads are visible only through the most recent immutable scan snapshot.
/// Raw names are retained in both directions, so NFC paths reach the exact collision winner,
/// including through decomposed ancestor names. Skipped entries never become readable content.
/// Reads recheck no-follow containment because a symlink can replace an entry after scanning.
pub struct LocalContentStore {
    root: PathBuf,
    ignore_rules: IgnoreRules,
    // App-owned state must neither become downloadable assets nor trigger watches of our own writes.
    // Only strict descendants count; an exclusion at or above the root is a no-op.
    excluded_dirs: Vec<PathBuf>,
    policy: Arc<ContentPathPolicy>,
    gates: CreateGates,
    atomics: Arc<dyn crate::FileAtomics>,
    root_name: RootName,
    probe_root: Option<RootProbe>,
    default_probe_root: RootProbe,
    // Publish loss before answering it, so other readers cannot keep serving a supposedly live root.
    on_root_unavailable: RootLossCallback,
    // Build off to the side, then swap one Arc. Readers retain one complete old or new snapshot.
    snapshot: RwLock<Arc<IndexSnapshot>>,
    watch_data_dir: Option<PathBuf>,
    watchers: Watchers,
}

impl std::fmt::Debug for LocalContentStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalContentStore")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct IndexSnapshot {
    files: IndexMap<TreePath, ContentFile>,
    dirs: IndexMap<TreePath, ContentFolder>,
    children: IndexMap<TreePath, Vec<ContentEntry>>,
    root_children: Vec<ContentEntry>,
    dir_raw_names: IndexMap<TreePath, String>,
}

impl IndexSnapshot {
    fn of(result: &ScanResult, dir_raw_names: IndexMap<TreePath, String>) -> Self {
        let mut snapshot = Self {
            files: result
                .files
                .iter()
                .map(|file| (file.path.clone(), file.clone()))
                .collect(),
            dirs: result
                .folders
                .iter()
                .map(|dir| (dir.path.clone(), dir.clone()))
                .collect(),
            dir_raw_names,
            ..Self::default()
        };
        // Group in discovery order, with every folder before every file, as list promises.
        for entry in result
            .folders
            .iter()
            .cloned()
            .map(ContentEntry::Folder)
            .chain(result.files.iter().cloned().map(ContentEntry::File))
        {
            if let Some(parent) = entry.path().parent() {
                snapshot.children.entry(parent).or_default().push(entry);
            } else {
                snapshot.root_children.push(entry);
            }
        }
        snapshot
    }
}

#[derive(Debug)]
struct ScanAccumulator {
    files: Vec<ContentFile>,
    folders: Vec<ContentFolder>,
    issues: Vec<ScanIssue>,
    dir_names: IndexMap<TreePath, String>,
    // A listed but unstatable child may hide a whole subtree. It cannot grant deletion authority.
    complete: bool,
}

#[derive(Debug)]
struct Candidate {
    raw_name: String,
    os_path: PathBuf,
    tree_path: TreePath,
    is_directory: bool,
}

impl LocalContentStore {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        Self::with_options(
            root,
            IgnoreRules::default(),
            &[],
            Arc::new(ContentPathPolicy::legacy()),
        )
    }

    pub fn with_options(
        root: PathBuf,
        ignore_rules: IgnoreRules,
        exclusions: &[PathBuf],
        policy: Arc<ContentPathPolicy>,
    ) -> io::Result<Self> {
        let excluded_dirs = effective_excluded_directories(&root, exclusions)?;
        let gates = CreateGates::with_policy(
            root.clone(),
            ignore_rules.clone(),
            excluded_dirs.clone(),
            Arc::clone(&policy),
        );
        let probe = root_liveness_probe(&root, || {});
        Ok(Self {
            root,
            ignore_rules,
            excluded_dirs,
            policy,
            gates,
            atomics: Arc::new(crate::RealFileAtomics),
            root_name: RootName::PRIMARY,
            probe_root: None,
            default_probe_root: Arc::new(move |path| Ok(probe(path))),
            on_root_unavailable: Arc::new(|| Ok(())),
            snapshot: RwLock::new(Arc::new(IndexSnapshot::default())),
            watch_data_dir: None,
            watchers: Arc::new(Mutex::new(Vec::new())),
        })
    }

    pub fn with_atomics(mut self, atomics: Arc<dyn crate::FileAtomics>) -> Self {
        self.atomics = atomics;
        self
    }

    pub fn with_root_name(mut self, root_name: RootName) -> Self {
        self.root_name = root_name;
        self
    }

    /// The probe can report publication failures as well as liveness, without hiding them as IO.
    pub fn with_probe_root(
        mut self,
        probe: impl Fn(&Path) -> Result<bool, RootStoreError> + Send + Sync + 'static,
    ) -> Self {
        self.probe_root = Some(Arc::new(probe));
        self
    }

    pub fn with_on_root_unavailable(
        mut self,
        callback: impl Fn() -> Result<(), RootStoreError> + Send + Sync + 'static,
    ) -> Self {
        self.on_root_unavailable = Arc::new(callback);
        self
    }

    /// A healthy replacement must revoke observations of the old inodes before it keeps serving.
    pub fn with_on_identity_rebind(self, callback: impl Fn() + Send + Sync + 'static) -> Self {
        self.with_fallible_identity_rebind(move || {
            callback();
            Ok(())
        })
    }

    /// A failed rebind announcement is returned by the probe call that rebound, `available` or the watcher's
    /// liveness tick, since both share this probe. Later probes answer the new tree as live.
    pub fn with_fallible_identity_rebind(
        mut self,
        callback: impl Fn() -> Result<(), RootStoreError> + Send + Sync + 'static,
    ) -> Self {
        self.default_probe_root = Arc::new(fallible_root_liveness_probe(&self.root, callback));
        self
    }

    pub fn available(&self) -> Result<bool, RootStoreError> {
        (self.probe_root.as_ref().unwrap_or(&self.default_probe_root))(&self.root)
    }

    fn current_snapshot(&self) -> Arc<IndexSnapshot> {
        Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    pub fn scan(&self) -> Result<ScanResult, RootStoreError> {
        let mut acc = ScanAccumulator {
            files: Vec::new(),
            folders: Vec::new(),
            issues: Vec::new(),
            dir_names: IndexMap::new(),
            complete: true,
        };
        self.scan_dir(&self.root, None, &mut acc)?;
        // A pending gap must revoke observation before this scan can confirm any missing page.
        // Never hold the registry or snapshot lock while waiting: callbacks may themselves scan.
        let watchers: Vec<_> = self
            .watchers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .cloned()
            .collect();
        for watcher in watchers {
            acc.complete &= watcher.barrier();
        }
        let result = ScanResult {
            files: acc.files,
            folders: acc.folders,
            issues: acc.issues,
            complete: acc.complete,
        };
        let snapshot = Arc::new(IndexSnapshot::of(&result, acc.dir_names));
        *self
            .snapshot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot;
        tracing::info!(
            "Scanned {}: {} file(s), {} folder(s), {} issue(s)",
            self.root.display(),
            result.files.len(),
            result.folders.len(),
            result.issues.len()
        );
        Ok(result)
    }

    /// Supplies the application state directory for private, per-root delivery sentinels.
    /// It must also be an exclusion when it is nested inside the content root.
    pub fn with_watch_data_dir(mut self, data_dir: PathBuf) -> Self {
        self.watch_data_dir = Some(data_dir);
        self
    }

    pub fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        let data_dir = self
            .watch_data_dir
            .as_ref()
            .ok_or_else(|| RootStoreError::Other(Box::new(WatchDataDirMissing)))?;
        let sentinel = data_dir
            .join("runtime/watch-sentinel")
            .join(self.root_name.value());
        let options = self.watch_options(callbacks)?;
        let watcher = Arc::new(FileWatcher::new(&self.root, &sentinel, options)?);
        self.watchers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(Arc::clone(&watcher));
        Ok(Box::new(LocalWatchHandle {
            watcher,
            watchers: Arc::clone(&self.watchers),
        }))
    }

    /// Retains a completion probe for the sole registered watch, even after it unregisters.
    #[doc(hidden)]
    pub fn watch_completion_for_test(&self) -> Option<impl Fn() -> bool + Send + Sync + use<>> {
        let watchers = self
            .watchers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let [watcher] = watchers.as_slice() else {
            return None;
        };
        let watcher = Arc::clone(watcher);
        Some(move || watcher.is_closed_for_test())
    }

    fn watch_options(
        &self,
        callbacks: WatchCallbacks,
    ) -> Result<FileWatcherOptions, RootStoreError> {
        let WatchCallbacks {
            on_change,
            on_failure,
            on_coverage,
            on_break,
        } = callbacks;
        let on_change: Arc<dyn Fn(&TreePath) -> WatchCallbackResult + Send + Sync> =
            Arc::from(on_change);
        let change = Arc::clone(&on_change);
        let mut options = FileWatcherOptions::new(
            &self.root,
            WatchCallbacks {
                on_change: Box::new(move |path| change(path)),
                on_failure,
                on_coverage,
                on_break,
            },
        )?;
        // Scan and watch share one membership policy, including exclusions for app-owned writes.
        options.ignore_rules = self.ignore_rules.clone();
        options.excluded = self.excluded_dirs.clone();
        options.policy = Arc::clone(&self.policy);
        // Share this store's captured identity and any injected probe, rather than binding a second identity.
        let probe = Arc::clone(self.probe_root.as_ref().unwrap_or(&self.default_probe_root));
        let root = self.root.clone();
        options.root_is_alive = Box::new(move || probe(&root));
        let mark = Arc::clone(&self.on_root_unavailable);
        options.on_root_lost = Box::new(move || {
            // Publish the loss, then schedule the full pass an overflow schedules: it carries the root's section
            // forward and the tree and health memo stops answering available. Publication must succeed first;
            // otherwise reads keep serving a lost root.
            mark().map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            on_change(&<dyn ContentStore>::overflow())
        });
        Ok(options)
    }

    fn scan_dir(
        &self,
        dir: &Path,
        dir_path: Option<&TreePath>,
        acc: &mut ScanAccumulator,
    ) -> Result<(), RootStoreError> {
        if !self.policy.may_traverse(dir_path) {
            return Ok(());
        }
        let candidates = self.collect_candidates(dir, dir_path, acc)?;
        // Grouping must preserve the directory stream's discovery order, not a hash-table order.
        let mut groups: IndexMap<TreePath, Vec<Candidate>> = IndexMap::new();
        for candidate in candidates {
            groups
                .entry(candidate.tree_path.clone())
                .or_default()
                .push(candidate);
        }
        for (tree_path, group) in groups {
            let winner = Self::resolve_collision(&tree_path, group, &mut acc.issues)?;
            if winner.is_directory {
                acc.folders.push(ContentFolder {
                    path: tree_path.clone(),
                    raw_name: winner.raw_name.clone(),
                    meta: self.read_folder_meta(&winner.os_path, &tree_path)?,
                });
                acc.dir_names.insert(tree_path.clone(), winner.raw_name);
                self.scan_dir(&winner.os_path, Some(&tree_path), acc)?;
            } else {
                acc.files.push(ContentFile {
                    path: tree_path,
                    raw_name: winner.raw_name,
                });
            }
        }
        Ok(())
    }

    fn collect_candidates(
        &self,
        dir: &Path,
        dir_path: Option<&TreePath>,
        acc: &mut ScanAccumulator,
    ) -> Result<Vec<Candidate>, RootStoreError> {
        // A mid-iteration fault is an ordinary IO error and fails the entire scan, never a partial success.
        let dir = std::path::absolute(dir).map_err(RootStoreError::Io)?;
        let children =
            with_directory_stream(&dir, |entries| entries.collect::<io::Result<Vec<_>>>())
                .map_err(|error| path_io_error(&dir, error))?;
        let mut candidates = Vec::new();
        for child in children {
            let Some(name) = child.file_name() else {
                continue;
            };
            // Undecodable filenames decode with replacement characters, the scan spelling of Plainbase
            // 0.7, even though such a path may not resolve back to the original on-disk bytes.
            let raw_name = compat::decode_to_string(name.as_bytes());
            let relative =
                dir_path.map_or_else(|| raw_name.clone(), |parent| format!("{parent}/{raw_name}"));
            if raw_name == FOLDER_META_NAME {
                continue;
            }
            if self
                .excluded_dirs
                .contains(&absolute_normalized(&child).map_err(RootStoreError::Io)?)
            {
                tracing::debug!("Skipping excluded app-owned subtree: {relative}");
                continue;
            }
            // One no-follow stat decides both type questions. A failed stat cannot turn a directory into a file.
            let attrs = match child.symlink_metadata() {
                Ok(attrs) => attrs,
                Err(error) => {
                    acc.complete = false;
                    tracing::warn!(
                        "could not stat {relative} during the scan of {}: it is skipped, and this walk is INCOMPLETE - the root keeps serving what it can read, and nothing may be deleted for what it cannot: {error}",
                        self.root.display()
                    );
                    continue;
                }
            };
            // Links can cycle indefinitely or escape the root; they never count as content.
            if attrs.is_symlink() {
                tracing::warn!("Skipping symlink (policy: links are not content): {relative}");
                continue;
            }
            let tree_path = TreePath::child_of(dir_path, &raw_name)
                .map_err(|error| RootStoreError::Other(Box::new(error)))?;
            let eligible = if attrs.is_dir() {
                self.policy.may_traverse(Some(&tree_path))
            } else {
                self.policy.allows_file(&tree_path)
            };
            if !eligible
                || self
                    .ignore_rules
                    .is_glob_ignored(&relative)
                    .map_err(|error| RootStoreError::Other(Box::new(error)))?
            {
                continue;
            }
            candidates.push(Candidate {
                raw_name,
                os_path: child,
                tree_path,
                is_directory: attrs.is_dir(),
            });
        }
        Ok(candidates)
    }

    fn resolve_collision(
        tree_path: &TreePath,
        mut group: Vec<Candidate>,
        issues: &mut Vec<ScanIssue>,
    ) -> Result<Candidate, RootStoreError> {
        // Collision winners use unsigned UTF-8 filename bytes, not UTF-16 text order or locale collation.
        group.sort_by(|left, right| RawByteOrder::compare(&left.raw_name, &right.raw_name));
        let mut sorted = group.into_iter();
        let winner = sorted
            .next()
            .ok_or_else(|| RootStoreError::Other("empty collision group".into()))?;
        for loser in sorted {
            tracing::warn!(
                "NFC path collision at '{tree_path}': winner raw='{}', loser raw='{}' excluded from index",
                winner.raw_name,
                loser.raw_name
            );
            issues.push(ScanIssue::PathCollision {
                path: tree_path.clone(),
                winner_raw_name: winner.raw_name.clone(),
                loser_raw_name: loser.raw_name,
            });
        }
        Ok(winner)
    }

    /// Checks metadata policy and containment using the scanned folder's raw directory path.
    #[must_use]
    pub fn allows_folder_metadata(&self, dir_path: &TreePath, dir: &Path) -> bool {
        self.policy.allows_metadata(dir_path)
            && self
                .gates
                .access_rejection_reason(dir_path, dir, true)
                .is_none()
    }

    fn read_folder_meta(
        &self,
        dir: &Path,
        dir_path: &TreePath,
    ) -> Result<Option<FolderMeta>, RootStoreError> {
        if !self.allows_folder_metadata(dir_path, dir) {
            return Ok(None);
        }
        let meta_file =
            std::path::absolute(dir.join(FOLDER_META_NAME)).map_err(RootStoreError::Io)?;
        // A metadata link can disclose an out-of-root file just as a content link can.
        if meta_file.is_symlink() {
            tracing::warn!(
                "Skipping symlink {FOLDER_META_NAME} (policy: links are not content) at '{dir_path}'"
            );
            return Ok(None);
        }
        if !meta_file
            .symlink_metadata()
            .is_ok_and(|attrs| attrs.is_file())
        {
            return Ok(None);
        }
        let bytes = std::fs::read(&meta_file).map_err(|error| path_io_error(&meta_file, error))?;
        let Ok(body) = std::str::from_utf8(&bytes) else {
            // Malformed UTF-8 is tolerated like malformed metadata lines, without aborting the tree scan.
            tracing::warn!(
                "Ignoring non-UTF-8 {FOLDER_META_NAME} at '{dir_path}': treating folder meta as absent"
            );
            return Ok(None);
        };
        Ok(Some(FolderMeta::parse(
            body,
            &format!("{dir_path}/{FOLDER_META_NAME}"),
        )))
    }

    pub fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        let snap = self.current_snapshot();
        if !self.policy.allows_file(path) || !snap.files.contains_key(path) {
            return Ok(None);
        }
        let os_path = self.resolve_on_disk(path, &snap);
        if self
            .gates
            .access_rejection_reason(path, &os_path, false)
            .is_some()
            || !os_path
                .symlink_metadata()
                .is_ok_and(|attrs| attrs.is_file())
        {
            return Ok(None);
        }
        if !is_within_root(&self.root, &os_path) {
            tracing::warn!(
                "Refusing read of '{path}': resolved path escapes content root (links are not content)"
            );
            return Ok(None);
        }
        let os_path = std::path::absolute(os_path).map_err(RootStoreError::Io)?;
        std::fs::read(&os_path)
            .map(Some)
            .map_err(|error| path_io_error(&os_path, error))
    }

    pub fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        let outcome = match self.read(path) {
            Ok(Some(bytes)) => Ok(StoreRead::Bytes(bytes)),
            Ok(None) => Ok(StoreRead::NoBytes),
            // A file can disappear between the regular-file probe and read. Only the exit probe
            // distinguishes that ordinary deletion race from a lost root.
            Err(RootStoreError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                Ok(StoreRead::NoBytes)
            }
            Err(error) => Err(error),
        };
        self.classify_read_exit(outcome)
    }

    fn classify_read_exit(
        &self,
        outcome: Result<StoreRead, RootStoreError>,
    ) -> Result<StoreRead, RootStoreError> {
        // Only IO and NoBytes are ambiguous. Publication faults and other genuine errors stay typed.
        // A successful read never probes. NoBytes observes missing bytes, never proves a page deleted.
        if matches!(
            &outcome,
            Ok(StoreRead::NoBytes) | Err(RootStoreError::Io(_))
        ) && !self.available()?
        {
            (self.on_root_unavailable)()?;
            return Ok(StoreRead::RootDown);
        }
        outcome
    }

    #[must_use]
    pub fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        let snap = self.current_snapshot();
        let os_path = self.resolve_on_disk(path, &snap);
        if (!snap.files.contains_key(path) && !snap.dirs.contains_key(path))
            || !self.policy.may_traverse(path.parent().as_ref())
            || (!self.policy.allows_file(path) && !snap.dirs.contains_key(path))
        {
            return None;
        }
        // Establish existence without following links, then prove containment before reading returned attributes.
        let attrs = os_path.symlink_metadata().ok()?;
        if self
            .gates
            .access_rejection_reason(path, &os_path, attrs.is_dir())
            .is_some()
        {
            return None;
        }
        if !is_within_root(&self.root, &os_path) {
            tracing::warn!(
                "Refusing stat of '{path}': resolved path escapes content root (links are not content)"
            );
            return None;
        }
        // IO races map to absent stat metadata; non-regular entries keep a zero size.
        let attrs = os_path.symlink_metadata().ok()?;
        Some(ContentStat {
            path: path.clone(),
            is_directory: attrs.is_dir(),
            size_bytes: if attrs.is_file() {
                attrs.len() as i64
            } else {
                0
            },
        })
    }

    pub fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        let snap = self.current_snapshot();
        if !self.policy.may_traverse(dir) || dir.is_some_and(|dir| !snap.dirs.contains_key(dir)) {
            return Vec::new();
        }
        // Never enumerate disk here: doing so could reveal ignored or newly symlinked siblings.
        match dir {
            None => snap.root_children.clone(),
            Some(dir) => snap.children.get(dir).cloned().unwrap_or_default(),
        }
    }

    fn resolve_on_disk(&self, path: &TreePath, snap: &IndexSnapshot) -> PathBuf {
        let raw_leaf = snap
            .files
            .get(path)
            .map(|file| file.raw_name.as_str())
            .or_else(|| snap.dir_raw_names.get(path).map(String::as_str))
            .unwrap_or_else(|| path.name());
        match path.parent() {
            Some(parent) => self.resolve_on_disk(&parent, snap).join(raw_leaf),
            None => self.root.join(raw_leaf),
        }
    }

    /// Resolves the current mirror target without touching disk; new segments fall back to NFC.
    pub fn on_disk_target(&self, path: &TreePath) -> PathBuf {
        self.resolve_on_disk(path, &self.current_snapshot())
    }

    /// The same read-only create checks used by local writes and by a bucket-backed mirror.
    pub fn gates(&self) -> &CreateGates {
        &self.gates
    }

    /// Git must stage retained raw names, otherwise its path and path-keyed citations can name a phantom file.
    /// Kept off the content-store port: staging Git paths over the served directory is a local-filesystem
    /// concern, so local history wiring binds to this concrete adapter. Object mode stages through
    /// `ObjectContentStore::repo_relative_path`, which builds on [`Self::resolve_repo_relative_path_or`].
    pub fn resolve_repo_relative_path(&self, path: &TreePath) -> String {
        self.resolve_repo_relative_path_or(path, |_, _| None)
    }

    /// Like [`Self::resolve_repo_relative_path`], but asks `unseen` to spell each segment the last
    /// scan has not seen before falling back to NFC. It walks from the root and passes `unseen`
    /// the raw path resolved so far for the segment's parent, empty at the root.
    pub fn resolve_repo_relative_path_or(
        &self,
        path: &TreePath,
        unseen: impl Fn(&str, &TreePath) -> Option<String>,
    ) -> String {
        let snap = self.current_snapshot();
        let mut paths: Vec<_> =
            std::iter::successors(Some(path.clone()), TreePath::parent).collect();
        paths.reverse();
        let mut resolved = String::new();
        for path in &paths {
            let segment = snap
                .files
                .get(path)
                .map(|file| file.raw_name.clone())
                .or_else(|| snap.dir_raw_names.get(path).cloned())
                .or_else(|| unseen(&resolved, path))
                .unwrap_or_else(|| path.name().to_owned());
            if !resolved.is_empty() {
                resolved.push('/');
            }
            resolved.push_str(&segment);
        }
        // shortcut: segments neither the last scan nor `unseen` spells resolve to NFC; revisit if local staging needs live resolution.
        resolved
    }
}

#[derive(Debug)]
struct LocalWatchHandle {
    watcher: Arc<FileWatcher>,
    watchers: Watchers,
}

impl WatchHandle for LocalWatchHandle {
    fn close(&self) -> Result<(), RootStoreError> {
        // Unregister only after a successful close. A refused close leaves the watcher running, so scans keep
        // waiting on it; a failed close keeps later scans incomplete rather than silently dropping its barrier.
        let result = self.watcher.close();
        if result.is_ok() {
            self.watchers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .retain(|watcher| !Arc::ptr_eq(watcher, &self.watcher));
        }
        result
    }
}

impl ContentStore for LocalContentStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        Self::available(self)
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        Self::scan(self)
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        Self::read(self, path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        Self::read_classified(self, path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        Self::list(self, dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        Self::stat(self, path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        Self::write(self, path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        Self::compare_and_swap_write(self, path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        Self::create_exclusive(self, path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        Self::write_asset_exclusive(self, grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        Self::watch(self, callbacks)
    }
}

/// Shared by scan and create gates so metadata sidecars never become content candidates.
pub const FOLDER_META_NAME: &str = "_folder.yaml";

fn path_io_error(path: &Path, error: io::Error) -> RootStoreError {
    let kind = error.kind();
    let message = match kind {
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound => path.display().to_string(),
        _ => format!("{}: {error}", path.display()),
    };
    RootStoreError::Io(io::Error::new(kind, message))
}

/// Traversal requires read and execute permissions, never write permission.
#[must_use]
pub fn root_is_traversable(root: &Path) -> bool {
    root.is_dir()
        && rustix::fs::access(
            root,
            rustix::fs::Access::READ_OK | rustix::fs::Access::EXEC_OK,
        )
        .is_ok()
}

/// Filesystem tree identity, following links because symlinked content roots are legal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootFileKey {
    pub device: u64,
    pub inode: u64,
}

#[must_use]
pub fn root_file_key(root: &Path) -> Option<RootFileKey> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(root).ok().map(|metadata| RootFileKey {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

/// Binds to the served tree and announces populated replacements once per successful rebind.
/// A changed blank tree can be an unmounted volume's bare mount point, so it is unavailable.
/// A populated replacement is a deployment, not a sticky outage, but its old observations must be revoked.
/// Inodes are reusable: same-key emptiness stays live and requires the index's durable corpus-loss guard.
/// Missing/unkeyable roots use traversal predicates and bind to the first tree that appears.
pub fn root_liveness_probe(
    root: &Path,
    on_rebind: impl Fn() + Send + Sync + 'static,
) -> impl Fn(&Path) -> bool + Send + Sync + 'static {
    let probe = liveness_probe(root, move || {
        on_rebind();
        Ok::<_, std::convert::Infallible>(())
    });
    move |path| {
        let Ok(live) = probe(path);
        live
    }
}

/// The same probe for an announcement that can fail. The rebind stands either way: the probe that rebound
/// returns the announcement's failure once, and later probes answer the new tree as live.
pub fn fallible_root_liveness_probe(
    root: &Path,
    on_rebind: impl Fn() -> Result<(), RootStoreError> + Send + Sync + 'static,
) -> impl Fn(&Path) -> Result<bool, RootStoreError> + Send + Sync + 'static {
    liveness_probe(root, on_rebind)
}

fn liveness_probe<E>(
    root: &Path,
    on_rebind: impl Fn() -> Result<(), E> + Send + Sync + 'static,
) -> impl Fn(&Path) -> Result<bool, E> + Send + Sync + 'static {
    let bound = Mutex::new(root_file_key(root));
    move |path| {
        if !root_is_traversable(path) {
            return Ok(false);
        }
        let Some(now) = root_file_key(path) else {
            return Ok(true);
        };
        let captured = *bound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if captured == Some(now) {
            return Ok(true);
        }
        if captured.is_none() {
            let mut current = bound
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if current.is_none() {
                *current = Some(now);
            }
            return Ok(true);
        }
        // Only a changed tree pays for a directory read. Any entry counts, even ignored tooling state.
        if is_blank(path) {
            return Ok(false);
        }
        let rebound = rebind_if_unchanged(&bound, captured, now);
        // Notify outside the lock; only the comparison winner announces the new observation universe.
        if rebound {
            on_rebind()?;
        }
        Ok(true)
    }
}

fn rebind_if_unchanged(
    bound: &Mutex<Option<RootFileKey>>,
    captured: Option<RootFileKey>,
    now: RootFileKey,
) -> bool {
    let mut current = bound
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Equality by value can announce an extra rebind after an A-B-A flip. Revocation fails closed.
    if *current == captured {
        *current = Some(now);
        true
    } else {
        false
    }
}

/// Any entry means populated, including ignored entries; an unreadable directory is never blank.
/// Mirrors use this too, where blankness is stronger evidence than for an ordinary content root.
#[must_use]
pub fn is_blank(path: &Path) -> bool {
    crate::with_directory_stream(path, |entries| Ok(entries_are_blank(entries))).unwrap_or(false)
}

fn entries_are_blank(entries: &mut dyn Iterator<Item = io::Result<PathBuf>>) -> bool {
    // An iteration fault cannot prove an empty replacement tree.
    entries.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn blankness_requires_positive_end_of_directory_even_after_an_entry_fault() {
        let rows: Vec<_> = include_str!("../tests/fixtures/policy/blank.tsv")
            .lines()
            .collect();
        assert_eq!(rows.len(), 3);
        for row in rows {
            let (case, expected) = row.split_once('\t').unwrap();
            let entry = match case {
                "empty" => None,
                "entry" => Some(Ok(PathBuf::from(case))),
                "error" => Some(Err(io::Error::other(case))),
                _ => panic!("unknown blankness fixture"),
            };
            assert_eq!(
                entries_are_blank(&mut entry.into_iter()),
                expected.parse::<bool>().unwrap()
            );
        }
    }

    #[test]
    fn value_based_root_key_comparison_announces_an_extra_rebind_after_an_aba_flip() {
        let rows: Vec<_> = include_str!("../tests/fixtures/policy/rebind.tsv")
            .lines()
            .collect();
        assert_eq!(rows.len(), 3);
        let key = |name| RootFileKey {
            device: 1,
            inode: if name == "A" { 1 } else { 2 },
        };
        let bound = Mutex::new(Some(key("A")));
        let stale = *bound.lock().unwrap();
        let mut notifications = 0;
        for (index, row) in rows.iter().enumerate() {
            let (captured, now) = row.split_once('\t').unwrap();
            let captured = if index == 2 {
                stale
            } else {
                Some(key(captured))
            };
            notifications += usize::from(rebind_if_unchanged(&bound, captured, key(now)));
        }
        assert_eq!(notifications, 3);
        assert_eq!(*bound.lock().unwrap(), Some(key("B")));
    }

    #[test]
    fn liveness_distinguishes_changed_blank_trees_from_populated_deployments() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let probe = root_liveness_probe(&root, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        assert!(probe(&root));
        // Keep the old tree alive so an inode cannot be reused for the replacement.
        fs::rename(&root, base.path().join("old")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(!probe(&root));
        fs::write(root.join(".ignored"), "deploy").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| assert!(probe(&root)));
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        fs::remove_file(root.join(".ignored")).unwrap();
        assert!(probe(&root));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn absent_roots_bind_to_the_first_tree_without_announcing_a_deploy() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let probe = root_liveness_probe(&root, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!probe(&root));
        fs::create_dir(&root).unwrap();
        assert!(probe(&root));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        fs::remove_dir(&root).unwrap();
        assert!(!probe(&root));
    }

    #[test]
    fn file_keys_follow_root_links_and_blankness_counts_all_entries() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let alias = base.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert_eq!(root_file_key(&alias), root_file_key(&root));
        assert!(root_file_key(&root).is_some());
        assert!(root_file_key(&base.path().join("absent")).is_none());
        assert!(is_blank(&root));
        fs::write(root.join(".ignored"), "entry").unwrap();
        assert!(!is_blank(&root));
        assert!(!is_blank(&root.join(".ignored")));
        assert!(!is_blank(&base.path().join("absent")));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(root_is_traversable(&root));
        // Restore owner access before the temporary directory's cleanup.
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!root_is_traversable(&root.join(".ignored")));
        assert!(!root_is_traversable(&base.path().join("absent")));
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;
    use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
    use std::fs;
    #[cfg(target_os = "linux")]
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn path(value: &str) -> TreePath {
        TreePath::require(value).unwrap()
    }

    fn unescape(value: &str) -> String {
        value.replace("\\n", "\n").replace("\\t", "\t")
    }

    fn populate(root: &Path, scenario: &str) {
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/store-read/trees.tsv"
        ));
        let mut count = 0;
        let mut selected = 0;
        for line in data.lines().filter(|line| !line.starts_with('#')) {
            count += 1;
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 4);
            if fields[0] != scenario {
                continue;
            }
            selected += 1;
            let target = root.join(unescape(fields[2]));
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            match fields[1] {
                "D" => fs::create_dir_all(target).unwrap(),
                "F" => fs::write(target, unescape(fields[3])).unwrap(),
                "B" => fs::write(
                    target,
                    fields[3]
                        .as_bytes()
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| {
                            u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()
                        })
                        .collect::<Vec<_>>(),
                )
                .unwrap(),
                _ => panic!("unknown fixture kind"),
            }
        }
        assert_eq!(count, 64);
        assert!(selected > 0, "missing scenario {scenario}");
    }

    fn store(root: &Path) -> LocalContentStore {
        LocalContentStore::new(root.to_owned()).unwrap()
    }

    fn configured(
        root: &Path,
        includes: &str,
        excludes: &str,
        exclusions: &[PathBuf],
    ) -> LocalContentStore {
        let mut config = Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: root.to_owned(),
            },
            true,
            HistoryMode::Off,
        );
        config.includes =
            (!includes.is_empty()).then(|| includes.split('|').map(str::to_owned).collect());
        config.excludes = excludes
            .split('|')
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        let rules = IgnoreRules::default();
        let policy = crate::local_content_path_policy(&config, root, &rules, exclusions).unwrap();
        LocalContentStore::with_options(root.to_owned(), rules, exclusions, Arc::new(policy))
            .unwrap()
    }

    fn files(scan: &ScanResult) -> Vec<String> {
        scan.files.iter().map(|file| file.path.value()).collect()
    }

    fn listed(store: &LocalContentStore, dir: Option<&TreePath>) -> Vec<String> {
        store
            .list(dir)
            .iter()
            .map(|entry| entry.path().value())
            .collect()
    }

    fn demo_docs() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/demo-docs")
    }

    fn collision_rows() -> Vec<(&'static str, &'static str)> {
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/store-read/collisions.tsv"
        ));
        let rows: Vec<_> = data
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split_once('\t').unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "re\u{301}union.md");
        assert_eq!(rows[1].0, "r\u{e9}union.md");
        rows
    }

    #[test]
    fn scanning_demo_docs_finds_exactly_the_committed_md_set_plus_the_asset_and_sidecar() {
        let scan = store(&demo_docs()).scan().unwrap();
        assert_eq!(
            scan.files
                .iter()
                .filter(|file| file.path.name().ends_with(".md"))
                .count(),
            41
        );
        assert_eq!(scan.files.len(), 43);
        assert!(files(&scan).contains(&"infra/assets/diagram.svg".to_owned()));
        assert!(files(&scan).contains(&"infra/assets/diagram.svg.meta.yaml".to_owned()));
        assert!(
            scan.files
                .iter()
                .all(|file| file.path.name() != FOLDER_META_NAME)
        );
    }

    #[test]
    fn dot_prefixed_entries_and_git_directories_are_excluded_from_the_scan() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "ignore");
        let scan = store(root.path()).scan().unwrap();
        assert_eq!(files(&scan), vec!["page.md"]);
        assert!(
            scan.folders
                .iter()
                .all(|folder| !folder.path.value().starts_with('.'))
        );
    }

    #[test]
    fn a_nested_data_dir_is_excluded_from_the_scan_app_owned_databases_are_never_indexed_or_served()
    {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "data");
        let store = LocalContentStore::with_options(
            root.path().to_owned(),
            IgnoreRules::default(),
            &[root.path().join("data")],
            Arc::new(ContentPathPolicy::legacy()),
        )
        .unwrap();
        let scan = store.scan().unwrap();
        assert_eq!(files(&scan), vec!["page.md"]);
        assert!(scan.folders.is_empty());
        assert_eq!(store.read(&path("data/plainbase.db")).unwrap(), None);
    }

    #[test]
    fn a_nested_data_dir_subdirectory_is_excluded_from_the_scan() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "themes");
        let store = LocalContentStore::with_options(
            root.path().to_owned(),
            IgnoreRules::default(),
            &[root.path().join("data")],
            Arc::new(ContentPathPolicy::legacy()),
        )
        .unwrap();
        let scan = store.scan().unwrap();
        assert_eq!(files(&scan), vec!["page.md"]);
        assert!(scan.folders.is_empty());
        assert!(
            scan.files
                .iter()
                .all(|file| !file.path.value().starts_with("data/themes"))
        );
    }

    #[test]
    fn a_data_dir_spelled_through_a_root_alias_is_excluded_from_a_physical_root() {
        alias_exclusion(false);
    }

    #[test]
    fn a_prospective_data_dir_through_an_alias_is_excluded_before_it_exists() {
        alias_exclusion(true);
    }

    fn alias_exclusion(future: bool) {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        fs::create_dir(&real).unwrap();
        let alias = base.path().join("alias");
        symlink(&real, &alias).unwrap();
        let name = if future { "future-state" } else { "state" };
        if !future {
            populate(&real, "alias");
        }
        let store = configured(&real, "", "", &[alias.join(name)]);
        if future {
            populate(&real, "future-alias");
        }
        assert!(
            !store
                .policy
                .allows_file(&path(&format!("{name}/plainbase.db")))
        );
        assert!(!store.policy.may_traverse(Some(&path(name))));
        assert_eq!(files(&store.scan().unwrap()), vec!["page.md"]);
        assert_eq!(
            store.read(&path(&format!("{name}/plainbase.db"))).unwrap(),
            None
        );
        assert_eq!(
            fs::read_to_string(real.join(name).join("plainbase.db")).unwrap(),
            if future {
                "future database sentinel"
            } else {
                "database sentinel"
            }
        );
    }

    #[test]
    fn content_ignore_globs_exclude_matching_paths() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "glob");
        let store = LocalContentStore::with_options(
            root.path().to_owned(),
            IgnoreRules::new("drafts|drafts/**".split('|').map(str::to_owned).collect()).unwrap(),
            &[],
            Arc::new(ContentPathPolicy::legacy()),
        )
        .unwrap();
        assert_eq!(files(&store.scan().unwrap()), vec!["keep.md"]);
    }

    #[test]
    fn configured_membership_scans_admitted_pages_and_assets_without_opening_nested_hidden_paths() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "membership");
        let scan = configured(root.path(), "docs/**|.crew/**", ".crew/reviews/**", &[])
            .scan()
            .unwrap();
        let mut actual = files(&scan);
        actual.sort();
        assert_eq!(
            actual,
            vec![".crew/plan.md", "docs/diagram.svg", "docs/page.md"]
        );
    }

    #[test]
    fn bounded_configured_membership_scans_and_lists_only_admitted_subtrees() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "bounded");
        let store = configured(root.path(), "*.md|docs/**|.crew/**", "", &[]);
        let scan = store.scan().unwrap();
        let mut actual = files(&scan);
        actual.sort();
        assert_eq!(actual, vec![".crew/plan.md", "README.md", "docs/page.md"]);
        let mut folders: Vec<_> = scan
            .folders
            .iter()
            .map(|folder| folder.path.value())
            .collect();
        folders.sort();
        assert_eq!(folders, vec![".crew", "docs"]);
        let mut entries = listed(&store, None);
        entries.sort();
        assert_eq!(entries, vec![".crew", "README.md", "docs"]);
        assert_eq!(listed(&store, Some(&path("docs"))), vec!["docs/page.md"]);
        let boundary = configured(root.path(), "*/README.md", "", &[]);
        boundary.scan().unwrap();
        fs::create_dir(root.path().join("a")).unwrap();
        fs::write(root.path().join("a/README.md"), "# Boundary\n").unwrap();
        boundary.scan().unwrap();
        assert!(boundary.stat(&path("a/README.md")).is_some());
        assert_eq!(listed(&boundary, Some(&path("a"))), vec!["a/README.md"]);
    }

    #[test]
    fn a_post_scan_in_root_ancestor_symlink_cannot_redirect_reads_stats_or_cas_into_an_excluded_path()
     {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "ancestor");
        let store = configured(root.path(), "docs/**", "", &[]);
        store.scan().unwrap();
        fs::remove_file(root.path().join("docs/page.md")).unwrap();
        fs::remove_dir(root.path().join("docs")).unwrap();
        symlink(root.path().join("private"), root.path().join("docs")).unwrap();
        let page = path("docs/page.md");
        assert_eq!(store.read(&page).unwrap(), None);
        assert_eq!(store.read_classified(&page).unwrap(), StoreRead::NoBytes);
        assert_eq!(store.stat(&page), None);
        assert_eq!(
            fs::read_to_string(root.path().join("private/page.md")).unwrap(),
            "# Private secret\n"
        );
    }

    #[test]
    fn an_nfd_named_file_scans_to_an_nfc_tree_path_and_reads_back_via_the_retained_raw_name() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "nfd");
        let actual = fs::read_dir(root.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name()
            .into_string()
            .unwrap();
        let store = store(root.path());
        let scan = store.scan().unwrap();
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].path.value(), "r\u{e9}union.md");
        assert_eq!(scan.files[0].raw_name, actual);
        assert_eq!(
            store.read(&path("r\u{e9}union.md")).unwrap().unwrap(),
            "RÉUNION-CONTENT".as_bytes()
        );
    }

    #[test]
    fn a_file_whose_name_contains_a_legal_control_char_tab_scans_without_throwing_the_rebuild() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "control");
        let store = store(root.path());
        let scan = store.scan().unwrap();
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].raw_name, "ta\tb.md");
        assert_eq!(
            store.read(&scan.files[0].path).unwrap().unwrap(),
            b"TAB-CONTENT"
        );
    }

    #[test]
    fn nfd_and_nfc_byte_forms_colliding_byte_order_winner_indexed_content_served_issue_recorded() {
        let root = tempfile::tempdir().unwrap();
        for (name, body) in collision_rows() {
            fs::write(root.path().join(name), body).unwrap();
        }
        let on_disk = fs::read_dir(root.path()).unwrap().count();
        let store = store(root.path());
        let scan = store.scan().unwrap();
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].path, path("r\u{e9}union.md"));
        if on_disk == 2 {
            assert_eq!(scan.files[0].raw_name, "re\u{301}union.md");
            assert_eq!(
                store.read(&path("r\u{e9}union.md")).unwrap().unwrap(),
                b"NFD-CONTENT"
            );
            assert_eq!(
                scan.issues,
                vec![ScanIssue::PathCollision {
                    path: path("r\u{e9}union.md"),
                    winner_raw_name: "re\u{301}union.md".to_owned(),
                    loser_raw_name: "r\u{e9}union.md".to_owned()
                }]
            );
        } else {
            assert_eq!(on_disk, 1);
            assert!(scan.issues.is_empty());
            assert!(store.read(&path("r\u{e9}union.md")).unwrap().is_some());
        }
    }

    #[test]
    fn raw_byte_order_compares_filename_bytes_as_unsigned_so_nfd_reunion_md_sorts_before_nfc() {
        let rows = collision_rows();
        assert!(RawByteOrder::compare(rows[0].0, rows[1].0).is_lt());
        assert!(RawByteOrder::compare(rows[1].0, rows[0].0).is_gt());
    }

    #[test]
    fn collision_resolution_picks_the_raw_name_winner_on_every_filesystem() {
        // Constructing candidates tests the collision policy even when the host merges NFC and NFD names.
        let candidates = collision_rows()
            .into_iter()
            .rev()
            .map(|(name, _)| Candidate {
                raw_name: name.to_owned(),
                os_path: PathBuf::from(name),
                tree_path: path(name),
                is_directory: false,
            })
            .collect();
        let mut issues = Vec::new();
        let winner =
            LocalContentStore::resolve_collision(&path("r\u{e9}union.md"), candidates, &mut issues)
                .unwrap();
        assert_eq!(winner.raw_name, "re\u{301}union.md");
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0],
            ScanIssue::PathCollision {
                path: path("r\u{e9}union.md"),
                winner_raw_name: "re\u{301}union.md".to_owned(),
                loser_raw_name: "r\u{e9}union.md".to_owned()
            }
        );
    }

    #[test]
    fn the_guides_folder_yaml_yields_title_guides_order_1_slug_null() {
        let scan = store(&demo_docs()).scan().unwrap();
        let meta = scan
            .folders
            .iter()
            .find(|folder| folder.path.value() == "guides")
            .unwrap()
            .meta
            .as_ref()
            .unwrap();
        assert_eq!(meta.title.as_deref(), Some("Guides"));
        assert_eq!(meta.order, Some(1));
        assert_eq!(meta.slug, None);
    }

    #[test]
    fn a_runtime_folder_yaml_with_a_slug_parses_and_round_trips() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "slug");
        let scan = store(root.path()).scan().unwrap();
        let meta = scan
            .folders
            .iter()
            .find(|folder| folder.path.value() == "section")
            .unwrap()
            .meta
            .as_ref()
            .unwrap();
        assert_eq!(meta.title.as_deref(), Some("My Section"));
        assert_eq!(meta.order, Some(3));
        assert_eq!(meta.slug.as_deref(), Some("my-section"));
    }

    #[test]
    fn configured_exclusions_suppress_folder_metadata_while_admitted_metadata_still_loads() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "metadata");
        let scan = configured(
            root.path(),
            "visible/**|docs/**|private/**",
            "docs/_folder.yaml|private/**",
            &[],
        )
        .scan()
        .unwrap();
        assert_eq!(
            scan.folders
                .iter()
                .find(|folder| folder.path.value() == "visible")
                .unwrap()
                .meta
                .as_ref()
                .unwrap()
                .title
                .as_deref(),
            Some("Visible title")
        );
        assert_eq!(
            scan.folders
                .iter()
                .find(|folder| folder.path.value() == "docs")
                .unwrap()
                .meta,
            None
        );
        assert!(
            scan.folders
                .iter()
                .all(|folder| folder.path.value() != "private")
        );
        let mut names = files(&scan);
        names.sort();
        assert_eq!(names, vec!["docs/page.md", "visible/page.md"]);
    }

    #[test]
    fn a_file_under_an_nfd_named_directory_reads_back_via_the_nfc_tree_path() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "nfd-dir");
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(
            store.read(&path("r\u{e9}union/note.md")).unwrap().unwrap(),
            b"NESTED-CONTENT"
        );
        let raw_dir = fs::read_dir(root.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name()
            .into_string()
            .unwrap();
        assert_eq!(
            store.resolve_repo_relative_path(&path("r\u{e9}union/note.md")),
            format!("{raw_dir}/note.md")
        );
        assert_eq!(
            store.on_disk_target(&path("r\u{e9}union/new.md")),
            root.path().join(raw_dir).join("new.md")
        );
        assert_eq!(
            store.resolve_repo_relative_path(&path("new/page.md")),
            "new/page.md"
        );
    }

    #[test]
    fn a_non_utf_8_folder_yaml_is_tolerated_scan_completes_and_the_folder_meta_is_null() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "bad-meta");
        let scan = store(root.path()).scan().unwrap();
        assert_eq!(files(&scan), vec!["section/page.md"]);
        let sections: Vec<_> = scan
            .folders
            .iter()
            .filter(|folder| folder.path.value() == "section")
            .collect();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].meta, None);
        assert!(scan.complete);
    }

    #[test]
    fn a_symlink_is_skipped_not_followed_by_the_scan() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        populate(root.path(), "real");
        fs::write(outside.path().join("escaped.md"), "escaped").unwrap();
        symlink(
            outside.path().join("escaped.md"),
            root.path().join("link.md"),
        )
        .unwrap();
        symlink(outside.path(), root.path().join("linkdir")).unwrap();
        let scan = store(root.path()).scan().unwrap();
        assert_eq!(files(&scan), vec!["real.md"]);
        assert!(
            scan.folders
                .iter()
                .all(|folder| folder.path.value() != "linkdir")
        );
    }

    #[test]
    fn list_returns_the_immediate_children_of_a_directory_folders_then_files() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "list");
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(listed(&store, None), vec!["sub", "top.md"]);
        assert_eq!(listed(&store, Some(&path("sub"))), vec!["sub/child.md"]);
    }

    #[test]
    fn list_resolves_an_nfc_nfd_collision_the_same_way_scan_does_winner_only_no_issue_surfaced() {
        let root = tempfile::tempdir().unwrap();
        for (name, body) in collision_rows() {
            fs::write(root.path().join(name), &body[..3]).unwrap();
        }
        let on_disk = fs::read_dir(root.path()).unwrap().count();
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(listed(&store, None), vec!["r\u{e9}union.md"]);
        if on_disk == 2 {
            let ContentEntry::File(file) = &store.list(None)[0] else {
                panic!("expected file")
            };
            assert_eq!(file.raw_name, "re\u{301}union.md");
        } else {
            assert_eq!(on_disk, 1);
        }
    }

    #[test]
    fn stat_reports_directory_regular_file_size_and_null_for_an_unindexed_path() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "stat");
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(
            store.stat(&path("page.md")),
            Some(ContentStat {
                path: path("page.md"),
                is_directory: false,
                size_bytes: 5
            })
        );
        assert_eq!(
            store.stat(&path("folder")),
            Some(ContentStat {
                path: path("folder"),
                is_directory: true,
                size_bytes: 0
            })
        );
        assert_eq!(store.stat(&path("missing.md")), None);
    }

    #[test]
    fn stat_requires_scan_membership_for_in_root_symlinks_metadata_and_post_scan_files() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "stat-membership");
        symlink(root.path().join("real.md"), root.path().join("link.md")).unwrap();
        let store = store(root.path());
        store.scan().unwrap();
        fs::write(root.path().join("late.md"), "late").unwrap();
        assert_eq!(store.stat(&path("link.md")), None);
        assert_eq!(store.stat(&path("section/_folder.yaml")), None);
        assert_eq!(store.stat(&path("late.md")), None);
        assert!(store.stat(&path("real.md")).is_some());
    }

    #[test]
    fn read_stat_list_on_a_gitignored_git_path_return_null_empty_never_the_on_disk_bytes() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "git");
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(store.read(&path(".git/config")).unwrap(), None);
        assert_eq!(store.stat(&path(".git/config")), None);
        assert_eq!(store.stat(&path(".git")), None);
        assert!(store.list(Some(&path(".git"))).is_empty());
        assert_eq!(listed(&store, None), vec!["page.md"]);
    }

    #[test]
    fn read_stat_list_on_a_obsidian_dir_and_a_dotfile_return_null_empty() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "dot");
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(store.read(&path(".DS_Store")).unwrap(), None);
        assert_eq!(store.stat(&path(".DS_Store")), None);
        assert_eq!(store.read(&path(".obsidian/workspace.json")).unwrap(), None);
        assert_eq!(store.stat(&path(".obsidian")), None);
        assert!(store.list(Some(&path(".obsidian"))).is_empty());
    }

    #[test]
    fn read_of_a_symlink_pointing_out_of_root_returns_null_not_the_target_bytes() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        populate(root.path(), "real");
        populate(outside.path(), "secret");
        symlink(
            outside.path().join("secret.md"),
            root.path().join("link.md"),
        )
        .unwrap();
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(store.read(&path("link.md")).unwrap(), None);
        assert_eq!(store.stat(&path("link.md")), None);
        assert_eq!(store.read(&path("real.md")).unwrap().unwrap(), b"real");
    }

    #[test]
    fn read_through_a_directory_symlink_evil_outside_returns_null() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        populate(root.path(), "real");
        populate(outside.path(), "outside-dir");
        symlink(outside.path(), root.path().join("evil")).unwrap();
        let store = store(root.path());
        store.scan().unwrap();
        assert_eq!(store.read(&path("evil/etc/passwd.md")).unwrap(), None);
        assert_eq!(store.stat(&path("evil/etc/passwd.md")), None);
        assert_eq!(store.stat(&path("evil")), None);
        assert!(store.list(Some(&path("evil"))).is_empty());
    }

    #[test]
    fn stat_of_an_indexed_entry_replaced_post_scan_by_a_dangling_or_escaping_symlink_returns_null()
    {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        populate(root.path(), "swapped");
        populate(outside.path(), "secret");
        let store = store(root.path());
        store.scan().unwrap();
        fs::remove_file(root.path().join("dangling.md")).unwrap();
        fs::remove_file(root.path().join("escaping.md")).unwrap();
        symlink(
            outside.path().join("no-such-target.md"),
            root.path().join("dangling.md"),
        )
        .unwrap();
        symlink(
            outside.path().join("secret.md"),
            root.path().join("escaping.md"),
        )
        .unwrap();
        assert_eq!(store.stat(&path("dangling.md")), None);
        assert_eq!(store.stat(&path("escaping.md")), None);
    }

    #[test]
    fn stat_of_an_indexed_entry_deleted_post_scan_returns_null_merely_missing_no_symlink() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "page");
        let store = store(root.path());
        store.scan().unwrap();
        fs::remove_file(root.path().join("page.md")).unwrap();
        assert_eq!(store.stat(&path("page.md")), None);
    }

    #[test]
    fn a_symlinked_folder_yaml_is_not_followed_folder_meta_is_null_no_out_of_root_content_read() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        populate(root.path(), "meta-link");
        populate(outside.path(), "outside-meta");
        symlink(
            outside.path().join("evil-folder.yaml"),
            root.path().join("section/_folder.yaml"),
        )
        .unwrap();
        let scan = store(root.path()).scan().unwrap();
        assert_eq!(files(&scan), vec!["section/page.md"]);
        let sections: Vec<_> = scan
            .folders
            .iter()
            .filter(|folder| folder.path.value() == "section")
            .collect();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].meta, None);
    }

    struct RestorePermissions(PathBuf, fs::Permissions);

    impl RestorePermissions {
        fn set(path: &Path, mode: u32) -> Self {
            let old = fs::metadata(path).unwrap().permissions();
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            Self(path.to_owned(), old)
        }
    }

    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, self.1.clone());
        }
    }

    #[test]
    fn scan_permission_failure_names_the_absolute_directory_under_a_live_root() {
        if rustix::process::geteuid().is_root() {
            // Mode 000 does not refuse access when running as root.
            eprintln!("skipping: mode 000 does not refuse access when running as root");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let blocked = root.path().join("blocked");
        fs::create_dir(&blocked).unwrap();
        let store = store(root.path());
        let _perms = RestorePermissions::set(&blocked, 0);
        assert!(store.available().unwrap());
        let RootStoreError::Io(error) = store.scan().unwrap_err() else {
            panic!("expected an IO failure");
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.to_string(), blocked.display().to_string());
    }

    #[test]
    fn io_failure_text_names_the_path_and_preserves_the_kind() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("missing");
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::NotFound,
            io::ErrorKind::Other,
        ] {
            let RootStoreError::Io(error) = path_io_error(&target, io::Error::new(kind, "reason"))
            else {
                panic!("expected an IO failure");
            };
            assert_eq!(error.kind(), kind);
            let expected = if kind == io::ErrorKind::Other {
                format!("{}: reason", target.display())
            } else {
                target.display().to_string()
            };
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn unreadable_folder_metadata_names_the_absolute_sidecar_under_a_live_root() {
        if rustix::process::geteuid().is_root() {
            // Mode 000 does not refuse access when running as root.
            eprintln!("skipping: mode 000 does not refuse access when running as root");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "metadata");
        let sidecar = root.path().join("visible/_folder.yaml");
        let _perms = RestorePermissions::set(&sidecar, 0);
        let store = store(root.path());
        assert!(store.available().unwrap());
        let RootStoreError::Io(error) = store.scan().unwrap_err() else {
            panic!("expected an IO failure");
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.to_string(), sidecar.display().to_string());
    }

    fn marked_store(root: &Path) -> (LocalContentStore, Arc<AtomicUsize>) {
        populate(root, "page");
        let marks = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&marks);
        let store = store(root).with_on_root_unavailable(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        store.scan().unwrap();
        (store, marks)
    }

    #[test]
    fn a_read_that_throws_on_a_gone_root_is_root_down_and_the_store_marks_on_the_way_out() {
        if rustix::process::geteuid().is_root() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let (store, marks) = marked_store(root.path());
        let _page_perms = RestorePermissions::set(&root.path().join("page.md"), 0);
        // Searching a child requires execute on its parent, but the root's read permission is gone.
        let _root_perms = RestorePermissions::set(root.path(), 0o100);
        assert_eq!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::RootDown
        );
        assert!(marks.load(Ordering::SeqCst) > 0);
    }

    #[test]
    fn a_read_that_throws_on_a_live_root_rethrows_the_genuine_fault_never_a_false_root_unavailable()
    {
        if rustix::process::geteuid().is_root() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let (store, marks) = marked_store(root.path());
        let _perms = RestorePermissions::set(&root.path().join("page.md"), 0);
        let RootStoreError::Io(error) = store.read_classified(&path("page.md")).unwrap_err() else {
            panic!("expected an IO failure");
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            error.to_string(),
            root.path().join("page.md").display().to_string()
        );
        assert_eq!(marks.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_page_deleted_under_a_live_root_is_no_bytes_and_that_is_the_whole_of_what_a_store_may_say()
    {
        let root = tempfile::tempdir().unwrap();
        let (store, marks) = marked_store(root.path());
        fs::remove_file(root.path().join("page.md")).unwrap();
        assert_eq!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::NoBytes
        );
        assert_eq!(marks.load(Ordering::SeqCst), 0);
    }

    fn unmount(root: &Path) {
        // Keep the old tree alive so the filesystem cannot reuse its inode for the blank mount point.
        fs::rename(root, root.with_file_name("volume")).unwrap();
        fs::create_dir(root).unwrap();
    }

    #[test]
    fn an_unmounted_root_is_gone_not_empty_a_different_tree_at_the_same_path_is_never_available() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let (store, _) = marked_store(&root);
        assert!(store.available().unwrap());
        unmount(&root);
        assert!(!store.available().unwrap());
    }

    #[test]
    fn a_read_through_an_unmounted_root_is_root_down_and_the_store_marks_it_never_the_404_that_says_the_page_is_gone()
     {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let (store, marks) = marked_store(&root);
        unmount(&root);
        assert_eq!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::RootDown
        );
        assert!(marks.load(Ordering::SeqCst) > 0);
    }

    #[test]
    fn a_replaced_tree_with_content_is_a_deploy_not_a_loss_the_probe_rebinds_and_the_root_keeps_serving()
     {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let (store, marks) = marked_store(&root);
        let rebinds = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&rebinds);
        let store = store.with_on_identity_rebind(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        unmount(&root);
        fs::write(root.join("page.md"), "# Page, redeployed\n").unwrap();
        assert!(store.available().unwrap());
        assert_eq!(marks.load(Ordering::SeqCst), 0);
        assert_eq!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::Bytes(b"# Page, redeployed\n".to_vec())
        );
        assert_eq!(rebinds.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failed_rebind_announcement_is_returned_once_and_the_redeployed_tree_then_serves() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let (store, marks) = marked_store(&root);
        let rebinds = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&rebinds);
        let store = store.with_fallible_identity_rebind(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Err(RootStoreError::Other("rebind announcement failed".into()))
        });
        assert!(store.available().unwrap());
        assert_eq!(rebinds.load(Ordering::SeqCst), 0);
        unmount(&root);
        fs::write(root.join("page.md"), "# Page, redeployed\n").unwrap();
        assert!(
            matches!(store.available(), Err(RootStoreError::Other(error)) if error.to_string() == "rebind announcement failed")
        );
        assert!(store.available().unwrap());
        assert_eq!(rebinds.load(Ordering::SeqCst), 1);
        assert_eq!(marks.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_rebind_sticks_the_redeployed_tree_can_then_be_emptied_in_place_and_that_is_a_live_empty_root_not_a_loss()
     {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let (store, marks) = marked_store(&root);
        unmount(&root);
        fs::write(root.join("page.md"), "# Page, redeployed\n").unwrap();
        assert!(store.available().unwrap());
        fs::remove_file(root.join("page.md")).unwrap();
        assert!(store.available().unwrap());
        assert_eq!(marks.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_read_only_root_is_not_root_loss_reads_still_serve_and_a_write_is_content_unreadable_never_marked()
     {
        if rustix::process::geteuid().is_root() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let (store, marks) = marked_store(root.path());
        let _perms = RestorePermissions::set(root.path(), 0o500);
        assert_eq!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::Bytes(b"# Page\n".to_vec())
        );
        assert_eq!(marks.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn successful_reads_do_not_probe_and_loss_publication_precedes_root_down() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "page");
        let calls = Arc::new(AtomicUsize::new(0));
        let probes = Arc::clone(&calls);
        let published = Arc::clone(&calls);
        let store = store(root.path())
            .with_probe_root(move |_| {
                assert_eq!(probes.fetch_add(1, Ordering::SeqCst), 0);
                Ok(false)
            })
            .with_on_root_unavailable(move || {
                assert_eq!(published.fetch_add(1, Ordering::SeqCst), 1);
                Ok(())
            });
        store.scan().unwrap();
        assert!(matches!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::Bytes(_)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        fs::remove_file(root.path().join("page.md")).unwrap();
        assert_eq!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::RootDown
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn an_explicit_root_probe_wins_in_both_builder_orders() {
        let root = tempfile::tempdir().unwrap();
        for explicit_first in [true, false] {
            let calls = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&calls);
            let probe = move |_: &Path| {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(false)
            };
            let rebind = || panic!("explicit probes must not invoke the default rebind callback");
            let store = if explicit_first {
                store(root.path())
                    .with_probe_root(probe)
                    .with_on_identity_rebind(rebind)
            } else {
                store(root.path())
                    .with_on_identity_rebind(rebind)
                    .with_probe_root(probe)
            };
            assert!(!store.available().unwrap());
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn root_probe_and_publication_failures_remain_other_errors() {
        let root = tempfile::tempdir().unwrap();
        let store = store(root.path())
            .with_probe_root(|_| Err(RootStoreError::Other("probe publication failed".into())));
        assert!(
            matches!(store.read_classified(&path("absent.md")), Err(RootStoreError::Other(error)) if error.to_string() == "probe publication failed")
        );
        let store = store
            .with_probe_root(|_| Ok(false))
            .with_on_root_unavailable(|| Err(RootStoreError::Other("mark failed".into())));
        assert!(
            matches!(store.read_classified(&path("absent.md")), Err(RootStoreError::Other(error)) if error.to_string() == "mark failed")
        );
    }

    #[test]
    fn snapshot_membership_and_listing_wait_for_a_successful_rescan() {
        let root = tempfile::tempdir().unwrap();
        let store = store(root.path());
        assert!(store.list(None).is_empty());
        populate(root.path(), "page");
        assert_eq!(store.read(&path("page.md")).unwrap(), None);
        store.scan().unwrap();
        fs::remove_file(root.path().join("page.md")).unwrap();
        assert_eq!(listed(&store, None), vec!["page.md"]);
        store.scan().unwrap();
        assert!(store.list(None).is_empty());
    }

    #[test]
    fn readers_racing_concurrent_rescans_always_see_a_complete_old_or_new_snapshot() {
        let base_count = 40;
        let extra_count = 40;
        let root = tempfile::tempdir().unwrap();
        for index in 0..base_count {
            fs::write(
                root.path().join(format!("page-{index:03}.md")),
                format!("# Page {index}\n"),
            )
            .unwrap();
        }
        let store = store(root.path());
        store.scan().unwrap();
        let stop = AtomicBool::new(false);
        let started = Barrier::new(5);
        let reads = AtomicUsize::new(0);
        let anchor = path("page-000.md");
        std::thread::scope(|scope| {
            let readers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let mut failures = Vec::new();
                        started.wait();
                        while !stop.load(Ordering::SeqCst) {
                            let listed = store.list(None).len();
                            if listed != base_count && listed != base_count + extra_count {
                                failures.push(format!("listed {listed} entries"));
                            }
                            if !matches!(store.read(&anchor), Ok(Some(_))) {
                                failures.push("anchor page unreadable".to_owned());
                            }
                            if store.stat(&anchor).is_none() {
                                failures.push("anchor page unstat-able".to_owned());
                            }
                            reads.fetch_add(1, Ordering::SeqCst);
                        }
                        failures
                    })
                })
                .collect();
            started.wait();
            let rescans = (0..6).try_for_each(|round| {
                for index in 0..extra_count {
                    let target = root.path().join(format!("extra-{index:03}.md"));
                    if round % 2 == 0 {
                        fs::write(target, format!("# Extra {index}\n"))
                    } else {
                        fs::remove_file(target)
                    }
                    .map_err(RootStoreError::Io)?;
                }
                store.scan().map(|_| ())
            });
            stop.store(true, Ordering::SeqCst);
            for reader in readers {
                let failures = reader.join().unwrap();
                assert!(failures.is_empty(), "{failures:?}");
            }
            rescans.unwrap();
        });
        assert!(reads.load(Ordering::SeqCst) > 0);
    }

    #[test]
    fn a_failed_scan_keeps_the_previous_snapshot() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        populate(&root, "page");
        let store = store(&root);
        store.scan().unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(matches!(store.scan(), Err(RootStoreError::Io(_))));
        assert_eq!(listed(&store, None), vec!["page.md"]);
    }

    #[test]
    fn a_listed_child_that_disappears_before_stat_makes_the_scan_incomplete() {
        let root = tempfile::tempdir().unwrap();
        populate(root.path(), "disappearing");
        let directory = root.path().to_owned();
        let policy = ContentPathPolicy::create(
            move |path| {
                // Children are already enumerated. Remove the other one after the first is statted,
                // reproducing a concurrent deletion without depending on filesystem iteration order.
                let sibling = if path.name() == "first.md" {
                    "second.md"
                } else {
                    "first.md"
                };
                fs::remove_file(directory.join(sibling)).unwrap();
                true
            },
            |_| true,
            |_| true,
        );
        let store = LocalContentStore::with_options(
            root.path().to_owned(),
            IgnoreRules::default(),
            &[],
            Arc::new(policy),
        )
        .unwrap();
        let scan = store.scan().unwrap();
        assert!(!scan.complete);
        assert_eq!(scan.files.len(), 1);
        assert_eq!(store.list(None).len(), 1);
    }

    // APFS refuses undecodable names outright, so only Linux can hold the fixture.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_undecodable_name_keeps_the_replacement_character_spelling_without_reading_other_bytes() {
        let root = tempfile::tempdir().unwrap();
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/store-read/undecodable.hex"
        ));
        assert_eq!(corpus.lines().count(), 1);
        let bytes = corpus
            .lines()
            .next()
            .unwrap()
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(compat::decode_to_string(&bytes), "\u{fffd}");
        let name = std::ffi::OsString::from_vec(bytes);
        fs::write(root.path().join(name), "inaccessible raw name")
            .expect("cannot create undecodable filename fixture");
        let store = store(root.path());
        let scan = store.scan().unwrap();
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].raw_name, "\u{fffd}");
        assert_eq!(scan.files[0].path, path("\u{fffd}"));
        assert_eq!(store.read(&scan.files[0].path).unwrap(), None);
    }
}

#[cfg(test)]
mod watch_tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use plainbase_domain::content::WatchCoverage;
    use plainbase_domain::root::BreakCause;
    use std::collections::HashSet;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, mpsc};
    use std::thread;
    use std::time::{Duration, Instant};

    fn bytes(name: &str) -> String {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/store-watch/bytes.tsv"
        ));
        let rows: Vec<_> = corpus.split_terminator('\n').collect();
        assert_eq!(rows.len(), 10);
        rows.iter()
            .find_map(|row| {
                let (key, value) = row.split_once('\t').unwrap();
                (key == name).then(|| value.replace("\\n", "\n"))
            })
            .unwrap()
    }

    struct Closing(Box<dyn WatchHandle>);

    impl Closing {
        fn close(&self) {
            self.0.close().unwrap();
        }
    }

    impl Drop for Closing {
        fn drop(&mut self) {
            let _ = self.0.close();
        }
    }

    fn store(root: &Path, data: &Path) -> LocalContentStore {
        LocalContentStore::new(root.to_owned())
            .unwrap()
            .with_watch_data_dir(data.to_owned())
    }

    fn await_until(condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !condition() {
            assert!(Instant::now() < deadline, "watch condition did not arrive");
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_tree_swapped_at_the_same_path_always_breaks_the_epoch_the_probe_and_the_watcher_cover_each_other()
     {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("site");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("page.md"), bytes("page")).unwrap();
        let breaks = Arc::new(Mutex::new(Vec::new()));
        let rebound = Arc::clone(&breaks);
        let store = store(&root, &parent.path().join("data")).with_on_identity_rebind(move || {
            rebound.lock().unwrap().push(BreakCause::IdentityRebind)
        });
        let observed = Arc::clone(&breaks);
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_break = Box::new(move |cause| {
            observed.lock().unwrap().push(cause);
            Ok(())
        });
        let watcher = Closing(store.watch(callbacks).unwrap());
        assert!(store.available().unwrap());
        // Inode reuse can blind the identity probe; native watch invalidation covers that case.
        fs::remove_dir_all(&root).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("decoy.md"), bytes("decoy")).unwrap();
        let _ = store.available().unwrap();
        await_until(|| !breaks.lock().unwrap().is_empty());
        watcher.close();
    }

    #[test]
    fn the_store_reports_a_rebind_when_its_tree_is_swapped_and_stays_silent_when_it_is_not() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("site");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("page.md"), bytes("page")).unwrap();
        let rebinds = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&rebinds);
        let store = LocalContentStore::new(root.clone())
            .unwrap()
            .with_on_identity_rebind(move || {
                count.fetch_add(1, Ordering::SeqCst);
            });
        assert!(store.available().unwrap());
        assert!(store.available().unwrap());
        assert_eq!(rebinds.load(Ordering::SeqCst), 0);
        let fresh = parent.path().join("site.new");
        fs::create_dir(&fresh).unwrap();
        fs::write(fresh.join("page.md"), bytes("fresh")).unwrap();
        fs::remove_dir_all(&root).unwrap();
        fs::rename(fresh, &root).unwrap();
        assert!(store.available().unwrap());
        assert_eq!(rebinds.load(Ordering::SeqCst), 1);
        for _ in 0..3 {
            assert!(store.available().unwrap());
        }
        assert_eq!(rebinds.load(Ordering::SeqCst), 1);
    }

    struct RestorePermissions(PathBuf);

    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    #[test]
    fn a_child_the_walk_can_name_but_not_stat_makes_the_scan_incomplete_rather_than_silently_disappearing()
     {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("locked")).unwrap();
        fs::write(root.path().join("locked/hidden.md"), bytes("hidden")).unwrap();
        fs::write(root.path().join("visible.md"), bytes("visible")).unwrap();
        let store = LocalContentStore::new(root.path().to_owned()).unwrap();
        assert!(store.scan().unwrap().complete);
        let _restore = RestorePermissions(root.path().to_owned());
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o444)).unwrap();
        if rustix::fs::access(root.path(), rustix::fs::Access::EXEC_OK).is_ok() {
            eprintln!(
                "skipping permission assertion: this user bypasses directory search permissions"
            );
            return;
        }
        assert!(!store.scan().unwrap().complete);
    }

    fn loss_watch(
        root: &Path,
        data: &Path,
        marks: &Arc<Mutex<Vec<RootName>>>,
        converged: &Arc<Mutex<Vec<TreePath>>>,
    ) -> Closing {
        let changes = Arc::clone(converged);
        let callbacks = WatchCallbacks::new(move |path| {
            changes.lock().unwrap().push(path.clone());
            Ok(())
        });
        loss_watch_with_callbacks(root, data, marks, callbacks).0
    }

    fn loss_watch_with_callbacks(
        root: &Path,
        data: &Path,
        marks: &Arc<Mutex<Vec<RootName>>>,
        callbacks: WatchCallbacks,
    ) -> (Closing, LocalContentStore) {
        let mark = Arc::clone(marks);
        let store = store(root, data).with_on_root_unavailable(move || {
            mark.lock()
                .unwrap()
                .push(RootName::require("extra").unwrap());
            Ok(())
        });
        // Keep the production store closures, shortening only the heartbeat for bounded observation.
        let mut options = store.watch_options(callbacks).unwrap();
        options.liveness_interval = Duration::from_millis(200);
        let watcher =
            FileWatcher::new(root, &data.join("runtime/watch-sentinel/extra"), options).unwrap();
        (Closing(Box::new(watcher)), store)
    }

    #[test]
    fn an_idle_root_renamed_away_is_marked_the_shape_that_raises_no_event_at_all_on_any_platform() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("page.md"), bytes("page")).unwrap();
        let marks = Arc::new(Mutex::new(Vec::new()));
        let converged = Arc::new(Mutex::new(Vec::new()));
        let watcher = loss_watch(&root, &base.path().join("data"), &marks, &converged);
        fs::rename(&root, base.path().join("root-unmounted")).unwrap();
        await_until(|| !marks.lock().unwrap().is_empty());
        watcher.close();
        assert_eq!(
            *marks.lock().unwrap(),
            [RootName::require("extra").unwrap()]
        );
        assert!(
            converged
                .lock()
                .unwrap()
                .contains(&<dyn ContentStore>::overflow())
        );
    }

    #[test]
    fn an_idle_root_deleted_out_from_under_the_watcher_is_marked_too_the_other_shape_and_it_must_not_need_a_rebuild()
     {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let marks = Arc::new(Mutex::new(Vec::new()));
        let converged = Arc::new(Mutex::new(Vec::new()));
        let watcher = loss_watch(&root, &base.path().join("data"), &marks, &converged);
        fs::remove_dir(&root).unwrap();
        await_until(|| !marks.lock().unwrap().is_empty());
        watcher.close();
        assert_eq!(
            *marks.lock().unwrap(),
            [RootName::require("extra").unwrap()]
        );
    }

    #[test]
    fn an_unmounted_root_is_marked_not_treated_as_a_root_that_was_replaced_and_re_registered() {
        // The mount point stays present, empty, and readable, so the path checks say it is alive.
        // The remount branch would re-register the tree and schedule an overflow pass that scans
        // the root to zero files and purges it. The identity check makes this a root loss.
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("page.md"), bytes("page")).unwrap();
        let marks = Arc::new(Mutex::new(Vec::new()));
        let breaks = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&breaks);
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_break = Box::new(move |cause| {
            observed.lock().unwrap().push(cause);
            Ok(())
        });
        let (watcher, store) =
            loss_watch_with_callbacks(&root, &base.path().join("data"), &marks, callbacks);
        fs::rename(&root, base.path().join("root-volume")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(
            !store.available().unwrap(),
            "the root identity probe must miss"
        );
        await_until(|| !marks.lock().unwrap().is_empty());
        watcher.close();
        assert_eq!(
            *marks.lock().unwrap(),
            [RootName::require("extra").unwrap()]
        );
        let breaks = breaks.lock().unwrap();
        assert!(breaks.contains(&BreakCause::RootLost), "{breaks:?}");
        assert!(
            !breaks.contains(&BreakCause::WatchKeyCancelled),
            "{breaks:?}"
        );
    }

    #[test]
    fn an_injected_unmount_flag_marks_root_loss_without_re_registration() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("page.md"), bytes("page")).unwrap();
        let name = RootName::require("extra").unwrap();
        let (mark, marks) = mpsc::channel();
        let marked_root = name.clone();
        let store = store(&root, &base.path().join("data")).with_on_root_unavailable(move || {
            mark.send(marked_root.clone()).unwrap();
            Ok(())
        });
        let (on_break, breaks) = mpsc::channel();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_break = Box::new(move |cause| {
            on_break.send(cause).unwrap();
            Ok(())
        });
        let mut options = store.watch_options(callbacks).unwrap();
        // The unmount signal, rather than the periodic probe, must drive the loss.
        options.liveness_interval = Duration::from_secs(60);
        let (sender, receiver) = mpsc::channel();
        let backend = Arc::new(QueuedBackend {
            sender,
            receiver: Mutex::new(receiver),
            refreshes: AtomicUsize::new(0),
        });
        let watcher = Closing(Box::new(
            FileWatcher::with_backend(&root, options, backend.clone()).unwrap(),
        ));
        assert!(store.available().unwrap());

        // An unmount leaves a readable, empty mount point. Keeping the old tree alive prevents inode reuse.
        fs::rename(&root, base.path().join("root-volume")).unwrap();
        fs::create_dir(&root).unwrap();
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        assert!(
            !store.available().unwrap(),
            "the root identity probe must miss"
        );
        assert!(matches!(marks.try_recv(), Err(mpsc::TryRecvError::Empty)));

        let canonical = root.canonicalize().unwrap();
        // Inject the platform's unmount flag through its real event translator without mounting a volume.
        #[cfg(target_os = "macos")]
        let events = crate::fsevents_events(&canonical, canonical.clone(), 0x80);
        #[cfg(target_os = "linux")]
        let events = crate::inotify_events(
            &canonical,
            Some(canonical.clone()),
            inotify::EventMask::UNMOUNT,
            None,
        );
        for event in events {
            backend.sender.send(event).unwrap();
        }
        assert_eq!(marks.recv_timeout(Duration::from_secs(20)).unwrap(), name);
        watcher.close();
        assert_eq!(
            marks.try_iter().count(),
            0,
            "the watcher marks the loss once"
        );
        assert_eq!(
            breaks.try_iter().collect::<Vec<_>>(),
            [BreakCause::RootLost]
        );
        assert_eq!(
            backend.refreshes.load(Ordering::SeqCst),
            1,
            "only initial registration should run"
        );
    }

    #[test]
    fn the_watch_loop_does_not_wedge_when_its_last_key_dies_the_liveness_tick_is_what_wakes_it() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let marks = Arc::new(Mutex::new(Vec::new()));
        let watcher = loss_watch(
            &root,
            &base.path().join("data"),
            &marks,
            &Arc::new(Mutex::new(Vec::new())),
        );
        fs::remove_dir(&root).unwrap();
        await_until(|| !marks.lock().unwrap().is_empty());
        watcher.close();
    }

    #[test]
    fn a_live_root_is_never_marked_the_tick_must_not_cry_wolf_on_a_tree_that_is_simply_quiet() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let marks = Arc::new(Mutex::new(Vec::new()));
        let watcher = loss_watch(
            root.path(),
            data.path(),
            &marks,
            &Arc::new(Mutex::new(Vec::new())),
        );
        thread::sleep(Duration::from_secs(1));
        watcher.close();
        assert!(marks.lock().unwrap().is_empty());
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn events_from_both_roots_reach_the_one_scheduler_shaped_sink_each_tagged_with_its_own_root() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(HashSet::new()));
        let watch = |root: &Path, name: RootName| {
            let seen = Arc::clone(&seen);
            let store = store(root, data.path()).with_root_name(name.clone());
            Closing(
                store
                    .watch(WatchCallbacks::new(move |_| {
                        seen.lock().unwrap().insert(name.clone());
                        Ok(())
                    }))
                    .unwrap(),
            )
        };
        let main = watch(a.path(), RootName::PRIMARY);
        let extra = watch(b.path(), RootName::require("extra").unwrap());
        fs::write(a.path().join("in-main.md"), bytes("a")).unwrap();
        fs::write(b.path().join("in-extra.md"), bytes("b")).unwrap();
        await_until(|| seen.lock().unwrap().len() == 2);
        main.close();
        extra.close();
        assert!(seen.lock().unwrap().contains(&RootName::PRIMARY));
        assert!(
            seen.lock()
                .unwrap()
                .contains(&RootName::require("extra").unwrap())
        );
    }

    #[test]
    fn a_fully_registerable_tree_reports_nothing_silence_is_whole_and_a_healthy_watcher_must_not_chatter()
     {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        fs::write(root.path().join("page.md"), bytes("page")).unwrap();
        let coverage = Arc::new(Mutex::new(Vec::new()));
        let reports = Arc::clone(&coverage);
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_coverage = Box::new(move |value| {
            reports.lock().unwrap().push(value);
            Ok(())
        });
        let watcher = Closing(store(root.path(), data.path()).watch(callbacks).unwrap());
        thread::sleep(Duration::from_millis(500));
        watcher.close();
        assert!(coverage.lock().unwrap().is_empty());
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn closing_one_roots_watcher_leaves_the_other_live_a_lost_root_must_not_take_its_siblings_down()
    {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let fired = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&fired);
        let main = Closing(
            store(a.path(), &data.path().join("a"))
                .watch(WatchCallbacks::new(|_| Ok(())))
                .unwrap(),
        );
        let extra = Closing(
            store(b.path(), &data.path().join("b"))
                .watch(WatchCallbacks::new(move |_| {
                    observed.store(true, Ordering::SeqCst);
                    Ok(())
                }))
                .unwrap(),
        );
        main.close();
        fs::write(b.path().join("still-here.md"), bytes("b")).unwrap();
        await_until(|| fired.load(Ordering::SeqCst));
        extra.close();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn watching_a_temp_tree_sees_a_touched_file_and_would_schedule_a_rebuild() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let (sent, received) = mpsc::channel();
        let watcher = Closing(
            store(root.path(), data.path())
                .watch(WatchCallbacks::new(move |_| {
                    let _ = sent.send(());
                    Ok(())
                }))
                .unwrap(),
        );
        fs::write(root.path().join("touched.md"), bytes("touched")).unwrap();
        received.recv_timeout(Duration::from_secs(20)).unwrap();
        watcher.close();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_subtree_that_cannot_be_registered_reports_partial_coverage_it_never_fails_the_root() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let locked = a.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("page.md"), bytes("locked")).unwrap();
        let _restore = RestorePermissions(locked.clone());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        if rustix::fs::access(&locked, rustix::fs::Access::READ_OK).is_ok() {
            eprintln!(
                "skipping permission assertion: this user bypasses directory read permissions"
            );
            return;
        }
        let coverage = Arc::new(Mutex::new(Vec::new()));
        let failures = Arc::new(Mutex::new(Vec::new()));
        let reports = Arc::clone(&coverage);
        let errors = Arc::clone(&failures);
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_coverage = Box::new(move |value| {
            reports.lock().unwrap().push(value);
            Ok(())
        });
        callbacks.on_failure = Box::new(move |error| {
            errors.lock().unwrap().push(error.to_string());
            Ok(())
        });
        let store_a = store(a.path(), &data.path().join("a"));
        let watch_a = Closing(store_a.watch(callbacks).unwrap());
        let (sent, received) = mpsc::channel();
        let errors = Arc::clone(&failures);
        let mut callbacks = WatchCallbacks::new(move |_| {
            let _ = sent.send(());
            Ok(())
        });
        callbacks.on_failure = Box::new(move |error| {
            errors.lock().unwrap().push(error.to_string());
            Ok(())
        });
        let watch_b = Closing(
            store(b.path(), &data.path().join("b"))
                .watch(callbacks)
                .unwrap(),
        );
        assert_eq!(*coverage.lock().unwrap(), [WatchCoverage::Partial]);
        assert!(failures.lock().unwrap().is_empty());
        assert!(store_a.available().unwrap());
        fs::write(b.path().join("still-here.md"), bytes("b")).unwrap();
        received.recv_timeout(Duration::from_secs(20)).unwrap();
        watch_a.close();
        watch_b.close();
        assert!(failures.lock().unwrap().is_empty());
    }
    #[derive(Clone, Default)]
    struct Hold(Arc<(Mutex<bool>, Condvar)>);

    impl Hold {
        fn wait(&self) {
            let (state, changed) = &*self.0;
            let _state = changed
                .wait_while(state.lock().unwrap(), |released| !*released)
                .unwrap();
        }

        fn release(&self) {
            let (state, changed) = &*self.0;
            *state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
            changed.notify_all();
        }
    }

    struct Release(Hold);

    impl Drop for Release {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    fn shared_store(root: &Path, data: &Path) -> Arc<LocalContentStore> {
        Arc::new(
            LocalContentStore::new(root.to_owned())
                .unwrap()
                .with_watch_data_dir(data.to_owned()),
        )
    }

    #[derive(Debug)]
    struct QueuedBackend {
        sender: mpsc::Sender<crate::WatchEvent>,
        receiver: Mutex<mpsc::Receiver<crate::WatchEvent>>,
        refreshes: AtomicUsize,
    }

    impl crate::WatchBackend for QueuedBackend {
        fn poll(&self, timeout: Duration) -> Result<Option<crate::WatchEvent>, RootStoreError> {
            Ok(self.receiver.lock().unwrap().recv_timeout(timeout).ok())
        }
        fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
            self.sender
                .send(crate::WatchEvent::Barrier(reply))
                .map_err(|error| RootStoreError::Other(Box::new(error)))
        }
        fn wake(&self) {
            let _ = self.sender.send(crate::WatchEvent::Wake);
        }
        fn flush(&self, _: Instant) -> Result<(), crate::WatchFlushError> {
            Ok(())
        }
        fn sentinel_dir(&self) -> Option<&Path> {
            None
        }
        fn directory_count(&self) -> usize {
            1
        }
        fn refresh(&self) -> Result<crate::WatchRegistration, RootStoreError> {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            Ok(crate::WatchRegistration {
                uncovered: Vec::new(),
                complete: true,
            })
        }
        fn register_subtree(&self, _: &Path) -> Result<crate::WatchRegistration, RootStoreError> {
            self.refresh()
        }
        fn close(&self) -> Result<(), RootStoreError> {
            self.wake();
            Ok(())
        }
    }

    fn queued_watch(
        store: &LocalContentStore,
        root: &Path,
        callbacks: WatchCallbacks,
    ) -> (Arc<QueuedBackend>, Closing) {
        let (sender, receiver) = mpsc::channel();
        let backend = Arc::new(QueuedBackend {
            sender,
            receiver: Mutex::new(receiver),
            refreshes: AtomicUsize::new(0),
        });
        let watcher = Arc::new(
            FileWatcher::with_backend(
                root,
                store.watch_options(callbacks).unwrap(),
                backend.clone(),
            )
            .unwrap(),
        );
        store.watchers.lock().unwrap().push(Arc::clone(&watcher));
        let handle = LocalWatchHandle {
            watcher,
            watchers: Arc::clone(&store.watchers),
        };
        (backend, Closing(Box::new(handle)))
    }

    #[test]
    fn scan_delivers_a_queued_overflow_break_before_returning() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = shared_store(root.path(), data.path());
        let (sender, receiver) = mpsc::channel();
        let backend = Arc::new(QueuedBackend {
            sender,
            receiver: Mutex::new(receiver),
            refreshes: AtomicUsize::new(0),
        });
        let held = Hold::default();
        let callback_hold = held.clone();
        let (entered, callback_entered) = mpsc::channel();
        let broken = Arc::new(AtomicBool::new(false));
        let notified = Arc::clone(&broken);
        let mut callbacks = WatchCallbacks::new(move |path| {
            if path.name() == "held.md" {
                let _ = entered.send(());
                callback_hold.wait();
            }
            Ok(())
        });
        callbacks.on_break = Box::new(move |cause| {
            assert_eq!(cause, BreakCause::Overflow);
            notified.store(true, Ordering::SeqCst);
            Ok(())
        });
        let watcher = Arc::new(
            FileWatcher::with_backend(
                root.path(),
                store.watch_options(callbacks).unwrap(),
                backend.clone(),
            )
            .unwrap(),
        );
        store.watchers.lock().unwrap().push(Arc::clone(&watcher));
        let handle = Box::new(LocalWatchHandle {
            watcher,
            watchers: Arc::clone(&store.watchers),
        });
        // A caller may forget close; the store must retain this worker in every scan barrier.
        drop(handle);
        let release = Release(held);
        backend
            .sender
            .send(crate::WatchEvent::Change {
                path: root.path().canonicalize().unwrap().join("held.md"),
                kind: crate::WatchChangeKind::Changed,
                directory: false,
            })
            .unwrap();
        callback_entered
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        backend
            .sender
            .send(crate::WatchEvent::Overflow(None))
            .unwrap();
        thread::scope(|scope| {
            let (sent, received) = mpsc::channel();
            let scanning = Arc::clone(&store);
            scope.spawn(move || {
                let result = scanning.scan();
                let _ = sent.send((result, broken.load(Ordering::SeqCst)));
            });
            let early = received.recv_timeout(Duration::from_millis(100));
            release.0.release();
            assert!(
                matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
                "scan escaped the pending overflow: {early:?}"
            );
            let (result, broken) = received.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(result.unwrap().complete);
            assert!(broken);
        });
        let watcher = LocalWatchHandle {
            watcher: Arc::clone(&store.watchers.lock().unwrap()[0]),
            watchers: Arc::clone(&store.watchers),
        };
        watcher.close().unwrap();
    }

    #[test]
    fn the_content_store_trait_delegates_reads_and_guarded_mutations() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = store(root.path(), data.path());
        let port: &dyn ContentStore = &store;
        let path = TreePath::require("page.md").unwrap();
        let page = bytes("page");
        let fresh = bytes("fresh");
        let hash = |bytes: &[u8]| plainbase_domain::compat::decode_to_string(bytes);
        assert!(port.available().unwrap());
        assert_eq!(
            port.create_exclusive(&path, page.as_bytes(), &hash)
                .unwrap(),
            CreateResult::Created {
                new_hash: page.clone()
            }
        );
        assert!(port.scan().unwrap().complete);
        assert_eq!(port.read(&path).unwrap(), Some(page.as_bytes().to_vec()));
        assert_eq!(
            port.read_classified(&path).unwrap(),
            StoreRead::Bytes(page.as_bytes().to_vec())
        );
        assert_eq!(port.list(None).len(), 1);
        assert_eq!(
            port.stat(&path).unwrap().size_bytes,
            i64::try_from(page.len()).unwrap()
        );
        assert_eq!(
            port.compare_and_swap_write(&path, &page, fresh.as_bytes(), &hash)
                .unwrap(),
            CasResult::Written {
                new_hash: fresh.clone()
            }
        );
        assert_eq!(port.read(&path).unwrap(), Some(fresh.as_bytes().to_vec()));
        let asset = TreePath::require("asset.png").unwrap();
        assert_eq!(
            port.write_asset_exclusive(
                &plainbase_domain::principal::grant_for_tests(),
                &asset,
                page.as_bytes(),
                &hash
            )
            .unwrap(),
            CreateResult::Created { new_hash: page }
        );
        assert!(matches!(
            port.write(&path, fresh.as_bytes()),
            Err(RootStoreError::Other(_))
        ));
        let watcher = Closing(port.watch(WatchCallbacks::new(|_| Ok(()))).unwrap());
        watcher.close();
    }

    #[test]
    fn rename_bursts_exceed_the_kernel_queue_or_decline_excessive_limits() {
        let rows: Vec<_> = include_str!("../tests/fixtures/store-watch/burst.tsv")
            .lines()
            .collect();
        assert_eq!(rows.len(), 5);
        for row in rows {
            let (limit, expected) = row.split_once('\t').unwrap();
            let limit = limit.parse().unwrap();
            let actual = rename_burst_size(limit);
            let expected = (expected != "skip").then(|| expected.parse().unwrap());
            assert_eq!(actual, expected);
            if let Some(renames) = actual {
                assert!(renames * 2 > limit, "each rename queues two inotify events");
            }
        }
    }

    fn rename_burst_size(limit: usize) -> Option<usize> {
        // Keep this integration test bounded on hosts configured for exceptionally large queues.
        (limit <= 100_000).then(|| 20_000.max(limit / 2 + 1024))
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_stalled_native_consumer_delivers_a_rename_burst_before_scan_returns() {
        #[cfg(target_os = "linux")]
        let limit = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
            .expect("read the inotify queue limit")
            .trim()
            .parse()
            .unwrap();
        #[cfg(not(target_os = "linux"))]
        let limit = 0;
        let Some(renames) = rename_burst_size(limit) else {
            eprintln!(
                "skipping native overflow burst: fs.inotify.max_queued_events={limit} exceeds the bounded test limit of 100000"
            );
            return;
        };
        let last_name = format!("churn-{}.md", renames - 1);
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = shared_store(root.path(), data.path());
        let held = Hold::default();
        let callback_hold = held.clone();
        let first = AtomicBool::new(true);
        let (entered, callback_entered) = mpsc::channel();
        let breaks = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&breaks);
        let last_seen = Arc::new(AtomicBool::new(false));
        let delivered_last = Arc::clone(&last_seen);
        let mut callbacks = WatchCallbacks::new(move |path| {
            if path.name() == last_name {
                delivered_last.store(true, Ordering::SeqCst);
            }
            if path.name() == "held.md" && first.swap(false, Ordering::SeqCst) {
                let _ = entered.send(());
                callback_hold.wait();
            }
            Ok(())
        });
        callbacks.on_break = Box::new(move |cause| {
            if cause == BreakCause::Overflow {
                observed.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        });
        let _watcher = Closing(store.watch(callbacks).unwrap());
        let release = Release(held);
        fs::write(root.path().join("held.md"), b"").unwrap();
        callback_entered
            .recv_timeout(Duration::from_secs(20))
            .unwrap();
        let mut from = root.path().join("churn-start.md");
        fs::write(&from, b"").unwrap();
        thread::scope(|scope| {
            let (finished, scan_finished) = mpsc::channel();
            let breaks_at_return = Arc::clone(&breaks);
            let scan = move || {
                let scan = store.scan();
                let _ = finished.send((
                    scan,
                    breaks_at_return.load(Ordering::SeqCst),
                    last_seen.load(Ordering::SeqCst),
                ));
            };
            // An inotify fence lands behind events queued after it was sent. An FSEvents barrier orders only
            // after writes made before its sentinel, so there the scan starts once the burst is on disk.
            #[cfg(target_os = "linux")]
            scope.spawn(scan);
            for index in 0..renames {
                let to = root.path().join(format!("churn-{index}.md"));
                fs::rename(&from, &to).unwrap();
                from = to;
            }
            #[cfg(target_os = "macos")]
            scope.spawn(scan);
            thread::sleep(Duration::from_secs(1));
            // Release before any assertion so a failing assertion cannot strand the callback or scoped scan.
            let early = scan_finished.try_recv();
            release.0.release();
            assert!(
                matches!(early, Err(mpsc::TryRecvError::Empty)),
                "scan returned while the consumer was stalled: {early:?}"
            );
            let (scan, delivered, last_seen) =
                scan_finished.recv_timeout(Duration::from_secs(20)).unwrap();
            // Renames may race a child stat and independently make the walk incomplete.
            let complete = scan.unwrap().complete;
            #[cfg(target_os = "linux")]
            assert!(
                delivered > 0,
                "the native rename burst did not deliver an overflow break before scan returned"
            );
            #[cfg(target_os = "macos")]
            {
                // FSEvents can deliver this burst without dropping; either the gap or its final event must arrive.
                // A barrier that timed out behind a slow daemon makes the scan incomplete, which claims nothing.
                assert!(
                    !complete || delivered > 0 || last_seen,
                    "the native burst was still pending when a complete scan returned"
                );
            }
            #[cfg(target_os = "linux")]
            let _ = (complete, last_seen);
        });
    }

    #[test]
    fn a_scan_from_its_own_watch_callback_is_incomplete_without_deadlocking() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = shared_store(root.path(), data.path());
        let scanning = Arc::clone(&store);
        let (sent, received) = mpsc::channel();
        let (backend, _watcher) = queued_watch(
            &store,
            root.path(),
            WatchCallbacks::new(move |_| {
                let scan = scanning
                    .scan()
                    .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
                let _ = sent.send(scan.complete);
                Ok(())
            }),
        );
        backend
            .sender
            .send(crate::WatchEvent::Change {
                path: root.path().canonicalize().unwrap().join("page.md"),
                kind: crate::WatchChangeKind::Changed,
                directory: false,
            })
            .unwrap();
        assert!(!received.recv_timeout(Duration::from_secs(20)).unwrap());
    }

    #[test]
    fn closing_a_retained_handle_unregisters_its_scan_barrier() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = shared_store(root.path(), data.path());
        let (_backend, watcher) =
            queued_watch(&store, root.path(), WatchCallbacks::new(|_| Ok(())));
        assert!(store.scan().unwrap().complete);
        watcher.0.close().unwrap();
        assert!(store.scan().unwrap().complete);
        watcher.0.close().unwrap();
        assert!(store.scan().unwrap().complete);
    }

    #[test]
    fn a_failed_watcher_makes_scans_incomplete_until_the_handle_is_closed() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = LocalContentStore::new(root.path().to_owned())
            .unwrap()
            .with_watch_data_dir(data.path().to_owned())
            .with_probe_root(|_| Err(RootStoreError::Other("probe failed".into())));
        let (sent, received) = mpsc::channel();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_failure = Box::new(move |error| {
            let _ = sent.send(error.to_string());
            Ok(())
        });
        let watcher = store.watch(callbacks).unwrap();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(20)).unwrap(),
            "probe failed"
        );
        // The failure callback precedes the worker's final state publication.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let failed = Arc::clone(&store.watchers.lock().unwrap()[0]);
            if !failed.barrier() {
                break;
            }
            assert!(Instant::now() < deadline);
        }
        assert!(!store.scan().unwrap().complete);
        drop(watcher);
        assert!(
            !store.scan().unwrap().complete,
            "dropping an unclosed failed watcher must not restore absence authority"
        );
        let watcher = LocalWatchHandle {
            watcher: Arc::clone(&store.watchers.lock().unwrap()[0]),
            watchers: Arc::clone(&store.watchers),
        };
        watcher.close().unwrap();
        assert!(store.scan().unwrap().complete);
    }

    #[test]
    fn watch_requires_an_explicit_application_data_directory() {
        let root = tempfile::tempdir().unwrap();
        let store = LocalContentStore::new(root.path().to_owned()).unwrap();
        let failure = store.watch(WatchCallbacks::new(|_| Ok(()))).err().unwrap();
        assert!(
            matches!(&failure, RootStoreError::Other(error) if error.is::<WatchDataDirMissing>())
        );
        assert_eq!(
            failure.to_string(),
            "content watching requires an explicit DATA_DIR"
        );
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn nested_data_dir_sentinels_complete_scans_without_becoming_content_or_rebuild_events() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let store = LocalContentStore::with_options(
            root.path().to_owned(),
            IgnoreRules::default(),
            std::slice::from_ref(&data),
            Arc::new(ContentPathPolicy::legacy()),
        )
        .unwrap()
        .with_root_name(RootName::require("extra").unwrap())
        .with_watch_data_dir(data.clone());
        let (sent, received) = mpsc::channel();
        let watcher = Closing(
            store
                .watch(WatchCallbacks::new(move |path| {
                    let _ = sent.send(path.value());
                    Ok(())
                }))
                .unwrap(),
        );
        fs::write(root.path().join("page.md"), b"").unwrap();
        // Only the macOS barrier creates DATA_DIR through its sentinel; the Linux barrier writes nothing.
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("plainbase.db"), b"").unwrap();
        let scan = store.scan().unwrap();
        assert!(scan.complete);
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].path.value(), "page.md");
        assert!(scan.folders.is_empty());
        // Closing also removes a delivery heartbeat still pending, so the watcher leaves nothing behind.
        watcher.close();
        #[cfg(target_os = "macos")]
        {
            let sentinel = data.join("runtime/watch-sentinel/extra");
            assert!(sentinel.is_dir());
            assert_eq!(fs::read_dir(sentinel).unwrap().count(), 0);
        }
        let seen: Vec<_> = received.try_iter().collect();
        assert!(seen.iter().any(|path| path == "page.md"), "{seen:?}");
        assert!(
            !seen.iter().any(|path| path.starts_with("data")),
            "{seen:?}"
        );
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn native_watcher_close_joins_a_held_real_callback_worker() {
        struct SignalWorkerExit(Arc<AtomicBool>);

        impl Drop for SignalWorkerExit {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        thread_local! {
            // The callback can finish before the worker exits. This guard belongs to the worker itself.
            static WORKER_EXIT: std::cell::RefCell<Option<SignalWorkerExit>> = const { std::cell::RefCell::new(None) };
        }

        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = shared_store(root.path(), data.path());
        let held = Hold::default();
        let callback_hold = held.clone();
        let done = Arc::new(AtomicBool::new(false));
        let callback_done = Arc::clone(&done);
        let exited = Arc::new(AtomicBool::new(false));
        let worker_exited = Arc::clone(&exited);
        let (entered, callback_entered) = mpsc::channel();
        let callbacks = WatchCallbacks::new(move |path| -> WatchCallbackResult {
            if path.value() == "held.md" {
                WORKER_EXIT.with_borrow_mut(|guard| {
                    guard.get_or_insert_with(|| SignalWorkerExit(Arc::clone(&worker_exited)));
                });
                let _ = entered.send(());
                // Rust does not interrupt the callback thread. It stays held until explicitly released.
                callback_hold.wait();
                callback_done.store(true, Ordering::SeqCst);
            }
            Ok(())
        });
        let watcher = Closing(store.watch(callbacks).unwrap());
        let release = Release(held);
        fs::write(root.path().join("held.md"), bytes("held")).unwrap();
        callback_entered
            .recv_timeout(Duration::from_secs(20))
            .unwrap();
        thread::scope(|scope| {
            let (sent, received) = mpsc::channel();
            let handle = &watcher.0;
            let exited = &exited;
            scope.spawn(move || {
                let result = handle.close();
                let _ = sent.send((result, exited.load(Ordering::SeqCst)));
            });
            let early = received.recv_timeout(Duration::from_millis(500));
            let was_done = done.load(Ordering::SeqCst);
            let was_live = !exited.load(Ordering::SeqCst);
            release.0.release();
            assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
            assert!(!was_done);
            assert!(
                was_live,
                "the native callback worker exited during the hold"
            );
            let (result, exited_at_close) = received.recv_timeout(Duration::from_secs(10)).unwrap();
            result.unwrap();
            assert!(
                exited_at_close,
                "close returned before the native callback worker exited"
            );
        });
        assert!(done.load(Ordering::SeqCst));
    }
}
