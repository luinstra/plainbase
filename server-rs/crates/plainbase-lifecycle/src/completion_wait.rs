//! Port of `server/src/main/kotlin/com/plainbase/frameworks/lifecycle/CompletionWait.kt`.

use std::num::NonZeroU64;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Required completion waits, with periodic diagnostic ticks.
///
/// Nothing in the Rust server interrupts threads, so interrupt capture, restoration and
/// interruption catch arms have no counterpart. A wakeup alone never means completion.
#[derive(Debug)]
pub struct CompletionWait;

impl CompletionWait {
    // A fixed nonzero literal is checked during const evaluation.
    pub const WAIT_SLICE_MILLIS: NonZeroU64 = NonZeroU64::new(100).unwrap();

    /// Waits until the predicate holds under the mutex. Ticks run outside that mutex.
    pub fn await_forever<T>(
        state: &Mutex<T>,
        changed: &Condvar,
        mut completed: impl FnMut(&T) -> bool,
        mut on_tick: impl FnMut(),
    ) {
        let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        while !completed(&guard) {
            let (next, _) = changed
                .wait_timeout(guard, Duration::from_millis(Self::WAIT_SLICE_MILLIS.get()))
                .unwrap_or_else(PoisonError::into_inner);
            // Diagnostics may inspect or update the same state, so release it before calling out.
            drop(next);
            on_tick();
            guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Waits to a monotonic deadline, checking completion before expiry, including at entry.
    /// A nonzero slice makes an invalid polling interval unrepresentable.
    #[must_use]
    pub fn await_until<T>(
        deadline: Instant,
        state: &Mutex<T>,
        changed: &Condvar,
        mut completed: impl FnMut(&T) -> bool,
        mut on_tick: impl FnMut(),
        wait_slice_millis: NonZeroU64,
    ) -> bool {
        let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        while !completed(&guard) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next, _) = changed
                .wait_timeout(
                    guard,
                    remaining.min(Duration::from_millis(wait_slice_millis.get())),
                )
                .unwrap_or_else(PoisonError::into_inner);
            drop(next);
            on_tick();
            guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        }
        true
    }
}

/// A cleanup phase's diagnostic forecast, not a maximum permitted close duration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Forecast {
    pub name: String,
    pub bound_millis: i64,
    pub active: bool,
}

impl Forecast {
    pub fn new(name: impl Into<String>, bound_millis: i64) -> Self {
        Self {
            name: name.into(),
            bound_millis,
            active: true,
        }
    }
}

struct Phase {
    name: String,
    bound_millis: i64,
    entered_at_nanos: i64,
    completed: bool,
    warned: bool,
}

struct DueWarning {
    deadline_nanos: i64,
    message: String,
}

struct WarningState {
    configured: Vec<Forecast>,
    started: bool,
    completed: bool,
    started_at_nanos: i64,
    aggregate_deadline_nanos: i64,
    aggregate_millis: i64,
    aggregate_warned: bool,
    threshold_warned: bool,
    warning_count: usize,
    warning_cap: usize,
    // Phase-entry order decides the pending description and breaks equal-deadline ties.
    phases: Vec<Phase>,
}

impl WarningState {
    fn start(
        &mut self,
        pending_construction: bool,
        maintenance_forecast_millis: Option<i64>,
        now_nanos: &dyn Fn() -> i64,
    ) {
        if self.started {
            return;
        }
        self.started = true;
        self.started_at_nanos = now_nanos();
        let construction_millis = if pending_construction {
            CleanupWarningState::CONSTRUCTION_WAIT_FORECAST_MILLIS
        } else {
            0
        };
        // Forecast totals wrap like JVM Long arithmetic; only conversion and positive deadlines saturate.
        self.aggregate_millis = self
            .configured
            .iter()
            .filter(|forecast| forecast.active)
            .fold(0_i64, |total, forecast| {
                total.wrapping_add(forecast.bound_millis)
            })
            .wrapping_add(construction_millis)
            .wrapping_add(maintenance_forecast_millis.unwrap_or(0));
        self.aggregate_deadline_nanos = if self.aggregate_millis == 0 {
            i64::MAX
        } else {
            millis_deadline(self.started_at_nanos, self.aggregate_millis)
        };
        self.warning_cap = self.configured.len() + usize::from(pending_construction) + 2;
    }
}

/// Shared, bounded shutdown diagnostics with a frozen initial aggregate and per-entry phase clocks.
pub struct CleanupWarningState {
    warn_after_millis: i64,
    now_nanos: Box<dyn Fn() -> i64 + Send + Sync>,
    state: Mutex<WarningState>,
}

impl std::fmt::Debug for CleanupWarningState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CleanupWarningState")
            .finish_non_exhaustive()
    }
}

impl Default for CleanupWarningState {
    fn default() -> Self {
        Self::new()
    }
}

impl CleanupWarningState {
    pub const CONSTRUCTION_WAIT_FORECAST_MILLIS: i64 = 5_000;
    pub const WARN_AFTER_MILLIS: i64 = 8_000;

    pub fn new() -> Self {
        Self::with_warning_threshold(Self::WARN_AFTER_MILLIS)
    }

    /// Uses the system monotonic clock with a caller-supplied warning threshold.
    pub fn with_warning_threshold(warn_after_millis: i64) -> Self {
        let origin = Instant::now();
        Self::with_clock(warn_after_millis, move || {
            // Monotonic nanoseconds have an arbitrary origin and wrap as a JVM Long does.
            origin.elapsed().as_nanos() as i64
        })
    }

    /// The clock returns signed monotonic nanoseconds. It runs under the state mutex and
    /// must neither block nor re-enter this object.
    pub fn with_clock(
        warn_after_millis: i64,
        now_nanos: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            warn_after_millis,
            now_nanos: Box::new(now_nanos),
            state: Mutex::new(WarningState {
                configured: Vec::new(),
                started: false,
                completed: false,
                started_at_nanos: 0,
                aggregate_deadline_nanos: i64::MAX,
                aggregate_millis: 0,
                aggregate_warned: false,
                threshold_warned: false,
                warning_count: 0,
                warning_cap: 2,
                phases: Vec::new(),
            }),
        }
    }

    pub fn configure(&self, forecasts: Vec<Forecast>) {
        let mut state = self.lock();
        if !state.started && state.configured.is_empty() {
            state.configured = forecasts;
        }
    }

    pub fn start(&self, pending_construction: bool, maintenance_forecast_millis: Option<i64>) {
        self.lock().start(
            pending_construction,
            maintenance_forecast_millis,
            &*self.now_nanos,
        );
    }

    pub fn enter_phase(&self, name: &str, bound_millis: i64) {
        let mut state = self.lock();
        // The JVM monitor was reentrant; initialize through the already-held guard instead.
        if !state.started {
            state.start(false, None, &*self.now_nanos);
        }
        let entered_at_nanos = (self.now_nanos)();
        if !state.phases.iter().any(|phase| phase.name == name) {
            state.phases.push(Phase {
                name: name.to_owned(),
                bound_millis,
                entered_at_nanos,
                completed: false,
                warned: false,
            });
        }
    }

    pub fn complete_phase(&self, name: &str) {
        if let Some(phase) = self
            .lock()
            .phases
            .iter_mut()
            .find(|phase| phase.name == name)
        {
            phase.completed = true;
        }
    }

    pub fn poll(&self) {
        let warnings = {
            let mut state = self.lock();
            if !state.started || state.completed {
                return;
            }
            let now = (self.now_nanos)();
            let elapsed = elapsed_millis(now, state.started_at_nanos);
            let pending_description = state
                .phases
                .iter()
                .find(|phase| !phase.completed)
                .map(|phase| {
                    format!(
                        " while phase '{}' has been pending for {}ms",
                        phase.name,
                        elapsed_millis(now, phase.entered_at_nanos)
                    )
                })
                .unwrap_or_else(|| " with no cleanup phase pending".to_owned());
            let mut due = Vec::new();
            if !state.threshold_warned && elapsed >= self.warn_after_millis {
                state.threshold_warned = true;
                due.push(DueWarning {
                    deadline_nanos: millis_deadline(state.started_at_nanos, self.warn_after_millis),
                    message: format!("{} ms warning{pending_description}", self.warn_after_millis),
                });
            }
            for phase in &mut state.phases {
                if !phase.completed && !phase.warned {
                    let elapsed = elapsed_millis(now, phase.entered_at_nanos);
                    if elapsed >= phase.bound_millis {
                        phase.warned = true;
                        due.push(DueWarning {
                            deadline_nanos: millis_deadline(
                                phase.entered_at_nanos,
                                phase.bound_millis,
                            ),
                            message: format!(
                                "phase '{}' exceeded its {}ms forecast after {elapsed}ms",
                                phase.name, phase.bound_millis
                            ),
                        });
                    }
                }
            }
            if !state.aggregate_warned && now >= state.aggregate_deadline_nanos {
                state.aggregate_warned = true;
                due.push(DueWarning {
                    deadline_nanos: state.aggregate_deadline_nanos,
                    message: format!(
                        "initial aggregate forecast of {}ms was exceeded after {elapsed}ms{pending_description}",
                        state.aggregate_millis
                    ),
                });
            }
            // Stable sorting preserves threshold, phase-entry, aggregate order within a shared deadline.
            due.sort_by_key(|warning| warning.deadline_nanos);
            let mut warnings: Vec<String> = Vec::new();
            let mut last_deadline = None;
            for warning in due {
                if let Some(last) = warnings
                    .last_mut()
                    .filter(|_| last_deadline == Some(warning.deadline_nanos))
                {
                    last.push_str("; ");
                    last.push_str(&warning.message);
                } else {
                    last_deadline = Some(warning.deadline_nanos);
                    warnings.push(warning.message);
                }
            }
            warnings.truncate(state.warning_cap.saturating_sub(state.warning_count));
            state.warning_count += warnings.len();
            warnings
        };
        // Logging outside the mutex lets a subscriber inspect the state without deadlocking cleanup.
        for message in warnings {
            tracing::warn!("shutdown wait: {message}");
        }
    }

    pub fn complete(&self) {
        let message = {
            let mut state = self.lock();
            if !state.started || state.completed {
                return;
            }
            state.completed = true;
            format!(
                "shutdown complete in {}ms",
                elapsed_millis((self.now_nanos)(), state.started_at_nanos)
            )
        };
        tracing::info!("{message}");
    }

    #[cfg(test)]
    pub(crate) fn warning_count_for_test(&self) -> usize {
        self.lock().warning_count
    }

    fn lock(&self) -> MutexGuard<'_, WarningState> {
        // A prior panic must not prevent required cleanup diagnostics or subsequent completion.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn elapsed_millis(now: i64, from: i64) -> i64 {
    // Subtraction wraps before clamping, including when the monotonic clock crosses its signed limit.
    now.wrapping_sub(from).max(0) / 1_000_000
}

fn millis_to_nanos(millis: i64) -> i64 {
    if millis >= i64::MAX / 1_000_000 {
        i64::MAX
    } else {
        // Negative overflow was accepted by the JVM server, so this does too.
        millis.wrapping_mul(1_000_000)
    }
}

fn millis_deadline(from: i64, millis: i64) -> i64 {
    let nanos = millis_to_nanos(millis);
    if nanos > 0 && from > i64::MAX - nanos {
        i64::MAX
    } else {
        from.wrapping_add(nanos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
    use std::thread;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    type Events = Arc<Mutex<Vec<(Level, String)>>>;

    struct Capture(Events);

    struct Message(String);

    impl Visit for Message {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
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
            self.0
                .lock()
                .unwrap()
                .push((*event.metadata().level(), message.0));
        }
    }

    fn capture_cleanup_logs(block: impl FnOnce()) -> Vec<(Level, String)> {
        let events = Arc::new(Mutex::new(Vec::new()));
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let interest_guard = tracing::Dispatch::new(Capture(Arc::clone(&events)));
        tracing::subscriber::with_default(Capture(Arc::clone(&events)), block);
        drop(interest_guard);
        Arc::try_unwrap(events).unwrap().into_inner().unwrap()
    }

    fn clocked() -> (Arc<AtomicI64>, CleanupWarningState) {
        let now = Arc::new(AtomicI64::new(0));
        let clock = Arc::clone(&now);
        let state =
            CleanupWarningState::with_clock(CleanupWarningState::WARN_AFTER_MILLIS, move || {
                clock.load(Ordering::SeqCst)
            });
        (now, state)
    }

    #[test]
    fn forecasts_support_value_hashing() {
        let forecasts: Vec<_> = include_str!("../tests/fixtures/completion-wait/forecasts.tsv")
            .lines()
            .skip(1)
            .map(|line| {
                let fields: Vec<_> = line.split('\t').collect();
                assert_eq!(fields.len(), 3);
                Forecast {
                    name: fields[0].to_owned(),
                    bound_millis: fields[1].parse().unwrap(),
                    active: fields[2].parse().unwrap(),
                }
            })
            .collect();
        assert_eq!(forecasts.len(), 4);
        let mut values = std::collections::HashSet::new();
        for forecast in forecasts {
            assert!(values.insert(forecast.clone()));
            assert!(!values.insert(forecast));
        }
        assert_eq!(values.len(), 4);
    }

    #[test]
    fn system_clock_accepts_custom_warning_thresholds() {
        let cases: Vec<(i64, i64, usize)> =
            include_str!("../tests/fixtures/completion-wait/thresholds.tsv")
                .lines()
                .skip(1)
                .map(|line| {
                    let fields: Vec<_> = line.split('\t').collect();
                    assert_eq!(fields.len(), 3);
                    (
                        fields[0].parse().unwrap(),
                        fields[1].parse().unwrap(),
                        fields[2].parse().unwrap(),
                    )
                })
                .collect();
        assert_eq!(cases.len(), 2);
        for (threshold, observe_after, warning_count) in cases {
            let state = CleanupWarningState::with_warning_threshold(threshold);
            assert_eq!(state.warn_after_millis, threshold);
            state.start(false, None);
            let events = capture_cleanup_logs(|| {
                let deadline = Instant::now() + Duration::from_secs(5);
                while elapsed_millis((state.now_nanos)(), state.lock().started_at_nanos)
                    < observe_after
                {
                    assert!(Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(1));
                }
                state.poll();
            });
            assert_eq!(events.len(), warning_count);
            for (level, message) in events {
                assert_eq!(level, Level::WARN);
                assert!(message.contains(&format!("{threshold} ms warning")));
            }
        }
        assert_eq!(
            CleanupWarningState::new().warn_after_millis,
            CleanupWarningState::WARN_AFTER_MILLIS
        );
    }

    #[test]
    fn w0_the_immutable_t0_aggregate_phase_entry_snapshots_and_phase_count_plus_two_cap_are_shared()
    {
        let (now, state) = clocked();
        let events = capture_cleanup_logs(|| {
            state.configure(vec![
                Forecast::new("phase-a", 100),
                Forecast::new("phase-b", 200),
            ]);
            state.start(true, Some(1_000));
            state.enter_phase(
                "construction",
                CleanupWarningState::CONSTRUCTION_WAIT_FORECAST_MILLIS,
            );
            state.enter_phase("phase-a", 100);
            now.store(1_000_000_000, Ordering::SeqCst);
            // This late phase starts its own forecast at t=1s.
            state.enter_phase("phase-b", 200);
            now.store(8_000_000_000, Ordering::SeqCst);
            state.poll();
            // One threshold, one aggregate, and one warning per phase at most.
            state.poll();
            state.complete();
        });
        let warnings: Vec<_> = events
            .iter()
            .filter(|(level, _)| *level == Level::WARN)
            .collect();
        // 2 configured phases + construction + aggregate + 8s threshold.
        assert_eq!(warnings.len(), 5);
        assert!(
            warnings
                .iter()
                .any(|(_, text)| text.contains("initial aggregate forecast of 6300ms"))
        );
        let phase_a: Vec<_> = warnings
            .iter()
            .filter(|(_, text)| text.contains("phase 'phase-a'"))
            .collect();
        assert_eq!(phase_a.len(), 1);
        assert!(phase_a[0].1.contains("8000ms"));
        let phase_b: Vec<_> = warnings
            .iter()
            .filter(|(_, text)| text.contains("phase 'phase-b'"))
            .collect();
        assert_eq!(phase_b.len(), 1);
        assert!(phase_b[0].1.contains("7000ms"));
        // Completion INFO is outside the warning cap.
        assert_eq!(
            events
                .iter()
                .filter(|(level, _)| *level == Level::INFO)
                .count(),
            1
        );
    }

    #[test]
    fn warnings_never_exceed_the_frozen_cap_even_for_unconfigured_phases() {
        let (now, state) = clocked();
        let events = capture_cleanup_logs(|| {
            state.start(false, None);
            state.enter_phase("first", 100);
            state.enter_phase("second", 200);
            state.enter_phase("third", 300);
            now.store(8_000_000_000, Ordering::SeqCst);
            state.poll();
            state.enter_phase("fourth", 400);
            now.store(9_000_000_000, Ordering::SeqCst);
            state.poll();
            state.complete();
            state.complete();
            state.poll();
        });
        assert_eq!(state.warning_count_for_test(), 2);
        assert_eq!(events.len(), 3);
        assert_eq!(
            events[0],
            (
                Level::WARN,
                "shutdown wait: phase 'first' exceeded its 100ms forecast after 8000ms".into()
            )
        );
        assert!(events[1].1.contains("phase 'second'"));
        assert_eq!(
            events[2],
            (Level::INFO, "shutdown complete in 9000ms".into())
        );
    }

    #[test]
    fn equal_deadlines_group_in_threshold_then_phase_entry_then_aggregate_order() {
        let (now, state) = clocked();
        let events = capture_cleanup_logs(|| {
            state.configure(vec![Forecast::new("aggregate", 8_000)]);
            state.enter_phase("z-first", 8_000);
            state.enter_phase("a-second", 8_000);
            now.store(8_000_000_000, Ordering::SeqCst);
            state.poll();
        });
        assert_eq!(state.warning_count_for_test(), 1);
        let expected = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/completion-wait/equal-deadlines.log"
        ));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, Level::WARN);
        assert_eq!(events[0].1, expected.strip_suffix('\n').unwrap());
    }

    #[test]
    fn configuration_start_and_phase_entry_keep_their_first_snapshot() {
        let (now, state) = clocked();
        let events = capture_cleanup_logs(|| {
            state.poll();
            state.complete();
            state.configure(Vec::new());
            let mut inactive = Forecast::new("inactive", 999);
            inactive.active = false;
            state.configure(vec![Forecast::new("active", 100), inactive]);
            state.configure(vec![Forecast::new("replacement", 999)]);
            state.start(false, None);
            state.start(true, Some(999));
            state.configure(vec![Forecast::new("too late", 999)]);
            state.enter_phase("finished", 1);
            state.enter_phase("pending", 50);
            state.complete_phase("finished");
            state.complete_phase("unknown");
            now.store(100_000_000, Ordering::SeqCst);
            state.enter_phase("pending", 999);
            state.poll();
            state.complete_phase("pending");
            now.store(8_000_000_000, Ordering::SeqCst);
            state.poll();
        });
        assert_eq!(events.len(), 3);
        assert!(
            events[0]
                .1
                .contains("phase 'pending' exceeded its 50ms forecast after 100ms")
        );
        assert!(events[1].1.contains("initial aggregate forecast of 100ms was exceeded after 100ms while phase 'pending' has been pending for 100ms"));
        assert_eq!(
            events[2].1,
            "shutdown wait: 8000 ms warning with no cleanup phase pending"
        );
        assert_eq!(state.lock().warning_cap, 4);
    }

    #[test]
    fn numeric_edges_match_the_jvm_corpus() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/completion-wait/numerics.tsv"
        ));
        let mut count = 0;
        for line in corpus.lines().filter(|line| !line.starts_with('#')) {
            let mut columns = line.split('\t');
            let operation = columns.next().unwrap();
            let left: i64 = columns.next().unwrap().parse().unwrap();
            let right: i64 = columns.next().unwrap().parse().unwrap();
            let expected: i64 = columns.next().unwrap().parse().unwrap();
            assert!(columns.next().is_none());
            let actual = match operation {
                "convert" => millis_to_nanos(left),
                "deadline" => millis_deadline(left, right),
                "elapsed" => elapsed_millis(left, right),
                _ => panic!("unknown corpus operation: {operation}"),
            };
            assert_eq!(actual, expected, "{line}");
            count += 1;
        }
        assert_eq!(count, 18);

        let state = CleanupWarningState::with_clock(8_000, || 0);
        state.configure(vec![
            Forecast::new("first", i64::MAX),
            Forecast::new("second", 1),
        ]);
        state.start(true, Some(-5_000));
        assert_eq!(state.lock().aggregate_millis, i64::MIN);
        assert_eq!(state.lock().aggregate_deadline_nanos, 0);
    }

    #[test]
    fn completion_is_checked_before_an_expired_deadline_without_a_tick() {
        let state = Mutex::new(true);
        let changed = Condvar::new();
        let mut ticks = 0;
        let expired = Instant::now();
        assert!(CompletionWait::await_until(
            expired,
            &state,
            &changed,
            |ready| *ready,
            || ticks += 1,
            CompletionWait::WAIT_SLICE_MILLIS
        ));
        *state.lock().unwrap() = false;
        assert!(!CompletionWait::await_until(
            expired,
            &state,
            &changed,
            |ready| *ready,
            || ticks += 1,
            CompletionWait::WAIT_SLICE_MILLIS
        ));
        *state.lock().unwrap() = true;
        CompletionWait::await_forever(&state, &changed, |ready| *ready, || ticks += 1);
        assert_eq!(ticks, 0);
    }

    #[test]
    fn deadline_expiry_is_not_completion_and_ticks_can_lock_the_state() {
        let state = Mutex::new(false);
        let changed = Condvar::new();
        let mut ticks = 0;
        let began = Instant::now();
        let deadline = began + Duration::from_millis(20);
        assert!(!CompletionWait::await_until(
            deadline,
            &state,
            &changed,
            |ready| *ready,
            || {
                assert!(!*state.lock().unwrap());
                ticks += 1;
            },
            NonZeroU64::new(5).unwrap()
        ));
        assert!(ticks > 0);
        assert!(Instant::now() >= deadline);
    }

    #[test]
    fn a_required_wait_rechecks_after_each_tick_and_never_skips_a_later_phase() {
        let state = Mutex::new(false);
        let changed = Condvar::new();
        let mut ticks = 0;
        let mut final_ran = false;
        CompletionWait::await_forever(
            &state,
            &changed,
            |ready| *ready,
            || {
                assert!(!final_ran);
                ticks += 1;
                if ticks == 2 {
                    *state.lock().unwrap() = true;
                }
            },
        );
        final_ran = true;
        assert!(final_ran);
        assert_eq!(ticks, 2);
        assert_eq!(CompletionWait::WAIT_SLICE_MILLIS.get(), 100);
    }

    #[test]
    fn spurious_notifications_do_not_complete_a_required_wait() {
        let state = Arc::new(Mutex::new(false));
        let changed = Arc::new(Condvar::new());
        let ticks = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let worker_state = Arc::clone(&state);
        let worker_changed = Arc::clone(&changed);
        let worker_ticks = Arc::clone(&ticks);
        let worker = thread::spawn(move || {
            CompletionWait::await_forever(
                &worker_state,
                &worker_changed,
                |ready| {
                    let _ = entered_tx.send(());
                    *ready
                },
                || {
                    worker_ticks.fetch_add(1, Ordering::SeqCst);
                },
            );
        });
        let entered = entered_rx.recv_timeout(Duration::from_secs(5));
        // Acquiring the lock after the predicate ran places this wakeup inside the wait.
        let guard = state.lock().unwrap();
        changed.notify_all();
        drop(guard);
        let rechecked = entered_rx.recv_timeout(Duration::from_secs(5));
        let still_waiting = !worker.is_finished();
        *state.lock().unwrap() = true;
        changed.notify_all();
        worker.join().unwrap();
        assert!(entered.is_ok());
        assert!(rechecked.is_ok());
        assert!(still_waiting);
        assert!(ticks.load(Ordering::SeqCst) > 0);
    }

    #[test]
    fn poisoned_locks_do_not_prevent_waits_or_warning_completion() {
        let state = Arc::new(Mutex::new(false));
        let changed = Arc::new(Condvar::new());
        let worker_state = Arc::clone(&state);
        let worker_changed = Arc::clone(&changed);
        let worker = thread::spawn(move || {
            let mut guard = worker_state.lock().unwrap();
            *guard = true;
            worker_changed.notify_all();
            panic!("poison the completion mutex");
        });
        assert!(CompletionWait::await_until(
            Instant::now() + Duration::from_secs(5),
            &state,
            &changed,
            |ready| *ready,
            || {},
            CompletionWait::WAIT_SLICE_MILLIS
        ));
        assert!(worker.join().is_err());
        CompletionWait::await_forever(
            &state,
            &changed,
            |ready| *ready,
            || panic!("already complete"),
        );

        let (now, warnings) = clocked();
        let warnings = Arc::new(warnings);
        let worker_warnings = Arc::clone(&warnings);
        assert!(
            thread::spawn(move || {
                let _guard = worker_warnings.lock();
                panic!("poison the warning mutex");
            })
            .join()
            .is_err()
        );
        let events = capture_cleanup_logs(|| {
            warnings.enter_phase("cleanup", 1);
            now.store(1_000_000, Ordering::SeqCst);
            warnings.poll();
            warnings.complete();
        });
        assert_eq!(warnings.warning_count_for_test(), 1);
        assert_eq!(events.len(), 2);
        assert_eq!(events[1], (Level::INFO, "shutdown complete in 1ms".into()));
    }
}
