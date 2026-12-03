//! Port of `server/src/main/kotlin/com/plainbase/frameworks/lifecycle/ServerResourceOwner.kt`.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use plainbase_domain::compat::error_chain;

use crate::{CleanupWarningState, CompletionWait, Forecast};

type BoxError = Box<dyn Error + Send + Sync>;
type SharedError = Arc<dyn Error + Send + Sync>;
type PanicPayload = Box<dyn Any + Send>;
type Step = Box<dyn FnOnce() -> Result<(), BoxError> + Send>;
type Failures = Vec<(CleanupDomain, SharedError, Option<PanicPayload>)>;
type ForecastMillis = Box<dyn FnOnce() -> i64 + Send>;

/// Ownership slots for the server's acquired resources. Declaration order is the teardown order.
///
/// The HTTP server drains first, so no in-flight save is severed mid-write. Watchers stop the
/// object-mode poll thread before the transport it uses. The scheduler drains before the DR flush, so
/// an in-flight rebuild's commits still make the final bundle, and before the discussion database,
/// which its re-parse and pre-compute work still writes. The transport closes after the ship that
/// needs it. The HTTP runtime outlives every step that runs on it and stops before any database
/// closes. The DATA_DIR lock releases last, once nothing is writing under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Phase {
    Http,
    Watchers,
    Scheduler,
    Maintenance,
    DisasterRecovery,
    ObjectTransport,
    /// The async runtime the HTTP edge (MCP included) runs on; object storage keeps its own.
    Runtime,
    DiscussionDatabase,
    SearchDatabase,
    AppDatabase,
    DataDirLock,
}

impl Phase {
    /// Every phase, in teardown order.
    pub const ALL: [Self; 11] = [
        Self::Http,
        Self::Watchers,
        Self::Scheduler,
        Self::Maintenance,
        Self::DisasterRecovery,
        Self::ObjectTransport,
        Self::Runtime,
        Self::DiscussionDatabase,
        Self::SearchDatabase,
        Self::AppDatabase,
        Self::DataDirLock,
    ];

    /// The fixed name the shutdown log and its warnings give this phase, whatever was acquired.
    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "http server",
            Self::Watchers => "watchers",
            Self::Scheduler => "rebuild scheduler",
            Self::Maintenance => "git maintenance",
            Self::DisasterRecovery => "git bundle DR",
            Self::ObjectTransport => "object store transport",
            Self::Runtime => "http runtime",
            Self::DiscussionDatabase => "discussion database",
            Self::SearchDatabase => "search database",
            Self::AppDatabase => "app database",
            Self::DataDirLock => "DATA_DIR lock",
        }
    }
}

/// Where a cleanup failure arose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupDomain {
    Admission,
    Construction,
    Drain,
    Resource,
    Finalization,
}

#[derive(Debug)]
struct ReportedRefusal;

impl fmt::Display for ReportedRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("serve refused")
    }
}

impl Error for ReportedRefusal {}

/// The original failure delivered to the lifecycle caller after teardown.
#[derive(Debug)]
pub enum LifecycleFailure {
    Error(SharedError),
    Panic(PanicPayload),
}

impl LifecycleFailure {
    pub fn error(error: impl Into<BoxError>) -> Self {
        Self::Error(Arc::from(error.into()))
    }

    fn diagnostic_error(&self) -> SharedError {
        match self {
            Self::Error(error) => Arc::clone(error),
            Self::Panic(payload) => Arc::new(Panicked(panic_text(payload.as_ref()))),
        }
    }

    /// Renders the diagnostic even when the original error has a broken formatter.
    pub fn render(&self) -> String {
        render_error(self.diagnostic_error().as_ref())
    }
}

fn render_error(error: &dyn Error) -> String {
    catch_unwind(AssertUnwindSafe(|| error_chain(error)))
        .unwrap_or_else(|_| "failure could not be rendered".to_owned())
}

/// A shared, ordered failure list. Closers and controllers that cannot borrow the owner record
/// through a clone, also after the walk has returned; the walk's report reads the same list.
#[derive(Debug, Clone, Default)]
pub struct FailureSink(Arc<Mutex<Failures>>);

impl FailureSink {
    pub fn record(&self, domain: CleanupDomain, error: impl Into<BoxError>) {
        self.record_failure(domain, LifecycleFailure::error(error));
    }

    /// Keeps the diagnostic with its original payload, in the same occurrence order.
    pub fn record_failure(&self, domain: CleanupDomain, failure: LifecycleFailure) {
        let error = failure.diagnostic_error();
        let payload = match failure {
            LifecycleFailure::Error(_) => None,
            LifecycleFailure::Panic(payload) => Some(payload),
        };
        self.lock().push((domain, error, payload));
    }

    /// Records a closer's primary failure and emits its phase warning.
    pub fn record_close_failure(&self, phase: Phase, failure: LifecycleFailure) {
        record_and_log(self, CleanupDomain::Resource, failure, |chain| {
            tracing::warn!("closing {} failed: {chain}", phase.label());
        });
    }

    fn lock(&self) -> MutexGuard<'_, Failures> {
        // A recorder that panicked must not hide the failures already recorded.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The failures of one teardown, in occurrence order. It stays open: a holder of the owner's
/// [`FailureSink`] can still add failures after the walk returns.
#[derive(Debug)]
pub struct CleanupReport {
    failures: FailureSink,
}

impl CleanupReport {
    pub fn record(&self, domain: CleanupDomain, error: impl Into<BoxError>) {
        self.failures.record(domain, error);
    }

    #[must_use]
    pub fn failed(&self, domain: CleanupDomain) -> bool {
        self.failures
            .lock()
            .iter()
            .any(|(failed, ..)| *failed == domain)
    }

    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.failures.lock().is_empty()
    }

    /// Each failure's domain and message, in occurrence order.
    pub fn failures(&self) -> Vec<(CleanupDomain, String)> {
        self.diagnostics()
            .into_iter()
            .map(|(domain, error)| (domain, error.to_string()))
            .collect()
    }

    /// Delivers the first teardown failure's original payload while leaving its diagnostic in the report.
    #[must_use]
    pub fn take_cleanup_primary(&mut self) -> Option<LifecycleFailure> {
        let mut failures = self.failures.lock();
        let (_, error, payload) = failures.iter_mut().find(|(domain, error, _)| {
            *domain != CleanupDomain::Construction && !error.is::<ReportedRefusal>()
        })?;
        if error.is::<Panicked>() {
            return payload.take().map(LifecycleFailure::Panic);
        }
        Some(LifecycleFailure::Error(Arc::clone(error)))
    }

    /// Writes each failure and its source chain. The exit status survives a closed diagnostic pipe.
    pub fn write_to(&self, mut output: impl Write) -> io::Result<()> {
        let result = (|| {
            for (domain, error) in self.diagnostics() {
                if !error.is::<ReportedRefusal>() {
                    writeln!(output, "{domain:?}: {}", render_error(error.as_ref()))?;
                }
            }
            output.flush()
        })();
        match result {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            result => result,
        }
    }

    fn diagnostics(&self) -> Vec<(CleanupDomain, SharedError)> {
        // Calling user formatters or writers under the recorder lock could deadlock another producer.
        self.failures
            .lock()
            .iter()
            .map(|(domain, error, _)| (*domain, Arc::clone(error)))
            .collect()
    }
}

/// How the owner releases one resource: `stop` signals, closes or flushes it, and the optional
/// `join` waits for the resource's own work to end. The walk runs `join` even when `stop` failed.
pub struct Closer {
    stop: Step,
    join: Option<Step>,
}

impl fmt::Debug for Closer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Closer")
            .field("joins", &self.join.is_some())
            .finish_non_exhaustive()
    }
}

impl Closer {
    pub fn new(stop: impl FnOnce() -> Result<(), BoxError> + Send + 'static) -> Self {
        Self {
            stop: Box::new(stop),
            join: None,
        }
    }

    pub fn with_join(
        mut self,
        join: impl FnOnce() -> Result<(), BoxError> + Send + 'static,
    ) -> Self {
        self.join = Some(Box::new(join));
        self
    }
}

struct OwnedEntry {
    phase: Phase,
    label: String,
    closer: Closer,
}

/// Owns the resources one server graph acquired and closes them in the fixed teardown order.
pub struct ServerResources {
    admission: Vec<Step>,
    entries: Vec<OwnedEntry>,
    failures: FailureSink,
    warnings: Arc<CleanupWarningState>,
    bounds: [i64; Phase::ALL.len()],
    maintenance_forecast: Option<(ForecastMillis, ForecastMillis)>,
}

impl fmt::Debug for ServerResources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerResources")
            .field("registered", &self.registered())
            .finish_non_exhaustive()
    }
}

impl Default for ServerResources {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerResources {
    /// A forecast for a step with no internal wait of its own (a lock release, a transport close).
    pub const FAST_STEP_BOUND_MILLIS: i64 = 5_000;

    pub fn new() -> Self {
        Self::with_warning_state(CleanupWarningState::new())
    }

    /// Uses the given warning state, for example one with its own clock or threshold.
    pub fn with_warning_state(warnings: CleanupWarningState) -> Self {
        Self {
            admission: Vec::new(),
            entries: Vec::new(),
            failures: FailureSink::default(),
            warnings: Arc::new(warnings),
            bounds: [Self::FAST_STEP_BOUND_MILLIS; Phase::ALL.len()],
            maintenance_forecast: None,
        }
    }

    /// Sets a phase's warning forecast: the sum of its collaborators' own internal timeout
    /// forecasts. It is diagnostic input only. Nothing interrupts a step, so a forecast that
    /// undersells its collaborator only makes the warning less useful, and an exceeded forecast
    /// never lets the walk return while a resource's worker is live; the supervisor owns the
    /// process deadline. Without one a phase forecasts [`Self::FAST_STEP_BOUND_MILLIS`].
    pub fn set_phase_bound(&mut self, phase: Phase, bound_millis: i64) {
        self.bounds[phase as usize] = bound_millis;
    }

    /// Registers the maintenance phase's dynamic forecast in place of its bound: `initial` is
    /// read when the warning clock starts and `on_entry` when the phase begins, where the closer
    /// also stops admitting new work. A later registration replaces an earlier one.
    pub fn forecast_maintenance(
        &mut self,
        initial: impl FnOnce() -> i64 + Send + 'static,
        on_entry: impl FnOnce() -> i64 + Send + 'static,
    ) {
        self.maintenance_forecast = Some((Box::new(initial), Box::new(on_entry)));
    }

    /// Takes ownership of an acquired resource's closer. A caller that only borrows an object does
    /// not register it, so the walk never closes it. The label names the entry in [`Self::registered`].
    pub fn own(&mut self, phase: Phase, label: impl Into<String>, closer: Closer) {
        self.entries.push(OwnedEntry {
            phase,
            label: label.into(),
            closer,
        });
    }

    /// Registers an acquired admission gate, such as the HTTP server's. Every gate closes before the
    /// first phase, in registration order, so new calls are refused before anything drains.
    pub fn on_admission_close(
        &mut self,
        close: impl FnOnce() -> Result<(), BoxError> + Send + 'static,
    ) {
        self.admission.push(Box::new(close));
    }

    /// Records a failure outside the walk, such as a boot failure or refusal.
    pub fn record(&self, domain: CleanupDomain, error: impl Into<BoxError>) {
        self.failures.record(domain, error);
    }

    /// Retains the status of an admission refusal whose complete diagnostic was already published.
    pub fn record_reported_refusal(&self) {
        self.record(CleanupDomain::Admission, ReportedRefusal);
    }

    pub fn failure_sink(&self) -> FailureSink {
        self.failures.clone()
    }

    /// Every owned entry's phase and label, in the order the walk closes them.
    pub fn registered(&self) -> Vec<(Phase, &str)> {
        let mut registered: Vec<_> = self
            .entries
            .iter()
            .map(|entry| (entry.phase, entry.label.as_str()))
            .collect();
        registered.sort_by_key(|&(phase, _)| phase);
        registered
    }

    /// The server's one teardown path. Consuming the owner runs it exactly once, on the calling
    /// thread, so nothing tears the graph down under a thread still constructing it, and it returns
    /// only once every step has finished.
    ///
    /// Admission closes first. Then each phase closes its entries in acquisition order, each entry's
    /// `stop` and then its `join`. A step that fails or panics is recorded and logged and every later
    /// step still runs: a wedged watcher must not cost the DR bundle ship or the DATA_DIR lock release
    /// behind it. `join` runs whatever `stop` did; a join after a failed stop may wait forever, which
    /// is preferred to releasing the lock under a live worker.
    ///
    /// Shutdown warnings run beside the walk: the clock starts with every phase's forecast frozen,
    /// a ticker thread names a phase that outlives its forecast, and each phase is retired as it
    /// finishes. They are diagnostics, so their failures are recorded and never skip a step.
    pub fn shutdown(self) -> CleanupReport {
        let Self {
            admission,
            mut entries,
            failures,
            warnings,
            bounds,
            maintenance_forecast,
        } = self;
        // A stable sort orders entries by phase and keeps acquisition order inside each phase.
        entries.sort_by_key(|entry| entry.phase);
        let (initial_forecast, mut entry_forecast) = maintenance_forecast.unzip();
        diagnostic(&failures, || {
            let maintenance = initial_forecast.map(|forecast| forecast());
            warnings.configure(
                Phase::ALL
                    .map(|phase| Forecast {
                        // Phases acquired by now make up the frozen aggregate forecast.
                        active: entries.iter().any(|entry| entry.phase == phase),
                        ..Forecast::new(
                            phase.label(),
                            match (phase, maintenance) {
                                (Phase::Maintenance, Some(forecast)) => forecast,
                                _ => bounds[phase as usize],
                            },
                        )
                    })
                    .into(),
            );
            // Nothing is constructed during the walk, so no construction wait is forecast.
            warnings.start(false, None);
        });
        let labels = Phase::ALL.map(Phase::label).join(", ");
        diagnostic(&failures, || tracing::info!("shutting down: {labels}"));
        let ticker = Ticker::start(&warnings, &failures)
            .map_err(|failure| failures.record(CleanupDomain::Finalization, failure))
            .ok();
        for close in admission {
            if let Err(failure) = contained(close) {
                record_and_log(&failures, CleanupDomain::Admission, failure, |chain| {
                    tracing::warn!("closing service admission failed; continuing cleanup: {chain}");
                });
            }
        }
        let mut entries = entries.into_iter().peekable();
        // Nothing in the Rust server interrupts threads, so no interrupt is captured between steps.
        for phase in Phase::ALL {
            let owned = entries.peek().is_some_and(|entry| entry.phase == phase);
            // A failed forecast costs only this phase's warning; its entries still close.
            if let Err(failure) = contained(|| {
                let forecast = entry_forecast
                    .take_if(|_| phase == Phase::Maintenance)
                    .map_or(bounds[phase as usize], |forecast| forecast());
                if owned {
                    warnings.enter_phase(phase.label(), forecast);
                }
                Ok(())
            }) {
                failures.record_failure(CleanupDomain::Drain, failure);
            }
            while let Some(OwnedEntry { closer, .. }) =
                entries.next_if(|entry| entry.phase == phase)
            {
                let Closer { stop, join } = closer;
                for step in std::iter::once(stop).chain(join) {
                    if let Err(failure) = contained(step) {
                        failures.record_close_failure(phase, failure);
                    }
                }
            }
            // Retiring logs every warning due by now, so a subscriber failure lands here too.
            diagnostic(&failures, || warnings.complete_phase(phase.label()));
        }
        if let Some(Err(failure)) = ticker.map(Ticker::stop) {
            failures.record_failure(CleanupDomain::Finalization, failure);
        }
        // The ticker has stopped, so a warning due since its last poll is logged here, before the
        // completion line, and none is lost.
        diagnostic(&failures, || warnings.poll());
        diagnostic(&failures, || warnings.complete());
        CleanupReport { failures }
    }
}

/// Polls the shutdown warnings every wait slice on its own thread, so a closer blocked in a wait
/// that cannot poll them itself (an alarm join, a domain closer) still has its phase named.
struct Ticker {
    stopped: Arc<(Mutex<bool>, Condvar)>,
    thread: JoinHandle<()>,
}

impl Ticker {
    const THREAD_NAME: &'static str = "plainbase-shutdown-warnings";

    fn start(warnings: &Arc<CleanupWarningState>, failures: &FailureSink) -> std::io::Result<Self> {
        let stopped = Arc::new((Mutex::new(false), Condvar::new()));
        let (flag, warnings, failures) =
            (Arc::clone(&stopped), Arc::clone(warnings), failures.clone());
        // The warnings log from this thread, so it reports to the caller's subscriber.
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let thread = thread::Builder::new()
            .name(Self::THREAD_NAME.to_owned())
            .spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    let (stop, changed) = &*flag;
                    CompletionWait::await_forever(
                        stop,
                        changed,
                        |stopped| *stopped,
                        // A failed poll is recorded and later polls still run.
                        || diagnostic(&failures, || warnings.poll()),
                    );
                });
            })?;
        Ok(Self { stopped, thread })
    }

    fn stop(self) -> Result<(), LifecycleFailure> {
        let (stop, changed) = &*self.stopped;
        *stop.lock().unwrap_or_else(PoisonError::into_inner) = true;
        changed.notify_all();
        self.thread.join().map_err(LifecycleFailure::Panic)
    }
}

/// A cleanup step that panicked, carrying the panic message.
#[derive(Debug)]
struct Panicked(String);

impl fmt::Display for Panicked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Panicked {}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("cleanup step panicked")
        .to_owned()
}

/// Runs one cleanup step so that a panic becomes that step's failure instead of skipping the rest.
fn contained(step: impl FnOnce() -> Result<(), BoxError>) -> Result<(), LifecycleFailure> {
    catch_unwind(AssertUnwindSafe(step))
        .map_err(LifecycleFailure::Panic)?
        .map_err(LifecycleFailure::error)
}

/// Logging is diagnostic: a failing log subscriber is recorded and never skips cleanup.
fn diagnostic(failures: &FailureSink, log: impl FnOnce()) {
    if let Err(failure) = contained(|| {
        log();
        Ok(())
    }) {
        failures.record_failure(CleanupDomain::Finalization, failure);
    }
}

/// Records a failure and logs it with its source chain. Rendering the chain and logging it are
/// diagnostic: a panicking `Display`, `source()` or log subscriber is recorded as a finalization
/// failure, after the failure it was reporting, and never skips cleanup.
fn record_and_log(
    failures: &FailureSink,
    domain: CleanupDomain,
    failure: LifecycleFailure,
    log: impl FnOnce(&str),
) {
    let error = failure.diagnostic_error();
    failures.record_failure(domain, failure);
    let logged = contained(|| {
        log(&error_chain(error.as_ref()));
        Ok(())
    });
    if let Err(log_failure) = logged {
        failures.record_failure(CleanupDomain::Finalization, log_failure);
    }
}

#[cfg(test)]
mod rust_only {
    use super::*;

    #[derive(Debug)]
    struct Diagnostic(&'static str, Option<&'static Self>);

    impl fmt::Display for Diagnostic {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.0)
        }
    }

    impl Error for Diagnostic {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            self.1.map(|cause| cause as &dyn Error)
        }
    }

    struct ClosedPipe {
        fail_on_flush: bool,
        flushed: bool,
    }

    impl Write for ClosedPipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fail_on_flush {
                Ok(bytes.len())
            } else {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed = true;
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn write_to_renders_each_full_cause_chain_and_tolerates_a_broken_pipe() -> io::Result<()> {
        let resources = ServerResources::new();
        resources.record(
            CleanupDomain::Construction,
            Diagnostic(
                "boot",
                Some(&Diagnostic("database", Some(&Diagnostic("disk", None)))),
            ),
        );
        resources.record(
            CleanupDomain::Resource,
            Diagnostic(
                "close",
                Some(&Diagnostic("watcher", Some(&Diagnostic("worker", None)))),
            ),
        );
        let report = resources.shutdown();
        let mut output = Vec::new();
        report.write_to(&mut output)?;
        assert_eq!(
            output,
            b"Construction: boot: database: disk\nResource: close: watcher: worker\n"
        );

        for fail_on_flush in [false, true] {
            let mut pipe = ClosedPipe {
                fail_on_flush,
                flushed: false,
            };
            report.write_to(&mut pipe)?;
            assert_eq!(pipe.flushed, fail_on_flush);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::service::Alarm;
    use std::cmp::Reverse;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use crate::scheduling::ExecutorAlarm;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    type Log = Arc<Mutex<Vec<String>>>;
    type Events = Arc<Mutex<Vec<(Level, String)>>>;

    fn push(log: &Log, entry: impl Into<String>) {
        // A closer may panic while another mutex is held; the recorder itself stays usable.
        log.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(entry.into());
    }

    fn entries(log: &Log) -> Vec<String> {
        log.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn recording(log: &Log, name: &'static str) -> Closer {
        let log = Arc::clone(log);
        Closer::new(move || {
            push(&log, name);
            Ok(())
        })
    }

    fn failure(domain: CleanupDomain, message: &str) -> (CleanupDomain, String) {
        (domain, message.to_owned())
    }

    type PanicsOn = Arc<dyn Fn(&str) -> bool + Send + Sync>;

    struct Capture {
        events: Events,
        panics_on: PanicsOn,
    }

    struct Message(String);

    impl Visit for Message {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl Subscriber for Capture {
        fn register_callsite(
            &self,
            _: &'static Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Thread-local subscribers must not cache another thread's interest globally.
            tracing::subscriber::Interest::sometimes()
        }

        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut message = Message(String::new());
            event.record(&mut message);
            assert!(!(self.panics_on)(&message.0), "log subscriber panicked");
            self.events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((*event.metadata().level(), message.0));
        }
    }

    fn capture_logs<T>(panics: bool, block: impl FnOnce() -> T) -> (T, Vec<(Level, String)>) {
        let events = Events::default();
        let value = capture_logs_into(&events, Arc::new(move |_| panics), block);
        (value, logged(&events))
    }

    /// Captures into `events`, which a closer can watch while the walk runs, and also the events
    /// of the threads that carry this dispatcher, such as the warning ticker.
    fn capture_logs_into<T>(events: &Events, panics_on: PanicsOn, block: impl FnOnce() -> T) -> T {
        let capture = || Capture {
            events: Arc::clone(events),
            panics_on: Arc::clone(&panics_on),
        };
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let interest_guard = tracing::Dispatch::new(capture());
        let value = tracing::subscriber::with_default(capture(), block);
        drop(interest_guard);
        value
    }

    fn logged(events: &Events) -> Vec<(Level, String)> {
        events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn warnings(events: &Events) -> Vec<String> {
        logged(events)
            .into_iter()
            .filter(|(level, _)| *level == Level::WARN)
            .map(|(_, message)| message)
            .collect()
    }

    /// Waits, boundedly, until `condition` holds; a closer calls it to stay blocked until the
    /// ticker has logged what the test expects.
    fn eventually(condition: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        true
    }

    fn never() -> PanicsOn {
        Arc::new(|_| false)
    }

    /// A warning state on the default threshold whose clock the test moves.
    fn clocked() -> (Arc<AtomicI64>, CleanupWarningState) {
        let now = Arc::new(AtomicI64::new(0));
        let clock = Arc::clone(&now);
        let state =
            CleanupWarningState::with_clock(CleanupWarningState::WARN_AFTER_MILLIS, move || {
                clock.load(Ordering::SeqCst)
            });
        (now, state)
    }

    /// Like `clocked`, but the warning ticker always reads the starting time, so a deadline the
    /// test moves past can only be seen from the walk thread.
    fn walk_clocked() -> (Arc<AtomicI64>, CleanupWarningState) {
        let now = Arc::new(AtomicI64::new(0));
        let clock = Arc::clone(&now);
        let state =
            CleanupWarningState::with_clock(CleanupWarningState::WARN_AFTER_MILLIS, move || {
                if thread::current().name() == Some(Ticker::THREAD_NAME) {
                    0
                } else {
                    clock.load(Ordering::SeqCst)
                }
            });
        (now, state)
    }

    fn info(message: impl Into<String>) -> (Level, String) {
        (Level::INFO, message.into())
    }

    fn warn(message: impl Into<String>) -> (Level, String) {
        (Level::WARN, message.into())
    }

    fn shutting_down() -> (Level, String) {
        let line = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/server_resource_owner/shutting-down.log"
        ));
        assert_eq!(line.lines().count(), 1);
        info(line.trim_end_matches('\n'))
    }

    #[test]
    fn final_close_retains_the_original_admission_failure_and_still_releases_data_dir_last() {
        let mut resources = ServerResources::new();
        let closed = Log::default();
        resources.on_admission_close(|| Err("admission close failed".into()));
        resources.own(
            Phase::AppDatabase,
            "database",
            recording(&closed, "database"),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&closed, "lock"));

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert_eq!(
            report.failures(),
            [failure(CleanupDomain::Admission, "admission close failed")]
        );
        assert_eq!(entries(&closed), ["database", "lock"]);
        assert!(
            logs.contains(&(
                Level::WARN,
                "closing service admission failed; continuing cleanup: admission close failed"
                    .to_owned()
            ))
        );
    }

    #[test]
    fn final_reporting_includes_controller_failures_retained_after_graph_convergence() {
        let resources = ServerResources::new();
        let controller = resources.failure_sink();
        let report = resources.shutdown();

        controller.record(CleanupDomain::Drain, "joined controller failure");

        assert!(report.failed(CleanupDomain::Drain));
        assert_eq!(
            report.failures(),
            [failure(CleanupDomain::Drain, "joined controller failure")]
        );
    }

    #[test]
    fn should_close_owned_resources_in_phase_order_and_leave_borrowed_objects_untouched() {
        let mut resources = ServerResources::new();
        let closed = Log::default();
        resources.own(Phase::AppDatabase, "driver", recording(&closed, "driver"));
        resources.own(
            Phase::SearchDatabase,
            "search",
            recording(&closed, "search"),
        );
        let borrowed_close_count = Arc::new(AtomicUsize::new(0));
        let borrowed_count = Arc::clone(&borrowed_close_count);
        let close_borrowed = move || borrowed_count.fetch_add(1, Ordering::SeqCst);

        let report = resources.shutdown();

        assert!(report.is_clean());
        assert_eq!(entries(&closed), ["search", "driver"]);
        assert_eq!(borrowed_close_count.load(Ordering::SeqCst), 0);
        close_borrowed();
        assert_eq!(borrowed_close_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_discussion_database_closes_after_the_scheduler_and_before_search() {
        let mut resources = ServerResources::new();
        let closed = Log::default();
        resources.own(
            Phase::Scheduler,
            "scheduler",
            recording(&closed, "scheduler"),
        );
        resources.own(
            Phase::DiscussionDatabase,
            "discussion",
            recording(&closed, "discussion"),
        );
        resources.own(
            Phase::SearchDatabase,
            "search",
            recording(&closed, "search"),
        );

        let report = resources.shutdown();

        assert!(report.is_clean());
        assert_eq!(entries(&closed), ["scheduler", "discussion", "search"]);
    }

    #[test]
    fn should_reject_self_drain_before_sealing_and_roll_back_acquired_entries_on_construction_failure()
     {
        let mut resources = ServerResources::new();
        let close_count = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&close_count);
        resources.own(
            Phase::SearchDatabase,
            "failing provider",
            Closer::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        );
        resources.record(CleanupDomain::Construction, "provider failed");
        // The acquired entry stays owned until the walk; nothing closes it at the failure.
        assert_eq!(close_count.load(Ordering::SeqCst), 0);

        let report = resources.shutdown();

        assert_eq!(close_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            report.failures(),
            [failure(CleanupDomain::Construction, "provider failed")]
        );
    }

    #[test]
    fn runs_every_step_exactly_once_in_the_callers_order() {
        let mut resources = ServerResources::new();
        let ran = Log::default();
        for (phase, name) in [
            (Phase::Watchers, "watchers"),
            (Phase::Scheduler, "scheduler"),
            (Phase::ObjectTransport, "transport"),
            (Phase::DataDirLock, "lock"),
        ] {
            resources.own(phase, name, recording(&ran, name));
        }

        let report = resources.shutdown();

        assert!(report.is_clean());
        assert_eq!(
            entries(&ran),
            ["watchers", "scheduler", "transport", "lock"]
        );
    }

    #[test]
    fn a_throwing_step_is_contained_the_steps_after_it_still_run_a_wedged_watcher_must_not_cost_us_the_dr_bundle()
     {
        let mut resources = ServerResources::new();
        let ran = Log::default();
        resources.own(
            Phase::Watchers,
            "boom",
            Closer::new(|| Err("watcher close blew up".into())),
        );
        resources.own(
            Phase::DisasterRecovery,
            "git bundle DR",
            recording(&ran, "git bundle DR"),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&ran, "lock"));

        let report = resources.shutdown();

        assert_eq!(entries(&ran), ["git bundle DR", "lock"]);
        assert_eq!(
            report.failures(),
            [failure(CleanupDomain::Resource, "watcher close blew up")]
        );
    }

    #[test]
    fn an_error_is_contained_too_containment_with_a_hole_in_it_costs_exactly_the_steps_it_was_built_to_save()
     {
        let mut resources = ServerResources::new();
        let ran = Log::default();
        resources.own(
            Phase::Watchers,
            "boom",
            Closer::new(|| panic!("a close path nobody had loaded yet")),
        );
        resources.own(
            Phase::DisasterRecovery,
            "git bundle DR",
            recording(&ran, "git bundle DR"),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&ran, "lock"));

        let report = resources.shutdown();

        assert_eq!(entries(&ran), ["git bundle DR", "lock"]);
        assert_eq!(
            report.failures(),
            [failure(
                CleanupDomain::Resource,
                "a close path nobody had loaded yet"
            )]
        );
    }

    #[test]
    fn the_walk_closes_every_phase_in_teardown_order_and_each_phases_entries_in_acquisition_order()
    {
        let rows: Vec<(Phase, &str)> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/server_resource_owner/teardown-order.tsv"
        ))
        .lines()
        .skip(1)
        .map(|line| {
            let (phase, label) = line.split_once('\t').unwrap();
            let phase = Phase::ALL
                .into_iter()
                .find(|candidate| candidate.label() == phase)
                .unwrap();
            (phase, label)
        })
        .collect();
        assert_eq!(rows.len(), 16);
        let mut phases: Vec<Phase> = rows.iter().map(|&(phase, _)| phase).collect();
        phases.dedup();
        assert_eq!(phases, Phase::ALL);

        // Acquire the phases in reverse, each phase's entries in their own order.
        let mut acquisition = rows.clone();
        acquisition.sort_by_key(|&(phase, _)| Reverse(phase));
        // A clock that never moves keeps the completion line exact.
        let mut resources = ServerResources::with_warning_state(CleanupWarningState::with_clock(
            CleanupWarningState::WARN_AFTER_MILLIS,
            || 0,
        ));
        let closed = Log::default();
        for &(phase, label) in &acquisition {
            let stopped = Arc::clone(&closed);
            let joined = Arc::clone(&closed);
            resources.own(
                phase,
                label,
                Closer::new(move || {
                    push(&stopped, format!("{label} stop"));
                    Ok(())
                })
                .with_join(move || {
                    push(&joined, format!("{label} join"));
                    Ok(())
                }),
            );
        }
        assert_eq!(resources.registered(), rows);

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert!(report.is_clean());
        let expected: Vec<String> = rows
            .iter()
            .flat_map(|(_, label)| [format!("{label} stop"), format!("{label} join")])
            .collect();
        assert_eq!(entries(&closed), expected);
        assert_eq!(logs, [shutting_down(), info("shutdown complete in 0ms")]);
    }

    #[test]
    fn a_failing_stop_and_a_panicking_stop_skip_no_later_closer_and_both_joins_run_before_the_lock_is_released()
     {
        let mut resources = ServerResources::new();
        let events = Log::default();
        let shared = Arc::new(Mutex::new(0));

        let log = Arc::clone(&events);
        let joined = Arc::clone(&events);
        resources.own(
            Phase::Http,
            "http server",
            Closer::new(move || {
                push(&log, "http server stop");
                Err("http server stop failed".into())
            })
            .with_join(move || {
                push(&joined, "http server join");
                Ok(())
            }),
        );

        let log = Arc::clone(&events);
        let joined = Arc::clone(&events);
        let held = Arc::clone(&shared);
        resources.own(
            Phase::Scheduler,
            "rebuild scheduler",
            Closer::new(move || {
                push(&log, "rebuild scheduler stop");
                let mut guard = held.lock().unwrap_or_else(PoisonError::into_inner);
                *guard = 7;
                panic!("rebuild scheduler stop panicked");
            })
            .with_join(move || {
                push(&joined, "rebuild scheduler join");
                Ok(())
            }),
        );

        let log = Arc::clone(&events);
        let joined = Arc::clone(&events);
        let taken = Arc::clone(&shared);
        resources.own(
            Phase::Scheduler,
            "anchor pre-compute",
            Closer::new(move || {
                let poisoned = taken.is_poisoned();
                let value = *taken.lock().unwrap_or_else(PoisonError::into_inner);
                push(
                    &log,
                    format!("anchor pre-compute stop saw {value} poisoned={poisoned}"),
                );
                Ok(())
            })
            .with_join(move || {
                push(&joined, "anchor pre-compute join");
                Ok(())
            }),
        );

        let log = Arc::clone(&events);
        let joined = Arc::clone(&events);
        resources.own(
            Phase::Maintenance,
            "git maintenance",
            Closer::new(move || {
                push(&log, "git maintenance stop");
                Ok(())
            })
            .with_join(move || {
                push(&joined, "git maintenance join");
                Err("git maintenance join failed".into())
            }),
        );

        let log = Arc::clone(&events);
        let joined = Arc::clone(&events);
        resources.own(
            Phase::DisasterRecovery,
            "git bundle DR",
            Closer::new(move || {
                push(&log, "git bundle DR stop");
                Ok(())
            })
            .with_join(move || {
                push(&joined, "git bundle DR join");
                panic!("git bundle DR join panicked");
            }),
        );

        resources.own(
            Phase::ObjectTransport,
            "object store transport",
            recording(&events, "object store transport stop"),
        );
        resources.own(
            Phase::DataDirLock,
            "DATA_DIR lock",
            recording(&events, "DATA_DIR lock release"),
        );

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert_eq!(
            entries(&events),
            [
                "http server stop",
                "http server join",
                "rebuild scheduler stop",
                "rebuild scheduler join",
                "anchor pre-compute stop saw 7 poisoned=true",
                "anchor pre-compute join",
                "git maintenance stop",
                "git maintenance join",
                "git bundle DR stop",
                "git bundle DR join",
                "object store transport stop",
                "DATA_DIR lock release",
            ]
        );
        assert!(!report.is_clean());
        assert!(report.failed(CleanupDomain::Resource));
        assert_eq!(
            report.failures(),
            [
                failure(CleanupDomain::Resource, "http server stop failed"),
                failure(CleanupDomain::Resource, "rebuild scheduler stop panicked"),
                failure(CleanupDomain::Resource, "git maintenance join failed"),
                failure(CleanupDomain::Resource, "git bundle DR join panicked"),
            ]
        );
        let warnings: Vec<&str> = logs
            .iter()
            .filter(|(level, _)| *level == Level::WARN)
            .map(|(_, message)| message.as_str())
            .collect();
        assert_eq!(
            warnings,
            [
                "closing http server failed: http server stop failed",
                "closing rebuild scheduler failed: rebuild scheduler stop panicked",
                "closing git maintenance failed: git maintenance join failed",
                "closing git bundle DR failed: git bundle DR join panicked",
            ]
        );
    }

    #[test]
    fn a_panicking_admission_close_is_recorded_and_the_walk_continues() {
        let mut resources = ServerResources::new();
        let closed = Log::default();
        resources.on_admission_close(|| panic!("admission close panicked"));
        resources.own(
            Phase::Http,
            "http server",
            recording(&closed, "http server"),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&closed, "lock"));

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert_eq!(entries(&closed), ["http server", "lock"]);
        assert_eq!(
            report.failures(),
            [failure(
                CleanupDomain::Admission,
                "admission close panicked"
            )]
        );
        assert!(
            logs.contains(&(
                Level::WARN,
                "closing service admission failed; continuing cleanup: admission close panicked"
                    .to_owned()
            ))
        );
    }

    #[derive(Debug)]
    struct UnprintableFailure;

    impl fmt::Display for UnprintableFailure {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("failure display panicked")
        }
    }

    impl Error for UnprintableFailure {}

    #[test]
    fn a_failure_whose_display_panics_is_a_finalization_failure_and_skips_no_later_step() {
        let mut resources = ServerResources::new();
        let closed = Log::default();
        resources.own(
            Phase::Watchers,
            "watchers",
            Closer::new(|| Err(Box::new(UnprintableFailure))),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&closed, "lock"));

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert_eq!(entries(&closed), ["lock"]);
        // The report's own rendering would call the panicking `Display` again, so read it directly.
        let recorded = report.failures.lock();
        let domains: Vec<CleanupDomain> = recorded.iter().map(|(domain, ..)| *domain).collect();
        assert_eq!(
            domains,
            [CleanupDomain::Resource, CleanupDomain::Finalization]
        );
        assert_eq!(recorded[1].1.to_string(), "failure display panicked");
        assert!(logs.iter().all(|(level, _)| *level != Level::WARN));
    }

    #[test]
    fn a_panicking_log_subscriber_is_a_finalization_failure_and_skips_no_later_step() {
        let mut resources = ServerResources::new();
        let closed = Log::default();
        resources.on_admission_close(|| Err("admission close failed".into()));
        resources.own(
            Phase::Watchers,
            "watchers",
            Closer::new(|| Err("watcher close failed".into())),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&closed, "lock"));

        let (report, logs) = capture_logs(true, || resources.shutdown());

        assert!(logs.is_empty());
        assert_eq!(entries(&closed), ["lock"]);
        assert_eq!(
            report.failures(),
            [
                failure(CleanupDomain::Finalization, "log subscriber panicked"),
                failure(CleanupDomain::Admission, "admission close failed"),
                failure(CleanupDomain::Finalization, "log subscriber panicked"),
                failure(CleanupDomain::Resource, "watcher close failed"),
                failure(CleanupDomain::Finalization, "log subscriber panicked"),
                // The completion line.
                failure(CleanupDomain::Finalization, "log subscriber panicked"),
            ]
        );
    }

    #[test]
    fn early_owner_close_initializes_aggregate_and_phase_warnings_before_steps_exist() {
        let expected: Vec<String> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/server_resource_owner/early-close-warnings.log"
        ))
        .lines()
        .map(str::to_owned)
        .collect();
        assert_eq!(expected.len(), 2);
        let (now, state) = clocked();
        let mut resources = ServerResources::with_warning_state(state);
        let events = Events::default();
        let watched = Arc::clone(&events);
        let warned_while_held = Arc::new(AtomicBool::new(false));
        let warned = Arc::clone(&warned_while_held);
        resources.own(
            Phase::AppDatabase,
            "app database",
            Closer::new(move || {
                now.store(8_000_000_000, Ordering::SeqCst);
                // While this closer is held, only the ticker can log the two warnings.
                let both = eventually(|| warnings(&watched).len() >= 2);
                warned.store(both, Ordering::SeqCst);
                Ok(())
            }),
        );

        let report = capture_logs_into(&events, never(), || resources.shutdown());

        assert!(warned_while_held.load(Ordering::SeqCst));
        assert!(report.is_clean());
        let mut expected_logs = vec![shutting_down()];
        expected_logs.extend(expected.into_iter().map(warn));
        expected_logs.push(info("shutdown complete in 8000ms"));
        assert_eq!(logged(&events), expected_logs);
    }

    #[test]
    fn late_admission_construction_rollback_resource_and_finalization_failures_retain_identity() {
        let mut owner = ServerResources::new();
        owner.own(
            Phase::SearchDatabase,
            "failed acquired construction",
            Closer::new(|| Err("rollback".into())),
        );
        owner.record(CleanupDomain::Construction, "construction");
        let report = owner.shutdown();
        // The first failure that is not a construction failure is the one Kotlin's close() threw.
        assert_eq!(
            report.failures(),
            [
                failure(CleanupDomain::Construction, "construction"),
                failure(CleanupDomain::Resource, "rollback"),
            ]
        );
        assert!(report.failed(CleanupDomain::Construction));
        assert!(report.failed(CleanupDomain::Resource));

        let released = Arc::new(AtomicBool::new(false));
        let (diagnosed, origin) = (Arc::clone(&released), Instant::now());
        let state =
            CleanupWarningState::with_clock(CleanupWarningState::WARN_AFTER_MILLIS, move || {
                if diagnosed.load(Ordering::SeqCst) {
                    panic!("final diagnostic");
                }
                i64::try_from(origin.elapsed().as_nanos()).unwrap_or(i64::MAX)
            });
        let mut final_owner = ServerResources::with_warning_state(state);
        let lock = Arc::clone(&released);
        final_owner.own(
            Phase::DataDirLock,
            "lock",
            Closer::new(move || {
                lock.store(true, Ordering::SeqCst);
                Ok(())
            }),
        );
        let report = final_owner.shutdown();
        assert!(report.failed(CleanupDomain::Finalization));
        assert!(released.load(Ordering::SeqCst));
        // Retiring the lock phase, the final poll and the completion line each read the failing
        // clock; a ticker poll in that window adds one more.
        let failures = report.failures();
        assert!(failures.len() >= 3);
        assert!(
            failures
                .iter()
                .all(|recorded| *recorded
                    == failure(CleanupDomain::Finalization, "final diagnostic"))
        );
    }

    #[test]
    fn a_slow_but_live_step_is_warned_about_never_cut_its_successors_still_run() {
        let mut resources =
            ServerResources::with_warning_state(CleanupWarningState::with_warning_threshold(50));
        let ran = Log::default();
        let log = Arc::clone(&ran);
        resources.own(
            Phase::DisasterRecovery,
            "git bundle DR",
            Closer::new(move || {
                thread::sleep(Duration::from_millis(300));
                push(&log, "git bundle DR");
                Ok(())
            }),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&ran, "lock"));

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert!(report.is_clean());
        assert_eq!(entries(&ran), ["git bundle DR", "lock"]);
        let warned: Vec<&str> = logs
            .iter()
            .filter(|(level, _)| *level == Level::WARN)
            .map(|(_, message)| message.as_str())
            .collect();
        assert_eq!(warned.len(), 1);
        // On a loaded host the threshold can pass before the DR phase begins, so the pending
        // phase in the line is not asserted.
        assert!(warned[0].starts_with("shutdown wait: 50 ms warning"));
    }

    #[test]
    fn a_step_that_outlives_its_forecast_still_completes_before_shutdown_returns() {
        let mut resources = ServerResources::new();
        resources.set_phase_bound(Phase::Watchers, 50);
        let (release, released) = mpsc::channel::<()>();
        resources.own(
            Phase::Watchers,
            "slow",
            Closer::new(move || {
                released.recv()?;
                Ok(())
            }),
        );
        let ran = Log::default();
        resources.own(Phase::DataDirLock, "lock", recording(&ran, "lock"));

        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            release.send(())
        });
        let started_at = Instant::now();
        let (report, logs) = capture_logs(false, || resources.shutdown());
        let elapsed = started_at.elapsed();
        releaser.join().unwrap().unwrap();

        assert!(elapsed >= Duration::from_millis(150));
        assert_eq!(entries(&ran), ["lock"]);
        assert!(report.is_clean());
        let warned: Vec<&str> = logs
            .iter()
            .filter(|(level, _)| *level == Level::WARN)
            .map(|(_, message)| message.as_str())
            .collect();
        assert_eq!(warned.len(), 1);
        assert!(
            warned[0]
                .starts_with("shutdown wait: phase 'watchers' exceeded its 50ms forecast after ")
        );
    }

    #[test]
    fn a_closer_blocked_on_a_real_executor_alarm_action_emits_its_phase_warning() {
        let (now, state) = clocked();
        let mut resources = ServerResources::with_warning_state(state);
        let events = Events::default();
        let watched = Arc::clone(&events);
        let warned_while_running = Arc::new(AtomicBool::new(false));
        let warned = Arc::clone(&warned_while_running);
        let (started_tx, started) = mpsc::channel();
        let (closing, closing_rx) = mpsc::channel();
        let alarm = ExecutorAlarm::new().unwrap();
        alarm
            .after(
                0,
                Box::new(move || {
                    started_tx.send(()).unwrap();
                    // Runs on until the walk is waiting on this alarm's close.
                    closing_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    now.store(6_000_000_000, Ordering::SeqCst);
                    warned.store(
                        eventually(|| !warnings(&watched).is_empty()),
                        Ordering::SeqCst,
                    );
                }),
            )
            .unwrap();
        // A running action is joined by close; a queued one would be discarded.
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        resources.own(
            Phase::Scheduler,
            "rebuild scheduler",
            Closer::new(move || {
                closing.send(())?;
                alarm.close()
            }),
        );
        // A second phase keeps the frozen aggregate past the scheduler's deadline.
        resources.own(Phase::DataDirLock, "lock", Closer::new(|| Ok(())));

        let report = capture_logs_into(&events, never(), || resources.shutdown());

        assert!(warned_while_running.load(Ordering::SeqCst));
        assert!(report.is_clean());
        assert_eq!(
            logged(&events),
            [
                shutting_down(),
                warn(
                    "shutdown wait: phase 'rebuild scheduler' exceeded its 5000ms forecast after 6000ms"
                ),
                info("shutdown complete in 6000ms"),
            ]
        );
    }

    #[test]
    fn a_panicking_initial_maintenance_forecast_is_a_finalization_failure_and_every_phase_still_closes()
     {
        let mut resources = ServerResources::new();
        resources.forecast_maintenance(
            || panic!("initial maintenance forecast panicked"),
            || 60_000,
        );
        let closed = Log::default();
        for (phase, name) in [
            (Phase::Http, "http server"),
            (Phase::Maintenance, "git maintenance"),
            (Phase::DataDirLock, "lock"),
        ] {
            resources.own(phase, name, recording(&closed, name));
        }

        let report = resources.shutdown();

        assert_eq!(entries(&closed), ["http server", "git maintenance", "lock"]);
        assert_eq!(
            report.failures(),
            [failure(
                CleanupDomain::Finalization,
                "initial maintenance forecast panicked"
            )]
        );
    }

    #[test]
    fn a_panicking_phase_entry_forecast_is_a_drain_failure_and_that_phase_still_closes() {
        let mut resources = ServerResources::new();
        resources.forecast_maintenance(|| 60_000, || panic!("maintenance entry forecast panicked"));
        let closed = Log::default();
        let (stopped, joined) = (Arc::clone(&closed), Arc::clone(&closed));
        resources.own(
            Phase::Maintenance,
            "git maintenance",
            Closer::new(move || {
                push(&stopped, "git maintenance stop");
                Ok(())
            })
            .with_join(move || {
                push(&joined, "git maintenance join");
                Ok(())
            }),
        );
        resources.own(Phase::DataDirLock, "lock", recording(&closed, "lock"));

        let report = resources.shutdown();

        assert_eq!(
            entries(&closed),
            ["git maintenance stop", "git maintenance join", "lock"]
        );
        assert_eq!(
            report.failures(),
            [failure(
                CleanupDomain::Drain,
                "maintenance entry forecast panicked"
            )]
        );
    }

    #[test]
    fn the_maintenance_forecast_pair_replaces_the_phase_bound() {
        let (now, state) = clocked();
        let mut resources = ServerResources::with_warning_state(state);
        resources.forecast_maintenance(|| 1_000, || 2_000);
        resources.own(
            Phase::Maintenance,
            "git maintenance",
            Closer::new(move || {
                now.store(2_500_000_000, Ordering::SeqCst);
                Ok(())
            }),
        );

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert!(report.is_clean());
        // The initial forecast is the whole aggregate; the entry forecast is the phase's own.
        assert_eq!(
            logs,
            [
                shutting_down(),
                warn(
                    "shutdown wait: initial aggregate forecast of 1000ms was exceeded after 2500ms while phase 'git maintenance' has been pending for 2500ms"
                ),
                warn(
                    "shutdown wait: phase 'git maintenance' exceeded its 2000ms forecast after 2500ms"
                ),
                info("shutdown complete in 2500ms"),
            ]
        );
    }

    #[test]
    fn deadlines_crossed_between_two_ticks_are_emitted_at_the_next_tick_in_deadline_order() {
        let (now, state) = clocked();
        let mut resources = ServerResources::with_warning_state(state);
        // A long search forecast keeps the frozen aggregate out of the way.
        resources.set_phase_bound(Phase::SearchDatabase, 20_000);
        resources.set_phase_bound(Phase::AppDatabase, 3_000);
        let clock = Arc::clone(&now);
        resources.own(
            Phase::SearchDatabase,
            "search",
            Closer::new(move || {
                clock.store(1_000_000_000, Ordering::SeqCst);
                Ok(())
            }),
        );
        let events = Events::default();
        let watched = Arc::clone(&events);
        let warned_while_held = Arc::new(AtomicBool::new(false));
        let warned = Arc::clone(&warned_while_held);
        resources.own(
            Phase::AppDatabase,
            "app database",
            Closer::new(move || {
                // One jump crosses this phase's deadline at 4 s and the 8 s threshold.
                now.store(9_000_000_000, Ordering::SeqCst);
                let both = eventually(|| warnings(&watched).len() >= 2);
                warned.store(both, Ordering::SeqCst);
                Ok(())
            }),
        );

        let report = capture_logs_into(&events, never(), || resources.shutdown());

        assert!(warned_while_held.load(Ordering::SeqCst));
        assert!(report.is_clean());
        // The threshold is selected first, yet the earlier phase deadline prints first.
        assert_eq!(
            logged(&events),
            [
                shutting_down(),
                warn(
                    "shutdown wait: phase 'app database' exceeded its 3000ms forecast after 8000ms"
                ),
                warn(
                    "shutdown wait: 8000 ms warning while phase 'app database' has been pending for 8000ms"
                ),
                info("shutdown complete in 9000ms"),
            ]
        );
    }

    #[test]
    fn a_deadline_crossed_and_the_phase_finished_with_no_tick_in_between_still_warns_before_shutdown_complete()
     {
        // No ticker poll sees the crossed deadline, so only the phase's retirement can report it.
        let (now, state) = walk_clocked();
        let mut resources = ServerResources::with_warning_state(state);
        resources.own(
            Phase::AppDatabase,
            "app database",
            Closer::new(move || {
                now.store(6_000_000_000, Ordering::SeqCst);
                Ok(())
            }),
        );
        // A second phase keeps the frozen aggregate past the database's deadline.
        resources.own(Phase::DataDirLock, "lock", Closer::new(|| Ok(())));

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert!(report.is_clean());
        assert_eq!(
            logs,
            [
                shutting_down(),
                warn(
                    "shutdown wait: phase 'app database' exceeded its 5000ms forecast after 6000ms"
                ),
                info("shutdown complete in 6000ms"),
            ]
        );
    }

    #[test]
    fn a_warn_due_at_the_last_tick_is_logged_before_shutdown_complete() {
        let now = Arc::new(AtomicI64::new(0));
        let lock_released = Arc::new(AtomicBool::new(false));
        let (clock, released) = (Arc::clone(&now), Arc::clone(&lock_released));
        let state =
            CleanupWarningState::with_clock(CleanupWarningState::WARN_AFTER_MILLIS, move || {
                let reading = clock.load(Ordering::SeqCst);
                // Time passes just after the walk reads the lock phase's completion, so no
                // retirement sees the threshold; the ticker's own readings never move it.
                if thread::current().name() != Some(Ticker::THREAD_NAME)
                    && released.swap(false, Ordering::SeqCst)
                {
                    clock.store(8_000_000_000, Ordering::SeqCst);
                }
                reading
            });
        let mut resources = ServerResources::with_warning_state(state);
        // A long lock forecast keeps the frozen aggregate out of the way.
        resources.set_phase_bound(Phase::DataDirLock, 20_000);
        resources.own(
            Phase::DataDirLock,
            "lock",
            Closer::new(move || {
                lock_released.store(true, Ordering::SeqCst);
                Ok(())
            }),
        );

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert!(report.is_clean());
        assert_eq!(
            logs,
            [
                shutting_down(),
                warn("shutdown wait: 8000 ms warning with no cleanup phase pending"),
                info("shutdown complete in 8000ms"),
            ]
        );
    }

    #[test]
    fn a_warn_only_the_final_poll_can_see_is_logged_before_shutdown_complete() {
        let now = Arc::new(AtomicI64::new(0));
        let lock_released = Arc::new(AtomicBool::new(false));
        let (clock, released) = (Arc::clone(&now), Arc::clone(&lock_released));
        let state =
            CleanupWarningState::with_clock(CleanupWarningState::WARN_AFTER_MILLIS, move || {
                // The ticker never sees time pass, however it is scheduled.
                if thread::current().name() == Some(Ticker::THREAD_NAME) {
                    return 0;
                }
                let reading = clock.load(Ordering::SeqCst);
                // Time passes just after the walk reads the lock phase's completion, so no
                // retirement sees the threshold either.
                if released.swap(false, Ordering::SeqCst) {
                    clock.store(8_000_000_000, Ordering::SeqCst);
                }
                reading
            });
        let mut resources = ServerResources::with_warning_state(state);
        // A long lock forecast keeps the frozen aggregate out of the way.
        resources.set_phase_bound(Phase::DataDirLock, 20_000);
        resources.own(
            Phase::DataDirLock,
            "lock",
            Closer::new(move || {
                lock_released.store(true, Ordering::SeqCst);
                Ok(())
            }),
        );

        let (report, logs) = capture_logs(false, || resources.shutdown());

        assert!(report.is_clean());
        assert_eq!(
            logs,
            [
                shutting_down(),
                warn("shutdown wait: 8000 ms warning with no cleanup phase pending"),
                info("shutdown complete in 8000ms"),
            ]
        );
    }

    #[test]
    fn a_panicking_poll_is_a_finalization_failure_and_a_later_warn_is_still_emitted_through_the_poison_tolerant_emit_lock()
     {
        let (now, state) = clocked();
        let mut resources = ServerResources::with_warning_state(state);
        // A long lock forecast keeps the frozen aggregate out of the way.
        resources.set_phase_bound(Phase::DataDirLock, 20_000);
        let events = Events::default();
        let failed = Arc::new(AtomicBool::new(false));
        let panics_on: PanicsOn = {
            let failed = Arc::clone(&failed);
            Arc::new(move |message| {
                message.contains("exceeded its 5000ms forecast")
                    && !failed.swap(true, Ordering::SeqCst)
            })
        };
        let watched = Arc::clone(&events);
        let later_warned = Arc::new(AtomicBool::new(false));
        let later = Arc::clone(&later_warned);
        resources.own(
            Phase::AppDatabase,
            "app database",
            Closer::new(move || {
                now.store(6_000_000_000, Ordering::SeqCst);
                // The ticker's poll logs the phase warning, and the subscriber panics on it.
                let poll_failed = eventually(|| failed.load(Ordering::SeqCst));
                now.store(9_000_000_000, Ordering::SeqCst);
                let warned = eventually(|| !warnings(&watched).is_empty());
                later.store(poll_failed && warned, Ordering::SeqCst);
                Ok(())
            }),
        );
        resources.own(Phase::DataDirLock, "lock", Closer::new(|| Ok(())));

        let report = capture_logs_into(&events, panics_on, || resources.shutdown());

        assert!(later_warned.load(Ordering::SeqCst));
        assert_eq!(
            report.failures(),
            [failure(
                CleanupDomain::Finalization,
                "log subscriber panicked"
            )]
        );
        assert_eq!(
            logged(&events),
            [
                shutting_down(),
                warn(
                    "shutdown wait: 8000 ms warning while phase 'app database' has been pending for 9000ms"
                ),
                info("shutdown complete in 9000ms"),
            ]
        );
    }
}
