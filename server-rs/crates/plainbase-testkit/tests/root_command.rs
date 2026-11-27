//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/RootCommandTest.kt`.
//!
//! Exercise the operator-facing command with real files, including whether it preserves the
//! operator's bytes and how it reports fresh refusals and inherited boot faults.

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_cli::cli::{CommandOutput, CommandOutputError, RootCommand, WriteIntent};
use plainbase_config::{InvocationInputs, PlainbaseConfig};
use plainbase_fs::{DataDirLock, Marker, close_file};
use tempfile::TempDir;
use tracing::Level;

#[path = "support/command.rs"]
pub mod command;
pub use command::CommandOutputCapture;
#[path = "support/log_capture.rs"]
pub mod log_capture;
use log_capture::{LogCapture, captured};

const MALFORMED_OPERATOR: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command/malformed_operator.toml"
));

/// A disposable install with sibling state, primary content, and candidate root directories.
#[derive(Debug)]
pub struct World {
    base: TempDir,
    pub data: PathBuf,
    pub content: PathBuf,
}

impl World {
    pub fn new(operator: Option<&str>, managed: Option<&str>) -> io::Result<Self> {
        let base = tempfile::Builder::new().prefix("pb-root-cli").tempdir()?;
        let data = base.path().join("data");
        let content = base.path().join("content");
        fs::create_dir(&data)?;
        fs::create_dir(&content)?;
        let world = Self {
            base,
            data,
            content,
        };
        if let Some(text) = operator {
            write_config(&world.operator_config(), text)?;
        }
        if let Some(text) = managed {
            write_config(&world.managed_config(), text)?;
        }
        Ok(world)
    }

    pub fn env(&self) -> IndexMap<String, String> {
        IndexMap::from([
            ("DATA_DIR".into(), self.data.display().to_string()),
            ("CONTENT_DIR".into(), self.content.display().to_string()),
        ])
    }

    pub fn operator_config(&self) -> PathBuf {
        self.data.join("plainbase.toml")
    }

    pub fn managed_config(&self) -> PathBuf {
        self.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE)
    }

    /// The command receives the environment and must load config itself under its lock.
    pub fn root(&self, args: &[impl AsRef<OsStr>], capture: &CommandOutputCapture) -> i32 {
        Self::root_with_env(args, self.env(), capture)
    }

    pub fn root_with_env(
        args: &[impl AsRef<OsStr>],
        env: IndexMap<String, String>,
        capture: &CommandOutputCapture,
    ) -> i32 {
        let args: Vec<OsString> = args.iter().map(|token| token.as_ref().to_owned()).collect();
        RootCommand::run(&args, env, &capture.current())
    }

    pub fn config(&self) -> Result<PlainbaseConfig, Box<dyn Error + Send + Sync>> {
        Ok(InvocationInputs::capture_for(self.env())?.load()?)
    }

    pub fn tmp(&self, name: &str) -> PathBuf {
        self.base.path().join(name)
    }

    /// Substitutes the real primary path into an operator fixture containing `CONTENT`.
    pub fn rewrite_main(&self) -> io::Result<()> {
        let path = self.operator_config();
        let text = fs::read_to_string(&path)?;
        write_config(
            &path,
            &text.replace("CONTENT", &self.content.to_string_lossy()),
        )
    }
}

fn write_config(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(text.as_bytes());
    let closed = close_file(file);
    written.and(closed)
}

#[test]
fn root_list_remains_available_when_theme_values_are_rejected() {
    let world = World::new(
        Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/rejected_themes.toml"
        ))),
        None,
    )
    .unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["list"], capture), 0);
    });
    assert_eq!(
        err.lines()
            .filter(|line| line.starts_with("root list:"))
            .collect::<Vec<_>>(),
        Vec::<&str>::new()
    );
}

#[test]
fn t_cli_1_add_writes_roots_conf_exits_0_prints_the_absolute_path_and_restart_to_apply() {
    let world = World::new(None, None).unwrap();
    let extra = world.tmp("notes");
    fs::create_dir(&extra).unwrap();
    let extra_arg = extra.to_str().unwrap();
    let out = CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(world.root(&["add", "notes", extra_arg], capture), 0);
    });
    assert!(out.contains(extra_arg), "{out}");
    assert!(out.contains("restart the server to apply"), "{out}");
    assert!(world.managed_config().exists());

    let roots = world.config().unwrap().roots;
    let names: Vec<_> = roots.list().iter().map(|root| root.name.value()).collect();
    let managed: Vec<_> = roots.managed.iter().map(|name| name.value()).collect();
    let extras: Vec<_> = roots.extras().map(|root| root.local_path()).collect();
    assert_eq!(names, ["docs", "notes"]);
    assert_eq!(managed, ["notes"]);
    assert_eq!(extras, [Some(extra.as_path())]);
}

#[test]
fn t_cli_2_plainbase_conf_is_byte_identical_before_and_after_every_add_and_remove_comments_and_all()
{
    let world = World::new(
        Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/operator_comments.toml"
        ))),
        None,
    )
    .unwrap();
    world.rewrite_main().unwrap();
    let before = fs::read(world.operator_config()).unwrap();
    let extra = world.tmp("notes");
    fs::create_dir(&extra).unwrap();

    CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "notes", extra.to_str().unwrap()], capture),
            0
        );
    });
    CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(world.root(&["remove", "notes"], capture), 0);
    });
    assert_eq!(fs::read(world.operator_config()).unwrap(), before);
}

#[test]
fn t_cli_3_root_add_docs_and_root_remove_docs_are_usage_errors_exit_2_docs_is_never_cli_managed() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "docs", "/tmp/whatever"], capture), 2);
        assert_eq!(world.root(&["remove", "docs"], capture), 2);
    });
    assert!(err.contains("'docs' is never CLI-managed"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn t_cli_3b_root_add_main_is_a_reserved_segment_usage_error() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "main", "/tmp/whatever"], capture), 2);
    });
    assert!(err.contains("'main' is a reserved segment"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn t_cli_8_history_auto_is_exit_2_auto_is_not_in_the_flags_grammar_so_nothing_can_construct_it() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(
            world.root(&["add", "notes", "/tmp/x", "--history", "auto"], capture),
            2
        );
    });
    assert!(err.contains("--history accepts off|native"), "{err}");
}

#[test]
fn t_cli_10_an_unknown_subcommand_a_missing_arg_and_a_surplus_arg_are_all_exit_2_with_usage_on_stderr()
 {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["frobnicate"], capture), 2);
        assert_eq!(world.root(&["add", "onlyname"], capture), 2);
        assert_eq!(world.root(&["remove"], capture), 2);
        assert_eq!(world.root(&["remove", "a", "b"], capture), 2);
        assert_eq!(world.root(&["list", "surplus"], capture), 2);
    });
    assert!(err.contains("Usage: plainbase root"), "{err}");
}

#[test]
fn invalid_root_names_and_unknown_add_flags_are_rejected_without_creating_managed_config() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "Bad_Name", "/tmp/x"], capture), 2);
        assert_eq!(world.root(&["remove", "Bad_Name"], capture), 2);
        assert_eq!(
            world.root(&["add", "notes", "/tmp/x", "--bogus"], capture),
            2
        );
    });
    assert!(err.contains("not a valid root name"), "{err}");
    assert!(err.contains("unknown flag '--bogus'"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn root_add_rejects_a_reserved_segment_with_exit_2_a_bad_argument_refused_before_the_lock() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "api", "/tmp/x"], capture), 2);
        assert_eq!(world.root(&["add", "pb-internal", "/tmp/x"], capture), 2);
    });
    assert!(err.contains("'api' is a reserved segment"), "{err}");
    assert!(err.contains("'pb-internal' is a reserved segment"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn a_reserved_name_already_in_roots_conf_makes_even_root_remove_exit_1_the_refusal_message_says_so()
{
    let world = World::new(
        None,
        Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/reserved_root.toml"
        ))),
    )
    .unwrap();
    // A config refusal leaves the file for the operator to repair.
    let before = fs::read(world.managed_config()).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["remove", "api"], capture), 1);
    });
    assert!(err.contains("'api' is a reserved segment"), "{err}");
    assert!(
        err.contains("plainbase root remove cannot run while the config is refused"),
        "{err}"
    );
    assert_eq!(fs::read(world.managed_config()).unwrap(), before);
}

#[test]
fn root_adds_invalid_name_refusal_quotes_the_grammar_the_loader_enforces() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "Bad_Name", "/tmp/x"], capture), 2);
    });
    assert!(err.contains("[a-z][a-z0-9]*(-[a-z0-9]+)*"), "{err}");
}

#[test]
fn root_add_rejects_a_page_id_shaped_name_with_the_permalink_ambiguity_message() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", &"a".repeat(32), "/tmp/x"], capture), 2);
    });
    assert!(err.contains("look like a page id"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn root_contains_an_unexpected_error() {
    assert_contained(OutputFailure::Error, "diagnostic output failed");
}

#[test]
fn root_contains_an_unexpected_panic() {
    assert_contained(OutputFailure::Panic, "diagnostic output panicked");
}

enum OutputFailure {
    Error,
    Panic,
}

impl CommandOutput for OutputFailure {
    fn result(&self, text: &str, _: bool) -> Result<(), CommandOutputError> {
        panic!("unexpected result: {text}");
    }

    fn error(&self, text: &str) -> Result<(), CommandOutputError> {
        assert_eq!(text, "root remove: no such root 'notes'");
        match self {
            Self::Error => Err(CommandOutputError::Sink(Box::new(io::Error::other(
                "diagnostic output failed",
            )))),
            Self::Panic => panic!("diagnostic output panicked"),
        }
    }

    fn intent(&self, event: &WriteIntent) -> Result<(), CommandOutputError> {
        panic!("unexpected write intent: {event:?}");
    }
}

fn assert_contained(output: OutputFailure, expected: &str) {
    let world = World::new(None, None).unwrap();
    let logs = LogCapture::new(Level::ERROR, Some("::root_command"));
    let status = tracing::subscriber::with_default(logs.clone(), || {
        RootCommand::run(&["remove".into(), "notes".into()], world.env(), &output)
    });
    assert_eq!(status, 1);
    assert_eq!(captured(&logs), [("root failed".into(), expected.into())]);
    assert!(!world.managed_config().exists());
    assert!(world.data.join(Marker::Roots.file_name()).is_file());
    DataDirLock::try_acquire(&world.data, Marker::Roots)
        .unwrap()
        .expect("the command should have released roots.lock")
        .release()
        .unwrap();
}

#[test]
fn malformed_argv_refuses_before_reading_config_or_taking_the_lock() {
    let world = World::new(Some(MALFORMED_OPERATOR), None).unwrap();
    let output = CommandOutputCapture::default();
    let cases: &[(&[OsString], &str)] = &[
        (&["list".into(), "--".into()], "command takes no arguments"),
        (&["add".into(), "notes".into()], "required arguments"),
        (&["remove".into()], "required arguments"),
        (
            &["remove".into(), "a".into(), "b".into()],
            "unexpected argument 'b'",
        ),
        (
            &[
                "add".into(),
                "notes".into(),
                "/p".into(),
                "--history".into(),
                OsString::from_vec(vec![0xff]),
            ],
            "argument is not UTF-8",
        ),
    ];
    for &(args, diagnostic) in cases {
        let error = output.capture_stderr(|capture| assert_eq!(world.root(args, capture), 2));
        assert!(error.contains(diagnostic), "{args:?}: {error}");
        assert!(!error.contains("plainbase.toml"), "{args:?}: {error}");
        assert!(!world.data.join(Marker::Roots.file_name()).exists());
    }
    let error = output.capture_stderr(|capture| assert_eq!(world.root(&["list"], capture), 1));
    assert!(error.contains("plainbase.toml"), "{error}");
}

#[test]
fn unrecognized_add_options_refuse_before_config_and_preserve_managed_roots() {
    let managed = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_command/managed_notes.toml"
    ));
    let world = World::new(Some(MALFORMED_OPERATOR), Some(managed)).unwrap();
    for (args, flag) in [
        (
            &["add", "other", "/p", "--history=off"][..],
            "--history=off",
        ),
        (&["add", "other", "--unknown"][..], "--unknown"),
    ] {
        let error = CommandOutputCapture::default()
            .capture_stderr(|capture| assert_eq!(world.root(args, capture), 2));
        assert!(error.contains(&format!("unknown flag '{flag}'")), "{error}");
        assert!(!error.contains("plainbase.toml"), "{error}");
        assert!(!world.data.join(Marker::Roots.file_name()).exists());
        assert_eq!(
            fs::read(world.managed_config()).unwrap(),
            managed.as_bytes()
        );
    }
}

#[test]
fn non_utf8_root_add_path_reports_encoding_before_control_characters() {
    let world = World::new(None, None).unwrap();
    let output = CommandOutputCapture::default();
    let existing = world.tmp("existing");
    fs::create_dir(&existing).unwrap();
    assert_eq!(
        world.root(&["add", "existing", existing.to_str().unwrap()], &output),
        0
    );
    let before = fs::read(world.managed_config()).unwrap();
    fs::create_dir(world.tmp("notes")).unwrap();

    for (bytes, expected) in [
        (&b"notes-\xff\x7f"[..], "notes-\u{fffd}\u{7f}"),
        (&b"\xff/../notes"[..], "\u{fffd}/../notes"),
    ] {
        let path = world.base.path().join(OsString::from_vec(bytes.to_vec()));
        let logs = LogCapture::new(Level::ERROR, Some("::root_command"));
        let status = tracing::subscriber::with_default(logs.clone(), || {
            world.root(
                &["add".into(), "notes".into(), path.into_os_string()],
                &output,
            )
        });
        assert_eq!(status, 1, "{expected:?}");
        assert_eq!(
            captured(&logs),
            [(
                "root failed".into(),
                format!(
                    "cannot be written to roots.toml, it is not valid UTF-8: '{}'",
                    world.tmp(expected).display()
                )
            )]
        );
        assert_eq!(fs::read(world.managed_config()).unwrap(), before);
    }
}

#[test]
fn removing_the_last_managed_root_keeps_an_empty_table_beside_legacy_roots() {
    let world = World::new(None, None).unwrap();
    let content_dir_only = world.config().unwrap().roots;
    let output = CommandOutputCapture::default();
    let notes = world.tmp("notes");
    fs::create_dir(&notes).unwrap();
    assert_eq!(
        world.root(&["add", "notes", notes.to_str().unwrap()], &output),
        0
    );
    let legacy = world.data.join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE);
    let legacy_text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_command/legacy_roots.conf"
    ));
    let backup = world
        .data
        .join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_BACKUP_FILE);
    write_config(&backup, legacy_text).unwrap();
    let managed_before = fs::read(world.managed_config()).unwrap();
    for legacy_exists in [false, true] {
        if legacy_exists {
            write_config(&legacy, legacy_text).unwrap();
        }
        let stderr = output.capture_stderr(|capture| {
            assert_eq!(world.root(&["remove", "notes"], capture), 1);
        });
        assert_eq!(
            stderr.trim_end(),
            "root remove: Resolve the old roots.conf.bak backup before removing the last managed root."
        );
        assert_eq!(fs::read(world.managed_config()).unwrap(), managed_before);
        assert_eq!(fs::read(&backup).unwrap(), legacy_text.as_bytes());
    }
    fs::remove_file(backup).unwrap();
    let before = world.config().unwrap().roots;
    assert_eq!(
        before
            .extras()
            .map(|root| root.name.value())
            .collect::<Vec<_>>(),
        ["notes"]
    );
    assert_eq!(before.managed.len(), 1);

    assert_eq!(world.root(&["remove", "notes"], &output), 0);
    assert!(
        world.managed_config().is_file(),
        "roots.toml was deleted beside roots.conf"
    );
    let text = fs::read_to_string(world.managed_config()).unwrap();
    let table: Vec<_> = text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert_eq!(table, ["[roots]"]);
    assert_eq!(fs::read(&legacy).unwrap(), legacy_text.as_bytes());
    assert_eq!(world.config().unwrap().roots, content_dir_only);
}
