//! Port of `server/src/main/kotlin/com/plainbase/domain/service/RebuildScheduler.kt`.

use std::any::Any;
use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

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

/// All guarded by the scheduler's lock. `first_event_at == None` means nothing is pending; while a rebuild is running it
/// doubles as the dirty flag: events during the run repopulate it, and rebuild completion re-arms exactly once.
struct SchedulerState {
    first_event_at: Option<i64>,
    last_event_at: i64,
    armed: bool,
    running: bool,
    closed: bool,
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
                first_event_at: None,
                last_event_at: 0,
                armed: false,
                running: false,
                closed: false,
            }),
        })
    }

    /// Records one watch event: re-arms the trailing debounce, bounded by the 5 s cap. Cheap, any thread.
    // hazard 11: Kotlin throws a failed `alarm.after` out of `schedule`, and leaves `armed` set, so no later event arms
    // the alarm again; both are kept. Its one caller is the content watcher's `onChange` (Application.kt:395). A file
    // event's call is contained per event (FileWatcher.kt:393-398: logged, and the worker goes on); the full-pass calls
    // at FileWatcher.kt:334 and :422 escape to the worker's catch (:349-356), which marks the root WATCHER_FAILED
    // (Application.kt:396-398). The caller of this port must contain the `Err` likewise, not `expect` it.
    pub fn schedule(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        // hazard 12: Kotlin `synchronized(lock)` (RebuildScheduler.kt:47); see `lock`.
        let mut state = self.lock();
        if state.closed {
            return Ok(());
        }
        let now = (self.clock)();
        if state.first_event_at.is_none() {
            state.first_event_at = Some(now);
        }
        state.last_event_at = now;
        if !state.running {
            self.arm(&mut state, now)?;
        }
        Ok(())
    }

    // hazard 11: Kotlin's `close` throws whatever the alarm's `close` throws, after marking the scheduler closed.
    pub fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        // hazard 12: Kotlin `synchronized(lock)` (RebuildScheduler.kt:57).
        self.lock().closed = true;
        // hazard 13: Kotlin's `(alarm as? AutoCloseable)?.close()` is a type test; `Alarm::close` defaults to doing
        // nothing. It runs after the lock is released, as in Kotlin: an owned alarm thread's close waits for a running
        // action, which may be waiting for the lock.
        self.alarm.close()
    }

    /// Caller holds the lock and pending events exist. One alarm outstanding at a time: re-arming is deadline-checked
    /// in `on_alarm`.
    fn arm(
        &self,
        state: &mut SchedulerState,
        now: i64,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if state.armed {
            return Ok(());
        }
        state.armed = true;
        // hazard 14: Kotlin `Long` subtraction wraps.
        let delay = Self::deadline(state).wrapping_sub(now).max(0);
        let this = Weak::clone(&self.this);
        self.alarm.after(
            delay,
            Box::new(move || {
                if let Some(this) = this.upgrade() {
                    // hazard 11: Kotlin throws a failed re-arm out of `onAlarm` into the alarm, whose scheduled
                    // executor keeps it in a future nothing reads; it is dropped here the same way.
                    let _ = this.on_alarm();
                }
            }),
        )
    }

    /// The fire time of the pending rebuild: debounce-quiet, but never later than the cap after the first event.
    // hazard 11: Kotlin's `checkNotNull` throws IllegalStateException (RebuildScheduler.kt:69). Every `arm` runs with an
    // event pending (`schedule` records one first, `on_alarm` checks), so the panic marks a bug.
    fn deadline(state: &SchedulerState) -> i64 {
        let first = state.first_event_at.expect("Required value was null.");
        // hazard 14: Kotlin `Long` addition wraps.
        state
            .last_event_at
            .wrapping_add(Self::DEBOUNCE_MILLIS)
            .min(first.wrapping_add(Self::MAX_LATENCY_MILLIS))
    }

    fn on_alarm(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        {
            // hazard 12: Kotlin `synchronized(lock)` (RebuildScheduler.kt:72).
            let mut state = self.lock();
            state.armed = false;
            if state.closed || state.running || state.first_event_at.is_none() {
                return Ok(());
            }
            let now = (self.clock)();
            if now < Self::deadline(&state) {
                // Later events pushed the debounce out; sleep the remainder instead of cancelling.
                return self.arm(&mut state, now);
            }
            state.first_event_at = None;
            state.running = true;
        }
        // hazard 11: Kotlin's `runCatching` (RebuildScheduler.kt:84) contains any exception from `rebuild`, logs it (:89)
        // and resets `running` (:91-95). The rebuild runs under `catch_unwind` because `running` is a liveness flag: a
        // panic stands for a Kotlin RuntimeException, so it is contained the same way, and the reset below is straight
        // line. This is parity, not a fix for the production rebuild wedge. Kotlin's rethrow of a JVM `Error` (:87),
        // which skips the reset, has no Rust counterpart: an out-of-memory or stack overflow aborts the process.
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
        // D5: RebuildScheduler.kt:88 interruption arm not ported
        // hazard 12: Kotlin restores the thread's interrupt flag there (:88); Rust threads have none.
        // hazard 12: Kotlin `synchronized(lock)` (RebuildScheduler.kt:91).
        let mut state = self.lock();
        state.running = false;
        // Events that arrived during the run (the dirty flag): exactly one follow-up.
        if !state.closed && state.first_event_at.is_some() {
            let now = (self.clock)();
            self.arm(&mut state, now)?;
        }
        Ok(())
    }

    // hazard 12: Kotlin's `synchronized(lock)` monitor is reentrant; this `Mutex` is not, so nothing may take it twice on
    // one thread. Under it run only the clock and `Alarm::after`, whose action never runs inline. `rebuild` runs with the
    // lock released, so a rebuild that calls `schedule` (events landing while it runs) takes it afresh. A poisoned lock (a
    // panicking clock or alarm) recovers with `into_inner`, as a Kotlin monitor is released by a throw.
    fn lock(&self) -> MutexGuard<'_, SchedulerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Kotlin's `System.currentTimeMillis()`: milliseconds since the Unix epoch.
fn current_time_millis() -> i64 {
    let millis = kt::SystemClock
        .now()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000);
    i64::try_from(millis).expect("the wall clock fits a Long of milliseconds")
}

/// `error` and every `source()` below it, joined by `: `, for a log line at a containment point: a Kotlin logger given the
/// throwable prints the whole cause chain.
pub(super) fn source_chain(error: &(dyn Error + 'static)) -> String {
    std::iter::successors(Some(error), |&error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// A caught panic as an error, for the containment points that treat it as Kotlin treats a RuntimeException. The payload
/// carries only the message; the location is the panic hook's to log.
pub(super) fn panic_message(payload: Box<dyn Any + Send>) -> Box<dyn Error + Send + Sync> {
    let message = match payload.downcast::<String>() {
        Ok(text) => *text,
        Err(payload) => payload.downcast_ref::<&str>().map_or_else(
            || "a panic without a message".to_owned(),
            |text| (*text).to_owned(),
        ),
    };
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
    #[derive(Default)]
    struct FakeTime {
        now: AtomicI64,
        alarms: Mutex<Vec<(i64, AlarmAction)>>,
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
            let due = self.now() + delay_millis;
            self.alarms.lock().unwrap().push((due, action));
            Ok(())
        }
    }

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

    /// An alarm that records its calls, fails its first `after` when told to, and fails its `close`.
    #[derive(Default)]
    struct ScriptedAlarm {
        afters: AtomicUsize,
        fail_after: bool,
        closes: AtomicUsize,
    }

    impl Alarm for ScriptedAlarm {
        fn after(&self, _: i64, _: AlarmAction) -> Result<(), Box<dyn Error + Send + Sync>> {
            self.afters.fetch_add(1, Ordering::SeqCst);
            if self.fail_after {
                return Err("fixture alarm failure".into());
            }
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

    // Not in the Kotlin suite: a failed `alarm.after` leaves `schedule`, and `armed` stays set, so a later event does not
    // call the alarm again. Kotlin does the same (RebuildScheduler.kt:62-66).
    #[test]
    fn a_failed_alarm_is_returned_from_schedule_and_leaves_the_scheduler_armed() {
        let alarm = Arc::new(ScriptedAlarm {
            fail_after: true,
            ..ScriptedAlarm::default()
        });
        let scheduler =
            RebuildScheduler::with_clock(|| Ok(()), || 0, Arc::clone(&alarm) as Arc<dyn Alarm>);

        let failure = scheduler.schedule().unwrap_err();
        scheduler.schedule().unwrap();

        assert_eq!(failure.to_string(), "fixture alarm failure");
        assert_eq!(alarm.afters.load(Ordering::SeqCst), 1);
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
