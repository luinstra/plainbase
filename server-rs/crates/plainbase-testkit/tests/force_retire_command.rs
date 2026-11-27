//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/ForceRetireCommandTest.kt`.
//!
//! The offline command exercises a real app database. Malformed arguments are checked after
//! taking the data lock. Refusal for an unregistered root also proves that the command reached
//! its handler, since an unknown subcommand exits at the earlier usage gate. Retrying a
//! successful retirement must be idempotent.

use std::ffi::OsString;
use std::sync::Arc;
use std::{fs, io};

use plainbase_cli::cli::AdminCommand;
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::IdMapRepository;
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_fs::{DataDirLock, Marker};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use plainbase_testkit::local_root;

#[path = "support/command.rs"]
pub mod command;
#[path = "force_retire_command/rebind.rs"]
pub mod rebind;

use command::{CommandFixtureError, CommandOutputFixture};

pub const ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

pub fn with_config<T>(
    block: impl FnOnce(&PlainbaseConfig) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let data = tempfile::Builder::new()
        .prefix("pb-force-retire")
        .tempdir()?;
    let content = data.path().join("content");
    fs::create_dir(&content)?;
    let config = PlainbaseConfig {
        roots: Arc::new(RootsConfig::of(
            vec![local_root(RootName::PRIMARY.value(), &content, true)?],
            RootsOrigin::Explicit,
            true,
            Default::default(),
        )?),
        ..PlainbaseConfig::new(content, data.path().to_owned(), "127.0.0.1".to_owned(), 0)
    };
    let result = block(&config);
    let cleanup = data.close();
    let value = result?;
    cleanup?;
    Ok(value)
}

pub fn seed_binding(config: &PlainbaseConfig, rel: &str) -> Result<(), CommandFixtureError> {
    let path = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require(rel)?,
    };
    rebind::bind(&config.app_database_path(), &path, PageId::require(ID)?)?;
    Ok(())
}

fn run(
    config: &PlainbaseConfig,
    args: &[&str],
) -> Result<(i32, CommandOutputFixture), CommandFixtureError> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let out = CommandOutputFixture::default();
    let exit = AdminCommand::run(
        &args,
        config,
        &out.output,
        || Ok(Some(config.clone())),
        DatabaseFactory::create_driver,
    )?;
    Ok((exit, out))
}

fn inspect_bindings(
    config: &PlainbaseConfig,
    inspect: impl FnOnce(&SqlDelightIdMapRepository) -> Result<(), CommandFixtureError>,
) -> Result<(), CommandFixtureError> {
    let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
    let result = inspect(&SqlDelightIdMapRepository::new(Arc::clone(&db)));
    let cleanup = db.close();
    result?;
    cleanup?;
    Ok(())
}

#[test]
fn a_malformed_root_slug_exit_2_usage_lock_free() -> Result<(), CommandFixtureError> {
    with_config(|config| {
        let (exit, _) = run(config, &["force-retire", "a/b", ID])?;
        assert_eq!(exit, 2);
        Ok(())
    })
}

#[test]
fn a_malformed_id_exit_2_usage() -> Result<(), CommandFixtureError> {
    with_config(|config| {
        assert_eq!(run(config, &["force-retire", "docs", "not-a-uuid"])?.0, 2);
        Ok(())
    })
}

#[test]
fn wrong_arity_too_few_too_many_exit_2() -> Result<(), CommandFixtureError> {
    with_config(|config| {
        assert_eq!(run(config, &["force-retire", "docs"])?.0, 2);
        assert_eq!(run(config, &["force-retire", "docs", ID, "extra"])?.0, 2);
        Ok(())
    })
}

#[test]
fn an_unregistered_root_exit_1_with_the_named_message_this_is_also_the_locked_subcommands_wiring_proof_not_exit_2()
-> Result<(), CommandFixtureError> {
    with_config(|config| {
        let (exit, out) = run(config, &["force-retire", "ghost", ID])?;
        assert_eq!(exit, 1);
        let stderr = out.stderr();
        assert!(
            stderr.contains("root 'ghost' is not registered"),
            "{stderr}"
        );
        Ok(())
    })
}

#[test]
fn a_registered_root_with_no_live_binding_for_the_id_exit_1() -> Result<(), CommandFixtureError> {
    with_config(|config| {
        let (exit, out) = run(config, &["force-retire", "docs", ID])?;
        assert_eq!(exit, 1);
        let stderr = out.stderr();
        assert!(stderr.contains("no live binding"), "{stderr}");
        Ok(())
    })
}

#[test]
fn a_live_binding_reaps_exit_0_force_retired_a_second_call_is_idempotent_exit_0_already_retired()
-> Result<(), CommandFixtureError> {
    with_config(|config| {
        seed_binding(config, "guides/a.md")?;

        let (exit, reap) = run(config, &["force-retire", "docs", ID])?;
        assert_eq!(exit, 0);
        let stdout = reap.stdout();
        assert!(stdout.contains("force-retired"), "{stdout}");

        let (exit, again) = run(config, &["force-retire", "docs", ID])?;
        assert_eq!(exit, 0);
        let stdout = again.stdout();
        assert!(stdout.contains("already retired"), "{stdout}");
        Ok(())
    })
}

#[test]
fn a_policy_hidden_live_binding_can_be_force_retired() -> Result<(), CommandFixtureError> {
    with_config(|config| {
        let [root] = config.roots.list() else {
            return Err("force-retire fixture requires one root".into());
        };
        let hidden_config = PlainbaseConfig {
            roots: Arc::new(RootsConfig::of(
                vec![plainbase_domain::root::Root {
                    includes: Some(vec!["public/**".into()]),
                    ..root.clone()
                }],
                RootsOrigin::Explicit,
                true,
                Default::default(),
            )?),
            ..config.clone()
        };
        seed_binding(&hidden_config, "private/hidden.md")?;

        let (exit, out) = run(&hidden_config, &["force-retire", "docs", ID])?;
        assert_eq!(exit, 0);
        let stdout = out.stdout();
        assert!(stdout.contains("force-retired"), "{stdout}");

        let id = PageId::require(ID)?;
        inspect_bindings(&hidden_config, |repo| {
            assert!(repo.binding_in_root(&RootName::PRIMARY, id)?.is_none());
            assert_eq!(
                repo.retired_at(&RootName::PRIMARY, id)?.map(|row| row.path),
                Some(RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require("private/hidden.md")?,
                })
            );
            Ok(())
        })
    })
}

#[test]
fn a_same_id_re_bind_before_the_binding_lookup_refuses_retirement_and_leaves_the_binding_live()
-> Result<(), CommandFixtureError> {
    with_config(|config| {
        let path = RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("guides/a.md")?,
        };
        seed_binding(config, &path.path.value())?;
        let id = PageId::require(ID)?;
        let rebind = rebind::RebindBeforeBindingLookup::default();
        let out = CommandOutputFixture::default();
        let exit = AdminCommand::run(
            &["force-retire".into(), "docs".into(), ID.into()],
            config,
            &out.output,
            || Ok(Some(config.clone())),
            |database| rebind.open(database, path, id),
        );
        rebind.check_bind_result()?;
        assert_eq!(exit?, 1);
        let stderr = out.stderr();
        assert!(stderr.contains("refused to retire"), "{stderr}");

        inspect_bindings(config, |repo| {
            assert!(repo.binding_in_root(&RootName::PRIMARY, id)?.is_some());
            assert!(repo.retired_at(&RootName::PRIMARY, id)?.is_none());
            Ok(())
        })
    })
}

#[test]
fn a_held_roots_lock_refuses_force_retire_without_mutation_then_the_same_command_succeeds_after_release()
-> Result<(), CommandFixtureError> {
    with_config(|config| {
        seed_binding(config, "guides/a.md")?;
        let lock = DataDirLock::try_acquire(&config.data_dir, Marker::Roots)?
            .ok_or_else(|| io::Error::other("could not acquire fixture roots lock"))?;

        let (exit, refused) = run(config, &["force-retire", "docs", ID])?;
        assert_eq!(exit, 1);
        let stderr = refused.stderr();
        assert!(stderr.contains("root` command is holding"), "{stderr}");
        inspect_bindings(config, |repo| {
            assert!(
                repo.binding_in_root(&RootName::PRIMARY, PageId::require(ID)?)?
                    .is_some()
            );
            Ok(())
        })?;
        lock.release()?;

        let (exit, retried) = run(config, &["force-retire", "docs", ID])?;
        assert_eq!(exit, 0);
        let stdout = retried.stdout();
        assert!(stdout.contains("force-retired"), "{stdout}");
        Ok(())
    })
}

#[test]
fn a_concurrent_root_remove_that_detaches_the_root_before_the_retirement_refuse_fresh_registry_re_read_under_roots_lock()
-> Result<(), CommandFixtureError> {
    with_config(|after_remove| {
        let extra_content = after_remove.data_dir.join("extra");
        fs::create_dir(&extra_content)?;
        let extra = local_root("extra", &extra_content, true)?;
        let path = RootedPath {
            root: extra.name.clone(),
            path: TreePath::require("notes/b.md")?,
        };
        let id = PageId::require(ID)?;
        let mut roots = after_remove.roots.list().to_vec();
        roots.push(extra);
        // The command's initial snapshot still registers extra. Its reload sees the committed removal.
        let config = PlainbaseConfig {
            roots: Arc::new(RootsConfig::of(
                roots,
                RootsOrigin::Explicit,
                true,
                Default::default(),
            )?),
            ..after_remove.clone()
        };
        rebind::bind(&config.app_database_path(), &path, id)?;

        let out = CommandOutputFixture::default();
        let exit = AdminCommand::run(
            &["force-retire".into(), "extra".into(), ID.into()],
            &config,
            &out.output,
            || Ok(Some(after_remove.clone())),
            DatabaseFactory::create_driver,
        )?;
        assert_eq!(exit, 1);
        let stderr = out.stderr();
        assert!(
            stderr.contains("root 'extra' is not registered"),
            "{stderr}"
        );

        // The detached root's binding must stay live so the command does not promise a false 410.
        inspect_bindings(&config, |repo| {
            assert!(repo.binding_in_root(&path.root, id)?.is_some());
            Ok(())
        })
    })
}

#[test]
fn an_unknown_subcommand_exit_2_the_pre_lock_usage_gate_and_force_retire_is_not_one_of_them()
-> Result<(), CommandFixtureError> {
    with_config(|config| {
        assert_eq!(run(config, &["flush-cache"])?.0, 2);
        Ok(())
    })
}
