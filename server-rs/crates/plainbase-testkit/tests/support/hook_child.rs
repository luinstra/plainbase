//! Launch and supervise child processes for server shutdown tests.

use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plainbase_cli::cli::system_command_output;
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::{
    RunFailureSource, bootstrap, report_and_exit, run_server_process, security_module,
};
use plainbase_config::{AuthMode, InvocationInputs, PlainbaseConfig};
use plainbase_domain::compat;
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::principal::Principal;
use plainbase_domain::repository::{AgentMode, StoreError};
use plainbase_domain::root::RootName;
use plainbase_domain::service::{
    AssetWriteOutcome, CreateIntent, CreateOutcome, MutatingFacade, ReindexResult, SaveRequest,
    SaveResult, ServiceError, WriteOrigin, WritePipeline,
};
use plainbase_fs::{DataDirLock, Marker};
use plainbase_git::GitExecutor;
use plainbase_http::{HttpAdmission, HttpFailure, HttpServer, HttpStopOutcome, http_runtime};
use plainbase_lifecycle::{
    CleanupDomain, FailureSink, LifecycleFailure, Phase, StopCause, StopLatch,
};
use plainbase_store::sqldelight::{AppDb, SqlDelightApiTokenRepository};
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use super::child::{FixtureWorkers, publish_bound_port_on_ready, write_marker};
use super::command::CommandFixtureError;

const SCENARIO: &str = "PLAINBASE_HOOK_CHILD";
const POLL: Duration = Duration::from_millis(25);
const FIXTURE_WAIT: Duration = Duration::from_secs(30);
const HELPER_DRAIN: Duration = Duration::from_secs(2);

/// Re-executes the named integration test with private fixture arguments outside libtest's argv.
pub fn command(test_name: &str, scenario: &str, args: &[(&str, &OsStr)]) -> io::Result<Command> {
    let mut command = Command::new(env::current_exe()?);
    command.args(["--exact", test_name]).env(SCENARIO, scenario);
    for (index, (name, value)) in args.iter().enumerate() {
        command
            .env(format!("{SCENARIO}_NAME_{index}"), name)
            .env(format!("{SCENARIO}_VALUE_{index}"), value);
    }
    command.env(format!("{SCENARIO}_COUNT"), args.len().to_string());
    Ok(command)
}

/// Runs the process boundary only when this test invocation was launched as the hook child.
pub fn run_if_child() -> Result<(), CommandFixtureError> {
    let Some(scenario) = env::var_os(SCENARIO) else {
        return Ok(());
    };
    if scenario == "lock-probe" {
        return run_lock_probe();
    }
    let intake = bootstrap()?;
    let arguments = Arguments::from_env(scenario == "cancellable-body")?;
    let output = system_command_output("plain")?;
    let content = if arguments.path("--boot-git").is_some() {
        // The rebuild still runs with an unavailable root, without starting a native watcher.
        arguments.content.join("absent")
    } else {
        arguments.content.clone()
    };
    let mut config = PlainbaseConfig::new(
        content,
        arguments.data.clone(),
        PlainbaseConfig::DEFAULT_HOST.to_owned(),
        arguments.port,
    );
    config.git.enabled =
        Some(scenario == "boot-git-gate" || arguments.path("--git-write").is_some());
    if scenario == "loopback-log" {
        config.auth.insecure_http = InvocationInputs::capture()?.load()?.auth.insecure_http;
    }
    if arguments.path("--token").is_some() {
        config.auth.mode = AuthMode::Builtin;
        config.auth.agent_direct_commit_globs = vec!["docs/**".to_owned()];
    }

    let fixture = Arc::new(HookChild::new(arguments));
    let mut outcome = run_server_process(&config, &output, intake, fixture.control()?);
    let status = if outcome.boot_refused {
        1
    } else if outcome.primary.is_none() {
        0
    } else {
        -1
    };
    if let Some(error) = lock(&fixture.watcher_failure).take() {
        record(
            &mut outcome,
            CleanupDomain::Finalization,
            LifecycleFailure::error(error),
        );
    }
    let mut finalization = Vec::new();
    retain(
        &mut finalization,
        fixture.marker("--run-finished", &format!("status={status}\n"), false),
    );
    finalization.extend(fixture.drain_helpers().into_iter().map(lifecycle_failure));
    for failure in std::mem::take(&mut *lock(&fixture.early_close_failures)) {
        record(&mut outcome, CleanupDomain::Resource, failure);
    }
    for failure in finalization {
        record(&mut outcome, CleanupDomain::Finalization, failure);
    }
    report_and_exit(outcome)
}

fn run_lock_probe() -> Result<(), CommandFixtureError> {
    let data = env::var_os("DATA_DIR").ok_or_else(|| invalid("missing lock probe DATA_DIR"))?;
    let response = if data_lock_held(Path::new(&data))? {
        b"HELD\n".as_slice()
    } else {
        b"AVAILABLE\n".as_slice()
    };
    let mut stdout = io::stdout().lock();
    stdout.write_all(response)?;
    stdout.flush()?;
    // The parent reads the probe protocol directly from stdout.
    std::process::exit(0);
}

#[derive(Debug)]
struct Arguments {
    content: PathBuf,
    data: PathBuf,
    report: PathBuf,
    port: i32,
    cancellable_body: bool,
    values: BTreeMap<OsString, OsString>,
}

impl Arguments {
    fn from_env(cancellable_body: bool) -> io::Result<Self> {
        let invalid_pair = || invalid("expected --name value arguments");
        let count = env::var(format!("{SCENARIO}_COUNT"))
            .ok()
            .and_then(|count| count.parse::<usize>().ok())
            .ok_or_else(invalid_pair)?;
        let mut values = BTreeMap::new();
        for index in 0..count {
            let name = env::var(format!("{SCENARIO}_NAME_{index}"))
                .ok()
                .filter(|name| name.starts_with("--"))
                .ok_or_else(invalid_pair)?;
            let value =
                env::var_os(format!("{SCENARIO}_VALUE_{index}")).ok_or_else(invalid_pair)?;
            values.insert(name.into(), value);
        }
        let required = |name: &str| {
            values
                .get(OsStr::new(name))
                .ok_or_else(|| invalid(format!("missing {name}")))
        };
        let report = PathBuf::from(required("--report")?);
        let parent = report
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or_else(|| invalid("marker requires a parent"))?;
        fs::create_dir_all(parent)?;
        let content = PathBuf::from(required("--content")?);
        let data = PathBuf::from(required("--data")?);
        for (name, path) in [("content", &content), ("data", &data)] {
            if !path.is_dir() {
                return Err(invalid(format!(
                    "{name} fixture is not a directory: {}",
                    path.display()
                )));
            }
        }
        let port = required("--port")?
            .to_str()
            .and_then(compat::to_int_or_null)
            .ok_or_else(|| invalid("invalid --port"))?;
        let arguments = Self {
            content,
            data,
            report,
            port,
            cancellable_body,
            values,
        };
        if arguments.is("--mode", "natural") && arguments.path("--trigger").is_none() {
            return Err(invalid("natural mode requires --trigger"));
        }
        Ok(arguments)
    }

    fn path(&self, name: &str) -> Option<&Path> {
        self.values.get(OsStr::new(name)).map(Path::new)
    }

    fn required_path(&self, name: &str) -> io::Result<&Path> {
        self.path(name)
            .ok_or_else(|| invalid(format!("missing {name}")))
    }

    fn is(&self, name: &str, value: &str) -> bool {
        self.values
            .get(OsStr::new(name))
            .is_some_and(|actual| actual == value)
    }
}

#[derive(Debug)]
struct HookChild {
    args: Arguments,
    latch: OnceLock<Arc<StopLatch>>,
    admission: OnceLock<Arc<HttpAdmission>>,
    sink: OnceLock<FailureSink>,
    early_close_failures: Mutex<Vec<LifecycleFailure>>,
    watcher_failure: Mutex<Option<io::Error>>,
    facts_captured: AtomicBool,
    next_body: AtomicBool,
    body_observed: AtomicBool,
    body_save_completed: AtomicBool,
    stop_helpers: AtomicBool,
    workers: FixtureWorkers,
    admission_helper: Mutex<Option<JoinHandle<io::Result<()>>>>,
    helper_failures: Mutex<Vec<HttpFailure>>,
}

impl HookChild {
    fn new(args: Arguments) -> Self {
        Self {
            args,
            latch: OnceLock::new(),
            admission: OnceLock::new(),
            sink: OnceLock::new(),
            early_close_failures: Mutex::default(),
            watcher_failure: Mutex::default(),
            facts_captured: AtomicBool::new(false),
            next_body: AtomicBool::new(false),
            body_observed: AtomicBool::new(false),
            body_save_completed: AtomicBool::new(false),
            stop_helpers: AtomicBool::new(false),
            workers: FixtureWorkers::default(),
            admission_helper: Mutex::default(),
            helper_failures: Mutex::default(),
        }
    }

    fn control(self: &Arc<Self>) -> io::Result<ServerRunControl> {
        let database = Arc::new(OnceLock::<Arc<AppDb>>::new());
        let production = ServerRunControl::default();
        let create_http = production.create_http_server;
        let mut control = ServerRunControl {
            arm: Some(Box::new({
                let fixture = Arc::clone(self);
                move |latch| {
                    let _ = fixture.latch.set(Arc::clone(&latch));
                    if let Err(error) = fixture.marker("--hook", "armed=true\n", false) {
                        lock(&fixture.helper_failures).push(HttpFailure::Error(error.into()));
                        let _ = latch.request(StopCause::EngineFailed(
                            "could not publish the armed marker".into(),
                        ));
                    }
                }
            })),
            on_ready: Some(Box::new({
                let fixture = Arc::clone(self);
                move |server, _| {
                    if let Some(marker) = fixture.args.path("--bound-port") {
                        publish_bound_port_on_ready(server, marker)?;
                    }
                    Ok(())
                }
            })),
            on_app_database_acquired: Some(Box::new({
                let database = Arc::clone(&database);
                move |opened| {
                    let _ = database.set(Arc::clone(opened));
                }
            })),
            build_route_parts: Box::new({
                let fixture = Arc::clone(self);
                move |build| {
                    let parts = build()?;
                    if fixture.args.path("--save-release").is_some()
                        || fixture.args.cancellable_body
                    {
                        Ok(parts.with_mutating(|delegate| {
                            Arc::new(ObservedSave {
                                delegate,
                                fixture: Arc::clone(&fixture),
                            })
                        }))
                    } else {
                        Ok(parts)
                    }
                }
            }),
            on_watcher_acquired: Box::new({
                let fixture = Arc::clone(self);
                move |root, _| {
                    let mut failure = lock(&fixture.watcher_failure);
                    if failure.is_none() {
                        *failure = fixture
                            .marker("--watcher-observation", &format!("root={root}\n"), true)
                            .err();
                    }
                }
            }),
            create_http_server: Box::new({
                let fixture = Arc::clone(self);
                move |config, state, frontend, sink, latch, http| {
                    // The watcher observer is infallible. Deliver its marker error before starting HTTP.
                    if let Some(error) = lock(&fixture.watcher_failure).take() {
                        return Err(error.into());
                    }
                    let _ = fixture.sink.set(sink.clone());
                    if let Some(token_path) = fixture.args.path("--token") {
                        let database = database
                            .get()
                            .ok_or_else(|| io::Error::other("app database was not acquired"))?;
                        // Seed the same repository the serving extractor reads, before any request can race minting.
                        let tokens = security_module(Arc::new(SqlDelightApiTokenRepository::new(
                            Arc::clone(database),
                        )));
                        let token = tokens.api_token_service.mint(
                            "checkpoint05",
                            AgentMode::Commit,
                            None,
                        )?;
                        write_marker(token_path, &token.plaintext, false)?;
                    }
                    create_http(config, state, frontend, sink, latch, http)
                }
            }),
            initial_rebuild: Box::new({
                let fixture = Arc::clone(self);
                move |builder| {
                    if let Some(home) = fixture.args.path("--boot-git") {
                        // The production executor owns the fake Git process while boot is still unarmed.
                        let git = GitExecutor::new(&fixture.args.content, home).version_probe();
                        return Err(io::Error::other(format!(
                            "boot Git returned before SIGTERM: {git:?}"
                        ))
                        .into());
                    }
                    let started = Instant::now();
                    let snapshot = builder.rebuild()?;
                    fixture.marker(
                        "--initial-rebuild",
                        &format!(
                            "duration_ms={}\npage_count={}\n",
                            started.elapsed().as_millis(),
                            snapshot.pages().len()
                        ),
                        false,
                    )?;
                    Ok(())
                }
            }),
            on_http_acquired: Box::new({
                let fixture = Arc::clone(self);
                move |server| fixture.http_acquired(server)
            }),
            close_http: Box::new({
                let fixture = Arc::clone(self);
                move |server| fixture.close_http(server)
            }),
            close_driver: Box::new({
                let fixture = Arc::clone(self);
                move |driver| {
                    fixture.close_receipt("app", Phase::AppDatabase, || driver.close());
                    Ok(())
                }
            }),
            close_search: Box::new({
                let fixture = Arc::clone(self);
                move |search| {
                    fixture.close_receipt("search", Phase::SearchDatabase, || search.close());
                    Ok(())
                }
            }),
            ..production
        };
        if self.args.is("--mode", "natural") {
            let fixture = Arc::clone(self);
            // The control retains this runtime while the server owner drains the held request.
            let runtime = http_runtime()?;
            control.start_server = Box::new(move |server, _| {
                let latch = fixture
                    .latch
                    .get()
                    .ok_or_else(|| io::Error::other("server was not armed"))?;
                server.start(
                    runtime.handle(),
                    (Ipv4Addr::LOCALHOST, u16::try_from(fixture.args.port)?).into(),
                    PlainbaseConfig::DEFAULT_HOST,
                    server.configured_engine_failure_owner(),
                )?;
                publish_bound_port_on_ready(server, fixture.args.required_path("--bound-port")?)?;
                if !wait_for_file(fixture.args.required_path("--trigger")?, || {
                    latch.is_requested()
                })? {
                    return Err(io::Error::other("stop requested before natural return").into());
                }
                Ok(())
            });
        }
        if self.args.path("--arm-admission").is_some() {
            let fixture = Arc::clone(self);
            control.body_entry_observer = Some(Arc::new(move || fixture.observe_body()));
        }
        Ok(control)
    }

    fn marker(&self, name: &str, text: &str, append: bool) -> io::Result<()> {
        self.args
            .path(name)
            .map_or(Ok(()), |path| write_marker(path, text, append))
    }

    fn http_acquired(self: &Arc<Self>, server: &HttpServer) {
        let _ = self.admission.set(Arc::clone(server.admission()));
        if let Some(arm) = self.args.path("--arm-admission") {
            let arm = arm.to_owned();
            let fixture = Arc::clone(self);
            match self.workers.start("plainbase-checkpoint05-arm", move || {
                if wait_for_file(&arm, || fixture.stop_helpers.load(Ordering::Acquire))? {
                    fixture.next_body.store(true, Ordering::Release);
                    write_marker(
                        fixture.args.required_path("--admission-armed")?,
                        "armed=true\n",
                        false,
                    )?;
                }
                Ok(())
            }) {
                Ok(helper) => *lock(&self.admission_helper) = Some(helper),
                Err(error) => self.retain_helper(Err(error)),
            }
        }
    }

    fn observe_body(&self) {
        if !self.next_body.swap(false, Ordering::AcqRel) {
            return;
        }
        self.body_observed.store(true, Ordering::Release);
        self.retain_helper((|| {
            let count = self.admitted_count()?;
            write_marker(
                self.args.required_path("--admission-observation")?,
                &format!("admitted_count={count}\n"),
                false,
            )?;
            self.marker("--receive-observation", "entered=true\n", false)
        })());
    }

    fn admitted_count(&self) -> io::Result<usize> {
        self.admission
            .get()
            .map(|admission| admission.admitted_count())
            .ok_or_else(|| io::Error::other("HTTP admission was not acquired"))
    }

    fn retain_helper(&self, result: io::Result<()>) {
        if let Err(error) = result {
            lock(&self.helper_failures).push(HttpFailure::Error(error.into()));
        }
    }

    fn close_http(&self, server: &HttpServer) -> HttpStopOutcome {
        let entered = self.marker("--shutdown-entered", "entered=true\n", false);
        let mut outcome = server.stop_retaining(&mut || {});
        if let Err(error) = entered {
            outcome
                .stop_failures
                .insert(0, HttpFailure::Error(error.into()));
        }
        if self.body_observed.load(Ordering::Acquire) && server.admission().admitted_count() == 0 {
            let completion = if !self.args.cancellable_body {
                "completed=true\n"
            } else if self.body_save_completed.load(Ordering::Acquire)
                && !server.admission().is_forced()
            {
                // For the incomplete body, check that the save returned within the connection's grace.
                "completed=true\ncause=none\ncause_message=none\n"
            } else {
                "completed=true\ncause=normal completion not observed\n"
            };
            self.retain_helper(self.marker("--call-completed", completion, false));
        }
        outcome.stop_failures.extend(self.drain_helpers());
        outcome
    }

    fn drain_helpers(&self) -> Vec<HttpFailure> {
        // The run owner calls both the HTTP closer and finalization. Only the first call owns the joins.
        if self.stop_helpers.swap(true, Ordering::AcqRel) {
            return Vec::new();
        }
        let helper = lock(&self.admission_helper).take();
        let total = usize::from(helper.is_some());
        let mut survivors = 0;
        let mut failures = Vec::new();
        if let Some(helper) = helper {
            let deadline = Instant::now() + HELPER_DRAIN;
            while !helper.is_finished() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                thread::sleep(POLL.min(remaining));
            }
            if helper.is_finished() {
                match helper.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => failures.push(HttpFailure::Error(error.into())),
                    Err(payload) => failures.push(HttpFailure::Panic(payload)),
                }
            } else {
                survivors += 1;
                let name = helper.thread().name().unwrap_or("unnamed fixture helper");
                failures.push(HttpFailure::Error(
                    io::Error::other(format!(
                        "checkpoint05 fixture helper survived shutdown: {name}"
                    ))
                    .into(),
                ));
            }
        }
        failures.extend(std::mem::take(&mut *lock(&self.helper_failures)));
        let completed = survivors == 0;
        if let Err(error) = self.marker(
            "--helper-completed",
            &format!("completed={completed}\nhelpers={total}\nsurvivors={survivors}\n"),
            false,
        ) {
            failures.push(HttpFailure::Error(error.into()));
        }
        let message = failures.first().map_or_else(
            || "none".to_owned(),
            |failure| match failure {
                HttpFailure::Error(error) => compat::error_chain(error.as_ref()),
                HttpFailure::Panic(_) => failure.message(),
            },
        );
        if let Err(error) = self.marker("--helper-failure", &format!("failure={message}\n"), false)
        {
            failures.push(HttpFailure::Error(error.into()));
        }
        failures
    }

    fn observe_git_write_at_close(&self) -> io::Result<()> {
        let Some(path) = self.args.path("--git-close-facts") else {
            return Ok(());
        };
        let Some(admission) = self.admission.get() else {
            return Ok(());
        };
        let count = admission.admitted_count();
        let (key, value) = if self.args.is("--git-write", "save") {
            (
                "dirty_stage",
                dirty_stage(&self.args.data).map_err(io::Error::other)?,
            )
        } else {
            (
                "published_id",
                published_discussion(&self.args.data).map_err(io::Error::other)?,
            )
        };
        write_marker(
            path,
            &format!(
                "admitted_count={count}\n{key}={}\n",
                value.as_deref().unwrap_or("none")
            ),
            false,
        )
    }

    fn close_receipt(
        &self,
        kind: &str,
        phase: Phase,
        close: impl FnOnce() -> Result<(), StoreError>,
    ) {
        let git_write = if phase == Phase::AppDatabase {
            self.observe_git_write_at_close()
        } else {
            Ok(())
        };
        // Sample before writing any receipt. The admitted save still owns its ticket after a connection goes away.
        let count = self
            .args
            .path("--close-facts")
            .filter(|_| !self.facts_captured.swap(true, Ordering::AcqRel))
            .map(|_| self.admitted_count());
        let event = |text: &str| write_marker(&self.args.report, text, true);
        let mut failures = Vec::new();
        retain(&mut failures, git_write);
        retain(&mut failures, event(&format!("close-entry={kind}\n")));
        let lock_observation = data_lock_held(&self.args.data);
        let observation = match lock_observation {
            Ok(held) => {
                if let Some(count) = count {
                    retain(&mut failures, self.close_facts(count));
                }
                format!("lockHeld={held}")
            }
            Err(error) => {
                let observation = format!("observation_failure={error}");
                retain(&mut failures, Err::<(), _>(error));
                observation
            }
        };
        retain(
            &mut failures,
            event(&format!("close-entry={kind} {observation}\n")),
        );
        match panic::catch_unwind(AssertUnwindSafe(close)) {
            Ok(result) => retain(&mut failures, result),
            Err(payload) => failures.push(LifecycleFailure::Panic(payload)),
        }
        retain(
            &mut failures,
            event(&format!("close={kind} {observation}\n")),
        );
        if let Some(sink) = self.sink.get() {
            let mut failures = failures.into_iter();
            if let Some(primary) = failures.next() {
                sink.record_close_failure(phase, primary);
                for secondary in failures {
                    sink.record_failure(CleanupDomain::Resource, secondary);
                }
            }
        } else {
            lock(&self.early_close_failures).extend(failures);
        }
    }

    fn close_facts(&self, count: io::Result<usize>) -> io::Result<()> {
        let path = self.args.required_path("--close-facts")?;
        let result = (|| {
            if !self.body_observed.load(Ordering::Acquire) {
                return Err(io::Error::other(
                    "held PUT admission was not observed before dependent close",
                ));
            }
            let count = count?;
            let durable = if let Some(expected) = self.args.path("--expected") {
                fs::read(self.args.required_path("--page")?)? == fs::read(expected)?
            } else {
                false
            };
            write_marker(
                path,
                &format!("admitted_count={count}\ndurable_bytes_before_close={durable}\n"),
                false,
            )?;
            Ok(())
        })();
        if let Err(error) = &result {
            let _ = write_marker(path, &format!("observation_failure={error}\n"), false);
        }
        result
    }
}

pub fn dirty_stage(data: &Path) -> rusqlite::Result<Option<String>> {
    read_durable_row(
        &data.join("plainbase.db"),
        "SELECT stage FROM dirty_page WHERE root = 'docs' AND path = 'docs/held.md'",
    )
}

pub fn published_discussion(data: &Path) -> rusqlite::Result<Option<String>> {
    read_durable_row(
        &data.join("discussions.db"),
        "SELECT id FROM discussion WHERE root = 'docs' AND page_path = 'docs/held.md' AND state = 'ok'",
    )
}

fn read_durable_row(path: &Path, query: &str) -> rusqlite::Result<Option<String>> {
    let database = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let value = database.query_row(query, [], |row| row.get(0)).optional();
    let close = database.close().map_err(|(_, error)| error);
    value.and_then(|value| close.map(|()| value))
}

struct ObservedSave {
    delegate: Arc<dyn MutatingFacade>,
    fixture: Arc<HookChild>,
}

impl MutatingFacade for ObservedSave {
    fn shares_write_pipeline_for_tests(&self, pipeline: &WritePipeline) -> bool {
        self.delegate.shares_write_pipeline_for_tests(pipeline)
    }

    fn save(
        &self,
        principal: &Principal,
        request: SaveRequest,
    ) -> Result<SaveResult, ServiceError> {
        let args = &self.fixture.args;
        let fixture_error = |error| ServiceError::Internal(Box::new(error));
        let mark_return = |text| write_marker(args.required_path("--save-returned")?, text, false);
        if let Some(release) = args.path("--save-release") {
            (|| {
                write_marker(
                    args.required_path("--save-entered")?,
                    "entered=true\n",
                    false,
                )?;
                wait_for_file(release, || false)
            })()
            .map_err(fixture_error)?;
            let saved =
                panic::catch_unwind(AssertUnwindSafe(|| self.delegate.save(principal, request)));
            // Publish the return even when the delegate fails, while the admission ticket still belongs to this hop.
            mark_return("returned=true\n").map_err(fixture_error)?;
            match saved {
                Ok(result) => result,
                Err(payload) => panic::resume_unwind(payload),
            }
        } else {
            let result = self.delegate.save(principal, request)?;
            mark_return("handler_completed=true\n").map_err(fixture_error)?;
            self.fixture
                .body_save_completed
                .store(true, Ordering::Release);
            Ok(result)
        }
    }

    fn create(
        &self,
        principal: &Principal,
        intent: CreateIntent,
        origin: WriteOrigin,
    ) -> Result<CreateOutcome, ServiceError> {
        self.delegate.create(principal, intent, origin)
    }

    fn write_asset(
        &self,
        principal: &Principal,
        page_id: PageId,
        filename: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        expected_root: Option<&RootName>,
    ) -> Result<AssetWriteOutcome, ServiceError> {
        self.delegate
            .write_asset(principal, page_id, filename, bytes, hasher, expected_root)
    }

    fn rescan(&self, principal: &Principal) -> Result<Arc<PageIndex>, ServiceError> {
        self.delegate.rescan(principal)
    }

    fn reindex(&self, principal: &Principal) -> Result<ReindexResult, ServiceError> {
        self.delegate.reindex(principal)
    }
}

fn wait_for_file(path: &Path, cancelled: impl Fn() -> bool) -> io::Result<bool> {
    let deadline = Instant::now() + FIXTURE_WAIT;
    loop {
        if cancelled() {
            return Ok(false);
        }
        if path.exists() {
            return Ok(true);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("timed out waiting for {}", path.display()),
            ));
        }
        // The fixture releases the wait through a marker or a deadline.
        thread::sleep(POLL.min(remaining));
    }
}

fn data_lock_held(path: &Path) -> io::Result<bool> {
    if let Some(lock) = DataDirLock::try_acquire(path, Marker::DataDir)? {
        lock.release()?;
        Ok(false)
    } else {
        Ok(true)
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn retain(
    failures: &mut Vec<LifecycleFailure>,
    result: Result<(), impl Into<CommandFixtureError>>,
) {
    if let Err(error) = result {
        failures.push(LifecycleFailure::error(error));
    }
}

fn lifecycle_failure(failure: HttpFailure) -> LifecycleFailure {
    match failure {
        HttpFailure::Error(error) => LifecycleFailure::error(error),
        HttpFailure::Panic(payload) => LifecycleFailure::Panic(payload),
    }
}

fn record(
    outcome: &mut plainbase_cli::RunOutcome,
    domain: CleanupDomain,
    failure: LifecycleFailure,
) {
    match &failure {
        LifecycleFailure::Error(error) => outcome.report.record(domain, Arc::clone(error)),
        LifecycleFailure::Panic(_) => outcome.report.record(domain, failure.render()),
    }
    if !outcome.boot_refused && outcome.primary.is_none() {
        outcome.primary = Some((RunFailureSource::Cleanup, failure));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
