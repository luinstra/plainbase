//! Child-process coverage of server readiness, shutdown, and draining active requests.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream as BlockingTcpStream};
use std::os::fd::{AsFd, IntoRawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use http::{HeaderMap, Method, Request, header};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use indexmap::IndexMap;
use plainbase_config::invocation_path;
use plainbase_domain::compat;
use plainbase_fs::close_file;
use regex::Regex;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Access, access};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, kill_process, kill_process_group, test_kill_process_group,
    waitid,
};
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::oneshot;

pub mod support;

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "server_run_hook/rust_only.rs"]
mod rust_only;

use support::child::{FixtureWorkers, finish_fixture, panic_failure, write_marker};
use support::command::{
    CommandFixtureError, IdentitySafeFailureAccumulator, Stage0cParentDeadline,
};

const BOOT_DEADLINE: Duration = Duration::from_secs(30);
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(15);
const STREAM_DEADLINE: Duration = Duration::from_secs(5);
const STREAM_CLOSE_JOIN: Duration = Duration::from_millis(500);
const TREE_CLEANUP: Duration = Duration::from_secs(10);
const FORCE_REAP: Duration = Duration::from_secs(2);
const PARENT_WATCHDOG: Duration = Duration::from_secs(90);
const HELD_OPERATION: Duration = Duration::from_secs(30);
pub const HELD_WRITER: Duration = Duration::from_millis(8_500);
const HELD_POLL: Duration = Duration::from_millis(100);
const HELD_CLIENT_CLOSE: Duration = Duration::from_secs(10);
pub const HELD_CLEANUP: Duration = Duration::from_secs(15);
pub const PROBE_DEADLINE: Duration = Duration::from_secs(5);
pub const LOCAL_CLEANUP: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(25);
const LOCAL_PAGE_COUNT: usize = 32;
const LOCAL_PAGE_BYTES: usize = 4_096;
const HELD_PAGE_ID: &str = "0199aaaa-bbbb-7ccc-8ddd-0000000000c5";
const CANCELLABLE_PAGE_ID: &str = "0199aaaa-bbbb-7ccc-8ddd-0000000000d1";
const MAX_CAPTURED_OUTPUT_BYTES: usize = 1_048_576;
const EVIDENCE_DIR: &str = "PLAINBASE_HOOK_EVIDENCE_DIR";
pub const EVIDENCE_PREFIX: &str = "server-run-hook";
const CHILD_TEST: &str =
    "healthz_then_sigterm_completes_each_real_close_once_and_terminates_the_child";
const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_hook/readme.md"
));
const LOCAL_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_hook/local-page.md"
));
const HELD_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_hook/held-page.md"
));
const CANCELLABLE_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_hook/cancellable-page.md"
));

pub type HookResult<T> = Result<T, CommandFixtureError>;
pub type ParentWatchdog = Stage0cParentDeadline;

#[test]
fn healthz_then_sigterm_completes_each_real_close_once_and_terminates_the_child() -> HookResult<()>
{
    support::hook_child::run_if_child()?;
    with_parent_watchdog(|watchdog| run_hook_scenario(watchdog, 0, false, None, EVIDENCE_PREFIX))
}

#[test]
fn an_occupied_loopback_port_refuses_while_a_port_zero_child_publishes_its_own_binding_and_shuts_down()
-> HookResult<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let outcome = catch_unwind(AssertUnwindSafe(|| -> HookResult<()> {
        let occupied = listener.local_addr()?.port();
        with_parent_watchdog(|watchdog| {
            run_hook_scenario(
                watchdog,
                occupied,
                true,
                None,
                &format!("{EVIDENCE_PREFIX}-occupied"),
            )
        })?;
        with_parent_watchdog(|watchdog| {
            run_hook_scenario(
                watchdog,
                0,
                false,
                Some(occupied),
                &format!("{EVIDENCE_PREFIX}-port-zero"),
            )
        })
    }));
    let mut cleanup = IdentitySafeFailureAccumulator::default();
    cleanup.add(close_file(listener).err().map(|error| Arc::new(error) as _));
    finish_fixture(outcome, cleanup)
}

#[test]
fn natural_return_drains_an_authenticated_held_put_before_dependent_close_and_lock_release()
-> HookResult<()> {
    with_parent_watchdog(|watchdog| run_held_scenario(HeldMode::NaturalReturn, watchdog))
}

#[test]
fn sigterm_drains_an_authenticated_held_put_before_dependent_close_and_lock_release()
-> HookResult<()> {
    with_parent_watchdog(|watchdog| run_held_scenario(HeldMode::Sigterm, watchdog))
}

#[test]
fn sigterm_permits_an_authenticated_incomplete_put_to_finish_within_configured_engine_grace()
-> HookResult<()> {
    with_parent_watchdog(run_cancellable_body_scenario)
}

#[test]
fn ordinary_local_workload_records_one_real_save_and_whole_owner_drain() -> HookResult<()> {
    with_parent_watchdog(run_local_measurement)
}

#[derive(Clone, Copy, Debug)]
pub enum HeldMode {
    NaturalReturn,
    Sigterm,
}

impl HeldMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::NaturalReturn => "natural",
            Self::Sigterm => "sigterm",
        }
    }
}

#[derive(Debug)]
pub struct MarkerPaths {
    pub token: PathBuf,
    pub arm_admission: PathBuf,
    pub admission_armed: PathBuf,
    pub admission_observation: PathBuf,
    pub call_completed: PathBuf,
    pub hook: PathBuf,
}

#[derive(Debug)]
pub struct HeldScenario {
    pub mode: HeldMode,
    pub watchdog: ParentWatchdog,
    pub fixture: HookFixture,
    pub markers: MarkerPaths,
    pub page: PathBuf,
    pub trigger: PathBuf,
    pub save_entered: PathBuf,
    pub save_release: PathBuf,
    pub save_returned: PathBuf,
    pub shutdown_entered: PathBuf,
    pub close_facts: PathBuf,
    pub run_finished: PathBuf,
    pub helper_completed: PathBuf,
    pub helper_failure: PathBuf,
    pub updated_bytes: Vec<u8>,
    pub command: Option<Command>,
    pub timing: Timing,
    pub child: Option<HookRunningChild>,
    put: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
    workers: FixtureWorkers,
    pub held_probe: Option<ProbeObservation>,
    pub available_probe: Option<ProbeObservation>,
    pub probes: Vec<HookRunningChild>,
}

#[derive(Debug)]
pub struct CancellableBodyScenario {
    pub watchdog: ParentWatchdog,
    pub fixture: HookFixture,
    pub markers: MarkerPaths,
    pub page: PathBuf,
    pub receive_observation: PathBuf,
    pub handler_completed: PathBuf,
    pub close_facts: PathBuf,
    pub command: Option<Command>,
    pub body: Vec<u8>,
    pub timing: Timing,
    pub child: Option<HookRunningChild>,
    pub socket: Option<BlockingTcpStream>,
    pub suffix_write_failure: Option<io::Error>,
}

#[derive(Debug)]
pub struct Timing {
    started: Instant,
    pub values: IndexMap<&'static str, u128>,
}

#[derive(Debug)]
pub struct ProbeObservation {
    pub command: Vec<OsString>,
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub duration_ms: u128,
}

impl ProbeObservation {
    pub fn stdout_text(&self) -> String {
        compat::decode_to_string(&self.stdout)
    }

    pub fn stderr_text(&self) -> String {
        compat::decode_to_string(&self.stderr)
    }
}

#[derive(Debug)]
struct DrainFailure(&'static str, CommandFixtureError);

impl std::fmt::Display for DrainFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for DrainFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.1.as_ref())
    }
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            values: IndexMap::new(),
        }
    }
}

impl Timing {
    pub fn mark(&mut self, name: &'static str) {
        let _ = self.values.insert(name, self.started.elapsed().as_millis());
    }
}

#[derive(Debug)]
pub struct HookFixture {
    pub base: TempDir,
    pub content: PathBuf,
    pub data: PathBuf,
    pub report: PathBuf,
    pub bound_port: PathBuf,
    pub environment: IndexMap<&'static str, OsString>,
}

impl HookFixture {
    pub fn new(prefix: &str) -> io::Result<Self> {
        let base = tempfile::Builder::new().prefix(prefix).tempdir()?;
        let content = base.path().join("content");
        let data = base.path().join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        let environment = isolated_environment(base.path(), &data, &content)?;
        Ok(Self {
            report: base.path().join("receipts.txt"),
            bound_port: base.path().join("bound-port"),
            base,
            content,
            data,
            environment,
        })
    }

    pub fn child_command(
        &self,
        requested_port: u16,
        scenario: &str,
        markers: &[(&str, &Path)],
    ) -> io::Result<Command> {
        let args: Vec<_> = markers
            .iter()
            .map(|&(name, path)| (name, path.as_os_str()))
            .collect();
        self.child_command_with_args(requested_port, scenario, &args)
    }

    fn child_command_with_args(
        &self,
        requested_port: u16,
        scenario: &str,
        args: &[(&str, &OsStr)],
    ) -> io::Result<Command> {
        let port = requested_port.to_string();
        let mut arguments = vec![
            ("--content", self.content.as_os_str()),
            ("--data", self.data.as_os_str()),
            ("--report", self.report.as_os_str()),
            ("--port", OsStr::new(&port)),
            ("--bound-port", self.bound_port.as_os_str()),
        ];
        arguments.extend_from_slice(args);
        let mut command = support::hook_child::command(CHILD_TEST, scenario, &arguments)?;
        // Clear inherited input while preserving the private arguments encoded by the child launcher.
        let arguments: Vec<_> = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        command
            .current_dir(self.base.path().join("tmp"))
            .env_clear()
            .envs(&self.environment)
            .envs(arguments);
        Ok(command)
    }

    pub fn cleanup(self, quiescent: bool, limit: Duration, retained: &str) -> io::Result<()> {
        let base = self.base.keep();
        if quiescent {
            delete_tree(&base, Instant::now() + limit)?;
            if base.try_exists()? {
                return Err(io::Error::other(format!(
                    "fixture cleanup left files: {}",
                    base.display()
                )));
            }
            Ok(())
        } else {
            Err(io::Error::other(format!("{retained}: {}", base.display())))
        }
    }
}

pub fn with_parent_watchdog<T>(run: impl FnOnce(ParentWatchdog) -> HookResult<T>) -> HookResult<T> {
    // Fixture waits share the deadline, so there is no alarm thread to interrupt or join.
    let watchdog = ParentWatchdog::new(PARENT_WATCHDOG)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| run(watchdog)));
    if watchdog.remaining(Duration::MAX).is_zero() {
        let mut failures = IdentitySafeFailureAccumulator::default();
        let expired = timed_out(format!(
            "parent watchdog exceeded {}ms",
            PARENT_WATCHDOG.as_millis()
        ));
        match outcome {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => failures.add(Some(error.into())),
            Err(payload) => failures.add(Some(panic_failure(payload.as_ref()))),
        }
        return finish_fixture(Ok(Err(expired.into())), failures);
    }
    finish_fixture(outcome, IdentitySafeFailureAccumulator::default())
}

pub fn run_hook_scenario(
    watchdog: ParentWatchdog,
    requested_port: u16,
    expect_bind_refusal: bool,
    occupied_port: Option<u16>,
    evidence_prefix: &str,
) -> HookResult<()> {
    let fixture = HookFixture::new("plainbase-server-hook")?;
    let mut child = None;
    let mut observed = None;
    let outcome = catch_unwind(AssertUnwindSafe(|| -> HookResult<()> {
        assert_eq!(README.lines().count(), 5);
        write_file(&fixture.content.join("readme.md"), README.as_bytes())?;
        let mut command = fixture.child_command(requested_port, "hook", &[])?;
        command.current_dir(fixture.base.path());
        let running = child.insert(HookRunningChild::launch(command, watchdog, requested_port)?);
        drive_hook_child(
            running,
            &fixture.bound_port,
            expect_bind_refusal,
            occupied_port,
        )
    }));

    let mut cleanup = IdentitySafeFailureAccumulator::default();
    if let Some(child) = &mut child {
        cleanup.add(child.close().err().map(Into::into));
        observed = Some(child.snapshot());
    }
    let quiescent = child.as_ref().is_none_or(HookRunningChild::is_quiescent);
    let outcome = if matches!(outcome, Ok(Ok(()))) && cleanup.failure().is_none() {
        catch_unwind(AssertUnwindSafe(|| -> HookResult<()> {
            let observation = observed
                .as_ref()
                .ok_or_else(|| io::Error::other("child observation is missing"))?;
            assert_hook_result(observation, &fixture.report, expect_bind_refusal)?;
            assert!(quiescent, "child still owns a process or stream");
            Ok(())
        }))
    } else {
        outcome
    };
    let failure = fixture_failure_text(&outcome, &cleanup);
    let evidence = write_evidence(
        observed.as_ref(),
        &fixture.report,
        failure.as_deref(),
        evidence_prefix,
        &fixture.environment,
    );
    cleanup.add(evidence.err().map(|error| Arc::new(error) as _));
    cleanup.add(
        fixture
            .cleanup(quiescent, TREE_CLEANUP, "healthy hook fixture retained")
            .err()
            .map(|error| Arc::new(error) as _),
    );
    finish_fixture(outcome, cleanup)
}

fn drive_hook_child(
    child: &mut HookRunningChild,
    bound_port: &Path,
    expect_bind_refusal: bool,
    occupied_port: Option<u16>,
) -> HookResult<()> {
    if expect_bind_refusal {
        child.await_exit(BOOT_DEADLINE)?;
    } else {
        let port = child.await_bound_port(bound_port)?;
        if let Some(occupied_port) = occupied_port {
            assert_ne!(port, occupied_port);
        }
        let health = child.await_health(port)?;
        assert_eq!(health.status, 200);
        assert!(health.body.contains("\"status\":\"ok\""));
        child.send_signal(Signal::TERM)?;
        child.await_exit(SHUTDOWN_DEADLINE)?;
    }
    Ok(())
}

fn assert_hook_result(
    result: &ChildObservation,
    report: &Path,
    expect_bind_refusal: bool,
) -> HookResult<()> {
    if expect_bind_refusal {
        assert_ne!(result.exit_code, 0);
        assert!(
            result.stderr_text().contains("Address already in use"),
            "{}",
            result.stderr_text()
        );
        assert!(!report.with_file_name("bound-port").exists());
        assert_eq!(result.health_status, -1);
    } else {
        assert_eq!(result.exit_code, 143);
        assert_eq!(result.signal_exit_code, 0);
        assert!(result.startup_ms >= 0);
        assert!(result.shutdown_ms >= 0);
    }
    assert_close_receipts(report)?;
    let output = result.stdout_text() + &result.stderr_text();
    assert!(
        !output.contains("failed; continuing with the remaining steps"),
        "{output}"
    );
    Ok(())
}

#[derive(Debug)]
pub struct LocalMeasurement {
    pub fixture: HookFixture,
    pub target: PathBuf,
    pub token: PathBuf,
    pub initial_rebuild: PathBuf,
    pub watcher_observation: PathBuf,
    pub shutdown_entered: PathBuf,
    pub helper_completed: PathBuf,
    pub helper_failure: PathBuf,
    pub expected: Vec<u8>,
    pub child: Option<HookRunningChild>,
    pub measurements: IndexMap<&'static str, String>,
    probes: Vec<HookRunningChild>,
    available_probe: Option<ProbeObservation>,
}

impl LocalMeasurement {
    pub fn new() -> io::Result<Self> {
        let fixture = HookFixture::new("plainbase-local-measurement")?;
        let docs = fixture.content.join("docs");
        fs::create_dir(&docs)?;
        assert_eq!(LOCAL_PAGE.lines().count(), 8);
        let expected = local_page(0, "updated")?;
        let base = fixture.base.path();
        write_file(&base.join("expected.md"), &expected)?;
        for index in 0..LOCAL_PAGE_COUNT {
            write_file(
                &docs.join(format!("page-{index:02}.md")),
                &local_page(index, "initial")?,
            )?;
        }
        Ok(Self {
            target: docs.join("page-00.md"),
            token: base.join("token.fixture"),
            initial_rebuild: base.join("initial-rebuild"),
            watcher_observation: base.join("watcher.observation"),
            shutdown_entered: base.join("shutdown.entered"),
            helper_completed: base.join("helper.completed"),
            helper_failure: base.join("helper.failure"),
            expected,
            child: None,
            measurements: IndexMap::new(),
            probes: Vec::new(),
            available_probe: None,
            fixture,
        })
    }

    /// Drives the workload and gathers the shutdown and lock observations from the process owner.
    pub fn exercise(&mut self, watchdog: ParentWatchdog) -> HookResult<()> {
        let command = self.fixture.child_command(
            0,
            "local",
            &[
                ("--token", &self.token),
                ("--initial-rebuild", &self.initial_rebuild),
                ("--watcher-observation", &self.watcher_observation),
                ("--shutdown-entered", &self.shutdown_entered),
                ("--helper-completed", &self.helper_completed),
                ("--helper-failure", &self.helper_failure),
            ],
        )?;
        let child = self
            .child
            .insert(HookRunningChild::launch(command, watchdog, 0)?);
        child.await_marker(&self.initial_rebuild, "initial rebuild")?;
        let rebuild = read_key_value(&self.initial_rebuild)?;
        assert_eq!(
            rebuild.get("page_count"),
            Some(&LOCAL_PAGE_COUNT.to_string())
        );
        let duration = rebuild
            .get("duration_ms")
            .ok_or_else(|| io::Error::other("missing rebuild duration"))?;
        self.measurements.extend([
            ("initial_rebuild_ms", duration.clone()),
            ("root_count", "1".into()),
            ("page_count", LOCAL_PAGE_COUNT.to_string()),
            (
                "initial_content_bytes",
                (LOCAL_PAGE_COUNT * LOCAL_PAGE_BYTES).to_string(),
            ),
        ]);
        let port = child.await_bound_port(&self.fixture.bound_port)?;
        let health = child.await_health(port)?;
        assert_eq!(health.status, 200);
        assert!(health.body.contains("\"status\":\"ok\""));
        child.await_marker(&self.token, "authentication token")?;

        let http = HookHttp::new(Duration::from_secs(2))?;
        let path = format!("/api/v1/pages/{}", local_page_id(0));
        let auth = format!("Bearer {}", fs::read_to_string(&self.token)?);
        let get = http.request(
            port,
            watchdog.remaining(Duration::from_secs(5)),
            Request::get(&path)
                .header(header::AUTHORIZATION, &auth)
                .body(Bytes::new())?,
        )?;
        assert_eq!(get.status, 200);
        let etag = get
            .headers
            .get(header::ETAG)
            .ok_or_else(|| io::Error::other("response is missing ETag"))?;
        let put_started = Instant::now();
        let put = http.request(
            port,
            watchdog.remaining(HELD_OPERATION),
            Request::put(&path)
                .header(header::AUTHORIZATION, auth)
                .header(header::IF_MATCH, etag)
                .header(header::CONTENT_TYPE, "text/markdown")
                .body(Bytes::copy_from_slice(&self.expected))?,
        )?;
        let _ = self.measurements.insert(
            "authenticated_put_ms",
            put_started.elapsed().as_millis().to_string(),
        );
        assert_eq!(put.status, 200);
        assert_eq!(fs::read(&self.target)?, self.expected);
        self.measurements.extend([
            ("save_durable_bytes", fs::metadata(&self.target)?.len().to_string()),
            (
                "admitted_work_at_signal",
                "foreground PUT completed before SIGTERM; watcher/rebuild admission not separately sampled; included in aggregate".into(),
            ),
        ]);
        let signal_started = Instant::now();
        child.send_signal(Signal::TERM)?;
        child.await_marker(&self.shutdown_entered, "shutdown entry")?;
        let _ = self.measurements.insert(
            "signal_to_shutdown_entry_observed_ms",
            signal_started.elapsed().as_millis().to_string(),
        );
        child.await_exit(SHUTDOWN_DEADLINE)?;
        child.await_marker(&self.helper_completed, "fixture helper completion")?;
        let helper_completion = read_key_value(&self.helper_completed)?;
        assert_eq!(
            helper_completion.get("completed").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            helper_completion.get("survivors").map(String::as_str),
            Some("0")
        );
        child.await_marker(&self.helper_failure, "fixture helper result")?;
        let helper_failure = read_key_value(&self.helper_failure)?;
        assert_eq!(
            helper_failure.get("failure").map(String::as_str),
            Some("none")
        );
        let _ = self.measurements.insert(
            "signal_to_exit_ms",
            signal_started.elapsed().as_millis().to_string(),
        );
        child.close()?;
        let observed = child.snapshot();
        assert_eq!(observed.exit_code, 143);
        assert_eq!(observed.signal_exit_code, 0);
        let _ = self.measurements.insert(
            "owner_completion_ms",
            child.owner_completion_ms()?.to_string(),
        );
        let watchers = read_receipts(&self.watcher_observation)?;
        assert_eq!(
            watchers.len(),
            1,
            "expected one registered LOCAL watcher: {watchers:?}"
        );
        let _ = self
            .measurements
            .insert("watcher_count", watchers.len().to_string());
        assert_close_receipts(&self.fixture.report)?;
        let stderr = observed.stderr_text();
        assert!(
            !stderr.contains("failed; continuing with the remaining steps"),
            "{stderr}"
        );
        let probe =
            self.available_probe
                .insert(run_lock_probe(&self.fixture, &mut self.probes, watchdog)?);
        assert_eq!(probe.stdout_text(), "AVAILABLE\n");
        assert_eq!(probe.stderr_text(), "");
        self.measurements.extend([
            (
                "shutdown_group",
                "H+W+R+D=owner_completion_ms; parent_signal_to_exit_ms=outer signal-through-post-exit-checks observation".into(),
            ),
            ("M/C/S/Q/B/U", "0 (Git disabled, LOCAL, OBJECT absent)".into()),
        ]);
        Ok(())
    }

    fn finish(mut self, outcome: HookOutcome) -> HookResult<()> {
        let mut cleanup = IdentitySafeFailureAccumulator::default();
        if let Some(child) = &mut self.child {
            cleanup.add(child.close().err().map(Into::into));
        }
        for probe in &mut self.probes {
            if !probe.is_quiescent() {
                cleanup.add(probe.close_probe().err().map(Into::into));
            }
        }
        let failure = fixture_failure_text(&outcome, &cleanup);
        cleanup.add(
            self.write_evidence(failure.as_deref())
                .err()
                .map(Into::into),
        );
        let quiescent = self
            .child
            .as_ref()
            .is_none_or(HookRunningChild::is_quiescent)
            && self.probes.iter().all(HookRunningChild::is_quiescent);
        cleanup.add(
            self.fixture
                .cleanup(
                    quiescent,
                    LOCAL_CLEANUP,
                    "LOCAL measurement fixture retained",
                )
                .err()
                .map(|error| Arc::new(error) as _),
        );
        finish_fixture(outcome, cleanup)
    }

    fn write_evidence(&self, failure: Option<&str>) -> HookResult<()> {
        let prefix = "server-run-hook-local";
        let evidence = evidence_dir()?;
        let output = |suffix: &str| evidence.join(format!("{prefix}.{suffix}"));
        let observed = self.child.as_ref().map(HookRunningChild::snapshot);
        if let Some(observed) = &observed {
            write_file(&output("stdout"), &observed.stdout)?;
            write_file(&output("stderr"), &observed.stderr)?;
            let mut meta = Vec::new();
            writeln!(
                meta,
                "outcome={}\nexit={}\nstartup_ms={}\nsignal_to_exit_ms={}\nrequested_port={}\nbound_port={}\nhealth_status={}\nkill_exit={}",
                if failure.is_some() { "FAILURE" } else { "PASS" },
                observed.exit_code,
                observed.startup_ms,
                observed.shutdown_ms,
                observed.requested_port,
                observed.bound_port_text(),
                observed.health_status,
                observed.signal_exit_code,
            )?;
            writeln!(
                meta,
                "runtime={}\nos={} {}\nhost={}\ntopology=one LOCAL root; Rust child; hyper; Git disabled; OBJECT absent",
                observed
                    .command
                    .first()
                    .map_or(OsStr::new("unknown"), OsString::as_os_str)
                    .to_string_lossy(),
                env::consts::OS,
                env::consts::ARCH,
                env::var("HOSTNAME").unwrap_or_else(|_| "unknown".to_owned()),
            )?;
            observed.write_invocation(&mut meta, &self.fixture.environment)?;
            if let Some(failure) = failure {
                writeln!(meta, "failure={failure}")?;
            }
            write_file(&output("meta"), &meta)?;
        } else {
            write_file(&output("meta"), NO_CHILD_EVIDENCE)?;
        }
        match fs::read(&self.fixture.report) {
            Ok(receipts) => write_file(&output("receipts"), &receipts)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let mut measurement = evidence_lines(&self.measurements, "")?;
        writeln!(measurement, "failure={}", failure.unwrap_or("none"))?;
        write_file(&output("measurement"), &measurement)?;
        if let Some(probe) = &self.available_probe {
            write_probe_evidence(&evidence, prefix, "available", probe)?;
        }
        copy_fixture_evidence(&self.fixture.base, &self.token, &evidence, prefix, false)?;
        Ok(())
    }
}

pub fn run_local_measurement(watchdog: ParentWatchdog) -> HookResult<()> {
    run_scenario(
        LocalMeasurement::new()?,
        |scenario| scenario.exercise(watchdog),
        LocalMeasurement::finish,
    )
}

pub type HookOutcome = thread::Result<HookResult<()>>;

/// Runs fixture cleanup after an exercise returns or unwinds.
pub fn run_scenario<S>(
    mut scenario: S,
    exercise: impl FnOnce(&mut S) -> HookResult<()>,
    finish: impl FnOnce(S, HookOutcome) -> HookResult<()>,
) -> HookResult<()> {
    let outcome = catch_unwind(AssertUnwindSafe(|| exercise(&mut scenario)));
    finish(scenario, outcome)
}

fn fixture_failure_text(
    outcome: &HookOutcome,
    cleanup: &IdentitySafeFailureAccumulator,
) -> Option<String> {
    match outcome {
        Ok(Ok(())) => cleanup
            .failure()
            .map(|error| compat::error_chain(error.as_ref())),
        Ok(Err(error)) => Some(compat::error_chain(error.as_ref())),
        Err(payload) => Some(panic_failure(payload.as_ref()).to_string()),
    }
}

fn local_page_id(index: usize) -> String {
    format!("0199bbbb-cccc-7ddd-8eee-{index:012}")
}

fn local_page(index: usize, version: &str) -> io::Result<Vec<u8>> {
    let prefix = LOCAL_PAGE
        .replace("{id}", &local_page_id(index))
        .replace("{index}", &index.to_string())
        .replace("{version}", version);
    if prefix.len() >= LOCAL_PAGE_BYTES {
        return Err(io::Error::other(format!(
            "LOCAL page header exceeds {LOCAL_PAGE_BYTES} bytes"
        )));
    }
    let mut bytes = prefix.into_bytes();
    bytes.resize(LOCAL_PAGE_BYTES, b'x');
    Ok(bytes)
}

pub fn run_cancellable_body_scenario(watchdog: ParentWatchdog) -> HookResult<()> {
    run_scenario(
        CancellableBodyScenario::new(watchdog)?,
        CancellableBodyScenario::exercise,
        CancellableBodyScenario::finish,
    )
}

impl CancellableBodyScenario {
    fn new(watchdog: ParentWatchdog) -> io::Result<Self> {
        let fixture = HookFixture::new("plainbase-server-cancellable-body")?;
        let base = fixture.base.path();
        let docs = fixture.content.join("docs");
        fs::create_dir(&docs)?;
        let page = docs.join("cancellable.md");
        let expected = base.join("expected.md");
        let markers = MarkerPaths {
            token: base.join("token.fixture"),
            arm_admission: base.join("arm-admission"),
            admission_armed: base.join("admission-armed"),
            admission_observation: base.join("admission.observation"),
            call_completed: base.join("call.completed"),
            hook: base.join("hook.armed"),
        };
        let receive_observation = base.join("receive.observation");
        let handler_completed = base.join("handler.completed");
        let close_facts = base.join("close.facts");
        assert_eq!(CANCELLABLE_PAGE.lines().count(), 8);
        let render = |text| {
            CANCELLABLE_PAGE
                .replace("{id}", CANCELLABLE_PAGE_ID)
                .replace("{body}", text)
                .into_bytes()
        };
        let body = render("updated after SIGTERM.");
        write_file(&page, &render("original."))?;
        write_file(&expected, &body)?;
        let command = fixture.child_command(
            0,
            "cancellable-body",
            &[
                ("--token", &markers.token),
                ("--arm-admission", &markers.arm_admission),
                ("--admission-armed", &markers.admission_armed),
                ("--admission-observation", &markers.admission_observation),
                ("--receive-observation", &receive_observation),
                ("--call-completed", &markers.call_completed),
                ("--save-returned", &handler_completed),
                ("--hook", &markers.hook),
                ("--close-facts", &close_facts),
                ("--page", &page),
                ("--expected", &expected),
            ],
        )?;
        Ok(Self {
            watchdog,
            fixture,
            markers,
            page,
            receive_observation,
            handler_completed,
            close_facts,
            command: Some(command),
            body,
            timing: Timing::default(),
            child: None,
            socket: None,
            suffix_write_failure: None,
        })
    }

    fn exercise(&mut self) -> HookResult<()> {
        let command = self
            .command
            .take()
            .ok_or_else(|| io::Error::other("cancellable child was already launched"))?;
        let child = self
            .child
            .insert(HookRunningChild::launch(command, self.watchdog, 0)?);
        child.await_marker(&self.markers.token, "cancellable token")?;
        self.timing.mark("token_ready");
        let port = child.await_bound_port(&self.fixture.bound_port)?;
        let health = child.await_health(port)?;
        assert_eq!(health.status, 200);
        assert!(health.body.contains("\"status\":\"ok\""));
        self.timing.mark("health_ready");
        child.await_marker(&self.markers.hook, "cancellable shutdown arm")?;

        let client = HookHttp::new(Duration::from_secs(2))?;
        let page_path = format!("/api/v1/pages/{CANCELLABLE_PAGE_ID}");
        let token = fs::read_to_string(&self.markers.token)?;
        let get = client.request(
            port,
            self.watchdog.remaining(Duration::from_secs(5)),
            Request::get(&page_path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Bytes::new())?,
        )?;
        assert_eq!(get.status, 200);
        let etag = get
            .headers
            .get(header::ETAG)
            .ok_or_else(|| io::Error::other("response is missing ETag"))?
            .to_str()?;

        write_parent_marker(&self.markers.arm_admission)?;
        child.await_marker(&self.markers.admission_armed, "cancellable admission arm")?;
        self.timing.mark("admission_armed");
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        self.watchdog.check("cancellable socket connect")?;
        let socket = self.socket.insert(BlockingTcpStream::connect_timeout(
            &address,
            self.watchdog.remaining(Duration::from_secs(2)),
        )?);
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        socket.set_write_timeout(Some(Duration::from_secs(5)))?;
        let prefix_size =
            write_incomplete_cancellable_put(socket, &page_path, &token, etag, &self.body)?;
        child.await_marker(&self.receive_observation, "cancellable receive entry")?;
        self.timing.mark("receive_ready");

        let signal_started = Instant::now();
        child.send_signal(Signal::TERM)?;
        let signal_returned = Instant::now();
        self.timing.mark("sigterm_sent");
        thread::sleep(self.watchdog.remaining(Duration::from_millis(1_700)));
        self.watchdog.check("cancellable suffix")?;
        let flushed = socket
            .write_all(&self.body[prefix_size..])
            .and_then(|()| socket.flush());
        let suffix_flushed = Instant::now();
        self.timing.mark("suffix_attempted");
        match flushed {
            Ok(()) => {
                let dispatch_to_flush = suffix_flushed.duration_since(signal_started).as_millis();
                let return_to_flush = suffix_flushed.duration_since(signal_returned).as_millis();
                self.timing.values.extend([
                    ("suffix_delay", dispatch_to_flush),
                    ("suffix_return_to_flush", return_to_flush),
                ]);
                assert!(
                    return_to_flush > 1_000 && dispatch_to_flush < 3_000,
                    "cancellable suffix was not flushed in the 1-3s window: dispatch_to_flush={dispatch_to_flush}ms, return_to_flush={return_to_flush}ms"
                );
            }
            Err(error) => self.suffix_write_failure = Some(error),
        }

        let handler_observed = await_optional_marker(&self.handler_completed, child)?;
        let completion_observed = await_optional_marker(&self.markers.call_completed, child)?;
        child.await_exit(SHUTDOWN_DEADLINE)?;
        self.timing.mark("child_exit");
        let mut completion = IndexMap::new();
        if completion_observed {
            completion = read_key_value(&self.markers.call_completed)?;
        }
        let mut handler = IndexMap::new();
        if handler_observed {
            handler = read_key_value(&self.handler_completed)?;
        }
        let durable = fs::read(&self.page)? == self.body;
        let cause = completion.get("cause").map_or("missing", String::as_str);
        let normal_completion = completion
            .get("completed")
            .is_some_and(|value| value == "true")
            && cause == "none";
        let handler_finished = handler
            .get("handler_completed")
            .is_some_and(|value| value == "true");
        let suffix_failure = self.suffix_write_failure.as_ref().map(ToString::to_string);
        assert!(
            suffix_failure.is_none() && handler_finished && normal_completion && durable,
            "cancellable PUT did not complete normally: suffix_failure={}, handler_finished={handler_finished}, completion_cause={cause}, durable={durable}",
            suffix_failure.as_deref().unwrap_or("none"),
        );
        // The body wrapper observes first entry. The database closer separately witnesses the ticket's release.
        let close_facts = read_key_value(&self.close_facts)?;
        assert_eq!(
            close_facts.get("admitted_count").map(String::as_str),
            Some("0")
        );
        assert_close_receipts(&self.fixture.report)?;
        Ok(())
    }

    fn finish(mut self, outcome: HookOutcome) -> HookResult<()> {
        let mut cleanup = IdentitySafeFailureAccumulator::default();
        if let Some(socket) = self.socket.take() {
            cleanup.add(close_file(socket).err().map(|error| Arc::new(error) as _));
        }
        if let Some(child) = &mut self.child {
            cleanup.add(child.close().err().map(Into::into));
        }
        let observed = self.child.as_ref().map(HookRunningChild::snapshot);
        let failure = fixture_failure_text(&outcome, &cleanup);
        cleanup.add(
            write_held_evidence(
                &self.fixture,
                "server-run-hook-cancellable",
                observed.as_ref(),
                &self.page,
                &self.markers.token,
                &self.timing,
                failure.as_deref(),
            )
            .err()
            .map(|error| Arc::new(error) as _),
        );
        let quiescent = self
            .child
            .as_ref()
            .is_none_or(HookRunningChild::is_quiescent);
        cleanup.add(self.fixture.cleanup(
            quiescent, HELD_CLEANUP,
            "cancellable fixture retained because a child/client/socket helper was not quiescent",
        ).err().map(|error| Arc::new(error) as _));
        finish_fixture(outcome, cleanup)
    }
}

fn write_incomplete_cancellable_put(
    socket: &mut BlockingTcpStream,
    page_path: &str,
    token: &str,
    etag: &str,
    body: &[u8],
) -> io::Result<usize> {
    let (_, prefix) = body.split_last().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "incomplete PUT needs a body")
    })?;
    write!(
        socket,
        "PUT {page_path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nIf-Match: {etag}\r\nContent-Type: text/markdown\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len(),
    )?;
    socket.write_all(prefix)?;
    socket.flush()?;
    Ok(prefix.len())
}

pub fn write_parent_marker(path: &Path) -> io::Result<()> {
    write_marker(path, "go=true\n", false)
}

fn await_optional_marker(path: &Path, child: &mut HookRunningChild) -> io::Result<bool> {
    let deadline = operation_deadline(child.watchdog, Duration::from_secs(5))?;
    while !path.exists() {
        child.watchdog.check("parent watchdog")?;
        if !child.is_alive()? || !sleep_until(deadline, POLL) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn run_held_scenario(mode: HeldMode, watchdog: ParentWatchdog) -> HookResult<()> {
    run_scenario(
        HeldScenario::new(mode, watchdog)?,
        HeldScenario::exercise,
        HeldScenario::finish,
    )
}

impl HeldScenario {
    fn new(mode: HeldMode, watchdog: ParentWatchdog) -> io::Result<Self> {
        let fixture = HookFixture::new(&format!("plainbase-server-{}", mode.label()))?;
        let base = fixture.base.path();
        let docs = fixture.content.join("docs");
        fs::create_dir(&docs)?;
        let page = docs.join("held.md");
        let expected = base.join("expected.md");
        assert_eq!(HELD_PAGE.lines().count(), 8);
        let render = |body| {
            HELD_PAGE
                .replace("{id}", HELD_PAGE_ID)
                .replace("{body}", body)
                .into_bytes()
        };
        let updated_bytes = render("updated during shutdown.");
        write_file(&page, &render("original."))?;
        write_file(&expected, &updated_bytes)?;
        let mut scenario = Self {
            mode,
            watchdog,
            markers: MarkerPaths {
                token: base.join("token.fixture"),
                arm_admission: base.join("arm-admission"),
                admission_armed: base.join("admission-armed"),
                admission_observation: base.join("admission.observation"),
                call_completed: base.join("call.completed"),
                hook: base.join("hook.armed"),
            },
            trigger: base.join("shutdown.trigger"),
            save_entered: base.join("save.entered"),
            save_release: base.join("save.release"),
            save_returned: base.join("save.returned"),
            shutdown_entered: base.join("shutdown.entered"),
            close_facts: base.join("close.facts"),
            run_finished: base.join("run.finished"),
            helper_completed: base.join("helper.completed"),
            helper_failure: base.join("helper.failure"),
            fixture,
            page,
            updated_bytes,
            command: None,
            timing: Timing::default(),
            child: None,
            put: None,
            workers: FixtureWorkers::default(),
            held_probe: None,
            available_probe: None,
            probes: Vec::new(),
        };
        scenario.command = Some(scenario.child_command(&expected)?);
        Ok(scenario)
    }

    fn child_command(&self, expected: &Path) -> io::Result<Command> {
        let paths: &[(&str, &Path)] = &[
            ("--page", &self.page),
            ("--expected", expected),
            ("--token", &self.markers.token),
            ("--trigger", &self.trigger),
            ("--arm-admission", &self.markers.arm_admission),
            ("--admission-armed", &self.markers.admission_armed),
            (
                "--admission-observation",
                &self.markers.admission_observation,
            ),
            ("--call-completed", &self.markers.call_completed),
            ("--save-entered", &self.save_entered),
            ("--save-release", &self.save_release),
            ("--save-returned", &self.save_returned),
            ("--shutdown-entered", &self.shutdown_entered),
            ("--close-facts", &self.close_facts),
            ("--hook", &self.markers.hook),
            ("--run-finished", &self.run_finished),
            ("--helper-completed", &self.helper_completed),
            ("--helper-failure", &self.helper_failure),
        ];
        let mut args = vec![("--mode", OsStr::new(self.mode.label()))];
        args.extend(paths.iter().map(|&(name, path)| (name, path.as_os_str())));
        self.fixture.child_command_with_args(0, "held", &args)
    }

    fn exercise(&mut self) -> HookResult<()> {
        let command = self
            .command
            .take()
            .ok_or_else(|| io::Error::other("held child was already launched"))?;
        let child = self
            .child
            .insert(HookRunningChild::launch(command, self.watchdog, 0)?);
        child.await_marker(&self.markers.token, "token")?;
        self.timing.mark("token_ready");
        let port = child.await_bound_port(&self.fixture.bound_port)?;
        let health = child.await_health(port)?;
        assert_eq!(health.status, 200);
        assert!(health.body.contains("\"status\":\"ok\""));
        self.timing.mark("health_ready");
        child.await_marker(&self.markers.hook, "shutdown arm")?;

        let client = HookHttp::new(Duration::from_secs(2))?;
        let path = format!("/api/v1/pages/{HELD_PAGE_ID}");
        let auth = format!("Bearer {}", fs::read_to_string(&self.markers.token)?);
        let get = client.request(
            port,
            self.watchdog.remaining(Duration::from_secs(5)),
            Request::get(&path)
                .header(header::AUTHORIZATION, &auth)
                .body(Bytes::new())?,
        )?;
        assert_eq!(get.status, 200);
        let etag = get
            .headers
            .get(header::ETAG)
            .ok_or_else(|| io::Error::other("response is missing ETag"))?;
        self.timing.mark("get_complete");

        write_parent_marker(&self.markers.arm_admission)?;
        child.await_marker(&self.markers.admission_armed, "admission arm")?;
        self.timing.mark("admission_armed");
        let request = Request::put(&path)
            .header(header::AUTHORIZATION, auth)
            .header(header::IF_MATCH, etag)
            .header(header::CONTENT_TYPE, "text/markdown")
            .body(Bytes::copy_from_slice(&self.updated_bytes))?;
        let (cancel, cancelled) = oneshot::channel();
        let timeout = self.watchdog.remaining(Duration::from_secs(60));
        let worker = self.workers.start("plainbase-hook-held-put", move || {
            client.runtime.block_on(async {
                // The markers and durable bytes witness the save even if graceful stop closes the client connection.
                tokio::select! {
                    _ = cancelled => {}
                    _ = client.exchange(port, timeout, request) => {}
                }
            });
        })?;
        self.put = Some((cancel, worker));
        child.await_marker(&self.save_entered, "save entry")?;
        self.timing.mark("save_ready");
        match self.mode {
            HeldMode::NaturalReturn => write_parent_marker(&self.trigger)?,
            HeldMode::Sigterm => {
                child.send_signal(Signal::TERM)?;
                self.timing.mark("sigterm_sent");
            }
        }
        child.await_marker(&self.shutdown_entered, "HTTP close entry")?;
        self.timing.mark("shutdown_entry");
        self.complete_shutdown()
    }

    fn complete_shutdown(&mut self) -> HookResult<()> {
        let child = self
            .child
            .as_mut()
            .ok_or_else(|| io::Error::other("held child was not launched"))?;
        let hold_deadline = Instant::now() + HELD_WRITER;
        while Instant::now() < hold_deadline {
            self.watchdog.check("held writer")?;
            if !child.is_alive()? {
                return Err(io::Error::other(format!(
                    "{} child exited while the writer was held",
                    self.mode.label()
                ))
                .into());
            }
            if !read_receipts(&self.fixture.report)?.is_empty() {
                return Err(
                    io::Error::other("dependent close began while the writer was held").into(),
                );
            }
            let _ = sleep_until(hold_deadline, HELD_POLL);
        }
        self.timing.mark("held_complete");
        let held = self.held_probe.insert(run_lock_probe(
            &self.fixture,
            &mut self.probes,
            self.watchdog,
        )?);
        assert_eq!(held.stdout_text(), "HELD\n");
        assert_eq!(held.stderr_text(), "");
        self.timing.mark("held_lock_probe");

        write_parent_marker(&self.save_release)?;
        self.timing.mark("writer_released");
        child.await_marker(&self.save_returned, "save delegate return")?;
        self.timing.mark("save_returned");
        child.await_marker(&self.markers.call_completed, "final call completion")?;
        self.timing.mark("call_completed");
        child.await_marker(&self.helper_completed, "fixture helper completion")?;
        let helper = read_key_value(&self.helper_completed)?;
        assert_eq!(helper.get("completed").map(String::as_str), Some("true"));
        assert_eq!(helper.get("survivors").map(String::as_str), Some("0"));
        child.await_marker(&self.helper_failure, "fixture helper result")?;
        let helper_result = read_key_value(&self.helper_failure)?;
        assert_eq!(
            helper_result.get("failure").map(String::as_str),
            Some("none")
        );
        child.await_marker(&self.close_facts, "dependent-close facts")?;
        let facts = read_key_value(&self.close_facts)?;
        // The closer samples admission before its first receipt, after the save must have dropped its ticket.
        assert_eq!(facts.get("admitted_count").map(String::as_str), Some("0"));
        assert_eq!(
            facts.get("durable_bytes_before_close").map(String::as_str),
            Some("true")
        );
        self.timing.mark("close_facts");
        child.await_exit(SHUTDOWN_DEADLINE)?;
        self.timing.mark("child_exit");
        let result = child.snapshot();
        match self.mode {
            HeldMode::NaturalReturn => {
                assert_eq!(result.exit_code, 0);
                assert_eq!(result.signal_exit_code, -1);
                let finished = read_key_value(&self.run_finished)?;
                assert_eq!(finished.get("status").map(String::as_str), Some("0"));
            }
            HeldMode::Sigterm => {
                assert_eq!(result.exit_code, 143);
                assert_eq!(result.signal_exit_code, 0);
            }
        }
        assert_eq!(fs::read(&self.page)?, self.updated_bytes);
        assert_close_receipts(&self.fixture.report)?;
        let available = self.available_probe.insert(run_lock_probe(
            &self.fixture,
            &mut self.probes,
            self.watchdog,
        )?);
        assert_eq!(available.stdout_text(), "AVAILABLE\n");
        assert_eq!(available.stderr_text(), "");
        self.timing.mark("available_lock_probe");
        Ok(())
    }

    fn finish(mut self, outcome: HookOutcome) -> HookResult<()> {
        let mut cleanup = IdentitySafeFailureAccumulator::default();
        for path in [&self.save_release, &self.trigger] {
            cleanup.add(
                write_parent_marker(path)
                    .err()
                    .map(|error| Arc::new(error) as _),
            );
        }
        let mut put_quiescent = true;
        if let Some((cancel, worker)) = self.put.take() {
            let _ = cancel.send(());
            let deadline = Instant::now() + HELD_CLIENT_CLOSE;
            while !worker.is_finished() && sleep_until(deadline, POLL) {}
            put_quiescent = worker.is_finished();
            if put_quiescent {
                cleanup.add(worker.join().err().map(|payload| panic_failure(&*payload)));
            } else {
                cleanup.add(Some(Arc::new(timed_out(
                    "held PUT client survived cleanup",
                ))));
            }
        }
        if let Some(child) = &mut self.child {
            cleanup.add(child.close().err().map(Into::into));
        }
        for probe in &mut self.probes {
            if !probe.is_quiescent() {
                cleanup.add(probe.close_probe().err().map(Into::into));
            }
        }
        let failure = fixture_failure_text(&outcome, &cleanup);
        cleanup.add(
            self.write_evidence(failure.as_deref())
                .err()
                .map(|error| Arc::new(error) as _),
        );
        let quiescent = put_quiescent
            && self
                .child
                .as_ref()
                .is_none_or(HookRunningChild::is_quiescent)
            && self.probes.iter().all(HookRunningChild::is_quiescent);
        // The parent watchdog is an absolute deadline. It owns no thread that can outlive the fixture.
        let retained = format!(
            "{} fixture retained because a child/request/probe helper was not quiescent",
            self.mode.label()
        );
        cleanup.add(
            self.fixture
                .cleanup(quiescent, HELD_CLEANUP, &retained)
                .err()
                .map(|error| Arc::new(error) as _),
        );
        finish_fixture(outcome, cleanup)
    }

    fn write_evidence(&self, failure: Option<&str>) -> io::Result<()> {
        let prefix = format!("{EVIDENCE_PREFIX}-{}", self.mode.label());
        let observed = self.child.as_ref().map(HookRunningChild::snapshot);
        write_held_evidence(
            &self.fixture,
            &prefix,
            observed.as_ref(),
            &self.page,
            &self.markers.token,
            &self.timing,
            failure,
        )?;
        let evidence = evidence_dir()?;
        for (label, probe) in [
            ("held", &self.held_probe),
            ("available", &self.available_probe),
        ] {
            if let Some(probe) = probe {
                write_probe_evidence(&evidence, &prefix, label, probe)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct HookHttp {
    runtime: Runtime,
    connect_limit: Duration,
}

#[derive(Debug)]
pub struct HookHttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl HookHttpResponse {
    pub fn text(&self) -> String {
        compat::decode_to_string(&self.body)
    }
}

impl HookHttp {
    pub fn new(connect_limit: Duration) -> io::Result<Self> {
        Ok(Self {
            runtime: Builder::new_current_thread().enable_all().build()?,
            connect_limit,
        })
    }

    pub fn request(
        &self,
        port: u16,
        timeout: Duration,
        request: Request<Bytes>,
    ) -> HookResult<HookHttpResponse> {
        self.runtime.block_on(self.exchange(port, timeout, request))
    }

    async fn exchange(
        &self,
        port: u16,
        timeout: Duration,
        mut request: Request<Bytes>,
    ) -> HookResult<HookHttpResponse> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        request
            .headers_mut()
            .insert(header::HOST, address.to_string().parse()?);
        request
            .headers_mut()
            .insert(header::CONNECTION, http::HeaderValue::from_static("close"));
        tokio::time::timeout(timeout, async {
            let socket =
                tokio::time::timeout(self.connect_limit, TcpStream::connect(address)).await??;
            let (mut send, connection) =
                hyper::client::conn::http1::handshake(TokioIo::new(socket)).await?;
            let response = async {
                let response = send.send_request(request.map(Full::new)).await?;
                let (parts, body) = response.into_parts();
                Ok::<_, hyper::Error>(HookHttpResponse {
                    status: parts.status.as_u16(),
                    headers: parts.headers,
                    body: body.collect().await?.to_bytes(),
                })
            };
            // Drive the connection on the request future so dropping it also closes the socket.
            tokio::pin!(response, connection);
            let response = tokio::select! {
                biased;
                result = &mut response => result,
                finished = &mut connection => {
                    finished?;
                    response.await
                }
            }?;
            Ok(response)
        })
        .await?
    }
}

#[derive(Debug, Default)]
struct BoundedOutput {
    bytes: Vec<u8>,
    truncated: bool,
}

impl BoundedOutput {
    fn append(&mut self, bytes: &[u8]) {
        if !self.truncated {
            let captured = bytes
                .len()
                .min(MAX_CAPTURED_OUTPUT_BYTES - self.bytes.len());
            self.bytes.extend_from_slice(&bytes[..captured]);
            self.truncated = captured < bytes.len();
        }
    }
}

#[derive(Debug)]
struct Capture {
    output: Arc<Mutex<BoundedOutput>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<HookResult<()>>>,
}

impl Capture {
    fn start(
        name: &str,
        mut input: impl AsFd + IntoRawFd + Read + Send + 'static,
        workers: &FixtureWorkers,
        failure_seen: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let output = Arc::new(Mutex::new(BoundedOutput::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = workers.start(name, {
            let output = Arc::clone(&output);
            let stop = Arc::clone(&stop);
            move || {
                let captured =
                    match catch_unwind(AssertUnwindSafe(|| drain(&mut input, &output, &stop))) {
                        Ok(result) => result.map_err(Into::into),
                        Err(payload) => Err(panic_failure(payload.as_ref()).into()),
                    };
                let mut cleanup = IdentitySafeFailureAccumulator::default();
                cleanup.add(close_file(input).err().map(|error| Arc::new(error) as _));
                // The first drain failure wins even when stderr reports it before stdout is joined.
                match finish_fixture(Ok(captured), cleanup) {
                    Err(error) if !failure_seen.swap(true, Ordering::AcqRel) => Err(error),
                    _ => Ok(()),
                }
            }
        })?;
        Ok(Self {
            output,
            stop,
            worker: Some(worker),
        })
    }

    fn snapshot(&self) -> Vec<u8> {
        self.output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bytes
            .clone()
    }

    fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    fn join_finished(&mut self) -> HookResult<()> {
        if !self.is_finished() {
            return Ok(());
        }
        match self.worker.take().map(JoinHandle::join) {
            Some(Err(payload)) => Err(panic_failure(payload.as_ref()).into()),
            Some(Ok(result)) => result,
            None => Ok(()),
        }
    }
}

fn drain(
    input: &mut (impl AsFd + Read),
    output: &Mutex<BoundedOutput>,
    stop: &AtomicBool,
) -> io::Result<()> {
    let timeout = Timespec::try_from(POLL).map_err(io::Error::other)?;
    let mut buffer = [0; 8192];
    while !stop.load(Ordering::Acquire) {
        let mut fds = [PollFd::new(&*input, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) | Err(Errno::INTR) => continue,
            Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
        match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(length) => {
                // Drain past the cap so diagnostics cannot prevent the child exiting.
                output
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .append(&buffer[..length]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookHealthObservation {
    pub status: u16,
    pub body: String,
}

#[derive(Debug)]
pub struct HookRunningChild {
    process: Child,
    watchdog: ParentWatchdog,
    stdout: Option<Capture>,
    stderr: Option<Capture>,
    workers: FixtureWorkers,
    command: Vec<OsString>,
    environment: IndexMap<OsString, OsString>,
    started: Instant,
    exited: bool,
    terminated_at: Option<Instant>,
    reaped: Option<ExitStatus>,
    exit_code: i32,
    tree_finished: bool,
    signal_sent_at: Option<Instant>,
    signal_exit_code: i32,
    health_status: i32,
    health_body: String,
    healthy_at: Option<Instant>,
    requested_port: u16,
    bound_port: Option<u16>,
}

impl HookRunningChild {
    pub fn launch(
        command: Command,
        watchdog: ParentWatchdog,
        requested_port: u16,
    ) -> HookResult<Self> {
        let mut child = Self::spawn(command, watchdog, requested_port)?;
        if let Err(error) = child.start_capture() {
            let mut cleanup = IdentitySafeFailureAccumulator::default();
            cleanup.add(child.close().err().map(Into::into));
            finish_fixture(Ok(Err(error.into())), cleanup)?;
        }
        Ok(child)
    }

    fn spawn(
        mut command: Command,
        watchdog: ParentWatchdog,
        requested_port: u16,
    ) -> io::Result<Self> {
        watchdog.check("parent watchdog")?;
        let argv = std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(OsStr::to_owned)
            .collect();
        let environment = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        let process = command
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        drop(command);
        Ok(Self {
            process,
            watchdog,
            stdout: None,
            stderr: None,
            workers: FixtureWorkers::default(),
            command: argv,
            environment,
            started: Instant::now(),
            exited: false,
            terminated_at: None,
            reaped: None,
            exit_code: -1,
            tree_finished: false,
            signal_sent_at: None,
            signal_exit_code: -1,
            health_status: -1,
            health_body: String::new(),
            healthy_at: None,
            requested_port,
            bound_port: None,
        })
    }

    fn start_capture(&mut self) -> io::Result<()> {
        let failure_seen = Arc::new(AtomicBool::new(false));
        let stdout = self
            .process
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        self.stdout = Some(Capture::start(
            "plainbase-hook-stdout",
            stdout,
            &self.workers,
            Arc::clone(&failure_seen),
        )?);
        let stderr = self
            .process
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("missing child stderr"))?;
        self.stderr = Some(Capture::start(
            "plainbase-hook-stderr",
            stderr,
            &self.workers,
            failure_seen,
        )?);
        Ok(())
    }

    pub fn is_alive(&mut self) -> io::Result<bool> {
        if !self.exited {
            // Delay reaping until cleanup so the group leader's PID stays reserved while signalling its tree.
            loop {
                match waitid(
                    WaitId::Pid(Pid::from_child(&self.process)),
                    WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT | WaitIdOptions::EXITED,
                ) {
                    Ok(Some(status)) => {
                        self.exit_code = status
                            .exit_status()
                            .or_else(|| status.terminating_signal().map(|signal| 128 + signal))
                            .unwrap_or(-1);
                        self.exited = true;
                        break;
                    }
                    Ok(None) => break,
                    Err(Errno::INTR) => continue,
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Ok(!self.exited)
    }

    pub fn await_marker(&mut self, marker: &Path, name: &str) -> HookResult<()> {
        let deadline = operation_deadline(self.watchdog, HELD_OPERATION)?;
        while !marker.exists() {
            self.watchdog.check("parent watchdog")?;
            if !self.is_alive()? {
                return Err(io::Error::other(format!(
                    "child exited before {name} marker: {}",
                    self.diagnostics()
                ))
                .into());
            }
            if !sleep_until(deadline, HELD_POLL) {
                return Err(timed_out(format!(
                    "missing {name} marker after {}ms",
                    HELD_OPERATION.as_millis()
                ))
                .into());
            }
        }
        Ok(())
    }

    pub fn await_bound_port(&mut self, marker: &Path) -> HookResult<u16> {
        self.await_marker(marker, "bound-port")?;
        let text = fs::read_to_string(marker)?;
        let port = text
            .strip_prefix("port=")
            .and_then(|text| text.strip_suffix('\n'))
            .and_then(compat::to_int_or_null)
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port > 0 && text == format!("port={port}\n"))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid bound-port marker: {text}"),
                )
            })?;
        self.bound_port = Some(port);
        Ok(port)
    }

    pub fn await_health(&mut self, port: u16) -> HookResult<HookHealthObservation> {
        let deadline = operation_deadline(self.watchdog, BOOT_DEADLINE)?;
        // Requests drive and close their own sockets. There is no background health worker to join.
        let client = HookHttp::new(Duration::from_secs(1))?;
        let mut last_response = "no response".to_owned();
        while Instant::now() < deadline {
            if !self.is_alive()? {
                return Err(io::Error::other(format!(
                    "child exited before healthz: {}",
                    self.diagnostics()
                ))
                .into());
            }
            let timeout =
                Duration::from_secs(1).min(deadline.saturating_duration_since(Instant::now()));
            let request = Request::builder()
                .method(Method::GET)
                .uri("/healthz")
                .body(Bytes::new())?;
            if let Ok(response) = client.request(port, timeout, request) {
                self.health_status = i32::from(response.status);
                self.health_body = response.text();
                if response.status == 200 {
                    self.healthy_at = Some(Instant::now());
                    return Ok(HookHealthObservation {
                        status: response.status,
                        body: self.health_body.clone(),
                    });
                }
                last_response = format!("HTTP {}: {}", response.status, self.health_body);
            }
            let _ = sleep_until(deadline, HELD_POLL);
        }
        Err(timed_out(format!(
            "child did not reach healthz within {}ms: {last_response}; {}",
            BOOT_DEADLINE.as_millis(),
            self.diagnostics()
        ))
        .into())
    }

    pub fn send_signal(&mut self, signal: Signal) -> io::Result<()> {
        if !self.is_alive()? {
            return Err(io::Error::other(format!(
                "child is not alive before {signal:?}"
            )));
        }
        self.signal_sent_at = Some(Instant::now());
        // The syscall gives the signal result directly, without a second child to reap.
        let signalled = kill_process(Pid::from_child(&self.process), signal);
        self.signal_exit_code = i32::from(signalled.is_err());
        signalled.map_err(Into::into)
    }

    pub fn await_exit(&mut self, timeout: Duration) -> io::Result<()> {
        let deadline = operation_deadline(self.watchdog, timeout)?;
        while self.is_alive()? {
            if !sleep_until(deadline, HELD_POLL) {
                return Err(timed_out(format!(
                    "child did not exit within {}ms: {}",
                    timeout.as_millis(),
                    self.diagnostics()
                )));
            }
        }
        self.terminated_at = Some(Instant::now());
        Ok(())
    }

    #[must_use]
    pub fn is_quiescent(&self) -> bool {
        self.tree_finished && self.streams_joined()
    }

    pub fn diagnostics(&self) -> String {
        let (stdout, stderr) = self.output();
        format!(
            "stdout={} stderr={}",
            compat::decode_to_string(&stdout),
            compat::decode_to_string(&stderr),
        )
    }

    pub fn owner_completion_ms(&self) -> io::Result<i64> {
        if !self.streams_joined() {
            return Err(io::Error::other(
                "owner completion requires joined child streams",
            ));
        }
        let (_, stderr) = self.output();
        static COMPLETION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"shutdown complete in ([0-9]+)ms")
                .expect("constant shutdown duration pattern")
        });
        COMPLETION
            .captures(&compat::decode_to_string(&stderr))
            .and_then(|capture| capture.get(1)?.as_str().parse().ok())
            .ok_or_else(|| io::Error::other("child stderr has no completed owner duration"))
    }

    pub fn close(&mut self) -> HookResult<()> {
        let mut failures = IdentitySafeFailureAccumulator::default();
        failures.add(
            self.terminate_tree()
                .err()
                .map(|error| Arc::new(error) as _),
        );
        self.finish_streams(Instant::now() + STREAM_DEADLINE, &mut failures, false);
        finish_fixture(Ok(Ok(())), failures)
    }

    pub fn close_probe(&mut self) -> HookResult<()> {
        let deadline = Instant::now() + FORCE_REAP;
        let mut failures = IdentitySafeFailureAccumulator::default();
        failures.add(
            self.terminate_probe(deadline)
                .err()
                .map(|error| Arc::new(error) as _),
        );
        self.finish_streams(deadline, &mut failures, true);
        finish_fixture(Ok(Ok(())), failures)
    }

    pub fn snapshot(&self) -> ChildObservation {
        let (stdout, stderr) = self.output();
        ChildObservation {
            command: self.command.clone(),
            environment: self.environment.clone(),
            exit_code: self.exit_code,
            stdout,
            stderr,
            duration_ms: self.started.elapsed().as_millis(),
            startup_ms: millis_between(Some(self.started), self.healthy_at),
            shutdown_ms: millis_between(self.signal_sent_at, self.terminated_at),
            signal_exit_code: self.signal_exit_code,
            health_status: self.health_status,
            health_body: self.health_body.clone(),
            requested_port: self.requested_port,
            bound_port: self.bound_port,
        }
    }

    fn terminate_probe(&mut self, deadline: Instant) -> io::Result<()> {
        if self.tree_finished {
            return Ok(());
        }
        // The lock probe performs one file-lock operation and launches no descendants.
        if self.is_alive()? {
            self.process.kill()?;
            while self.is_alive()? {
                if !sleep_until(deadline, POLL) {
                    return Err(timed_out("lock probe process survived cleanup"));
                }
            }
        }
        self.reaped = Some(self.process.wait()?);
        self.tree_finished = true;
        Ok(())
    }

    fn terminate_tree(&mut self) -> io::Result<()> {
        if self.tree_finished {
            return Ok(());
        }
        // The fixture owns the launch group. Git invocations in separate groups belong to the server.
        let group = Pid::from_child(&self.process);
        let deadline = Instant::now() + TREE_CLEANUP;
        if self.reaped.is_none() {
            signal_tree(group, Signal::TERM)?;
            let limit = deadline - FORCE_REAP;
            while (self.is_alive()? || !self.streams_finished()) && sleep_until(limit, POLL) {}
            // A member may have closed both streams while still running, so finish the group before reaping.
            signal_tree(group, Signal::KILL)?;
            while self.is_alive()? {
                if !sleep_until(deadline, POLL) {
                    return Err(timed_out(format!("child {group:?} survived termination")));
                }
            }
            let exit = self.process.wait()?;
            self.exit_code = exit
                .code()
                .or_else(|| exit.signal().map(|signal| 128 + signal))
                .unwrap_or(-1);
            self.reaped = Some(exit);
        }
        loop {
            match test_kill_process_group(group) {
                Err(Errno::SRCH) => {
                    self.tree_finished = true;
                    return Ok(());
                }
                // Darwin answers EPERM for a group whose members are all zombies awaiting their reaper.
                Ok(()) | Err(Errno::PERM) if sleep_until(deadline, POLL) => {}
                Ok(()) | Err(Errno::PERM) => {
                    return Err(timed_out(format!(
                        "owned process survivors in {group:?} after {}ms",
                        TREE_CLEANUP.as_millis()
                    )));
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn finish_streams(
        &mut self,
        deadline: Instant,
        failures: &mut IdentitySafeFailureAccumulator,
        probe: bool,
    ) {
        // A partial capture setup can leave a pipe on the child without a drain to close it.
        if let Some(stdout) = self.process.stdout.take() {
            failures.add(close_file(stdout).err().map(|error| Arc::new(error) as _));
        }
        if let Some(stderr) = self.process.stderr.take() {
            failures.add(close_file(stderr).err().map(|error| Arc::new(error) as _));
        }
        let initial_deadline = if probe {
            Instant::now()
        } else {
            deadline - STREAM_CLOSE_JOIN
        };
        while !self.streams_finished() && sleep_until(initial_deadline, POLL) {}
        if !self.streams_finished() {
            for stream in [&self.stdout, &self.stderr].into_iter().flatten() {
                stream.stop.store(true, Ordering::Release);
            }
            while !self.streams_finished() && sleep_until(deadline, POLL) {}
        }
        if !self.streams_finished() {
            let message = if probe {
                "lock probe output drain survived cleanup".to_owned()
            } else {
                format!(
                    "stream drain exceeded {}ms: {}",
                    STREAM_DEADLINE.as_millis(),
                    self.diagnostics()
                )
            };
            failures.add(Some(Arc::new(timed_out(message))));
        }
        let failure = if probe {
            "lock probe output drain failed"
        } else {
            "stream drain failed"
        };
        self.join_streams(failure, failures);
    }

    fn join_streams(
        &mut self,
        description: &'static str,
        failures: &mut IdentitySafeFailureAccumulator,
    ) {
        for stream in [&mut self.stdout, &mut self.stderr].into_iter().flatten() {
            failures.add(
                stream
                    .join_finished()
                    .err()
                    .map(|error| Arc::new(DrainFailure(description, error)) as _),
            );
        }
    }

    fn streams_joined(&self) -> bool {
        [&self.stdout, &self.stderr]
            .into_iter()
            .flatten()
            .all(|capture| capture.worker.is_none())
    }

    fn streams_finished(&self) -> bool {
        [&self.stdout, &self.stderr]
            .into_iter()
            .flatten()
            .all(Capture::is_finished)
    }

    fn output(&self) -> (Vec<u8>, Vec<u8>) {
        (
            self.stdout
                .as_ref()
                .map_or_else(Vec::new, Capture::snapshot),
            self.stderr
                .as_ref()
                .map_or_else(Vec::new, Capture::snapshot),
        )
    }
}

pub fn run_lock_probe(
    fixture: &HookFixture,
    probes: &mut Vec<HookRunningChild>,
    watchdog: ParentWatchdog,
) -> HookResult<ProbeObservation> {
    let mut command = fixture.child_command(0, "lock-probe", &[])?;
    command
        .current_dir(fixture.base.path())
        .args(["--format", "terse"]);
    // Register the process before starting either drain so cleanup can still see a partial launch.
    let probe = probes.push_mut(HookRunningChild::spawn(command, watchdog, 0)?);
    let outcome = catch_unwind(AssertUnwindSafe(|| -> HookResult<ProbeObservation> {
        probe.start_capture()?;
        let started = Instant::now();
        let deadline = operation_deadline(watchdog, PROBE_DEADLINE)?;
        while probe.is_alive()? {
            watchdog.check("parent watchdog")?;
            if !sleep_until(deadline, HELD_POLL) {
                return Err(timed_out("lock probe did not terminate").into());
            }
        }
        while !probe.streams_finished() {
            if !sleep_until(deadline, POLL) {
                return Err(timed_out("lock probe output drain survived observation").into());
            }
        }
        // Join the drains before interpreting their bytes so a read failure stays the primary.
        let mut drains = IdentitySafeFailureAccumulator::default();
        probe.join_streams("lock probe output drain failed", &mut drains);
        finish_fixture(Ok(Ok(())), drains)?;
        let child = probe.snapshot();
        // The test binary prints this preamble before giving the probe control of the streams.
        let stdout = child
            .stdout
            .strip_prefix(b"\nrunning 1 test\n")
            .unwrap_or(&child.stdout)
            .to_vec();
        let observation = ProbeObservation {
            command: child.command,
            exit_code: child.exit_code,
            stdout,
            stderr: child.stderr,
            duration_ms: started.elapsed().as_millis(),
        };
        if observation.exit_code != 0 {
            return Err(io::Error::other(format!(
                "lock probe exited {}: {}",
                observation.exit_code,
                observation.stdout_text()
            ))
            .into());
        }
        if !matches!(observation.stdout.as_slice(), b"HELD\n" | b"AVAILABLE\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "lock probe output was not exact: {}",
                    observation.stdout_text()
                ),
            )
            .into());
        }
        if !observation.stderr.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "lock probe wrote unexpected stderr: {}",
                    observation.stderr_text()
                ),
            )
            .into());
        }
        Ok(observation)
    }));
    let mut cleanup = IdentitySafeFailureAccumulator::default();
    cleanup.add(probe.close_probe().err().map(Into::into));
    finish_fixture(outcome, cleanup)
}

impl Drop for HookRunningChild {
    fn drop(&mut self) {
        if !self.is_quiescent() {
            let _ = self.close();
        }
    }
}

fn signal_tree(group: Pid, signal: Signal) -> io::Result<()> {
    match kill_process_group(group, signal) {
        // Darwin answers EPERM when every member is a zombie, which needs no signal; the reap loop confirms the end.
        Ok(()) | Err(Errno::SRCH) | Err(Errno::PERM) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildObservation {
    pub command: Vec<OsString>,
    pub environment: IndexMap<OsString, OsString>,
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub duration_ms: u128,
    pub startup_ms: i64,
    pub shutdown_ms: i64,
    pub signal_exit_code: i32,
    pub health_status: i32,
    pub health_body: String,
    pub requested_port: u16,
    pub bound_port: Option<u16>,
}

impl ChildObservation {
    pub fn stdout_text(&self) -> String {
        compat::decode_to_string(&self.stdout)
    }

    pub fn stderr_text(&self) -> String {
        compat::decode_to_string(&self.stderr)
    }

    fn bound_port_text(&self) -> String {
        self.bound_port
            .map_or_else(|| "null".into(), |port| port.to_string())
    }

    fn write_invocation(
        &self,
        output: &mut impl Write,
        fixture_environment: &IndexMap<&str, OsString>,
    ) -> io::Result<()> {
        writeln!(output, "command=")?;
        for argument in &self.command {
            writeln!(output, "{}", argument.to_string_lossy())?;
        }
        writeln!(output, "environment=")?;
        // Command enumerates variables by name, so recover the fixture's insertion order here.
        for key in fixture_environment.keys() {
            if let Some(value) = self.environment.get(OsStr::new(key)) {
                writeln!(output, "{key}={}", value.to_string_lossy())?;
            }
        }
        for (key, value) in &self.environment {
            if !key
                .to_str()
                .is_some_and(|key| fixture_environment.contains_key(key))
            {
                writeln!(
                    output,
                    "{}={}",
                    key.to_string_lossy(),
                    value.to_string_lossy()
                )?;
            }
        }
        Ok(())
    }
}

pub fn assert_close_receipts(path: &Path) -> io::Result<()> {
    let receipts = read_receipts(path)?;
    for (prefix, with_lock) in [
        ("close=", true),
        ("close-entry=", false),
        ("close-entry=", true),
    ] {
        // The fixture observes the app and search database closes while the data lock is held.
        let lock_fact = if with_lock { " lockHeld=true" } else { "" };
        let expected = [
            format!("{prefix}app{lock_fact}"),
            format!("{prefix}search{lock_fact}"),
        ];
        let mut actual: Vec<_> = receipts
            .iter()
            .filter(|line| {
                line.starts_with(prefix)
                    && (prefix == "close=" || line.contains(" lockHeld=") == with_lock)
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected.iter().collect::<Vec<_>>());
    }
    Ok(())
}

pub fn read_receipts(path: &Path) -> io::Result<Vec<String>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(receipt_lines(&text).map(str::to_owned).collect())
}

fn receipt_lines(text: &str) -> impl Iterator<Item = &str> {
    // A final separator terminates the last receipt, without creating an empty one.
    let mut lines = compat::lines(text).peekable();
    std::iter::from_fn(move || {
        let line = lines.next()?;
        (!line.is_empty() || lines.peek().is_some()).then_some(line)
    })
}

pub fn read_key_value(path: &Path) -> io::Result<IndexMap<String, String>> {
    let text = fs::read_to_string(path)?;
    receipt_lines(&text)
        .filter(|line| !compat::is_blank(line))
        .map(|line| {
            let (key, value) = line
                .split_once('=')
                .filter(|(key, _)| !key.is_empty())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("malformed marker line: {line}"),
                    )
                })?;
            Ok((key.to_owned(), value.to_owned()))
        })
        .collect()
}

fn isolated_environment(
    base: &Path,
    data: &Path,
    content: &Path,
) -> io::Result<IndexMap<&'static str, OsString>> {
    let git = resolved_git()?;
    let git_dir = git
        .parent()
        .ok_or_else(|| io::Error::other("git executable has no parent"))?;
    let path = env::join_paths([git_dir, Path::new("/usr/bin"), Path::new("/bin")])
        .map_err(io::Error::other)?;
    let home = base.join("home");
    let temp = base.join("tmp");
    fs::create_dir(&home)?;
    fs::create_dir(&temp)?;
    let locale = fixed_locale();
    Ok(IndexMap::from([
        ("PATH", path),
        ("HOME", home.into_os_string()),
        ("TMPDIR", temp.into_os_string()),
        ("LANG", locale.into()),
        ("LC_ALL", locale.into()),
        ("DATA_DIR", data.into()),
        ("CONTENT_DIR", content.into()),
        ("PLAINBASE_LOG_LEVEL", "INFO".into()),
    ]))
}

fn resolved_git() -> io::Result<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file() && access(candidate, Access::EXEC_OK).is_ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "git is required on the test PATH"))?
        .canonicalize()
}

fn fixed_locale() -> &'static str {
    if cfg!(target_os = "macos") {
        "en_US.UTF-8"
    } else {
        "C.UTF-8"
    }
}

const NO_CHILD_EVIDENCE: &[u8] = b"outcome=FAILURE\nno_child_observation=true\n";

pub fn evidence_dir() -> io::Result<PathBuf> {
    let evidence = match env::var_os(EVIDENCE_DIR) {
        Some(path) => invocation_path(Path::new(&path), &env::current_dir()?),
        None => invocation_path(
            Path::new("../../target/server-run-hook-evidence"),
            Path::new(env!("CARGO_MANIFEST_DIR")),
        ),
    };
    fs::create_dir_all(&evidence)?;
    Ok(evidence)
}

pub fn write_evidence(
    observed: Option<&ChildObservation>,
    report: &Path,
    failure: Option<&str>,
    prefix: &str,
    fixture_environment: &IndexMap<&str, OsString>,
) -> io::Result<()> {
    let evidence = evidence_dir()?;
    let output = |suffix: &str| evidence.join(format!("{prefix}.{suffix}"));
    let Some(observed) = observed else {
        return write_file(&output("meta"), NO_CHILD_EVIDENCE);
    };
    write_file(&output("stdout"), &observed.stdout)?;
    write_file(&output("stderr"), &observed.stderr)?;
    let receipts = match fs::read(report) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    write_file(&output("receipts"), &receipts)?;
    let mut meta = Vec::new();
    writeln!(
        meta,
        "outcome={}",
        if failure.is_some() { "FAILURE" } else { "PASS" }
    )?;
    observed.write_invocation(&mut meta, fixture_environment)?;
    writeln!(
        meta,
        "exit={}\nduration_ms={}\nstartup_ms={}\nshutdown_ms={}\nhealth_status={}\nrequested_port={}\nbound_port={}\nhealth_body={}\nkill_exit={}",
        observed.exit_code,
        observed.duration_ms,
        observed.startup_ms,
        observed.shutdown_ms,
        observed.health_status,
        observed.requested_port,
        observed.bound_port_text(),
        observed.health_body,
        observed.signal_exit_code,
    )?;
    if let Some(failure) = failure {
        writeln!(meta, "failure_message={failure}")?;
    }
    write_file(&output("meta"), &meta)
}

pub fn write_held_evidence(
    fixture: &HookFixture,
    prefix: &str,
    observed: Option<&ChildObservation>,
    page: &Path,
    token: &Path,
    timing: &Timing,
    failure: Option<&str>,
) -> io::Result<()> {
    write_evidence(
        observed,
        &fixture.report,
        failure,
        prefix,
        &fixture.environment,
    )?;
    let evidence = evidence_dir()?;
    if observed.is_none() {
        let receipts = match fs::read(&fixture.report) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        write_file(&evidence.join(format!("{prefix}.receipts")), &receipts)?;
    }
    if page.try_exists()? {
        write_file(
            &evidence.join(format!("{prefix}-final-page.md")),
            &fs::read(page)?,
        )?;
    }
    let times = evidence_lines(&timing.values, "_ms")?;
    write_file(&evidence.join(format!("{prefix}.timing")), &times)?;
    copy_fixture_evidence(
        &fixture.base,
        token,
        &evidence,
        &format!("{prefix}-fixture"),
        true,
    )
}

fn evidence_lines(
    values: &IndexMap<&str, impl std::fmt::Display>,
    key_suffix: &str,
) -> io::Result<Vec<u8>> {
    // The evidence readers get a final newline even when no observations were recorded.
    let mut output = Vec::new();
    for (key, value) in values {
        writeln!(output, "{key}{key_suffix}={value}")?;
    }
    if output.is_empty() {
        output.push(b'\n');
    }
    Ok(output)
}

pub fn write_probe_evidence(
    evidence: &Path,
    prefix: &str,
    label: &str,
    probe: &ProbeObservation,
) -> io::Result<()> {
    let output = |suffix: &str| evidence.join(format!("{prefix}-probe-{label}.{suffix}"));
    write_file(&output("stdout"), &probe.stdout)?;
    write_file(&output("stderr"), &probe.stderr)?;
    let mut meta = Vec::new();
    writeln!(
        meta,
        "exit={}\nduration_ms={}\ncommand=",
        probe.exit_code, probe.duration_ms
    )?;
    for arg in &probe.command {
        writeln!(meta, "{}", arg.to_string_lossy())?;
    }
    write_file(&output("meta"), &meta)
}

fn copy_fixture_evidence(
    base: &TempDir,
    token: &Path,
    evidence: &Path,
    prefix: &str,
    skip_temporary: bool,
) -> io::Result<()> {
    for entry in fs::read_dir(base.path())? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if path == token
            || (skip_temporary && name.to_string_lossy().contains(".tmp"))
            || !path.is_file()
        {
            continue;
        }
        let mut destination = OsString::from(format!("{prefix}-"));
        destination.push(name);
        write_file(&evidence.join(destination), &fs::read(path)?)?;
    }
    Ok(())
}

pub fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(bytes);
    written.and(close_file(file))
}

fn delete_tree(path: &Path, deadline: Instant) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if metadata.is_dir() {
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut children = entries.collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable_by_key(fs::DirEntry::file_name);
        for child in children.into_iter().rev() {
            delete_tree(&child.path(), deadline)?;
        }
    }
    if Instant::now() >= deadline {
        return Err(timed_out(format!(
            "fixture cleanup exceeded {}ms",
            TREE_CLEANUP.as_millis()
        )));
    }
    let result = if metadata.is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    };
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn operation_deadline(watchdog: ParentWatchdog, limit: Duration) -> io::Result<Instant> {
    watchdog.check("parent watchdog")?;
    Ok(Instant::now()
        .checked_add(limit)
        .map_or(watchdog.deadline, |bounded| watchdog.deadline.min(bounded)))
}

#[must_use]
pub fn sleep_until(deadline: Instant, cadence: Duration) -> bool {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return false;
    }
    thread::sleep(remaining.min(cadence));
    true
}

fn millis_between(start: Option<Instant>, end: Option<Instant>) -> i64 {
    start.zip(end).map_or(-1, |(start, end)| {
        i64::try_from(end.saturating_duration_since(start).as_millis()).unwrap_or(i64::MAX)
    })
}

fn timed_out(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, message.into())
}

/// Runs a callback control with the same bounded process and stream owner as the hook fixtures.
pub fn run_pending_startup_child(
    scenario: &str,
    mut command: Command,
    environment: &IndexMap<&str, OsString>,
) -> HookResult<()> {
    with_parent_watchdog(|watchdog| {
        let temp = environment.get("TMPDIR").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "pending child TMPDIR is missing",
            )
        })?;
        command.current_dir(temp).env_clear().envs(environment);
        let mut child = HookRunningChild::launch(command, watchdog, 0)?;
        let outcome = child
            .await_exit(Duration::from_secs(45))
            .map_err(Into::into);
        let mut cleanup = IdentitySafeFailureAccumulator::default();
        cleanup.add(child.close().err().map(Into::into));

        let observed = child.snapshot();
        let quiescent = child.is_quiescent();
        let evidence = (|| -> io::Result<()> {
            let dir = evidence_dir()?;
            let output = |suffix: &str| dir.join(format!("pending-{scenario}.{suffix}"));
            write_file(&output("stdout"), &observed.stdout)?;
            write_file(&output("stderr"), &observed.stderr)?;
            write_file(
                &output("meta"),
                format!(
                    "exit={}\nduration_ms={}\nquiescent={quiescent}\n",
                    observed.exit_code, observed.duration_ms
                )
                .as_bytes(),
            )
        })();
        cleanup.add(evidence.err().map(|error| Arc::new(error) as _));
        if !quiescent {
            cleanup.add(Some(Arc::new(io::Error::other(
                "pending fixture owner is not quiescent",
            ))));
        }

        finish_fixture(Ok(outcome), cleanup)?;
        let output = observed.stdout_text() + &observed.stderr_text();
        if observed.exit_code != 0 {
            let units: Vec<_> = output.encode_utf16().collect();
            let tail = String::from_utf16_lossy(&units[units.len().saturating_sub(12_000)..]);
            return Err(io::Error::other(format!(
                "owned {scenario} child exit {}: {tail}",
                observed.exit_code
            ))
            .into());
        }
        if !output.contains(&format!("PASS {scenario}")) {
            return Err(
                io::Error::other("owned child did not complete its causal assertions").into(),
            );
        }
        Ok(())
    })
}
