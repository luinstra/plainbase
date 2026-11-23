//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectContentStoreLifecycleTest.kt`.
//! Also covers the matching native callback lifecycle test.

pub mod support;

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use plainbase_domain::content::{TreePath, WatchCallbacks, WatchHandle};
use plainbase_domain::root::RootBinding;
use support::fake_object_store::Latch;
use support::hybrid_fixture::{HybridFixture, HybridFixtureOptions};

const TEN_SECONDS: Duration = Duration::from_secs(10);

#[test]
fn w2_closing_an_object_watcher_waits_for_its_in_flight_real_poll_callback() {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        poll_interval: Duration::from_secs(1),
        ..HybridFixtureOptions::default()
    });
    assert_close_joins_held_callback(
        &hybrid,
        "w2-object-callback.md",
        b"# Poll callback\n",
        Duration::from_millis(10_500),
    );
}

#[test]
fn w2_a_healthy_object_watcher_closes_without_pending_poll_work() {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        poll_interval: Duration::from_secs(60),
        ..HybridFixtureOptions::default()
    });
    let watch = hybrid.watch(WatchCallbacks::new(|_| Ok(()))).unwrap();
    thread::scope(|scope| {
        let watch = &watch;
        let (closed, result) = mpsc::channel();
        scope.spawn(move || {
            let _ = closed.send(watch.close());
        });
        result
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
    });
    assert!(watch.worker_has_exited());
    assert_eq!(hybrid.fake.list_count(), 0);
}

#[test]
fn native_object_close_joins_a_held_real_poll_callback() {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        binding: RootBinding::new("https://native.example|docs|"),
        poll_interval: Duration::from_secs(1),
        ..HybridFixtureOptions::default()
    });
    assert_close_joins_held_callback(&hybrid, "held.md", b"# held\n", Duration::from_millis(500));
}

fn assert_close_joins_held_callback(
    hybrid: &HybridFixture,
    target: &str,
    bytes: &[u8],
    observe_for: Duration,
) {
    let target = TreePath::require(target).unwrap();
    hybrid.fake.seed(&target.value(), bytes);
    let release = Arc::new(Latch::default());
    let (entered, callback_entered) = mpsc::channel();
    let (done, callback_done) = mpsc::channel();
    let watch = hybrid
        .watch(WatchCallbacks::new({
            let release = Arc::clone(&release);
            move |path| {
                if path == &target {
                    entered.send(())?;
                    done.send(release.wait(Duration::from_secs(25)))?;
                }
                Ok(())
            }
        }))
        .unwrap();
    let entered = callback_entered.recv_timeout(TEN_SECONDS);
    if entered.is_err() {
        release.release();
        watch.close().unwrap();
    }
    entered.unwrap();

    thread::scope(|scope| {
        let watch = &watch;
        let (started, close_started) = mpsc::channel();
        let (closed, close_done) = mpsc::channel();
        scope.spawn(move || {
            let _ = started.send(());
            let _ = closed.send(watch.close());
        });
        let started = close_started.recv_timeout(TEN_SECONDS);
        let while_held = close_done.recv_timeout(observe_for);
        let worker_was_live = !watch.worker_has_exited();
        let callback_was_held = matches!(callback_done.try_recv(), Err(mpsc::TryRecvError::Empty));
        release.release();

        started.unwrap();
        assert!(matches!(while_held, Err(mpsc::RecvTimeoutError::Timeout)));
        assert!(worker_was_live);
        assert!(callback_was_held);
        close_done.recv_timeout(TEN_SECONDS).unwrap().unwrap();
        assert!(callback_done.recv_timeout(TEN_SECONDS).unwrap());
        assert!(watch.worker_has_exited());
    });
}
