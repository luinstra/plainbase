//! A signal that arrives while `on_termination` installs its handlers can set the latch before the
//! watcher subscribes, so nothing wakes it. Signal handlers are process-wide and outlive the test, so
//! this has its own one-test file, which Cargo runs as its own process.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[test]
fn a_signal_latched_before_the_watcher_subscribed_quits() {
    // As the latch handler leaves it after such a signal.
    let signalled = Arc::new(AtomicBool::new(true));
    let (quit, quitted) = mpsc::channel();
    plainbase_desktop::on_termination(&signalled, move || quit.send(()).unwrap())
        .expect("install the signal handlers");
    quitted
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|error| {
            panic!("a signal latched before the watcher subscribed did not run quit: {error:?}")
        });
}
