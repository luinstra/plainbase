//! Signal registrations are process-wide and outlive the test that made them, so this file holds one test and Cargo
//! runs it in its own process.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_lifecycle::{SignalIntake, StopCause, StopLatch, TerminationSignal};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::low_level::raise;

/// The exit status reports the first armed signal, so a later signal must not replace it.
#[test]
fn the_first_armed_signal_wins() {
    let boot_runs = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&boot_runs);
    let mut intake = SignalIntake::start(&TerminationSignal::ALL, move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    })
    .expect("start the signal intake");
    let latch = Arc::new(StopLatch::default());
    intake.arm(Arc::clone(&latch));

    raise(SIGTERM).expect("raise SIGTERM");
    // Signals delivered together come out in arbitrary order, so SIGTERM must be handled before the others are raised.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !latch.is_requested() {
        assert!(Instant::now() < deadline, "SIGTERM never reached the latch");
        thread::sleep(Duration::from_millis(10));
    }
    raise(SIGINT).expect("raise SIGINT");
    raise(SIGHUP).expect("raise SIGHUP");
    intake.close();

    assert_eq!(intake.first_signal(), Some(SIGTERM));
    assert!(matches!(latch.wait(), Some(StopCause::Signal(SIGTERM))));
    assert!(!latch.request(StopCause::StdinClosed));
    assert_eq!(boot_runs.load(Ordering::SeqCst), 0);
}
