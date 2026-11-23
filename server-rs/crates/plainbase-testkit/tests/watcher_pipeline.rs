//! Port of `server/src/test/kotlin/com/plainbase/frameworks/filesystem/WatcherPipelineTest.kt`.

use std::error::Error;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_domain::content::{TreePath, WatchCallbacks};
use plainbase_domain::root::RootedPath;
use plainbase_domain::service::RebuildScheduler;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_testkit::{IndexHarness, write_page};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

#[test]
fn a_1000_file_burst_converges_with_at_most_3_rebuilds_and_a_complete_final_snapshot() -> TestResult
{
    let root = tempfile::tempdir()?;
    let harness = IndexHarness::new(root.path())?;
    let rebuilds = with_watcher(&harness, || {
        for index in 0..1_000 {
            write_page(
                root.path(),
                &format!("page-{index:04}.md"),
                &format!("# Page {index}\n"),
            )?;
        }
        await_until(
            Duration::from_secs(120),
            "burst never converged to 1,000 pages",
            || harness.builder.current().pages().len() == 1_000,
        )?;
        // Let any trailing rebuild land before measuring the burst.
        thread::sleep(Duration::from_millis(
            3 * RebuildScheduler::DEBOUNCE_MILLIS.unsigned_abs(),
        ));
        Ok(())
    })?;
    let pages = harness.builder.current().pages().len();
    harness.close()?;
    assert_eq!(pages, 1_000);
    assert!(rebuilds <= 3, "the burst triggered {rebuilds} rebuilds");
    Ok(())
}

#[test]
fn an_external_edit_reaches_the_published_page_index_within_5s_on_linux_criterion_7_page_index_half()
-> TestResult {
    let root = tempfile::tempdir()?;
    let note = "docs/note.md";
    write_page(root.path(), note, "---\ntitle: Old Title\n---\n\nbody\n")?;
    let harness = IndexHarness::new(root.path())?;
    let path = RootedPath {
        root: harness.root_registry.primary().name.clone(),
        path: TreePath::require(note)?,
    };
    let mut elapsed = Duration::ZERO;
    with_watcher(&harness, || {
        // Start watching before the first scan so external edits cannot fall in a startup gap.
        harness.builder.rebuild()?;
        let start = Instant::now();
        write_page(root.path(), note, "---\ntitle: New Title\n---\n\nbody\n")?;
        await_until(
            Duration::from_secs(90),
            "the external edit never reached the published index",
            || {
                harness
                    .builder
                    .current()
                    .by_path()
                    .get(&path)
                    .is_some_and(|page| page.title == "New Title")
            },
        )?;
        elapsed = start.elapsed();
        Ok(())
    })?;
    harness.close()?;
    // Both hosts must converge. Only the Linux deployment backend has an edit-to-index latency bound.
    if cfg!(target_os = "linux") {
        assert!(
            elapsed < Duration::from_secs(5),
            "the external edit took {elapsed:?}"
        );
    }
    Ok(())
}

fn with_watcher(harness: &IndexHarness, body: impl FnOnce() -> TestResult) -> TestResult<usize> {
    let store = harness.stores(&harness.root_registry.primary().name)?;
    let rebuilds = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&rebuilds);
    let builder = Arc::clone(&harness.builder);
    // Native events can batch differently. Count scheduled rebuilds, excluding the initial pass.
    let scheduler = RebuildScheduler::new(
        move || {
            count.fetch_add(1, Ordering::Relaxed);
            builder.rebuild()?;
            Ok(())
        },
        Arc::new(ExecutorAlarm::new()?),
    );
    let notify = Arc::clone(&scheduler);
    let watcher = store.watch(WatchCallbacks::new(move |_| notify.schedule()))?;
    let result = body();
    let stopped_watch = watcher.close();
    let stopped_scheduler = scheduler.close();
    // Always stop both owners in order, preserving a failure from the test body.
    result?;
    stopped_watch?;
    stopped_scheduler?;
    Ok(rebuilds.load(Ordering::Relaxed))
}

fn await_until(timeout: Duration, message: &str, condition: impl Fn() -> bool) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    while !condition() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{message} (within {timeout:?})"),
            ));
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}
