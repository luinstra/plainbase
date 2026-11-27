//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/ForceRetireCommandNativeTest.kt`.
//!
//! Force-retire is the operator's way to clear a wedged id. Exercise the reap transaction on
//! the real SQLite adapter and reopen the same database so a fresh resolver sees the outcome.

use std::ffi::OsString;
use std::fs;
use std::sync::Arc;

use plainbase_cli::cli::AdminCommand;
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, StoreError};
use plainbase_domain::root::{RootName, RootRegistry, RootedPath};
use plainbase_domain::service::{IdResolution, PageRootResolver};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use plainbase_testkit::{allow_all_policies, local_root};

#[path = "support/command.rs"]
pub mod command;
#[path = "force_retire_command/rebind.rs"]
mod rebind;

use command::{CommandFixtureError, CommandOutputFixture};
use rebind::RebindBeforeBindingLookup;

fn with_seeded_extra<T>(
    block: impl FnOnce(&PlainbaseConfig, &RootedPath, PageId) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let data = tempfile::Builder::new()
        .prefix("pb-native-force-retire")
        .tempdir()?;
    let content = data.path().join("content");
    let extra_dir = data.path().join("extra");
    fs::create_dir(&content)?;
    fs::create_dir(&extra_dir)?;
    let config = PlainbaseConfig {
        roots: Arc::new(RootsConfig::of(
            vec![
                local_root(RootName::PRIMARY.value(), &content, true)?,
                local_root("extra", &extra_dir, true)?,
            ],
            RootsOrigin::Explicit,
            true,
            Default::default(),
        )?),
        ..PlainbaseConfig::new(content, data.path().to_owned(), "127.0.0.1".to_owned(), 0)
    };
    let path = RootedPath {
        root: RootName::require("extra")?,
        path: TreePath::require("guides/p.md")?,
    };
    let id = PageId::require("01010101-0101-0101-0101-010101010101")?;
    rebind::bind(&config.app_database_path(), &path, id)?;
    let result = block(&config, &path, id);
    let cleanup = data.close();
    let value = result?;
    cleanup?;
    Ok(value)
}

fn retire_args(id: PageId) -> [OsString; 3] {
    ["force-retire".into(), "extra".into(), id.to_string().into()]
}

#[test]
fn force_retire_reaps_a_live_binding_into_retired_binding_in_image()
-> Result<(), CommandFixtureError> {
    with_seeded_extra(|config, path, id| {
        let output = CommandOutputFixture::default();
        assert_eq!(
            AdminCommand::run(
                &retire_args(id),
                config,
                &output.output,
                || Ok(Some(config.clone())),
                DatabaseFactory::create_driver,
            )?,
            0
        );

        let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
        let repo = SqlDelightIdMapRepository::new(Arc::clone(&db));
        assert!(repo.roots_holding_id(id)?.is_empty());
        assert_eq!(
            repo.retired_at(&path.root, id)?
                .expect("missing tombstone")
                .path,
            *path
        );
        db.close()?;
        Ok(())
    })
}

#[test]
fn force_retire_un_wedges_the_id_a_fresh_resolver_over_the_same_file_reads_it_as_gone()
-> Result<(), CommandFixtureError> {
    with_seeded_extra(|config, path, id| {
        let output = CommandOutputFixture::default();
        assert_eq!(
            AdminCommand::run(
                &retire_args(id),
                config,
                &output.output,
                || Ok(Some(config.clone())),
                DatabaseFactory::create_driver,
            )?,
            0
        );

        let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
        let repo = Arc::new(SqlDelightIdMapRepository::new(Arc::clone(&db)));
        let registry = Arc::new(RootRegistry::of(config.roots.list().to_vec())?);
        let policies = allow_all_policies(registry.roots().iter().map(|root| root.name.clone()));
        let resolver = PageRootResolver::new(repo.clone(), registry, policies);
        // A tombstone without a live claimant resolves to None.
        assert_eq!(resolver.resolve(id)?, IdResolution::None);
        assert!(repo.retired_at(&path.root, id)?.is_some());
        assert!(!resolver.binds_live(&path.root, id)?);
        db.close()?;
        Ok(())
    })
}

#[test]
fn force_retire_refuses_a_same_id_re_bind_before_the_binding_lookup_in_image()
-> Result<(), CommandFixtureError> {
    with_seeded_extra(|config, path, id| {
        let output = CommandOutputFixture::default();
        let rebind = RebindBeforeBindingLookup::default();
        let open = |database: &std::path::Path| -> Result<_, StoreError> {
            rebind.open(database, path.clone(), id)
        };
        let exit = AdminCommand::run(
            &retire_args(id),
            config,
            &output.output,
            || Ok(Some(config.clone())),
            open,
        );
        rebind.check_bind_result()?;
        assert_eq!(exit?, 1);
        let stderr = output.stderr();
        assert!(
            stderr.contains(&format!(
                "admin force-retire: refused to retire {id} in root '{}'",
                path.root
            )),
            "{stderr}"
        );

        let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
        let repo = SqlDelightIdMapRepository::new(Arc::clone(&db));
        assert!(repo.binding_in_root(&path.root, id)?.is_some());
        db.close()?;
        Ok(())
    })
}
