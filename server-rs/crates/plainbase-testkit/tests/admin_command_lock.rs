//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/AdminCommandLockTest.kt`.

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use plainbase_cli::cli::AdminCommand;
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::repository::{AgentMode, ApiTokenMeta, ApiTokenRepository, StoreError};
use plainbase_fs::{DataDirLock, Marker};
use plainbase_store::sqldelight::{
    AppDbCleanupFailure, DatabaseFactory, SqlDelightApiTokenRepository,
};
use serde_json::{Value, json};
use tracing::Level;

#[path = "support/command.rs"]
pub mod command;
#[path = "support/log_capture.rs"]
mod log_capture;
use command::CommandOutputFixture;
use log_capture::{LogCapture, captured};

fn config(data: &Path) -> PlainbaseConfig {
    let mut config =
        PlainbaseConfig::new(data.join("content"), data.to_owned(), "127.0.0.1".into(), 0);
    config.auth.mode = AuthMode::Off;
    config
}

fn with_data(test: impl FnOnce(&Path)) {
    let data = tempfile::Builder::new()
        .prefix("pb-admin-lock")
        .tempdir()
        .unwrap();
    test(data.path());
}

fn run(config: &PlainbaseConfig, args: &[&str]) -> i32 {
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    let fixture = CommandOutputFixture::default();
    run_captured(config, &args, &fixture)
}

fn run_captured(
    config: &PlainbaseConfig,
    args: &[OsString],
    fixture: &CommandOutputFixture,
) -> i32 {
    AdminCommand::run(
        args,
        config,
        &fixture.output,
        || Ok(Some(config.clone())),
        DatabaseFactory::create_driver,
    )
    .unwrap()
}

fn stored_tokens(config: &PlainbaseConfig) -> Vec<ApiTokenMeta> {
    let database = Arc::new(DatabaseFactory::create_driver(&config.app_database_path()).unwrap());
    let rows = SqlDelightApiTokenRepository::new(Arc::clone(&database)).all();
    database.close().unwrap();
    rows.unwrap()
}

#[test]
fn mint_token_refuses_with_exit_1_when_a_server_holds_the_lock_then_succeeds_once_released() {
    with_data(|data| {
        let config = config(data);
        let held = DataDirLock::try_acquire(data, Marker::DataDir)
            .unwrap()
            .unwrap();
        assert_eq!(run(&config, &["mint-token", "ci"]), 1);
        held.release().unwrap();
        assert_eq!(run(&config, &["mint-token", "ci"]), 0);
    });
}

#[test]
fn grant_role_refuses_with_exit_1_when_a_server_holds_the_lock_then_succeeds_once_released() {
    with_data(|data| {
        let config = config(data);
        let held = DataDirLock::try_acquire(data, Marker::DataDir)
            .unwrap()
            .unwrap();
        let args = ["grant-role", "builtin", "u1", "admin"];
        assert_eq!(run(&config, &args), 1);
        held.release().unwrap();
        assert_eq!(run(&config, &args), 0);
    });
}

#[test]
fn an_unknown_subcommand_returns_exit_2_usage_even_when_a_server_holds_the_lock_no_exit_code_shift()
{
    with_data(|data| {
        let config = config(data);
        let held = DataDirLock::try_acquire(data, Marker::DataDir)
            .unwrap()
            .unwrap();
        assert_eq!(run(&config, &["bogus-subcommand"]), 2);
        held.release().unwrap();
    });
}

#[test]
fn surplus_positional_args_are_a_usage_error_exit_2_the_valid_arities_succeed_a2_amber() {
    with_data(|data| {
        let config = config(data);
        assert_eq!(run(&config, &["mint-token", "ci", "read-only", "extra"]), 2);
        assert_eq!(run(&config, &["revoke-token", "some-id", "extra"]), 2);
        assert_eq!(run(&config, &["mint-token", "ci"]), 0);
        assert_eq!(run(&config, &["mint-token", "ci", "commit"]), 0);
        assert_eq!(run(&config, &["revoke-token", "some-id"]), 0);
    });
}

#[test]
fn missing_operands_and_invalid_enum_values_return_usage_without_mutating_state() {
    with_data(|data| {
        let config = config(data);
        assert_eq!(run(&config, &["mint-token"]), 2);
        assert_eq!(run(&config, &["mint-token", "ci", "root"]), 2);
        assert_eq!(run(&config, &["revoke-token"]), 2);
        assert_eq!(run(&config, &["grant-role", "proxy", "carol"]), 2);
        assert_eq!(run(&config, &["grant-role", "proxy", "carol", "owner"]), 2);
        assert_eq!(run(&config, &["list-tokens"]), 0);
    });
}

#[test]
fn list_tokens_rejects_positional_arguments_and_remains_available_after_the_usage_error() {
    with_data(|data| {
        let config = config(data);
        assert_eq!(run(&config, &["list-tokens", "extra"]), 2);
        assert_eq!(run(&config, &["list-tokens"]), 0);
    });
}

#[test]
fn setup_token_validates_arguments_and_auth_mode_before_trying_to_acquire_the_data_lock() {
    with_data(|data| {
        let config = config(data);
        let held = DataDirLock::try_acquire(data, Marker::DataDir)
            .unwrap()
            .unwrap();
        assert_eq!(run(&config, &["setup-token", "--force", "extra"]), 2);
        assert_eq!(run(&config, &["setup-token"]), 2);
        held.release().unwrap();
    });
}

#[test]
fn admin_argv_matches_the_acceptance_fixture() {
    let cases: Vec<(Vec<String>, Value)> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/admin_command/arguments.json"
    )))
    .unwrap();
    assert_eq!(cases.len(), 17);

    for (argv, expected) in cases {
        with_data(|data| {
            let config = config(data);
            let output = CommandOutputFixture::default();
            let args: Vec<_> = argv.iter().map(OsString::from).collect();
            let exit = run_captured(&config, &args, &output);
            if expected == 2 {
                assert_eq!(exit, 2, "{argv:?}");
                assert!(output.stdout().is_empty(), "{argv:?}");
                return;
            }

            assert_eq!(exit, 0, "{argv:?}: {}", output.stderr());
            if expected == 0 {
                assert!(output.stdout().contains("Usage: plainbase admin"));
                assert!(output.stderr().is_empty());
                return;
            }
            match expected["command"].as_str().unwrap() {
                "mint-token" => {
                    let rows = stored_tokens(&config);
                    let [row] = rows.as_slice() else {
                        panic!("expected one token row for {argv:?}");
                    };
                    assert_eq!(
                        json!({"command": "mint-token", "label": row.agent_label, "mode": row.mode.name()}),
                        expected,
                        "{argv:?}"
                    );
                }
                "grant-role" => {
                    let role = expected["role"].as_str().unwrap().to_ascii_lowercase();
                    let issuer = expected["issuer"].as_str().unwrap();
                    let id = expected["external_id"].as_str().unwrap();
                    assert_eq!(
                        output.stdout(),
                        format!("granted role {role} to {issuer}/{id}\n"),
                        "{argv:?}"
                    );
                }
                "list-tokens" => assert_eq!(output.stdout(), "tokens: 0\n", "{argv:?}"),
                command => panic!("unknown expected request {command:?} for {argv:?}"),
            }
        });
    }
}

#[test]
fn setup_token_bad_flag_is_usage_before_the_held_lock() {
    with_data(|data| {
        let mut config = config(data);
        config.auth.mode = AuthMode::Builtin;
        let held = DataDirLock::try_acquire(data, Marker::DataDir)
            .unwrap()
            .unwrap();
        assert_eq!(run(&config, &["setup-token", "--bad"]), 2);
        assert_eq!(run(&config, &["setup-token"]), 1);
        assert!(!config.app_database_path().exists());
        held.release().unwrap();
    });
}

#[test]
fn a_driver_open_failure_precedes_mint_tokens_missing_label() {
    with_data(|data| {
        let config = config(data);
        let output = CommandOutputFixture::default();
        let args = ["mint-token".into()];
        let app_db = config.app_database_path();
        // A directory at the database filename makes the real SQLite opener fail.
        std::fs::create_dir(&app_db).unwrap();
        let exit = run_captured(&config, &args, &output);
        assert_eq!(exit, 1);
        assert_eq!(output.stderr(), "admin: unexpected failure\n");
        assert!(output.stdout().is_empty());

        std::fs::remove_dir(&app_db).unwrap();
        let output = CommandOutputFixture::default();
        assert_eq!(run_captured(&config, &args, &output), 2);
    });
}

#[test]
fn driver_open_error_logs_suppressed_closes_once_in_order() {
    with_data(|data| {
        let config = config(data);
        let output = CommandOutputFixture::default();
        let logs = LogCapture::new(Level::ERROR, None);
        let exit = tracing::subscriber::with_default(logs.clone(), || {
            AdminCommand::run(
                &["list-tokens".into()],
                &config,
                &output.output,
                || Ok(Some(config.clone())),
                |_| {
                    let close = AppDbCleanupFailure {
                        primary: Arc::new(StoreError::new("first connection close failed")),
                        suppressed: vec![Arc::new(StoreError::new(
                            "second connection close failed",
                        ))],
                    };
                    let open = AppDbCleanupFailure {
                        primary: StoreError::new("migration failed"),
                        suppressed: vec![Arc::new(StoreError::caused_by(close.to_string(), close))],
                    };
                    Err(StoreError::caused_by(open.to_string(), open))
                },
            )
        })
        .unwrap();
        assert_eq!(exit, 1);
        assert_eq!(output.stderr(), "admin: unexpected failure\n");
        assert!(output.stdout().is_empty());
        assert_eq!(
            captured(&logs),
            [(
                "admin command failed".into(),
                "migration failed; suppressed: first connection close failed; suppressed: second connection close failed"
                    .into(),
            )]
        );
    });
}

#[test]
fn flag_like_mint_labels_and_revoke_id_are_literal_positionals() {
    with_data(|data| {
        let config = config(data);
        let output = CommandOutputFixture::default();
        let help = ["mint-token".into(), "--help".into()];
        assert_eq!(run_captured(&config, &help, &output), 0);
        assert!(
            output
                .stdout()
                .contains("Usage: plainbase admin mint-token")
        );
        assert!(output.stderr().is_empty());
        assert!(!config.app_database_path().exists());
        assert_eq!(run(&config, &["mint-token", "--help", "READ_ONLY"]), 0);
        assert_eq!(run(&config, &["mint-token", "--"]), 0);
        let mut labels: Vec<_> = stored_tokens(&config)
            .into_iter()
            .map(|row| {
                assert_eq!(row.mode, AgentMode::ReadOnly);
                row.agent_label
            })
            .collect();
        labels.sort_unstable();
        assert_eq!(labels, ["--", "--help"]);

        let output = CommandOutputFixture::default();
        let args = ["revoke-token".into(), "--".into()];
        assert_eq!(run_captured(&config, &args, &output), 0);
        assert_eq!(output.stdout(), "revoked token id: --\n");
    });
}
