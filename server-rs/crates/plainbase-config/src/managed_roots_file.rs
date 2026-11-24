//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ManagedRootsFile.kt`.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use plainbase_domain::kt;
use plainbase_fs::{FileAtomics, RealFileAtomics, close_file};

#[derive(Debug, thiserror::Error)]
#[error("cannot delete {} while backup entry {} exists; resolve the backup deliberately, then retry", path.display(), backup.display())]
pub struct ManagedRootsBackupPresentException {
    pub path: PathBuf,
    pub backup: PathBuf,
}

/// Backup refusal stays distinct so the CLI can report it as an expected refusal.
#[derive(Debug, thiserror::Error)]
pub enum ManagedRootsDeleteError {
    #[error(transparent)]
    BackupPresent(#[from] ManagedRootsBackupPresentException),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Write-only managed roots publisher. Parsing belongs to the single configuration snapshot:
/// two reads racing a replacement cannot describe one consistent topology and provenance.
#[derive(Debug, Clone, Copy)]
pub struct ManagedRootsFile;

impl ManagedRootsFile {
    /// Last-known-good sibling retained if a non-atomic write cannot restore the previous file.
    pub const BACKUP_SUFFIX: &'static str = ".bak";

    /// The sibling path used for the last-known-good managed-roots backup.
    pub fn backup_path(path: &Path) -> io::Result<PathBuf> {
        let mut name = path
            .file_name()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a managed roots file needs a file name",
                )
            })?
            .to_os_string();
        // Append without UTF-8 conversion so a non-Unicode filename keeps its identity.
        name.push(Self::BACKUP_SUFFIX);
        Ok(path.with_file_name(name))
    }

    /// Publishes already-validated bytes as the last action of a topology change.
    /// A reader racing the write sees the whole old file or the whole new one, and the temp is
    /// removed on any outcome, so a failed promote leaves the previous file exactly as it was.
    /// File fsync protects against host death; rename alone protects only against process death,
    /// and a host crash without it can publish a zero-length file the next boot has to refuse.
    /// Filesystems without atomic rename use a warned, recoverable copy instead of refusing all edits.
    pub fn write_atomically(
        path: &Path,
        bytes: &[u8],
        atomics: &dyn FileAtomics,
    ) -> io::Result<()> {
        Self::write_atomically_with_close(path, bytes, atomics, close_file)
    }

    fn write_atomically_with_close(
        path: &Path,
        bytes: &[u8],
        atomics: &dyn FileAtomics,
        close: impl FnOnce(File) -> io::Result<()>,
    ) -> io::Result<()> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "a managed roots file needs a parent",
            )
        })?;
        let mut prefix = path
            .file_name()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a managed roots file needs a file name",
                )
            })?
            .to_os_string();
        prefix.push(".");
        fs::create_dir_all(parent)?;
        // Unique sibling with private permissions, matching the JVM's createTempFile default.
        let (mut file, temp) = tempfile::Builder::new()
            .prefix(&prefix)
            .suffix(".tmp")
            .tempfile_in(parent)?
            .into_parts();
        let temp_path = temp.as_ref();
        let result = (|| {
            let written = file.write_all(bytes);
            let closed = close(file);
            written.and(closed)?;
            atomics.fsync(temp_path)?;
            // Check before touching the target: a short write must leave the old file whole.
            Self::verify_landed(temp_path, bytes)?;
            let promote = (|| {
                atomics.atomic_move(temp_path, path)?;
                Self::verify_landed(path, bytes)
            })();
            match promote {
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    tracing::warn!(
                        "ATOMIC_MOVE unsupported for {}; falling back to a backed-up copy+delete (non-atomic)",
                        path.display()
                    );
                    Self::copy_preserving_previous(temp_path, path, bytes, atomics)?;
                }
                outcome => outcome?,
            }
            // The name is already visible. A directory fsync failure can only warn that it
            // might not survive a power cut; it cannot undo the published file.
            if let Err(error) = atomics.fsync(parent) {
                tracing::warn!(error = %Self::error_chain(&error), "could not fsync {}: {} is written, but its directory entry is not flushed", parent.display(), path.display());
            }
            Ok(())
        })();
        // Cleanup failure replaces the outcome, like a finally block. Drop remains best-effort.
        Self::delete_if_exists(temp_path)?;
        result
    }

    fn verify_landed(path: &Path, expected: &[u8]) -> io::Result<()> {
        // Meaning was checked before publication. Verify bytes, never introduce a second parser.
        let landed = fs::read(path)?;
        if landed != expected {
            // Diagnostics count UTF-16 characters, as the JVM server's operator message does.
            let landed = kt::decode_to_string_strict(&landed).map_err(|length| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Input length = {length}"),
                )
            })?;
            let expected = kt::decode_to_string_strict(expected).map_err(|length| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Input length = {length}"),
                )
            })?;
            return Err(io::Error::other(format!(
                "{} did not land as written ({} chars on disk, {} promoted): the write reported success and the filesystem disagrees, so the promote is not trustworthy",
                path.display(),
                kt::utf16_len(&landed),
                kt::utf16_len(&expected),
            )));
        }
        Ok(())
    }

    fn copy_preserving_previous(
        temp: &Path,
        path: &Path,
        bytes: &[u8],
        atomics: &dyn FileAtomics,
    ) -> io::Result<()> {
        let backup = if path.is_file() {
            Some(Self::backup_path(path)?)
        } else {
            None
        };
        if let Some(backup) = &backup {
            // Backup and restore use the real copy, never the injected primitive: the seam stands for
            // the filesystem operation whose availability varies, and the recovery is ours. Save the
            // previous bytes first: a killed process can leave the operator this recovery file.
            RealFileAtomics.copy_replace(path, backup)?;
        }
        let result = (|| {
            atomics.copy_replace(temp, path)?;
            // Verify while the backup still exists, so a lying copy is recoverable too.
            Self::verify_landed(path, bytes)
        })();
        if let Err(failure) = result {
            if let Some(backup) = &backup {
                match RealFileAtomics.copy_replace(backup, path) {
                    Ok(()) => Self::delete_if_exists(backup)?,
                    Err(error) => {
                        tracing::error!(error = %Self::error_chain(&error), "could not restore {} after a failed write: the previous config is in {}", path.display(), backup.display())
                    }
                }
            } else {
                // On a first write absence is the last-known-good state, not a partial file.
                Self::delete_if_exists(path)?;
            }
            return Err(failure);
        }
        if let Some(backup) = backup {
            Self::delete_if_exists(&backup)?;
        }
        Ok(())
    }

    /// Removing the last managed root unlinks its file rather than leaving an empty roots husk.
    /// Any backup entry refuses deletion to preserve both the live topology and recovery evidence,
    /// including dangling symlinks. A missing live file without a backup stays idempotent.
    pub fn delete(path: &Path) -> Result<(), ManagedRootsDeleteError> {
        let backup = Self::backup_path(path)?;
        match fs::symlink_metadata(&backup) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok(Self::delete_if_exists(path)?)
            }
            Err(error) => Err(error.into()),
            Ok(_) => Err(ManagedRootsBackupPresentException {
                path: path.to_owned(),
                backup,
            }
            .into()),
        }
    }

    fn delete_if_exists(path: &Path) -> io::Result<()> {
        let result = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
            Ok(_) => fs::remove_file(path),
            Err(error) => Err(error),
        };
        match result {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            outcome => outcome,
        }
    }

    fn error_chain(error: &dyn std::error::Error) -> String {
        let mut message = error.to_string();
        let mut source = error.source();
        while let Some(cause) = source {
            message.push_str(": ");
            message.push_str(&cause.to_string());
            source = cause.source();
        }
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlainbaseConfig;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Mutex;

    const ALPHA: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/transport/alpha.txt"
    ));
    const BETA: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/transport/beta.txt"
    ));
    const WRONG: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/transport/wrong.txt"
    ));
    const PARTIAL: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/transport/partial.txt"
    ));

    fn message(name: &str, path: &Path) -> String {
        let rows: Vec<_> = include_str!("../tests/fixtures/transport/messages.tsv")
            .lines()
            .map(|row| row.split_once('\t').unwrap())
            .collect();
        assert_eq!(rows.len(), 4);
        rows.iter()
            .find(|(key, _)| *key == name)
            .unwrap()
            .1
            .replace("{path}", &path.display().to_string())
            .replace("{parent}", &path.parent().unwrap().display().to_string())
    }

    #[derive(Clone, Default)]
    struct Logs(std::sync::Arc<Mutex<Vec<(tracing::Level, String)>>>);

    impl tracing::Subscriber for Logs {
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::sometimes()
        }
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.target() == module_path!().trim_end_matches("::tests")
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            struct Message(String);
            impl tracing::field::Visit for Message {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut message = Message(String::new());
            event.record(&mut message);
            self.0
                .lock()
                .unwrap()
                .push((*event.metadata().level(), message.0));
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    fn capture_logs(action: impl FnOnce()) -> Vec<(tracing::Level, String)> {
        let logs = Logs::default();
        let _interest_guard = tracing::Dispatch::new(logs.clone());
        tracing::subscriber::with_default(logs.clone(), action);
        logs.0.lock().unwrap().clone()
    }

    #[test]
    fn configured_managed_roots_paths_always_produce_the_named_backup() {
        let rows = include_str!("../tests/fixtures/transport/backup-paths.tsv");
        let mut cases = 0;
        for row in rows.lines() {
            let (data, expected) = row.split_once('\t').unwrap();
            let config =
                PlainbaseConfig::new("content".into(), data.into(), "127.0.0.1".into(), 8080);
            let path = config.managed_roots_path();
            assert_eq!(
                path.file_name().unwrap(),
                PlainbaseConfig::MANAGED_ROOTS_FILE
            );
            assert_eq!(
                ManagedRootsFile::backup_path(&path).unwrap().as_os_str(),
                Path::new(expected).as_os_str()
            );
            cases += 1;
        }
        assert_eq!(cases, 7);
    }

    #[test]
    fn mismatch_message_counts_utf16_units_on_disk_and_in_the_promoted_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let landed = include_bytes!("../tests/fixtures/transport/diagnostic-landed.txt");
        let expected = include_bytes!("../tests/fixtures/transport/diagnostic-expected.txt");
        fs::write(&path, landed).unwrap();
        let error = ManagedRootsFile::verify_landed(&path, expected).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(error.to_string(), message("mismatch", &path));
    }

    #[test]
    fn fallback_warning_text_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let logs = capture_logs(|| {
            ManagedRootsFile::write_atomically(
                &path,
                ALPHA.as_bytes(),
                &TestAtomics {
                    move_mode: MoveMode::Unsupported,
                    ..TestAtomics::default()
                },
            )
            .unwrap();
        });
        assert_eq!(logs, [(tracing::Level::WARN, message("fallback", &path))]);
    }

    #[test]
    fn directory_fsync_warning_text_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let logs = capture_logs(|| {
            ManagedRootsFile::write_atomically(
                &path,
                ALPHA.as_bytes(),
                &TestAtomics {
                    sync_mode: SyncMode::DirectoryFailed,
                    ..TestAtomics::default()
                },
            )
            .unwrap();
        });
        assert_eq!(logs, [(tracing::Level::WARN, message("directory", &path))]);
    }

    #[test]
    fn failed_restore_error_text_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        fs::write(&path, ALPHA).unwrap();
        let logs = capture_logs(|| {
            assert!(
                ManagedRootsFile::write_atomically(
                    &path,
                    BETA.as_bytes(),
                    &TestAtomics {
                        move_mode: MoveMode::Unsupported,
                        copy_mode: CopyMode::RestoreBlocked,
                        ..TestAtomics::default()
                    }
                )
                .is_err()
            );
        });
        assert_eq!(
            logs,
            [
                (tracing::Level::WARN, message("fallback", &path)),
                (tracing::Level::ERROR, message("restore", &path)),
            ]
        );
    }

    #[derive(Default)]
    enum MoveMode {
        #[default]
        Real,
        Unsupported,
        Failed,
        Wrong,
    }
    #[derive(Default)]
    enum CopyMode {
        #[default]
        Real,
        Partial,
        PartialFirst,
        Wrong,
        RestoreBlocked,
    }
    #[derive(Default)]
    enum SyncMode {
        #[default]
        Real,
        Failed,
        Wrong,
        DirectoryFailed,
    }

    #[derive(Default)]
    struct TestAtomics {
        move_mode: MoveMode,
        copy_mode: CopyMode,
        sync_mode: SyncMode,
        calls: Mutex<Vec<&'static str>>,
    }

    impl FileAtomics for TestAtomics {
        fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
            RealFileAtomics.create_link(link, existing)
        }
        fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
            self.calls.lock().unwrap().push("move");
            match self.move_mode {
                MoveMode::Real => RealFileAtomics.atomic_move(source, target),
                MoveMode::Unsupported => Err(io::ErrorKind::CrossesDevices.into()),
                MoveMode::Failed => Err(io::Error::other("the move failed")),
                MoveMode::Wrong => {
                    RealFileAtomics.atomic_move(source, target)?;
                    fs::write(target, WRONG)
                }
            }
        }
        fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
            self.calls.lock().unwrap().push("copy");
            match self.copy_mode {
                CopyMode::Real => RealFileAtomics.copy_replace(source, target),
                CopyMode::Partial => {
                    fs::write(target, PARTIAL)?;
                    Err(io::Error::other("the copy failed midway"))
                }
                CopyMode::PartialFirst => {
                    fs::write(
                        target,
                        include_bytes!("../tests/fixtures/transport/partial-first.txt"),
                    )?;
                    Err(io::Error::other("the copy failed midway"))
                }
                CopyMode::Wrong => fs::write(target, WRONG),
                CopyMode::RestoreBlocked => {
                    fs::remove_file(target)?;
                    fs::create_dir(target)?;
                    fs::write(target.join("still-here"), "content")?;
                    Err(io::Error::other("the copy failed midway"))
                }
            }
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            let directory = path.is_dir();
            self.calls.lock().unwrap().push(if directory {
                "directory fsync"
            } else {
                "file fsync"
            });
            if !directory {
                assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
            }
            match self.sync_mode {
                SyncMode::Failed if !directory => Err(io::Error::other("the fsync failed")),
                SyncMode::Wrong if !directory => fs::write(path, WRONG),
                SyncMode::DirectoryFailed if directory => {
                    Err(io::Error::other("the directory fsync failed"))
                }
                _ => RealFileAtomics.fsync(path),
            }
        }
    }

    fn no_litter(parent: &Path) {
        for entry in fs::read_dir(parent).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            let name = name.to_str().unwrap();
            assert!(!name.ends_with(".tmp") && !name.ends_with(".bak"), "{name}");
        }
    }

    #[test]
    fn the_promote_is_atomic_and_a_failed_promote_leaves_the_previous_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir
            .path()
            .join("data")
            .join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &RealFileAtomics).unwrap();
        let before = fs::read(&target).unwrap();
        let failed = TestAtomics {
            move_mode: MoveMode::Failed,
            ..TestAtomics::default()
        };
        assert!(ManagedRootsFile::write_atomically(&target, BETA.as_bytes(), &failed).is_err());
        assert_eq!(fs::read(&target).unwrap(), before);
        no_litter(target.parent().unwrap());
    }

    #[test]
    fn a_filesystem_with_no_atomic_move_degrades_to_copy_replace_rather_than_throwing() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let atomics = TestAtomics {
            move_mode: MoveMode::Unsupported,
            ..TestAtomics::default()
        };
        ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &atomics).unwrap();
        assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
        no_litter(dir.path());
        assert_eq!(
            *atomics.calls.lock().unwrap(),
            ["file fsync", "move", "copy", "directory fsync"]
        );
    }

    #[test]
    fn a_copy_fallback_that_fails_mid_write_restores_the_previous_roots_dot_conf_byte_identically()
    {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &RealFileAtomics).unwrap();
        let atomics = TestAtomics {
            move_mode: MoveMode::Unsupported,
            copy_mode: CopyMode::Partial,
            ..TestAtomics::default()
        };
        let error =
            ManagedRootsFile::write_atomically(&target, BETA.as_bytes(), &atomics).unwrap_err();
        assert_eq!(error.to_string(), "the copy failed midway");
        assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
        no_litter(dir.path());
    }

    #[test]
    fn a_copy_fallback_that_fails_on_the_first_promote_leaves_no_partial_roots_dot_conf_behind() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let atomics = TestAtomics {
            move_mode: MoveMode::Unsupported,
            copy_mode: CopyMode::PartialFirst,
            ..TestAtomics::default()
        };
        assert!(ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &atomics).is_err());
        assert!(!target.exists());
        no_litter(dir.path());
    }

    #[test]
    fn a_copy_fallback_that_lands_the_wrong_bytes_while_reporting_success_is_caught_and_the_previous_file_restored()
     {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &RealFileAtomics).unwrap();
        let atomics = TestAtomics {
            move_mode: MoveMode::Unsupported,
            copy_mode: CopyMode::Wrong,
            ..TestAtomics::default()
        };
        let error =
            ManagedRootsFile::write_atomically(&target, BETA.as_bytes(), &atomics).unwrap_err();
        assert!(error.to_string().contains("did not land as written"));
        assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
        no_litter(dir.path());
    }

    #[test]
    fn failed_restore_keeps_the_last_known_good_backup_and_original_failure() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        fs::write(&target, ALPHA).unwrap();
        let atomics = TestAtomics {
            move_mode: MoveMode::Unsupported,
            copy_mode: CopyMode::RestoreBlocked,
            ..TestAtomics::default()
        };
        assert_eq!(
            ManagedRootsFile::write_atomically(&target, BETA.as_bytes(), &atomics)
                .unwrap_err()
                .to_string(),
            "the copy failed midway"
        );
        assert_eq!(
            fs::read(ManagedRootsFile::backup_path(&target).unwrap()).unwrap(),
            ALPHA.as_bytes()
        );
        assert_eq!(
            fs::read_to_string(target.join("still-here")).unwrap(),
            "content"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn temp_fsync_and_byte_verification_fail_before_touching_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        for sync_mode in [SyncMode::Failed, SyncMode::Wrong] {
            fs::write(&target, ALPHA).unwrap();
            let atomics = TestAtomics {
                sync_mode,
                ..TestAtomics::default()
            };
            assert!(
                ManagedRootsFile::write_atomically(&target, BETA.as_bytes(), &atomics).is_err()
            );
            assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
            assert_eq!(*atomics.calls.lock().unwrap(), ["file fsync"]);
            no_litter(dir.path());
        }
    }

    #[test]
    fn directory_fsync_is_best_effort_after_the_file_is_published() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let atomics = TestAtomics {
            sync_mode: SyncMode::DirectoryFailed,
            ..TestAtomics::default()
        };
        ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &atomics).unwrap();
        assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
        assert_eq!(
            *atomics.calls.lock().unwrap(),
            ["file fsync", "move", "directory fsync"]
        );
        no_litter(dir.path());
    }

    #[test]
    fn an_atomic_move_reporting_success_is_still_verified() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let atomics = TestAtomics {
            move_mode: MoveMode::Wrong,
            ..TestAtomics::default()
        };
        assert!(
            ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &atomics)
                .unwrap_err()
                .to_string()
                .contains("did not land as written")
        );
        no_litter(dir.path());
    }

    fn assert_backup_refusal(kind: &str, live: bool) {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let backup = ManagedRootsFile::backup_path(&target).unwrap();
        if live {
            fs::write(&target, ALPHA).unwrap();
        }
        match kind {
            "regular" => fs::write(&backup, "recovery").unwrap(),
            "directory" => {
                fs::create_dir(&backup).unwrap();
                fs::write(backup.join("recovery.txt"), "keep").unwrap();
            }
            "symlink-regular" => {
                fs::write(dir.path().join("recovery-target.conf"), "recovery bytes").unwrap();
                symlink("recovery-target.conf", &backup).unwrap();
            }
            "symlink-dangling" => symlink("missing-recovery.conf", &backup).unwrap(),
            _ => panic!("unknown fixture"),
        }
        let error = ManagedRootsFile::delete(&target).unwrap_err();
        assert!(matches!(error, ManagedRootsDeleteError::BackupPresent(_)));
        assert_eq!(
            error.to_string(),
            format!(
                "cannot delete {} while backup entry {} exists; resolve the backup deliberately, then retry",
                target.display(),
                backup.display()
            )
        );
        if live {
            assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
        } else {
            assert!(!target.exists());
        }
        match kind {
            "regular" => assert_eq!(fs::read_to_string(backup).unwrap(), "recovery"),
            "directory" => assert_eq!(
                fs::read_to_string(backup.join("recovery.txt")).unwrap(),
                "keep"
            ),
            "symlink-regular" => {
                assert_eq!(
                    fs::read_link(&backup).unwrap(),
                    Path::new("recovery-target.conf")
                );
                assert_eq!(fs::read_to_string(backup).unwrap(), "recovery bytes");
            }
            "symlink-dangling" => {
                assert_eq!(
                    fs::read_link(&backup).unwrap(),
                    Path::new("missing-recovery.conf")
                );
                assert!(!backup.exists());
            }
            _ => panic!("unknown fixture"),
        }
    }

    #[test]
    fn delete_refuses_a_regular_backup_entry_while_loader_keeps_its_regular_file_warning_predicate()
    {
        assert_backup_refusal("regular", true);
    }
    #[test]
    fn delete_refuses_a_directory_backup_entry_while_loader_keeps_its_regular_file_warning_predicate()
     {
        assert_backup_refusal("directory", true);
    }
    #[test]
    fn delete_refuses_a_symlink_to_regular_backup_while_loader_keeps_its_regular_file_warning_predicate()
     {
        assert_backup_refusal("symlink-regular", true);
    }
    #[test]
    fn delete_refuses_a_dangling_symlink_backup_while_loader_keeps_its_regular_file_warning_predicate()
     {
        assert_backup_refusal("symlink-dangling", true);
    }
    #[test]
    fn delete_refuses_an_absent_live_file_when_a_backup_entry_exists() {
        assert_backup_refusal("regular", false);
    }
    #[test]
    fn delete_preserves_an_unrelated_nonempty_directory_unlink_failure() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        fs::create_dir(&target).unwrap();
        fs::write(target.join("still-here"), "content").unwrap();
        let error = ManagedRootsFile::delete(&target).unwrap_err();
        assert!(
            matches!(error, ManagedRootsDeleteError::Io(ref error) if error.kind() == io::ErrorKind::DirectoryNotEmpty)
        );
        assert_eq!(
            fs::read_to_string(target.join("still-here")).unwrap(),
            "content"
        );
    }
    #[test]
    fn delete_unlinks_the_file_which_is_what_remove_of_the_last_managed_root_promotes() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &RealFileAtomics).unwrap();
        assert!(target.exists());
        ManagedRootsFile::delete(&target).unwrap();
        assert!(!target.exists());
        ManagedRootsFile::delete(&target).unwrap();
    }

    #[test]
    fn temp_close_failure_keeps_the_previous_roots_file_and_removes_the_temp() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        fs::write(&target, ALPHA).unwrap();
        let atomics = TestAtomics::default();
        let error = ManagedRootsFile::write_atomically_with_close(
            &target,
            BETA.as_bytes(),
            &atomics,
            |file| {
                close_file(file)?;
                Err(io::Error::other("injected temp close failure"))
            },
        )
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(error.to_string(), "injected temp close failure");
        assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
        assert!(atomics.calls.lock().unwrap().is_empty());
        no_litter(dir.path());
    }
}
