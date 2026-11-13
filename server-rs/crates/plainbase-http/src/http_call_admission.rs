//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/HttpCallAdmission.kt`.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use plainbase_lifecycle::CompletionWait;
use plainbase_protocol::ErrorCodes;

const UNCONFIGURED: u8 = 0;
const OPEN: u8 = 1;
const CLOSED: u8 = 2;
const FORCED: u8 = 3;

/// The HTTP layer answers these refusals with its 503 error envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Starting,
    ShuttingDown,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Starting => ErrorCodes::SERVER_STARTING,
            Self::ShuttingDown => ErrorCodes::SERVER_SHUTTING_DOWN,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Starting => "Server is starting",
            Self::ShuttingDown => "Server is shutting down",
        }
    }
}

/// A repeated arm is an initialization failure, propagated to the server owner for cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AdmissionError {
    #[error("HTTP admission must be armed exactly once")]
    AlreadyArmed,
}

#[derive(Debug, Default)]
struct State {
    count: usize,
    arm_attempted: bool,
}

/// One admission and drain counter for the HTTP server. Closing admission does not drain calls.
/// Each request and its running work share a ticket, so the owner waits for both before cleanup.
#[derive(Debug)]
pub struct HttpAdmission {
    phase: AtomicU8,
    state: Mutex<State>,
    drained: Condvar,
}

impl Default for HttpAdmission {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpAdmission {
    pub fn new() -> Self {
        Self {
            phase: AtomicU8::new(UNCONFIGURED),
            state: Mutex::new(State::default()),
            drained: Condvar::new(),
        }
    }

    /// A fenced first arm is consumed without reopening admission; a second arm is an error.
    pub fn arm(&self) -> Result<bool, AdmissionError> {
        let mut state = self.lock();
        if state.arm_attempted {
            return Err(AdmissionError::AlreadyArmed);
        }
        state.arm_attempted = true;
        // The nonblocking Stop fence can advance the phase even while this mutex is held.
        Ok(self
            .phase
            .compare_exchange(UNCONFIGURED, OPEN, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok())
    }

    pub fn try_admit(self: &Arc<Self>) -> Result<Admitted, Refusal> {
        self.try_admit_observing(|| {})
    }

    fn try_admit_observing(
        self: &Arc<Self>,
        before_lock: impl FnOnce(),
    ) -> Result<Admitted, Refusal> {
        // This phase has never admitted a call and cannot be reached again after opening.
        if self.phase.load(Ordering::SeqCst) == UNCONFIGURED {
            return Err(Refusal::Starting);
        }
        before_lock();
        let mut state = self.lock();
        // Acceptance and counting share close's lock, so a completed close cannot be missed.
        if self.phase.load(Ordering::SeqCst) != OPEN {
            return Err(Refusal::ShuttingDown);
        }
        // Each count owns a distinct nonzero-sized ticket allocation, so it cannot exceed usize.
        state.count += 1;
        Ok(Admitted(Arc::new(Ticket {
            admission: Arc::clone(self),
        })))
    }

    /// Stop's existing ticket remains admitted. This neither waits for the state mutex nor signals waiters.
    pub fn close_new_admissions(&self) {
        // A repeated close must not undo the forced gate that prevents queued work from starting.
        self.phase.fetch_max(CLOSED, Ordering::SeqCst);
    }

    /// Stops new calls without waiting for admitted requests or their work to finish.
    pub fn close(&self) {
        let state = self.lock();
        self.close_new_admissions();
        if state.count == 0 {
            self.drained.notify_all();
        }
    }

    /// Fences work that has not started. Running work keeps its ticket until it finishes.
    pub fn force(&self) {
        let state = self.lock();
        self.phase.store(FORCED, Ordering::SeqCst);
        if state.count == 0 {
            self.drained.notify_all();
        }
    }

    #[must_use]
    pub fn is_forced(&self) -> bool {
        self.phase.load(Ordering::SeqCst) == FORCED
    }

    #[must_use]
    pub fn is_accepting(&self) -> bool {
        self.phase.load(Ordering::SeqCst) == OPEN
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.phase.load(Ordering::SeqCst) >= CLOSED
    }

    pub fn admitted_count(&self) -> usize {
        self.lock().count
    }

    /// Waits without a deadline for final ticket retirement. Diagnostics run outside the mutex.
    pub fn wait_drained(&self, tick: &mut dyn FnMut()) {
        // Nothing in the Rust server interrupts threads, so interruption capture and restoration
        // have no counterpart. A wakeup alone is never evidence that the calls finished.
        CompletionWait::await_forever(&self.state, &self.drained, |state| state.count == 0, tick);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Required cleanup, including a ticket dropped during unwinding, must survive poisoning.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Cloning retains the original call's admission, including after new admissions close.
/// The last clone retires the call; clone count is not a count of independent calls.
#[derive(Debug)]
pub struct Admitted(Arc<Ticket>);

impl Clone for Admitted {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

#[derive(Debug)]
struct Ticket {
    admission: Arc<HttpAdmission>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut state = self.admission.lock();
        // Only admission creates a ticket and increments once; Arc drops this ticket exactly once.
        state.count -= 1;
        self.admission.drained.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn should_consume_a_fenced_first_arm_without_reopening_pending_false() {
        let admission = Arc::new(HttpAdmission::new());
        admission.close_new_admissions();
        assert_eq!(admission.arm(), Ok(false));
        assert!(admission.is_closed());
        assert_eq!(admission.try_admit().unwrap_err(), Refusal::ShuttingDown);
        assert_eq!(admission.arm(), Err(AdmissionError::AlreadyArmed));
        assert_eq!(
            admission.arm().unwrap_err().to_string(),
            "HTTP admission must be armed exactly once"
        );
    }

    #[test]
    fn should_preserve_a_completed_fence_between_initial_observation_and_arm_pending_false() {
        let admission = Arc::new(HttpAdmission::new());
        let held = admission.lock();
        let (entered, ready) = mpsc::channel();
        let arming = Arc::clone(&admission);
        let armer = thread::spawn(move || {
            entered.send(()).unwrap();
            arming.arm()
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        // Arming cannot take the state mutex yet, but Stop's fence must still finish.
        let (fenced, fence_done) = mpsc::channel();
        let closing = Arc::clone(&admission);
        let closer = thread::spawn(move || {
            closing.close_new_admissions();
            let _ = fenced.send(());
        });
        let completed = fence_done.recv_timeout(Duration::from_secs(2));
        drop(held);
        let armed = armer.join().unwrap();
        closer.join().unwrap();
        assert!(completed.is_ok(), "Stop waited for the state mutex");
        assert_eq!(armed, Ok(false));
        assert!(admission.is_closed());
        assert_eq!(admission.try_admit().unwrap_err(), Refusal::ShuttingDown);
        assert_eq!(admission.arm(), Err(AdmissionError::AlreadyArmed));
    }

    #[test]
    fn retirement_waits_for_a_structured_child_after_admission_closes() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let completed = admission.try_admit().unwrap();
        drop(completed);
        assert_eq!(admission.admitted_count(), 0);

        let parent = admission.try_admit().unwrap();
        let child = parent.clone();
        admission.close();
        let reentered = parent.clone();
        drop(reentered);
        drop(parent);
        assert_eq!(admission.admitted_count(), 1);
        let (tick, ticking) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let waiting = Arc::clone(&admission);
        let waiter = thread::spawn(move || {
            waiting.wait_drained(&mut || {
                let _ = tick.send(waiting.admitted_count());
            });
            let _ = finished.send(());
        });
        assert_eq!(ticking.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
        assert!(done.try_recv().is_err());
        drop(child);
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        waiter.join().unwrap();
        assert_eq!(admission.admitted_count(), 0);
    }

    #[test]
    fn unconfigured_and_held_admission_refuse_then_explicit_ordinary_or_durable_pending_publication_opens_once()
     {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.try_admit().unwrap_err(), Refusal::Starting);
        assert_eq!(admission.arm(), Ok(true));
        assert!(admission.is_accepting());
        assert_eq!(admission.arm(), Err(AdmissionError::AlreadyArmed));
        admission.close();
        assert!(!admission.is_accepting());
        assert_eq!(admission.arm(), Err(AdmissionError::AlreadyArmed));
        let ordinary = HttpAdmission::new();
        assert_eq!(ordinary.arm(), Ok(true));
        assert!(ordinary.is_accepting());
    }

    #[test]
    fn admit_racing_close_rechecks_the_phase_under_the_ledger_lock() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let (observed, ready) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let admitting = Arc::clone(&admission);
        let actor = thread::spawn(move || {
            admitting.try_admit_observing(|| {
                observed.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(5)).unwrap();
            })
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        admission.close();
        release.send(()).unwrap();
        assert_eq!(actor.join().unwrap().unwrap_err(), Refusal::ShuttingDown);
        assert_eq!(admission.admitted_count(), 0);
    }

    #[test]
    fn an_admission_that_wins_close_stays_counted_until_its_last_clone_drops() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let original = admission.try_admit().unwrap();
        let work = original.clone();
        admission.close();
        assert_eq!(admission.try_admit().unwrap_err(), Refusal::ShuttingDown);
        drop(original);
        assert_eq!(admission.admitted_count(), 1);
        drop(work);
        admission.wait_drained(&mut || panic!("already drained"));
        assert_eq!(admission.admitted_count(), 0);
    }

    #[test]
    fn force_fences_new_work_without_retiring_running_tickets_or_reopening() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let running = admission.try_admit().unwrap();
        admission.force();
        admission.close_new_admissions();
        admission.close();
        assert!(admission.is_forced());
        assert!(admission.is_closed());
        assert!(!admission.is_accepting());
        assert_eq!(admission.try_admit().unwrap_err(), Refusal::ShuttingDown);
        assert_eq!(admission.admitted_count(), 1);
        drop(running);
        admission.wait_drained(&mut || panic!("already drained"));

        let unarmed = HttpAdmission::new();
        unarmed.force();
        assert_eq!(unarmed.arm(), Ok(false));
        assert!(unarmed.is_forced());
    }

    #[test]
    fn poisoned_state_still_admits_and_retires_tickets_during_unwinding() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let original = admission.try_admit().unwrap();
        let poison = Arc::clone(&admission);
        assert!(
            thread::spawn(move || {
                let _held = poison.lock();
                panic!("state poison");
            })
            .join()
            .is_err()
        );
        let unwinding = admission.try_admit().unwrap();
        assert!(
            thread::spawn(move || {
                let _held = unwinding;
                panic!("work panic");
            })
            .join()
            .is_err()
        );
        assert_eq!(admission.admitted_count(), 1);
        admission.close();
        drop(original);
        admission.wait_drained(&mut || panic!("already drained"));
        assert_eq!(admission.admitted_count(), 0);
    }

    #[test]
    fn refusal_codes_and_messages_keep_the_http_contract() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-admission/refusals.tsv"
        ));
        let mut count = 0;
        for line in cases.lines() {
            let mut fields = line.split('\t');
            let refusal = match fields.next().unwrap() {
                "starting" => Refusal::Starting,
                "shutting_down" => Refusal::ShuttingDown,
                other => panic!("unknown refusal {other}"),
            };
            assert_eq!(Some(refusal.code()), fields.next());
            assert_eq!(Some(refusal.message()), fields.next());
            assert_eq!(fields.next(), None);
            count += 1;
        }
        assert_eq!(count, 2);
    }
}
