//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/SetupTokenCommandTest.kt`.
//!
//! Exercise `admin setup-token [--force]` against a disposable data directory. The printed token
//! can be consumed by the same setup service the HTTP route uses.

use std::path::Path;
use std::sync::Arc;

use plainbase_cli::cli::{AdminCommand, CommandOutput};
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::kt;
use plainbase_domain::service::BootstrapOutcome;
use plainbase_store::sqldelight::DatabaseFactory;

#[path = "support/command.rs"]
pub mod command;

use command::{
    CommandFixtureError, CommandOutputFixture, fixture_invocation, setup_service_fixture,
};

pub fn config(data_dir: &Path, mode: AuthMode) -> PlainbaseConfig {
    let mut config = PlainbaseConfig::new(
        data_dir.join("content"),
        data_dir.to_owned(),
        "127.0.0.1".to_owned(),
        0,
    );
    config.auth.mode = mode;
    config
}

pub fn with_data<T>(
    run: impl FnOnce(&Path) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let data = tempfile::Builder::new()
        .prefix("pb-setup-token")
        .tempdir()?;
    run(data.path())
}

pub fn capture(
    run: impl FnOnce(&dyn CommandOutput) -> Result<i32, CommandFixtureError>,
) -> Result<(i32, String), CommandFixtureError> {
    // Token output is captured separately from tracing, so logging cannot precede it in stdout.
    let fixture = CommandOutputFixture::default();
    Ok((run(&fixture.output)?, fixture.stdout()))
}

fn run(
    args: &[&str],
    config: &PlainbaseConfig,
    output: &dyn CommandOutput,
) -> Result<i32, CommandFixtureError> {
    let args = args.iter().map(|&arg| arg.into()).collect::<Vec<_>>();
    let inputs = fixture_invocation(config)?;
    AdminCommand::run(
        &args,
        config,
        output,
        || Ok(Some(inputs.load()?)),
        DatabaseFactory::create_driver,
    )
}

fn consume_printed_token(
    config: &PlainbaseConfig,
    stdout: &str,
) -> Result<BootstrapOutcome, CommandFixtureError> {
    let token = kt::lines(stdout)
        .find(|line| !kt::is_blank(line))
        .ok_or("expected a setup token on stdout")?;
    // Reopen the same on-disk database so consumption proves the command persisted the token.
    let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
    let (setup, _) = setup_service_fixture(&db);
    let password = "pw".encode_utf16().collect::<Vec<_>>();
    let outcome = setup.consume_bootstrap(token, "alice", &password)?;
    db.close()?;
    Ok(outcome)
}

#[test]
fn setup_token_mints_on_an_empty_builtin_db_and_the_printed_token_consumes_successfully()
-> Result<(), CommandFixtureError> {
    with_data(|data| {
        let cfg = config(data, AuthMode::Builtin);
        let (code, stdout) = capture(|output| run(&["setup-token"], &cfg, output))?;
        assert_eq!(code, 0);
        let instructions = kt::lines(&stdout).skip(1).collect::<Vec<_>>().join("\n");
        assert!(instructions.contains("Set up an account"));
        assert!(stdout.contains("POST /api/v1/setup/consume"));
        assert!(matches!(
            consume_printed_token(&cfg, &stdout)?,
            BootstrapOutcome::Created { .. }
        ));
        Ok(())
    })
}

#[test]
fn a_second_setup_token_without_force_on_a_now_non_empty_db_refuses_exit_2()
-> Result<(), CommandFixtureError> {
    with_data(|data| {
        let cfg = config(data, AuthMode::Builtin);
        let (code, stdout) = capture(|output| run(&["setup-token"], &cfg, output))?;
        assert_eq!(code, 0);
        // Consuming the token gives the second invocation an enabled admin to find.
        consume_printed_token(&cfg, &stdout)?;
        let output = CommandOutputFixture::default();
        assert_eq!(run(&["setup-token"], &cfg, &output.output)?, 2);
        Ok(())
    })
}

#[test]
fn force_mints_regardless_of_db_state() -> Result<(), CommandFixtureError> {
    with_data(|data| {
        let cfg = config(data, AuthMode::Builtin);
        let (_, stdout) = capture(|output| run(&["setup-token"], &cfg, output))?;
        consume_printed_token(&cfg, &stdout)?;
        let output = CommandOutputFixture::default();
        assert_eq!(run(&["setup-token", "--force"], &cfg, &output.output)?, 0);
        Ok(())
    })
}

#[test]
fn non_builtin_mode_refuses_exit_2() -> Result<(), CommandFixtureError> {
    with_data(|data| {
        for mode in [AuthMode::Proxy, AuthMode::Off] {
            let cfg = config(data, mode);
            let output = CommandOutputFixture::default();
            assert_eq!(run(&["setup-token"], &cfg, &output.output)?, 2, "{mode:?}");
        }
        Ok(())
    })
}

#[test]
fn trailing_junk_after_force_is_a_usage_error_exit_2_not_silently_accepted()
-> Result<(), CommandFixtureError> {
    with_data(|data| {
        let cfg = config(data, AuthMode::Builtin);
        // Only the empty tail and the exact --force flag are valid.
        for tail in [
            &["setup-token", "--force", "extra"][..],
            &["setup-token", "extra"],
            &["setup-token", "--frce"],
        ] {
            let output = CommandOutputFixture::default();
            assert_eq!(run(tail, &cfg, &output.output)?, 2, "{tail:?}");
        }
        Ok(())
    })
}
