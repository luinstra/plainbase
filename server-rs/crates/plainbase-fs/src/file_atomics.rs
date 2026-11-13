//! Port of `server/src/main/kotlin/com/plainbase/frameworks/filesystem/FileAtomics.kt`.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

/// Filesystem-dependent primitives, injectable so the content adapter's exotic-filesystem
/// fallbacks can be tested deterministically. This is an adapter seam, not a domain port;
/// it is public because the adapter's public constructor accepts it.
pub trait FileAtomics: Send + Sync {
    /// Creates a hard link without replacing an existing destination.
    fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()>;
    /// Renames the source over the target, returning cross-device failures without copying.
    fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()>;
    /// Copies the source over the target, following source symlinks and replacing target symlinks.
    fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()>;

    /// A rename survives process death but can still publish zero bytes after host death.
    /// Force both the file's bytes and the parent's entries: neither substitutes for the other.
    /// The caller treats a temp-file failure as fatal and a parent failure as uncertain rename
    /// durability, since the file is already visible (and Windows cannot open directory channels).
    fn fsync(&self, path: &Path) -> io::Result<()>;
}

impl std::fmt::Debug for dyn FileAtomics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileAtomics").finish_non_exhaustive()
    }
}

/// Filesystem primitives backed by the host's Unix file operations.
#[derive(Debug, Clone, Copy)]
pub struct RealFileAtomics;

impl FileAtomics for RealFileAtomics {
    // The content store handles AlreadyExists as Exists and other filesystem failures with
    // the fail-closed or reserve-then-move fallback. The discussion store propagates
    // AlreadyExists and records a residual before propagating any other failure,
    // so preserve io::Error and its kind.
    // The JVM server uses link(2), which on macOS links the target of a
    // symlinked `existing`; linkat with flags 0 links the symlink itself. Callers pass only the
    // temp file they just wrote.
    fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
        fs::hard_link(existing, link)
    }

    fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
        // Match the JVM server's atomic replacement: rename replaces and
        // reports cross-device failure instead of silently copying non-atomically.
        // Only EXDEV maps to ErrorKind::CrossesDevices. The content store, managed-roots file,
        // mirror state and object-mirror support use that error for their copy fallback;
        // the discussion store treats it as a failed write. Other errors must not trigger copying.
        fs::rename(source, target)
    }

    // The content store maps I/O failures to Unreadable, the managed-roots file restores
    // its backup, and mirror state logs the failure.
    fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
        let metadata = fs::metadata(source)?;
        // JDK checks access(source, R_OK) before it inspects or unlinks the target, so an
        // unreadable source fails with the target untouched.
        rustix::fs::access(source, rustix::fs::Access::READ_OK)?;
        let target_metadata = match fs::symlink_metadata(target) {
            Ok(target_metadata) => Some(target_metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        // Follow source symlinks but not target symlinks, as the JVM server does. A same-inode
        // copy is a no-op; otherwise unlink the target, preserving any old hardlink's bytes.
        if let Some(target_metadata) = target_metadata {
            if metadata.dev() == target_metadata.dev() && metadata.ino() == target_metadata.ino() {
                return Ok(());
            }
            if target_metadata.is_dir() {
                fs::remove_dir(target)?;
            } else {
                fs::remove_file(target)?;
            }
        }
        // Copy source permissions through the process umask, not the old target's mode,
        // as the JDK does. Copy directories as empty directories, without their children.
        if metadata.is_dir() {
            return fs::DirBuilder::new().mode(metadata.mode()).create(target);
        }
        let mut input = File::open(source)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(metadata.mode())
            .open(target)?;
        if let Err(error) = io::copy(&mut input, &mut output) {
            drop(output);
            let _ = fs::remove_file(target);
            return Err(error);
        }
        Ok(())
    }

    fn fsync(&self, path: &Path) -> io::Result<()> {
        // Files must be writable; directories reject a writable open with EISDIR.
        let file = match OpenOptions::new().write(true).open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::IsADirectory => {
                let directory = File::open(path)?;
                if !directory.metadata()?.is_dir() {
                    return Err(error);
                }
                directory
            }
            Err(error) => return Err(error),
        };
        // Plain fsync(2), as Kotlin's FileChannel.force: on Apple platforms File::sync_all is
        // fcntl(F_FULLFSYNC) with no fallback, which some filesystems refuse.
        Ok(rustix::fs::fsync(&file)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn create_link_hardlinks_the_target_with_the_full_content() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("existing.bin");
        let link = dir.path().join("link.bin");
        fs::write(&existing, [1, 2, 3, 4]).unwrap();
        RealFileAtomics.create_link(&link, &existing).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_file());
        assert_eq!(fs::read(link).unwrap(), [1, 2, 3, 4]);
    }

    #[test]
    fn atomic_move_renames_the_source_onto_the_target_replacing_it() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        let target = dir.path().join("target.bin");
        fs::write(&source, [9, 8, 7]).unwrap();
        fs::write(&target, [0]).unwrap();
        RealFileAtomics.atomic_move(&source, &target).unwrap();
        assert_eq!(fs::read(target).unwrap(), [9, 8, 7]);
        assert!(fs::symlink_metadata(source).is_err());
    }

    #[test]
    fn copy_replace_copies_the_source_over_an_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        let target = dir.path().join("target.bin");
        fs::write(&source, [5, 5, 5, 5]).unwrap();
        fs::write(&target, [1]).unwrap();
        RealFileAtomics.copy_replace(&source, &target).unwrap();
        assert_eq!(fs::read(target).unwrap(), [5, 5, 5, 5]);
        assert!(source.exists());
    }

    #[test]
    fn copy_replace_follows_a_source_symlink_outside_the_content_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let source = outside.path().join("source");
        fs::write(&source, b"outside").unwrap();
        let escape = root.path().join("escape");
        symlink(&source, &escape).unwrap();
        let target = root.path().join("target");
        RealFileAtomics.copy_replace(&escape, &target).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"outside");
    }

    #[test]
    fn copy_replace_matches_jdk_modes_and_replaces_the_destination_inode() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let target = dir.path().join("target");
        let alias = dir.path().join("alias");
        fs::write(&source, b"source").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o750)).unwrap();
        fs::write(&target, b"old").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&target, &alias).unwrap();
        RealFileAtomics.copy_replace(&source, &target).unwrap();
        // JDK 25 oracle: source/target 0750, old alias unchanged, target has a new inode.
        assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o750);
        assert_eq!(fs::read(&alias).unwrap(), b"old");
        assert_ne!(
            fs::metadata(&target).unwrap().ino(),
            fs::metadata(alias).unwrap().ino()
        );
        fs::remove_file(&target).unwrap();
        symlink(&source, &target).unwrap();
        RealFileAtomics.copy_replace(&source, &target).unwrap();
        assert!(!fs::symlink_metadata(&target).unwrap().is_symlink());
        RealFileAtomics.copy_replace(&source, &source).unwrap();
        assert_eq!(fs::read(source).unwrap(), b"source");
    }

    fn assert_an_unreadable_source_leaves_the_target(make_source: fn(&Path)) {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let target = dir.path().join("target");
        make_source(&source);
        fs::write(&target, b"old").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o000)).unwrap();
        if File::open(&source).is_ok() {
            fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
            eprintln!(
                "Skipping unreadable-source assertions: this user can read mode 000 sources (root bypasses permissions)"
            );
            return;
        }
        let result = RealFileAtomics.copy_replace(&source, &target);
        fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&target).unwrap(), b"old");
    }

    #[test]
    fn copy_replace_of_an_unreadable_file_leaves_the_existing_target() {
        assert_an_unreadable_source_leaves_the_target(|source| fs::write(source, b"new").unwrap());
    }

    #[test]
    fn copy_replace_of_an_unreadable_directory_leaves_the_existing_target() {
        assert_an_unreadable_source_leaves_the_target(|source| fs::create_dir(source).unwrap());
    }

    #[test]
    fn fsync_forces_file_bytes_and_parent_entries_and_reports_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        use std::io::Write;
        file.write_all(b"durable").unwrap();
        RealFileAtomics.fsync(file.path()).unwrap();
        let target = dir.path().join("published");
        file.persist(&target).unwrap();
        RealFileAtomics.fsync(dir.path()).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"durable");
        assert_eq!(
            RealFileAtomics
                .fsync(&dir.path().join("missing"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }
}
