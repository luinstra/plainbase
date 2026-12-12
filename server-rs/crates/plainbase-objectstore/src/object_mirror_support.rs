//! Applies content changes to the local mirror and cleans up obsolete paths.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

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

    /// Applies bucket bytes at the literal raw name of their key, so the mirror keeps the bucket's
    /// spelling. Hydration and polling pass listed keys; saves, creates and heals pass the key
    /// they stored or fetched. [`Self::check_write`] refuses a key the mirror must not hold.
    /// The local content store owns NFC normalization, collision resolution and raw-name retention.
    pub fn write_raw(&self, raw_relative: &str, bytes: &[u8]) -> Result<(), MirrorWriteError> {
        self.write_raw_with_sweep(raw_relative, bytes, remove_stale_nfc_siblings)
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
        if let Err(refusal) = self.check_write(raw_relative) {
            tracing::warn!("refusing mirror write of '{raw_relative}': {refusal}");
            return Err(refusal);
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

    /// Refuses a key the mirror write must not apply: one that escapes the root, one under a
    /// linked directory, or one that would add a second spelling beside a mirror entry. Saves and
    /// creates run both of its checks before their PUT, so the write after a confirmed PUT
    /// refuses only when the mirror changed in between.
    pub fn check_write(&self, raw_relative: &str) -> Result<(), MirrorWriteError> {
        self.check_contained(raw_relative)?;
        self.check_spelling(raw_relative)
    }

    /// Refuses a key that escapes the root or resolves through a linked directory. No retry
    /// clears either.
    pub fn check_contained(&self, raw_relative: &str) -> Result<(), MirrorWriteError> {
        if MirrorKeyFunnel::escapes_root(raw_relative, self.root)? {
            return Err(ObjectStoreException::new(format!(
                "mirror key '{raw_relative}' resolves outside the mirror root"
            ))
            .into());
        }
        // The lexical check above cannot see a linked directory, which would carry the write
        // outside the mirror. Missing components are fine: create_dir_all makes real ones.
        if self.has_linked_parent(raw_relative) {
            return Err(ObjectStoreException::new(format!(
                "mirror key '{raw_relative}' resolves through a symlinked directory"
            ))
            .into());
        }
        Ok(())
    }

    /// Refuses a key the mirror already spells another way, or whose spelling it cannot check.
    pub fn check_spelling(&self, raw_relative: &str) -> Result<(), MirrorWriteError> {
        if let Some(existing) = self.other_spelling(raw_relative)? {
            return Err(ObjectStoreException::new(format!(
                "mirror key '{raw_relative}' would add a second spelling beside '{}'",
                existing.display()
            ))
            .into());
        }
        Ok(())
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

    /// The name the mirror's directory entry in `parent` holds for `wanted`: `wanted` itself when
    /// present, else the smallest equivalent spelling. Matches names only, so a folding volume
    /// still reports the stored name. None for no match, a linked parent or a failed read.
    #[must_use]
    pub fn stored_spelling(&self, parent: &str, wanted: &str) -> Option<String> {
        let relative = if parent.is_empty() {
            wanted.to_owned()
        } else {
            format!("{parent}/{wanted}")
        };
        if self.has_linked_parent(&relative) {
            return None;
        }
        let normalized = Nfc::normalize(wanted);
        let mut found: Option<String> = None;
        for entry in fs::read_dir(self.root.join(parent)).ok()? {
            let name = entry.ok()?.file_name();
            let Some(name) = name.to_str() else { continue };
            if name == wanted {
                return Some(name.to_owned());
            }
            if Nfc::normalize(name) == normalized
                && found
                    .as_deref()
                    .is_none_or(|smallest| RawByteOrder::compare(name, smallest).is_lt())
            {
                found = Some(name.to_owned());
            }
        }
        found
    }

    fn has_linked_parent(&self, raw_relative: &str) -> bool {
        self.linked_parent(raw_relative).is_some()
    }

    /// The first proper ancestor of the raw spelling that is a symbolic link, as a prefix of it.
    #[must_use]
    pub fn linked_parent<'k>(&self, raw_relative: &'k str) -> Option<&'k str> {
        let (parents, _) = raw_relative.rsplit_once('/')?;
        let mut dir = self.root.to_path_buf();
        let mut end = 0;
        parents.split('/').find_map(|segment| {
            dir.push(segment);
            end += segment.len();
            let linked = dir
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_symlink());
            let prefix = &raw_relative[..end];
            end += 1;
            linked.then_some(prefix)
        })
    }

    /// Finds an entry, relative to the mirror root, that spells the key's first missing component
    /// another way. Writing the key would add that component beside it as a twin. A non-directory
    /// at the leaf is not reported, because the write's sweep removes it. A missing mirror root
    /// holds no other spelling.
    pub fn other_spelling(&self, raw_relative: &str) -> io::Result<Option<PathBuf>> {
        self.find_other_spelling(raw_relative, false)
    }

    /// Whether the mirror holds any entry at the key's raw spelling or a file at another spelling
    /// of it. Writing the key would sweep an equivalent sibling, so the poll keeps a dirty page's
    /// local bytes and a create reports the path as existing before its PUT. The poll treats a
    /// failed check as held; a create reports it as retryable.
    #[must_use = "a poll apply or create must not write over local bytes under another spelling"]
    pub fn holds_any_spelling(&self, raw_relative: &str) -> io::Result<bool> {
        match self.root.join(raw_relative).symlink_metadata() {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(self.find_other_spelling(raw_relative, true)?.is_some())
    }

    fn find_other_spelling(
        &self,
        raw_relative: &str,
        report_leaf_files: bool,
    ) -> io::Result<Option<PathBuf>> {
        let mut dir = self.root.to_path_buf();
        let mut segments = raw_relative.split('/').peekable();
        while let Some(segment) = segments.next() {
            match dir.join(segment).symlink_metadata() {
                Ok(_) => {
                    dir.push(segment);
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            let leaf = segments.peek().is_none();
            let wanted = Nfc::normalize(segment);
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(path_io(&dir, None, error)),
            };
            for entry in entries {
                let entry = entry.map_err(|error| path_io(&dir, None, error))?;
                let name = entry.file_name();
                if name == OsStr::new(segment)
                    || Nfc::normalize(&compat::decode_to_string(name.as_encoded_bytes())) != wanted
                    || (leaf && !report_leaf_files && !entry.file_type()?.is_dir())
                {
                    continue;
                }
                let found = dir.join(name);
                return Ok(Some(
                    found
                        .strip_prefix(self.root)
                        .unwrap_or(&found)
                        .to_path_buf(),
                ));
            }
            return Ok(None);
        }
        Ok(None)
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

    /// Whether a key resolves to a real directory with no link on its way, without following
    /// one. The same resolution and linked-parent guard as [`Self::delete`] apply, so a key this
    /// rejects stays with `delete`, which refuses one under a link.
    #[must_use]
    pub fn holds_folder(&self, path: &TreePath) -> bool {
        let raw_relative = self.mirror.resolve_repo_relative_path(path);
        !self.has_linked_parent(&raw_relative)
            && self
                .root
                .join(&raw_relative)
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_dir())
    }

    /// Finds every mirror entry hydrate must drop so each listed path keeps one spelling and its
    /// listed kind: a directory's entries that share the scan's normalized key, a lone entry that
    /// spells a listed path differently from the listing, and a lone entry of the wrong kind (a
    /// file where the listing needs a folder, or a folder where it lists a file). Of a group of
    /// two or more, a member the listing spells exactly, of the kind it lists, is kept rather than
    /// dropped. Reads raw names without following links and changes nothing. Refuses when a group
    /// holds a link, an entry it cannot read, or a regular file whose unlisted path is dirty, since
    /// dropping that file could lose a change; in the kept member only a strict boot refuses a
    /// dirty file. Reports the directories it could not read for [`Self::twin_spellings_in`].
    pub fn find_twin_spellings(
        &self,
        listed: &IndexMap<TreePath, MirrorListedEntry>,
        dirty: &IndexSet<TreePath>,
        strict: bool,
    ) -> Result<TwinScan, ObjectStoreException> {
        let mut scan = self.walk_twin_spellings(listed, vec![(PathBuf::new(), String::new())]);
        scan.groups
            .sort_by(|left, right| RawByteOrder::compare(&left.path, &right.path));
        let clean = IndexSet::new();
        for group in &scan.groups {
            for member in &group.members {
                self.check_droppable(member, listed, dirty)?;
            }
            if let Some(kept) = &group.kept {
                self.check_droppable(kept, listed, if strict { dirty } else { &clean })?;
            }
        }
        Ok(scan)
    }

    /// The normalized path of the first group, twin or wrong kind, in the directories
    /// [`Self::find_twin_spellings`] could not read, read again now. Hydrate refuses such a group,
    /// since it could not drop it in time.
    pub fn twin_spellings_in(
        &self,
        listed: &IndexMap<TreePath, MirrorListedEntry>,
        unread: &[(PathBuf, String)],
    ) -> Option<String> {
        if unread.is_empty() {
            return None;
        }
        let TwinScan { groups, .. } = self.walk_twin_spellings(listed, unread.to_vec());
        groups
            .into_iter()
            .map(|group| group.path)
            .min_by(|left, right| RawByteOrder::compare(left, right))
    }

    /// Walks from each `(directory, normalized path)` start, returning the groups in walk order
    /// and the directories whose entries it could not read or compare.
    fn walk_twin_spellings(
        &self,
        listed: &IndexMap<TreePath, MirrorListedEntry>,
        mut pending: Vec<(PathBuf, String)>,
    ) -> TwinScan {
        let mut spelled = HashMap::new();
        let mut folders = HashSet::new();
        for (path, entry) in listed {
            for (spelled_path, segment) in spelled_paths(&entry.raw_relative, path) {
                spelled.entry(spelled_path).or_insert(segment);
            }
            folders.extend(std::iter::successors(path.parent(), TreePath::parent));
        }
        // A lone entry the listing spells this way must have the kind it lists. File types come
        // from the directory entry, so a link is never followed and never counts as either kind.
        let wrong_kind = |path: &TreePath, file_type: Option<fs::FileType>| match file_type {
            Some(file_type) if file_type.is_dir() => !folders.contains(path),
            Some(file_type) if file_type.is_symlink() => false,
            Some(_) => !listed.contains_key(path),
            None => false,
        };
        let mut groups = Vec::new();
        let mut unread = Vec::new();
        while let Some((dir, normalized_dir)) = pending.pop() {
            let Ok(entries) = fs::read_dir(self.root.join(&dir))
                .and_then(|entries| entries.collect::<io::Result<Vec<_>>>())
            else {
                unread.push((dir, normalized_dir));
                continue;
            };
            // Group by the scan's own key, so every walk collision is a group here.
            let mut by_key: IndexMap<String, Vec<(OsString, Option<fs::FileType>)>> =
                IndexMap::new();
            for entry in entries {
                let name = entry.file_name();
                let key = Nfc::normalize(&compat::decode_to_string(name.as_encoded_bytes()));
                by_key
                    .entry(key)
                    .or_default()
                    .push((name, entry.file_type().ok()));
            }
            let mut compared = true;
            for (key, members) in by_key {
                let normalized = if normalized_dir.is_empty() {
                    key
                } else {
                    format!("{normalized_dir}/{key}")
                };
                let path = TreePath::of(&normalized);
                let expected = path.as_ref().and_then(|path| spelled.get(path).copied());
                let stale = match (members.as_slice(), path.as_ref().zip(expected)) {
                    ([_, _, ..], _) => Some(true),
                    ([(name, file_type)], Some((path, spelling))) => self
                        .spells_another_entry(&dir, name, spelling)
                        .map(|other| other || wrong_kind(path, *file_type)),
                    _ => Some(false),
                };
                match stale {
                    Some(true) => {
                        // The member the listing spells exactly, of the kind it lists, stays, so a
                        // failed refetch leaves it as it leaves a page with no twin.
                        let file = path.is_some_and(|path| listed.contains_key(&path));
                        let mut members = members;
                        let kept = members
                            .iter()
                            .position(|(name, file_type)| {
                                expected.is_some_and(|spelling| {
                                    name.as_encoded_bytes() == spelling.as_bytes()
                                }) && file_type.is_some_and(|kind| {
                                    if file { kind.is_file() } else { kind.is_dir() }
                                })
                            })
                            .map(|at| dir.join(members.remove(at).0));
                        if let Some(kept) = &kept
                            && !file
                        {
                            // Enter it like any folder, so twins nested in it are found.
                            pending.push((kept.clone(), normalized.clone()));
                        }
                        groups.push(TwinSpellings {
                            path: normalized,
                            kept,
                            members: members
                                .into_iter()
                                .map(|(name, _)| dir.join(name))
                                .collect(),
                        });
                    }
                    Some(false) => {
                        let (name, file_type) = &members[0];
                        // The mirror's own Git directory and other dot directories hold no content.
                        if name.as_encoded_bytes().starts_with(b".") {
                            continue;
                        }
                        match file_type {
                            Some(file_type) if file_type.is_dir() => {
                                pending.push((dir.join(name), normalized));
                            }
                            Some(_) => {}
                            // It may be a directory the walk could not enter.
                            None => compared = false,
                        }
                    }
                    None => compared = false,
                }
            }
            if !compared {
                unread.push((dir, normalized_dir));
            }
        }
        TwinScan { groups, unread }
    }

    /// Whether the listing's spelling of a lone entry names a different entry or none at all.
    /// On a folding volume both spellings reach the same entry. None when either cannot be read.
    fn spells_another_entry(&self, dir: &Path, name: &OsStr, spelling: &str) -> Option<bool> {
        if name.as_encoded_bytes() == spelling.as_bytes() {
            return Some(false);
        }
        let member = entry_identity(&self.root.join(dir).join(name)).ok()?;
        match entry_identity(&self.root.join(dir).join(spelling)) {
            Ok(listed) => Some(listed != member),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(true),
            Err(_) => None,
        }
    }

    /// Whether two raw spellings reach one entry, as both do on a folding volume: their deepest
    /// existing ancestors, or the entries themselves, are one entry and the missing parts below
    /// are spelled alike. False when either cannot be read.
    #[must_use]
    pub fn names_one_entry(&self, left: &str, right: &str) -> bool {
        match (self.deepest_entry(left), self.deepest_entry(right)) {
            (Some(left), Some(right)) => left == right,
            _ => false,
        }
    }

    /// The identity of the deepest existing entry on a raw spelling, with the part below it.
    fn deepest_entry<'k>(&self, raw_relative: &'k str) -> Option<((u64, u64), &'k OsStr)> {
        let relative = Path::new(raw_relative);
        for existing in relative.ancestors() {
            match entry_identity(&self.root.join(existing)) {
                Ok(identity) => {
                    return Some((identity, relative.strip_prefix(existing).ok()?.as_os_str()));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// Walks a group member without following links and refuses anything a drop could lose.
    fn check_droppable(
        &self,
        member: &Path,
        listed: &IndexMap<TreePath, MirrorListedEntry>,
        dirty: &IndexSet<TreePath>,
    ) -> Result<(), ObjectStoreException> {
        let mut pending = vec![member.to_path_buf()];
        while let Some(relative) = pending.pop() {
            let shown = compat::decode_to_string(relative.as_os_str().as_encoded_bytes());
            let unreadable = |error: io::Error| {
                ObjectStoreException::new(format!(
                    "cannot read '{shown}' in a mirror entry hydrate must replace ({error}); fix its permissions, then start again"
                ))
            };
            let absolute = self.root.join(&relative);
            let metadata = absolute.symlink_metadata().map_err(unreadable)?;
            if metadata.file_type().is_symlink() {
                return Err(ObjectStoreException::new(format!(
                    "a mirror entry hydrate must replace holds the symbolic link '{shown}'; replace it with a real directory, then start again"
                )));
            }
            if metadata.is_dir() {
                for entry in fs::read_dir(&absolute).map_err(unreadable)? {
                    pending.push(relative.join(entry.map_err(unreadable)?.file_name()));
                }
            } else if metadata.is_file()
                && let Some(path) = TreePath::of(&shown)
                && dirty.contains(&path)
                && !listed.contains_key(&path)
            {
                return Err(ObjectStoreException::new(format!(
                    "a mirror entry hydrate must replace holds '{shown}', a change the bucket may not have; move it out of the mirror, then start again"
                )));
            }
        }
        Ok(())
    }

    /// Deletes every member of every group, twin or wrong kind, but the kept one, continuing past
    /// a failure, and prunes empty parents. Run [`Self::find_twin_spellings`] first: it proves no
    /// group holds a link or a change the bucket may lack. Refuses afterwards, naming a member that
    /// could not be removed.
    pub fn drop_twin_spellings(
        &self,
        groups: &[TwinSpellings],
    ) -> Result<(), ObjectStoreException> {
        let mut failed = None;
        for group in groups {
            let shown: Vec<_> = group
                .members
                .iter()
                .map(|member| compat::decode_to_string(member.as_os_str().as_encoded_bytes()))
                .collect();
            tracing::warn!(
                "dropping stale mirror entries at '{}' so the bucket's copy is fetched again: '{}'",
                group.path,
                shown.join("', '")
            );
            for (member, shown) in group.members.iter().zip(shown) {
                let target = self.root.join(member);
                let removed = match target.symlink_metadata() {
                    // Sockets and FIFOs are unlinked without being opened.
                    Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&target),
                    Ok(_) => fs::remove_file(&target),
                    Err(error) => Err(error),
                };
                match removed {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        tracing::warn!("could not remove mirror entry '{shown}' ({error})");
                        failed.get_or_insert((shown, error));
                    }
                }
                self.drop_empty_parents(target.parent());
            }
        }
        match failed {
            None => Ok(()),
            Some((member, error)) => Err(ObjectStoreException::new(format!(
                "could not remove the mirror entry '{member}' ({error}); fix its permissions, then start again"
            ))),
        }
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

/// What twin detection found: the groups to drop and the `(directory, normalized path)` pairs it
/// could not read, which hydrate reads again after its walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwinScan {
    /// Groups, which [`ObjectMirrorFiles::find_twin_spellings`] returns in raw byte order of their
    /// normalized paths.
    pub groups: Vec<TwinSpellings>,
    /// Directories relative to the mirror root, with their normalized paths.
    pub unread: Vec<(PathBuf, String)>,
}

/// Mirror entries at one normalized path, which hydrate drops so the listed paths at or under it
/// refetch: twin spellings, or a lone entry of the wrong kind. Of twin spellings it keeps the
/// member the listing spells exactly, when that member has the right kind; a kept member is
/// checked for a dirty file only on strict boots. Only detection builds one, so a group handed to
/// the drop is always one it validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwinSpellings {
    /// The normalized mirror-relative path the members spell.
    path: String,
    /// The kept member's raw path relative to the mirror root.
    kept: Option<PathBuf>,
    /// Each member to drop, as a raw path relative to the mirror root.
    members: Vec<PathBuf>,
}

impl TwinSpellings {
    /// The normalized mirror-relative path the members spell.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// An entry's `(device, inode)`, without following a final link.
fn entry_identity(path: &Path) -> io::Result<(u64, u64)> {
    let metadata = path.symlink_metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

/// Logs a warning when the mirror root's volume folds case. Case-only name clashes are not
/// supported there. Never fails: a probe failure is logged too.
pub(crate) fn warn_if_mirror_folds_case(root: &Path) {
    match folds_case(root) {
        Ok(false) => {}
        Ok(true) => tracing::warn!(
            "the mirror at '{}' is on a case-insensitive volume; case-only name clashes (such as 'Guide.md' and 'guide.md') are unsupported there. Keep DATA_DIR on a case-sensitive volume",
            root.display()
        ),
        Err(error) => tracing::warn!(
            "could not check whether the mirror at '{}' is on a case-insensitive volume ({error})",
            root.display()
        ),
    }
}

/// Whether a lowercased name reaches the same entry as its mixed-case original in `root`.
fn folds_case(root: &Path) -> io::Result<bool> {
    // The uppercase prefix keeps the name mixed-case whatever the random suffix is, and the dot
    // keeps a crash leftover out of scans. The file is removed on drop.
    let probe = tempfile::Builder::new()
        .prefix(".pbCaseProbe")
        .tempfile_in(root)?;
    let Some(name) = probe.path().file_name() else {
        return Ok(false);
    };
    match entry_identity(&root.join(name.to_ascii_lowercase())) {
        Ok(lowered) => Ok(lowered == entry_identity(probe.path())?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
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
        // Every eligible key, before deduplication can hide a second spelling.
        let mut eligible = Vec::new();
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
                eligible.push((relative.to_owned(), path.clone()));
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
        let (spellings, split) = spellings_and_split(&eligible);
        Ok(ObjectGeneration {
            binding: self.binding.clone(),
            listed,
            spellings,
            split,
            rows_at_start: boundary.rows,
            binding_epoch: boundary.binding_epoch,
        })
    }
}

/// Each path a key spells, from its own path up to its top folder, with the raw segment it uses.
/// The key funnel rejects empty segments, so raw and normalized segments align.
fn spelled_paths<'a>(raw: &'a str, path: &TreePath) -> impl Iterator<Item = (TreePath, &'a str)> {
    std::iter::successors(Some(path.clone()), TreePath::parent).zip(raw.rsplit('/'))
}

/// Records every spelling of each folder, and finds the shallowest path that keys spell two ways
/// for different files. A path with two spellings is split exactly when the keys under it name
/// more than one file. A file path two keys spell differently names one file, so only folders,
/// with the file spelling of a path that is both, can split.
fn spellings_and_split(
    keys: &[(String, TreePath)],
) -> (HashMap<TreePath, Vec<String>>, Option<PathSplit>) {
    fn record(spellings: &mut HashMap<TreePath, Vec<String>>, path: TreePath, segment: &str) {
        let known = spellings.entry(path).or_default();
        if !known.iter().any(|spelling| spelling == segment) {
            known.push(segment.to_owned());
        }
    }
    let mut spellings: HashMap<TreePath, Vec<String>> = HashMap::new();
    // A recorded raw folder's ancestors were recorded with it, so each is visited once.
    let mut folders: HashSet<&str> = HashSet::new();
    for (raw, path) in keys {
        let mut prefix = raw.as_str();
        let mut folder = path.parent();
        while let (Some(path), Some((parent, _))) = (folder, prefix.rsplit_once('/')) {
            if !folders.insert(parent) {
                break;
            }
            let segment = parent.rsplit('/').next().unwrap_or(parent);
            folder = path.parent();
            record(&mut spellings, path, segment);
            prefix = parent;
        }
    }
    for (raw, path) in keys {
        if spellings.contains_key(path) {
            record(
                &mut spellings,
                path.clone(),
                raw.rsplit('/').next().unwrap_or(raw),
            );
        }
    }
    for known in spellings.values_mut() {
        known.sort_by(|left, right| RawByteOrder::compare(left, right));
    }
    if spellings.values().all(|known| known.len() < 2) {
        return (spellings, None);
    }
    // (spelling, key, file) for every key under a path with two spellings.
    let mut under: HashMap<TreePath, Vec<(&str, &str, &TreePath)>> = HashMap::new();
    for (raw, path) in keys {
        for (spelled, segment) in spelled_paths(raw, path) {
            if spellings.get(&spelled).is_some_and(|known| known.len() > 1) {
                under.entry(spelled).or_default().push((segment, raw, path));
            }
        }
    }
    let shallowest = under
        .iter()
        .filter(|(_, members)| members.iter().any(|member| member.2 != members[0].2))
        .min_by(|(left, _), (right, _)| {
            left.segments()
                .len()
                .cmp(&right.segments().len())
                .then_with(|| RawByteOrder::compare(&left.value(), &right.value()))
        });
    let split = shallowest.and_then(|(path, members)| {
        let mut members = members.clone();
        members.sort_by(|left, right| RawByteOrder::compare(left.1, right.1));
        let known = &spellings[path];
        let pairs = known
            .iter()
            .enumerate()
            .flat_map(|(at, first)| known[at + 1..].iter().map(move |second| (first, second)));
        // Keys are sorted, so the first match is the smallest key pair for the first spelling
        // pair that names different files.
        pairs
            .flat_map(|(first, second)| {
                let members = &members;
                members
                    .iter()
                    .filter(move |left| left.0 == first)
                    .flat_map(move |left| {
                        members
                            .iter()
                            .filter(move |right| right.0 == second && right.2 != left.2)
                            .map(move |right| (left.1, right.1))
                    })
            })
            .next()
            .map(|(first, second)| PathSplit {
                path: path.clone(),
                keys: (first.to_owned(), second.to_owned()),
            })
    });
    (spellings, split)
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

/// Two bucket keys that spell one normalized path differently and name different files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSplit {
    /// The normalized path spelled two ways.
    pub path: TreePath,
    /// Both keys relative to the prefix, the one under the smaller spelling first.
    pub keys: (String, String),
}

/// The completed LIST and the durable binding boundary captured before it began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectGeneration {
    /// The root binding that this LIST observed.
    pub binding: RootBinding,
    /// Eligible NFC paths in first-seen provider order, with their winning raw entries.
    pub listed: IndexMap<TreePath, MirrorListedEntry>,
    /// Every raw spelling eligible keys give each folder (a proper ancestor of a listed path), and
    /// a listed file at a folder's path, in raw byte order.
    pub spellings: HashMap<TreePath, Vec<String>>,
    /// A path that two keys spell differently for different files, which hydrate refuses.
    pub split: Option<PathSplit>,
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

fn remove_stale_nfc_siblings(target: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
        return Ok(());
    };
    let name = compat::decode_to_string(name.as_encoded_bytes());
    let want_nfc = Nfc::normalize(&name);
    for entry in fs::read_dir(parent).map_err(|error| path_io(parent, None, error))? {
        // An iteration failure is IO just like a failure to open the directory.
        let entry = entry.map_err(|error| path_io(parent, None, error))?;
        // Compare decoded names for normalization first, so unrelated entries cost no stat,
        // then delete using the original OS name.
        let candidate = compat::decode_to_string(entry.file_name().as_encoded_bytes());
        if Nfc::normalize(&candidate) != want_nfc {
            continue;
        }
        let path = entry.path();
        if path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
        {
            continue;
        }
        remove_sibling(&path, target, &candidate, &name)?;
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

/// Deletes the entry, treating a path with a non-directory parent as already absent: nothing can
/// exist below a file.
fn delete_if_exists(path: &Path) -> io::Result<()> {
    match delete_entry(path) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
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
    use plainbase_domain::content::PercentCoding;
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

    const CAFE_COMPOSED: &str = "caf\u{e9}";
    const CAFE_DECOMPOSED: &str = "cafe\u{301}";

    /// Lists `keys` under `prefix/` in one page and returns the generation and its warnings.
    fn list_keys(keys: &[&str]) -> (ObjectGeneration, Vec<String>) {
        let mut listed = None;
        let warnings = Warnings::default();
        with_mirror(&RealFileAtomics, |files| {
            let binding = RootBinding::new("endpoint|bucket|prefix/");
            let lister = ObjectBucketLister::new("prefix/", &binding, &files);
            warnings.capture(|| {
                listed = Some(
                    lister
                        .list_generation(empty_rows, |_, _| {
                            Ok(list_page(
                                keys.iter().map(|key| {
                                    let wire =
                                        PercentCoding::encode_segment(&format!("prefix/{key}"));
                                    listed_entry(&wire, "etag", None)
                                }),
                                None,
                            ))
                        })
                        .unwrap(),
                );
            });
        });
        let warnings = warnings.0.lock().unwrap().clone();
        (listed.unwrap(), warnings)
    }

    fn split_of(path: &str, first: &str, second: &str) -> Option<PathSplit> {
        Some(PathSplit {
            path: TreePath::require(path).unwrap(),
            keys: (first.to_owned(), second.to_owned()),
        })
    }

    #[test]
    fn a_listing_that_spells_one_folder_two_ways_for_different_files_is_split() {
        let (generation, _) = list_keys(&["caf\u{e9}/a.md", "cafe\u{301}/b.md"]);
        assert_eq!(
            generation.split,
            split_of("caf\u{e9}", "cafe\u{301}/b.md", "caf\u{e9}/a.md")
        );
    }

    #[test]
    fn a_duplicate_key_cannot_hide_a_split_in_either_list_order() {
        let mut keys = vec!["cafe\u{301}/a.md", "cafe\u{301}/b.md", "caf\u{e9}/b.md"];
        for _ in 0..2 {
            let (generation, _) = list_keys(&keys);
            assert_eq!(
                generation.split,
                split_of("caf\u{e9}", "cafe\u{301}/a.md", "caf\u{e9}/b.md"),
                "{keys:?}"
            );
            keys.reverse();
        }
    }

    #[test]
    fn a_split_below_the_root_names_the_inner_folder() {
        let (generation, _) = list_keys(&["a/caf\u{e9}/x.md", "a/cafe\u{301}/y.md"]);
        assert_eq!(
            generation.split,
            split_of("a/caf\u{e9}", "a/cafe\u{301}/y.md", "a/caf\u{e9}/x.md")
        );
    }

    #[test]
    fn one_file_under_two_spellings_is_tolerated_but_recorded() {
        let (generation, warnings) = list_keys(&["caf\u{e9}/b.md", "cafe\u{301}/b.md"]);
        assert_eq!(generation.split, None);
        assert_eq!(
            generation
                .spellings
                .get(&TreePath::require(CAFE_COMPOSED).unwrap()),
            Some(&vec![CAFE_DECOMPOSED.to_owned(), CAFE_COMPOSED.to_owned()])
        );
        assert_eq!(
            generation
                .spellings
                .get(&TreePath::require("caf\u{e9}/b.md").unwrap()),
            None
        );
        assert_eq!(
            warnings,
            [
                "NFC key collision at 'caf\u{e9}/b.md': winner raw='cafe\u{301}/b.md', loser raw='caf\u{e9}/b.md'"
            ]
        );
    }

    #[test]
    fn a_split_reports_the_first_spelling_pair_that_names_different_files() {
        let mut keys = vec!["A\u{30A}/a.md", "\u{C5}/a.md", "\u{212B}/b.md"];
        for _ in 0..2 {
            let (generation, _) = list_keys(&keys);
            assert_eq!(
                generation.split,
                split_of("\u{C5}", "A\u{30A}/a.md", "\u{212B}/b.md"),
                "{keys:?}"
            );
            keys.reverse();
        }
    }

    #[test]
    fn a_file_and_a_folder_spelled_differently_are_a_split() {
        let (generation, _) = list_keys(&["caf\u{e9}.md", "cafe\u{301}.md/x.md"]);
        assert_eq!(
            generation.split,
            split_of("caf\u{e9}.md", "cafe\u{301}.md/x.md", "caf\u{e9}.md")
        );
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
                let result = files.write_raw("page.md", b"new");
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
            let error = files.write_raw("../outside.md", b"outside").unwrap_err();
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

            files.write_raw(decomposed, b"raw content").unwrap();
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
            files.write_raw("link.md", b"replacement").unwrap();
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
                let error = files.write_raw(key, b"escaped").unwrap_err();
                assert_eq!(
                    error.to_string(),
                    format!("mirror key '{key}' resolves through a symlinked directory")
                );
            }
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        });
    }

    #[test]
    fn a_sweep_keeps_same_file_aliases_and_removes_every_distinct_stale_spelling() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "éá.md";
            let decomposed = "e\u{301}a\u{301}.md";
            let mixed = "éa\u{301}.md";
            fs::write(files.root.join(decomposed), b"stale NFD").unwrap();
            let names_alias = files.root.join(composed).exists();
            if !names_alias {
                fs::write(files.root.join(mixed), b"stale mixed").unwrap();
            }
            files.write_raw(composed, b"fresh").unwrap();
            assert_eq!(fs::read(files.root.join(composed)).unwrap(), b"fresh");
            assert_eq!(files.root.join(decomposed).exists(), names_alias);
            assert_eq!(files.root.join(mixed).exists(), names_alias);
            assert!(mirror_temps(files.root).is_empty());
        });
    }

    #[test]
    fn a_sweep_removes_a_distinct_sibling_when_replacing_an_existing_target() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "réunion.md";
            let target = files.root.join(composed);
            let sibling = files.root.join("re\u{301}union.md");
            fs::write(&target, b"previous").unwrap();
            let names_alias = sibling.exists();
            if !names_alias {
                fs::write(&sibling, b"stale sibling").unwrap();
            }

            files.write_raw(composed, b"replacement").unwrap();

            assert_eq!(fs::read(target).unwrap(), b"replacement");
            assert_eq!(sibling.exists(), names_alias);
        });
    }

    #[test]
    fn a_write_beside_an_equivalent_directory_refuses() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "éá.md";
            let decomposed = files.root.join("e\u{301}a\u{301}.md");
            fs::create_dir(&decomposed).unwrap();
            if files.root.join(composed).exists() {
                // There is no distinct equivalent directory on this volume. A replacement must fail.
                assert!(matches!(
                    files.write_raw(composed, b"new"),
                    Err(MirrorWriteError::Io(_))
                ));
                assert!(decomposed.is_dir());
            } else {
                assert!(matches!(
                    files.write_raw(composed, b"targeted"),
                    Err(MirrorWriteError::ObjectStore(_))
                ));
                assert!(decomposed.is_dir());
                assert_eq!(
                    files
                        .root
                        .join(composed)
                        .symlink_metadata()
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::NotFound
                );
            }
        });
    }

    #[test]
    fn a_mirror_write_refuses_to_add_a_second_folder_spelling() {
        with_mirror(&RealFileAtomics, |files| {
            fs::create_dir(files.root.join("cafe\u{301}")).unwrap();
            if files.root.join("caf\u{e9}").exists() {
                eprintln!("skipping NFC twin assertion: this filesystem folds NFC and NFD names");
                return;
            }

            let result = files.write_raw("caf\u{e9}/b.md", b"b");

            let Err(MirrorWriteError::ObjectStore(failure)) = result else {
                panic!("expected a refused write, got {result:?}");
            };
            assert!(failure.message().contains("'cafe\u{301}'"), "{failure}");
            let names: Vec<_> = fs::read_dir(files.root)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(names, ["cafe\u{301}"]);
            assert_eq!(
                fs::read_dir(files.root.join("cafe\u{301}"))
                    .unwrap()
                    .count(),
                0
            );
        });
    }

    #[test]
    fn other_spelling_reports_only_a_differently_spelled_missing_component() {
        with_mirror(&RealFileAtomics, |files| {
            fs::create_dir_all(files.root.join("docs/cafe\u{301}")).unwrap();
            fs::write(files.root.join("docs/cafe\u{301}/a.md"), b"a").unwrap();
            fs::write(files.root.join("re\u{301}sume\u{301}.md"), b"leaf").unwrap();
            fs::write(files.root.join("file.md"), b"file").unwrap();

            assert_eq!(files.other_spelling("docs/cafe\u{301}/a.md").unwrap(), None);
            assert_eq!(files.other_spelling("docs/new.md").unwrap(), None);
            assert_eq!(files.other_spelling("r\u{e9}sum\u{e9}.md").unwrap(), None);
            assert!(files.other_spelling("file.md/x.md").is_err());
            if files.root.join("docs/caf\u{e9}").exists() {
                eprintln!("skipping NFC twin assertion: this filesystem folds NFC and NFD names");
            } else {
                assert_eq!(
                    files.other_spelling("docs/caf\u{e9}/b.md").unwrap(),
                    Some(PathBuf::from("docs/cafe\u{301}"))
                );
            }

            fs::remove_dir_all(files.root).unwrap();
            assert_eq!(files.other_spelling("docs/caf\u{e9}/b.md").unwrap(), None);
        });
    }

    #[test]
    fn a_sweep_unlinks_a_distinct_symlink_to_a_directory() {
        with_mirror(&RealFileAtomics, |files| {
            let composed = "éá.md";
            let mixed = files.root.join("éa\u{301}.md");
            let referent = files.root.join("keep");
            fs::create_dir(&referent).unwrap();
            symlink(&referent, &mixed).unwrap();
            if files.root.join(composed).symlink_metadata().is_ok() {
                eprintln!("skipping NFC twin assertion: this filesystem folds NFC and NFD names");
                return;
            }

            files.write_raw(composed, b"new").unwrap();

            assert_eq!(
                mixed.symlink_metadata().unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
            assert!(referent.is_dir());
            assert_eq!(fs::read(files.root.join(composed)).unwrap(), b"new");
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
                files.write_raw(composed, b"replacement").unwrap();
            } else {
                for _ in 0..2 {
                    let error = files.write_raw(composed, b"replacement").unwrap_err();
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
                files.write_raw(composed, b"replacement").unwrap();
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
            files.write_raw(raw, b"raw").unwrap();
            files.write_raw("retained/other.md", b"other").unwrap();
            files.write_raw(&sidecar, b"title: Retained\n").unwrap();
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
            files.write_raw("nested/only.md", b"only file").unwrap();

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
    fn the_case_probe_warns_once_and_returns_when_it_cannot_run() {
        let dir = tempfile::tempdir().unwrap();
        // A regular file as the root makes the probe's temp file fail with ENOTDIR, even for root.
        let root = dir.path().join("not-a-directory");
        fs::write(&root, b"file").unwrap();

        let warnings = Warnings::default();
        warnings.capture(|| warn_if_mirror_folds_case(&root));

        let warnings = warnings.0.lock().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("could not check"), "{}", warnings[0]);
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
                    remove_stale_nfc_siblings,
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
