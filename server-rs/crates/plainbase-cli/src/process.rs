//! Process bootstrap: logging, signal intake, the server run and the exit report.

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use plainbase_config::PlainbaseConfig;
use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_lifecycle::{LifecycleFailure, SignalIntake, TerminationSignal};
use tracing::{Event, Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{
    Layer, Registry,
    filter::Targets,
    fmt::{FmtContext, FormatEvent, FormatFields, format::Writer},
    layer::SubscriberExt,
    registry::LookupSpan,
    util::{SubscriberInitExt, TryInitError},
};

use crate::cli::CommandOutput;
use crate::lifecycle::ServerRunControl;
use crate::runtime::ServerOpeners;
use crate::{RunOutcome, exit_code, run_server};

#[derive(Debug)]
pub enum BootstrapError {
    Logging(TryInitError),
    Signals(io::Error),
}

impl fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Logging(error) => write!(f, "cannot initialize logging: {error}"),
            Self::Signals(error) => write!(f, "cannot install signal handlers: {error}"),
        }
    }
}

impl Error for BootstrapError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Logging(error) => Some(error),
            Self::Signals(error) => Some(error),
        }
    }
}

static UNARMED_EXIT: AtomicBool = AtomicBool::new(false);

/// Parks the calling thread for good once an unarmed termination signal is exiting the process.
pub(crate) fn park_if_exiting() {
    while UNARMED_EXIT.load(Ordering::SeqCst) {
        std::thread::park();
    }
}

/// Sets up process diagnostics and the boot-mode signal intake before any command touches state.
pub fn bootstrap() -> Result<SignalIntake, BootstrapError> {
    install_logging().map_err(BootstrapError::Logging)?;
    let mut signals = Vec::new();
    for signal in TerminationSignal::ALL {
        if !plainbase_sys::signal_is_ignored(signal.number()).map_err(BootstrapError::Signals)? {
            signals.push(signal);
        }
    }
    let intake = SignalIntake::start(&signals, |signo| {
        // Killing Git wakes the boot thread, which must not start teardown before this exit.
        UNARMED_EXIT.store(true, Ordering::SeqCst);
        plainbase_git::kill_live_groups();
        // Logging writes synchronously to stderr. Finish any pending output before the immediate exit.
        let _ = io::stderr().flush();
        signal_hook::low_level::exit(128 + signo);
    })
    .map_err(BootstrapError::Signals)?;
    std::panic::set_hook(Box::new(|panic| {
        tracing::error!(error = %panic, backtrace = %Backtrace::force_capture(), "panic");
    }));
    Ok(intake)
}

/// Runs the configured server, drains the process signal intake and returns the complete outcome.
pub fn run_server_process(
    config: &PlainbaseConfig,
    output: &dyn CommandOutput,
    intake: SignalIntake,
    mut control: ServerRunControl,
) -> RunOutcome {
    let intake = Arc::new(intake);
    let arming = Arc::downgrade(&intake);
    let observer = control.arm.take();
    control.arm = Some(Box::new(move |latch| {
        if let Some(intake) = arming.upgrade() {
            intake.arm(Arc::clone(&latch));
        }
        if let Some(observer) = &observer {
            observer(latch);
        }
    }));

    let mut outcome = run_server(config, output, &ServerOpeners::default(), control);
    // The arm callback borrows the intake only during its synchronous arm call.
    outcome.armed_signal = Arc::into_inner(intake).and_then(SignalIntake::close);
    outcome
}

/// Writes the cleanup report to stderr and exits with the mapped process status.
pub fn report_and_exit(outcome: RunOutcome) -> ! {
    std::process::exit(report_exit_code(outcome, io::stderr()));
}

fn report_exit_code(outcome: RunOutcome, output: impl Write) -> i32 {
    // Keep the drained signal's status even if the primary panic resumes at this boundary.
    let status = exit_code(&outcome);
    let reported = catch_unwind(AssertUnwindSafe(move || {
        let _ = outcome.report.write_to(output);
        if let Some((_, LifecycleFailure::Panic(payload))) = outcome.primary {
            resume_unwind(payload);
        }
    }));
    reported.map_or_else(|_| status.max(1), |()| status)
}

fn install_logging() -> Result<(), TryInitError> {
    let level = std::env::var_os("PLAINBASE_LOG_LEVEL");
    let targets = Targets::new()
        .with_default(root_level(
            level
                .as_deref()
                .map(|value| value.to_str().unwrap_or_default()),
        ))
        .with_target("rmcp", LevelFilter::WARN);
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_ansi(false);
    if std::env::var_os("PLAINBASE_LOG_FORMAT").is_some_and(|value| value == "json") {
        Registry::default()
            .with(layer.json().with_filter(targets))
            .try_init()
    } else {
        Registry::default()
            .with(layer.event_format(PlainLog).with_filter(targets))
            .try_init()
    }
}

fn root_level(raw: Option<&str>) -> LevelFilter {
    let Some(raw) = raw else {
        return LevelFilter::INFO;
    };
    // Trim every char up to and including ASCII space (U+0000 to U+0020), not Unicode whitespace. Dotted
    // and dotless I (U+0130, U+0131) also match the I in INFO.
    let name: String = raw
        .trim_matches(|ch| ch <= ' ')
        .chars()
        .map(|ch| match ch {
            'İ' | 'ı' => 'I',
            other => other.to_ascii_uppercase(),
        })
        .collect();
    match name.as_str() {
        "OFF" => LevelFilter::OFF,
        "ERROR" => LevelFilter::ERROR,
        "WARN" => LevelFilter::WARN,
        "INFO" => LevelFilter::INFO,
        "TRACE" | "ALL" => LevelFilter::TRACE,
        _ => LevelFilter::DEBUG,
    }
}

#[derive(Debug)]
struct PlainLog;

impl<S, N> FormatEvent<S, N> for PlainLog
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let now = SystemClock.now();
        let (hour, minute, second) = plainbase_sys::local_hms(now.unix_timestamp())
            .unwrap_or_else(|| (now.hour().into(), now.minute().into(), now.second().into()));
        let millis = now.millisecond();
        let meta = event.metadata();
        write!(
            writer,
            "{hour:02}:{minute:02}:{second:02}.{millis:03} {:<5} {} - ",
            meta.level().as_str(),
            meta.target()
        )?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

#[cfg(test)]
mod rust_only {
    use std::sync::OnceLock;

    use plainbase_config::AuthMode;
    use plainbase_lifecycle::{StopCause, TerminationSignal};

    use super::*;
    use crate::RunFailureSource;
    use crate::cli::system_command_output;

    type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

    fn serve_fixture() -> io::Result<(tempfile::TempDir, PlainbaseConfig)> {
        let fixture = tempfile::tempdir()?;
        // An absent root can serve without starting a platform file watcher.
        let mut config = PlainbaseConfig::new(
            fixture.path().join("docs"),
            fixture.path().join("data"),
            "127.0.0.1".into(),
            0,
        );
        config.auth.mode = AuthMode::Off;
        config.git.enabled = Some(false);
        Ok((fixture, config))
    }

    #[test]
    fn a_stop_between_arming_and_start_leaves_http_unbound() -> TestResult {
        let (_fixture, config) = serve_fixture()?;
        let output = system_command_output("plain")?;
        let intake = SignalIntake::with_test_source(|_| {}, || None)?;
        let bound_at_close = Arc::new(OnceLock::new());
        let bound = Arc::clone(&bound_at_close);
        let control = ServerRunControl {
            arm: Some(Box::new(|latch| {
                assert!(latch.request(StopCause::Signal(TerminationSignal::Terminate.number())));
            })),
            start_server: Box::new(|_, _| Err("start called after the stop request".into())),
            close_http: Box::new(move |server| {
                bound.set(server.bound_address()).unwrap();
                server.stop_retaining(&mut || {})
            }),
            ..ServerRunControl::default()
        };

        let outcome = run_server_process(&config, &output, intake, control);

        assert_eq!(bound_at_close.get(), Some(&None));
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        Ok(())
    }

    fn run_panicking_serve(signal: Option<i32>) -> TestResult {
        const SENTINEL: &str = "serve start panic";
        let (_fixture, config) = serve_fixture()?;
        let output = system_command_output("plain")?;
        let intake = SignalIntake::with_test_source(|_| {}, move || signal)?;
        let control = ServerRunControl {
            start_server: Box::new(|_, _| std::panic::panic_any(SENTINEL)),
            ..ServerRunControl::default()
        };

        let outcome = run_server_process(&config, &output, intake, control);

        let Some((RunFailureSource::Boot, LifecycleFailure::Panic(payload))) = &outcome.primary
        else {
            panic!("expected the original serve panic, got {outcome:?}");
        };
        assert_eq!(payload.downcast_ref::<&str>(), Some(&SENTINEL));
        assert_eq!(outcome.armed_signal, signal);
        let mut report = Vec::new();
        assert_eq!(
            report_exit_code(outcome, &mut report),
            if signal.is_some() { 143 } else { 1 }
        );
        assert_eq!(report, b"Construction: serve start panic\n");
        Ok(())
    }

    #[test]
    fn armed_sigterm_during_a_primary_panic_exits_143() -> TestResult {
        run_panicking_serve(Some(TerminationSignal::Terminate.number()))
    }

    #[test]
    fn a_primary_panic_with_no_signal_exits_one() -> TestResult {
        run_panicking_serve(None)
    }
}
