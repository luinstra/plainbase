//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ManagedRootsFile.kt`.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use plainbase_domain::kt;
use plainbase_domain::root::Root;
use plainbase_fs::{FileAtomics, close_file};
use toml_edit::{Array, Key, Value};

use crate::config_boot_inspector::path_text;
use crate::{ConfigInputCatalog, PlainbaseConfig, RootField};

/// Roots that cannot be written to the managed roots file. The root command's catch-all reports it as an
/// unexpected failure before anything is written.
#[derive(Debug, thiserror::Error)]
pub enum ManagedRootsSerializeError {
    /// The managed file can only declare local directories.
    #[error("a managed root must be local-backed")]
    NotLocal,
    /// A path, display name, pattern or folder label holds an ISO control character.
    #[error("cannot be written to {file}, it contains a control character: '{value}'", file = PlainbaseConfig::MANAGED_ROOTS_FILE)]
    ControlCharacter { value: String },
    /// TOML holds only Unicode text, so writing this path would point the root somewhere else.
    #[error("cannot be written to {file}, it is not valid UTF-8: '{path}'", file = PlainbaseConfig::MANAGED_ROOTS_FILE, path = path_text(path))]
    NonUnicodePath { path: PathBuf },
}

/// Write-only managed roots publisher. Parsing belongs to the single configuration snapshot:
/// two reads racing a replacement cannot describe one consistent topology and provenance.
#[derive(Debug, Clone, Copy)]
pub struct ManagedRootsFile;

impl ManagedRootsFile {
    const HEADER: &'static str = "\
# Managed by `plainbase root` - do not edit by hand.
# Rewritten in full by every `plainbase root add|remove`; hand edits are lost.
# Declare hand-written roots in plainbase.toml instead (they merge with these).
";

    /// `roots` as the managed roots TOML, one table per root in the given order. The root command validates
    /// exactly these bytes with the real candidate loader and boot gate, then publishes the same bytes, so the
    /// artifact validated and the artifact written cannot differ.
    ///
    /// The given order is rank order: parsed roots keep their order and a new root is appended, so a newcomer
    /// always ranks last and never outranks an incumbent for source precedence. With per-root page identity it
    /// could not take an incumbent's ids anyway: the same id under two roots is two pages, not a contest.
    ///
    /// Every byte is ours, so the output is deterministic and diffable. The primary root never appears here and
    /// the writer does not check for it: that rule lives in the loader's refusal and the command's argument
    /// refusal, and a third check would be one more thing to keep in step.
    ///
    /// `discussionsEnabled` is written only when false, so a parsed override survives unrelated add and remove
    /// rewrites without changing the bytes of default roots. That is round-trip preservation, not a supported
    /// settings workflow; custom settings belong in the operator's plainbase.toml.
    pub fn serialize(roots: &[Root]) -> Result<String, ManagedRootsSerializeError> {
        let table = ConfigInputCatalog::ROOTS_PATH;
        let mut toml = format!("{}[{table}]\n", Self::HEADER);
        for root in roots {
            let _ = write!(toml, "\n[{table}.{}]\n", toml_key(root.name.value())?);
            let path = root
                .local_path()
                .ok_or(ManagedRootsSerializeError::NotLocal)?;
            let path = path
                .to_str()
                .ok_or_else(|| ManagedRootsSerializeError::NonUnicodePath {
                    path: path.to_owned(),
                })?;
            let mut field = |field: RootField, value: &dyn std::fmt::Display| {
                let _ = writeln!(toml, "{} = {value}", field.path());
            };
            field(RootField::Backend, &toml_string("local")?);
            field(RootField::Path, &toml_string(path)?);
            field(RootField::Editable, &root.editable);
            // The mode names are ASCII, so ASCII lowercasing is the JVM's lowercase.
            field(
                RootField::History,
                &toml_string(&root.history.name().to_ascii_lowercase())?,
            );
            if !root.discussions_enabled {
                field(RootField::DiscussionsEnabled, &false);
            }
            if let Some(display_name) = &root.display_name {
                field(RootField::DisplayName, &toml_string(display_name)?);
            }
            // An empty include list is written: it admits nothing, unlike an absent one.
            if let Some(includes) = &root.includes {
                field(RootField::Includes, &toml_list(includes)?);
            }
            if !root.excludes.is_empty() {
                field(RootField::Excludes, &toml_list(&root.excludes)?);
            }
            if !root.folder_labels.is_empty() {
                // Sorted by UTF-16 code units, the JVM's string order, not by the map's insertion order.
                let mut labels: Vec<_> = root.folder_labels.iter().collect();
                labels.sort_by(|(left, _), (right, _)| kt::cmp_utf16(left, right));
                let entries = labels
                    .into_iter()
                    .map(|(path, label)| {
                        Ok(format!("{} = {}", toml_key(path)?, toml_string(label)?))
                    })
                    .collect::<Result<Vec<_>, ManagedRootsSerializeError>>()?;
                field(
                    RootField::FolderLabels,
                    &format_args!("{{ {} }}", entries.join(", ")),
                );
            }
        }
        Ok(toml)
    }

    /// Publishes already-validated bytes as the last action of a topology change.
    /// A reader racing the write sees the whole old file or the whole new one, and the temp is
    /// removed on any outcome, so a failed promote leaves the previous file exactly as it was.
    /// File fsync protects against host death; rename alone protects only against process death,
    /// and a host crash without it can publish a zero-length file the next boot has to refuse.
    /// A filesystem that cannot rename into place fails the promote: a copy over the live file can be
    /// killed midway and leave a truncated file that still parses, which boots with roots missing.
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
            // A failed rename changes nothing, cross-device included. Once it succeeds the previous file
            // is gone, so only this failure can say the target is unchanged.
            atomics.atomic_move(temp_path, path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "the filesystem could not publish {path} atomically, so {path} is unchanged: {error}",
                        path = path_text(path)
                    ),
                )
            })?;
            Self::verify_landed(path, bytes)?;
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

    /// Removing the last managed root unlinks its file rather than leaving an empty roots husk.
    /// A missing file stays idempotent.
    pub fn delete(path: &Path) -> io::Result<()> {
        Self::delete_if_exists(path)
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

/// `value` as a TOML string the loader reads back exactly. An ISO control character is refused rather than
/// round-tripped cleverly: a path with a newline in it is not something to be smart about.
fn toml_string(value: &str) -> Result<Value, ManagedRootsSerializeError> {
    // The Cc category is exactly the JVM's ISO control set: C0, DEL and C1.
    if value.chars().any(char::is_control) {
        return Err(ManagedRootsSerializeError::ControlCharacter {
            value: value.to_owned(),
        });
    }
    Ok(Value::from(value))
}

fn toml_list(values: &[String]) -> Result<Array, ManagedRootsSerializeError> {
    values.iter().map(|value| toml_string(value)).collect()
}

/// `key` as a quoted TOML key. Quoting every key that carries a name or a folder path keeps it literal
/// whatever the text, instead of relying on which words the format happens to treat specially.
fn toml_key(key: &str) -> Result<String, ManagedRootsSerializeError> {
    let quoted = toml_string(key)?;
    let encoded = Key::new(key).display_repr().into_owned();
    // The key encoder leaves a key of only letters, digits, '-' and '_' bare; the string encoder quotes that
    // text unchanged. Any other key is already quoted on one line, which a multi-line string form is not.
    Ok(if encoded == key {
        quoted.to_string()
    } else {
        encoded
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ConfigBootInspector, ConfigLoader, PlainbaseConfig, RootsOrigin, load_managed_roots,
    };
    use indexmap::IndexMap;
    use plainbase_domain::root::{HistoryMode, RootBackend, RootName};
    use plainbase_fs::RealFileAtomics;
    use std::os::unix::fs::PermissionsExt;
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

    fn message(name: &str, path: &Path) -> String {
        let rows: Vec<_> = include_str!("../tests/fixtures/transport/messages.tsv")
            .lines()
            .map(|row| row.split_once('\t').unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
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

    #[derive(Default)]
    enum MoveMode {
        #[default]
        Real,
        Unsupported,
        Failed,
        Wrong,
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
            // Recorded so a promote that ever copies shows up in the call lists.
            self.calls.lock().unwrap().push("copy");
            RealFileAtomics.copy_replace(source, target)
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

    fn entries(parent: &Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = fs::read_dir(parent)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn a_cross_device_promote_fails_and_leaves_the_previous_file_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &RealFileAtomics).unwrap();
        let atomics = TestAtomics {
            move_mode: MoveMode::Unsupported,
            ..TestAtomics::default()
        };
        let mut outcome = None;
        let logs = capture_logs(|| {
            outcome = Some(ManagedRootsFile::write_atomically(
                &target,
                BETA.as_bytes(),
                &atomics,
            ));
        });
        let error = outcome.unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::CrossesDevices);
        assert_eq!(error.to_string(), message("publish", &target));
        assert_eq!(fs::read(&target).unwrap(), ALPHA.as_bytes());
        assert_eq!(entries(dir.path()), [PlainbaseConfig::MANAGED_ROOTS_FILE]);
        assert_eq!(*atomics.calls.lock().unwrap(), ["file fsync", "move"]);
        assert_eq!(logs, []);
    }

    #[test]
    fn a_cross_device_first_promote_fails_and_leaves_no_roots_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        let atomics = TestAtomics {
            move_mode: MoveMode::Unsupported,
            ..TestAtomics::default()
        };
        let error =
            ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &atomics).unwrap_err();
        assert_eq!(error.to_string(), message("publish", &target));
        assert_eq!(entries(dir.path()), Vec::<std::ffi::OsString>::new());
        assert_eq!(*atomics.calls.lock().unwrap(), ["file fsync", "move"]);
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
        let error =
            ManagedRootsFile::write_atomically(&target, ALPHA.as_bytes(), &atomics).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("did not land as written"), "{text}");
        // The rename succeeded and replaced the target, so the failure must not claim it is unchanged.
        assert!(!text.contains("is unchanged"), "{text}");
        no_litter(dir.path());
    }

    #[test]
    fn delete_preserves_an_unrelated_nonempty_directory_unlink_failure() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        fs::create_dir(&target).unwrap();
        fs::write(target.join("still-here"), "content").unwrap();
        let error = ManagedRootsFile::delete(&target).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::DirectoryNotEmpty);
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

    const SERIALIZED: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/managed-roots/serialized.toml"
    ));
    const EMPTY: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/managed-roots/empty.toml"
    ));

    fn local(name: &str, path: &str) -> Root {
        Root::new(
            RootName::require(name).unwrap(),
            RootBackend::Local { path: path.into() },
            true,
            HistoryMode::Off,
        )
    }

    /// Every optional field, both history values an extra root may have, and text that needs each TOML
    /// string form. Values are already in the form the decoder produces: absolute normalized paths, NFC
    /// text, labels without surrounding whitespace and valid patterns.
    fn fixture_roots() -> Vec<Root> {
        let mut include = local("include", "/srv/roots/include");
        include.history = HistoryMode::Native;

        let mut flagged = local("true", "/srv/roots/it's \"quoted\"\\back/Caf\u{e9}");
        flagged.editable = false;
        flagged.discussions_enabled = false;
        flagged.display_name = Some("Team \"Docs\" \\ Caf\u{e9}".to_owned());
        flagged.includes = Some(Vec::new());
        flagged.excludes = vec!["drafts/**".to_owned(), "\"quoted\"/**".to_owned()];
        // Given out of order. The last two sort one way by UTF-16 units and the other way by code points.
        flagged.folder_labels = IndexMap::from([
            ("\u{ff5a}".to_owned(), "Fullwidth".to_owned()),
            ("\u{1f600}".to_owned(), "Emoji".to_owned()),
            ("it's \"q\"".to_owned(), "Both quotes".to_owned()),
            ("a/b".to_owned(), "Path \\ label".to_owned()),
            ("Caf\u{e9}".to_owned(), "It's \"Caf\u{e9}\"".to_owned()),
        ]);

        let mut nan = local("nan", "/srv/roots/nan");
        nan.display_name = Some("Nan's Notes".to_owned());
        nan.includes = Some(vec!["guides/**".to_owned(), "Caf\u{e9}/**".to_owned()]);

        let mut inf = local("inf", "/srv/roots/inf");
        inf.editable = false;
        inf.history = HistoryMode::Native;
        inf.discussions_enabled = false;
        inf.folder_labels = IndexMap::from([
            ("b".to_owned(), "Beta".to_owned()),
            ("a".to_owned(), "Alpha".to_owned()),
        ]);

        // TOML-looking names, out of alphabetical order: rank is the order given.
        vec![include, flagged, nan, inf]
    }

    struct Install {
        _temp: tempfile::TempDir,
        base: PathBuf,
        data: PathBuf,
        content: PathBuf,
        env: IndexMap<String, String>,
    }

    fn install() -> Install {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().to_owned();
        let data = base.join("data");
        let content = base.join("content");
        fs::create_dir(&data).unwrap();
        let env = IndexMap::from([
            ("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned()),
            (
                "CONTENT_DIR".to_owned(),
                content.to_str().unwrap().to_owned(),
            ),
        ]);
        Install {
            _temp: temp,
            base,
            data,
            content,
            env,
        }
    }

    fn load_candidate(text: &str) -> PlainbaseConfig {
        let install = install();
        ConfigLoader::from_env_and_candidate_roots(
            Some(text),
            &install.env,
            &install.base,
            &install.base,
        )
        .unwrap()
    }

    fn assert_managed_roots(config: &PlainbaseConfig, written: &[Root]) {
        let loaded: Vec<_> = config
            .roots
            .list()
            .iter()
            .filter(|root| config.roots.managed.contains(&root.name))
            .collect();
        assert_eq!(loaded.len(), written.len());
        for (loaded, written) in loaded.into_iter().zip(written) {
            let name = &written.name;
            assert_eq!(loaded.name, *name);
            assert_eq!(loaded.backend, written.backend, "{name} backend");
            assert_eq!(loaded.editable, written.editable, "{name} editable");
            assert_eq!(loaded.history, written.history, "{name} history");
            assert_eq!(
                loaded.display_name, written.display_name,
                "{name} displayName"
            );
            assert_eq!(loaded.includes, written.includes, "{name} includes");
            assert_eq!(loaded.excludes, written.excludes, "{name} excludes");
            assert_eq!(
                loaded.folder_labels, written.folder_labels,
                "{name} folderLabels"
            );
            assert_eq!(
                loaded.discussions_enabled, written.discussions_enabled,
                "{name} discussionsEnabled"
            );
            assert_eq!(loaded, written);
        }
    }

    #[test]
    fn serialized_roots_reload_through_the_candidate_loader_field_by_field() {
        let roots = fixture_roots();
        let config = load_candidate(&ManagedRootsFile::serialize(&roots).unwrap());
        assert_managed_roots(&config, &roots);
        let names: Vec<_> = roots.iter().map(|root| &root.name).collect();
        assert_eq!(config.roots.managed.iter().collect::<Vec<_>>(), names);
    }

    #[test]
    fn serialized_bytes_match_the_toml_golden_and_the_golden_loads_back() {
        // No JVM writes this format, so the golden is checked by loading it through the real loader as well.
        let roots = fixture_roots();
        assert_eq!(ManagedRootsFile::serialize(&roots).unwrap(), SERIALIZED);
        assert_managed_roots(&load_candidate(SERIALIZED), &roots);
    }

    #[test]
    fn an_empty_roots_table_loads_exactly_like_no_managed_file() {
        let bytes = ManagedRootsFile::serialize(&[]).unwrap();
        assert_eq!(bytes, EMPTY);
        let install = install();
        let load = || {
            ConfigLoader::observe_from_env_and_file(&install.env, &install.base, &install.base)
                .unwrap()
        };
        fs::create_dir(&install.content).unwrap();
        let absent = load();
        // Boot inspection reads the filesystem, so observe the absent case before the file exists.
        let absent_warnings = ConfigBootInspector::roots_warnings(&absent.config).unwrap();
        let absent_refusals = ConfigBootInspector::boot_refusals(&absent.config).unwrap();
        let managed = install.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        ManagedRootsFile::write_atomically(&managed, bytes.as_bytes(), &RealFileAtomics).unwrap();
        assert!(
            load_managed_roots(&install.data)
                .unwrap()
                .warnings
                .is_empty()
        );
        let empty = load();
        assert_eq!(empty.config, absent.config);
        assert_eq!(empty.provenance.records(), absent.provenance.records());
        assert_eq!(empty.provenance.roots(), absent.provenance.roots());
        assert_eq!(
            ConfigBootInspector::roots_warnings(&empty.config).unwrap(),
            absent_warnings
        );
        assert_eq!(
            ConfigBootInspector::boot_refusals(&empty.config).unwrap(),
            absent_refusals
        );
        assert_eq!(
            empty.config.roots.list(),
            [Root::new(
                RootName::PRIMARY,
                RootBackend::Local {
                    path: install.content.clone()
                },
                true,
                HistoryMode::Auto,
            )]
        );
        assert!(empty.config.roots.managed.is_empty());
        assert_eq!(empty.config.roots.origin, RootsOrigin::Synthesized);
        assert_eq!(fs::read_to_string(&managed).unwrap(), EMPTY);
    }

    fn refused(edit: impl FnOnce(&mut Root)) -> ManagedRootsSerializeError {
        let mut root = local("notes", "/srv/notes");
        edit(&mut root);
        ManagedRootsFile::serialize(&[root]).unwrap_err()
    }

    #[test]
    fn a_control_character_in_any_written_text_is_refused_naming_the_value() {
        // A root name cannot carry one: RootName holds only a lowercase ASCII slug.
        for (value, error) in [
            (
                "/srv/a\nb",
                refused(|root| {
                    root.backend = RootBackend::Local {
                        path: "/srv/a\nb".into(),
                    }
                }),
            ),
            (
                "Docs\u{85}",
                refused(|root| root.display_name = Some("Docs\u{85}".to_owned())),
            ),
            (
                "bad\t/**",
                refused(|root| {
                    root.includes = Some(vec!["ok/**".to_owned(), "bad\t/**".to_owned()])
                }),
            ),
            (
                "old\u{7f}/**",
                refused(|root| root.excludes = vec!["old\u{7f}/**".to_owned()]),
            ),
            (
                "a\u{1b}b",
                refused(|root| {
                    root.folder_labels =
                        IndexMap::from([("a\u{1b}b".to_owned(), "Label".to_owned())])
                }),
            ),
            (
                "La\u{0}bel",
                refused(|root| {
                    root.folder_labels = IndexMap::from([("a".to_owned(), "La\u{0}bel".to_owned())])
                }),
            ),
        ] {
            assert!(
                matches!(&error, ManagedRootsSerializeError::ControlCharacter { value: refused } if refused == value),
                "{error:?}"
            );
            assert_eq!(
                error.to_string(),
                format!(
                    "cannot be written to roots.toml, it contains a control character: '{value}'"
                )
            );
        }
    }

    #[test]
    fn a_root_that_is_not_local_is_a_typed_refusal() {
        let error = refused(|root| {
            root.backend = RootBackend::Object {
                bucket: "bucket".to_owned(),
                prefix: String::new(),
            }
        });
        assert!(matches!(error, ManagedRootsSerializeError::NotLocal));
        assert_eq!(error.to_string(), "a managed root must be local-backed");
    }

    #[test]
    fn the_first_refusal_in_write_order_wins() {
        let object = |root: &mut Root| {
            root.backend = RootBackend::Object {
                bucket: "bucket".to_owned(),
                prefix: String::new(),
            };
            root.display_name = Some("bad\n".to_owned());
        };
        assert!(matches!(
            refused(object),
            ManagedRootsSerializeError::NotLocal
        ));
        let error = refused(|root| {
            root.display_name = Some("first\n".to_owned());
            root.folder_labels = IndexMap::from([("a".to_owned(), "second\n".to_owned())]);
        });
        assert!(
            matches!(&error, ManagedRootsSerializeError::ControlCharacter { value } if value == "first\n")
        );
        let mut earlier = local("archive", "/srv/archive");
        earlier.excludes = vec!["x\n".to_owned()];
        let mut later = local("notes", "/srv/notes");
        object(&mut later);
        let error = ManagedRootsFile::serialize(&[earlier, later]).unwrap_err();
        assert!(
            matches!(&error, ManagedRootsSerializeError::ControlCharacter { value } if value == "x\n")
        );
    }

    #[test]
    fn a_path_that_is_not_utf8_is_refused_rather_than_rewritten() {
        use std::os::unix::ffi::OsStringExt as _;
        let path = PathBuf::from(std::ffi::OsString::from_vec(b"/srv/caf\xe9".to_vec()));
        let error = refused(|root| root.backend = RootBackend::Local { path: path.clone() });
        assert!(
            matches!(&error, ManagedRootsSerializeError::NonUnicodePath { path: refused } if *refused == path)
        );
        assert_eq!(
            error.to_string(),
            "cannot be written to roots.toml, it is not valid UTF-8: '/srv/caf\u{fffd}'"
        );
    }
}
