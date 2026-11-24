//! Port of `server/src/main/kotlin/com/plainbase/frameworks/filesystem/FileAtomics.kt`.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::IntoRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

/// Closes an owned file or file descriptor once, matching the JVM's Unix close behavior.
///
/// # Errors
///
/// Returns the OS error from `close(2)`. An interrupted close (`EINTR`) counts as success.
pub fn close_file(file: impl IntoRawFd) -> io::Result<()> {
    match nix::unistd::close(file) {
        Ok(()) | Err(nix::errno::Errno::EINTR) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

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
        fsync_with_close(path, close_file)
    }
}

fn fsync_with_close(path: &Path, close: impl FnOnce(File) -> io::Result<()>) -> io::Result<()> {
    // Files must be writable; directories reject a writable open with EISDIR.
    let (file, write_open_error) = match OpenOptions::new().write(true).open(path) {
        Ok(file) => (file, None),
        Err(error) if error.kind() == io::ErrorKind::IsADirectory => {
            (File::open(path)?, Some(error))
        }
        Err(error) => return Err(error),
    };
    let synced = (|| {
        if let Some(error) = write_open_error
            && !file.metadata()?.is_dir()
        {
            return Err(error);
        }
        // Plain fsync(2), as Kotlin's FileChannel.force: on Apple platforms File::sync_all is
        // fcntl(F_FULLFSYNC) with no fallback, which some filesystems refuse.
        Ok(rustix::fs::fsync(&file)?)
    })();
    let closed = close(file);
    synced.and(closed)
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
        // The link really escapes: its canonical target is not under the canonical root (the temp dir itself can sit
        // behind a symlink, so both sides are canonicalized).
        assert!(
            !fs::canonicalize(&escape)
                .unwrap()
                .starts_with(fs::canonicalize(root.path()).unwrap())
        );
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

    #[test]
    fn close_file_succeeds_for_an_owned_file() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("written");
        let mut file = File::create(&path).unwrap();
        file.write_all(b"written").unwrap();
        close_file(file).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"written");
    }

    #[test]
    fn close_file_preserves_the_os_error_for_an_invalid_descriptor() {
        struct InvalidFd;

        impl IntoRawFd for InvalidFd {
            fn into_raw_fd(self) -> std::os::fd::RawFd {
                -1
            }
        }

        let error = close_file(InvalidFd).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EBADF));
    }

    #[test]
    fn fsync_file_close_failure_is_reported_and_keeps_the_file_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("content");
        fs::write(&path, b"durable").unwrap();

        let error = fsync_with_close(&path, |file| {
            assert!(file.metadata()?.is_file());
            close_file(file)?;
            Err(io::Error::from_raw_os_error(libc::EIO))
        })
        .unwrap_err();

        assert_eq!(error.raw_os_error(), Some(libc::EIO));
        assert_eq!(fs::read(&path).unwrap(), b"durable");
    }

    #[test]
    fn fsync_directory_close_failure_is_reported_and_keeps_its_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("published");
        fs::write(&path, b"durable").unwrap();

        let error = fsync_with_close(dir.path(), |directory| {
            assert!(directory.metadata()?.is_dir());
            close_file(directory)?;
            Err(io::Error::from_raw_os_error(libc::EIO))
        })
        .unwrap_err();

        assert_eq!(error.raw_os_error(), Some(libc::EIO));
        assert_eq!(fs::read(&path).unwrap(), b"durable");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
