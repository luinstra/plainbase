//! Signal registrations are process-wide and outlive the test that made them, so this file holds one test and Cargo
//! runs it in its own process.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use plainbase_lifecycle::{SignalIntake, StopCause, StopLatch, TerminationSignal};
use signal_hook::consts::SIGTERM;
use signal_hook::low_level::raise;

/// A desktop host closing stdin stops the server first, and a SIGTERM during that teardown still sets the exit status.
#[test]
fn a_stdin_stop_wins_the_latch_and_sigterm_still_reads_as_the_first_signal() {
    let boot_runs = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&boot_runs);
    let mut intake = SignalIntake::start(&TerminationSignal::ALL, move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    })
    .expect("start the signal intake");
    let latch = Arc::new(StopLatch::default());
    intake.arm(Arc::clone(&latch));

    assert!(latch.request(StopCause::StdinClosed));
    raise(SIGTERM).expect("raise SIGTERM");
    intake.close();

    assert_eq!(intake.first_signal(), Some(SIGTERM));
    assert!(matches!(latch.wait(), Some(StopCause::StdinClosed)));
    assert_eq!(boot_runs.load(Ordering::SeqCst), 0);
}
