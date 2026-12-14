//! Exercise the operator-facing command with real files, including whether it preserves the
//! operator's bytes and how it reports fresh refusals and inherited boot faults.

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::cli::{CommandOutput, CommandOutputError, RootCommand, WriteIntent};
use plainbase_config::{
    ConfigLoader, InvocationInputs, ManagedRootsFile, PlainbaseConfig, RootsOrigin,
};
use plainbase_domain::{compat, root::RootName};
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
const EDITABLE_NOTES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command/editable_notes.toml"
));
const OPERATOR_HAND: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command/operator_hand.toml"
));
const MANAGED_REMOVE_NOTES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command/managed_remove_notes.toml"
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

    fn candidate_config(&self, managed: Option<&str>) -> PlainbaseConfig {
        let inputs = InvocationInputs::capture_for(self.env()).unwrap();
        ConfigLoader::from_env_and_candidate_roots(
            managed,
            inputs.environment(),
            inputs.legacy_probe_dir(),
            inputs.cwd(),
        )
        .unwrap()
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
fn add_writes_roots_conf_exits_0_prints_the_absolute_path_and_restart_to_apply() {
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
fn public_mode_refuses_managed_root_changes_and_preserves_the_file() {
    let world = World::new(None, None).unwrap();
    let notes = world.tmp("notes");
    let extra = world.tmp("extra");
    fs::create_dir(&notes).unwrap();
    fs::create_dir(&extra).unwrap();
    let capture = CommandOutputCapture::default();
    assert_eq!(
        world.root(
            &["add", "notes", notes.to_str().unwrap(), "--editable"],
            &capture
        ),
        0
    );
    let roots = world.config().unwrap().roots;
    assert!(
        roots
            .extras()
            .any(|root| root.name.value() == "notes" && root.editable)
    );

    write_config(&world.operator_config(), "public = true\n").unwrap();
    let before = fs::read(world.managed_config()).unwrap();
    for args in [
        ["add", "extra", extra.to_str().unwrap()].as_slice(),
        ["remove", "notes"].as_slice(),
    ] {
        let mut status = 0;
        let error = capture.capture_stderr(|capture| status = world.root(args, capture));
        let after = fs::read(world.managed_config()).unwrap();
        assert!(
            status == 1 && after == before,
            "{args:?} exited {status} with {error:?}. Managed roots after the command:\n{}",
            String::from_utf8_lossy(&after)
        );
        assert_eq!(
            error.trim(),
            "root: cannot change managed roots in public mode"
        );
    }

    let listed = capture.capture_stdout(|capture| {
        assert_eq!(world.root(&["list"], capture), 0);
    });
    assert!(listed.contains("notes"), "{listed}");
}

#[test]
fn plainbase_conf_is_byte_identical_before_and_after_every_add_and_remove_comments_and_all() {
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
fn root_add_docs_and_root_remove_docs_are_usage_errors_exit_2_docs_is_never_cli_managed() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "docs", "/tmp/whatever"], capture), 2);
        assert_eq!(world.root(&["remove", "docs"], capture), 2);
    });
    assert!(err.contains("'docs' is never CLI-managed"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn root_add_main_is_a_reserved_segment_usage_error() {
    let world = World::new(None, None).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "main", "/tmp/whatever"], capture), 2);
    });
    assert!(err.contains("'main' is a reserved segment"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn history_auto_is_exit_2_auto_is_not_in_the_flags_grammar_so_nothing_can_construct_it() {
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
fn an_unknown_subcommand_a_missing_arg_and_a_surplus_arg_are_all_exit_2_with_usage_on_stderr() {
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
fn an_empty_path_is_exit_2_root_add_docs_docs_dir_with_the_var_unset_must_not_serve_the_cwd() {
    let world = World::new(None, None).unwrap();
    // Once resolved, a blank path can become the working directory, even `/` under a service
    // manager. The loader would then see a real directory that could be served or made editable.
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["add", "docs", ""], capture), 2);
        assert_eq!(world.root(&["add", "docs", "   "], capture), 2);
    });
    assert!(err.contains("the path is empty"), "{err}");
    assert!(err.contains("Usage: plainbase root"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn adding_a_name_plainbase_conf_already_declares_fails_with_the_loaders_overlap_message() {
    let world = World::new(
        Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/operator_notes.toml"
        ))),
        None,
    )
    .unwrap();
    world.rewrite_main().unwrap();
    // The candidate load must supply its overlap diagnostic so the CLI cannot drift from boot.
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(
            world.root(&["add", "notes", world.tmp("x").to_str().unwrap()], capture),
            1
        );
    });
    assert!(err.contains("declared BOTH in plainbase.toml"), "{err}");
    assert!(err.contains("Declare each root ONCE"), "{err}");
    assert!(!world.managed_config().exists());
}

#[test]
fn removing_a_root_while_its_agent_direct_commit_globs_exist_fails_with_the_loaders_message() {
    let world = World::new(
        Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/notes_direct_commit.toml"
        ))),
        Some(EDITABLE_NOTES),
    )
    .unwrap();
    let before = fs::read(world.managed_config()).unwrap();
    // Removing a root can leave the topology disjoint while making the candidate unloadable.
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(world.root(&["remove", "notes"], capture), 1);
    });
    assert!(err.contains("names no configured root"), "{err}");
    assert_eq!(fs::read(world.managed_config()).unwrap(), before);
}

#[test]
fn control_with_the_glob_gone_the_same_remove_succeeds_so_the_refusal_was_the_config_not_a_check() {
    // Keep the same managed root so the glob's absence accounts for the successful remove.
    let world = World::new(None, Some(EDITABLE_NOTES)).unwrap();
    CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(world.root(&["remove", "notes"], capture), 0);
    });
    assert!(!world.managed_config().exists());
}

#[test]
fn root_add_in_object_mode_fails_with_the_loaders_roots_plus_object_message() {
    let world = World::new(None, None).unwrap();
    let mut env = world.env();
    env.extend([
        ("PLAINBASE_STORAGE_BACKEND".into(), "object".into()),
        (
            "PLAINBASE_S3_ENDPOINT".into(),
            "https://acct.example.com".into(),
        ),
        ("PLAINBASE_S3_BUCKET".into(), "docs".into()),
        ("PLAINBASE_S3_ACCESS_KEY_ID".into(), "k".into()),
        ("PLAINBASE_S3_SECRET_ACCESS_KEY".into(), "s".into()),
    ]);
    // The candidate's roots table keeps the boot gate and app database out of object mode.
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(
            World::root_with_env(&["add", "notes", "/tmp/x"], env, capture),
            1
        );
    });
    assert!(
        err.contains("cannot be combined with storage.backend=object"),
        "{err}"
    );
    assert!(!world.managed_config().exists());
}

#[test]
fn a_nesting_add_is_refused_and_nothing_lands_in_data_dir_but_the_lock_itself() {
    let world = World::new(None, None).unwrap();
    let outer = world.tmp("outer");
    let inner = outer.join("inner");
    fs::create_dir(&outer).unwrap();
    fs::create_dir_all(&inner).unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "outer", outer.to_str().unwrap()], capture),
            0
        );
    });
    let before = fs::read(world.managed_config()).unwrap();

    let err = output.capture_stderr(|capture| {
        assert_eq!(
            world.root(&["add", "inner", inner.to_str().unwrap()], capture),
            1
        );
    });
    assert_eq!(
        err,
        format!(
            "root add: roots.inner ({}) is nested inside roots.outer ({}): roots must be disjoint directories\n",
            inner.canonicalize().unwrap().display(),
            outer.canonicalize().unwrap().display()
        )
    );
    assert_eq!(fs::read(world.managed_config()).unwrap(), before);
    let temporary_siblings: Vec<_> = fs::read_dir(&world.data)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| {
            let name = compat::decode_to_string(name.as_encoded_bytes());
            name.ends_with(".tmp") || name.contains(".toml.")
        })
        .collect();
    assert!(temporary_siblings.is_empty(), "{temporary_siblings:?}");
    // The advisory lock creates its marker before the candidate is checked.
    assert!(world.data.join(Marker::Roots.file_name()).exists());
}

#[test]
fn root_add_refuses_data_dir_themes_without_changing_managed_roots() {
    let world = World::new(None, None).unwrap();
    let notes = world.tmp("notes");
    fs::create_dir(&notes).unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "notes", notes.to_str().unwrap()], capture),
            0
        );
    });
    let themes = world.data.join("themes");
    fs::create_dir(&themes).unwrap();
    let before = fs::read(world.managed_config()).unwrap();

    let err = output.capture_stderr(|capture| {
        assert_eq!(
            world.root(&["add", "shelf", themes.to_str().unwrap()], capture),
            1
        );
    });
    assert_eq!(
        err,
        format!(
            "root add: roots.shelf is DATA_DIR/themes ({}): theme files there are served before login, \
             so it cannot be a content root\n",
            themes.canonicalize().unwrap().display()
        )
    );
    assert_eq!(fs::read(world.managed_config()).unwrap(), before);
}

#[test]
fn root_add_reports_only_the_refusal_for_a_pre_existing_data_dir_themes_root() {
    let world = World::new(None, None).unwrap();
    let themes = world.data.join("themes");
    fs::create_dir(&themes).unwrap();
    let operator = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_command/operator_themes_root.toml"
    ));
    write_config(
        &world.operator_config(),
        &operator
            .replace("CONTENT", world.content.to_str().unwrap())
            .replace("THEMES", themes.to_str().unwrap()),
    )
    .unwrap();
    let notes = world.tmp("notes");
    fs::create_dir(&notes).unwrap();

    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        capture.capture_stdout(|capture| {
            assert_eq!(
                world.root(&["add", "notes", notes.to_str().unwrap()], capture),
                0
            );
        });
    });
    assert_eq!(
        err,
        format!(
            "root add: WARNING: this config already refuses to boot, and this command did not cause it: \
             roots.shelf is DATA_DIR/themes ({}): theme files there are served before login, \
             so it cannot be a content root\n\
             root add: WARNING: [roots] is configured: the explicitly set CONTENT_DIR/contentDir (via env) is \
             ignored - primary's path comes from roots.docs.path\n",
            themes.canonicalize().unwrap().display()
        )
    );
    let config = world.config().unwrap();
    let names: Vec<_> = config
        .roots
        .list()
        .iter()
        .map(|root| root.name.value())
        .collect();
    assert_eq!(names, ["docs", "shelf", "notes"]);
}

#[test]
fn a_typod_path_is_added_it_may_be_an_unmounted_volume_but_the_boot_warning_is_surfaced_not_swallowed()
 {
    let world = World::new(None, None).unwrap();
    // Serving reports this warning too. An unmounted volume is still valid configuration.
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        capture.capture_stdout(|capture| {
            assert_eq!(world.root(&["add", "notes", "/srv/dosc"], capture), 0);
        });
    });
    assert!(err.contains("WARNING"), "{err}");
    assert!(err.contains("/srv/dosc"), "{err}");
    assert!(err.contains("503"), "{err}");
    let config = world.config().unwrap();
    let paths: Vec<_> = config
        .roots
        .extras()
        .map(|root| root.local_path())
        .collect();
    assert_eq!(paths, [Some(Path::new("/srv/dosc"))]);
}

#[test]
fn removing_the_last_managed_root_deletes_roots_conf_returning_the_install_to_synthesized() {
    let world = World::new(None, None).unwrap();
    let extra = world.tmp("notes");
    fs::create_dir(&extra).unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "notes", extra.to_str().unwrap()], capture),
            0
        );
    });
    assert_eq!(world.config().unwrap().roots.origin, RootsOrigin::Explicit);
    // Gate the same absence the unlink will publish so boot returns to the synthesized topology.
    let expected = world.candidate_config(None);

    output.capture_stdout(|capture| {
        assert_eq!(world.root(&["remove", "notes"], capture), 0);
    });
    assert!(!world.managed_config().exists());
    assert_eq!(world.config().unwrap(), expected);
}

#[test]
fn removing_the_last_managed_root_refuses_while_a_regular_backup_preserves_the_live_file() {
    let world = World::new(None, None).unwrap();
    let extra = world.tmp("notes");
    fs::create_dir(&extra).unwrap();
    write_config(
        &extra.join("note.md"),
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/note.md"
        )),
    )
    .unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "notes", extra.to_str().unwrap()], capture),
            0
        );
    });

    // A converted installation can still have the old backup of this topology.
    let backup = world
        .data
        .join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_BACKUP_FILE);
    write_config(
        &backup,
        &include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/notes-roots.conf.bak"
        ))
        .replace("NOTES_PATH", extra.to_str().unwrap()),
    )
    .unwrap();
    let live_before = fs::read(world.managed_config()).unwrap();
    let backup_before = fs::read(&backup).unwrap();
    let before = world.config().unwrap();
    let managed_notes = IndexSet::from([RootName::require("notes").unwrap()]);
    let paths: Vec<_> = before
        .roots
        .extras()
        .map(|root| root.local_path())
        .collect();
    assert_eq!(paths, [Some(extra.as_path())]);
    assert_eq!(before.roots.managed, managed_notes);

    let mut exit = -1;
    let mut stdout = String::new();
    let stderr = output.capture_stderr(|capture| {
        stdout = capture.capture_stdout(|capture| {
            exit = world.root(&["remove", "notes"], capture);
        });
    });
    // Observe the reload before checking the status so a failed refusal reports what survived.
    let live_exists_after = world.managed_config().try_exists().unwrap();
    let live_after = live_exists_after.then(|| fs::read(world.managed_config()).unwrap());
    let next_load = world.config();
    let next_load_receipt = match &next_load {
        Ok(loaded) => {
            let names: Vec<_> = loaded
                .roots
                .list()
                .iter()
                .map(|root| root.name.value())
                .collect();
            format!("success:{:?}:{names:?}", loaded.roots.origin)
        }
        Err(failure) => format!("failure:{}", compat::error_chain(failure.as_ref())),
    };
    let live_bytes_after = live_after
        .as_ref()
        .map_or_else(|| "absent".to_owned(), |bytes| bytes.len().to_string());
    assert_eq!(
        exit, 1,
        "exit={exit}, stdout={stdout}, stderr={stderr}, liveExistsAfter={live_exists_after}, liveBytesAfter={live_bytes_after}, nextLoad={next_load_receipt}"
    );
    assert_eq!(stdout, "");
    assert_eq!(
        compat::lines(&stderr)
            .filter(|line| !line.is_empty())
            .last(),
        Some(
            "root remove: Resolve the old roots.conf.bak backup before removing the last managed root."
        )
    );
    assert_eq!(live_after, Some(live_before));
    assert_eq!(fs::read(&backup).unwrap(), backup_before);

    let loaded = next_load.unwrap();
    let paths: Vec<_> = loaded
        .roots
        .extras()
        .map(|root| root.local_path())
        .collect();
    assert_eq!(paths, [Some(extra.as_path())]);
    assert_eq!(loaded.roots.managed, managed_notes);
}

#[test]
fn removing_one_of_two_managed_roots_rewrites_the_file_and_keeps_the_survivor() {
    let world = World::new(None, None).unwrap();
    let a = world.tmp("alpha");
    let b = world.tmp("beta");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "alpha", a.to_str().unwrap()], capture),
            0
        );
    });
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "beta", b.to_str().unwrap()], capture),
            0
        );
    });
    let before = world.config().unwrap();
    let backup = world
        .data
        .join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_BACKUP_FILE);
    write_config(
        &backup,
        &include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/two-roots.conf.bak"
        ))
        .replace("ALPHA_PATH", a.to_str().unwrap())
        .replace("BETA_PATH", b.to_str().unwrap()),
    )
    .unwrap();
    let survivors: Vec<_> = before
        .roots
        .list()
        .iter()
        .filter(|root| before.roots.managed.contains(&root.name) && root.name.value() != "alpha")
        .cloned()
        .collect();
    let expected = world.candidate_config(Some(&ManagedRootsFile::serialize(&survivors).unwrap()));

    output.capture_stdout(|capture| {
        assert_eq!(world.root(&["remove", "alpha"], capture), 0);
    });
    assert!(world.managed_config().exists());
    let actual = world.config().unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        actual.roots.managed,
        IndexSet::from([RootName::require("beta").unwrap()])
    );
}

#[test]
fn root_remove_prints_the_detached_rows_outcome_and_the_all_detached_boot_refusal() {
    let world = World::new(None, Some(MANAGED_REMOVE_NOTES)).unwrap();
    // The roots lock does not authorize opening the app DB. The conditional notice explains
    // why a successful command can still leave the next boot unable to serve.
    let out = CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(world.root(&["remove", "notes"], capture), 0);
    });
    assert!(out.contains("DETACHED"), "{out}");
    assert!(out.contains("THE NEXT BOOT WILL REFUSE TO SERVE"), "{out}");
    assert!(out.contains("APPENDS its rank"), "{out}");
    assert!(out.contains("NOT a free rename"), "{out}");
}

fn write_nested_operator_roots(world: &World) -> (PathBuf, PathBuf) {
    let outer = world.tmp("outer");
    let inner = outer.join("inner");
    fs::create_dir(&outer).unwrap();
    fs::create_dir_all(&inner).unwrap();
    let operator = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_command/operator_nested.toml"
    ));
    write_config(
        &world.operator_config(),
        &operator
            .replace("CONTENT", world.content.to_str().unwrap())
            .replace("OUTER_PATH", outer.to_str().unwrap())
            .replace("INNER_PATH", inner.to_str().unwrap()),
    )
    .unwrap();
    (outer, inner)
}

#[test]
fn a_pre_existing_refusal_never_blocks_a_verb_the_cli_does_not_hold_an_operator_hostage() {
    let world = World::new(None, None).unwrap();
    // Both snapshots contain the nested pair. Blocking every invalid candidate would prevent
    // operators from repairing an already broken configuration one change at a time.
    let (outer, inner) = write_nested_operator_roots(&world);
    let extra = world.tmp("notes");
    fs::create_dir(&extra).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        capture.capture_stdout(|capture| {
            assert_eq!(
                world.root(&["add", "notes", extra.to_str().unwrap()], capture),
                0
            );
        });
    });
    assert_eq!(
        err,
        format!(
            "root add: WARNING: this config already refuses to boot, and this command did not cause it: \
             roots.inner ({}) is nested inside roots.outer ({}): roots must be disjoint directories\n\
             root add: WARNING: [roots] is configured: the explicitly set CONTENT_DIR/contentDir (via env) is \
             ignored - primary's path comes from roots.docs.path\n",
            inner.canonicalize().unwrap().display(),
            outer.canonicalize().unwrap().display()
        )
    );
    let config = world.config().unwrap();
    let names: Vec<_> = config
        .roots
        .list()
        .iter()
        .map(|root| root.name.value())
        .collect();
    assert_eq!(names, ["docs", "outer", "inner", "notes"]);
}

struct SearchBitDrop<'a> {
    path: &'a Path,
    original: fs::Permissions,
}

impl<'a> SearchBitDrop<'a> {
    fn apply(path: &'a Path) -> Option<Self> {
        let guard = Self {
            path,
            original: fs::metadata(path).unwrap().permissions(),
        };
        fs::set_permissions(path, fs::Permissions::from_mode(0o444)).unwrap();
        // A privileged runner can still traverse the directory. Ask the OS independently
        // of Plainbase's probe so a regression in that probe cannot skip the assertion.
        match rustix::fs::access(path, rustix::fs::Access::EXEC_OK) {
            Ok(()) => None,
            Err(rustix::io::Errno::ACCESS) => Some(guard),
            Err(error) => panic!(
                "could not check search permission on {}: {error}",
                path.display()
            ),
        }
    }
}

impl Drop for SearchBitDrop<'_> {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.path, self.original.clone());
    }
}

#[test]
fn a_legacy_install_whose_content_dir_lost_its_search_bit_is_warned_not_held_hostage() {
    let world = World::new(None, None).unwrap();
    let Some(_search_bit_drop) = SearchBitDrop::apply(&world.content) else {
        return;
    };
    // Adding the first managed root switches the topology from synthesized to explicit.
    // Both forms must identify the same inherited permissions fault for the primary.
    let extra = world.tmp("notes");
    fs::create_dir(&extra).unwrap();
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        capture.capture_stdout(|capture| {
            assert_eq!(
                world.root(&["add", "notes", extra.to_str().unwrap()], capture),
                0
            );
        });
    });
    assert!(err.contains("WARNING"), "{err}");
    assert!(err.contains("did not cause it"), "{err}");
    assert!(err.contains("readable/searchable"), "{err}");
    let config = world.config().unwrap();
    let extras: Vec<_> = config
        .roots
        .extras()
        .map(|root| root.local_path())
        .collect();
    assert_eq!(extras, [Some(extra.as_path())]);
}

#[test]
fn with_an_existing_nested_root_pair_an_add_nested_inside_the_primary_is_refused_naming_only_the_new_fault()
 {
    let world = World::new(None, None).unwrap();
    write_nested_operator_roots(&world);
    let nested_in_main = world.content.join("deeper");
    fs::create_dir_all(&nested_in_main).unwrap();

    // On refusal the operator needs the new fault, without the inherited nesting warning.
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(
            world.root(
                &["add", "deeper", nested_in_main.to_str().unwrap()],
                capture
            ),
            1
        );
    });
    assert_eq!(
        err,
        format!(
            "root add: roots.deeper ({}) is nested inside roots.docs ({}): roots must be disjoint directories\n",
            nested_in_main.canonicalize().unwrap().display(),
            world.content.canonicalize().unwrap().display()
        )
    );
    assert!(!world.managed_config().exists());
}

#[test]
fn list_shows_provenance_and_an_on_disk_probe_and_never_claims_to_know_serving_state() {
    let world = World::new(Some(OPERATOR_HAND), None).unwrap();
    world.rewrite_main().unwrap();
    let cli = world.tmp("cli");
    fs::create_dir(&cli).unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "cli", cli.to_str().unwrap()], capture),
            0
        );
    });

    let out = output.capture_stdout(|capture| {
        assert_eq!(world.root(&["list"], capture), 0);
    });
    assert!(out.contains("plainbase.toml"), "{out}");
    assert!(out.contains(PlainbaseConfig::MANAGED_ROOTS_FILE), "{out}");
    assert!(out.contains("NOT PRESENT"), "{out}");
    assert!(out.contains("present"), "{out}");
    // Only the running server can report its in-memory availability.
    assert!(out.contains("/healthz"), "{out}");
    assert!(!out.contains("unavailable"), "{out}");
}

#[test]
fn a_synthesized_main_is_reported_as_coming_from_content_dir_not_from_plainbase_conf() {
    let world = World::new(None, Some(MANAGED_REMOVE_NOTES)).unwrap();
    // The loader snapshot carries both kinds of provenance so lock-free listing needs one read.
    let out = CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(world.root(&["list"], capture), 0);
    });
    assert!(out.contains("CONTENT_DIR"), "{out}");
    assert!(out.contains(PlainbaseConfig::MANAGED_ROOTS_FILE), "{out}");
}

#[test]
fn a_root_it_cannot_read_is_reported_not_readable_never_present_the_server_would_503_on_it() {
    let world = World::new(None, None).unwrap();
    let locked = world.tmp("locked");
    fs::create_dir(&locked).unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "locked", locked.to_str().unwrap()], capture),
            0
        );
    });
    let Some(_search_bit_drop) = SearchBitDrop::apply(&locked) else {
        return;
    };

    // A directory that the server cannot traverse must never be listed as healthy.
    let out = output.capture_stdout(|capture| {
        assert_eq!(world.root(&["list"], capture), 0);
    });
    let rows: Vec<_> = out
        .lines()
        .filter(|line| line.starts_with("locked"))
        .collect();
    let [row] = rows.as_slice() else {
        panic!("expected one locked row in: {out}");
    };
    assert!(row.contains("NOT READABLE"), "{row}");
    assert!(!row.contains("present"), "{row}");
}

#[test]
fn data_dir_from_env_equals_config_data_dir_set_unset_and_against_a_conf_that_tries_to_set_it() {
    // The lock locator and config loader must agree on which directory the command edits.
    let world = World::new(None, None).unwrap();
    let inputs = InvocationInputs::capture_for(world.env()).unwrap();
    assert_eq!(
        ConfigLoader::data_dir_from(
            inputs.environment(),
            inputs.legacy_probe_dir(),
            inputs.cwd()
        )
        .unwrap(),
        inputs.load().unwrap().data_dir
    );

    let world = World::new(None, None).unwrap();
    let home = world.tmp("home");
    let probe = world.tmp("probe");
    fs::create_dir(&probe).unwrap();
    let env = IndexMap::from([("HOME".into(), home.to_str().unwrap().into())]);
    let located = ConfigLoader::data_dir_from(&env, &probe, &probe).unwrap();
    assert_eq!(located, home.join(".plainbase"));
    assert_eq!(
        located,
        ConfigLoader::from_env_and_file(&env, &probe, &probe)
            .unwrap()
            .data_dir
    );

    // The file is selected using DATA_DIR, so a value inside it cannot move that selection.
    let world = World::new(
        Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/ignored_data_dir.toml"
        ))),
        None,
    )
    .unwrap();
    let inputs = InvocationInputs::capture_for(world.env()).unwrap();
    let config = inputs.load().unwrap();
    assert_eq!(
        ConfigLoader::data_dir_from(
            inputs.environment(),
            inputs.legacy_probe_dir(),
            inputs.cwd()
        )
        .unwrap(),
        config.data_dir
    );
    assert_eq!(config.data_dir, world.data);
}

#[test]
fn adding_a_name_that_already_exists_is_refused_hocon_would_field_merge_it_and_silently_repoint_the_path()
 {
    let world = World::new(None, None).unwrap();
    let a = world.tmp("notes");
    let b = world.tmp("notes2");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let output = CommandOutputCapture::default();
    output.capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "notes", a.to_str().unwrap()], capture),
            0
        );
    });
    let err = output.capture_stderr(|capture| {
        assert_eq!(
            world.root(&["add", "notes", b.to_str().unwrap()], capture),
            1
        );
    });
    assert!(err.contains("already exists"), "{err}");
    // Adding an existing name must not silently repoint the root to a new tree.
    let config = world.config().unwrap();
    let extras: Vec<_> = config
        .roots
        .extras()
        .map(|root| root.local_path())
        .collect();
    assert_eq!(extras, [Some(a.as_path())]);
}

#[test]
fn removing_a_root_that_is_not_there_and_removing_one_plainbase_conf_declares_are_both_refused() {
    let world = World::new(Some(OPERATOR_HAND), None).unwrap();
    world.rewrite_main().unwrap();
    let output = CommandOutputCapture::default();
    let missing = output.capture_stderr(|capture| {
        assert_eq!(world.root(&["remove", "ghost"], capture), 1);
    });
    assert!(missing.contains("no such root"), "{missing}");
    let operator = output.capture_stderr(|capture| {
        assert_eq!(world.root(&["remove", "hand"], capture), 1);
    });
    assert!(
        operator.contains("declared in plainbase.toml"),
        "{operator}"
    );
}

#[test]
fn every_legal_root_name_round_trips_through_the_real_loader_including_the_hocon_directives_among_them()
 {
    let world = World::new(None, None).unwrap();
    let names: Vec<_> = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_command/root_names.txt"
    ))
    .lines()
    .collect();
    assert_eq!(names.len(), 3);
    let output = CommandOutputCapture::default();
    for name in &names {
        let path = world.tmp(name);
        fs::create_dir(&path).unwrap();
        output.capture_stdout(|capture| {
            assert_eq!(
                world.root(&["add", name, path.to_str().unwrap()], capture),
                0
            );
        });
    }

    // Even a plausible serialization can parse differently. Reload each spelling from disk.
    let config = world.config().unwrap();
    let actual: Vec<_> = config
        .roots
        .list()
        .iter()
        .map(|root| root.name.value())
        .collect();
    let expected: Vec<_> = std::iter::once("docs")
        .chain(names.iter().copied())
        .collect();
    assert_eq!(actual, expected);
    for name in names {
        let matches: Vec<_> = config
            .roots
            .extras()
            .filter(|root| root.name.value() == name)
            .map(|root| root.local_path())
            .collect();
        assert_eq!(matches, [Some(world.tmp(name).as_path())], "{name}");
    }
}

#[test]
fn adding_another_managed_root_preserves_existing_presentation_and_membership_settings() {
    let world = World::new(
        None,
        Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/managed_notes_presentation.toml"
        ))),
    )
    .unwrap();
    let extra = world.tmp("extra");
    fs::create_dir(&extra).unwrap();
    CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "extra", extra.to_str().unwrap()], capture),
            0
        );
    });

    let config = world.config().unwrap();
    let matches: Vec<_> = config
        .roots
        .extras()
        .filter(|root| root.name.value() == "notes")
        .collect();
    let [notes] = matches.as_slice() else {
        panic!("expected one notes root, got {matches:?}");
    };
    assert_eq!(notes.display_name.as_deref(), Some("Team Notes"));
    // An explicit empty include list admits nothing. Absence would restore the default policy.
    assert_eq!(notes.includes.as_deref(), Some([].as_slice()));
    assert_eq!(notes.excludes, ["private/**"]);
    assert_eq!(
        notes.folder_labels,
        IndexMap::from([("guides/setup".to_owned(), "Setup".to_owned())])
    );
}

#[test]
fn an_unexpected_failure_is_exit_1_through_the_commands_own_funnel_never_a_stack_trace_at_the_operator()
 {
    let world = World::new(None, None).unwrap();
    let path = "/tmp/with\nnewline";
    // Serialization rejects the newline before the loader runs, so its typed error must
    // reach the command's own diagnostic handler without publishing the candidate.
    assert_eq!(
        world.root(&["add", "notes", path], &CommandOutputCapture::default()),
        1
    );
    assert!(!world.managed_config().try_exists().unwrap());
}

#[test]
fn a_missing_extra_path_is_accepted_the_server_degrades_it_to_503_so_the_cli_must_not_be_stricter()
{
    let world = World::new(None, None).unwrap();
    let path = Path::new("/mnt/not-mounted-yet");
    // Serve skips the gate check for a missing extra and can start with that root unavailable.
    CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(
            world.root(&["add", "notyet", path.to_str().unwrap()], capture),
            0
        );
    });
    let config = world.config().unwrap();
    let paths: Vec<_> = config
        .roots
        .extras()
        .map(|root| root.local_path())
        .collect();
    assert_eq!(paths, [Some(path)]);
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
