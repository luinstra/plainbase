//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/HttpCallAdmission.kt`.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use axum::response::{IntoResponse, Response};
use http::{StatusCode, header};
use plainbase_lifecycle::CompletionWait;
use plainbase_protocol::{ErrorBody, ErrorCodes, ErrorEnvelope};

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

/// Runs synchronous services off the async request worker.
pub struct Blocking<S> {
    services: Arc<S>,
}

impl<S> std::fmt::Debug for Blocking<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Blocking").finish_non_exhaustive()
    }
}

impl<S> Clone for Blocking<S> {
    fn clone(&self) -> Self {
        Self {
            services: Arc::clone(&self.services),
        }
    }
}

impl<S: Send + Sync + 'static> Blocking<S> {
    pub fn new(services: S) -> Self {
        Self {
            services: Arc::new(services),
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "D1: the admission hop is the only blocking-pool entry"
    )]
    pub async fn run<T: Send + 'static>(
        &self,
        admitted: &Admitted,
        body: impl FnOnce(&S) -> T + Send + 'static,
    ) -> Result<T, HopError> {
        let services = Arc::clone(&self.services);
        let held = admitted.clone();
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        tokio::task::spawn_blocking(move || {
            // The queued work owns the ticket even if the connection drops its future.
            let held = held;
            tracing::dispatcher::with_default(&dispatch, || {
                if held.0.admission.is_forced() {
                    return Err(HopError::Skipped);
                }
                Ok(body(&services))
            })
        })
        .await
        .map_err(|error| {
            if error.is_panic() {
                HopError::Panicked
            } else {
                HopError::Skipped
            }
        })?
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HopError {
    #[error("blocking work panicked")]
    Panicked,
    #[error("blocking work did not start")]
    Skipped,
}

impl IntoResponse for HopError {
    fn into_response(self) -> Response {
        // A cancelled call and a failed call share the same public envelope if anyone is still reading.
        let envelope = ErrorEnvelope {
            error: ErrorBody {
                code: ErrorCodes::INTERNAL_ERROR.to_owned(),
                message: "Internal server error".to_owned(),
            },
        };
        let Ok(body) = serde_json::to_string(&envelope) else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;
    use std::convert::Infallible;
    use std::future::{Future, poll_fn};
    use std::pin::pin;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::task::Poll;
    use std::thread;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    const HOP_TEST_TIMEOUT: Duration = Duration::from_secs(5);

    fn one_blocking_worker() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_time()
            .build()
            .unwrap()
    }

    #[test]
    fn dropping_the_connection_future_keeps_the_save_admitted_until_it_completes() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let completed = Arc::new(AtomicUsize::new(0));
        let blocking = Blocking::new(Arc::clone(&completed));
        let runtime = one_blocking_worker();

        runtime.block_on(async {
            let (mut client, server) = tokio::io::duplex(1024);
            let (entered, entry) = oneshot::channel();
            let (release, released) = mpsc::channel();
            let save_latches = Mutex::new(Some((entered, released)));
            let service = service_fn(|_request| {
                let (entered, released) = save_latches.lock().unwrap().take().unwrap();
                async {
                    let admitted = admission.try_admit().unwrap();
                    let result = blocking
                        .run(&admitted, move |completed| {
                            entered.send(()).unwrap();
                            released.recv_timeout(HOP_TEST_TIMEOUT).unwrap();
                            completed.fetch_add(1, Ordering::Relaxed);
                            StatusCode::OK
                        })
                        .await;
                    Ok::<_, Infallible>(result.into_response())
                }
            });
            let mut connection = Box::pin(http1::Builder::new().serve_connection(TokioIo::new(server), service));
            client
                .write_all(b"PUT /save HTTP/1.1\r\nHost: plainbase\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            tokio::select! {
                entered = timeout(HOP_TEST_TIMEOUT, entry) => entered.unwrap().unwrap(),
                result = &mut connection => panic!("connection ended before save entered: {result:?}"),
            }
            drop(connection);
            assert_eq!(admission.admitted_count(), 1);
            assert_eq!(completed.load(Ordering::Relaxed), 0);
            release.send(()).unwrap();
        });
        drop(runtime);
        assert_eq!(completed.load(Ordering::Relaxed), 1);
        assert_eq!(admission.admitted_count(), 0);
    }

    fn queued_save_after(force: bool) -> (Result<StatusCode, HopError>, usize) {
        one_blocking_worker().block_on(async {
            let admission = Arc::new(HttpAdmission::new());
            assert_eq!(admission.arm(), Ok(true));
            let completed = Arc::new(AtomicUsize::new(0));
            let blocking = Blocking::new(Arc::clone(&completed));
            let (entered, entry) = oneshot::channel();
            let (release, released) = mpsc::channel();
            let first = tokio::spawn({
                let blocking = blocking.clone();
                let admitted = admission.try_admit().unwrap();
                async move {
                    blocking
                        .run(&admitted, move |completed| {
                            entered.send(()).unwrap();
                            released.recv_timeout(HOP_TEST_TIMEOUT).unwrap();
                            completed.fetch_add(1, Ordering::Relaxed);
                        })
                        .await
                }
            });
            timeout(HOP_TEST_TIMEOUT, entry).await.unwrap().unwrap();

            let admitted = admission.try_admit().unwrap();
            let result = {
                let mut second = pin!(blocking.run(&admitted, |completed| {
                    completed.fetch_add(1, Ordering::Relaxed);
                    StatusCode::OK
                }));
                // The first poll submits the second save while the only pool thread is occupied.
                poll_fn(|cx| {
                    assert!(second.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
                assert_eq!(admission.admitted_count(), 2);
                assert_eq!(completed.load(Ordering::Relaxed), 0);
                if force {
                    admission.force();
                }
                release.send(()).unwrap();
                timeout(HOP_TEST_TIMEOUT, second).await.unwrap()
            };
            timeout(HOP_TEST_TIMEOUT, first)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(admission.admitted_count(), 1);
            drop(admitted);
            assert_eq!(admission.admitted_count(), 0);
            (result, completed.load(Ordering::Relaxed))
        })
    }

    #[test]
    fn force_skips_a_queued_save_and_retires_its_ticket() {
        let (result, completed) = queued_save_after(true);
        assert_eq!(result, Err(HopError::Skipped));
        assert_eq!(completed, 1);
    }

    #[test]
    fn a_full_blocking_pool_queues_a_save_and_answers_success_after_release() {
        let (result, completed) = queued_save_after(false);
        assert_eq!(result.into_response().status(), StatusCode::OK);
        assert_eq!(completed, 2);
    }

    #[test]
    fn hop_panic_answers_the_frozen_500_and_retires_its_ticket() {
        let expected = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-admission/internal-error.json"
        ));
        assert_eq!(expected.lines().count(), 1);
        one_blocking_worker().block_on(async {
            let admission = Arc::new(HttpAdmission::new());
            assert_eq!(admission.arm(), Ok(true));
            let admitted = admission.try_admit().unwrap();
            let result = timeout(
                HOP_TEST_TIMEOUT,
                Blocking::new(()).run(&admitted, |()| -> StatusCode { panic!("save panicked") }),
            )
            .await
            .unwrap();
            assert_eq!(result, Err(HopError::Panicked));
            let response = result.into_response();
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(&body[..], expected.trim_end_matches('\n').as_bytes());
            drop(admitted);
            assert_eq!(admission.admitted_count(), 0);
        });
    }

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
