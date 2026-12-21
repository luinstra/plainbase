//! REST harness with a content watcher on a fake backend and observable rebuilds.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use plainbase_domain::content::{WatchCallbacks, WatchHandle};
use plainbase_domain::repository::IdMapRepository;
use plainbase_domain::service::{Alarm, AlarmAction, RebuildScheduler};
use plainbase_fs::close_file;
use plainbase_http::RouteParts;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_testkit::{FakeWatches, IndexHarness};
use tempfile::TempDir;

use super::liveness;
use super::rest::{BoxError, TestRouteOptions, test_route_context};
use super::rest_module::rest_module_client;
use super::rest_multiroot::finish_rest_fixture;

/// Serves a disposable fixture copy with the store watcher, debounce and FTS publication.
pub struct WatchingRestHarness {
    root: TempDir,
    id_map: Arc<dyn IdMapRepository>,
    watches: FakeWatches,
    index: Option<IndexHarness>,
    scheduler: Option<Arc<RebuildScheduler>>,
    watch: Option<Box<dyn WatchHandle>>,
}

impl fmt::Debug for WatchingRestHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WatchingRestHarness")
            .field("root", &self.root.path())
            .finish_non_exhaustive()
    }
}

impl WatchingRestHarness {
    /// Copies the source tree and starts watching before the initial rebuild. The returned route
    /// parts serve the same FTS provider that receives every published snapshot.
    pub fn new(fixture_root: &Path) -> Result<(Self, RouteParts), BoxError> {
        let root = tempfile::Builder::new()
            .prefix("plainbase-watch-content")
            .tempdir()?;
        copy_tree(fixture_root, root.path())?;
        let index = IndexHarness::new(root.path())?;
        let mut harness = Self {
            root,
            id_map: index.id_map.clone(),
            watches: index.watches.clone(),
            index: Some(index),
            scheduler: None,
            watch: None,
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| harness.start()));
        match outcome {
            Ok(Ok(services)) => Ok((harness, services)),
            Ok(Err(error)) => finish_rest_fixture(Ok(Err(error)), [harness.close()]),
            Err(panic) => finish_rest_fixture(Err(panic), [harness.close()]),
        }
    }

    fn start(&mut self) -> Result<RouteParts, BoxError> {
        let index = self.index.as_ref().ok_or("watching REST index is closed")?;
        let store = index.stores(&index.root_registry.primary().name)?;
        let builder = index.builder.clone();
        let scheduler = RebuildScheduler::new(
            move || {
                builder.rebuild()?;
                Ok(())
            },
            Arc::new(TracingAlarm {
                alarm: ExecutorAlarm::new()?,
                dispatch: tracing::dispatcher::get_default(Clone::clone),
            }),
        );
        self.scheduler = Some(scheduler.clone());
        // Close the startup gap where an external edit could otherwise be missed by both scans.
        self.watch = Some(store.watch(WatchCallbacks::new(move |_| scheduler.schedule()))?);
        index.builder.rebuild()?;
        // Open loopback development policy still uses the builtin route and policy graph.
        test_route_context(
            index,
            index.search_provider.clone(),
            TestRouteOptions::default(),
        )
    }

    /// The temporary tree that tests can edit without touching the source fixture.
    pub fn root(&self) -> &Path {
        self.root.path()
    }

    pub fn id_map(&self) -> &dyn IdMapRepository {
        self.id_map.as_ref()
    }

    /// Where a test reports the edits it makes under `root`.
    pub fn watches(&self) -> &FakeWatches {
        &self.watches
    }

    pub fn close(mut self) -> Result<(), BoxError> {
        self.close_owned()
    }

    fn close_owned(&mut self) -> Result<(), BoxError> {
        // Stop new events, join any rebuild still using SQLite, then close the index and FTS.
        let watch = self
            .watch
            .take()
            .map_or(Ok(()), |watch| watch.close().map_err(Into::into));
        let scheduler = self
            .scheduler
            .take()
            .map_or(Ok(()), |scheduler| scheduler.close());
        let index = self.index.take().map_or(Ok(()), IndexHarness::close);
        finish_rest_fixture(Ok(Ok(())), [watch, scheduler, index])
    }
}

impl Drop for WatchingRestHarness {
    fn drop(&mut self) {
        let _ = catch_unwind(AssertUnwindSafe(|| self.close_owned()));
    }
}

struct TracingAlarm {
    alarm: ExecutorAlarm,
    dispatch: tracing::Dispatch,
}

impl Alarm for TracingAlarm {
    fn after(&self, delay_millis: i64, action: AlarmAction) -> Result<(), BoxError> {
        let dispatch = self.dispatch.clone();
        self.alarm.after(
            delay_millis,
            Box::new(move || tracing::dispatcher::with_default(&dispatch, action)),
        )
    }

    fn close(&self) -> Result<(), BoxError> {
        self.alarm.close()
    }
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let entry = fs::symlink_metadata(from)?;
    let walk_dir = entry.is_dir();
    let source = if entry.is_symlink() {
        fs::metadata(from)?
    } else {
        entry
    };
    if source.is_dir() {
        fs::create_dir_all(to)?;
        // The walk creates a directory for a directory symlink without following it.
        if walk_dir {
            for child in fs::read_dir(from)? {
                let child = child?;
                copy_tree(&child.path(), &to.join(child.file_name()))?;
            }
        }
        return Ok(());
    }
    if !source.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the source path is not a file",
        ));
    }
    let mut input = File::open(from)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(source.permissions().mode())
        .open(to)?;
    io::copy(&mut input, &mut output).and(close_file(output))?;
    Ok(())
}

/// Runs the composed routes over the fixture and joins request work before closing its owners.
pub fn watching_rest_test<T>(
    fixture_root: &Path,
    block: impl AsyncFnOnce(Router, &WatchingRestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let (harness, services) = WatchingRestHarness::new(fixture_root)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(services)?;
        liveness::runtime().block_on(block(client, &harness))
    }));
    finish_rest_fixture(outcome, [harness.close()])
}
