//! Port of `server/src/main/kotlin/com/plainbase/frameworks/filesystem/LocalContentStore.kt`.

mod write;

use std::path::Path;
use std::sync::Mutex;

/// Shared by scan and create gates so metadata sidecars never become content candidates.
pub const FOLDER_META_NAME: &str = "_folder.yaml";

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
    let bound = Mutex::new(root_file_key(root));
    move |path| {
        if !root_is_traversable(path) {
            return false;
        }
        let Some(now) = root_file_key(path) else {
            return true;
        };
        let captured = *bound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if captured == Some(now) {
            return true;
        }
        if captured.is_none() {
            let mut current = bound
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if current.is_none() {
                *current = Some(now);
            }
            return true;
        }
        // Only a changed tree pays for a directory read. Any entry counts, even ignored tooling state.
        if is_blank(path) {
            return false;
        }
        let rebound = {
            let mut current = bound
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *current == captured {
                *current = Some(now);
                true
            } else {
                false
            }
        };
        // Notify outside the lock; only the comparison winner announces the new observation universe.
        if rebound {
            on_rebind();
        }
        true
    }
}

/// Any entry means populated, including ignored entries; an unreadable directory is never blank.
/// Mirrors use this too, where blankness is stronger evidence than for an ordinary content root.
#[must_use]
pub fn is_blank(path: &Path) -> bool {
    crate::with_directory_stream(path, |entries| match entries.next() {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(error)) => Err(error),
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
