//! Read-only gates a page create must pass before anything is written to a local root.

use std::collections::VecDeque;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plainbase_domain::compat;
use plainbase_domain::content::{ContentPathPolicy, Nfc, TreePath};

use crate::{FOLDER_META_NAME, GlobError, IgnoreGlob, IgnoreRules, absolute_normalized};

/// Read-only checks shared by local writes and remote authorities' local mirrors.
/// Refusal has no filesystem side effects; callers create missing directories only after all gates pass.
#[derive(Debug)]
pub struct CreateGates {
    root: PathBuf,
    ignore_rules: IgnoreRules,
    // The effective strict descendants must be shared with scan/watch. An ancestor DATA_DIR is legal.
    excluded_dirs: Vec<PathBuf>,
    policy: Arc<ContentPathPolicy>,
}

/// Deepest existing parent, contiguous missing NFC tail, and an occupied-by-file flag.
/// The tail is contiguous because nothing can exist beneath a missing directory. A file holding a
/// segment makes the create report that the page exists, since a page cannot be created under a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentResolution {
    pub existing_prefix: PathBuf,
    pub missing: Vec<String>,
    pub occupied_by_file: bool,
}

impl CreateGates {
    pub fn new(root: PathBuf, ignore_rules: IgnoreRules, excluded_dirs: Vec<PathBuf>) -> Self {
        Self::with_policy(
            root,
            ignore_rules,
            excluded_dirs,
            Arc::new(ContentPathPolicy::legacy()),
        )
    }

    pub fn with_policy(
        root: PathBuf,
        ignore_rules: IgnoreRules,
        excluded_dirs: Vec<PathBuf>,
        policy: Arc<ContentPathPolicy>,
    ) -> Self {
        Self {
            root,
            ignore_rules,
            excluded_dirs,
            policy,
        }
    }

    /// Reuses raw-named NFC-equivalent parents instead of creating a duplicate invisible to scan.
    pub fn resolve_parent(&self, path: &TreePath) -> ParentResolution {
        let mut dir = self.root.clone();
        let segments = &path.segments()[..path.segments().len() - 1];
        for (index, segment) in segments.iter().enumerate() {
            let Some(existing) = self.nfc_equivalent_child(&dir, segment) else {
                return ParentResolution {
                    existing_prefix: dir,
                    missing: segments[index..].to_vec(),
                    occupied_by_file: false,
                };
            };
            if !is_directory_no_follow(&existing) {
                return ParentResolution {
                    existing_prefix: dir,
                    missing: Vec::new(),
                    occupied_by_file: true,
                };
            }
            dir = existing;
        }
        ParentResolution {
            existing_prefix: dir,
            missing: Vec::new(),
            occupied_by_file: false,
        }
    }

    /// Refuses a path that can never name content. Fails closed: a real path that cannot be resolved
    /// beneath a live root is not contained.
    #[must_use]
    pub fn rejection_reason(&self, path: &TreePath, target: &Path) -> Option<String> {
        self.access_rejection_reason(path, target, false)
    }

    /// Shared policy for reads, stats, metadata and compare-and-swap targets.
    #[must_use]
    pub fn access_rejection_reason(
        &self,
        path: &TreePath,
        target: &Path,
        is_directory: bool,
    ) -> Option<String> {
        if let Some(reason) = self.scan_skipped_segment_reason(path, is_directory) {
            return Some(reason);
        }
        if is_directory && target.is_symlink() {
            return Some(
                "an indexed directory became a symlink (links are not content)".to_owned(),
            );
        }
        let parent = target.parent();
        if parent
            .and_then(|parent| absolute_normalized(parent).ok())
            .is_some_and(|parent| {
                self.excluded_dirs
                    .iter()
                    .any(|excluded| parent.starts_with(excluded))
            })
        {
            return Some("target lies under an excluded subtree (DATA_DIR)".to_owned());
        }
        // A missing/unreadable root is retryable, not a permanent path-policy failure.
        // The owning store reclassifies the ensuing IO failure as root unavailability.
        let root_real = self.root.canonicalize().ok()?;
        if let Some(reason) = self.existing_ancestor_reason(parent) {
            return Some(reason.to_owned());
        }
        let Some(effective) = effective_path(target, &root_real) else {
            return Some("the target's effective on-disk path could not be resolved".to_owned());
        };
        if effective == *path {
            None
        } else {
            self.scan_skipped_segment_reason(&effective, is_directory)
        }
    }

    #[must_use]
    fn scan_skipped_segment_reason(
        &self,
        path: &TreePath,
        leaf_is_directory: bool,
    ) -> Option<String> {
        let mut value = String::new();
        for (index, segment) in path.segments().iter().enumerate() {
            if !value.is_empty() {
                value.push('/');
            }
            value.push_str(segment);
            // Every prefix of a TreePath is itself valid; use the shared constructor for NFC.
            let relative = TreePath::of(&value)?;
            let allowed = if index == path.segments().len() - 1 && !leaf_is_directory {
                self.policy.allows_file(&relative)
            } else {
                self.policy.may_traverse(Some(&relative))
            };
            // The same name predicate filters scan candidates, preventing creates scan would discard.
            if !allowed || self.is_scan_skipped_name(segment, &value) {
                return Some(format!(
                    "segment '{segment}' is excluded by the root content policy"
                ));
            }
        }
        None
    }

    #[must_use]
    pub(crate) fn existing_ancestor_reason(&self, parent: Option<&Path>) -> Option<&'static str> {
        let mut nearest_existing = None;
        let mut ancestor = parent;
        // Inspect only the root and its descendants. The first existing ancestor supplies real containment.
        while let Some(path) = ancestor.filter(|path| path.starts_with(&self.root)) {
            if path.symlink_metadata().is_ok() {
                // A symlinked ancestor would let a create write through it into a tree the scan never
                // enters, even when the link points inside the root.
                if path != self.root && path.is_symlink() {
                    return Some(
                        "an existing ancestor directory is a symlink (links are not content)",
                    );
                }
                // A file in a parent position is a permanent client error, not retryable unreadability.
                if path != self.root && !is_directory_no_follow(path) {
                    return Some("an existing ancestor path is a file, not a directory");
                }
                if nearest_existing.is_none() {
                    nearest_existing = Some(path);
                }
            }
            if path == self.root {
                break;
            }
            ancestor = path.parent();
        }
        nearest_existing
            .filter(|path| !is_within_root(&self.root, path))
            .map(|_| "the target resolves outside the content root")
    }

    /// A non-NFC sibling the scan has not seen yet would collide with this create under NFC.
    /// An unreadable/missing parent yields false; the later exclusive create decides the outcome.
    #[must_use]
    pub fn nfc_equivalent_sibling_exists(&self, target: &Path) -> bool {
        let Some(parent) = target.parent() else {
            return false;
        };
        let Some(name) = target.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        let want = Nfc::normalize(name);
        with_directory_stream(parent, |entries| {
            for entry in entries {
                let entry = entry?;
                if entry.file_name().is_some_and(|name| {
                    Nfc::normalize(&compat::decode_to_string(name.as_bytes())) == want
                }) {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .unwrap_or(false)
    }

    #[must_use]
    fn nfc_equivalent_child(&self, dir: &Path, segment: &str) -> Option<PathBuf> {
        let prefix =
            compat::decode_to_string(dir.strip_prefix(&self.root).ok()?.as_os_str().as_bytes());
        with_directory_stream(dir, |entries| {
            let mut winner: Option<PathBuf> = None;
            for entry in entries {
                let child = entry?;
                let Some(name) = child.file_name() else {
                    continue;
                };
                let name = compat::decode_to_string(name.as_bytes());
                if Nfc::normalize(&name) == segment && self.is_scan_eligible(&child, &prefix)
                    // Unsigned raw filename bytes choose the same collision winner as scan, without
                    // allocating comparison keys. A loser subtree must never receive a new page.
                    && winner.as_ref().is_none_or(|old| child.file_name() < old.file_name())
                {
                    winner = Some(child);
                }
            }
            Ok(winner)
        })
        .ok()
        .flatten()
    }

    #[must_use]
    fn is_scan_skipped_name(&self, name: &str, relative_path: &str) -> bool {
        // Callers supply validated TreePaths or real filenames, so NUL is impossible.
        name == FOLDER_META_NAME
            || self
                .ignore_rules
                .is_glob_ignored(relative_path)
                .unwrap_or(false)
    }

    #[must_use]
    fn is_scan_eligible(&self, child: &Path, dir_prefix: &str) -> bool {
        let Some(name) = child.file_name() else {
            return false;
        };
        let name = compat::decode_to_string(name.as_bytes());
        let relative = if dir_prefix.is_empty() {
            name.clone()
        } else {
            format!("{dir_prefix}/{name}")
        };
        let Some(tree_path) = TreePath::of(&relative) else {
            return false;
        };
        if self.is_scan_skipped_name(&name, &relative)
            || absolute_normalized(child).is_ok_and(|path| self.excluded_dirs.contains(&path))
            || child.is_symlink()
        {
            return false;
        }
        if is_directory_no_follow(child) {
            self.policy.may_traverse(Some(&tree_path))
        } else {
            self.policy.allows_file(&tree_path)
        }
    }
}

#[must_use]
fn is_directory_no_follow(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
}

#[must_use]
fn effective_path(target: &Path, root_real: &Path) -> Option<TreePath> {
    let mut missing = VecDeque::new();
    let mut existing = Some(target);
    while let Some(path) = existing.filter(|path| path.symlink_metadata().is_err()) {
        if let Some(name) = path.file_name() {
            missing.push_front(name);
        }
        existing = path.parent();
    }
    let mut physical = existing?.canonicalize().ok()?;
    for segment in missing {
        physical.push(segment);
    }
    TreePath::of(&compat::decode_to_string(
        physical
            .strip_prefix(root_real)
            .ok()?
            .as_os_str()
            .as_bytes(),
    ))
}

/// Resolves both paths to catch symlink swaps after scan; missing or unreadable paths fail closed.
#[must_use]
pub fn is_within_root(root: &Path, target: &Path) -> bool {
    target
        .canonicalize()
        .and_then(|target| root.canonicalize().map(|root| target.starts_with(root)))
        .unwrap_or(false)
}

/// All directory faults, including mid-iteration faults, remain ordinary IO errors.
/// Dropping the iterator closes the directory even when the body returns early or fails.
pub fn with_directory_stream<T>(
    dir: &Path,
    body: impl FnOnce(&mut dyn Iterator<Item = io::Result<PathBuf>>) -> io::Result<T>,
) -> io::Result<T> {
    let mut entries = std::fs::read_dir(dir)?.map(|entry| entry.map(|entry| entry.path()));
    body(&mut entries)
}

#[derive(Debug, thiserror::Error)]
pub enum DirectoryStreamError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Glob(#[from] GlobError),
}

/// Glob-filtered directory iteration for recovery cleanup, matching child names only.
pub fn with_directory_stream_glob<T>(
    dir: &Path,
    glob: &str,
    body: impl FnOnce(&mut dyn Iterator<Item = io::Result<PathBuf>>) -> io::Result<T>,
) -> Result<T, DirectoryStreamError> {
    let matcher = IgnoreGlob::new(glob)?;
    Ok(with_directory_stream(dir, |entries| {
        let mut filtered = entries.filter_map(|entry| match entry {
            Err(error) => Some(Err(error)),
            Ok(path) => path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| matcher.matches(name).unwrap_or(false))
                .then_some(Ok(path)),
        });
        body(&mut filtered)
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn gates(root: &Path) -> CreateGates {
        CreateGates::new(root.to_owned(), IgnoreRules::default(), Vec::new())
    }
    fn path(value: &str) -> TreePath {
        TreePath::require(value).unwrap()
    }

    #[test]
    fn resolve_parent_reports_the_existing_prefix_missing_tail_without_creating_anything() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("a")).unwrap();
        let resolution = gates(root.path()).resolve_parent(&path("a/b/c/page.md"));
        assert_eq!(resolution.existing_prefix, root.path().join("a"));
        assert_eq!(resolution.missing, vec!["b", "c"]);
        assert!(!resolution.occupied_by_file);
        assert!(!root.path().join("a/b").exists());
    }

    #[test]
    fn an_unavailable_root_is_deferred_to_the_store_root_loss_classifier() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("gone");
        assert_eq!(
            gates(&root).rejection_reason(&path("page.md"), &root.join("page.md")),
            None
        );
        assert!(!root.exists());
    }

    #[test]
    fn gates_reject_with_exact_text_and_leave_missing_parents_untouched() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("real")).unwrap();
        fs::create_dir(root.path().join("state")).unwrap();
        fs::write(root.path().join("a"), "a file, not a dir").unwrap();
        fs::write(root.path().join(".private.md"), "private").unwrap();
        symlink(root.path().join("real"), root.path().join("link")).unwrap();
        symlink(root.path().join("missing"), root.path().join("dangling.md")).unwrap();
        symlink(root.path().join(".private.md"), root.path().join("leaf.md")).unwrap();
        let gates = CreateGates::new(
            root.path().to_owned(),
            IgnoreRules::new(vec!["archive".to_owned()]).unwrap(),
            vec![root.path().join("state")],
        );
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/create-gates/rejections.tsv"
        ));
        let mut count = 0;
        for line in data.lines().filter(|line| !line.starts_with('#')) {
            count += 1;
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(
                gates
                    .access_rejection_reason(
                        &path(fields[0]),
                        &root.path().join(fields[0]),
                        fields[1] == "true"
                    )
                    .as_deref(),
                Some(fields[2]),
                "{line}"
            );
        }
        assert_eq!(count, 9);
        assert!(!root.path().join("new").exists());
        assert!(!root.path().join("real/page.md").exists());
        assert_eq!(
            fs::read_to_string(root.path().join("a")).unwrap(),
            "a file, not a dir"
        );
        assert!(gates.resolve_parent(&path("a/page.md")).occupied_by_file);
    }

    #[test]
    fn symlinked_parent_is_rejected_even_when_it_points_inside_the_root() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("real")).unwrap();
        symlink(root.path().join("real"), root.path().join("alias")).unwrap();
        assert_eq!(
            gates(root.path())
                .rejection_reason(&path("alias/page.md"), &root.path().join("alias/page.md"))
                .as_deref(),
            Some("an existing ancestor directory is a symlink (links are not content)")
        );
        assert!(!root.path().join("real/page.md").exists());
    }

    #[test]
    fn nfc_parent_reuses_the_raw_name_and_scan_collision_winner() {
        let root = tempfile::tempdir().unwrap();
        let nfd = root.path().join("cafe\u{301}");
        fs::create_dir(&nfd).unwrap();
        let gates = gates(root.path());
        let resolution = gates.resolve_parent(&path("café/new/page.md"));
        let actual = fs::read_dir(root.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(resolution.existing_prefix, actual);
        assert_eq!(resolution.missing, vec!["new"]);
        assert!(!resolution.occupied_by_file);
        assert!(gates.nfc_equivalent_sibling_exists(&root.path().join("café")));
        assert!(!gates.nfc_equivalent_sibling_exists(&root.path().join("different")));
        assert!(!gates.nfc_equivalent_sibling_exists(&root.path().join("absent/file")));
        let nfc = root.path().join("café");
        match fs::create_dir(&nfc) {
            Ok(()) => {
                // Both spellings coexist only on byte-preserving filesystems; the decomposed bytes sort first.
                assert_eq!(
                    gates.resolve_parent(&path("café/page.md")).existing_prefix,
                    nfd
                );
                fs::remove_dir(&nfd).unwrap();
                fs::write(&nfd, "occupied").unwrap();
                assert!(gates.resolve_parent(&path("café/page.md")).occupied_by_file);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                assert_eq!(
                    gates.resolve_parent(&path("café/page.md")).existing_prefix,
                    actual
                );
            }
            Err(error) => panic!("cannot create collision fixture: {error}"),
        }
        assert!(!root.path().join("café/new").exists());
    }

    #[test]
    fn parent_resolution_filters_symlinks_exclusions_and_undecodable_names() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), root.path().join("linked")).unwrap();
        fs::create_dir(root.path().join("state")).unwrap();
        fs::create_dir(root.path().join("ignored")).unwrap();
        let gates = CreateGates::new(
            root.path().to_owned(),
            IgnoreRules::new(vec!["ignored".to_owned()]).unwrap(),
            vec![root.path().join("state")],
        );
        assert_eq!(
            gates.resolve_parent(&path("linked/page.md")).missing,
            vec!["linked"]
        );
        assert_eq!(
            gates.resolve_parent(&path("state/page.md")).missing,
            vec!["state"]
        );
        assert_eq!(
            gates.resolve_parent(&path("ignored/page.md")).missing,
            vec!["ignored"]
        );
        assert_eq!(gates.resolve_parent(&path("�/page.md")).missing, vec!["�"]);
        assert_eq!(
            gates.resolve_parent(&path("page.md")).existing_prefix,
            root.path()
        );
        assert!(!is_within_root(root.path(), &root.path().join("linked")));
    }

    // APFS refuses undecodable UTF-8 filenames; byte-preserving Unix filesystems can expose them.
    #[cfg(target_os = "linux")]
    #[test]
    fn undecodable_parent_names_are_reused_with_the_replacement_character_spelling() {
        use std::os::unix::ffi::OsStringExt;
        let root = tempfile::tempdir().unwrap();
        let corpus = include_str!("../tests/fixtures/store-read/undecodable.hex");
        assert_eq!(corpus.lines().count(), 1);
        let raw = u8::from_str_radix(corpus.trim(), 16).unwrap();
        let parent = root.path().join(std::ffi::OsString::from_vec(vec![raw]));
        fs::create_dir(&parent).unwrap();
        let gates = gates(root.path());
        let resolved = gates.resolve_parent(&path("�/page.md"));
        assert_eq!(resolved.existing_prefix, parent);
        assert!(resolved.missing.is_empty());
        assert!(gates.nfc_equivalent_sibling_exists(&root.path().join("�")));
    }

    #[test]
    fn effective_paths_use_the_replacement_character_spelling_for_undecodable_components() {
        use std::os::unix::ffi::OsStringExt;
        let corpus = include_str!("../tests/fixtures/store-read/undecodable.hex");
        assert_eq!(corpus.lines().count(), 1);
        let root = tempfile::tempdir().unwrap();
        let raw = corpus
            .trim()
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let target = root
            .path()
            .join(std::ffi::OsString::from_vec(raw))
            .join("page.md");
        assert_eq!(
            effective_path(&target, &root.path().canonicalize().unwrap()),
            Some(path("�/page.md"))
        );
    }

    #[test]
    fn a_symlinked_root_is_legal_and_ancestor_data_dir_does_not_exclude_all_content() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("content");
        fs::create_dir(&real).unwrap();
        let alias = base.path().join("alias");
        symlink(&real, &alias).unwrap();
        let exclusions =
            crate::effective_excluded_directories(&alias, &[base.path().to_owned()]).unwrap();
        assert!(exclusions.is_empty());
        let gates = CreateGates::new(alias.clone(), IgnoreRules::default(), exclusions);
        assert_eq!(
            gates.rejection_reason(&path("new/page.md"), &alias.join("new/page.md")),
            None
        );
        assert!(is_within_root(&alias, &real));
        assert!(!is_within_root(&alias, &alias.join("missing")));
    }

    #[test]
    fn case_alias_and_bounded_directory_access_use_the_shared_policy() {
        use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("secret")).unwrap();
        let mut config = Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: root.path().to_owned(),
            },
            true,
            HistoryMode::Off,
        );
        config.excludes = vec!["secret/**".to_owned()];
        let policy = Arc::new(
            crate::local_content_path_policy(&config, root.path(), &IgnoreRules::default(), &[])
                .unwrap(),
        );
        let gated = CreateGates::with_policy(
            root.path().to_owned(),
            IgnoreRules::default(),
            Vec::new(),
            policy,
        );
        if root.path().join("SECRET").exists() {
            assert!(
                gated
                    .rejection_reason(
                        &path("SECRET/new/page.md"),
                        &root.path().join("SECRET/new/page.md")
                    )
                    .is_some()
            );
            assert!(!root.path().join("secret/new").exists());
        }
        config.includes = Some(vec!["*.md".to_owned()]);
        let policy = Arc::new(
            crate::local_content_path_policy(&config, root.path(), &IgnoreRules::default(), &[])
                .unwrap(),
        );
        let gated = CreateGates::with_policy(
            root.path().to_owned(),
            IgnoreRules::default(),
            Vec::new(),
            policy,
        );
        assert!(
            gated
                .access_rejection_reason(&path("new"), &root.path().join("new"), true)
                .is_some()
        );
        assert_eq!(
            gated.rejection_reason(&path("README.md"), &root.path().join("README.md")),
            None
        );
    }

    #[test]
    fn directory_streams_keep_io_failures_typed_and_filter_only_child_names() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("a.md"), "a").unwrap();
        fs::write(root.path().join("b.txt"), "b").unwrap();
        let entries = with_directory_stream_glob(root.path(), "*.md", |entries| {
            entries.collect::<io::Result<Vec<_>>>()
        })
        .unwrap();
        assert_eq!(entries, vec![root.path().join("a.md")]);
        let error = with_directory_stream(root.path(), |_| {
            Err::<(), _>(io::Error::other("iteration failed"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "iteration failed");
        assert_eq!(
            with_directory_stream(&root.path().join("gone"), |_| Ok(()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(matches!(
            with_directory_stream_glob(root.path(), "[", |_| Ok(())),
            Err(DirectoryStreamError::Glob(_))
        ));
    }
}
