//! Applies content changes to the local mirror and cleans up obsolete paths.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use indexmap::{IndexMap, IndexSet, map::Entry as MapEntry};
use plainbase_domain::compat;
use plainbase_domain::content::{Nfc, RawByteOrder, ScanResult, TreePath};
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{BindingEpoch, BindingRef, RootBinding, RowsAtStart};
use plainbase_domain::service::RootStoreError;
use plainbase_fs::{
    FOLDER_META_NAME, FileAtomics, GlobPathError, IgnoreRules, LocalContentStore, close_file,
};
use tokio_util::sync::CancellationToken;

use crate::{
    BUNDLE_TRANSFER_TIMEOUT_MILLIS, ClientError, Listing, MirrorKeyFunnel, ObjectIo,
    ObjectStoreClient, ObjectStoreException, PutCondition, S3WireKey,
};

// This subtree belongs to the application and is excluded from the content mirror.
const APP_OWNED_PREFIX: &str = ".plainbase/";

/// Failures applying raw bucket bytes, distinguished for the caller's retry and reporting.
#[derive(Debug, thiserror::Error)]
pub enum MirrorWriteError {
    /// Filesystem failure while preparing, publishing or cleaning up the temporary file.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A raw name that the host cannot interpret as a path.
    #[error(transparent)]
    InvalidPath(#[from] GlobPathError),
    /// A refused destination or a failed sweep of stale siblings after publication.
    #[error(transparent)]
    ObjectStore(#[from] ObjectStoreException),
}

/// Local file operations for the derived object mirror.
pub struct ObjectMirrorFiles<'a> {
    root: &'a Path,
    mirror: &'a LocalContentStore,
    ignore_rules: &'a IgnoreRules,
    atomics: &'a dyn FileAtomics,
}

impl fmt::Debug for ObjectMirrorFiles<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectMirrorFiles")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl<'a> ObjectMirrorFiles<'a> {
    /// Borrows the mirror and the rules and primitives used for apply.
    /// Pass the mirror root through [`plainbase_fs::absolute_normalized`] before constructing this.
    pub fn new(
        root: &'a Path,
        mirror: &'a LocalContentStore,
        ignore_rules: &'a IgnoreRules,
        atomics: &'a dyn FileAtomics,
    ) -> Self {
        Self {
            root,
            mirror,
            ignore_rules,
            atomics,
        }
    }

    /// Checks whether a bucket key can participate in the mirror and reports skips.
    #[must_use = "eligibility must be checked before applying a mirror key"]
    pub fn eligible_tree_path(
        &self,
        raw_relative: &str,
    ) -> Result<Option<TreePath>, GlobPathError> {
        // Keep the decision in the shared funnel. It rejects escapes before admitting a write target.
        let path = MirrorKeyFunnel::eligible(raw_relative, self.root, self.ignore_rules)?;
        if path.is_none() {
            if MirrorKeyFunnel::escapes_root(raw_relative, self.root)? {
                tracing::warn!(
                    "skipping bucket key that could escape the mirror root: '{raw_relative}'"
                );
            } else if raw_relative.starts_with(APP_OWNED_PREFIX) {
                tracing::debug!("skipping app-owned bucket key: '{raw_relative}'");
            } else {
                tracing::warn!(
                    "skipping ineligible bucket key (ignored or unparseable): '{raw_relative}'"
                );
            }
        }
        Ok(path)
    }

    /// Applies bucket bytes at the literal raw name so hydration and polling preserve its spelling.
    /// The local content store owns NFC normalization, collision resolution and raw-name retention.
    /// Pass the raw spelling of a key accepted by [`Self::eligible_tree_path`].
    pub fn write_raw(
        &self,
        raw_relative: &str,
        bytes: &[u8],
        full_nfc_sweep: bool,
    ) -> Result<(), MirrorWriteError> {
        let sweep = if full_nfc_sweep {
            remove_stale_nfc_siblings
        } else {
            remove_stale_nfc_siblings_targeted
        };
        self.write_raw_with_sweep(raw_relative, bytes, sweep)
    }

    fn write_raw_with_sweep(
        &self,
        raw_relative: &str,
        bytes: &[u8],
        sweep: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), MirrorWriteError> {
        self.write_raw_with_sweep_and_close(raw_relative, bytes, sweep, close_file)
    }

    fn write_raw_with_sweep_and_close(
        &self,
        raw_relative: &str,
        bytes: &[u8],
        sweep: impl FnOnce(&Path) -> io::Result<()>,
        mut close: impl FnMut(File) -> io::Result<()>,
    ) -> Result<(), MirrorWriteError> {
        if MirrorKeyFunnel::escapes_root(raw_relative, self.root)? {
            tracing::warn!(
                "refusing mirror write of a key that escapes the mirror root: '{raw_relative}'"
            );
            return Err(ObjectStoreException::new(format!(
                "mirror key '{raw_relative}' resolves outside the mirror root"
            ))
            .into());
        }
        // The lexical check above cannot see a linked directory, which would carry the write
        // outside the mirror. Missing components are fine: create_dir_all makes real ones.
        if self.has_linked_parent(raw_relative) {
            tracing::warn!(
                "refusing mirror write of a key under a symlinked directory: '{raw_relative}'"
            );
            return Err(ObjectStoreException::new(format!(
                "mirror key '{raw_relative}' resolves through a symlinked directory"
            ))
            .into());
        }
        let target = self.root.join(raw_relative);
        let parent = target.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "mirror target has no parent directory",
            )
        })?;
        fs::create_dir_all(parent).map_err(|error| path_io(parent, None, error))?;
        // Owner-only, dot-prefixed sibling: a crash leftover must stay invisible to scans.
        let (created, mut tmp) = tempfile::Builder::new()
            .prefix(".pbtmp")
            .suffix(".tmp")
            .tempfile_in(parent)?
            .into_parts();
        let result = (|| {
            close(created)?;
            let mut file = File::create(&tmp).map_err(|error| path_io(&tmp, None, error))?;
            let written = file
                .write_all(bytes)
                .map_err(|error| path_io(&tmp, None, error));
            let closed = close(file);
            written.and(closed)?;
            match self.atomics.atomic_move(&tmp, &target) {
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    tracing::warn!("atomic rename unsupported for '{raw_relative}'; falling back to copy+delete (non-atomic)");
                    self.atomics.copy_replace(&tmp, &target)
                }
                result => result,
            }
            .map_err(|error| path_io(&tmp, Some(&target), error))?;

            // Always sweep so a retry cannot confirm a generation while a stale NFC-equivalent
            // sibling can still win collision resolution in the local content store.
            // Only a typed sweep IO error rolls back published bytes. A panic still cleans the temp.
            if let Err(failure) = sweep(&target) {
                if let Err(rollback_failure) = delete_if_exists(&target) {
                    tracing::warn!(
                        "rollback delete of '{raw_relative}' after a failed NFC sweep ALSO failed ({rollback_failure}); the next apply always re-sweeps"
                    );
                }
                return Err(ObjectStoreException::with_source(
                    format!("mirror NFC-sibling sweep failed for '{raw_relative}': {failure}"),
                    failure,
                )
                .into());
            }
            Ok(())
        })();
        // A normal cleanup failure supersedes the write result. During unwind TempPath cleans up.
        let cleanup = delete_if_exists(&tmp);
        tmp.disable_cleanup(true);
        cleanup?;
        result
    }

    /// Checks for a regular file at the raw location, reached without following any link.
    /// Directories and symlinks do not hold mirror bytes, and the scan never serves a file
    /// behind a linked parent, so counting one as held would let a scan claim completeness.
    /// Pass the raw spelling of a key accepted by [`Self::eligible_tree_path`].
    #[must_use = "raw mirror presence must be checked before trusting the recorded bytes"]
    pub fn holds_raw(&self, raw_relative: &str) -> Result<bool, GlobPathError> {
        if raw_relative.contains('\0') {
            return Err(GlobPathError::Nul {
                path: raw_relative.to_owned(),
            });
        }
        Ok(self.holds_unlinked_raw(raw_relative))
    }

    /// Checks for a regular file at the raw location with no link below the mirror root.
    /// Reading through a linked parent could reach a file outside the mirror.
    #[must_use = "a missing or linked file must not be read as mirror content"]
    pub fn holds_unlinked_raw(&self, raw_relative: &str) -> bool {
        let mut target = self.root.to_path_buf();
        let mut regular = false;
        for segment in raw_relative.split('/') {
            target.push(segment);
            match target.symlink_metadata() {
                Ok(metadata) if !metadata.file_type().is_symlink() => regular = metadata.is_file(),
                _ => return false,
            }
        }
        regular
    }

    fn has_linked_parent(&self, raw_relative: &str) -> bool {
        let Some((parents, _)) = raw_relative.rsplit_once('/') else {
            return false;
        };
        let mut dir = self.root.to_path_buf();
        parents.split('/').any(|segment| {
            dir.push(segment);
            dir.symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
        })
    }

    /// Enumerates held bucket-managed files, including metadata sidecars, in scan order.
    /// Strict callers need both the scan and sidecar discovery to be complete.
    pub fn paths(
        &self,
        scanned: ScanResult,
        require_complete: bool,
    ) -> Result<IndexSet<TreePath>, RootStoreError> {
        if require_complete && !scanned.complete {
            return Err(RootStoreError::IncompleteScan);
        }
        // Delete callers visit this set in order. Keep first occurrence, with files before sidecars.
        let mut paths: IndexSet<_> = scanned.files.into_iter().map(|file| file.path).collect();
        let folders =
            std::iter::once(None).chain(scanned.folders.iter().map(|folder| Some(&folder.path)));
        for folder in folders {
            let dir = if let Some(folder) = folder {
                let dir = self
                    .root
                    .join(self.mirror.resolve_repo_relative_path(folder));
                if !self.mirror.allows_folder_metadata(folder, &dir) {
                    continue;
                }
                dir
            } else {
                // The root has no folder TreePath. Apply the same key policy as hydration.
                if MirrorKeyFunnel::eligible(FOLDER_META_NAME, self.root, self.ignore_rules)
                    .map_err(|error| RootStoreError::Other(Box::new(error)))?
                    .is_none()
                {
                    continue;
                }
                self.root.to_path_buf()
            };
            match has_folder_sidecar(&dir) {
                Ok(true) => {
                    let sidecar = TreePath::child_of(folder, FOLDER_META_NAME)
                        .map_err(|error| RootStoreError::Other(Box::new(error)))?;
                    paths.insert(sidecar);
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(directory = %dir.display(), %error, "could not inspect folder sidecar");
                    if require_complete {
                        return Err(RootStoreError::IncompleteScan);
                    }
                }
            }
        }
        Ok(paths)
    }

    /// The first link directly inside the mirror root or a folder `scanned` entered. That walk
    /// skips every such link, and any of them could hide content from it.
    pub fn first_skipped_link(&self, scanned: &ScanResult) -> io::Result<Option<String>> {
        let folders = scanned
            .folders
            .iter()
            .map(|folder| self.mirror.resolve_repo_relative_path(&folder.path));
        for relative in std::iter::once(String::new()).chain(folders) {
            for entry in fs::read_dir(self.root.join(&relative))? {
                let entry = entry?;
                if entry.file_type()?.is_symlink() {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    return Ok(Some(if relative.is_empty() {
                        name.into_owned()
                    } else {
                        format!("{relative}/{name}")
                    }));
                }
            }
        }
        Ok(None)
    }

    /// Deletes the retained raw file and its empty parents, refusing a key under a linked directory.
    /// False means the caller must keep state.
    #[must_use = "the mirror can still serve the file when deletion fails"]
    pub fn delete(&self, path: &TreePath) -> bool {
        // One resolution feeds both the link check and the unlink, so they see the same components.
        let raw_relative = self.mirror.resolve_repo_relative_path(path);
        if self.has_linked_parent(&raw_relative) {
            tracing::warn!(
                "refusing mirror delete of a key under a symlinked directory: '{raw_relative}'"
            );
            return false;
        }
        let target = self.root.join(&raw_relative);
        tracing::info!("deleting mirror file absent from the bucket: {path}");
        if let Err(failure) = delete_if_exists(&target) {
            tracing::warn!("mirror delete of '{path}' failed ({failure}); keeping state");
            return false;
        }
        self.drop_empty_parents(target.parent());
        true
    }

    fn drop_empty_parents(&self, start: Option<&Path>) {
        let Some(dir) = start.and_then(|path| plainbase_fs::absolute_normalized(path).ok()) else {
            return;
        };
        for dir in dir.ancestors() {
            // The delete guard refuses linked parents, so a link reaches this loop only if swapped in
            // after that check; it is then removed itself when it points to an empty directory.
            // Parent pruning is best effort and stops before the mirror root.
            if dir == self.root
                || !dir.starts_with(self.root)
                || !dir.is_dir()
                || !fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
                || delete_entry(dir).is_err()
            {
                break;
            }
        }
    }
}

fn has_folder_sidecar(dir: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // A lookup by a synthesized name can match a differently cased file.
        if entry.file_name() == FOLDER_META_NAME {
            return match entry.path().symlink_metadata() {
                Ok(metadata) => Ok(metadata.is_file()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(error),
            };
        }
    }
    Ok(false)
}

/// Lists a complete generation for one configured bucket prefix and root binding.
#[derive(Debug)]
pub struct ObjectBucketLister<'a> {
    key_prefix: &'a str,
    binding: &'a RootBinding,
    mirror_files: &'a ObjectMirrorFiles<'a>,
}

impl<'a> ObjectBucketLister<'a> {
    /// Borrows the binding and the eligibility rules shared with mirror writes.
    pub fn new(
        key_prefix: &'a str,
        binding: &'a RootBinding,
        mirror_files: &'a ObjectMirrorFiles<'a>,
    ) -> Self {
        Self {
            key_prefix,
            binding,
            mirror_files,
        }
    }

    /// Reads the durable boundary once before requesting the first page.
    /// Supply a single-page [`crate::ObjectStoreClient::list`] driven by the private I/O
    /// runtime so the poller can cancel each page request. Only a complete LIST returns
    /// a generation for the caller to publish.
    pub fn list_generation(
        &self,
        rows_at_start: impl FnOnce() -> Result<RowsAtStart, StoreError>,
        mut list_page: impl FnMut(&str, Option<&str>) -> Result<Listing, ClientError>,
    ) -> Result<ObjectGeneration, ObjectListError> {
        // A binding created during pagination cannot be retired on this generation's evidence.
        // Keep the epoch from the same boundary so a later rebind invalidates that evidence.
        let boundary = rows_at_start()?;
        let mut listed = IndexMap::new();
        let mut token = None;
        loop {
            let page = list_page(self.key_prefix, token.as_deref())?;
            for wire in page.contents {
                let raw = S3WireKey::decode(&wire.key).map_err(ClientError::from)?;
                let Some(relative) = raw.strip_prefix(self.key_prefix) else {
                    tracing::warn!("skipping bucket key outside the configured prefix: '{raw}'");
                    continue;
                };
                let Some(path) = self.mirror_files.eligible_tree_path(relative)? else {
                    continue;
                };
                // The path is NFC-normalized, but the raw UTF-8 spelling decides the winner
                // and is retained for GET and mirror apply. Replacing the entry keeps its
                // first-seen position, which determines fetch, apply and notification order.
                let listed_entry = || MirrorListedEntry {
                    raw_relative: relative.to_owned(),
                    etag: wire.etag,
                    declared_size: wire.size,
                };
                match listed.entry(path) {
                    MapEntry::Vacant(slot) => {
                        slot.insert(listed_entry());
                    }
                    MapEntry::Occupied(mut slot) => {
                        let existing = &slot.get().raw_relative;
                        let path = slot.key();
                        if RawByteOrder::compare(relative, existing).is_lt() {
                            tracing::warn!(
                                "NFC key collision at '{path}': winner raw='{relative}', loser raw='{existing}'"
                            );
                            slot.insert(listed_entry());
                        } else {
                            tracing::warn!(
                                "NFC key collision at '{path}': winner raw='{existing}', loser raw='{relative}'"
                            );
                        }
                    }
                }
            }
            if !page.is_truncated {
                break;
            }
            token = page.next_continuation_token;
        }
        Ok(ObjectGeneration {
            binding: self.binding.clone(),
            listed,
            rows_at_start: boundary.rows,
            binding_epoch: boundary.binding_epoch,
        })
    }
}

/// A failed boundary read or LIST, with the original failure available to poll and boot.
#[derive(Debug, thiserror::Error)]
pub enum ObjectListError {
    /// The durable rows or epoch could not be read.
    #[error(transparent)]
    Rows(#[from] StoreError),
    /// The request, response parsing, or wire key decoding failed.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// The decoded key could not be interpreted as a host path.
    #[error(transparent)]
    InvalidPath(#[from] GlobPathError),
}

/// A selected raw bucket spelling, its opaque ETag, and its advisory LIST size.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MirrorListedEntry {
    /// The decoded spelling relative to the configured prefix, used for GET and mirror apply.
    pub raw_relative: String,
    /// The provider's opaque ETag for the chosen spelling.
    pub etag: String,
    /// Byte count declared by LIST, absent when the provider omits it.
    pub declared_size: Option<i64>,
}

/// The completed LIST and the durable binding boundary captured before it began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectGeneration {
    /// The root binding that this LIST observed.
    pub binding: RootBinding,
    /// Eligible NFC paths in first-seen provider order, with their winning raw entries.
    pub listed: IndexMap<TreePath, MirrorListedEntry>,
    /// Durable bindings observed before the first LIST request.
    pub rows_at_start: IndexSet<BindingRef>,
    /// The binding epoch from the same boundary as the rows.
    pub binding_epoch: BindingEpoch,
}

/// Transfers the history bundle under the reserved app-owned key using the store's client.
pub struct ObjectHistoryBundleStore<'a, C: ObjectStoreClient + ?Sized> {
    client: &'a C,
    io: &'a ObjectIo,
    key_prefix: &'a str,
}

impl<C: ObjectStoreClient + ?Sized> fmt::Debug for ObjectHistoryBundleStore<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectHistoryBundleStore")
            .finish_non_exhaustive()
    }
}

impl<'a, C: ObjectStoreClient + ?Sized> ObjectHistoryBundleStore<'a, C> {
    /// Uses the same private runtime and configured prefix as the content store.
    pub fn new(client: &'a C, io: &'a ObjectIo, key_prefix: &'a str) -> Self {
        Self {
            client,
            io,
            key_prefix,
        }
    }

    fn bundle_key(&self) -> String {
        format!("{}{APP_OWNED_PREFIX}history.bundle", self.key_prefix)
    }

    /// Streams to disk so restoring full history does not depend on the replacement host's heap.
    #[must_use = "a missing bundle must not be treated as a successful download"]
    pub fn fetch_to(&self, target: &Path) -> Result<bool, ClientError> {
        self.io.run(self.client.get_to_file(
            &self.bundle_key(),
            target,
            Some(BUNDLE_TRANSFER_TIMEOUT_MILLIS),
        ))
    }

    /// Uploads an in-memory bundle using the same unconditional transfer as a streamed ship.
    pub fn put(&self, bytes: &[u8]) -> Result<(), ClientError> {
        self.io.run(self.client.put(
            &self.bundle_key(),
            bytes,
            PutCondition::None,
            None,
            Some(BUNDLE_TRANSFER_TIMEOUT_MILLIS),
        ))?;
        Ok(())
    }

    /// Streams a bundle from disk. The shipper serializes uploads and keeps the source immutable.
    pub fn put_from(&self, source: &Path) -> Result<(), ClientError> {
        self.io.run(self.client.put_from_file(
            &self.bundle_key(),
            source,
            None,
            Some(BUNDLE_TRANSFER_TIMEOUT_MILLIS),
        ))?;
        Ok(())
    }

    /// Streams a scheduled ship using the shipper's cancellation token. The final flush calls
    /// [`Self::put_from`] without cancellation. Nothing in the Rust server interrupts threads.
    pub fn put_from_cancellable(
        &self,
        source: &Path,
        token: &CancellationToken,
    ) -> Result<(), ClientError> {
        self.io
            .run_cancellable(
                token,
                self.client.put_from_file(
                    &self.bundle_key(),
                    source,
                    None,
                    Some(BUNDLE_TRANSFER_TIMEOUT_MILLIS),
                ),
            )
            .map_err(|_| ClientError::Cancelled)??;
        Ok(())
    }
}

fn remove_stale_nfc_siblings_targeted(target: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
        return Ok(());
    };
    let name = compat::decode_to_string(name.as_encoded_bytes());
    let nfc = Nfc::normalize(&name);
    let nfd = Nfc::decompose(&name);
    // Probe these spellings in order. Equal spellings must be visited only once.
    for candidate in std::iter::once(&nfc).chain((nfd != nfc).then_some(&nfd)) {
        if candidate == &name {
            continue;
        }
        let entry = parent.join(candidate);
        if entry
            .symlink_metadata()
            .is_ok_and(|metadata| !metadata.is_dir())
        {
            remove_sibling(&entry, target, candidate, &name)?;
        }
    }
    Ok(())
}

fn remove_stale_nfc_siblings(target: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
        return Ok(());
    };
    let name = compat::decode_to_string(name.as_encoded_bytes());
    let want_nfc = Nfc::normalize(&name);
    for entry in fs::read_dir(parent).map_err(|error| path_io(parent, None, error))? {
        // An iteration failure is IO just like a failure to open the directory.
        let entry = entry.map_err(|error| path_io(parent, None, error))?;
        let path = entry.path();
        if path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
        {
            continue;
        }
        // Compare decoded names for normalization, then delete using the original OS name.
        let candidate = compat::decode_to_string(entry.file_name().as_encoded_bytes());
        if Nfc::normalize(&candidate) == want_nfc {
            remove_sibling(&path, target, &candidate, &name)?;
        }
    }
    Ok(())
}

fn remove_sibling(entry: &Path, target: &Path, candidate: &str, name: &str) -> io::Result<()> {
    // The alias can be the published inode, especially on normalization-insensitive volumes.
    // Identity follows links. A dangling candidate is an IO failure, even though unlink could work.
    if entry.as_os_str() == target.as_os_str() {
        return Ok(());
    }
    let current = entry
        .metadata()
        .map_err(|error| path_io(entry, None, error))?;
    let published = target
        .metadata()
        .map_err(|error| path_io(target, None, error))?;
    if current.dev() == published.dev() && current.ino() == published.ino() {
        return Ok(());
    }
    tracing::warn!(
        "removing stale NFC-equivalent mirror sibling '{candidate}' superseded by '{name}'"
    );
    delete_if_exists(entry)
}

fn delete_entry(path: &Path) -> io::Result<()> {
    // Inspect without following links so a symlink is unlinked regardless of what it points to.
    if path.symlink_metadata()?.is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

fn delete_if_exists(path: &Path) -> io::Result<()> {
    match delete_entry(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(path_io(path, None, error)),
        Ok(()) => Ok(()),
    }
}

fn path_io(path: &Path, destination: Option<&Path>, error: io::Error) -> io::Error {
    // Add path diagnostics only to raw OS errors.
    let Some(errno) = error.raw_os_error() else {
        return error;
    };
    let kind = error.kind();
    let mut message = compat::decode_to_string(path.as_os_str().as_encoded_bytes());
    if let Some(destination) = destination {
        message.push_str(" -> ");
        message.push_str(&compat::decode_to_string(
            destination.as_os_str().as_encoded_bytes(),
        ));
    }
    // EACCES shows only the path. EPERM keeps its OS reason.
    if errno != 13
        && !matches!(
            kind,
            io::ErrorKind::NotFound
                | io::ErrorKind::AlreadyExists
                | io::ErrorKind::DirectoryNotEmpty
        )
    {
        let text = error.to_string();
        let suffix = format!(" (os error {errno})");
        message.push_str(": ");
        message.push_str(text.strip_suffix(&suffix).unwrap_or(&text));
    }
    io::Error::new(kind, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirror_state::tests::Warnings;
    use crate::{Entry, Phase};
    use plainbase_domain::page::PageId;
    use plainbase_fs::RealFileAtomics;
    use std::cell::{Cell, RefCell};
    use std::iter::once;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
    use std::path::PathBuf;

    struct MoveFault(io::ErrorKind);

    impl FileAtomics for MoveFault {
        fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
            RealFileAtomics.create_link(link, existing)
        }

        fn atomic_move(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(io::Error::new(self.0, "injected move failure"))
        }

        fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
            RealFileAtomics.copy_replace(source, target)
        }

        fn fsync(&self, path: &Path) -> io::Result<()> {
            RealFileAtomics.fsync(path)
        }
    }

    fn with_mirror(atomics: &dyn FileAtomics, test: impl FnOnce(ObjectMirrorFiles<'_>)) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mirror");
        fs::create_dir(&root).unwrap();
        let mirror = LocalContentStore::new(root.clone()).unwrap();
        test(ObjectMirrorFiles::new(
            &root,
            &mirror,
            &IgnoreRules::default(),
            atomics,
        ));
    }

    fn listed_entry(key: &str, etag: &str, size: Option<i64>) -> Entry {
        Entry {
            key: key.to_owned(),
            etag: etag.to_owned(),
            size,
        }
    }

    fn list_page(contents: impl IntoIterator<Item = Entry>, next: Option<&str>) -> Listing {
        Listing {
            contents: contents.into_iter().collect(),
            is_truncated: next.is_some(),
            next_continuation_token: next.map(str::to_owned),
        }
    }

    fn empty_rows() -> Result<RowsAtStart, StoreError> {
        Ok(RowsAtStart {
            rows: IndexSet::new(),
            binding_epoch: BindingEpoch::new(0),
        })
    }

    #[test]
    fn later_page_failure_returns_the_typed_error_and_no_generation() {
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            let calls = Cell::new(0);
            let failure = lister
                .list_generation(empty_rows, |prefix, token| {
                    assert_eq!(prefix, "prefix/");
                    calls.set(calls.get() + 1);
                    match token {
                        None => Ok(list_page(
                            once(listed_entry("prefix%2Ffirst.md", "first", Some(5))),
                            Some("next+/="),
                        )),
                        Some("next+/=") => Err(ClientError::Timeout(Phase::Body)),
                        other => panic!("unexpected continuation token {other:?}"),
                    }
                })
                .unwrap_err();
            assert!(matches!(
                failure,
                ObjectListError::Client(ClientError::Timeout(Phase::Body))
            ));
            assert_eq!(calls.get(), 2);
        });
    }

    #[test]
    fn stops_on_an_untruncated_page_with_a_continuation_token() {
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            let mut calls = 0;
            let mut next = Some("unused".to_owned());
            lister
                .list_generation(empty_rows, |_, _| {
                    calls += 1;
                    Ok(Listing {
                        contents: Vec::new(),
                        is_truncated: false,
                        next_continuation_token: next.take(),
                    })
                })
                .unwrap();
            assert_eq!(calls, 1);
        });
    }

    #[test]
    fn captures_rows_and_epoch_once_before_the_first_page() {
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap();
            let existing = BindingRef {
                path: TreePath::require("before.md").unwrap(),
                id,
            };
            let current = RefCell::new(RowsAtStart {
                rows: once(existing.clone()).collect(),
                binding_epoch: BindingEpoch::new(7),
            });
            let captures = Cell::new(0);
            let generation = lister
                .list_generation(
                    || {
                        captures.set(captures.get() + 1);
                        Ok(current.borrow().clone())
                    },
                    |_, token| {
                        assert_eq!(captures.get(), 1);
                        match token {
                            None => {
                                let mut current = current.borrow_mut();
                                current.rows.insert(BindingRef {
                                    path: TreePath::require("racing-create.md").unwrap(),
                                    id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b")
                                        .unwrap(),
                                });
                                current.binding_epoch = BindingEpoch::new(8);
                                Ok(list_page([], Some("next")))
                            }
                            Some("next") => Ok(list_page([], None)),
                            other => panic!("unexpected continuation token {other:?}"),
                        }
                    },
                )
                .unwrap();
            assert_eq!(generation.binding, binding);
            assert_eq!(generation.binding_epoch, BindingEpoch::new(7));
            assert_eq!(generation.rows_at_start.len(), 1);
            assert_eq!(generation.rows_at_start.first(), Some(&existing));
            assert_eq!(captures.get(), 1);
            assert_eq!(current.borrow().rows.len(), 2);
            assert_eq!(current.borrow().binding_epoch, BindingEpoch::new(8));
            assert!(generation.listed.is_empty());
        });
    }

    #[test]
    fn keeps_first_path_order_across_pages_and_selects_the_smallest_raw_nfc_spelling() {
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            let generation = lister
                .list_generation(empty_rows, |_, token| match token {
                    None => Ok(list_page(
                        once(listed_entry("prefix%2Fz.md", "z", Some(9)))
                            .chain(once(listed_entry("prefix%2F%C3%A9.md", "nfc", Some(8))))
                            .chain(once(listed_entry("prefix%2Fa.md", "a", None))),
                        Some("next"),
                    )),
                    Some("next") => Ok(list_page(
                        once(listed_entry("prefix%2Fe%CC%81.md", "\"nfd\"", Some(0)))
                            .chain(once(listed_entry("prefix%2F%C3%A9.md", "loser", None)))
                            .chain(once(listed_entry("prefix%2Fe%CC%81.md", "duplicate", None)))
                            .chain(once(listed_entry("prefix2%2Foutside.md", "outside", None)))
                            .chain(once(listed_entry(
                                "prefix%2F.plainbase%2Fhidden.md",
                                "hidden",
                                None,
                            )))
                            .chain(once(listed_entry("prefix%2Fm.md", "m", None))),
                        None,
                    )),
                    other => panic!("unexpected continuation token {other:?}"),
                })
                .unwrap();
            let listed = generation.listed;
            assert_eq!(listed.len(), 4);
            let mut keys = listed.keys().map(TreePath::value);
            assert_eq!(keys.next().as_deref(), Some("z.md"));
            assert_eq!(keys.next().as_deref(), Some("é.md"));
            assert_eq!(keys.next().as_deref(), Some("a.md"));
            assert_eq!(keys.next().as_deref(), Some("m.md"));
            let (_, winner) = listed.get_index(1).unwrap();
            assert_eq!(winner.raw_relative, "e\u{301}.md");
            assert_eq!(winner.etag, "\"nfd\"");
            assert_eq!(winner.declared_size, Some(0));
            assert_eq!(listed.get_index(2).unwrap().1.declared_size, None);
        });
    }

    #[test]
    fn warns_when_listing_skips_an_outside_key_or_resolves_an_nfc_collision() {
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            let warnings = Warnings::default();
            warnings.capture(|| {
                lister
                    .list_generation(empty_rows, |_, _| {
                        Ok(list_page(
                            [
                                listed_entry("prefix%2F%C3%A9.md", "first", None),
                                listed_entry("prefix%2Fe%CC%81.md", "second", None),
                                listed_entry("prefix%2Fo%CC%88.md", "third", None),
                                listed_entry("prefix%2F%C3%B6.md", "fourth", None),
                                listed_entry("prefix2%2Foutside.md", "outside", None),
                            ],
                            None,
                        ))
                    })
                    .unwrap();
            });
            assert_eq!(
                *warnings.0.lock().unwrap(),
                [
                    "NFC key collision at 'é.md': winner raw='e\u{301}.md', loser raw='é.md'",
                    "NFC key collision at 'ö.md': winner raw='o\u{308}.md', loser raw='ö.md'",
                    "skipping bucket key outside the configured prefix: 'prefix2/outside.md'",
                ]
            );
        });
    }

    #[test]
    fn boundary_failure_prevents_any_list_request() {
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            let failure = lister
                .list_generation(
                    || Err(StoreError::new("epoch read failed")),
                    |_, _| panic!("LIST must wait for the boundary"),
                )
                .unwrap_err();
            assert!(matches!(failure, ObjectListError::Rows(_)));
            assert_eq!(failure.to_string(), "epoch read failed");
        });
    }

    #[test]
    fn malformed_wire_key_and_invalid_host_path_keep_their_distinct_failures() {
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            let fail = |key| {
                lister
                    .list_generation(empty_rows, |_, token| {
                        assert_eq!(token, None, "a bad key must stop pagination");
                        Ok(list_page(
                            once(listed_entry(key, "unused", None)),
                            Some("next"),
                        ))
                    })
                    .unwrap_err()
            };
            assert!(matches!(
                fail("prefix%2Fbad%2"),
                ObjectListError::Client(ClientError::ObjectStore(_))
            ));
            assert!(matches!(
                fail("prefix%2Fbad%00.md"),
                ObjectListError::InvalidPath(GlobPathError::Nul { .. })
            ));
        });
    }

    fn mirror_temps(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| {
                let name = entry.file_name();
                name.as_encoded_bytes().starts_with(b".pbtmp")
                    && name.as_encoded_bytes().ends_with(b".tmp")
            })
            .map(|entry| entry.path())
            .collect()
    }

    #[test]
    fn sweep_panic_keeps_published_target_and_cleans_live_copy_temp() {
        with_mirror(&MoveFault(io::ErrorKind::CrossesDevices), |files| {
            let result = catch_unwind(AssertUnwindSafe(|| {
                files.write_raw_with_sweep("page.md", b"published", |target| {
                    assert_eq!(fs::read(target).unwrap(), b"published");
                    let temps = mirror_temps(files.root);
                    assert_eq!(temps.len(), 1);
                    assert_eq!(fs::read(&temps[0]).unwrap(), b"published");
                    assert_eq!(
                        temps[0].metadata().unwrap().permissions().mode() & 0o777,
                        0o600
                    );
                    panic_any("injected sweep panic");
                })
            }));
            let payload = result.unwrap_err();
            assert_eq!(
                payload.downcast_ref::<&str>(),
                Some(&"injected sweep panic")
            );
            assert!(mirror_temps(files.root).is_empty());
            assert_eq!(
                fs::read(files.root.join("page.md"))
                    .expect("published target must survive a sweep panic"),
                b"published"
            );
        });
    }

    #[test]
    fn sweep_io_removes_published_target_and_cleans_live_copy_temp() {
        with_mirror(&MoveFault(io::ErrorKind::CrossesDevices), |files| {
            let result = files.write_raw_with_sweep("page.md", b"published", |target| {
                assert_eq!(fs::read(target).unwrap(), b"published");
                assert_eq!(mirror_temps(files.root).len(), 1);
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected sweep failure",
                ))
            });
            let Err(MirrorWriteError::ObjectStore(failure)) = result else {
                panic!("expected an object-store sweep failure, got {result:?}");
            };
            assert_eq!(
                failure.message(),
                "mirror NFC-sibling sweep failed for 'page.md': injected sweep failure"
            );
            let source = std::error::Error::source(&failure)
                .unwrap()
                .downcast_ref::<io::Error>()
                .unwrap();
            assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
            assert!(!files.holds_raw("page.md").unwrap());
            assert!(mirror_temps(files.root).is_empty());
        });
    }

    #[test]
    fn ordinary_move_error_cleans_temp_without_copying_or_removing_previous_bytes() {
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::Unsupported,
            io::ErrorKind::InvalidInput,
        ] {
            with_mirror(&MoveFault(kind), |files| {
                let target = files.root.join("page.md");
                fs::write(&target, b"previous").unwrap();
                let result = files.write_raw("page.md", b"new", false);
                assert!(
                    matches!(&result, Err(MirrorWriteError::Io(cause)) if cause.kind() == kind),
                    "expected {kind:?} without copy fallback, got {result:?}"
                );
                assert_eq!(fs::read(target).unwrap(), b"previous");
                assert!(mirror_temps(files.root).is_empty());
            });
        }
    }

    #[test]
    fn cleanup_io_takes_precedence_over_sweep_io() {
        with_mirror(&MoveFault(io::ErrorKind::CrossesDevices), |files| {
            let error = files
                .write_raw_with_sweep("page.md", b"published", |_| {
                    let temps = mirror_temps(files.root);
                    assert_eq!(temps.len(), 1);
                    let temp = &temps[0];
                    fs::remove_file(temp).unwrap();
                    fs::create_dir(temp).unwrap();
                    fs::write(temp.join("child"), b"keeps the directory nonempty").unwrap();
                    Err(io::Error::other("sweep failure"))
                })
                .unwrap_err();
            assert!(
                matches!(error, MirrorWriteError::Io(ref cause) if cause.kind() == io::ErrorKind::DirectoryNotEmpty)
            );
            assert!(!files.holds_raw("page.md").unwrap());
        });
    }

    #[test]
    fn raw_write_and_presence_keep_literal_names_and_refuse_escape_or_final_links() {
        with_mirror(&RealFileAtomics, |files| {
            let decomposed = "dir/re\u{301}union.md";
            let expected = TreePath::of("dir/réunion.md");
            assert_eq!(files.eligible_tree_path(decomposed).unwrap(), expected);
            assert_eq!(files.eligible_tree_path(".plainbase/state").unwrap(), None);
            assert_eq!(files.eligible_tree_path("../outside.md").unwrap(), None);
            let error = files
                .write_raw("../outside.md", b"outside", true)
                .unwrap_err();
            assert!(matches!(error, MirrorWriteError::ObjectStore(_)));
            assert_eq!(
                error.to_string(),
                "mirror key '../outside.md' resolves outside the mirror root"
            );
            assert!(!files.root.join("../outside.md").exists());
            assert!(matches!(
                files.holds_raw("nul\0.md"),
                Err(GlobPathError::Nul { .. })
            ));

            files.write_raw(decomposed, b"raw content", true).unwrap();
            let stored = files.root.join(decomposed);
            assert_eq!(fs::read(&stored).unwrap(), b"raw content");
            let name = fs::read_dir(stored.parent().unwrap())
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name();
            assert_eq!(name, "re\u{301}union.md");
            assert!(files.holds_raw(decomposed).unwrap());
            symlink(&stored, files.root.join("link.md")).unwrap();
            symlink("missing.md", files.root.join("dangling.md")).unwrap();
            assert!(!files.holds_raw("link.md").unwrap());
            assert!(!files.holds_raw("dangling.md").unwrap());
            assert!(!files.holds_raw("dir").unwrap());
            files.write_raw("link.md", b"replacement", true).unwrap();
            assert!(files.holds_raw("link.md").unwrap());
            assert_eq!(
                fs::read(files.root.join("link.md")).unwrap(),
                b"replacement"
            );
            assert_eq!(fs::read(stored).unwrap(), b"raw content");
        });
    }

    #[test]
    fn raw_write_refuses_a_symlinked_parent_below_the_mirror_root() {
        with_mirror(&RealFileAtomics, |files| {
            let outside = files.root.parent().unwrap().join("outside");
            fs::create_dir(&outside).unwrap();
            symlink(&outside, files.root.join("linked")).unwrap();
            fs::create_dir(files.root.join("real")).unwrap();
            symlink(&outside, files.root.join("real/linked")).unwrap();
            for key in [
                "linked/new.md",
                "linked/deeper/new.md",
                "real/linked/new.md",
            ] {
                let error = files.write_raw(key, b"escaped", true).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    format!("mirror key '{key}' resolves through a symlinked directory")
                );
            }
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        });
    }

    #[test]
    fn targeted_and_full_sweeps_keep_same_file_aliases_and_remove_distinct_stale_spellings() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "éá.md";
            let decomposed = "e\u{301}a\u{301}.md";
            let mixed = "éa\u{301}.md";
            fs::write(files.root.join(decomposed), b"stale NFD").unwrap();
            let names_alias = files.root.join(composed).exists();
            if !names_alias {
                fs::write(files.root.join(mixed), b"stale mixed").unwrap();
            }
            files.write_raw(composed, b"targeted", false).unwrap();
            assert_eq!(fs::read(files.root.join(composed)).unwrap(), b"targeted");
            assert_eq!(files.root.join(decomposed).exists(), names_alias);
            if !names_alias {
                assert_eq!(fs::read(files.root.join(mixed)).unwrap(), b"stale mixed");
            }
            files.write_raw(composed, b"full", true).unwrap();
            assert_eq!(fs::read(files.root.join(composed)).unwrap(), b"full");
            assert_eq!(files.root.join(mixed).exists(), names_alias);
            assert!(mirror_temps(files.root).is_empty());
        });
    }

    #[test]
    fn targeted_sweep_removes_a_distinct_sibling_when_replacing_an_existing_target() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "réunion.md";
            let target = files.root.join(composed);
            let sibling = files.root.join("re\u{301}union.md");
            fs::write(&target, b"previous").unwrap();
            let names_alias = sibling.exists();
            if !names_alias {
                fs::write(&sibling, b"stale sibling").unwrap();
            }

            files.write_raw(composed, b"replacement", false).unwrap();

            assert_eq!(fs::read(target).unwrap(), b"replacement");
            assert_eq!(sibling.exists(), names_alias);
        });
    }

    #[test]
    fn sweeps_skip_real_directories_but_unlink_a_distinct_symlink_to_a_directory() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "éá.md";
            let decomposed = files.root.join("e\u{301}a\u{301}.md");
            let mixed = files.root.join("éa\u{301}.md");
            fs::create_dir(&decomposed).unwrap();
            if files.root.join(composed).exists() {
                // There is no distinct equivalent directory on this volume. A replacement must fail.
                assert!(matches!(
                    files.write_raw(composed, b"new", true),
                    Err(MirrorWriteError::Io(_))
                ));
                assert!(decomposed.is_dir());
            } else {
                files.write_raw(composed, b"targeted", false).unwrap();
                assert!(
                    decomposed.is_dir(),
                    "targeted sweep must keep the equivalent directory"
                );

                let referent = files.root.join("keep");
                fs::create_dir(&referent).unwrap();
                symlink(&referent, &mixed).unwrap();
                files.write_raw(composed, b"new", true).unwrap();
                assert!(decomposed.is_dir());
                assert_eq!(
                    mixed.symlink_metadata().unwrap_err().kind(),
                    io::ErrorKind::NotFound
                );
                assert!(referent.is_dir());
                assert_eq!(fs::read(files.root.join(composed)).unwrap(), b"new");
            }
        });
    }

    #[test]
    fn remove_sibling_keeps_a_link_to_the_target_and_unlinks_a_distinct_file() {
        with_mirror(&RealFileAtomics, |files| {
            let target = files.root.join("target.md");
            let alias = files.root.join("alias.md");
            let stale = files.root.join("stale.md");
            fs::write(&target, b"published").unwrap();
            symlink(&target, &alias).unwrap();
            fs::write(&stale, b"stale").unwrap();

            remove_sibling(&alias, &target, "alias.md", "target.md").unwrap();
            assert!(
                alias.is_symlink(),
                "link to the published inode must survive"
            );

            remove_sibling(&stale, &target, "stale.md", "target.md").unwrap();
            assert!(!stale.exists(), "distinct stale file must be unlinked");
        });
    }

    #[test]
    fn a_dangling_distinct_nfc_sibling_fails_identity_check_and_retry_sweeps_again() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "réunion.md";
            let decomposed = files.root.join("re\u{301}union.md");
            let target = files.root.join(composed);
            symlink("missing.md", &decomposed).unwrap();
            if target.symlink_metadata().is_ok() {
                // The alternate spelling refers to the same directory entry on this volume.
                files.write_raw(composed, b"replacement", true).unwrap();
            } else {
                for full_sweep in [false, true] {
                    let error = files
                        .write_raw(composed, b"replacement", full_sweep)
                        .unwrap_err();
                    assert!(matches!(error, MirrorWriteError::ObjectStore(_)));
                    assert_eq!(
                        error.to_string(),
                        format!(
                            "mirror NFC-sibling sweep failed for '{composed}': {}",
                            decomposed.display()
                        )
                    );
                    assert!(!files.holds_raw(composed).unwrap());
                    assert!(decomposed.symlink_metadata().unwrap().is_symlink());
                }
                fs::remove_file(&decomposed).unwrap();
                fs::write(&decomposed, b"stale sibling").unwrap();
                files.write_raw(composed, b"replacement", true).unwrap();
                assert!(!decomposed.exists());
            }
            assert_eq!(fs::read(target).unwrap(), b"replacement");
            assert!(mirror_temps(files.root).is_empty());
        });
    }

    #[test]
    fn paths_adds_metadata_and_delete_uses_retained_raw_name_and_prunes_only_empty_parents() {
        with_mirror(&RealFileAtomics, |files| {
            let raw = "vanishing/nested/re\u{301}union.md";
            let sidecar = format!("retained/{FOLDER_META_NAME}");
            files.write_raw(raw, b"raw", false).unwrap();
            files
                .write_raw("retained/other.md", b"other", false)
                .unwrap();
            files
                .write_raw(&sidecar, b"title: Retained\n", false)
                .unwrap();
            let scanned = files.mirror.scan().unwrap();
            let expected_order: Vec<_> = scanned
                .files
                .iter()
                .map(|file| file.path.value())
                .chain(std::iter::once(sidecar))
                .collect();
            let paths = files.paths(scanned, false).unwrap();
            assert_eq!(paths.len(), 3);
            assert_eq!(
                paths.iter().map(TreePath::value).collect::<Vec<_>>(),
                expected_order
            );

            let canonical = TreePath::of("vanishing/nested/réunion.md").unwrap();
            assert_eq!(
                files.mirror.on_disk_target(&canonical),
                files.root.join(raw)
            );
            assert!(files.delete(&canonical));
            assert!(!files.root.join("vanishing").exists());
            assert!(files.root.is_dir());
            assert!(!files.delete(&TreePath::of("retained").unwrap()));
            assert!(files.holds_raw("retained/other.md").unwrap());
            assert!(files.delete(&TreePath::of("retained/missing.md").unwrap()));
            assert!(files.root.join("retained").is_dir());
        });
    }

    #[test]
    fn deleting_the_last_file_keeps_the_empty_mirror_root() {
        with_mirror(&RealFileAtomics, |files| {
            files
                .write_raw("nested/only.md", b"only file", false)
                .unwrap();

            assert!(files.delete(&TreePath::of("nested/only.md").unwrap()));
            let mut remaining = fs::read_dir(files.root).expect("empty mirror root must survive");
            assert!(remaining.next().is_none());
        });
    }

    #[test]
    fn delete_refuses_a_key_under_a_directory_symlink_inside_the_mirror() {
        with_mirror(&RealFileAtomics, |files| {
            let referent = files.root.join("referent");
            let link = files.root.join("link");
            fs::create_dir(&referent).unwrap();
            fs::write(referent.join("first.md"), b"first").unwrap();
            fs::write(referent.join("last.md"), b"last").unwrap();
            symlink(&referent, &link).unwrap();

            assert!(!files.delete(&TreePath::of("link/first.md").unwrap()));
            assert!(link.is_symlink());
            assert_eq!(fs::read(referent.join("first.md")).unwrap(), b"first");
            assert_eq!(fs::read(referent.join("last.md")).unwrap(), b"last");
        });
    }

    #[test]
    fn delete_refuses_a_key_under_a_link_to_outside_the_mirror() {
        with_mirror(&RealFileAtomics, |files| {
            let outside = files.root.parent().unwrap().join("outside");
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("note.md"), b"outside").unwrap();
            let link = files.root.join("linked");
            symlink(&outside, &link).unwrap();

            let warnings = Warnings::default();
            let mut deleted = None;
            warnings
                .capture(|| deleted = Some(files.delete(&TreePath::of("linked/note.md").unwrap())));
            assert_eq!(deleted, Some(false));
            assert_eq!(
                *warnings.0.lock().unwrap(),
                ["refusing mirror delete of a key under a symlinked directory: 'linked/note.md'"]
            );
            assert_eq!(fs::read(outside.join("note.md")).unwrap(), b"outside");
            assert!(link.is_symlink());
        });
    }

    #[test]
    fn temp_close_failure_preserves_the_target_and_cleans_up() {
        for failing_close in [2, 1] {
            with_mirror(&RealFileAtomics, |files| {
                let target = files.root.join("page.md");
                fs::write(&target, b"previous").unwrap();
                let mut closes = 0;
                let result = files.write_raw_with_sweep_and_close(
                    "page.md",
                    b"new",
                    remove_stale_nfc_siblings_targeted,
                    |file| {
                        close_file(file)?;
                        closes += 1;
                        if closes == failing_close {
                            return Err(io::Error::other("injected temp close failure"));
                        }
                        Ok(())
                    },
                );
                let Err(MirrorWriteError::Io(error)) = result else {
                    panic!("expected IO failure at close {failing_close}, got {result:?}");
                };
                assert_eq!(error.to_string(), "injected temp close failure");
                assert_eq!(closes, failing_close);
                assert_eq!(fs::read(target).unwrap(), b"previous");
                assert!(mirror_temps(files.root).is_empty());
            });
        }
    }
}
