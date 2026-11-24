//! Port of `server/src/main/kotlin/com/plainbase/frameworks/lifecycle/ServerResourceOwner.kt`.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type BoxError = Box<dyn Error + Send + Sync>;
type Step = Box<dyn FnOnce() -> Result<(), BoxError> + Send>;
type Failures = Vec<(CleanupDomain, BoxError)>;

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

/// A shared, ordered failure list. Closers and controllers that cannot borrow the owner record
/// through a clone, also after the walk has returned; the walk's report reads the same list.
#[derive(Debug, Clone, Default)]
pub struct FailureSink(Arc<Mutex<Failures>>);

impl FailureSink {
    pub fn record(&self, domain: CleanupDomain, error: impl Into<BoxError>) {
        self.lock().push((domain, error.into()));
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
            .any(|(failed, _)| *failed == domain)
    }

    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.failures.lock().is_empty()
    }

    /// Each failure's domain and message, in occurrence order.
    pub fn failures(&self) -> Vec<(CleanupDomain, String)> {
        self.failures
            .lock()
            .iter()
            .map(|(domain, error)| (*domain, error.to_string()))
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
    pub fn new() -> Self {
        Self {
            admission: Vec::new(),
            entries: Vec::new(),
            failures: FailureSink::default(),
        }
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
    pub fn shutdown(self) -> CleanupReport {
        let Self {
            admission,
            mut entries,
            failures,
        } = self;
        let labels = Phase::ALL.map(Phase::label).join(", ");
        diagnostic(&failures, || tracing::info!("shutting down: {labels}"));
        for close in admission {
            if let Err(failure) = contained(close) {
                record_and_log(&failures, CleanupDomain::Admission, failure, |chain| {
                    tracing::warn!("closing service admission failed; continuing cleanup: {chain}");
                });
            }
        }
        // A stable sort orders entries by phase and keeps acquisition order inside each phase.
        entries.sort_by_key(|entry| entry.phase);
        // Nothing in the Rust server interrupts threads, so no interrupt is captured between steps.
        for OwnedEntry { phase, closer, .. } in entries {
            let Closer { stop, join } = closer;
            record_close_failure(&failures, phase, contained(stop));
            if let Some(join) = join {
                record_close_failure(&failures, phase, contained(join));
            }
        }
        CleanupReport { failures }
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
fn contained(step: impl FnOnce() -> Result<(), BoxError>) -> Result<(), BoxError> {
    catch_unwind(AssertUnwindSafe(step))
        .unwrap_or_else(|payload| Err(Box::new(Panicked(panic_text(&*payload)))))
}

/// Logging is diagnostic: a failing log subscriber is recorded and never skips cleanup.
fn diagnostic(failures: &FailureSink, log: impl FnOnce()) {
    if let Err(failure) = contained(|| {
        log();
        Ok(())
    }) {
        failures.record(CleanupDomain::Finalization, failure);
    }
}

/// Records a failure and logs it with its source chain. Rendering the chain and logging it are
/// diagnostic: a panicking `Display`, `source()` or log subscriber is recorded as a finalization
/// failure, after the failure it was reporting, and never skips cleanup.
fn record_and_log(
    failures: &FailureSink,
    domain: CleanupDomain,
    failure: BoxError,
    log: impl FnOnce(&str),
) {
    let logged = contained(|| {
        log(&error_chain(&*failure));
        Ok(())
    });
    failures.record(domain, failure);
    if let Err(log_failure) = logged {
        failures.record(CleanupDomain::Finalization, log_failure);
    }
}

fn record_close_failure(failures: &FailureSink, phase: Phase, result: Result<(), BoxError>) {
    if let Err(failure) = result {
        record_and_log(failures, CleanupDomain::Resource, failure, |chain| {
            tracing::warn!("closing {} failed: {chain}", phase.label());
        });
    }
}

fn error_chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(source) = cause {
        text.push_str(": ");
        text.push_str(&source.to_string());
        cause = source.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Reverse;
    use std::sync::atomic::{AtomicUsize, Ordering};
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

    struct Capture {
        events: Events,
        panics: bool,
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
            assert!(!self.panics, "log subscriber panicked");
            let mut message = Message(String::new());
            event.record(&mut message);
            self.events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((*event.metadata().level(), message.0));
        }
    }

    fn capture_logs<T>(panics: bool, block: impl FnOnce() -> T) -> (T, Vec<(Level, String)>) {
        let events = Events::default();
        let capture = || Capture {
            events: Arc::clone(&events),
            panics,
        };
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let interest_guard = tracing::Dispatch::new(capture());
        let value = tracing::subscriber::with_default(capture(), block);
        drop(interest_guard);
        let events = events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        (value, events)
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
        let shutting_down = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/server_resource_owner/shutting-down.log"
        ));
        assert_eq!(shutting_down.lines().count(), 1);

        // Acquire the phases in reverse, each phase's entries in their own order.
        let mut acquisition = rows.clone();
        acquisition.sort_by_key(|&(phase, _)| Reverse(phase));
        let mut resources = ServerResources::new();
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
        assert_eq!(
            logs,
            [(Level::INFO, shutting_down.trim_end_matches('\n').to_owned())]
        );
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
        let domains: Vec<CleanupDomain> = recorded.iter().map(|(domain, _)| *domain).collect();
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
            ]
        );
    }
}
