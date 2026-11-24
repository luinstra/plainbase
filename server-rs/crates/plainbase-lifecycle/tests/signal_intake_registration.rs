//! Signal registrations are process-wide and outlive the test that made them, so this file holds one test and Cargo
//! runs it in its own process.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use plainbase_lifecycle::{SignalIntake, StopCause, StopLatch, TerminationSignal};
use signal_hook::consts::SIGTERM;
use signal_hook::low_level::raise;

/// The JVM shutdown hook became the signal intake. A SIGTERM raised in this process reaches the armed intake; without
/// a real registration its default disposition would end the test process instead.
#[test]
fn install_hook_registers_a_real_jvm_shutdown_hook() {
    let boot_runs = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&boot_runs);
    let mut intake = SignalIntake::start(&TerminationSignal::ALL, move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    })
    .expect("start the signal intake");
    let latch = Arc::new(StopLatch::default());
    intake.arm(Arc::clone(&latch));

    raise(SIGTERM).expect("raise SIGTERM");
    intake.close();

    assert_eq!(intake.first_signal(), Some(SIGTERM));
    assert!(latch.is_requested());
    assert!(matches!(latch.wait(), Some(StopCause::Signal(SIGTERM))));
    assert_eq!(boot_runs.load(Ordering::SeqCst), 0);
}
