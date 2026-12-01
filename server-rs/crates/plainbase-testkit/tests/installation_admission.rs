//! Installation admission guards state-directory authority across startup and offline commands.

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_cli::cli::{
    AdminCommand, AdoptCommand, PathsCommand, ReindexCommand, RootCommand, managed_config,
};
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{exit_code, run_server};
use plainbase_config::{ConfigLoadError, InvocationInputs, ManagedRootsFile, PlainbaseConfig};
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
use plainbase_fs::{Marker, RealFileAtomics, close_file};
use plainbase_store::sqldelight::DatabaseFactory;

#[path = "support/command.rs"]
pub mod command;
use command::{AdmissionOutput, ProvisionTestOutput, Stage0cParentDeadline, probe_data_dir_lock};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

macro_rules! fixture {
    ($file:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/installation_admission/",
            $file
        ))
    };
}

pub fn admission_fixture<T, E: From<io::Error>>(
    body: impl FnOnce(&Path, &Path, &Path) -> Result<T, E>,
) -> Result<T, E> {
    let fixture = tempfile::Builder::new().prefix("pb-admission").tempdir()?;
    let base = fixture.path().canonicalize()?;
    let home = base.join("home");
    let content = base.join("content");
    fs::create_dir(&home)?;
    fs::create_dir(&content)?;
    body(&base, &home, &content)
}

pub fn admission_tree(state: &Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    fn visit(
        base: &Path,
        path: &Path,
        snapshot: &mut BTreeMap<PathBuf, Vec<u8>>,
    ) -> io::Result<()> {
        // A file link can contribute bytes, but a directory link cannot extend the walk.
        if fs::symlink_metadata(path)?.is_dir() {
            for entry in fs::read_dir(path)? {
                visit(base, &entry?.path(), snapshot)?;
            }
        } else if path.is_file() {
            let relative = path.strip_prefix(base).map_err(io::Error::other)?;
            snapshot.insert(relative.to_owned(), fs::read(path)?);
        }
        Ok(())
    }

    let mut snapshot = BTreeMap::new();
    visit(state, state, &mut snapshot)?;
    Ok(snapshot)
}

#[test]
fn accepted_alias_keeps_canonical_authority_while_unavailable_candidates_and_pending_startup_remain_strict()
-> TestResult {
    admission_fixture(|base, home, content| {
        let state = home.join(".plainbase");
        fs::create_dir(&state)?;
        let target = base.join("target");
        let alias = base.join("alias");
        fs::create_dir(&target)?;
        symlink(&target, &alias)?;
        ManagedRootsFile::write_atomically(
            &state.join(PlainbaseConfig::MANAGED_ROOTS_FILE),
            ManagedRootsFile::serialize(&[Root::new(
                RootName::require("extra")?,
                RootBackend::Local {
                    path: alias.clone(),
                },
                false,
                HistoryMode::Off,
            )])?
            .as_bytes(),
            &RealFileAtomics,
        )?;
        let mut env = home_content(home, content);
        select_state(&mut env, &state);
        env.insert("PLAINBASE_GIT_ENABLED".into(), "false".into());
        let inputs = InvocationInputs::new(env, base.into(), base.into())?;
        seed_database(&state)?;
        let accepted = admission_tree(&state)?;

        // The extra hop keeps the same final target and leaves the configured root unchanged.
        symlink(&target, base.join("intermediate"))?;
        fs::remove_file(&alias)?;
        symlink("intermediate", &alias)?;
        serve_with_unchanged_admission_tree(&inputs, &state, &accepted)?;

        fs::remove_dir(&target)?;
        let before_outage = admission_tree(&state)?;
        serve_with_unchanged_admission_tree(&inputs, &state, &before_outage)?;
        Ok(())
    })
}

#[test]
fn ignored_local_object_input_presence_is_diagnostic_at_ordinary() -> TestResult {
    ignored_local_object_input(true)
}

#[test]
fn ignored_local_object_input_presence_is_diagnostic_at_writer() -> TestResult {
    ignored_local_object_input(false)
}

fn ignored_local_object_input(ordinary: bool) -> TestResult {
    admission_fixture(|base, home, content| {
        let state = home.join(".plainbase");
        let mut env = home_content(home, content);
        select_state(&mut env, &state);
        env.insert("PLAINBASE_GIT_ENABLED".into(), "false".into());
        env.insert("PLAINBASE_S3_BUCKET".into(), "ignored-bucket".into());
        let earlier = InvocationInputs::new(env.clone(), base.into(), base.into())?;
        let status = admin(&["list-tokens"], &earlier)?;
        if status != 0 {
            return Err(format!("cannot prepare the local database: admin exited {status}").into());
        }
        env.shift_remove("PLAINBASE_S3_BUCKET");
        let current = InvocationInputs::new(env, base.into(), base.into())?;
        let before = admission_tree(&state)?;
        let db = state.join("plainbase.db");
        let identity = file_identity(&db)?;

        if ordinary {
            serve_with_unchanged_admission_tree(&current, &state, &before)?;
        } else {
            assert_eq!(admin(&["list-tokens"], &current)?, 0);
            assert_eq!(admission_tree(&state)?, before);
        }
        assert_eq!(file_identity(&db)?, identity);
        Ok(())
    })
}

#[test]
fn normalized_content_dir_still_requires_the_caller_config_to_match_captured_raw_invocation_inputs()
-> TestResult {
    admission_fixture(|base, home, content| {
        let state = home.join(".plainbase");
        let mut env = home_content(home, content);
        select_state(&mut env, &state);
        fs::create_dir(&state)?;
        seed_database(&state)?;
        let before = admission_tree(&state)?;

        // Send the raw dot spelling through the invocation loader used by the command.
        env.insert("CONTENT_DIR".into(), format!("{}/.", content.display()));
        let equivalent = InvocationInputs::new(env, base.into(), base.into())?;
        assert_eq!(admin(&["list-tokens"], &equivalent)?, 0);
        assert_eq!(admission_tree(&state)?, before);
        Ok(())
    })
}

#[test]
fn recognized_legacy_config_through_an_implicit_state_directory_alias_retains_ordinary_absent_db_startup()
-> TestResult {
    admission_fixture(|base, home, content| {
        let target = base.join("legacy-state");
        fs::create_dir(&target)?;
        symlink(&target, home.join(".plainbase"))?;
        let inputs = InvocationInputs::new(home_content(home, content), base.into(), base.into())?;

        let legacy = target.join("plainbase.conf");
        write_fixture(&legacy, fixture!("legacy.conf").trim_end_matches('\n'))?;
        assert!(matches!(
            inputs.load(),
            Err(ConfigLoadError::UnconvertedOperator { .. })
        ));
        fs::remove_file(legacy)?;

        write_fixture(&target.join("plainbase.toml"), fixture!("alias.toml"))?;
        serve_to_start(&inputs, &ServerOpeners::default())?;
        assert!(target.join("plainbase.db").is_file());
        Ok(())
    })
}

#[test]
fn explicit_data_dir_at_home_physical_location_preserves_ordinary_absent_db_creation_and_existing_config_implicit_startup()
-> TestResult {
    let cases: Vec<_> = fixture!("startup-cases.txt").lines().collect();
    assert_eq!(cases.len(), 3);
    for kind in cases {
        admission_fixture(|base, home, content| -> TestResult {
            let state = home.join(".plainbase");
            let db = state.join("plainbase.db");
            let mut env = home_content(home, content);
            env.insert("PLAINBASE_GIT_ENABLED".into(), "false".into());
            match kind {
                "explicit" => select_state(&mut env, &state),
                "config" => {
                    fs::create_dir(&state)?;
                    write_fixture(&state.join("plainbase.toml"), fixture!("auth-off.toml"))?;
                }
                "supported-db" => {
                    fs::create_dir(&state)?;
                    DatabaseFactory::create_driver(&db)?.close()?;
                }
                _ => return Err(format!("unknown startup case: {kind}").into()),
            }
            let inputs = InvocationInputs::new(env, base.into(), base.into())?;
            serve_to_start(&inputs, &ServerOpeners::default())?;
            assert!(db.is_file(), "{kind}");
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn unexplained_implicit_state_refuses_and_invalid_configuration_keeps_its_earlier_diagnostic()
-> TestResult {
    admission_fixture(|base, home, content| {
        let state = home.join(".plainbase");
        fs::create_dir(&state)?;
        write_fixture(
            &state.join("unexplained"),
            fixture!("owner-data.txt").trim_end_matches('\n'),
        )?;
        let mut env = home_content(home, content);
        env.insert("PLAINBASE_HOST".into(), "0.0.0.0".into());
        let inputs = InvocationInputs::new(env, base.into(), base.into())?;
        let output = AdmissionOutput::default();

        let outcome = run_server(
            &inputs.load()?,
            &output,
            &ServerOpeners::default(),
            ServerRunControl::default(),
        );
        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        let errors = output.errors();
        assert!(errors.contains("binds 0.0.0.0 with auth.mode="), "{errors}");
        assert!(!errors.contains("local provision"), "{errors}");
        assert!(!state.join(Marker::DataDir.file_name()).try_exists()?);
        Ok(())
    })
}

#[test]
fn every_offline_caller_family_preserves_absent_db_behavior_in_both_selection_modes() -> TestResult
{
    let families: Vec<_> = fixture!("offline-families.txt").lines().collect();
    assert_eq!(families.len(), 6);
    for explicit in [false, true] {
        for &family in &families {
            admission_fixture(|base, home, content| -> TestResult {
                let state = home.join(".plainbase");
                let mut env = home_content(home, content);
                env.insert("PLAINBASE_AUTH_MODE".into(), "builtin".into());
                env.insert("PLAINBASE_GIT_ENABLED".into(), "false".into());
                if explicit {
                    select_state(&mut env, &state);
                }
                let inputs = InvocationInputs::new(env, base.into(), base.into())?;
                let config = inputs.load()?;
                let output = AdmissionOutput::default();
                let status = match family {
                    "list-tokens" | "setup-token" => admin(&[family], &inputs)?,
                    "adopt-record" => AdoptCommand::run(&[], &config, &output)?,
                    "adopt-materialize" => {
                        AdoptCommand::run(&["--write-ids".into()], &config, &output)?
                    }
                    "reindex" => ReindexCommand::run(&[], &config, &output)?,
                    "root" => {
                        let extra = base.join("extra");
                        fs::create_dir(&extra)?;
                        let root = |args: &[OsString]| {
                            RootCommand::run(args, inputs.environment().clone(), &output)
                        };
                        assert_eq!(
                            root(&["add".into(), "extra".into(), extra.into_os_string()]),
                            0
                        );
                        root(&["remove".into(), "extra".into()])
                    }
                    _ => return Err(format!("unknown offline caller family: {family}").into()),
                };
                assert_eq!(
                    status,
                    0,
                    "{family}, explicit={explicit}: {}",
                    output.errors()
                );
                assert_eq!(
                    state.join("plainbase.db").try_exists()?,
                    family != "root",
                    "{family}, explicit={explicit}"
                );
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn partial_controls_orphan_sidecars_indeterminate_db_and_deleted_enrollment_controls_refuse_every_mutating_family()
-> TestResult {
    let cases: Vec<_> = fixture!("sidecar-states.tsv").lines().collect();
    assert_eq!(cases.len(), 5);
    for case in cases {
        admission_fixture(|base, home, content| -> TestResult {
            let Some((file, seed)) = case.split_once('\t') else {
                return Err(format!("invalid sidecar case: {case}").into());
            };
            let state = home.join(".plainbase");
            fs::create_dir(&state)?;
            let path = state.join(file);
            match seed.split_once(':') {
                Some(("text", value)) => write_fixture(&path, value)?,
                Some(("sql", sql)) => {
                    let connection = rusqlite::Connection::open(&path)?;
                    connection.execute_batch(sql)?;
                    connection.close().map_err(|(_, error)| error)?;
                }
                Some(("empty", "")) => close_file(File::create_new(&path)?)?,
                _ => return Err(format!("unknown sidecar seed: {seed}").into()),
            }
            for marker in [Marker::DataDir, Marker::Roots] {
                close_file(File::create_new(state.join(marker.file_name()))?)?;
            }
            let mut env = home_content(home, content);
            env.shift_remove("HOME");
            select_state(&mut env, &state);
            env.insert("PLAINBASE_AUTH_MODE".into(), "builtin".into());
            env.insert("PLAINBASE_GIT_ENABLED".into(), "false".into());
            let inputs = InvocationInputs::new(env.clone(), base.into(), base.into())?;
            let config = inputs.load()?;
            let before = admission_tree(&state)?;

            let output = AdmissionOutput::default();
            assert_eq!(
                RootCommand::run(&["list".into()], env.clone(), &output),
                0,
                "{case}"
            );
            assert_eq!(
                AdoptCommand::run(
                    &["--write-ids".into(), "--dry-run".into()],
                    &config,
                    &output
                )?,
                0,
                "{case}"
            );
            assert_eq!(
                PathsCommand::run(
                    &["--json".into()],
                    &ProvisionTestOutput::default(),
                    &env,
                    base,
                    base
                ),
                0,
                "{case}"
            );
            assert_eq!(admission_tree(&state)?, before, "{case}");

            env.insert("PLAINBASE_HOST".into(), "127.0.0.1".into());
            env.insert("PLAINBASE_PORT".into(), "0".into());
            env.insert("PLAINBASE_AUTH_MODE".into(), "off".into());
            managed_config(&InvocationInputs::new(env, base.into(), base.into())?)?;
            assert_eq!(admission_tree(&state)?, before, "{case}");
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn a_real_ordinary_invocation_paused_after_builtin_load_refuses_after_anonymous_provisioning_before_driver_or_listener()
-> TestResult {
    admission_fixture(|base, home, content| {
        let state = home.join(".plainbase");
        fs::create_dir(&state)?;
        write_fixture(&state.join("plainbase.toml"), fixture!("auth-off.toml"))?;
        seed_database(&state)?;
        let mut env = home_content(home, content);
        select_state(&mut env, &state);
        let inputs = InvocationInputs::new(env, base.into(), base.into())?;
        serve_to_start(&inputs, &ServerOpeners::default())
    })
}

#[test]
fn an_ordinary_writer_winning_plainbase_lock_refuses_provisioning_before_intent_or_token_mint()
-> TestResult {
    admission_fixture(|base, home, content| {
        let state = home.join(".plainbase");
        let mut env = home_content(home, content);
        select_state(&mut env, &state);
        let config = InvocationInputs::new(env, base.into(), base.into())?.load()?;
        let observation = Arc::new(OnceLock::new());
        let observed = Arc::clone(&observation);
        let openers = ServerOpeners {
            open_driver: Arc::new(move |path| {
                // Sample from a fresh process while serve is inside the opener, before SQLite can create the file.
                observed.get_or_init(|| -> TestResult<_> {
                    let deadline = Stage0cParentDeadline::new(Duration::from_secs(10))?;
                    let lock = probe_data_dir_lock(&state, deadline, None)?;
                    Ok((lock, path.try_exists()?))
                });
                DatabaseFactory::create_driver(path)
            }),
            ..ServerOpeners::default()
        };
        let output = AdmissionOutput::default();
        let outcome = run_server(
            &config,
            &output,
            &openers,
            ServerRunControl {
                start_server: Box::new(|_, _| Ok(())),
                ..ServerRunControl::default()
            },
        );
        drop(openers);
        let (lock, db_exists) = Arc::into_inner(observation)
            .and_then(OnceLock::into_inner)
            .ok_or_else(|| {
                io::Error::other(format!(
                    "serve did not reach the driver opener: {outcome:?}"
                ))
            })??;
        assert_eq!(lock, "HELD");
        assert!(!db_exists);
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}: {}", output.errors());
        Ok(())
    })
}

#[test]
fn enrolled_input_drift_missing_controls_malformed_records_and_root_writes_refuse_without_app_mutation()
-> TestResult {
    admission_fixture(|_, home, content| {
        let state = home.join(".plainbase");
        fs::create_dir(&state)?;
        seed_database(&state)?;
        let mut env = home_content(home, content);
        select_state(&mut env, &state);
        env.insert("PLAINBASE_AUTH_MODE".into(), "builtin".into());
        let before = admission_tree(&state)?;
        let output = AdmissionOutput::default();
        assert_eq!(
            RootCommand::run(&["list".into()], env, &output),
            0,
            "{}",
            output.errors()
        );
        assert_eq!(admission_tree(&state)?, before);
        Ok(())
    })
}

#[test]
fn absolute_inputs_admit_another_cwd_but_relative_data_dir_preserves_its_original_path_base()
-> TestResult {
    admission_fixture(|base, home, content| {
        let state = home.join(".plainbase");
        let other = base.join("other");
        fs::create_dir(&state)?;
        seed_database(&state)?;
        fs::create_dir(&other)?;
        let mut env = home_content(home, content);
        // Preserve the dot spelling and pass the other CWD through the same captured invocation.
        env.insert("DATA_DIR".into(), format!("{}/.", state.display()));
        let inputs = InvocationInputs::new(env, other.clone(), other)?;
        assert_eq!(admin(&["list-tokens"], &inputs)?, 0);
        Ok(())
    })
}

fn home_content(home: &Path, content: &Path) -> IndexMap<String, String> {
    IndexMap::from([
        ("HOME".into(), home.to_string_lossy().into_owned()),
        ("CONTENT_DIR".into(), content.to_string_lossy().into_owned()),
    ])
}

fn select_state(env: &mut IndexMap<String, String>, state: &Path) {
    env.insert("DATA_DIR".into(), state.to_string_lossy().into_owned());
}

fn write_fixture(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(text.as_bytes()).and(close_file(file))
}

fn file_identity(path: &Path) -> io::Result<(u64, u64)> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other(
            "expected an unaliased regular database file",
        ));
    }
    Ok((metadata.dev(), metadata.ino()))
}

fn admin(args: &[&str], inputs: &InvocationInputs) -> TestResult<i32> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let config = inputs.load()?;
    AdminCommand::run(
        &args,
        &config,
        &AdmissionOutput::default(),
        || Ok(Some(inputs.load()?)),
        DatabaseFactory::create_driver,
    )
}

fn seed_database(state: &Path) -> TestResult {
    DatabaseFactory::create_driver(&state.join("plainbase.db"))?.close()?;
    close_file(File::create_new(state.join(Marker::DataDir.file_name()))?)?;
    Ok(())
}

fn serve_with_unchanged_admission_tree(
    inputs: &InvocationInputs,
    state: &Path,
    before: &BTreeMap<PathBuf, Vec<u8>>,
) -> TestResult {
    let observed = Arc::new(OnceLock::new());
    let sample = Arc::clone(&observed);
    let state = state.to_owned();
    let mut openers = ServerOpeners::default();
    let open_driver = Arc::clone(&openers.open_driver);
    // Admission has passed once the lifetime lock is held. Sample before boot can write derived data.
    openers.open_driver = Arc::new(move |path| {
        sample.get_or_init(|| admission_tree(&state));
        open_driver(path)
    });
    serve_to_start(inputs, &openers)?;
    drop(openers);
    let actual = Arc::into_inner(observed)
        .and_then(OnceLock::into_inner)
        .ok_or_else(|| io::Error::other("startup did not reach the database opener"))??;
    assert_eq!(&actual, before);
    Ok(())
}

fn serve_to_start(inputs: &InvocationInputs, openers: &ServerOpeners) -> TestResult {
    let started = Arc::new(AtomicBool::new(false));
    let mark_started = Arc::clone(&started);
    let output = AdmissionOutput::default();
    let outcome = run_server(
        &inputs.load()?,
        &output,
        openers,
        ServerRunControl {
            // The start observation returns immediately so the owner completes cleanup synchronously.
            start_server: Box::new(move |_, _| {
                mark_started.store(true, Ordering::Relaxed);
                Ok(())
            }),
            ..ServerRunControl::default()
        },
    );
    assert_eq!(exit_code(&outcome), 0, "{outcome:?}: {}", output.errors());
    assert!(started.load(Ordering::Relaxed));
    Ok(())
}
