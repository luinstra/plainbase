//! Port of `server/src/nativeTest/kotlin/com/plainbase/ProcessLoggingNativeTest.kt`.

use std::error::Error;
use std::fmt;
use std::io;
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;

use plainbase_cli::{BootstrapError, bootstrap};
use plainbase_domain::kt::error_chain;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::run_child;

const LEVEL_CASES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/process-logging/levels.json"
));
const PROBE: &str = "PLAINBASE_TEST_PROCESS_LOGGING_PROBE";
const PROBE_TEST: &str = concat!(
    "process_logging_native::",
    "ordinary_shipped_sinks_retain_info_warn_error_and_named_helper_thread_emissions"
);
const ORDINARY: &str = "plainbase::synthetic::ordinary";
const EXPLICIT: &str = "plainbase::synthetic::explicit";
const RMCP: &str = "rmcp::synthetic";
const CAUSE_CHAIN: &str = "synthetic failure: synthetic cause";

#[derive(Debug, Deserialize)]
struct LevelCase<'a> {
    input: Option<&'a str>,
    emitted: Vec<&'a str>,
}

#[test]
fn ordinary_shipped_sinks_retain_info_warn_error_and_named_helper_thread_emissions() {
    if std::env::var_os(PROBE).is_some() {
        emit_probe_events();
        return;
    }

    for layout in ["plain", "json"] {
        for level in ["INFO", "TRACE"] {
            let output = probe_output(&mut probe_command(layout, Some(level)));
            let stderr = std::str::from_utf8(&output.stderr).unwrap();
            for sentinel in [
                "synthetic-info",
                "synthetic-warn",
                "synthetic-error",
                "synthetic-named-helper-error",
            ] {
                assert!(
                    stderr.contains(sentinel),
                    "missing {sentinel} in {layout} at {level}"
                );
            }
        }
    }
}

#[test]
fn plain_log_timestamps_follow_process_timezone() {
    let mut command = probe_command("plain", Some("INFO"));
    command.env("TZ", "GMT-09");
    let utc_hour_before = OffsetDateTime::now_utc().hour();
    let output = probe_output(&mut command);
    let utc_hour_after = OffsetDateTime::now_utc().hour();
    let stderr = std::str::from_utf8(&output.stderr).unwrap();
    let hour: u8 = stderr.split_once(':').unwrap().0.parse().unwrap();
    let local_hours = [utc_hour_before, utc_hour_after].map(|utc_hour| (utc_hour + 9) % 24);
    assert!(
        local_hours.contains(&hour),
        "expected a local hour in {local_hours:?}, got {hour}"
    );
}

#[test]
fn configured_level_rows_keep_rmcp_at_warn() {
    let cases: Vec<LevelCase<'_>> = serde_json::from_str(LEVEL_CASES).unwrap();
    assert_eq!(cases.len(), 9);
    for layout in ["plain", "json"] {
        for case in &cases {
            assert_emission(layout, case.input, &case.emitted);
        }
    }
}

#[test]
fn repeat_bootstrap_returns_logging_setup_error() {
    if std::env::var_os(PROBE).is_some() {
        let _ = bootstrap()
            .expect("install logging and signal intake")
            .close();
        assert!(matches!(bootstrap(), Err(BootstrapError::Logging(_))));
        return;
    }

    for layout in ["plain", "json"] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "process_logging_native::repeat_bootstrap_returns_logging_setup_error",
            ])
            .env_clear()
            .env(PROBE, "1")
            .env("PLAINBASE_LOG_FORMAT", layout);
        let output = run_child(&mut command, Duration::from_secs(5));
        assert!(
            output.status.success(),
            "{layout}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn probe_command(layout: &str, input: Option<&str>) -> Command {
    // Give the configured subscriber its own stderr and process lifetime so the test runner's logging stays intact.
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", PROBE_TEST, "--nocapture"])
        .env_clear()
        .env(PROBE, "1")
        .env("PLAINBASE_LOG_FORMAT", layout);
    if let Some(input) = input {
        command.env("PLAINBASE_LOG_LEVEL", input);
    }
    command
}

fn probe_output(command: &mut Command) -> Output {
    let output = run_child(command, Duration::from_secs(5));
    assert!(
        output.status.success(),
        "{command:?}: stdout={:?}, stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn assert_emission(layout: &str, input: Option<&str>, root_levels: &[&str]) {
    let output = probe_output(&mut probe_command(layout, input));
    let stderr = std::str::from_utf8(&output.stderr).unwrap();
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    assert!(!stdout.contains("synthetic-"), "{stdout}");
    assert!(stderr.ends_with('\n'), "{layout} {input:?}: {stderr}");

    let mut expected = vec![
        ("TRACE", ORDINARY, "synthetic-trace", None),
        ("DEBUG", ORDINARY, "synthetic-debug", None),
        ("INFO", ORDINARY, "synthetic-info", None),
        ("WARN", ORDINARY, "synthetic-warn", Some(CAUSE_CHAIN)),
        ("ERROR", ORDINARY, "synthetic-error", Some(CAUSE_CHAIN)),
        ("ERROR", EXPLICIT, "synthetic-named-helper-error", None),
    ];
    expected.retain(|(level, _, _, _)| root_levels.contains(level));
    expected.extend([
        ("WARN", RMCP, "synthetic-rmcp-warn", None),
        ("ERROR", RMCP, "synthetic-rmcp-error", None),
    ]);

    let lines: Vec<_> = stderr.lines().collect();
    assert_eq!(lines.len(), expected.len(), "{layout} {input:?}: {stderr}");
    for (line, (level, target, message, error)) in lines.into_iter().zip(expected) {
        if layout == "json" {
            let event: Value = serde_json::from_str(line).unwrap();
            assert!(event["timestamp"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(event["level"], level);
            assert_eq!(event["target"], target);
            let mut fields = json!({ "message": message });
            if let Some(error) = error {
                fields["error"] = json!(error);
            }
            assert_eq!(event["fields"], fields);
        } else {
            let (timestamp, body) = line.split_once(' ').unwrap();
            let shape: String = timestamp
                .chars()
                .map(|ch| if ch.is_ascii_digit() { '0' } else { ch })
                .collect();
            assert_eq!(shape, "00:00:00.000");
            let suffix = error.map_or_else(String::new, |error| format!(" error={error}"));
            assert_eq!(body, format!("{level:<5} {target} - {message}{suffix}"));
        }
    }
}

fn emit_probe_events() {
    let intake = bootstrap().expect("install logging and signal intake");
    let failure = ProbeFailure(io::Error::other("synthetic cause"));
    tracing::trace!(target: ORDINARY, "synthetic-trace");
    tracing::debug!(target: ORDINARY, "synthetic-debug");
    tracing::info!(target: ORDINARY, "synthetic-info");
    tracing::warn!(target: ORDINARY, error = %error_chain(&failure), "synthetic-warn");
    tracing::error!(target: ORDINARY, error = %error_chain(&failure), "synthetic-error");

    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    thread::Builder::new()
        .name("owned-logging-probe".to_owned())
        .spawn(move || {
            tracing::dispatcher::with_default(&dispatch, || {
                tracing::error!(target: EXPLICIT, "synthetic-named-helper-error");
            });
        })
        .unwrap()
        .join()
        .expect("owned logging helper failed");

    tracing::trace!(target: RMCP, "synthetic-rmcp-trace");
    tracing::debug!(target: RMCP, "synthetic-rmcp-debug");
    tracing::info!(target: RMCP, "synthetic-rmcp-info");
    tracing::warn!(target: RMCP, "synthetic-rmcp-warn");
    tracing::error!(target: RMCP, "synthetic-rmcp-error");
    let _ = intake.close();
}

#[derive(Debug)]
struct ProbeFailure(io::Error);

impl fmt::Display for ProbeFailure {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("synthetic failure")
    }
}

impl Error for ProbeFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}
