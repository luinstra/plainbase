//! Port of `server/src/main/kotlin/com/plainbase/ProcessLogging.kt`.

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;
use std::io::{self, Write};

use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_lifecycle::{SignalIntake, TerminationSignal};
use tracing::{Event, Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{
    Layer, Registry,
    filter::Targets,
    fmt::{FmtContext, FormatEvent, FormatFields, format::Writer},
    layer::SubscriberExt,
    registry::LookupSpan,
    util::{SubscriberInitExt, TryInitError},
};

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
    // Java's trim removes only characters through ASCII space. Its case-insensitive comparison
    // treats both non-ASCII forms of I as equal to the I in INFO.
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
