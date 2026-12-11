//! Shared by the `termination_*` tests. Signal handlers are process-wide and outlive the test that
//! installed them, so each signal has its own one-test file, which Cargo runs as its own process.

use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use signal_hook::low_level::raise;

/// Installs the app's handlers, raises `signal` first, and checks that it set the latch at delivery and
/// ran `quit`. Without a handler, the raised signal's default disposition ends this test process instead.
pub fn first_signal_quits(signal: c_int, name: &str) {
    let signalled = Arc::new(AtomicBool::new(false));
    let (quit, quitted) = mpsc::channel();
    plainbase_desktop::on_termination(&signalled, move || quit.send(()).unwrap())
        .expect("install the signal handlers");
    assert!(!signalled.load(Ordering::SeqCst));
    raise(signal).expect("raise the signal");
    // The handler runs inside `raise`, before the watcher thread can.
    assert!(
        signalled.load(Ordering::SeqCst),
        "{name} did not set the latch at delivery"
    );
    quitted
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|error| panic!("{name} did not run quit: {error:?}"));
}
