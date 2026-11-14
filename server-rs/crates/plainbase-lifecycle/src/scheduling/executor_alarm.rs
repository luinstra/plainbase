//! Port of `server/src/main/kotlin/com/plainbase/frameworks/scheduling/ExecutorAlarm.kt`.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use plainbase_domain::service::{Alarm, AlarmAction};

use crate::CompletionWait;

/// Refusals and cleanup failures returned through the alarm port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutorAlarmError {
    Closed,
    InvalidGrace,
    ConfigureClosed,
    DeadlineOutOfRange,
    JoinCurrentThread,
    WorkerPanicked,
    GraceCallbackPanicked,
}

impl fmt::Display for ExecutorAlarmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "cannot schedule an action on a closed alarm",
            Self::InvalidGrace => "graceMillis must be positive",
            Self::ConfigureClosed => "cannot configure a closed alarm",
            Self::DeadlineOutOfRange => "alarm deadline is out of range",
            Self::JoinCurrentThread => "cannot join the alarm from its own thread",
            Self::WorkerPanicked => "alarm worker panicked",
            Self::GraceCallbackPanicked => "alarm grace callback panicked",
        })
    }
}

impl Error for ExecutorAlarmError {}

struct Scheduled {
    deadline: Instant,
    action: AlarmAction,
}

struct State {
    closed: bool,
    terminated: bool,
    queue: VecDeque<Scheduled>,
    shutdown_grace_millis: i64,
    on_grace_exhausted: Arc<dyn Fn() + Send + Sync>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A prior panic must not prevent required shutdown or later timer actions.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One named timer thread, owned and closed by its scheduler.
///
/// The default label preserves rebuild diagnostics; other owners supply their own name so
/// a thread dump identifies the work. Owners explicitly close and join it; dropping only requests shutdown.
pub struct ExecutorAlarm {
    thread_name: String,
    shared: Arc<Shared>,
    worker_id: ThreadId,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for ExecutorAlarm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecutorAlarm")
            .field("thread_name", &self.thread_name)
            .finish_non_exhaustive()
    }
}

impl ExecutorAlarm {
    /// Forecast for two default grace waits; close can wait longer for actual termination.
    pub const CLOSE_BOUND_MILLIS: i64 = 60_000;

    pub fn new() -> std::io::Result<Self> {
        Self::with_thread_name("plainbase-rebuild-scheduler")
    }

    pub fn with_thread_name(thread_name: impl Into<String>) -> std::io::Result<Self> {
        let thread_name = thread_name.into();
        if thread_name.contains('\0') {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "thread name may not contain interior null bytes",
            ));
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                closed: false,
                terminated: false,
                queue: VecDeque::new(),
                shutdown_grace_millis: Self::CLOSE_BOUND_MILLIS / 2,
                on_grace_exhausted: Arc::new(|| {}),
            }),
            changed: Condvar::new(),
        });
        let worker_state = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name(thread_name.clone())
            .spawn(move || run(&worker_state))?;
        Ok(Self {
            thread_name,
            shared,
            worker_id: worker.thread().id(),
            worker: Mutex::new(Some(worker)),
        })
    }

    /// Configure before the close thread starts. Invalid or closed configurations return errors.
    pub fn configure_shutdown_wait_for_test(
        &self,
        grace_millis: i64,
        on_grace_exhausted: impl Fn() + Send + Sync + 'static,
    ) -> Result<(), ExecutorAlarmError> {
        if grace_millis <= 0 {
            return Err(ExecutorAlarmError::InvalidGrace);
        }
        let mut state = self.shared.lock();
        if state.closed {
            return Err(ExecutorAlarmError::ConfigureClosed);
        }
        state.shutdown_grace_millis = grace_millis;
        state.on_grace_exhausted = Arc::new(on_grace_exhausted);
        Ok(())
    }

    #[must_use]
    pub fn is_terminated_for_test(&self) -> bool {
        self.shared.lock().terminated
    }

    fn stop(&self) -> VecDeque<Scheduled> {
        let mut state = self.shared.lock();
        state.closed = true;
        let queued = std::mem::take(&mut state.queue);
        self.shared.changed.notify_all();
        queued
    }

    /// Retains each grace threshold, then waits for actual worker termination.
    fn await_terminated(&self, grace_millis: i64) -> Result<bool, ExecutorAlarmError> {
        let deadline = deadline_after(grace_millis)?;
        Ok(CompletionWait::await_until(
            deadline,
            &self.shared.state,
            &self.shared.changed,
            |state| state.terminated,
            || {},
            CompletionWait::WAIT_SLICE_MILLIS,
        ))
    }
}

impl Alarm for ExecutorAlarm {
    fn after(
        &self,
        delay_millis: i64,
        action: AlarmAction,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let deadline = deadline_after(delay_millis)?;
        let mut state = self.shared.lock();
        if state.closed {
            return Err(ExecutorAlarmError::Closed.into());
        }
        // Equal deadlines retain submission order, as on the JVM scheduled executor.
        let index = state
            .queue
            .partition_point(|task| task.deadline <= deadline);
        state.queue.insert(index, Scheduled { deadline, action });
        self.shared.changed.notify_all();
        Ok(())
    }

    fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        // Captured values can have destructors that call the alarm; never drop them under its lock.
        drop(self.stop());
        let (grace_millis, callback) = {
            let state = self.shared.lock();
            (
                state.shutdown_grace_millis,
                Arc::clone(&state.on_grace_exhausted),
            )
        };
        if thread::current().id() == self.worker_id {
            return Err(ExecutorAlarmError::JoinCurrentThread.into());
        }

        // Nothing in the Rust server interrupts threads. A running action finishes before we join;
        // only queued actions are discarded, and grace expiry never permits abandoning a worker.
        let wait_result = (|| -> Result<(), ExecutorAlarmError> {
            if self.await_terminated(grace_millis)? || self.await_terminated(grace_millis)? {
                return Ok(());
            }
            let duration = format_duration(grace_millis.wrapping_mul(2));
            tracing::warn!(
                "{} did not terminate within {duration} of shutdown; waiting for the scheduled action to finish",
                self.thread_name
            );
            // Completion can win while the warning is delivered, before the required wait begins.
            let terminated = self.shared.lock().terminated;
            if !terminated && catch_unwind(AssertUnwindSafe(|| callback())).is_err() {
                return Err(ExecutorAlarmError::GraceCallbackPanicked);
            }
            Ok(())
        })();
        // Even a diagnostic failure cannot let cleanup proceed while the action is still running.
        CompletionWait::await_forever(
            &self.shared.state,
            &self.shared.changed,
            |state| state.terminated,
            || {},
        );
        // Keep this guard until join completes so simultaneous closers all observe an actual join.
        let mut worker = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        let join_result = match worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| ExecutorAlarmError::WorkerPanicked),
            None => Ok(()),
        };
        join_result?;
        Ok(wait_result?)
    }
}

impl Drop for ExecutorAlarm {
    fn drop(&mut self) {
        // A destructor must not wait for an arbitrary running action; owners drain through close.
        drop(self.stop());
    }
}

fn run(shared: &Shared) {
    let _completion = WorkerCompletion(shared);
    loop {
        let action = {
            let mut state = shared.lock();
            loop {
                if state.closed {
                    return;
                }
                if let Some(task) = state.queue.front() {
                    let remaining = task.deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        if let Some(task) = state.queue.pop_front() {
                            break task.action;
                        }
                    } else {
                        let (next, _) = shared
                            .changed
                            .wait_timeout(state, remaining)
                            .unwrap_or_else(PoisonError::into_inner);
                        state = next;
                    }
                } else {
                    state = shared
                        .changed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        };
        // The JVM executor records a throwing action in its discarded future and runs later actions.
        // Run outside the queue lock: scheduled actions may schedule more work on this same alarm.
        let _ = catch_unwind(AssertUnwindSafe(action));
    }
}

struct WorkerCompletion<'a>(&'a Shared);

impl Drop for WorkerCompletion<'_> {
    fn drop(&mut self) {
        // Publish exit even if an unexpected worker panic occurs, so close can join and report it.
        let mut state = self.0.lock();
        state.closed = true;
        state.terminated = true;
        self.0.changed.notify_all();
    }
}

fn delay_duration(millis: i64) -> Duration {
    // JVM scheduling treats negative delays as immediate and saturates millisecond-to-nanosecond conversion.
    Duration::from_nanos(millis.max(0).saturating_mul(1_000_000) as u64)
}

fn deadline_after(millis: i64) -> Result<Instant, ExecutorAlarmError> {
    Instant::now()
        .checked_add(delay_duration(millis))
        .ok_or(ExecutorAlarmError::DeadlineOutOfRange)
}

fn format_duration(millis: i64) -> String {
    if millis % 1_000 == 0 {
        format!("{}s", millis / 1_000)
    } else {
        format!("{millis}ms")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);
    // Warning tests share a callsite; keep scoped subscriber registration deterministic.
    static WARNING_TEST: Mutex<()> = Mutex::new(());

    struct Release(Option<Sender<()>>);

    impl Drop for Release {
        fn drop(&mut self) {
            if let Some(release) = self.0.take() {
                let _ = release.send(());
            }
        }
    }

    fn hold_action(alarm: &ExecutorAlarm) -> (Release, Receiver<()>) {
        let (entered_tx, entered) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let (ended_tx, ended) = mpsc::channel();
        alarm
            .after(
                0,
                Box::new(move || {
                    let _ = entered_tx.send(());
                    let _ = released.recv_timeout(TEST_TIMEOUT);
                    let _ = ended_tx.send(());
                }),
            )
            .unwrap();
        let release = Release(Some(release));
        entered.recv_timeout(TEST_TIMEOUT).unwrap();
        (release, ended)
    }

    #[derive(Clone)]
    struct Capture(Sender<(Level, String)>, Option<Arc<dyn Fn() + Send + Sync>>);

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
            let _ = self.0.send((*event.metadata().level(), message.0));
            if let Some(on_event) = &self.1 {
                on_event();
            }
        }
    }

    #[test]
    fn deadline_order_on_one_named_thread() {
        let alarm = ExecutorAlarm::with_thread_name("plainbase-alarm-order").unwrap();
        let (release, ended) = hold_action(&alarm);
        let (events, received) = mpsc::channel();
        let started = Instant::now();
        let submit = |delay, label| {
            let events = events.clone();
            alarm
                .after(
                    delay,
                    Box::new(move || {
                        let current = thread::current();
                        let _ = events.send((
                            label,
                            current.id(),
                            current.name().map(str::to_owned),
                            Instant::now(),
                        ));
                    }),
                )
                .unwrap();
        };
        submit(80, "last");
        submit(0, "first");
        submit(20, "middle");
        drop(release);
        ended.recv_timeout(TEST_TIMEOUT).unwrap();
        let first = received.recv_timeout(TEST_TIMEOUT).unwrap();
        let middle = received.recv_timeout(TEST_TIMEOUT).unwrap();
        let last = received.recv_timeout(TEST_TIMEOUT).unwrap();
        assert_eq!(first.0, "first");
        assert_eq!(middle.0, "middle");
        assert_eq!(last.0, "last");
        assert_eq!(first.1, alarm.worker_id);
        assert_eq!(middle.1, alarm.worker_id);
        assert_eq!(last.1, alarm.worker_id);
        assert_ne!(first.1, thread::current().id());
        assert_eq!(first.2.as_deref(), Some("plainbase-alarm-order"));
        assert_eq!(middle.2, first.2);
        assert_eq!(last.2, first.2);
        assert!(middle.3.duration_since(started) >= Duration::from_millis(20));
        assert!(last.3.duration_since(started) >= Duration::from_millis(80));
        alarm.close().unwrap();
    }

    #[test]
    fn an_earlier_deadline_wakes_a_worker_waiting_for_a_distant_action() {
        let alarm = ExecutorAlarm::new().unwrap();
        let (sent, received) = mpsc::channel();
        alarm.after(i64::MAX, Box::new(|| {})).unwrap();
        alarm
            .after(
                0,
                Box::new(move || {
                    let _ = sent.send(());
                }),
            )
            .unwrap();
        received.recv_timeout(TEST_TIMEOUT).unwrap();
        alarm.close().unwrap();
    }

    #[test]
    fn a_panicking_action_does_not_stop_later_actions() {
        let alarm = ExecutorAlarm::new().unwrap();
        let (sent, received) = mpsc::channel();
        alarm
            .after(0, Box::new(|| panic!("action failed")))
            .unwrap();
        alarm
            .after(
                -1,
                Box::new(move || {
                    let _ = sent.send(thread::current().name().map(str::to_owned));
                }),
            )
            .unwrap();
        assert_eq!(
            received.recv_timeout(TEST_TIMEOUT).unwrap().as_deref(),
            Some("plainbase-rebuild-scheduler")
        );
        alarm.close().unwrap();
        assert!(alarm.is_terminated_for_test());
    }

    #[test]
    fn actions_can_schedule_more_actions_without_holding_the_queue_lock() {
        let alarm = Arc::new(ExecutorAlarm::new().unwrap());
        let nested = Arc::clone(&alarm);
        let (sent, received) = mpsc::channel();
        alarm
            .after(
                0,
                Box::new(move || {
                    let result = nested.after(
                        0,
                        Box::new(move || {
                            let _ = sent.send(());
                        }),
                    );
                    assert!(result.is_ok());
                }),
            )
            .unwrap();
        received.recv_timeout(TEST_TIMEOUT).unwrap();
        alarm.close().unwrap();
    }

    #[test]
    fn close_drops_queued_actions_joins_a_running_one_and_warns_after_both_graces() {
        let _warning_test = WARNING_TEST.lock().unwrap_or_else(PoisonError::into_inner);
        let alarm = Arc::new(ExecutorAlarm::with_thread_name("plainbase-alarm-close").unwrap());
        let (grace_tx, grace) = mpsc::channel();
        alarm
            .configure_shutdown_wait_for_test(10, move || {
                let _ = grace_tx.send(Instant::now());
            })
            .unwrap();
        let (release, ended) = hold_action(&alarm);
        let (queued_tx, queued) = mpsc::channel();
        let discarded = Release(Some(queued_tx));
        let (ran_tx, ran) = mpsc::channel();
        alarm
            .after(
                0,
                Box::new(move || {
                    let _ = ran_tx.send(());
                    drop(discarded);
                }),
            )
            .unwrap();
        let (logs_tx, logs) = mpsc::channel();
        let (closed_tx, closed) = mpsc::channel();
        let closing = Arc::clone(&alarm);
        let started = Instant::now();
        let closer = thread::spawn(move || {
            // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
            let _interest_guard = tracing::Dispatch::new(Capture(logs_tx.clone(), None));
            tracing::subscriber::with_default(Capture(logs_tx, None), || {
                let result = closing.close();
                let _ = closed_tx.send(result);
            });
        });
        queued.recv_timeout(TEST_TIMEOUT).unwrap();
        assert!(matches!(
            ran.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        let exhausted_at = grace.recv_timeout(TEST_TIMEOUT).unwrap();
        assert!(exhausted_at.duration_since(started) >= Duration::from_millis(20));
        assert!(!alarm.is_terminated_for_test());
        assert!(alarm.after(0, Box::new(|| {})).is_err());
        let before_release = closed.recv_timeout(Duration::from_millis(30));
        let warnings_before_release: Vec<_> = logs.try_iter().collect();
        drop(release);
        ended.recv_timeout(TEST_TIMEOUT).unwrap();
        closer.join().unwrap();
        assert!(matches!(before_release, Err(RecvTimeoutError::Timeout)));
        closed.recv_timeout(TEST_TIMEOUT).unwrap().unwrap();
        assert!(alarm.is_terminated_for_test());
        assert!(alarm.worker.lock().unwrap().is_none());
        assert!(matches!(grace.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert_eq!(warnings_before_release.len(), 1);
        let (level, message) = &warnings_before_release[0];
        assert_eq!(*level, Level::WARN);
        assert_eq!(
            message.as_str(),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/alarm/shutdown-warning.log"
            ))
            .trim_end_matches('\n')
        );
        assert!(logs.try_recv().is_err());
        alarm.close().unwrap();
    }

    #[test]
    fn default_shutdown_grace_is_thirty_seconds() {
        let values: Vec<i64> = include_str!("../../tests/fixtures/alarm/default-grace.tsv")
            .lines()
            .skip(1)
            .map(|line| line.parse().unwrap())
            .collect();
        assert_eq!(values.len(), 1);
        let alarm = ExecutorAlarm::new().unwrap();
        assert_eq!(alarm.shared.lock().shutdown_grace_millis, values[0]);
        alarm.close().unwrap();
    }

    #[test]
    fn termination_during_warning_skips_the_grace_callback() {
        let _warning_test = WARNING_TEST.lock().unwrap_or_else(PoisonError::into_inner);
        let alarm = ExecutorAlarm::new().unwrap();
        let (callback_tx, callback) = mpsc::channel();
        alarm
            .configure_shutdown_wait_for_test(1, move || {
                let _ = callback_tx.send(());
            })
            .unwrap();
        let (release, ended) = hold_action(&alarm);
        let shared = Arc::clone(&alarm.shared);
        let release = Mutex::new(Some(release));
        let (logs_tx, logs) = mpsc::channel();
        let capture = Capture(
            logs_tx,
            Some(Arc::new(move || {
                drop(release.lock().unwrap().take());
                assert!(CompletionWait::await_until(
                    Instant::now() + TEST_TIMEOUT,
                    &shared.state,
                    &shared.changed,
                    |state| state.terminated,
                    || {},
                    CompletionWait::WAIT_SLICE_MILLIS,
                ));
            })),
        );
        let interest_guard = tracing::Dispatch::new(capture.clone());
        tracing::subscriber::with_default(capture, || alarm.close().unwrap());
        drop(interest_guard);
        ended.recv_timeout(TEST_TIMEOUT).unwrap();
        assert_eq!(logs.try_iter().count(), 1);
        assert!(matches!(
            callback.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        assert!(alarm.worker.lock().unwrap().is_none());
    }

    #[test]
    fn dropping_an_owner_does_not_wait_for_a_running_action() {
        let alarm = ExecutorAlarm::new().unwrap();
        let shared = Arc::clone(&alarm.shared);
        let (release, ended) = hold_action(&alarm);
        let (dropped_tx, dropped) = mpsc::channel();
        let owner = thread::spawn(move || {
            drop(alarm);
            let _ = dropped_tx.send(());
        });
        let before_release = dropped.recv_timeout(Duration::from_millis(100));
        let terminated_before_release = shared.lock().terminated;
        drop(release);
        ended.recv_timeout(TEST_TIMEOUT).unwrap();
        owner.join().unwrap();
        assert!(before_release.is_ok(), "Drop waited for the running action");
        assert!(!terminated_before_release);
        assert!(CompletionWait::await_until(
            Instant::now() + TEST_TIMEOUT,
            &shared.state,
            &shared.changed,
            |state| state.terminated,
            || {},
            CompletionWait::WAIT_SLICE_MILLIS,
        ));
        assert!(shared.lock().closed);
    }

    #[test]
    fn closed_alarm_and_invalid_graces_return_typed_errors() {
        let alarm = ExecutorAlarm::new().unwrap();
        assert_eq!(ExecutorAlarm::CLOSE_BOUND_MILLIS, 60_000);
        assert_eq!(
            alarm.configure_shutdown_wait_for_test(0, || {}),
            Err(ExecutorAlarmError::InvalidGrace)
        );
        assert_eq!(
            alarm.configure_shutdown_wait_for_test(-1, || {}),
            Err(ExecutorAlarmError::InvalidGrace)
        );
        alarm.close().unwrap();
        let failure = alarm.after(0, Box::new(|| {})).unwrap_err();
        assert_eq!(failure.downcast_ref(), Some(&ExecutorAlarmError::Closed));
        assert_eq!(
            alarm.configure_shutdown_wait_for_test(1, || {}),
            Err(ExecutorAlarmError::ConfigureClosed)
        );
        alarm.close().unwrap();
        assert!(alarm.is_terminated_for_test());
        assert!(ExecutorAlarm::with_thread_name("bad\0name").is_err());
    }

    #[test]
    fn a_panicking_grace_callback_still_joins_the_worker_before_returning_its_error() {
        let _warning_test = WARNING_TEST.lock().unwrap_or_else(PoisonError::into_inner);
        let alarm = Arc::new(ExecutorAlarm::new().unwrap());
        let (grace_tx, grace) = mpsc::channel();
        alarm
            .configure_shutdown_wait_for_test(1, move || {
                let _ = grace_tx.send(());
                panic!("diagnostic failure");
            })
            .unwrap();
        let (release, ended) = hold_action(&alarm);
        let (closed_tx, closed) = mpsc::channel();
        let closing = Arc::clone(&alarm);
        let closer = thread::spawn(move || drop(closed_tx.send(closing.close())));
        grace.recv_timeout(TEST_TIMEOUT).unwrap();
        let before_release = closed.recv_timeout(Duration::from_millis(20));
        drop(release);
        ended.recv_timeout(TEST_TIMEOUT).unwrap();
        closer.join().unwrap();
        assert!(matches!(before_release, Err(RecvTimeoutError::Timeout)));
        let failure = closed.recv_timeout(TEST_TIMEOUT).unwrap().unwrap_err();
        assert_eq!(
            failure.downcast_ref(),
            Some(&ExecutorAlarmError::GraceCallbackPanicked)
        );
        assert!(alarm.worker.lock().unwrap().is_none());
    }

    #[test]
    fn an_action_cannot_deadlock_by_joining_its_own_thread() {
        let alarm = Arc::new(ExecutorAlarm::new().unwrap());
        let closing = Arc::clone(&alarm);
        let (sent, received) = mpsc::channel();
        alarm
            .after(0, Box::new(move || drop(sent.send(closing.close()))))
            .unwrap();
        let failure = received.recv_timeout(TEST_TIMEOUT).unwrap().unwrap_err();
        assert_eq!(
            failure.downcast_ref(),
            Some(&ExecutorAlarmError::JoinCurrentThread)
        );
        alarm.close().unwrap();
    }

    #[test]
    fn delay_saturation_and_warning_arithmetic_match_the_jvm_corpus() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/alarm/numerics.tsv"
        ));
        let mut count = 0;
        for line in cases.lines().skip(1) {
            let mut columns = line.split('\t');
            let millis: i64 = columns.next().unwrap().parse().unwrap();
            let nanos: u128 = columns.next().unwrap().parse().unwrap();
            let warning_duration = columns.next().unwrap();
            assert_eq!(delay_duration(millis).as_nanos(), nanos, "{millis}");
            assert_eq!(format_duration(millis.wrapping_mul(2)), warning_duration);
            assert!(deadline_after(millis).is_ok());
            assert!(columns.next().is_none());
            count += 1;
        }
        assert_eq!(count, 10);
    }
}
