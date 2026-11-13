//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/BootRootSignals.kt`.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, ThreadId};

use plainbase_domain::root::{BreakCause, RootName};

type Failure = Arc<dyn Error + Send + Sync>;
type Delivery = Arc<dyn Fn(&RootName, BreakCause) -> Result<(), Failure> + Send + Sync>;

/// Queues pre-lock root breaks and delivers them once the graph's own runtime epoch is armed.
pub struct BootRootSignals {
    state: Mutex<State>,
    drained: Condvar,
}

struct State {
    pending: VecDeque<BreakEvent>,
    deliver: Option<Delivery>,
    startup_failure: Option<Failure>,
    drain_owner: Option<ThreadId>,
}

struct BreakEvent {
    root: RootName,
    cause: BreakCause,
}

/// A callback keeps its concrete error as the source; a failed startup wraps that same instance.
// hazard 13: Kotlin retains the Throwable by identity; Arc clones share it across all terminal errors.
#[derive(Debug)]
pub enum BootRootSignalsError {
    Delivery(Arc<dyn Error + Send + Sync>),
    Failed(Arc<dyn Error + Send + Sync>),
}

impl fmt::Display for BootRootSignalsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Delivery(failure) => fmt::Display::fmt(failure, f),
            Self::Failed(_) => f.write_str("boot root signals failed"),
        }
    }
}

impl Error for BootRootSignalsError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Delivery(failure) | Self::Failed(failure) => Some(failure.as_ref()),
        }
    }
}

impl Default for BootRootSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl BootRootSignals {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                pending: VecDeque::new(),
                deliver: None,
                startup_failure: None,
                drain_owner: None,
            }),
            drained: Condvar::new(),
        }
    }

    // hazard 11: Kotlin throws; Application.kt:527 contains startup failures as construction failures. At run
    // time neither RootBootPreparation.kt:158 nor the probe at LocalContentStore.kt:1114 contains a rebind
    // failure, so it escapes LocalContentStore.available (LocalContentStore.kt:233) to the caller that probed.
    pub fn broke(&self, root: RootName, cause: BreakCause) -> Result<(), BootRootSignalsError> {
        let mut state = self.wait_for_drain(self.lock());
        if let Some(failure) = &state.startup_failure {
            return Err(BootRootSignalsError::Failed(Arc::clone(failure)));
        }
        if state.deliver.is_none() || state.drain_owner.is_some() {
            state.pending.push_back(BreakEvent { root, cause });
            return Ok(());
        }
        let deliver = Arc::clone(state.deliver.as_ref().expect("deliver was checked"));
        drop(state);
        deliver(&root, cause).map_err(BootRootSignalsError::Delivery)
    }

    // hazard 11: Kotlin throws; Application.kt:527 retains the failure and closes startup resources.
    // bootGateFor (Application.kt:889) and NativeSpike.kt:526 close resources in finally and let it propagate.
    // A callback panic is resumed, not returned, so a caller porting a Kotlin catch(Throwable) needs catch_unwind.
    // Keep the callback's concrete error, rather than converting it to a service Internal failure here.
    pub fn arm<F, E>(&self, deliver: F) -> Result<(), BootRootSignalsError>
    where
        F: Fn(&RootName, BreakCause) -> Result<(), E> + Send + Sync + 'static,
        E: Error + Send + Sync + 'static,
    {
        let deliver: Delivery = Arc::new(move |root, cause| {
            deliver(root, cause).map_err(|failure| Arc::new(failure) as Failure)
        });
        {
            let mut state = self.wait_for_drain(self.lock());
            if let Some(failure) = &state.startup_failure {
                return Err(BootRootSignalsError::Failed(Arc::clone(failure)));
            }
            assert!(state.deliver.is_none(), "boot root signals already armed");
            state.deliver = Some(Arc::clone(&deliver));
            state.drain_owner = Some(thread::current().id());
        }

        // hazard 12: Kotlin's monitor is reentrant. Only the drain owner may append during delivery;
        // other threads wait until the drain ends. Callbacks run outside Rust's non-reentrant mutex.
        // hazard 11: Kotlin's catch(Throwable) and finally terminalize and release even on a panic.
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            loop {
                let Some(event) = self.lock().pending.pop_front() else {
                    return Ok(());
                };
                deliver(&event.root, event.cause)?;
            }
        }));
        {
            let mut state = self.lock();
            match &outcome {
                Ok(Ok(())) => {}
                Ok(Err(failure)) => state.startup_failure = Some(Arc::clone(failure)),
                Err(payload) => {
                    let message = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("startup callback panicked");
                    // A Rust unwind payload is not a shareable Error; retain its text for later calls.
                    state.startup_failure =
                        Some(Arc::new(std::io::Error::other(message.to_owned())));
                }
            }
            if state.startup_failure.is_some() {
                state.pending.clear();
            }
            state.drain_owner = None;
        }
        self.drained.notify_all();
        match outcome {
            Ok(result) => result.map_err(BootRootSignalsError::Delivery),
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_for_drain<'a>(&self, mut state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        // hazard 12: predicate-loop waits handle spurious wakeups without letting a concurrent event
        // overtake queued events. Rust threads cannot be interrupted, so no interruption arm is needed.
        while state
            .drain_owner
            .is_some_and(|owner| owner != thread::current().id())
        {
            state = self
                .drained
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::kt;
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    type Events = Arc<Mutex<Vec<String>>>;

    fn expected(case: &str) -> Vec<String> {
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/boot-root-signals/events.tsv"
        ));
        assert_eq!(kt::lines(fixture).count(), 6);
        let (_, events) = kt::lines(fixture)
            .filter_map(|line| line.split_once('\t'))
            .find(|(name, _)| *name == case)
            .expect("fixture case exists");
        events.split('|').map(str::to_owned).collect()
    }

    fn record(events: &Events, root: &RootName, cause: BreakCause) {
        events
            .lock()
            .unwrap()
            .push(format!("{}:{}", root.value(), cause.name()));
    }

    fn source_instance(failure: &BootRootSignalsError) -> &Arc<io::Error> {
        failure
            .source()
            .unwrap()
            .downcast_ref::<Arc<io::Error>>()
            .unwrap()
    }

    #[test]
    fn pre_arm_notifications_drain_once_in_fifo_order_and_retain_reentrant_appends() {
        let signals = Arc::new(BootRootSignals::new());
        let events = Events::default();
        let extra = RootName::require("extra").unwrap();
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
        signals
            .broke(extra.clone(), BreakCause::ScanFailed)
            .unwrap();
        let relay = Arc::downgrade(&signals);
        let captured = Arc::clone(&events);
        signals
            .arm(move |root, cause| -> Result<(), io::Error> {
                record(&captured, root, cause);
                if cause == BreakCause::Overflow {
                    relay
                        .upgrade()
                        .unwrap()
                        .broke(RootName::PRIMARY, BreakCause::IdentityRebind)
                        .unwrap();
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(*events.lock().unwrap(), expected("pre-arm"));
        signals.broke(extra, BreakCause::CoverageLost).unwrap();
        assert_eq!(
            events.lock().unwrap().last().unwrap(),
            &expected("post-arm")[0]
        );
    }

    #[test]
    fn startup_drain_failure_preserves_the_delivered_prefix_and_terminalizes_the_relay() {
        let signals = BootRootSignals::new();
        let failure = Arc::new(io::Error::other("startup callback failed"));
        let extra = RootName::require("extra").unwrap();
        let tail = RootName::require("tail").unwrap();
        let events = Events::default();
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
        signals
            .broke(extra.clone(), BreakCause::ScanFailed)
            .unwrap();
        signals
            .broke(tail.clone(), BreakCause::CoverageLost)
            .unwrap();
        let captured = Arc::clone(&events);
        let callback_failure = Arc::clone(&failure);
        let actual = signals
            .arm(move |root, cause| {
                record(&captured, root, cause);
                if *root == extra {
                    Err(Arc::clone(&callback_failure))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        // hazard 13: Kotlin's === checks require the original failure, shared here with Arc.
        assert!(matches!(actual, BootRootSignalsError::Delivery(_)));
        assert!(Arc::ptr_eq(source_instance(&actual), &failure));
        assert_eq!(*events.lock().unwrap(), expected("startup-prefix"));
        let terminal = signals.broke(tail, BreakCause::CoverageLost).unwrap_err();
        assert_eq!(terminal.to_string(), "boot root signals failed");
        assert!(Arc::ptr_eq(source_instance(&terminal), &failure));
        let second_arm = signals.arm(|_, _| Ok::<(), io::Error>(())).unwrap_err();
        assert!(matches!(second_arm, BootRootSignalsError::Failed(_)));
        assert!(Arc::ptr_eq(source_instance(&second_arm), &failure));
    }

    #[test]
    fn post_arm_callback_failure_is_per_call_and_does_not_terminalize_the_relay() {
        let signals = BootRootSignals::new();
        let failure = Arc::new(io::Error::other("runtime callback failed"));
        let calls = Arc::new(AtomicUsize::new(0));
        let captured = Arc::clone(&calls);
        let callback_failure = Arc::clone(&failure);
        signals
            .arm(move |_, _| {
                if captured.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(Arc::clone(&callback_failure))
                } else {
                    Ok(())
                }
            })
            .unwrap();
        let actual = signals
            .broke(RootName::PRIMARY, BreakCause::IdentityRebind)
            .unwrap_err();
        assert!(Arc::ptr_eq(source_instance(&actual), &failure));
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn second_arm_is_refused_after_a_successful_arm() {
        let signals = BootRootSignals::new();
        signals.arm(|_, _| Ok::<(), io::Error>(())).unwrap();
        let actual = panic::catch_unwind(AssertUnwindSafe(|| {
            signals.arm(|_, _| Ok::<(), io::Error>(()))
        }))
        .unwrap_err();
        assert_eq!(
            actual.downcast_ref::<&str>().copied(),
            Some("boot root signals already armed")
        );
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
    }

    #[test]
    fn repeated_identical_queued_signals_are_delivered_once_per_queued_event() {
        let signals = BootRootSignals::new();
        let events = Events::default();
        for _ in 0..3 {
            signals
                .broke(RootName::PRIMARY, BreakCause::IdentityRebind)
                .unwrap();
        }
        let captured = Arc::clone(&events);
        signals
            .arm(move |root, cause| -> Result<(), io::Error> {
                record(&captured, root, cause);
                Ok(())
            })
            .unwrap();
        assert_eq!(*events.lock().unwrap(), expected("repeated"));
    }

    #[test]
    fn concurrent_startup_drain_blocks_c_behind_queued_a_and_b_then_releases_in_order() {
        let signals = Arc::new(BootRootSignals::new());
        let extra = RootName::require("extra").unwrap();
        let third = RootName::require("third").unwrap();
        let events = Events::default();
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
        signals.broke(extra, BreakCause::ScanFailed).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let (started_tx, started_rx) = mpsc::channel();
        let (completed_tx, completed_rx) = mpsc::channel();
        let (arm_completed_tx, arm_completed_rx) = mpsc::channel();
        let captured = Arc::clone(&events);
        let relay = Arc::clone(&signals);
        let arm = thread::spawn(move || {
            let result = relay.arm(move |root, cause| -> Result<(), io::Error> {
                record(&captured, root, cause);
                if *root == RootName::PRIMARY && cause == BreakCause::Overflow {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(1))
                        .unwrap();
                }
                Ok(())
            });
            arm_completed_tx.send(()).unwrap();
            result
        });
        entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let concurrent = thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = signals.broke(third, BreakCause::CoverageLost);
            completed_tx.send(()).unwrap();
            result
        });
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        // Rust exposes no Thread.State.BLOCKED; observe the same bounded non-completion instead.
        let blocked = completed_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err();
        release_tx.send(()).unwrap();
        arm_completed_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("startup arm worker did not finish");
        completed_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("C worker did not finish");
        arm.join().unwrap().unwrap();
        concurrent.join().unwrap().unwrap();
        assert!(blocked, "C completed before queued B");
        assert_eq!(*events.lock().unwrap(), expected("concurrent"));
    }

    #[test]
    fn concurrent_broke_and_arm_observe_startup_failure_without_delivering() {
        let signals = Arc::new(BootRootSignals::new());
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
        let failure = Arc::new(io::Error::other("startup callback failed"));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let (started_tx, started_rx) = mpsc::channel();
        let (completed_tx, completed_rx) = mpsc::channel();
        let (arm_completed_tx, arm_completed_rx) = mpsc::channel();
        let (second_completed_tx, second_completed_rx) = mpsc::channel();
        let callback_failure = Arc::clone(&failure);
        let relay = Arc::clone(&signals);
        let arm = thread::spawn(move || {
            let result = relay.arm(move |_, _| {
                entered_tx.send(()).unwrap();
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(1))
                    .unwrap();
                Err(Arc::clone(&callback_failure))
            });
            arm_completed_tx.send(()).unwrap();
            result
        });
        entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let broke_started = started_tx.clone();
        let relay = Arc::clone(&signals);
        let broke = thread::spawn(move || {
            broke_started.send(()).unwrap();
            let result = relay.broke(
                RootName::require("third").unwrap(),
                BreakCause::CoverageLost,
            );
            completed_tx.send(()).unwrap();
            result
        });
        let second_arm = thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = signals
                .arm(|_, _| -> Result<(), io::Error> { panic!("second callback must not run") });
            second_completed_tx.send(()).unwrap();
            result
        });
        for _ in 0..2 {
            started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        let broke_blocked = completed_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err();
        let second_blocked = second_completed_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err();
        release_tx.send(()).unwrap();
        arm_completed_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("startup arm worker did not finish");
        completed_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("broke worker did not finish");
        second_completed_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("second arm worker did not finish");
        let initial = arm.join().unwrap().unwrap_err();
        let broke = broke.join().unwrap().unwrap_err();
        let second = second_arm.join().unwrap().unwrap_err();
        assert!(broke_blocked && second_blocked);
        assert!(Arc::ptr_eq(source_instance(&initial), &failure));
        assert!(matches!(broke, BootRootSignalsError::Failed(_)));
        assert!(matches!(second, BootRootSignalsError::Failed(_)));
        assert!(Arc::ptr_eq(source_instance(&broke), &failure));
        assert!(Arc::ptr_eq(source_instance(&second), &failure));
    }

    #[test]
    fn startup_panic_resumes_original_payload_and_terminalizes_the_relay() {
        let signals = BootRootSignals::new();
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
        signals
            .broke(RootName::require("tail").unwrap(), BreakCause::CoverageLost)
            .unwrap();
        let actual = panic::catch_unwind(AssertUnwindSafe(|| {
            signals.arm(|_, _| -> Result<(), io::Error> { panic!("startup callback failed") })
        }))
        .unwrap_err();
        assert_eq!(
            actual.downcast_ref::<&str>().copied(),
            Some("startup callback failed")
        );
        let terminal = signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap_err();
        assert_eq!(terminal.to_string(), "boot root signals failed");
        assert_eq!(
            terminal.source().unwrap().to_string(),
            "startup callback failed"
        );
        let second = signals.arm(|_, _| Ok::<(), io::Error>(())).unwrap_err();
        match (terminal, second) {
            (BootRootSignalsError::Failed(first), BootRootSignalsError::Failed(second)) => {
                assert!(Arc::ptr_eq(&first, &second));
            }
            _ => panic!("startup panic must terminalize both calls"),
        }
    }

    #[test]
    fn post_arm_panic_does_not_terminalize_the_relay() {
        let signals = BootRootSignals::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let captured = Arc::clone(&calls);
        signals
            .arm(move |_, _| -> Result<(), io::Error> {
                if captured.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("runtime callback failed");
                }
                Ok(())
            })
            .unwrap();
        assert!(
            panic::catch_unwind(AssertUnwindSafe(
                || signals.broke(RootName::PRIMARY, BreakCause::IdentityRebind)
            ))
            .is_err()
        );
        signals
            .broke(RootName::PRIMARY, BreakCause::Overflow)
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
