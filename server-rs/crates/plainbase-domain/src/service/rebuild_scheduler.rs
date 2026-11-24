//! Port of `server/src/main/kotlin/com/plainbase/domain/service/RebuildScheduler.kt`.

use std::any::Any;
use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use super::support::source_chain;
use crate::kt::{self, Clock};

/// The work an [`Alarm`] runs once its delay has passed.
pub type AlarmAction = Box<dyn FnOnce() + Send>;

/// One-shot timer port: runs `action` about `delay_millis` from now. Faked in tests, real thread in production.
///
/// `RebuildScheduler` and `AnchorPrecompute` call `after` while holding their own lock, and every action they schedule
/// takes that lock again. A Kotlin monitor is reentrant and a std `Mutex` is not, so an implementation must never run
/// `action` on the calling thread before `after` returns, must not wait in `after` for `action`, and must run it
/// without holding any lock `after` takes. A threaded alarm may start `action` on its own thread before `after`
/// returns; for those two callers the action then waits for the caller's lock. `DiscussionReparseExecutor` calls
/// `after` outside its lock: its recovery slot records a fire during scheduling and re-posts it, and its other actions
/// find their token already reserved.
///
/// An action can panic; the production alarm keeps running later actions afterwards, as the Kotlin `ExecutorAlarm`'s
/// scheduled executor records a throwing task's failure in its discarded future and moves on.
pub trait Alarm: Send + Sync {
    fn after(
        &self,
        delay_millis: i64,
        action: AlarmAction,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;

    /// Stops an alarm that owns a thread. Kotlin's schedulers call `(alarm as? AutoCloseable)?.close()`, and an alarm
    /// that is not `AutoCloseable` (a test lambda) skips it, which this default does.
    fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(())
    }
}

type Rebuild = Box<dyn Fn() -> Result<(), Box<dyn Error + Send + Sync>> + Send + Sync>;
type MillisClock = Box<dyn Fn() -> i64 + Send + Sync>;

/// Coalesces watch events into serialized `rebuild` runs. An event's only effect is [`schedule`](Self::schedule); all
/// state convergence happens inside the rebuild itself, so the worst a scheduling bug can cause is an extra full pass,
/// never corruption.
///
///  - **Trailing debounce 500 ms:** each event re-arms the timer; the rebuild fires when the tree goes quiet.
///  - **Max-latency cap 5 s:** a continuous event storm (a huge `git checkout`) cannot starve the rebuild: it fires no
///    later than 5 s after the first uncoalesced event, then re-arms. Both are code constants for now (env knobs are a
///    later nicety).
///  - **Single-flight + dirty flag:** at most one rebuild is queued behind a running one; N events arriving during a
///    rebuild collapse into exactly one follow-up.
///
/// Pure timing logic over an injectable clock and [`Alarm`], so the unit tests drive it with fake time; production
/// passes an alarm that owns one named thread, which also makes rebuilds single-flight structurally (they run on the
/// alarm thread). A failing or panicking `rebuild` is contained and logged: the scheduler keeps serving events.
pub struct RebuildScheduler {
    rebuild: Rebuild,
    clock: MillisClock,
    alarm: Arc<dyn Alarm>,
    /// The handle each alarm action holds, so a pending action does not keep the scheduler alive.
    this: Weak<RebuildScheduler>,
    state: Mutex<SchedulerState>,
}

impl std::fmt::Debug for RebuildScheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RebuildScheduler").finish_non_exhaustive()
    }
}

/// All guarded by the scheduler's lock. Events during a rebuild repopulate `pending` so completion re-arms once.
struct SchedulerState {
    pending: Option<PendingEvents>,
    armed: bool,
    running: bool,
    closed: bool,
}

#[derive(Clone, Copy)]
struct PendingEvents {
    first: i64,
    last: i64,
}

impl RebuildScheduler {
    pub const DEBOUNCE_MILLIS: i64 = 500;
    pub const MAX_LATENCY_MILLIS: i64 = 5_000;

    /// A scheduler on Kotlin's default clock, `System::currentTimeMillis`.
    pub fn new(
        rebuild: impl Fn() -> Result<(), Box<dyn Error + Send + Sync>> + Send + Sync + 'static,
        alarm: Arc<dyn Alarm>,
    ) -> Arc<Self> {
        Self::with_clock(rebuild, current_time_millis, alarm)
    }

    /// Kotlin's `clock` argument: milliseconds, from any source.
    pub fn with_clock(
        rebuild: impl Fn() -> Result<(), Box<dyn Error + Send + Sync>> + Send + Sync + 'static,
        clock: impl Fn() -> i64 + Send + Sync + 'static,
        alarm: Arc<dyn Alarm>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            rebuild: Box::new(rebuild),
            clock: Box::new(clock),
            alarm,
            this: Weak::clone(this),
            state: Mutex::new(SchedulerState {
                pending: None,
                armed: false,
                running: false,
                closed: false,
            }),
        })
    }

    /// Records one watch event: re-arms the trailing debounce, bounded by the 5 s cap. Cheap, any thread.
    // A failed `alarm.after` is returned with the scheduler disarmed, so the next event arms it again.
    // The content watcher's event handler must contain the error: individual file events log it and keep
    // working; full-pass failures reach the worker's catch and mark the root WATCHER_FAILED.
    pub fn schedule(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut state = self.lock();
        if state.closed {
            return Ok(());
        }
        let now = (self.clock)();
        let pending = PendingEvents {
            first: state.pending.map_or(now, |events| events.first),
            last: now,
        };
        state.pending = Some(pending);
        if !state.running {
            self.arm(&mut state, pending, now)?;
        }
        Ok(())
    }

    // An alarm close failure propagates after the scheduler has been marked closed.
    pub fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.lock().closed = true;
        // The default `Alarm::close` does nothing. Close after releasing the lock: an owned alarm thread
        // waits for a running action, which may itself be waiting for this lock.
        self.alarm.close()
    }

    /// Caller holds the lock and pending events exist. One alarm outstanding at a time: re-arming is deadline-checked
    /// in `on_alarm`.
    fn arm(
        &self,
        state: &mut SchedulerState,
        pending: PendingEvents,
        now: i64,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if state.armed {
            return Ok(());
        }
        // Elapsed-time subtraction wraps, as the JVM server's signed 64-bit arithmetic does.
        let delay = Self::deadline(pending).wrapping_sub(now).max(0);
        let this = Weak::clone(&self.this);
        self.alarm.after(
            delay,
            Box::new(move || {
                // `on_alarm` fails only when its re-arm does, and the alarm thread has no caller to return that to.
                if let Some(this) = this.upgrade()
                    && let Err(failure) = this.on_alarm()
                {
                    tracing::warn!(
                        error = %source_chain(&*failure),
                        "could not schedule the next rebuild; the next change schedules it again"
                    );
                }
            }),
        )?;
        // Armed only once the alarm took the action (its action waits for this lock), so a failed `after`
        // leaves the scheduler disarmed and the next event arms it again.
        state.armed = true;
        Ok(())
    }

    /// The fire time of the pending rebuild: debounce-quiet, but never later than the cap after the first event.
    fn deadline(pending: PendingEvents) -> i64 {
        // Deadline addition wraps, as the JVM server's signed 64-bit arithmetic does.
        pending
            .last
            .wrapping_add(Self::DEBOUNCE_MILLIS)
            .min(pending.first.wrapping_add(Self::MAX_LATENCY_MILLIS))
    }

    fn on_alarm(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        {
            let mut state = self.lock();
            state.armed = false;
            if state.closed || state.running {
                return Ok(());
            }
            let Some(pending) = state.pending else {
                return Ok(());
            };
            let now = (self.clock)();
            if now < Self::deadline(pending) {
                // Later events pushed the debounce out; sleep the remainder instead of cancelling.
                return self.arm(&mut state, pending, now);
            }
            state.pending = None;
            state.running = true;
        }
        // Contain and log rebuild errors and panics, then reset `running` so an unwind cannot leave the
        // liveness flag set. This matches the JVM server and does not fix a rebuild that never returns.
        // Out-of-memory and stack-overflow failures abort the process, so they cannot reach the reset.
        match panic::catch_unwind(AssertUnwindSafe(|| (self.rebuild)())) {
            Ok(Ok(())) => {}
            Ok(Err(failure)) => tracing::error!(
                error = %source_chain(&*failure),
                "scheduled rebuild failed; the next change schedules another full pass"
            ),
            Err(payload) => tracing::error!(
                error = %panic_message(payload),
                "scheduled rebuild failed; the next change schedules another full pass"
            ),
        }
        let mut state = self.lock();
        state.running = false;
        // Events that arrived during the run (the dirty flag): exactly one follow-up.
        if !state.closed
            && let Some(pending) = state.pending
        {
            let now = (self.clock)();
            self.arm(&mut state, pending, now)?;
        }
        Ok(())
    }

    // The lock is not reentrant. Under it run only the clock and `Alarm::after`, whose action never runs inline; a
    // rebuild runs with it released, so a rebuild that schedules takes it afresh. A clock or alarm panic poisons it, and
    // the next caller recovers the state.
    fn lock(&self) -> MutexGuard<'_, SchedulerState> {
        super::support::lock_unpoisoned(&self.state)
    }
}

/// Kotlin's `System.currentTimeMillis()`: milliseconds since the Unix epoch.
fn current_time_millis() -> i64 {
    kt::epoch_millis(kt::SystemClock.now())
}

/// A caught panic as an error, for the containment points that treat it as Kotlin treats a RuntimeException. The payload
/// carries only the message; the location is the panic hook's to log.
pub(super) fn panic_message(payload: Box<dyn Any + Send>) -> Box<dyn Error + Send + Sync> {
    let message = super::support::panic_text(&*payload, "a panic without a message");
    format!("panicked: {message}").into()
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    use super::*;
    use crate::root::RootName;
    use crate::service::DiscussionReadFailed;

    /// Deterministic time: alarms are recorded with their due instant and fired in order as the clock advances.
    /// `afters` counts every `after` call; the next `failing_afters` of them fail without recording their action.
    #[derive(Default)]
    struct FakeTime {
        now: AtomicI64,
        alarms: Mutex<Vec<(i64, AlarmAction)>>,
        afters: AtomicUsize,
        failing_afters: AtomicUsize,
    }

    impl FakeTime {
        fn now(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }

        /// Runs `action` (typically a schedule call) with the clock set to `t`, firing anything due first.
        fn at(&self, t: i64, action: impl FnOnce()) {
            self.advance_to(t);
            action();
        }

        /// Walks the clock to `t`, firing every due alarm in due-time order (fired alarms may arm new ones).
        fn advance_to(&self, t: i64) {
            loop {
                // The guard is dropped before the action runs: the action arms through `after`, which locks again.
                let next = {
                    let mut alarms = self.alarms.lock().unwrap();
                    let due = alarms
                        .iter()
                        .enumerate()
                        .filter(|(_, (at, _))| *at <= t)
                        .min_by_key(|(_, (at, _))| *at)
                        .map(|(index, _)| index);
                    due.map(|index| alarms.remove(index))
                };
                let Some((due, action)) = next else { break };
                self.now.fetch_max(due, Ordering::SeqCst);
                action();
            }
            self.now.store(t, Ordering::SeqCst);
        }
    }

    impl Alarm for FakeTime {
        fn after(
            &self,
            delay_millis: i64,
            action: AlarmAction,
        ) -> Result<(), Box<dyn Error + Send + Sync>> {
            self.afters.fetch_add(1, Ordering::SeqCst);
            if self
                .failing_afters
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
            {
                return Err(AlarmRefused(std::io::Error::other("fixture queue full")).into());
            }
            let due = self.now() + delay_millis;
            self.alarms.lock().unwrap().push((due, action));
            Ok(())
        }
    }

    /// A failing `after` with a cause, so a log line can be seen to carry the whole chain.
    #[derive(Debug, thiserror::Error)]
    #[error("fixture alarm failure")]
    struct AlarmRefused(#[source] std::io::Error);

    fn fake_time() -> Arc<FakeTime> {
        Arc::new(FakeTime::default())
    }

    /// A scheduler over `time` whose rebuild counts its runs and then does `rebuild`.
    fn counting(
        time: &Arc<FakeTime>,
        rebuild: impl Fn(usize) -> Result<(), Box<dyn Error + Send + Sync>> + Send + Sync + 'static,
    ) -> (Arc<RebuildScheduler>, Arc<AtomicUsize>) {
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&runs);
        let clock = Arc::clone(time);
        let scheduler = RebuildScheduler::with_clock(
            move || rebuild(counted.fetch_add(1, Ordering::SeqCst) + 1),
            move || clock.now(),
            Arc::clone(time) as Arc<dyn Alarm>,
        );
        (scheduler, runs)
    }

    #[test]
    fn trailing_debounce_nothing_fires_while_events_keep_arriving_one_rebuild_fires_when_the_tree_goes_quiet()
     {
        let time = fake_time();
        let (scheduler, rebuilds) = counting(&time, |_| Ok(()));

        scheduler.schedule().unwrap();
        time.advance_to(499);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 0);
        time.at(499, || scheduler.schedule().unwrap()); // re-arms: quiet starts over
        time.advance_to(998);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 0);
        time.advance_to(999);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 1);
        time.advance_to(60_000); // quiet forever after: nothing else fires
        assert_eq!(rebuilds.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn no_events_no_rebuilds_the_scheduler_is_purely_event_driven() {
        let time = fake_time();
        let (_scheduler, rebuilds) = counting(&time, |_| Ok(()));
        time.advance_to(60_000);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_5s_cap_a_continuous_event_storm_cannot_starve_the_rebuild() {
        let time = fake_time();
        let fire_times = Arc::new(Mutex::new(Vec::new()));
        let (scheduler, _) = {
            let (fire_times, clock) = (Arc::clone(&fire_times), Arc::clone(&time));
            counting(&time, move |_| {
                fire_times.lock().unwrap().push(clock.now());
                Ok(())
            })
        };

        // Events every 100 ms: the 500 ms debounce never goes quiet.
        let mut t = 0;
        while t <= 9_900 {
            time.at(t, || scheduler.schedule().unwrap());
            t += 100;
        }
        time.advance_to(30_000);

        // First fire at the cap (first event at 0 + 5000 ms); the storm re-accumulates from the event at 5000 (it lands
        // just after that fire) and never goes quiet through 9900, so the second fire hits ITS cap too: 5000 + 5000.
        // Never starved, never more often than the cap.
        assert_eq!(*fire_times.lock().unwrap(), [5_000, 10_000]);
    }

    #[test]
    fn single_flight_dirty_flag_n_events_during_a_running_rebuild_collapse_into_exactly_one_follow_up()
     {
        let time = fake_time();
        let slot: Arc<OnceLock<Weak<RebuildScheduler>>> = Arc::default();
        let (scheduler, rebuilds) = {
            let slot = Arc::clone(&slot);
            counting(&time, move |run| {
                // The startup-ordering case: events land while the rebuild is in flight.
                if run == 1 {
                    let scheduler = slot.get().unwrap().upgrade().unwrap();
                    for _ in 0..5 {
                        scheduler.schedule().unwrap();
                    }
                }
                Ok(())
            })
        };
        slot.set(Arc::downgrade(&scheduler)).unwrap();

        scheduler.schedule().unwrap();
        time.advance_to(500);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 1); // the five during-flight events are pending, not yet rebuilt
        time.advance_to(999);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 1); // their debounce runs from the events' own timestamps (t=500)
        time.advance_to(1_000);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 2); // exactly one follow-up
        time.advance_to(60_000);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn close_stops_everything_pending_work_is_dropped_and_later_events_are_ignored() {
        let time = fake_time();
        let (scheduler, rebuilds) = counting(&time, |_| Ok(()));

        scheduler.schedule().unwrap();
        scheduler.close().unwrap();
        scheduler.schedule().unwrap();
        time.advance_to(60_000);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_throwing_rebuild_is_contained_the_scheduler_keeps_serving_the_next_event() {
        let time = fake_time();
        let (scheduler, attempts) = counting(&time, |attempt| {
            // Kotlin's `error(...)`: a translated check, so a panic here.
            if attempt == 1 {
                panic!("rebuild blew up (deliberately)");
            }
            Ok(())
        });

        scheduler.schedule().unwrap();
        time.advance_to(500);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        time.at(1_000, || scheduler.schedule().unwrap());
        time.advance_to(1_500);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    // Not in the Kotlin suite: the `Err` a rebuild returns is contained like the panic above.
    #[test]
    fn a_failing_rebuild_is_contained_and_the_scheduler_keeps_serving_the_next_event() {
        let time = fake_time();
        let (scheduler, attempts) = counting(&time, |attempt| {
            if attempt == 1 {
                return Err("rebuild failed (deliberately)".into());
            }
            Ok(())
        });

        scheduler.schedule().unwrap();
        time.advance_to(500);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        time.at(1_000, || scheduler.schedule().unwrap());
        time.advance_to(1_500);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    /// An alarm that records its calls and fails its `close`.
    #[derive(Default)]
    struct ScriptedAlarm {
        afters: AtomicUsize,
        closes: AtomicUsize,
    }

    impl Alarm for ScriptedAlarm {
        fn after(&self, _: i64, _: AlarmAction) -> Result<(), Box<dyn Error + Send + Sync>> {
            self.afters.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Err("fixture close failure".into())
        }
    }

    // Not in the Kotlin suite: `close` reaches an alarm that has a close of its own, after the scheduler is closed, and
    // passes its failure on.
    #[test]
    fn close_closes_the_alarm_after_the_scheduler_and_returns_its_failure() {
        let alarm = Arc::new(ScriptedAlarm::default());
        let scheduler =
            RebuildScheduler::with_clock(|| Ok(()), || 0, Arc::clone(&alarm) as Arc<dyn Alarm>);

        let failure = scheduler.close().unwrap_err();
        scheduler.schedule().unwrap();

        assert_eq!(failure.to_string(), "fixture close failure");
        assert_eq!(alarm.closes.load(Ordering::SeqCst), 1);
        assert_eq!(alarm.afters.load(Ordering::SeqCst), 0);
    }

    /// Records this module's WARN events on the current thread as `(message, error)`.
    #[derive(Clone, Default)]
    struct Warnings(Arc<Mutex<Vec<(String, String)>>>);

    #[derive(Default)]
    struct Fields {
        message: String,
        error: String,
    }

    impl tracing::field::Visit for Fields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            match field.name() {
                "message" => self.message = format!("{value:?}"),
                "error" => self.error = format!("{value:?}"),
                _ => {}
            }
        }
    }

    impl tracing::Subscriber for Warnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() == tracing::Level::WARN
                && metadata.target().ends_with("rebuild_scheduler")
        }
        // Parallel tests hit the same callsite without a subscriber; never cache their `never` interest.
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::sometimes()
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = Fields::default();
            event.record(&mut fields);
            self.0.lock().unwrap().push((fields.message, fields.error));
        }
    }

    /// The WARN events `action` logs on this thread. Fake alarms fire on the calling thread, so this sees them.
    fn warnings_during(action: impl FnOnce()) -> Vec<(String, String)> {
        let warnings = Warnings::default();
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let _interest_guard = tracing::Dispatch::new(warnings.clone());
        tracing::subscriber::with_default(warnings.clone(), action);
        std::mem::take(&mut *warnings.0.lock().unwrap())
    }

    fn rearm_warning() -> (String, String) {
        (
            "could not schedule the next rebuild; the next change schedules it again".to_owned(),
            "fixture alarm failure: fixture queue full".to_owned(),
        )
    }

    // Not in the Kotlin suite, where a failed `alarm.after` leaves the scheduler armed for good: here `schedule`
    // returns the failure, the scheduler disarms, and the next event arms it again.
    #[test]
    fn a_failed_alarm_is_returned_from_schedule_and_the_next_event_arms_again() {
        let time = fake_time();
        let (scheduler, rebuilds) = counting(&time, |_| Ok(()));
        time.failing_afters.store(1, Ordering::SeqCst);

        let mut failure = None;
        let warnings = warnings_during(|| failure = scheduler.schedule().err());
        assert_eq!(failure.unwrap().to_string(), "fixture alarm failure");
        // The caller gets the failure, so nothing logs it a second time.
        assert!(warnings.is_empty(), "{warnings:?}");
        time.at(1_000, || scheduler.schedule().unwrap());
        scheduler.schedule().unwrap(); // armed again: no third `after`
        assert_eq!(time.afters.load(Ordering::SeqCst), 2);
        time.advance_to(1_499);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 0);
        time.advance_to(1_500);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 1);
    }

    // Not in the Kotlin suite: the re-arm after later events pushed the debounce out fails on the alarm thread, where
    // nothing can return it, so it is logged; the next event arms again.
    #[test]
    fn a_failed_re_arm_from_the_alarm_is_logged_and_the_next_event_arms_again() {
        let time = fake_time();
        let (scheduler, rebuilds) = counting(&time, |_| Ok(()));

        scheduler.schedule().unwrap();
        time.at(499, || scheduler.schedule().unwrap()); // the alarm due at 500 must re-arm for 999
        time.failing_afters.store(1, Ordering::SeqCst);
        let warnings = warnings_during(|| time.advance_to(500));

        assert_eq!(warnings, [rearm_warning()]);
        assert_eq!(time.afters.load(Ordering::SeqCst), 2);
        time.at(600, || scheduler.schedule().unwrap());
        assert_eq!(time.afters.load(Ordering::SeqCst), 3);
        time.advance_to(1_099);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 0);
        time.advance_to(1_100);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 1);
    }

    // Not in the Kotlin suite: the follow-up arm for events that landed during a rebuild fails on the alarm thread, is
    // logged, and the next event arms again.
    #[test]
    fn a_failed_follow_up_arm_after_a_rebuild_is_logged_and_the_next_event_arms_again() {
        let time = fake_time();
        let slot: Arc<OnceLock<Weak<RebuildScheduler>>> = Arc::default();
        let (scheduler, rebuilds) = {
            let (slot, alarm) = (Arc::clone(&slot), Arc::clone(&time));
            counting(&time, move |run| {
                if run == 1 {
                    slot.get().unwrap().upgrade().unwrap().schedule().unwrap();
                    alarm.failing_afters.store(1, Ordering::SeqCst);
                }
                Ok(())
            })
        };
        slot.set(Arc::downgrade(&scheduler)).unwrap();

        scheduler.schedule().unwrap();
        let warnings = warnings_during(|| time.advance_to(500));

        assert_eq!(rebuilds.load(Ordering::SeqCst), 1);
        assert_eq!(warnings, [rearm_warning()]);
        assert_eq!(time.afters.load(Ordering::SeqCst), 2);
        // The event during the rebuild (t=500) stays pending: the deadline is min(2000 + 500, 500 + 5000).
        time.at(2_000, || scheduler.schedule().unwrap());
        assert_eq!(time.afters.load(Ordering::SeqCst), 3);
        time.advance_to(2_499);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 1);
        time.advance_to(2_500);
        assert_eq!(rebuilds.load(Ordering::SeqCst), 2);
    }

    // Not in the Kotlin suite: the log text of a contained failure carries every cause.
    #[test]
    fn the_source_chain_names_every_cause_in_order() {
        let failure = DiscussionReadFailed::with_cause(
            RootName::PRIMARY,
            "marker failed",
            std::io::Error::other("disk I/O error"),
        );
        assert_eq!(
            source_chain(&failure),
            "discussion read failed for root docs: marker failed: disk I/O error"
        );
        assert_eq!(
            source_chain(&*Box::<dyn Error + Send + Sync>::from("alone")),
            "alone"
        );
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_panic_message_keeps_a_str_or_string_payload() {
        let text = panic::catch_unwind(|| panic!("static text")).unwrap_err();
        let formatted = panic::catch_unwind(|| panic!("formatted {}", 7)).unwrap_err();
        let other = panic::catch_unwind(|| panic::panic_any(7_u8)).unwrap_err();
        assert_eq!(panic_message(text).to_string(), "panicked: static text");
        assert_eq!(
            panic_message(formatted).to_string(),
            "panicked: formatted 7"
        );
        assert_eq!(
            panic_message(other).to_string(),
            "panicked: a panic without a message"
        );
    }

    // Not in the Kotlin suite: the default clock is the wall clock in milliseconds.
    #[test]
    fn the_default_clock_reads_the_wall_clock_in_milliseconds() {
        let before = time::OffsetDateTime::now_utc().unix_timestamp() * 1_000;
        let now = current_time_millis();
        let after = time::OffsetDateTime::now_utc().unix_timestamp() * 1_000 + 1_000;
        assert!(
            (before..=after).contains(&now),
            "{before} <= {now} <= {after}"
        );
    }
}
