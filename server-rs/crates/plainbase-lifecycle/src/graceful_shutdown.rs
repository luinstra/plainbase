//! Port of `server/src/main/kotlin/com/plainbase/frameworks/lifecycle/GracefulShutdown.kt`.

use std::error::Error;
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::{Handle, Signals};

/// Why the serving main thread stops waiting and runs the teardown.
#[derive(Debug)]
pub enum StopCause {
    /// A termination signal received after arming.
    Signal(i32),
    /// The desktop host closed the server's standard input.
    StdinClosed,
    /// The HTTP engine's accept loop failed.
    EngineFailed(Box<dyn Error + Send + Sync>),
}

#[derive(Debug, Default)]
struct LatchState {
    requested: bool,
    cause: Option<StopCause>,
}

/// The one stop request the serving main thread blocks on.
///
/// The first cause wins and later ones are absorbed here. Signal intake and the engine record their exit evidence
/// independently of the latch.
#[derive(Debug, Default)]
pub struct StopLatch {
    state: Mutex<LatchState>,
    requested: Condvar,
}

impl StopLatch {
    /// Records `cause` if no stop was requested yet, and returns whether it won.
    pub fn request(&self, cause: StopCause) -> bool {
        let mut state = self.lock();
        if state.requested {
            return false;
        }
        state.requested = true;
        state.cause = Some(cause);
        self.requested.notify_all();
        true
    }

    /// Whether a stop was requested, without waiting: a stop that arrives before the server starts must skip the start.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.lock().requested
    }

    /// Blocks until a stop is requested and hands the first cause to the caller. The accept loop records its failure
    /// before requesting a stop. Application-task failures are collected separately at the engine join.
    /// Later requests stay absorbed, and a second waiter gets `None`.
    #[must_use]
    pub fn wait(&self) -> Option<StopCause> {
        let mut state = self
            .requested
            .wait_while(self.lock(), |state| !state.requested)
            .unwrap_or_else(PoisonError::into_inner);
        state.cause.take()
    }

    fn lock(&self) -> MutexGuard<'_, LatchState> {
        // A panicking requester must not keep the server from stopping.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The signals that stop the server. Any other keeps its default disposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminationSignal {
    Hangup,
    Interrupt,
    Terminate,
}

impl TerminationSignal {
    pub const ALL: [Self; 3] = [Self::Hangup, Self::Interrupt, Self::Terminate];

    pub const fn number(self) -> i32 {
        match self {
            Self::Hangup => SIGHUP,
            Self::Interrupt => SIGINT,
            Self::Terminate => SIGTERM,
        }
    }
}

enum Mode {
    Boot(Box<dyn FnMut(i32) + Send>),
    Armed(Arc<StopLatch>),
}

struct IntakeShared {
    first_signal: OnceLock<i32>,
    mode: Mutex<Mode>,
}

impl IntakeShared {
    fn new(on_boot_signal: impl FnMut(i32) + Send + 'static) -> Self {
        Self {
            first_signal: OnceLock::new(),
            mode: Mutex::new(Mode::Boot(Box::new(on_boot_signal))),
        }
    }

    fn mode(&self) -> MutexGuard<'_, Mode> {
        self.mode.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dispatch(&self, signo: i32) {
        match &mut *self.mode() {
            Mode::Boot(action) => {
                // A panic must not end this thread: its exit leaves the handlers with no reader, so every later signal
                // would be ignored.
                let _ = catch_unwind(AssertUnwindSafe(|| action(signo)));
            }
            Mode::Armed(latch) => {
                // Kept apart from the latch's first cause, because a stdin close or an engine failure can win the latch
                // and the exit status still reports this signal after the intake closes.
                let _ = self.first_signal.set(signo);
                latch.request(StopCause::Signal(signo));
            }
        }
    }
}

/// Termination signals, received on one named thread. This replaces the JVM shutdown hook that armed the teardown on
/// SIGTERM, SIGINT and SIGHUP.
///
/// Until [`arm`](Self::arm), each signal runs the boot action, which must end the process without a teardown: main is
/// still constructing, and tearing down underneath it would let it go on to bind the port. Boot is crash-safe, so
/// nothing is lost. Once armed, a signal is recorded and sent to the latch, and main runs the one teardown.
pub struct SignalIntake {
    shared: Arc<IntakeShared>,
    handle: Handle,
    worker: JoinHandle<()>,
}

impl fmt::Debug for SignalIntake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalIntake").finish_non_exhaustive()
    }
}

impl SignalIntake {
    /// Registers `signals` and starts the intake thread in boot mode, running `on_boot_signal` with each signal number.
    ///
    /// An `Err` (a failed spawn or a partial registration) leaves every one of `signals` already registered ignored for
    /// the rest of the process, because signal-hook does not restore the default disposition, so the caller must exit.
    pub fn start(
        signals: &[TerminationSignal],
        on_boot_signal: impl FnMut(i32) + Send + 'static,
    ) -> io::Result<Self> {
        let registered = Signals::new(signals.iter().map(|signal| signal.number()))?;
        Self::spawn(registered, on_boot_signal, |_| None)
    }

    /// Starts the same reader without process-wide handlers and supplies a signal only after close wakes it.
    #[doc(hidden)]
    pub fn with_test_source(
        on_boot_signal: impl FnMut(i32) + Send + 'static,
        pending: impl FnOnce() -> Option<i32> + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn(
            Signals::new([] as [i32; 0])?,
            on_boot_signal,
            move |signals| {
                if signals.is_closed() { pending() } else { None }
            },
        )
    }

    fn spawn(
        mut registered: Signals,
        on_boot_signal: impl FnMut(i32) + Send + 'static,
        test_pending: impl FnOnce(&Signals) -> Option<i32> + Send + 'static,
    ) -> io::Result<Self> {
        let handle = registered.handle();
        let shared = Arc::new(IntakeShared::new(on_boot_signal));
        let worker_shared = Arc::clone(&shared);
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let worker = thread::Builder::new()
            .name("plainbase-signals".to_owned())
            .spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    for signo in registered.forever() {
                        worker_shared.dispatch(signo);
                    }
                    // Close can end the blocking iterator before it yields signals that were already delivered.
                    let test_signal = test_pending(&registered);
                    for signo in registered.pending().chain(test_signal) {
                        worker_shared.dispatch(signo);
                    }
                });
            })?;
        Ok(Self {
            shared,
            handle,
            worker,
        })
    }

    /// From now on a signal is recorded as the first signal if none was, and requests a stop on `latch`.
    pub fn arm(&self, latch: Arc<StopLatch>) {
        *self.shared.mode() = Mode::Armed(latch);
    }

    /// Drains delivered signals, joins the intake thread, and returns the first signal received after arming.
    ///
    /// The handlers stay installed with nothing behind them (signal-hook cannot restore a default disposition), so a
    /// later signal is ignored rather than ending the process: close only when the process is about to exit.
    #[must_use]
    pub fn close(self) -> Option<i32> {
        self.handle.close();
        // A boot-action panic is contained on the worker. A descriptor failure can still leave the thread panicked.
        let _ = self.worker.join();
        self.shared.first_signal.get().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_mode_runs_the_injected_action_and_armed_mode_feeds_the_latch() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::clone(&seen);
        let shared = IntakeShared::new(move |signo| recorder.lock().unwrap().push(signo));
        let latch = Arc::new(StopLatch::default());

        shared.dispatch(SIGHUP);
        assert_eq!(*seen.lock().unwrap(), [SIGHUP]);
        assert!(!latch.is_requested());
        assert_eq!(shared.first_signal.get(), None);

        *shared.mode() = Mode::Armed(Arc::clone(&latch));
        shared.dispatch(SIGINT);
        shared.dispatch(SIGTERM);

        assert_eq!(*seen.lock().unwrap(), [SIGHUP]);
        assert_eq!(shared.first_signal.get(), Some(&SIGINT));
        assert!(matches!(latch.wait(), Some(StopCause::Signal(SIGINT))));
    }

    #[test]
    fn a_panicking_boot_action_does_not_stop_later_signals() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::clone(&seen);
        let shared = IntakeShared::new(move |signo| {
            recorder.lock().unwrap().push(signo);
            assert_ne!(signo, SIGHUP, "injected boot action failure");
        });

        shared.dispatch(SIGHUP);
        shared.dispatch(SIGTERM);

        assert_eq!(*seen.lock().unwrap(), [SIGHUP, SIGTERM]);
    }

    #[test]
    fn close_returns_the_signal_from_the_post_close_pending_pass() -> io::Result<()> {
        let intake = SignalIntake::with_test_source(|_| {}, || Some(SIGTERM))?;
        let latch = Arc::new(StopLatch::default());
        intake.arm(Arc::clone(&latch));

        assert!(!latch.is_requested());
        assert_eq!(intake.close(), Some(SIGTERM));
        assert!(latch.is_requested());
        assert!(matches!(latch.wait(), Some(StopCause::Signal(SIGTERM))));
        Ok(())
    }
}
