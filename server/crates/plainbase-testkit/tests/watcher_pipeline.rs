//! Reported filesystem edits and bursts converge through the watcher and index.

use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_domain::content::{TreePath, WatchCallbacks};
use plainbase_domain::root::RootedPath;
use plainbase_domain::service::RebuildScheduler;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, write_page};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

#[test]
fn a_1000_file_burst_converges_with_at_most_3_rebuilds_and_a_complete_final_snapshot() -> TestResult
{
    let root = tempfile::tempdir()?;
    let harness = IndexHarness::new(root.path())?;
    let rebuilds = with_watcher(&harness, || {
        for index in 0..1_000 {
            let page = format!("page-{index:04}.md");
            write_page(root.path(), &page, &format!("# Page {index}\n"))?;
            harness.watches.changed(&root.path().join(page))?;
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
fn an_external_edit_reaches_the_published_page_index_within_5s() -> TestResult {
    let root = tempfile::tempdir()?;
    check_external_edit(root.path(), IndexHarnessOptions::default(), true)
}

// The edit-to-search bound is a documented promise about Linux, so one run goes through inotify itself.
#[cfg(target_os = "linux")]
#[test]
fn an_external_edit_reaches_the_published_page_index_within_5s_through_inotify() -> TestResult {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let store = plainbase_fs::LocalContentStore::new(root.path().to_owned())?
        .with_root_name(plainbase_domain::root::RootName::PRIMARY)
        .with_watch_data_dir(state.path().to_owned());
    let options = IndexHarnessOptions {
        content_store: Some(Arc::new(store)),
        ..IndexHarnessOptions::default()
    };
    check_external_edit(root.path(), options, false)
}

fn check_external_edit(root: &Path, options: IndexHarnessOptions, report: bool) -> TestResult {
    let note = "docs/note.md";
    write_page(root, note, "---\ntitle: Old Title\n---\n\nbody\n")?;
    let harness = IndexHarness::with_options(root, options)?;
    let path = RootedPath {
        root: harness.root_registry.primary().name.clone(),
        path: TreePath::require(note)?,
    };
    let mut elapsed = Duration::ZERO;
    with_watcher(&harness, || {
        // Start watching before the first scan so external edits cannot fall in a startup gap.
        harness.builder.rebuild()?;
        let start = Instant::now();
        write_page(root, note, "---\ntitle: New Title\n---\n\nbody\n")?;
        if report {
            harness.watches.changed(&root.join(note))?;
        }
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
    assert!(
        elapsed < Duration::from_secs(5),
        "the external edit took {elapsed:?}"
    );
    Ok(())
}

fn with_watcher(harness: &IndexHarness, body: impl FnOnce() -> TestResult) -> TestResult<usize> {
    let store = harness.stores(&harness.root_registry.primary().name)?;
    let rebuilds = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&rebuilds);
    let builder = Arc::clone(&harness.builder);
    // Count scheduled rebuilds, excluding the initial pass.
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
