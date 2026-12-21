//! Serving reports a bind failure when the configured listener port is already in use.

use std::fs::{self, File};
use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{exit_code, run_server};
use plainbase_config::InvocationInputs;
use plainbase_fs::close_file;
use plainbase_store::app_db::DatabaseFactory;

use support::child::{run_server_bounded, with_fixture_scope};
use support::command::{AdmissionOutput, CommandFixtureError};
use support::fake_watch::with_fake_watches;

pub mod support;

const OPERATOR_CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/local_launch_config/plainbase.toml"
));

#[test]
fn held_port_leaves_a_confirmed_pending_refused_everywhere_until_explicit_withdraw()
-> Result<(), CommandFixtureError> {
    let directory = tempfile::Builder::new()
        .prefix("pb-launch-acceptance")
        .tempdir()?;
    with_fixture_scope(directory, |base, workers| {
        let base = base.canonicalize()?;
        let state = base.join("home/.plainbase");
        let content = base.join("content");
        fs::create_dir_all(&state)?;
        fs::create_dir(&content)?;
        DatabaseFactory::create_driver(&state.join("plainbase.db"))?.close()?;

        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut file = File::create(state.join("plainbase.toml"))?;
        write!(
            file,
            "port = {}\n{OPERATOR_CONFIG}",
            occupied.local_addr()?.port()
        )
        .and(close_file(file))?;
        let env = IndexMap::from([
            ("DATA_DIR".into(), state.to_string_lossy().into_owned()),
            ("CONTENT_DIR".into(), content.to_string_lossy().into_owned()),
        ]);
        let config = InvocationInputs::new(env, base.clone(), base)?.load()?;
        assert_eq!(config.host, "127.0.0.1");

        let outcome = run_server_bounded(workers, Duration::from_secs(60), move |stop| {
            // Keep the real listener alive through the serving owner's bind attempt and cleanup.
            let _occupied = occupied;
            Ok(run_server(
                &config,
                &AdmissionOutput::default(),
                &with_fake_watches(ServerOpeners::default()),
                ServerRunControl {
                    arm: Some(Box::new(move |latch| stop.arm(latch))),
                    ..ServerRunControl::default()
                },
            ))
        })?;
        let mut report = Vec::new();
        outcome.report.write_to(&mut report)?;
        let report = String::from_utf8(report)?;
        assert_eq!(exit_code(&outcome), 1, "{report}");
        assert!(
            report
                .to_ascii_lowercase()
                .contains("address already in use"),
            "{report}"
        );
        Ok(())
    })
}
