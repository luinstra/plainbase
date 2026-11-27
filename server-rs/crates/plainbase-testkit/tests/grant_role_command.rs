//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/GrantRoleCommandTest.kt`.

use std::{ffi::OsString, sync::Arc};

use plainbase_cli::cli::AdminCommand;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::repository::{Role, RoleRepository};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightRoleRepository};

#[path = "support/command.rs"]
pub mod command;
use command::CommandOutputFixture;

/// Gives the command and repository reader a disposable state directory.
pub fn with_config(test: impl FnOnce(&PlainbaseConfig)) {
    let data = tempfile::Builder::new()
        .prefix("pb-grant-role")
        .tempdir()
        .unwrap();
    let config = PlainbaseConfig::new(
        data.path().join("content"),
        data.path().to_owned(),
        "127.0.0.1".into(),
        0,
    );
    test(&config);
}

/// Reopens the real database to observe the role the command persisted.
pub fn role_of(config: &PlainbaseConfig, issuer: &str, external_id: &str) -> Option<Role> {
    let database = Arc::new(DatabaseFactory::create_driver(&config.app_database_path()).unwrap());
    let role = SqlDelightRoleRepository::new(Arc::clone(&database)).role_of(issuer, external_id);
    database.close().unwrap();
    role.unwrap()
}

fn grant_role(config: &PlainbaseConfig, args: &[&str]) -> i32 {
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    let fixture = CommandOutputFixture::default();
    AdminCommand::run(
        &args,
        config,
        &fixture.output,
        || Ok(Some(config.clone())),
        DatabaseFactory::create_driver,
    )
    .unwrap()
}

#[test]
fn grant_role_upserts_a_builtin_role() {
    with_config(|config| {
        assert_eq!(
            grant_role(config, &["grant-role", "builtin", "alice", "admin"]),
            0
        );
        assert_eq!(role_of(config, "builtin", "alice"), Some(Role::Admin));
    });
}

#[test]
fn grant_role_upserts_a_proxy_keyed_role_the_proxy_first_admin_seam() {
    with_config(|config| {
        assert_eq!(
            grant_role(config, &["grant-role", "proxy", "bob@corp", "editor"]),
            0
        );
        assert_eq!(role_of(config, "proxy", "bob@corp"), Some(Role::Editor));
    });
}

#[test]
fn an_unknown_role_arg_exit_2_no_row_written() {
    with_config(|config| {
        assert_eq!(
            grant_role(config, &["grant-role", "builtin", "alice", "wizard"]),
            2
        );
        assert_eq!(role_of(config, "builtin", "alice"), None);
    });
}

#[test]
fn re_grant_overwrites_the_role_idempotent_upsert() {
    with_config(|config| {
        assert_eq!(
            grant_role(config, &["grant-role", "builtin", "alice", "viewer"]),
            0
        );
        assert_eq!(
            grant_role(config, &["grant-role", "builtin", "alice", "admin"]),
            0
        );
        assert_eq!(role_of(config, "builtin", "alice"), Some(Role::Admin));
    });
}

#[test]
fn missing_args_exit_2() {
    with_config(|config| {
        assert_eq!(grant_role(config, &["grant-role", "builtin"]), 2);
    });
}
