//! Local content store writes.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use plainbase_domain::content::{CasResult, CreateResult, TreePath};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::root::UnavailableCause;
use plainbase_domain::service::{RootStoreError, RootUnavailable};

use super::{LocalContentStore, path_io_error};
use crate::{close_file, is_within_root};

#[derive(Debug, thiserror::Error)]
#[error(
    "unconditional local write of '{path}' ({size} bytes) is reserved for the object-store mirror"
)]
struct UnconditionalWriteRefused {
    path: TreePath,
    size: usize,
}

impl LocalContentStore {
    /// Authoritative local roots accept only guarded CAS/create mutations.
    pub fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        Err(RootStoreError::Other(Box::new(UnconditionalWriteRefused {
            path: path.clone(),
            size: bytes.len(),
        })))
    }

    /// Materializes derived object-mirror state, which may legitimately be absent.
    pub fn write_mirror(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        // Retained raw names replace an indexed decomposed file rather than shadowing it with NFC.
        let target = self.resolve_on_disk(path, &self.current_snapshot());
        let parent = parent_of(&target)?;
        // A linked parent would carry the write outside the mirror. Missing components are fine:
        // create_dir_all makes real directories for them.
        if let Some(reason) = self.gates.existing_ancestor_reason(Some(parent)) {
            return Err(RootStoreError::Other(
                format!("refusing mirror write of '{path}': {reason}").into(),
            ));
        }
        // Only derived mirrors may recreate parents. Doing this to an authoritative lost root would
        // strand a partial skeleton of the operator's tree at its former mount point.
        fs::create_dir_all(parent).map_err(|error| path_io_error(parent, error))?;
        // Log the intent before IO so an interrupted materialization can be reconciled, never content.
        tracing::info!("Writing content file: {path} ({} bytes)", bytes.len());
        temporary_write(&target, &named_prefix(&target)?, bytes, Err, |tmp| {
            self.move_or_copy(path, tmp, &target)
        })
    }

    pub fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.refuse_if_root_gone()?;
        self.classify_write_exit(
            self.cas_write(path, base_hash, bytes, hasher),
            cas_ambiguous,
        )
    }

    fn cas_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        let snap = self.current_snapshot();
        let target = self.resolve_on_disk(path, &snap);
        // Scan-skipped entries, links and paths outside the root can never be CAS targets.
        if !self.policy.allows_file(path)
            || !snap.files.contains_key(path)
            || self
                .gates
                .access_rejection_reason(path, &target, false)
                .is_some()
            || !target.symlink_metadata().is_ok_and(|attrs| attrs.is_file())
            || !is_within_root(&self.root, &target)
        {
            return Ok(CasResult::Deleted);
        }
        // Capture bytes and identity together: the final re-stat must guard what was actually hashed.
        let read = (|| {
            let attrs =
                fs::symlink_metadata(&target).map_err(|error| path_io_error(&target, error))?;
            let current = fs::read(&target).map_err(|error| path_io_error(&target, error))?;
            Ok::<_, RootStoreError>((attrs, current))
        })();
        let (before, current) = match read {
            Ok(value) => value,
            Err(RootStoreError::Io(error)) => return Ok(CasResult::unreadable(error.to_string())),
            Err(error) => return Err(error),
        };
        let current_hash = hasher(&current);
        if current_hash != base_hash {
            return Ok(CasResult::Mismatch {
                current_bytes: Some(current),
                current_hash: Some(current_hash),
            });
        }
        tracing::info!("CAS-writing content file: {path} ({} bytes)", bytes.len());
        // Pre-rename IO must return Unreadable so the pipeline can undo its write-ahead mark.
        // Cleanup stays outside that conversion: its failure replaces the result and reaches the exit probe.
        temporary_write(
            &target,
            &named_prefix(&target)?,
            bytes,
            |error| Ok(CasResult::unreadable(error.to_string())),
            |tmp| {
                let now =
                    fs::symlink_metadata(&target).map_err(|error| path_io_error(&target, error))?;
                // Non-cooperating writers are detected by file key and nanosecond mtime before replace.
                if !same_identity(&before, &now) {
                    let current = fs::read(&target)
                        .map_err(|error| path_io_error(&target, error))
                        .ok();
                    let current_hash = current.as_deref().map(hasher);
                    return Ok(CasResult::Mismatch {
                        current_bytes: current,
                        current_hash,
                    });
                }
                match self.atomics.atomic_move(tmp, &target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                        tracing::warn!(
                            "atomic rename unsupported for {path}; falling back to copy+delete (non-atomic)"
                        );
                        if let Err(error) = self.atomics.copy_replace(tmp, &target) {
                            // Copy may have truncated the target. Keep the journal so reconciliation
                            // commits fully landed bytes or reports partial drift rather than losing intent.
                            return Ok(CasResult::Unreadable {
                                cause: path_io_error(&target, error).to_string(),
                                target_mutated: true,
                            });
                        }
                    }
                    Err(error) => return Err(path_io_error(&target, error)),
                }
                Ok(CasResult::Written {
                    new_hash: hasher(bytes),
                })
            },
        )
    }

    pub fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.refuse_if_root_gone()?;
        self.classify_write_exit(self.create_if_absent(path, bytes, hasher), create_ambiguous)
    }

    fn create_if_absent(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        let target = self.resolve_on_disk(path, &self.current_snapshot());
        // Client-supplied paths must pass every containment gate before even making parent directories.
        if let Some(reason) = self.gates.rejection_reason(path, &target) {
            tracing::warn!("Refusing create of '{path}': {reason}");
            return Ok(CreateResult::Rejected { reason });
        }
        tracing::info!("Creating content file: {path} ({} bytes)", bytes.len());
        let resolved = (|| {
            // Resolve each parent against live raw names, including decomposed directories added
            // since scanning. Creating an NFC twin would split the subtree and hide the new page.
            let resolution = self.gates.resolve_parent(path);
            if resolution.occupied_by_file {
                return Ok(None);
            }
            let mut dir = resolution.existing_prefix;
            // Only genuinely missing segments are created, and the root itself is never recreated.
            for segment in resolution.missing {
                dir.push(segment);
                fs::create_dir(&dir).map_err(|error| path_io_error(&dir, error))?;
            }
            let leaf = target
                .file_name()
                .ok_or_else(|| RootStoreError::Other("content target has no filename".into()))?;
            Ok::<_, RootStoreError>(Some(dir.join(leaf)))
        })();
        match resolved {
            Ok(Some(target)) if !self.gates.nfc_equivalent_sibling_exists(&target) => {
                self.write_if_absent(path, &target, bytes, hasher, false)
            }
            Ok(_) => Ok(CreateResult::Exists { path: path.clone() }),
            Err(RootStoreError::Io(error)) => Ok(CreateResult::unreadable(error.to_string())),
            Err(error) => Err(error),
        }
    }

    pub fn write_asset_exclusive(
        &self,
        _grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        // The grant is a compile-time witness that the edit policy check already ran.
        self.refuse_if_root_gone()?;
        self.classify_write_exit(self.write_asset(path, bytes, hasher), create_ambiguous)
    }

    fn write_asset(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        let target = self.resolve_on_disk(path, &self.current_snapshot());
        // A vanished or file-replaced page folder is ParentMissing, before the general rejection gate.
        // Follow the root link here: symlinked content roots are legal; gates still reject links below it.
        if !target.parent().is_some_and(Path::is_dir) {
            tracing::warn!(
                "Refusing asset write of '{path}': parent directory is absent or not a directory"
            );
            return Ok(CreateResult::ParentMissing);
        }
        if let Some(reason) = self.gates.rejection_reason(path, &target) {
            tracing::warn!("Refusing asset write of '{path}': {reason}");
            return Ok(CreateResult::Rejected { reason });
        }
        // An unseen decomposed leaf already occupies this NFC address. The hardlink still serializes races.
        if self.gates.nfc_equivalent_sibling_exists(&target) {
            return Ok(CreateResult::Exists { path: path.clone() });
        }
        tracing::info!("Writing asset file: {path} ({} bytes)", bytes.len());
        self.write_if_absent(path, &target, bytes, hasher, true)
    }

    fn write_if_absent(
        &self,
        path: &TreePath,
        target: &Path,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        asset: bool,
    ) -> Result<CreateResult, RootStoreError> {
        // A short prefix keeps a legal 255-byte target name from overflowing NAME_MAX for its temp.
        temporary_write(
            target,
            OsStr::new(".pbtmp"),
            bytes,
            |error| Ok(CreateResult::unreadable(error.to_string())),
            |tmp| match self.atomics.create_link(target, tmp) {
                // Publish complete bytes with O_EXCL, never a zero-byte window for a concurrent scan.
                Ok(()) => Ok(CreateResult::Created {
                    new_hash: hasher(bytes),
                }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    Ok(CreateResult::Exists { path: path.clone() })
                }
                // Generic collaborator IO is not a filesystem/unsupported-operation failure.
                // Preserve it as Unreadable instead of entering a fallback that could write bytes.
                Err(error)
                    if error.raw_os_error().is_none()
                        && error.kind() != io::ErrorKind::Unsupported =>
                {
                    Err(path_io_error(target, error))
                }
                // Other OS link errors and unsupported-operation errors fail an asset closed and send a
                // page to the fallback, rather than claiming root loss.
                Err(error) if asset => {
                    // Assets have no dirty-page recovery. An empty reservation could wedge uploads forever.
                    tracing::warn!(
                        "hard link failed for asset {path}: {error}; failing closed (no reserve-then-move)"
                    );
                    Ok(CreateResult::unreadable(format!(
                        "hard link failed: {error}; asset write fails closed"
                    )))
                }
                Err(error) => {
                    // Pages can self-heal an empty reservation after a crash: rebuild indexes it and
                    // reconciliation drift-skips the stale intent, whose expected hash differs.
                    tracing::warn!(
                        "hard link failed for {path}: {error}; falling back to reserve-then-move"
                    );
                    self.reserve_then_move(path, target, bytes, hasher)
                }
            },
        )
    }

    fn reserve_then_move(
        &self,
        path: &TreePath,
        target: &Path,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.reserve_then_move_with_close(path, target, bytes, hasher, close_file)
    }

    fn reserve_then_move_with_close(
        &self,
        path: &TreePath,
        target: &Path,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        close: impl FnOnce(File) -> io::Result<()>,
    ) -> Result<CreateResult, RootStoreError> {
        // rename alone replaces a destination. Exclusive reservation is what prevents clobber here.
        let reservation = match OpenOptions::new().write(true).create_new(true).open(target) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Ok(CreateResult::Exists { path: path.clone() });
            }
            Err(error) => {
                return Ok(CreateResult::unreadable(
                    path_io_error(target, error).to_string(),
                ));
            }
        };
        if let Err(error) = close(reservation) {
            // A failed reservation close can leave the empty file on disk.
            return Ok(CreateResult::unreadable(
                path_io_error(target, error).to_string(),
            ));
        }
        temporary_write(
            target,
            &named_prefix(target)?,
            bytes,
            |error| {
                // Nothing meaningful landed: remove the empty or partially copied reservation so a retry works.
                delete_if_exists(target)?;
                Ok(CreateResult::unreadable(error.to_string()))
            },
            |tmp| {
                self.move_or_copy(path, tmp, target)?;
                Ok(CreateResult::Created {
                    new_hash: hasher(bytes),
                })
            },
        )
    }

    fn move_or_copy(
        &self,
        path: &TreePath,
        tmp: &Path,
        target: &Path,
    ) -> Result<(), RootStoreError> {
        match self.atomics.atomic_move(tmp, target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                // Non-atomic filesystems rely on the pre-write intent log to reconcile interrupted copies.
                tracing::warn!(
                    "atomic rename unsupported for {path}; falling back to copy+delete (non-atomic)"
                );
                self.atomics
                    .copy_replace(tmp, target)
                    .map_err(|error| path_io_error(target, error))
            }
            Err(error) => Err(path_io_error(target, error)),
        }
    }

    fn refuse_if_root_gone(&self) -> Result<(), RootStoreError> {
        if self.available()? {
            Ok(())
        } else {
            self.root_gone()
        }
    }

    fn root_gone<T>(&self) -> Result<T, RootStoreError> {
        // Publication must finish before answering loss, so readers cannot continue serving stale health.
        (self.on_root_unavailable)()?;
        Err(RootStoreError::Unavailable(RootUnavailable {
            root: self.root_name.clone(),
            reason: UnavailableCause::Vanished,
        }))
    }

    fn classify_write_exit<T>(
        &self,
        result: Result<T, RootStoreError>,
        ambiguous: fn(&T) -> bool,
    ) -> Result<T, RootStoreError> {
        // Entry checks cannot close a mid-operation loss. Re-probe ambiguous results AND cleanup IO,
        // but preserve publication faults and genuine non-IO errors. Read-only roots stay live.
        let probe = match &result {
            Ok(value) => ambiguous(value),
            Err(RootStoreError::Io(_)) => true,
            Err(_) => false,
        };
        if probe && !self.available()? {
            self.root_gone()
        } else {
            result
        }
    }
}

fn parent_of(target: &Path) -> Result<&Path, RootStoreError> {
    target
        .parent()
        .ok_or_else(|| RootStoreError::Other("content target has no parent".into()))
}

fn named_prefix(target: &Path) -> Result<OsString, RootStoreError> {
    let leaf = target
        .file_name()
        .ok_or_else(|| RootStoreError::Other("content target has no filename".into()))?;
    let mut prefix = OsString::from(".");
    prefix.push(leaf);
    prefix.push(".");
    Ok(prefix)
}

fn temporary_write<T>(
    target: &Path,
    prefix: &OsStr,
    bytes: &[u8],
    on_io: impl FnOnce(RootStoreError) -> Result<T, RootStoreError>,
    body: impl FnOnce(&Path) -> Result<T, RootStoreError>,
) -> Result<T, RootStoreError> {
    temporary_write_with_close(
        target,
        prefix,
        |file| file.write_all(bytes),
        on_io,
        body,
        close_file,
    )
}

fn temporary_write_with_close<T>(
    target: &Path,
    prefix: &OsStr,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    on_io: impl FnOnce(RootStoreError) -> Result<T, RootStoreError>,
    body: impl FnOnce(&Path) -> Result<T, RootStoreError>,
    close: impl FnOnce(File) -> io::Result<()>,
) -> Result<T, RootStoreError> {
    let mut temp = None;
    let result = (|| {
        let parent = parent_of(target)?;
        // tempfile creates the temp file with mode 0600. Keep raw filename bytes intact.
        let (mut file, tmp) = tempfile::Builder::new()
            .prefix(prefix)
            .suffix(".tmp")
            .tempfile_in(parent)
            .map_err(|error| path_io_error(parent, error))?
            .into_parts();
        let tmp = temp.insert(tmp);
        let written = write(&mut file);
        let closed = close(file);
        written
            .and(closed)
            .map_err(|error| path_io_error(tmp, error))?;
        body(tmp)
    })();
    let result = match result {
        Err(error @ RootStoreError::Io(_)) => on_io(error),
        other => other,
    };
    if let Some(tmp) = temp {
        // A cleanup fault deliberately replaces the body result; the outer classifier must see it.
        // TempPath's Drop is best-effort and never panics if explicit cleanup also fails.
        delete_if_exists(&tmp)?;
    }
    result
}

fn delete_if_exists(path: &Path) -> Result<(), RootStoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(path_io_error(path, error)),
    }
}

#[must_use]
fn same_identity(before: &Metadata, now: &Metadata) -> bool {
    before.dev() == now.dev()
        && before.ino() == now.ino()
        && before.mtime() == now.mtime()
        && before.mtime_nsec() == now.mtime_nsec()
}

#[must_use]
fn cas_ambiguous(result: &CasResult) -> bool {
    match result {
        CasResult::Written { .. } => false,
        // No current bytes could mean a concurrent deletion or an unplugged disk, never assume an edit.
        CasResult::Mismatch { current_bytes, .. } => current_bytes.is_none(),
        CasResult::Deleted | CasResult::Unreadable { .. } => true,
    }
}

#[must_use]
fn create_ambiguous(result: &CreateResult) -> bool {
    match result {
        // A gone root yields neither Rejected (the ancestor walk finds nothing existing) nor Exists
        // (that needs an existing entry), and Created bytes demonstrably landed.
        CreateResult::Created { .. }
        | CreateResult::Exists { .. }
        | CreateResult::Rejected { .. } => false,
        CreateResult::ParentMissing | CreateResult::Unreadable { .. } => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CreateGates, FileAtomics, IgnoreRules, RealFileAtomics, local_content_path_policy,
    };
    use plainbase_domain::content::{ContentPathPolicy, StoreRead};
    use plainbase_domain::principal::grant_for_tests;
    use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
    use plainbase_domain::service::CitationFactory;
    use std::cell::Cell;
    use std::collections::BTreeSet;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn path(value: &str) -> TreePath {
        TreePath::require(value).unwrap()
    }
    fn bytes(name: &str) -> Vec<u8> {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/store-write/bytes.tsv"
        ));
        assert_eq!(corpus.lines().count(), 51);
        let value = corpus
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once('\t').unwrap();
                (key == name).then_some(value)
            })
            .unwrap();
        value
            .replace("\\n", "\n")
            .replace("\\x01", "\x01")
            .into_bytes()
    }
    fn hash(value: &[u8]) -> String {
        value.len().to_string()
    }
    fn sha(value: &[u8]) -> String {
        CitationFactory.content_hash(value)
    }
    fn scanned(root: &Path) -> LocalContentStore {
        let store = LocalContentStore::new(root.to_owned()).unwrap();
        store.scan().unwrap();
        store
    }
    fn seed(root: &Path, name: &str, fixture: &str) {
        let target = root.join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, bytes(fixture)).unwrap();
    }
    fn names(root: &Path) -> BTreeSet<OsString> {
        fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect()
    }
    fn residue(root: &Path) -> usize {
        names(root)
            .iter()
            .filter(|name| {
                let name = name.to_string_lossy();
                name.starts_with(".pbtmp") || name.ends_with(".tmp")
            })
            .count()
    }
    fn configured(
        root: &Path,
        includes: Option<Vec<String>>,
        excludes: Vec<String>,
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
        config.includes = includes;
        config.excludes = excludes;
        let policy =
            local_content_path_policy(&config, root, &IgnoreRules::default(), exclusions).unwrap();
        LocalContentStore::with_options(
            root.to_owned(),
            IgnoreRules::default(),
            exclusions,
            Arc::new(policy),
        )
        .unwrap()
    }
    fn cas_fixture() -> (tempfile::TempDir, LocalContentStore) {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "page.md", "original");
        let store = scanned(root.path());
        (root, store)
    }

    #[test]
    fn an_external_write_between_the_cas_read_and_the_rename_is_caught() {
        let (root, store) = cas_fixture();
        let original = bytes("original");
        let external = bytes("external");
        let injected = Cell::new(false);
        let result = store
            .compare_and_swap_write(
                &path("page.md"),
                &sha(&original),
                &bytes("save"),
                &|value| {
                    if !injected.get() && value == original {
                        injected.set(true);
                        std::thread::sleep(Duration::from_millis(20));
                        fs::write(root.path().join("page.md"), &external).unwrap();
                    }
                    sha(value)
                },
            )
            .unwrap();
        assert!(matches!(result, CasResult::Mismatch { .. }));
        assert_eq!(fs::read(root.path().join("page.md")).unwrap(), external);
    }

    #[test]
    fn a_matching_base_hash_with_no_concurrent_write_completes_the_rename() {
        let (root, store) = cas_fixture();
        let save = bytes("clean");
        assert_eq!(
            store
                .compare_and_swap_write(&path("page.md"), &sha(&bytes("original")), &save, &sha)
                .unwrap(),
            CasResult::Written {
                new_hash: sha(&save)
            }
        );
        assert_eq!(fs::read(root.path().join("page.md")).unwrap(), save);
    }

    #[test]
    fn a_stale_base_hash_is_rejected_as_a_mismatch_with_the_on_disk_state() {
        let (root, store) = cas_fixture();
        assert_eq!(
            store
                .compare_and_swap_write(&path("page.md"), "sha256:stale", &bytes("rejected"), &sha)
                .unwrap(),
            CasResult::Mismatch {
                current_bytes: Some(bytes("original")),
                current_hash: Some(sha(&bytes("original")))
            }
        );
        assert_eq!(
            fs::read(root.path().join("page.md")).unwrap(),
            bytes("original")
        );
    }

    // Restore permissions on unwind as well, so a failed assertion never strands an unreadable tree.
    struct PermissionsGuard(PathBuf);
    impl Drop for PermissionsGuard {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
    }
    fn chmod(root: &Path, mode: u32) -> PermissionsGuard {
        fs::set_permissions(root, fs::Permissions::from_mode(mode)).unwrap();
        PermissionsGuard(root.to_owned())
    }
    fn skip_as_root() -> bool {
        if rustix::process::geteuid().is_root() {
            eprintln!("Skipping permission assertions: uid 0 bypasses mode bits");
            true
        } else {
            false
        }
    }

    #[test]
    fn a_pre_rename_i_o_failure_yields_unreadable_not_an_escaping_exception_and_the_file_is_intact()
    {
        if skip_as_root() {
            return;
        }
        let (root, store) = cas_fixture();
        let _guard = chmod(root.path(), 0o500);
        assert!(matches!(
            store
                .compare_and_swap_write(
                    &path("page.md"),
                    &sha(&bytes("original")),
                    &bytes("blocked_save"),
                    &sha
                )
                .unwrap(),
            CasResult::Unreadable {
                target_mutated: false,
                ..
            }
        ));
        assert_eq!(
            fs::read(root.path().join("page.md")).unwrap(),
            bytes("original")
        );
    }

    // A collaborator seam selects exceptional filesystem branches without relying on the host filesystem.
    type AtomicCall = Box<dyn Fn(&Path, &Path) -> io::Result<()> + Send + Sync>;

    #[derive(Default)]
    struct Atomics {
        link: Option<AtomicCall>,
        movement: Option<AtomicCall>,
        copy: Option<AtomicCall>,
    }
    impl FileAtomics for Atomics {
        fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
            self.link.as_ref().map_or_else(
                || RealFileAtomics.create_link(link, existing),
                |call| call(link, existing),
            )
        }
        fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
            self.movement.as_ref().map_or_else(
                || RealFileAtomics.atomic_move(source, target),
                |call| call(source, target),
            )
        }
        fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
            self.copy.as_ref().map_or_else(
                || RealFileAtomics.copy_replace(source, target),
                |call| call(source, target),
            )
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            RealFileAtomics.fsync(path)
        }
    }
    fn no_links(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no hardlinks"))
    }
    fn no_move(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::CrossesDevices))
    }
    fn linkless() -> Atomics {
        Atomics {
            link: Some(Box::new(no_links)),
            ..Atomics::default()
        }
    }

    #[test]
    fn a_pass_through_file_atomics_behaves_identically_to_the_production_default() {
        let root = tempfile::tempdir().unwrap();
        let store = LocalContentStore::new(root.path().to_owned())
            .unwrap()
            .with_atomics(Arc::new(Atomics::default()));
        assert!(matches!(
            store
                .create_exclusive(&path("page.md"), &bytes("passthrough"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        store.scan().unwrap();
        assert_eq!(
            store.read(&path("page.md")).unwrap(),
            Some(bytes("passthrough"))
        );
    }

    #[test]
    fn asset_write_fails_closed_when_hardlinks_are_unavailable() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("page")).unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(linkless()));
        let result = store
            .write_asset_exclusive(
                &grant_for_tests(),
                &path("page/img.png"),
                &bytes("binary"),
                &hash,
            )
            .unwrap();
        // Every link error except AlreadyExists that carries an OS code or is Unsupported (this fixture's)
        // lands here, so the cause names the error rather than guessing at it.
        assert!(
            matches!(result, CreateResult::Unreadable { cause, .. } if cause == "hard link failed: no hardlinks; asset write fails closed")
        );
        assert!(!root.path().join("page/img.png").exists());
        assert_eq!(residue(&root.path().join("page")), 0);
    }

    #[test]
    fn page_create_falls_back_to_reserve_then_move_and_lands_the_full_bytes() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(linkless()));
        assert!(matches!(
            store
                .create_exclusive(&path("fallback.md"), &bytes("fallback"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(
            fs::read(root.path().join("fallback.md")).unwrap(),
            bytes("fallback")
        );
        assert_eq!(residue(root.path()), 0);
    }

    #[test]
    fn the_fallbacks_0_byte_reservation_is_observable_when_the_content_move_begins() {
        let root = tempfile::tempdir().unwrap();
        let observed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&observed);
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            movement: Some(Box::new(move |source, target| {
                flag.store(target.symlink_metadata()?.len() == 0, Ordering::SeqCst);
                RealFileAtomics.atomic_move(source, target)
            })),
            ..linkless()
        }));
        assert!(matches!(
            store
                .create_exclusive(&path("window.md"), &bytes("window"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert!(observed.load(Ordering::SeqCst));
        assert_eq!(
            fs::read(root.path().join("window.md")).unwrap(),
            bytes("window")
        );
    }

    #[test]
    fn a_move_failure_on_the_fallback_deletes_the_reservation_and_does_not_wedge_the_path() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            movement: Some(Box::new(no_move)),
            copy: Some(Box::new(|_, _| Err(io::Error::other("disk full")))),
            ..linkless()
        }));
        assert!(matches!(
            store
                .create_exclusive(&path("doomed.md"), &bytes("doomed"), &hash)
                .unwrap(),
            CreateResult::Unreadable { .. }
        ));
        assert!(!root.path().join("doomed.md").exists());
        assert!(matches!(
            scanned(root.path())
                .create_exclusive(&path("doomed.md"), &bytes("recovered"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(
            fs::read(root.path().join("doomed.md")).unwrap(),
            bytes("recovered")
        );
        assert_eq!(residue(root.path()), 0);
    }

    #[test]
    fn the_copy_delete_fallback_lands_the_full_bytes_for_write_and_cas() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            movement: Some(Box::new(no_move)),
            ..Atomics::default()
        }));
        store
            .write_mirror(&path("cas.md"), &bytes("original"))
            .unwrap();
        assert_eq!(
            fs::read(root.path().join("cas.md")).unwrap(),
            bytes("original")
        );
        store.scan().unwrap();
        assert!(matches!(
            store
                .compare_and_swap_write(
                    &path("cas.md"),
                    &hash(&bytes("original")),
                    &bytes("swapped"),
                    &hash
                )
                .unwrap(),
            CasResult::Written { .. }
        ));
        assert_eq!(
            fs::read(root.path().join("cas.md")).unwrap(),
            bytes("swapped")
        );
        assert_eq!(residue(root.path()), 0);
    }

    #[test]
    fn a_cas_copy_fallback_failure_reports_unreadable_with_target_mutated_true_and_leaves_the_target_mutated_on_disk()
     {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "mutated.md", "original");
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            movement: Some(Box::new(no_move)),
            copy: Some(Box::new(|_, target| {
                fs::write(target, bytes("partial"))?;
                Err(io::Error::other("copy truncated the target"))
            })),
            ..Atomics::default()
        }));
        assert!(matches!(
            store
                .compare_and_swap_write(
                    &path("mutated.md"),
                    &hash(&bytes("original")),
                    &bytes("intended"),
                    &hash
                )
                .unwrap(),
            CasResult::Unreadable {
                target_mutated: true,
                ..
            }
        ));
        assert_eq!(
            fs::read(root.path().join("mutated.md")).unwrap(),
            bytes("partial")
        );
        assert_ne!(bytes("partial"), bytes("intended"));
    }

    #[test]
    fn a_racing_page_create_preserves_the_winning_file_and_cleans_up_its_temporary_file() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            link: Some(Box::new(|target, _| {
                fs::write(target, bytes("winner"))?;
                Err(io::Error::from(io::ErrorKind::AlreadyExists))
            })),
            ..Atomics::default()
        }));
        assert_eq!(
            store
                .create_exclusive(&path("race.md"), &bytes("loser"), &hash)
                .unwrap(),
            CreateResult::Exists {
                path: path("race.md")
            }
        );
        assert_eq!(
            fs::read(root.path().join("race.md")).unwrap(),
            bytes("winner")
        );
        assert_eq!(residue(root.path()), 0);
    }

    #[test]
    fn a_racing_asset_create_preserves_the_winning_file_and_cleans_up_its_temporary_file() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("page")).unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            link: Some(Box::new(|target, _| {
                fs::write(target, bytes("asset_winner"))?;
                Err(io::Error::from(io::ErrorKind::AlreadyExists))
            })),
            ..Atomics::default()
        }));
        assert_eq!(
            store
                .write_asset_exclusive(
                    &grant_for_tests(),
                    &path("page/image.png"),
                    &bytes("asset_loser"),
                    &hash
                )
                .unwrap(),
            CreateResult::Exists {
                path: path("page/image.png")
            }
        );
        assert_eq!(
            fs::read(root.path().join("page/image.png")).unwrap(),
            bytes("asset_winner")
        );
        assert_eq!(residue(&root.path().join("page")), 0);
    }

    #[test]
    fn an_atomic_cas_move_failure_reports_the_target_as_unmutated_and_cleans_up_its_temporary_file()
    {
        let (root, store) = cas_fixture();
        let store = store.with_atomics(Arc::new(Atomics {
            movement: Some(Box::new(|_, _| {
                Err(io::Error::other("move failed before landing"))
            })),
            ..Atomics::default()
        }));
        assert!(matches!(
            store
                .compare_and_swap_write(
                    &path("page.md"),
                    &hash(&bytes("original")),
                    &bytes("new_bytes"),
                    &hash
                )
                .unwrap(),
            CasResult::Unreadable {
                target_mutated: false,
                ..
            }
        ));
        assert_eq!(
            fs::read(root.path().join("page.md")).unwrap(),
            bytes("original")
        );
        assert_eq!(residue(root.path()), 0);
    }

    #[test]
    fn a_rejected_create_with_missing_parents_leaves_no_directories_behind_the_gates_never_mutate()
    {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path());
        assert!(matches!(
            store
                .create_exclusive(&path("newdir/sub/.secret.md"), &bytes("nope"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert!(!root.path().join("newdir").exists());
    }

    #[test]
    fn a_case_alias_of_an_excluded_existing_parent_is_rejected_before_mutation_on_case_insensitive_filesystems()
     {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("secret")).unwrap();
        if !root.path().join("SECRET").exists() {
            return;
        }
        let store = configured(root.path(), None, vec!["secret/**".into()], &[]);
        store.scan().unwrap();
        assert!(matches!(
            store
                .create_exclusive(&path("SECRET/new/page.md"), &bytes("no"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert!(!root.path().join("secret/new").exists());
    }

    #[test]
    fn a_parent_segment_occupied_by_a_file_reports_occupied_by_file_end_to_end_the_create_refuses_with_nothing_written()
     {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "a", "file_parent");
        assert!(
            CreateGates::new(root.path().to_owned(), IgnoreRules::default(), vec![])
                .resolve_parent(&path("a/page.md"))
                .occupied_by_file
        );
        assert!(matches!(
            scanned(root.path())
                .create_exclusive(&path("a/page.md"), &bytes("body"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert_eq!(
            fs::read(root.path().join("a")).unwrap(),
            bytes("file_parent")
        );
    }

    #[test]
    fn a_bounded_include_rejects_directory_access_beyond_its_root_file_boundary() {
        let root = tempfile::tempdir().unwrap();
        let store = configured(root.path(), Some(vec!["*.md".into()]), vec![], &[]);
        store.scan().unwrap();
        assert!(
            store
                .gates
                .access_rejection_reason(&path("new"), &root.path().join("new"), true)
                .is_some()
        );
        assert!(matches!(
            store
                .create_exclusive(&path("new/sub/page.md"), &bytes("no"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert!(!root.path().join("new").exists());
        assert!(matches!(
            store
                .create_exclusive(&path("README.md"), &bytes("readme"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert!(root.path().join("README.md").exists());
    }

    #[test]
    fn configured_membership_rejects_a_prospective_create_before_making_parents() {
        let root = tempfile::tempdir().unwrap();
        let store = configured(root.path(), Some(vec!["docs/**".into()]), vec![], &[]);
        store.scan().unwrap();
        assert!(matches!(
            store
                .create_exclusive(&path("private/new/page.md"), &bytes("no"), &|_| "hash"
                    .into())
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert!(!root.path().join("private").exists());
    }

    #[test]
    fn asset_writes_reject_configured_excludes_and_paths_outside_includes_without_changing_existing_parents()
     {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "docs/private/keep.txt", "private_marker");
        seed(root.path(), "outside/keep.txt", "outside_marker");
        let store = configured(
            root.path(),
            Some(vec!["docs/**".into()]),
            vec!["docs/private/**".into()],
            &[],
        );
        store.scan().unwrap();
        let before = names(root.path());
        let docs_before = names(&root.path().join("docs"));
        let private_before = names(&root.path().join("docs/private"));
        let outside_before = names(&root.path().join("outside"));
        assert!(matches!(
            store
                .write_asset_exclusive(
                    &grant_for_tests(),
                    &path("docs/private/blocked.bin"),
                    &bytes("blocked"),
                    &hash
                )
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert!(matches!(
            store
                .write_asset_exclusive(
                    &grant_for_tests(),
                    &path("outside/blocked.bin"),
                    &bytes("blocked"),
                    &hash
                )
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert!(!root.path().join("docs/private/blocked.bin").exists());
        assert!(!root.path().join("outside/blocked.bin").exists());
        assert_eq!(names(root.path()), before);
        assert_eq!(names(&root.path().join("docs")), docs_before);
        assert_eq!(names(&root.path().join("docs/private")), private_before);
        assert_eq!(names(&root.path().join("outside")), outside_before);
        assert_eq!(
            fs::read(root.path().join("docs/private/keep.txt")).unwrap(),
            bytes("private_marker")
        );
        assert_eq!(
            fs::read(root.path().join("outside/keep.txt")).unwrap(),
            bytes("outside_marker")
        );
        assert!(matches!(
            store
                .write_asset_exclusive(
                    &grant_for_tests(),
                    &path("docs/allowed.bin"),
                    &bytes("allowed_asset"),
                    &hash
                )
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(
            fs::read(root.path().join("docs/allowed.bin")).unwrap(),
            bytes("allowed_asset")
        );
    }

    #[test]
    fn a_post_scan_in_root_ancestor_symlink_cannot_redirect_reads_stats_or_cas_into_an_excluded_path()
     {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "docs/page.md", "public");
        seed(root.path(), "private/page.md", "private_secret");
        let store = configured(root.path(), Some(vec!["docs/**".into()]), vec![], &[]);
        store.scan().unwrap();
        fs::remove_dir_all(root.path().join("docs")).unwrap();
        symlink(root.path().join("private"), root.path().join("docs")).unwrap();
        let page = path("docs/page.md");
        assert_eq!(store.read(&page).unwrap(), None);
        assert_eq!(store.read_classified(&page).unwrap(), StoreRead::NoBytes);
        assert_eq!(store.stat(&page), None);
        assert_eq!(
            store
                .compare_and_swap_write(&page, &hash(&bytes("public")), &bytes("changed"), &hash)
                .unwrap(),
            CasResult::Deleted
        );
        assert_eq!(
            fs::read(root.path().join("private/page.md")).unwrap(),
            bytes("private_secret")
        );
    }

    #[test]
    fn authoritative_local_roots_reject_unconditional_write_before_mutation() {
        let root = tempfile::tempdir().unwrap();
        let store = LocalContentStore::new(root.path().to_owned()).unwrap();
        let error = store
            .write(&path("a/b/note.md"), &bytes("blocked"))
            .unwrap_err();
        assert!(matches!(error, RootStoreError::Other(_)));
        assert_eq!(
            error.to_string(),
            "unconditional local write of 'a/b/note.md' (7 bytes) is reserved for the object-store mirror"
        );
        assert!(!root.path().join("a").exists());
    }

    #[test]
    fn mirror_write_then_read_round_trips_creating_parent_directories() {
        let root = tempfile::tempdir().unwrap();
        let store = LocalContentStore::new(root.path().to_owned()).unwrap();
        store
            .write_mirror(&path("a/b/note.md"), &bytes("hello"))
            .unwrap();
        store.scan().unwrap();
        assert_eq!(
            store.read(&path("a/b/note.md")).unwrap(),
            Some(bytes("hello"))
        );
    }

    #[test]
    fn mirror_write_refuses_a_symlinked_parent_below_the_root_nothing_is_written_through_the_link()
    {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("real")).unwrap();
        symlink(outside.path(), root.path().join("linked")).unwrap();
        symlink(outside.path(), root.path().join("real/linked")).unwrap();
        let store = LocalContentStore::new(root.path().to_owned()).unwrap();
        let refused: Vec<_> = ["linked/new.md", "real/linked/new.md"]
            .into_iter()
            .map(|key| {
                (
                    key,
                    store.write_mirror(&path(key), &bytes("hello")).is_err(),
                )
            })
            .collect();
        assert_eq!(
            refused,
            [("linked/new.md", true), ("real/linked/new.md", true)]
        );
        assert!(names(outside.path()).is_empty());
    }

    #[test]
    fn writing_via_the_nfc_tree_path_overwrites_the_indexed_nfd_named_file_not_a_new_sibling() {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "re\u{301}union.md", "uppercase_original");
        let store = scanned(root.path());
        store
            .write_mirror(&path("réunion.md"), &bytes("replaced"))
            .unwrap();
        assert_eq!(names(root.path()).len(), 1);
        assert_eq!(
            store.read(&path("réunion.md")).unwrap(),
            Some(bytes("replaced"))
        );
    }

    #[test]
    fn create_exclusive_and_write_asset_exclusive_reject_a_symlinked_ancestor_nothing_is_written_through_the_link()
     {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), root.path().join("escape")).unwrap();
        let store = scanned(root.path());
        assert!(
            matches!(store.create_exclusive(&path("escape/page.md"), &bytes("page_body"), &hash).unwrap(), CreateResult::Rejected { reason } if reason.contains("symlink"))
        );
        assert!(
            matches!(store.write_asset_exclusive(&grant_for_tests(), &path("escape/img.png"), &bytes("binary"), &hash).unwrap(), CreateResult::Rejected { reason } if reason.contains("symlink"))
        );
        assert!(names(outside.path()).is_empty());
    }

    #[test]
    fn create_exclusive_never_exposes_the_target_as_a_0_byte_file_the_no_empty_window_invariant() {
        let root = tempfile::tempdir().unwrap();
        let probe = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        let hardlinks = fs::hard_link(probe.path(), root.path().join(".probe-link")).is_ok();
        if hardlinks {
            fs::remove_file(root.path().join(".probe-link")).unwrap();
        }
        drop(probe);
        let store = scanned(root.path());
        let content = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/store-write/atomic.md"
        ))
        .as_bytes();
        assert_eq!(content.len(), 8203);
        for n in 0..40 {
            let relative = format!("page-{n}.md");
            let target = root.path().join(&relative);
            std::thread::scope(|scope| {
                let poller = scope.spawn(|| {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while Instant::now() < deadline {
                        if let Ok(meta) = target.symlink_metadata() {
                            return meta.is_file() && meta.len() == 0;
                        }
                        std::hint::spin_loop();
                    }
                    panic!("create never published its target");
                });
                let result = store.create_exclusive(&path(&relative), content, &hash);
                let saw_empty = poller.join().unwrap();
                assert!(matches!(result.unwrap(), CreateResult::Created { .. }));
                if hardlinks {
                    assert!(!saw_empty);
                }
            });
            assert_eq!(fs::read(target).unwrap().len(), content.len());
        }
    }

    #[test]
    fn write_asset_exclusive_into_a_symlinked_content_root_succeeds_parent_check_follows_links() {
        let real = tempfile::tempdir().unwrap();
        let links = tempfile::tempdir().unwrap();
        symlink(real.path(), links.path().join("root")).unwrap();
        let store = LocalContentStore::new(links.path().join("root")).unwrap();
        assert!(matches!(
            store
                .write_asset_exclusive(
                    &grant_for_tests(),
                    &path("diagram.png"),
                    &bytes("binary_asset"),
                    &hash
                )
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(
            fs::read(real.path().join("diagram.png")).unwrap(),
            bytes("binary_asset")
        );
    }

    #[test]
    fn write_asset_exclusive_into_a_child_of_a_regular_file_parent_is_parent_missing_not_rejected_nothing_written()
     {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "guides", "not_directory");
        let store = scanned(root.path());
        assert_eq!(
            store
                .write_asset_exclusive(
                    &grant_for_tests(),
                    &path("guides/diagram.png"),
                    &bytes("binary"),
                    &hash
                )
                .unwrap(),
            CreateResult::ParentMissing
        );
        assert_eq!(
            fs::read(root.path().join("guides")).unwrap(),
            bytes("not_directory")
        );
        assert!(!root.path().join("guides/diagram.png").exists());
    }

    #[test]
    fn create_exclusive_rejects_exactly_the_segment_names_scan_skips_folder_yaml_dotfile_ignore_glob()
     {
        let root = tempfile::tempdir().unwrap();
        let store = LocalContentStore::with_options(
            root.path().to_owned(),
            IgnoreRules::new(vec!["drafts".into(), "drafts/**".into()]).unwrap(),
            &[],
            Arc::new(ContentPathPolicy::legacy()),
        )
        .unwrap();
        let segments = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/store-write/skipped.txt"
        ));
        assert_eq!(segments.lines().count(), 3);
        for segment in segments.lines() {
            seed(root.path(), segment, "skip");
            assert!(matches!(
                store
                    .create_exclusive(&path(&format!("{segment}/page.md")), &bytes("skip"), &hash)
                    .unwrap(),
                CreateResult::Rejected { .. }
            ));
        }
        assert!(store.scan().unwrap().files.is_empty());
    }

    #[test]
    fn a_data_dir_that_is_a_strict_ancestor_of_root_does_not_block_creates_effective_exclusion_parity()
     {
        let data = tempfile::tempdir().unwrap();
        fs::create_dir(data.path().join("content")).unwrap();
        seed(data.path(), "plainbase.db", "not_content");
        let store = LocalContentStore::with_options(
            data.path().join("content"),
            IgnoreRules::default(),
            &[data.path().to_owned()],
            Arc::new(ContentPathPolicy::legacy()),
        )
        .unwrap();
        assert!(matches!(
            store
                .create_exclusive(&path("page.md"), &bytes("hi"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
    }

    #[test]
    fn alias_equivalent_and_physical_ancestor_exclusions_remain_no_ops() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        let alias = base.path().join("alias");
        fs::create_dir(&real).unwrap();
        symlink(&real, &alias).unwrap();
        let store = configured(&alias, None, vec![], &[real, base.path().to_owned()]);
        assert!(store.policy.allows_file(&path("page.md")));
        assert!(matches!(
            store
                .create_exclusive(&path("page.md"), &bytes("allowed"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(
            store
                .scan()
                .unwrap()
                .files
                .iter()
                .map(|file| file.path.value())
                .collect::<Vec<_>>(),
            vec!["page.md"]
        );
    }

    #[test]
    fn a_data_dir_strictly_inside_root_still_rejects_a_create_targeting_under_it_no_over_correction()
     {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        fs::create_dir(&data).unwrap();
        let store = LocalContentStore::with_options(
            root.path().to_owned(),
            IgnoreRules::default(),
            &[data],
            Arc::new(ContentPathPolicy::legacy()),
        )
        .unwrap();
        assert!(matches!(
            store
                .create_exclusive(&path("data/page.md"), &bytes("hi"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert!(matches!(
            store
                .create_exclusive(&path("ok.md"), &bytes("ok"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
    }

    #[test]
    fn physical_data_dir_is_excluded_through_a_symlinked_content_root() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        let alias = base.path().join("alias");
        fs::create_dir(&real).unwrap();
        symlink(&real, &alias).unwrap();
        seed(&real, "state/plainbase.db", "database");
        seed(&real, "page.md", "allowed");
        let store = configured(&alias, None, vec![], &[real.join("state")]);
        let hidden = path("state/plainbase.db");
        assert_eq!(
            store
                .scan()
                .unwrap()
                .files
                .iter()
                .map(|file| file.path.value())
                .collect::<Vec<_>>(),
            vec!["page.md"]
        );
        assert_eq!(store.read(&hidden).unwrap(), None);
        assert_eq!(store.stat(&hidden), None);
        assert!(matches!(
            store
                .create_exclusive(&path("state/new.md"), &bytes("blocked"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert_eq!(
            store
                .compare_and_swap_write(
                    &hidden,
                    &hash(&bytes("database")),
                    &bytes("changed"),
                    &hash
                )
                .unwrap(),
            CasResult::Deleted
        );
        assert_eq!(
            fs::read(real.join("state/plainbase.db")).unwrap(),
            bytes("database")
        );
        assert_eq!(
            store.read(&path("page.md")).unwrap(),
            Some(bytes("allowed"))
        );
    }

    #[test]
    fn in_root_ancestor_symlink_cannot_redirect_indexed_reads_stats_or_cas() {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "docs/page.md", "public");
        seed(root.path(), "private/page.md", "private");
        let store = configured(root.path(), Some(vec!["docs/**".into()]), vec![], &[]);
        store.scan().unwrap();
        fs::remove_dir_all(root.path().join("docs")).unwrap();
        symlink(root.path().join("private"), root.path().join("docs")).unwrap();
        let page = path("docs/page.md");
        assert_eq!(store.read(&page).unwrap(), None);
        assert_eq!(store.read_classified(&page).unwrap(), StoreRead::NoBytes);
        assert_eq!(store.stat(&page), None);
        assert_eq!(
            store
                .compare_and_swap_write(&page, &hash(&bytes("public")), &bytes("changed"), &hash)
                .unwrap(),
            CasResult::Deleted
        );
        assert_eq!(
            fs::read(root.path().join("private/page.md")).unwrap(),
            bytes("private")
        );
    }

    #[test]
    fn a_data_dir_spelled_through_a_root_alias_is_excluded_from_a_physical_root() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        fs::create_dir(&real).unwrap();
        let alias = base.path().join("alias");
        symlink(&real, &alias).unwrap();
        seed(&real, "state/plainbase.db", "database");
        seed(&real, "page.md", "allowed_no_newline");
        let store = configured(&real, None, vec![], &[alias.join("state")]);
        assert!(!store.policy.allows_file(&path("state/plainbase.db")));
        assert_eq!(
            store
                .scan()
                .unwrap()
                .files
                .iter()
                .map(|file| file.path.value())
                .collect::<Vec<_>>(),
            vec!["page.md"]
        );
        assert_eq!(store.read(&path("state/plainbase.db")).unwrap(), None);
        assert!(matches!(
            store
                .create_exclusive(&path("state/new.md"), &bytes("blocked"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert_eq!(
            fs::read(real.join("state/plainbase.db")).unwrap(),
            bytes("database")
        );
        assert!(!real.join("state/new.md").exists());
    }

    #[test]
    fn a_prospective_data_dir_through_an_alias_is_excluded_before_it_exists() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        fs::create_dir(&real).unwrap();
        let alias = base.path().join("alias");
        symlink(&real, &alias).unwrap();
        let store = configured(&real, None, vec![], &[alias.join("future-state")]);
        assert!(!store.policy.may_traverse(Some(&path("future-state"))));
        assert!(!store.policy.allows_file(&path("future-state/plainbase.db")));
        seed(&real, "future-state/plainbase.db", "future_database");
        seed(&real, "page.md", "allowed_no_newline");
        assert_eq!(
            store
                .scan()
                .unwrap()
                .files
                .iter()
                .map(|file| file.path.value())
                .collect::<Vec<_>>(),
            vec!["page.md"]
        );
        assert_eq!(
            store.read(&path("future-state/plainbase.db")).unwrap(),
            None
        );
        assert!(matches!(
            store
                .create_exclusive(&path("future-state/new.md"), &bytes("blocked"), &hash)
                .unwrap(),
            CreateResult::Rejected { .. }
        ));
        assert_eq!(
            fs::read(real.join("future-state/plainbase.db")).unwrap(),
            bytes("future_database")
        );
        assert!(!real.join("future-state/new.md").exists());
    }

    fn loss_hash(value: &[u8]) -> String {
        format!("sha256:{:0>64}", value.len())
    }
    fn loss_store(root: &Path, marks: &Arc<Mutex<Vec<RootName>>>) -> LocalContentStore {
        let marks = Arc::clone(marks);
        LocalContentStore::new(root.to_owned())
            .unwrap()
            .with_root_name(RootName::require("extra").unwrap())
            .with_on_root_unavailable(move || {
                marks
                    .lock()
                    .unwrap()
                    .push(RootName::require("extra").unwrap());
                Ok(())
            })
    }
    fn loss_fixture() -> (
        tempfile::TempDir,
        LocalContentStore,
        Arc<Mutex<Vec<RootName>>>,
    ) {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "page.md", "page");
        let marks = Arc::new(Mutex::new(Vec::new()));
        let store = loss_store(root.path(), &marks);
        store.scan().unwrap();
        (root, store, marks)
    }
    fn probe_once(store: LocalContentStore, root: &Path) -> LocalContentStore {
        let real = LocalContentStore::new(root.to_owned()).unwrap();
        let first = AtomicBool::new(true);
        store.with_probe_root(move |_| {
            if first.swap(false, Ordering::SeqCst) {
                Ok(true)
            } else {
                real.available()
            }
        })
    }
    fn assert_loss<T: std::fmt::Debug>(
        result: Result<T, RootStoreError>,
        marks: &Mutex<Vec<RootName>>,
    ) {
        assert!(
            matches!(result.unwrap_err(), RootStoreError::Unavailable(RootUnavailable { root, reason: UnavailableCause::Vanished }) if root == RootName::require("extra").unwrap())
        );
        assert!(!marks.lock().unwrap().is_empty());
    }

    #[test]
    fn cas_deleted_on_a_gone_root_is_root_unavailable_never_409_page_deleted() {
        let (root, store, marks) = loss_fixture();
        let store = probe_once(store, root.path());
        fs::remove_dir_all(root.path()).unwrap();
        assert_loss(
            store.compare_and_swap_write(&path("page.md"), "sha256:x", &bytes("new"), &loss_hash),
            &marks,
        );
    }

    #[test]
    fn cas_unreadable_on_a_gone_root_is_root_unavailable_never_503_content_unreadable() {
        if skip_as_root() {
            return;
        }
        let (root, store, marks) = loss_fixture();
        let store = probe_once(store, root.path());
        let _guard = chmod(root.path(), 0o100);
        assert_loss(
            store.compare_and_swap_write(
                &path("page.md"),
                &loss_hash(&bytes("page")),
                &bytes("new"),
                &loss_hash,
            ),
            &marks,
        );
    }

    #[test]
    fn a_cleanup_throw_on_a_gone_root_is_classified_the_classifier_sits_at_the_frames_exit_not_at_its_outcomes()
     {
        if skip_as_root() {
            return;
        }
        let (root, store, marks) = loss_fixture();
        let root_path = root.path().to_owned();
        let _guard = PermissionsGuard(root_path.clone());
        let store = probe_once(store, root.path()).with_atomics(Arc::new(Atomics {
            movement: Some(Box::new(move |_, _| {
                fs::set_permissions(&root_path, fs::Permissions::from_mode(0o100))?;
                Err(io::Error::other("simulated move failure"))
            })),
            ..Atomics::default()
        }));
        assert_loss(
            store.compare_and_swap_write(
                &path("page.md"),
                &loss_hash(&bytes("page")),
                &bytes("new"),
                &loss_hash,
            ),
            &marks,
        );
    }

    #[test]
    fn a_cleanup_throw_on_a_live_root_still_escapes_as_todays_raw_fault_and_that_is_deliberate() {
        if skip_as_root() {
            return;
        }
        let (root, store, marks) = loss_fixture();
        let root_path = root.path().to_owned();
        let _guard = PermissionsGuard(root_path.clone());
        let store = store.with_atomics(Arc::new(Atomics {
            movement: Some(Box::new(move |_, _| {
                fs::set_permissions(&root_path, fs::Permissions::from_mode(0o500))?;
                Err(io::Error::other("simulated move failure"))
            })),
            ..Atomics::default()
        }));
        let error = store
            .compare_and_swap_write(
                &path("page.md"),
                &loss_hash(&bytes("page")),
                &bytes("new"),
                &loss_hash,
            )
            .unwrap_err();
        assert!(
            matches!(&error, RootStoreError::Io(error) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        assert!(error.to_string().contains(".page.md."));
        assert!(marks.lock().unwrap().is_empty());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn creates_reuse_undecodable_raw_parents_before_and_after_scan_without_a_replacement_twin() {
        use std::os::unix::ffi::OsStringExt;
        let corpus = include_str!("../../tests/fixtures/store-read/undecodable.hex");
        assert_eq!(corpus.lines().count(), 1);
        let raw = u8::from_str_radix(corpus.trim(), 16).unwrap();
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join(std::ffi::OsString::from_vec(vec![raw]));
        fs::create_dir(&parent).unwrap();
        let store = LocalContentStore::new(root.path().to_owned()).unwrap();
        let operations: Vec<_> = include_str!("../../tests/fixtures/store-write/raw-parent.tsv")
            .lines()
            .collect();
        assert_eq!(operations.len(), 2);
        for name in operations {
            let leaf = format!("{name}.md");
            assert!(matches!(
                store
                    .create_exclusive(&path(&format!("�/{leaf}")), &bytes("x"), &loss_hash)
                    .unwrap(),
                CreateResult::Created { .. }
            ));
            assert_eq!(fs::read(parent.join(&leaf)).unwrap(), bytes("x"));
            assert!(!root.path().join("�").exists());
            let scan = store.scan().unwrap();
            assert!(scan.complete);
            assert_eq!(scan.folders.len(), 1);
        }
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        assert_eq!(fs::read_dir(parent).unwrap().count(), 2);
    }

    #[test]
    fn create_through_a_dangling_root_symlink_is_root_unavailable_even_after_a_live_preflight() {
        let rows: Vec<_> = include_str!("../../tests/fixtures/store-write/dangling-root.tsv")
            .lines()
            .collect();
        assert_eq!(rows.len(), 2);
        for case in rows {
            let base = tempfile::tempdir().unwrap();
            let real = base.path().join("real");
            let alias = base.path().join("alias");
            fs::create_dir(&real).unwrap();
            symlink(&real, &alias).unwrap();
            let marks = Arc::new(Mutex::new(Vec::new()));
            let store = loss_store(&alias, &marks);
            let store = if case == "exit-reprobe" {
                probe_once(store, &alias)
            } else {
                store
            };
            fs::remove_dir(&real).unwrap();
            assert_loss(
                store.create_exclusive(&path("fresh.md"), &bytes("x"), &loss_hash),
                &marks,
            );
            assert!(alias.is_symlink());
            assert!(!real.exists());
        }
    }

    #[test]
    fn create_exclusive_into_a_gone_root_is_root_unavailable_and_the_root_is_not_recreated() {
        let (root, store, marks) = loss_fixture();
        let store = probe_once(store, root.path());
        fs::remove_dir_all(root.path()).unwrap();
        assert_loss(
            store.create_exclusive(&path("fresh.md"), &bytes("x"), &loss_hash),
            &marks,
        );
        assert!(!root.path().exists());
    }

    #[test]
    fn write_asset_exclusive_into_a_gone_root_is_root_unavailable_never_404_page_missing() {
        let (root, store, marks) = loss_fixture();
        let store = probe_once(store, root.path());
        fs::remove_dir_all(root.path()).unwrap();
        assert_loss(
            store.write_asset_exclusive(
                &grant_for_tests(),
                &path("asset.png"),
                &bytes("one"),
                &loss_hash,
            ),
            &marks,
        );
    }

    #[test]
    fn a_write_into_an_unmounted_root_is_refused_the_page_is_never_written_to_the_mount_point_underneath()
     {
        let (root, store, marks) = loss_fixture();
        let volume = tempfile::tempdir().unwrap();
        fs::rename(root.path(), volume.path().join("volume")).unwrap();
        fs::create_dir(root.path()).unwrap();
        assert_loss(
            store.create_exclusive(&path("fresh.md"), &bytes("x"), &loss_hash),
            &marks,
        );
        assert!(!root.path().join("fresh.md").exists());
    }

    #[test]
    fn a_read_only_root_is_not_root_loss_reads_still_serve_and_a_write_is_content_unreadable_never_marked()
     {
        if skip_as_root() {
            return;
        }
        let (root, store, marks) = loss_fixture();
        let _guard = chmod(root.path(), 0o500);
        assert!(matches!(
            store.read_classified(&path("page.md")).unwrap(),
            StoreRead::Bytes(_)
        ));
        let result = store
            .create_exclusive(&path("fresh.md"), &bytes("x"), &loss_hash)
            .unwrap();
        assert!(
            matches!(result, CreateResult::Unreadable { target_mutated: false, cause } if cause == root.path().display().to_string())
        );
        assert!(marks.lock().unwrap().is_empty());
    }

    #[test]
    fn a_healthy_write_is_untouched_by_the_classifier_the_ordinary_path_passes_through_byte_unchanged()
     {
        let (root, store, marks) = loss_fixture();
        assert!(matches!(
            store
                .create_exclusive(&path("fresh.md"), &bytes("x"), &loss_hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert!(marks.lock().unwrap().is_empty());
        let real = scanned(root.path());
        assert!(matches!(
            real.compare_and_swap_write(
                &path("page.md"),
                &loss_hash(&bytes("page")),
                &bytes("new"),
                &loss_hash
            )
            .unwrap(),
            CasResult::Written { .. }
        ));
        assert_eq!(fs::read(root.path().join("page.md")).unwrap(), bytes("new"));
    }

    #[test]
    fn creating_an_existing_target_preserves_its_bytes() {
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), "page.md", "winner");
        let store = scanned(root.path());
        assert_eq!(
            store
                .create_exclusive(&path("page.md"), &bytes("loser"), &hash)
                .unwrap(),
            CreateResult::Exists {
                path: path("page.md")
            }
        );
        assert_eq!(
            fs::read(root.path().join("page.md")).unwrap(),
            bytes("winner")
        );
        assert_eq!(residue(root.path()), 0);
    }

    #[test]
    fn the_fallback_reservation_refuses_a_concurrently_created_target() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            link: Some(Box::new(|target, _| {
                fs::write(target, bytes("winner"))?;
                no_links(target, target)
            })),
            ..Atomics::default()
        }));
        assert_eq!(
            store
                .create_exclusive(&path("page.md"), &bytes("loser"), &hash)
                .unwrap(),
            CreateResult::Exists {
                path: path("page.md")
            }
        );
        assert_eq!(
            fs::read(root.path().join("page.md")).unwrap(),
            bytes("winner")
        );
        assert_eq!(residue(root.path()), 0);
    }

    #[test]
    fn fresh_decomposed_parents_are_reused_and_equivalent_leaves_are_not_clobbered() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path());
        fs::create_dir(root.path().join("cafe\u{301}")).unwrap();
        assert!(matches!(
            store
                .create_exclusive(&path("café/new/page.md"), &bytes("hello"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(names(root.path()).len(), 1);
        assert_eq!(
            fs::read(root.path().join("cafe\u{301}/new/page.md")).unwrap(),
            bytes("hello")
        );
        store.scan().unwrap();
        seed(root.path(), "cafe\u{301}/re\u{301}union.md", "winner");
        assert_eq!(
            store
                .create_exclusive(&path("café/réunion.md"), &bytes("loser"), &hash)
                .unwrap(),
            CreateResult::Exists {
                path: path("café/réunion.md")
            }
        );
        assert_eq!(
            store
                .write_asset_exclusive(
                    &grant_for_tests(),
                    &path("café/réunion.md"),
                    &bytes("loser"),
                    &hash
                )
                .unwrap(),
            CreateResult::Exists {
                path: path("café/réunion.md")
            }
        );
        assert_eq!(
            fs::read(root.path().join("cafe\u{301}/re\u{301}union.md")).unwrap(),
            bytes("winner")
        );
    }

    #[test]
    fn created_files_are_private_and_long_asset_names_do_not_expand_the_temp_prefix() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path());
        let leaf = format!("{}.png", "a".repeat(251));
        assert!(matches!(
            store
                .write_asset_exclusive(&grant_for_tests(), &path(&leaf), &bytes("binary"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(
            fs::metadata(root.path().join(leaf)).unwrap().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn unavailable_publication_failure_is_preserved_and_success_does_not_reprobe() {
        let root = tempfile::tempdir().unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let probe_calls = Arc::clone(&calls);
        let store = scanned(root.path()).with_probe_root(move |_| {
            probe_calls.fetch_add(1, Ordering::SeqCst);
            Ok(true)
        });
        assert!(matches!(
            store
                .create_exclusive(&path("page.md"), &bytes("hello"), &hash)
                .unwrap(),
            CreateResult::Created { .. }
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let store = store
            .with_probe_root(|_| Ok(false))
            .with_on_root_unavailable(|| Err(RootStoreError::Other("publication failed".into())));
        assert!(
            matches!(store.create_exclusive(&path("fresh.md"), &bytes("x"), &hash).unwrap_err(), RootStoreError::Other(error) if error.to_string() == "publication failed")
        );
        assert!(!root.path().join("fresh.md").exists());
    }

    #[test]
    fn generic_link_io_does_not_select_the_filesystem_fallback() {
        let root = tempfile::tempdir().unwrap();
        let store = scanned(root.path()).with_atomics(Arc::new(Atomics {
            link: Some(Box::new(|_, _| {
                Err(io::Error::other("link transport failed"))
            })),
            ..Atomics::default()
        }));
        let page = store
            .create_exclusive(&path("page.md"), &bytes("hello"), &hash)
            .unwrap();
        assert!(
            matches!(page, CreateResult::Unreadable { cause, target_mutated: false } if cause.contains("link transport failed"))
        );
        let asset = store
            .write_asset_exclusive(
                &grant_for_tests(),
                &path("image.png"),
                &bytes("binary"),
                &hash,
            )
            .unwrap();
        assert!(
            matches!(asset, CreateResult::Unreadable { cause, target_mutated: false } if cause.contains("link transport failed"))
        );
        assert!(names(root.path()).is_empty());
    }

    #[test]
    fn temporary_close_failure_preserves_the_target_and_removes_the_temp() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("page.md");
        fs::write(&target, b"original").unwrap();

        let result = temporary_write_with_close(
            &target,
            OsStr::new(".page.md."),
            |file| file.write_all(b"replacement"),
            Err,
            |tmp| fs::rename(tmp, &target).map_err(|error| path_io_error(&target, error)),
            |file| {
                close_file(file)?;
                Err(io::Error::from_raw_os_error(libc::EIO))
            },
        );

        let reason = io::Error::from_raw_os_error(libc::EIO).to_string();
        assert!(
            matches!(&result, Err(RootStoreError::Io(error)) if error.to_string().contains(&reason)),
            "expected the close error, got {result:?}"
        );
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert_eq!(
            names(root.path()),
            BTreeSet::from([OsString::from("page.md")])
        );
    }

    #[test]
    fn reservation_close_failure_leaves_only_the_empty_reservation() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("reserved.md");
        let store = scanned(root.path());

        let result = store
            .reserve_then_move_with_close(
                &path("reserved.md"),
                &target,
                b"content",
                &hash,
                |file| {
                    close_file(file)?;
                    Err(io::Error::from_raw_os_error(libc::EIO))
                },
            )
            .unwrap();

        let cause = format!(
            "{}: {}",
            target.display(),
            io::Error::from_raw_os_error(libc::EIO)
        );
        assert_eq!(result, CreateResult::unreadable(cause));
        assert!(fs::read(&target).unwrap().is_empty());
        assert_eq!(
            names(root.path()),
            BTreeSet::from([OsString::from("reserved.md")])
        );
    }

    #[test]
    fn temporary_write_error_wins_over_close_error() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("page.md");
        fs::write(&target, b"original").unwrap();

        let result = temporary_write_with_close(
            &target,
            OsStr::new(".page.md."),
            |_| Err(io::Error::from_raw_os_error(libc::ENOSPC)),
            Err,
            |tmp| fs::rename(tmp, &target).map_err(|error| path_io_error(&target, error)),
            |file| {
                close_file(file)?;
                Err(io::Error::from_raw_os_error(libc::EIO))
            },
        );

        let reason = io::Error::from_raw_os_error(libc::ENOSPC).to_string();
        assert!(
            matches!(&result, Err(RootStoreError::Io(error)) if error.to_string().contains(&reason)),
            "expected the write error {reason}, got {result:?}"
        );
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert_eq!(
            names(root.path()),
            BTreeSet::from([OsString::from("page.md")])
        );
    }
}
