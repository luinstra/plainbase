//! Watches each root's `.plainbase/discussions` collection and signals discussion changes to its sink.

use crate::file_watcher::{DiscussionWatchDirectoryChanged, WatchLogProfile, panic_error};
use crate::{FileWatcher, FileWatcherOptions, WatchBackend, WatchMode, absolute_normalized};
use plainbase_domain::compat::error_chain;
use plainbase_domain::content::{ContentStore, WatchCallbacks, WatchHandle};
use plainbase_domain::discussion::{DiscussionId, DiscussionWatchSink};
use plainbase_domain::service::RootStoreError;
use std::cell::Cell;
use std::error::Error;
use std::fmt;
use std::fs::{self, Metadata};
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscussionWatchRole {
    App,
    Collection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscussionRoute {
    Ignore,
    Collection,
    Discussion(DiscussionId),
}

#[derive(Debug)]
pub struct DiscussionRouting;

impl DiscussionRouting {
    pub fn route(role: DiscussionWatchRole, child_name: &str) -> DiscussionRoute {
        match role {
            DiscussionWatchRole::App if child_name == "discussions" => DiscussionRoute::Collection,
            DiscussionWatchRole::App => DiscussionRoute::Ignore,
            // The identity parser admits only exact lowercase UUIDv7 names. No case folding or path normalization.
            DiscussionWatchRole::Collection => DiscussionId::of(child_name)
                .map_or(DiscussionRoute::Ignore, DiscussionRoute::Discussion),
        }
    }
}

pub type DiscussionBackendFactory = dyn Fn(&Path, &Path, &FileWatcherOptions) -> Result<Arc<dyn WatchBackend>, RootStoreError>
    + Send
    + Sync;

type Identity = (u64, u64);
type Directories = (Option<Identity>, Option<Identity>);
type Sinks = Arc<Vec<(PathBuf, Arc<dyn DiscussionWatchSink>)>>;

thread_local! {
    static IN_DISCUSSION_SINK: Cell<bool> = const { Cell::new(false) };
}

struct RootWatch {
    path: PathBuf,
    sentinel: PathBuf,
    sink: Arc<dyn DiscussionWatchSink>,
    failed: Arc<AtomicBool>,
    directories: Directories,
    attribute_failures: Arc<Mutex<Vec<(PathBuf, String)>>>,
    initial_signal_pending: bool,
    watcher: Option<FileWatcher>,
}

impl RootWatch {
    fn log_profile(&self) -> WatchLogProfile {
        WatchLogProfile::discussion(
            self.path.join(".plainbase"),
            self.attribute_failures.clone(),
        )
    }

    fn attributes(&mut self, path: &Path) -> Result<Option<Identity>, std::io::Error> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                let mut failures = lock(&self.attribute_failures);
                if let Some(index) = failures.iter().position(|(p, _)| p == path) {
                    let (_, previous) = failures.remove(index);
                    tracing::info!("discussion watcher resumed attribute checks after {previous}");
                }
                // A marker symlink must never turn an outside tree into this root's discussions.
                Ok(metadata.is_dir().then(|| identity(&metadata)))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                self.log_profile().inspect_failure(path, &error);
                Err(error)
            }
        }
    }

    /// Registering a directory opens it for reading. Unlike an attribute read, a directory that vanishes after its
    /// attributes were read is a failure here, as it is for registration.
    fn readable(&self, path: &Path) -> Result<(), std::io::Error> {
        fs::read_dir(path)
            .map(drop)
            .inspect_err(|error| self.log_profile().inspect_failure(path, error))
    }

    /// Returns whether a new watcher started: the caller then scans for changes the replaced watch never reported.
    fn refresh(
        &mut self,
        all_sinks: &Sinks,
        interval: Duration,
        factory: &DiscussionBackendFactory,
    ) -> bool {
        let app = self.path.join(".plainbase");
        let collection = app.join("discussions");
        let running = self.watcher.is_some() && !self.failed.load(Ordering::Acquire);
        // The app is registered before the collection is read, and only a directory without a live
        // registration for its current identity is registered again.
        let inspected = (|| {
            let app_identity = self.attributes(&app)?;
            let register_app = !running || app_identity != self.directories.0;
            if register_app && app_identity.is_some() {
                self.readable(&app)?;
            }
            let collection_identity = if app_identity.is_some() {
                self.attributes(&collection)?
            } else {
                None
            };
            // The app can be replaced between the two reads. Never bind the new collection to the old app.
            if self.attributes(&app)? != app_identity {
                return Ok(None);
            }
            if (register_app || collection_identity != self.directories.1)
                && collection_identity.is_some()
            {
                self.readable(&collection)?;
            }
            Ok::<_, std::io::Error>(Some((app_identity, collection_identity)))
        })();
        let Ok(Some(directories)) = inspected else {
            return false;
        };
        if directories == self.directories && running {
            return false;
        }
        self.stop();
        self.directories = directories;
        let Some(app_identity) = directories.0 else {
            return false;
        };
        self.failed.store(false, Ordering::Release);
        let sink = Arc::clone(&self.sink);
        let sinks = Arc::clone(all_sinks);
        let event_app = app.clone();
        let event_root = self.path.clone();
        let mut callbacks = WatchCallbacks::new(move |path| {
            if path == &<dyn ContentStore>::overflow() {
                for (root, sink) in sinks.iter() {
                    signal_collection(root, sink);
                }
                return Ok(());
            }
            // Recursive native streams can report descendants of symlinks or old renamed collections.
            if !same_directory(&event_app, app_identity) {
                return Ok(());
            }
            let role_and_name = match path.segments() {
                [name] => Some((DiscussionWatchRole::App, name.as_str())),
                [parent, name] if parent == "discussions" => {
                    if !fs::symlink_metadata(event_app.join("discussions"))
                        .is_ok_and(|metadata| metadata.is_dir())
                    {
                        return Ok(());
                    }
                    Some((DiscussionWatchRole::Collection, name.as_str()))
                }
                _ => None,
            };
            if let Some((role, name)) = role_and_name {
                match DiscussionRouting::route(role, name) {
                    DiscussionRoute::Ignore => {}
                    DiscussionRoute::Collection => signal_collection(&event_root, &sink),
                    DiscussionRoute::Discussion(id) => {
                        if let Err(error) = signal(|| sink.discussion_changed(&id)) {
                            tracing::warn!(
                                "discussion change signal failed for {}: {}",
                                id.value(),
                                error_chain(&error)
                            );
                        }
                    }
                }
            }
            Ok(())
        });
        let failed = Arc::clone(&self.failed);
        // FileWatcher publishes WatcherDied before this callback. Its consumer ends, while the supervisor's next pass retries.
        callbacks.on_failure = Box::new(move |_| {
            failed.store(true, Ordering::Release);
            Ok(())
        });
        let first_attempt = self.initial_signal_pending;
        let mut service_created = false;
        let started = catch_unwind(AssertUnwindSafe(|| {
            let mut options = FileWatcherOptions::new(&app, callbacks)?;
            options.log_profile = self.log_profile();
            options.mode = WatchMode::TwoLevels;
            options.liveness_interval = interval;
            options.coverage_retry_interval = interval;
            let probe_app = app.clone();
            options.root_is_alive = Box::new(move || {
                if same_directory(&probe_app, app_identity) {
                    Ok(true)
                } else {
                    // Losing the reserved directory invalidates this watch, not the content root's availability.
                    Err(RootStoreError::Io(std::io::Error::other(
                        DiscussionWatchDirectoryChanged,
                    )))
                }
            });
            let backend = options
                .log_profile
                .with_backend_logs(|| factory(&app, &self.sentinel, &options))?;
            service_created = true;
            FileWatcher::with_backend_initialized(&app, options, backend, || self.signal_initial())
        }))
        .unwrap_or_else(|payload| Err(panic_error(payload)));
        match started {
            Ok(watcher) => {
                self.watcher = Some(watcher);
                return true;
            }
            // FileWatcher reports a failure of an existing service itself, before closing it.
            Err(_) if service_created => {}
            Err(error) => warn(
                &error,
                if first_attempt {
                    "discussion watch service could not start"
                } else {
                    "discussion watch service retry failed"
                },
            ),
        }
        false
    }

    fn signal_initial(&mut self) {
        if self.initial_signal_pending {
            self.initial_signal_pending = false;
            signal_collection(&self.path, &self.sink);
        }
    }

    fn stop(&mut self) {
        if let Some(watcher) = self.watcher.take()
            && let Err(error) = watcher.close()
        {
            // A failed service and a working one closed at shutdown log distinct text.
            if self.failed.load(Ordering::Acquire) {
                tracing::warn!(
                    "closing the failed discussion watch service failed: {}",
                    error_chain(&error)
                );
            } else {
                tracing::warn!(
                    "closing the discussion watch service failed: {}",
                    error_chain(&error)
                );
            }
        }
    }
}

impl Drop for RootWatch {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Watches only the supplied scope roots. The caller supplies a private sentinel parent outside content.
/// A rescan thread signals every root's collection each interval and never touches a native watch, so a watch that is
/// broken, or blocked while it starts or closes, cannot hold back later scans. A separate supervisor restarts watches.
pub struct DiscussionWatcher {
    stopping: Arc<(Mutex<bool>, Condvar)>,
    // The rescan thread, then the supervisor that owns the native watches.
    workers: Mutex<Vec<JoinHandle<()>>>,
    ticks: Arc<AtomicUsize>,
    #[cfg(test)]
    passes: Arc<RefreshPasses>,
}

/// Lets tests count the supervisor's refresh passes and act on its thread after each one.
#[cfg(test)]
#[derive(Default)]
struct RefreshPasses {
    count: AtomicUsize,
    after: std::sync::OnceLock<PassHook>,
}

#[cfg(test)]
impl RefreshPasses {
    fn passed(&self, stopping: &(Mutex<bool>, Condvar)) {
        self.count.fetch_add(1, Ordering::SeqCst);
        if let Some(after) = self.after.get() {
            after(stopping);
        }
    }
}

impl fmt::Debug for DiscussionWatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionWatcher").finish_non_exhaustive()
    }
}

impl DiscussionWatcher {
    pub const RESCAN_INTERVAL: Duration = Duration::from_secs(60);

    pub fn start(
        roots: &[PathBuf],
        sentinel_parent: &Path,
        sink_for: impl FnMut(&Path) -> Arc<dyn DiscussionWatchSink>,
    ) -> Result<Self, RootStoreError> {
        Self::start_with_backend_factory(
            roots,
            sentinel_parent,
            sink_for,
            Self::RESCAN_INTERVAL,
            Arc::new(native_backend),
        )
    }

    pub fn start_with_backend_factory(
        roots: &[PathBuf],
        sentinel_parent: &Path,
        mut sink_for: impl FnMut(&Path) -> Arc<dyn DiscussionWatchSink>,
        rescan_interval: Duration,
        factory: Arc<DiscussionBackendFactory>,
    ) -> Result<Self, RootStoreError> {
        // Zero and unrepresentable durations use the same safe default rather than panicking at a deadline.
        let interval = if rescan_interval.is_zero()
            || std::time::Instant::now()
                .checked_add(rescan_interval)
                .is_none()
        {
            Self::RESCAN_INTERVAL
        } else {
            rescan_interval
        };
        let mut watches = Vec::with_capacity(roots.len());
        for (index, root) in roots.iter().enumerate() {
            let path = absolute_normalized(root).map_err(RootStoreError::Io)?;
            let sink =
                catch_unwind(AssertUnwindSafe(|| sink_for(&path))).unwrap_or_else(|payload| {
                    tracing::warn!(
                        "discussion watcher sink could not be created for {}: {}",
                        path.display(),
                        error_chain(&panic_error(payload))
                    );
                    Arc::new(NoOpSink)
                });
            watches.push(RootWatch {
                path,
                sentinel: sentinel_parent.join(index.to_string()),
                sink,
                failed: Arc::new(AtomicBool::new(false)),
                directories: (None, None),
                attribute_failures: Arc::default(),
                initial_signal_pending: true,
                watcher: None,
            });
        }
        // Keep supplied root order for startup and rescans; a hash map would change observable callback order.
        let sinks = Arc::new(
            watches
                .iter()
                .map(|root| (root.path.clone(), Arc::clone(&root.sink)))
                .collect(),
        );
        for root in &mut watches {
            root.refresh(&sinks, interval, &*factory);
            root.signal_initial();
        }
        let stopping = Arc::new((Mutex::new(false), Condvar::new()));
        let ticks = Arc::new(AtomicUsize::new(0));
        // Test subscribers must travel explicitly to owned threads.
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let rescan = {
            let stop = Arc::clone(&stopping);
            let ticks = Arc::clone(&ticks);
            let sinks = Arc::clone(&sinks);
            let dispatch = dispatch.clone();
            thread::Builder::new()
                .name("plainbase-discussion-rescan".into())
                .spawn(move || {
                    tracing::dispatcher::with_default(&dispatch, || {
                        while next_tick(&stop, interval) {
                            ticks.fetch_add(1, Ordering::Relaxed);
                            for (root, sink) in sinks.iter() {
                                signal_collection(root, sink);
                            }
                        }
                    });
                })
                .map_err(RootStoreError::Io)?
        };
        #[cfg(test)]
        let passes = ARMED_PASSES.take().unwrap_or_default();
        #[cfg(test)]
        let supervisor_passes = Arc::clone(&passes);
        let stop = Arc::clone(&stopping);
        let supervisor = thread::Builder::new()
            .name("plainbase-discussion-watcher".into())
            .spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    while next_tick(&stop, interval) {
                        for root in &mut watches {
                            // Changes made between the old watch's close and the new one's start raised no event.
                            if root.refresh(&sinks, interval, &*factory) {
                                signal_collection(&root.path, &root.sink);
                            }
                        }
                        #[cfg(test)]
                        supervisor_passes.passed(&stop);
                    }
                    // Close every native worker before publishing completion of the supervisor join.
                    drop(watches);
                });
            });
        let supervisor = match supervisor {
            Ok(supervisor) => supervisor,
            Err(error) => {
                *lock(&stopping.0) = true;
                stopping.1.notify_all();
                let _ = rescan.join();
                return Err(RootStoreError::Io(error));
            }
        };
        Ok(Self {
            stopping,
            workers: Mutex::new(vec![rescan, supervisor]),
            ticks,
            #[cfg(test)]
            passes,
        })
    }

    /// Periodic rescans started, counted as each begins and before its signals.
    pub fn tick_count_for_test(&self) -> usize {
        self.ticks.load(Ordering::Relaxed)
    }

    /// The supervisor, which owns the native watches.
    #[must_use]
    pub fn worker_for_test(&self) -> Option<thread::ThreadId> {
        lock(&self.workers)
            .last()
            .map(|worker| worker.thread().id())
    }

    #[must_use]
    pub fn worker_is_alive_for_test(&self) -> bool {
        let workers = lock(&self.workers);
        !workers.is_empty() && workers.iter().all(|worker| !worker.is_finished())
    }

    pub fn close(&self) -> Result<(), RootStoreError> {
        *lock(&self.stopping.0) = true;
        self.stopping.1.notify_all();
        // A sink can reenter shutdown; joining a signalling thread from its own callback would deadlock.
        if IN_DISCUSSION_SINK.get() {
            return Err(RootStoreError::Io(std::io::Error::other(
                "a discussion watcher cannot join its own callback thread",
            )));
        }
        let mut workers = lock(&self.workers);
        if workers
            .iter()
            .any(|worker| worker.thread().id() == thread::current().id())
        {
            return Err(RootStoreError::Io(std::io::Error::other(
                "a discussion watcher cannot join its own callback thread",
            )));
        }
        // Nothing in the server interrupts threads, so shutdown wakes the waits and finishes joining.
        for worker in workers.drain(..) {
            let _ = worker.join();
        }
        Ok(())
    }
}

/// Waits one interval and reports whether the watcher is still open.
fn next_tick(stopping: &(Mutex<bool>, Condvar), interval: Duration) -> bool {
    !*stopping
        .1
        .wait_timeout_while(lock(&stopping.0), interval, |stopped| !*stopped)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

/// Runs on the supervisor after each refresh pass, given the flag that stops the watcher.
#[cfg(test)]
type PassHook = Box<dyn Fn(&(Mutex<bool>, Condvar)) + Send + Sync>;

#[cfg(test)]
thread_local! {
    /// Refresh passes a test armed before starting a watcher on this thread, so its hook sees the first pass.
    static ARMED_PASSES: std::cell::RefCell<Option<Arc<RefreshPasses>>> = const { std::cell::RefCell::new(None) };
}

impl Drop for DiscussionWatcher {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[derive(Debug)]
struct NoOpSink;
impl DiscussionWatchSink for NoOpSink {
    fn discussion_changed(&self, _: &DiscussionId) {}
    fn collection_changed(&self) {}
}

fn native_backend(
    app: &Path,
    sentinel: &Path,
    options: &FileWatcherOptions,
) -> Result<Arc<dyn WatchBackend>, RootStoreError> {
    #[cfg(target_os = "macos")]
    {
        Ok(Arc::new(crate::MacWatchBackend::new(
            app, sentinel, options,
        )?))
    }
    #[cfg(target_os = "linux")]
    {
        let _ = sentinel;
        Ok(Arc::new(crate::LinuxWatchBackend::new(app, options)?))
    }
}

fn identity(metadata: &Metadata) -> Identity {
    (metadata.dev(), metadata.ino())
}

#[must_use]
fn same_directory(path: &Path, expected: Identity) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && identity(&metadata) == expected)
}

fn signal_collection(root: &Path, sink: &Arc<dyn DiscussionWatchSink>) {
    if let Err(error) = signal(|| sink.collection_changed()) {
        tracing::warn!(
            "discussion collection signal failed for {}: {}",
            root.display(),
            error_chain(&error)
        );
    }
}

fn signal(body: impl FnOnce()) -> Result<(), RootStoreError> {
    IN_DISCUSSION_SINK.with(|active| {
        let previous = active.replace(true);
        let outcome = catch_unwind(AssertUnwindSafe(body)).map_err(panic_error);
        active.set(previous);
        outcome
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn warn(error: &dyn Error, message: &str) {
    tracing::warn!(
        "{message}; periodic scans will retry: {}",
        error_chain(error)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_watcher::tests::capture;
    use crate::{WatchChangeKind, WatchEvent, WatchFlushError, WatchRegistration};
    use std::io;
    use std::sync::mpsc;
    use std::time::Instant;

    const SHORT: Duration = Duration::from_millis(100);
    const WAIT_TIMEOUT: Duration = Duration::from_secs(30);

    fn temporary_directory() -> tempfile::TempDir {
        // Native streams emit canonical paths, including on macOS where the default temp parent is an alias.
        tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
    }

    #[derive(Default)]
    struct RecordingSink {
        discussions: Mutex<Vec<DiscussionId>>,
        collections: AtomicUsize,
    }
    impl DiscussionWatchSink for RecordingSink {
        fn discussion_changed(&self, id: &DiscussionId) {
            lock(&self.discussions).push(id.clone());
        }
        fn collection_changed(&self) {
            self.collections.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct Scope {
        root: tempfile::TempDir,
        sentinels: tempfile::TempDir,
        sink: Arc<RecordingSink>,
    }
    impl Scope {
        fn new() -> Self {
            Self {
                root: temporary_directory(),
                sentinels: temporary_directory(),
                sink: Arc::default(),
            }
        }
        fn collection(&self) -> PathBuf {
            self.root.path().join(".plainbase/discussions")
        }
        fn prepare(&self) {
            fs::create_dir_all(self.collection()).unwrap();
        }
        fn start(&self, interval: Duration) -> DiscussionWatcher {
            self.start_with(interval, Arc::new(native_backend))
        }
        fn start_with(
            &self,
            interval: Duration,
            factory: Arc<DiscussionBackendFactory>,
        ) -> DiscussionWatcher {
            DiscussionWatcher::start_with_backend_factory(
                &[self.root.path().to_owned()],
                self.sentinels.path(),
                |_| self.sink.clone(),
                interval,
                factory,
            )
            .unwrap()
        }
        fn has(&self, id: &DiscussionId) -> bool {
            lock(&self.sink.discussions).contains(id)
        }
        fn root_watch(&self) -> RootWatch {
            RootWatch {
                path: self.root.path().to_owned(),
                sentinel: self.sentinels.path().join("0"),
                sink: self.sink.clone(),
                failed: Arc::default(),
                directories: (None, None),
                attribute_failures: Arc::default(),
                initial_signal_pending: true,
                watcher: None,
            }
        }
    }

    fn id(value: u64) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }
    /// Completed supervisor passes, each of which refreshed every root's watch.
    fn refresh_passes(watcher: &DiscussionWatcher) -> usize {
        watcher.passes.count.load(Ordering::SeqCst)
    }
    fn wait(condition: impl Fn() -> bool) {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "condition did not become true within {WAIT_TIMEOUT:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn create(scope: &Scope, id: &DiscussionId) {
        fs::create_dir(scope.collection().join(id.value())).unwrap();
        wait(|| scope.has(id));
    }
    fn content_watcher(scope: &Scope) -> (FileWatcher, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel();
        let options = FileWatcherOptions::new(
            scope.root.path(),
            WatchCallbacks::new(move |path| {
                tx.send(path.value()).unwrap();
                Ok(())
            }),
        )
        .unwrap();
        (
            FileWatcher::new(
                scope.root.path(),
                &scope.sentinels.path().join("content"),
                options,
            )
            .unwrap(),
            rx,
        )
    }
    fn content_sentinel(
        scope: &Scope,
        watcher: &FileWatcher,
        rx: &mpsc::Receiver<String>,
        name: &str,
        body: &str,
    ) {
        fs::write(scope.root.path().join(name), body).unwrap();
        assert!(watcher.barrier());
        let seen = rx.try_iter().collect::<Vec<_>>();
        assert!(seen.iter().any(|path| path == name), "{seen:?}");
        assert!(
            seen.iter().all(|path| !path.contains(".plainbase")),
            "{seen:?}"
        );
    }

    #[test]
    fn routing_table() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-watcher/routing.tsv"
        ));
        let mut count = 0;
        for line in cases.lines() {
            let fields = line.split('\t').collect::<Vec<_>>();
            let role = if fields[0] == "APP" {
                DiscussionWatchRole::App
            } else {
                DiscussionWatchRole::Collection
            };
            let expected = match fields[2] {
                "collection" => DiscussionRoute::Collection,
                "discussion" => {
                    DiscussionRoute::Discussion(DiscussionId::require(fields[1]).unwrap())
                }
                "ignore" => DiscussionRoute::Ignore,
                other => panic!("bad fixture outcome: {other}"),
            };
            assert_eq!(
                DiscussionRouting::route(role, fields[1]),
                expected,
                "{line}"
            );
            count += 1;
        }
        assert_eq!(count, 11);
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_folder_created_deleted_or_renamed_in_the_collection_raises_discussion_changed() {
        let scope = Scope::new();
        scope.prepare();
        let watcher = scope.start(Duration::from_secs(60));
        let created = id(0x102);
        create(&scope, &created);
        fs::remove_dir(scope.collection().join(created.value())).unwrap();
        wait(|| {
            lock(&scope.sink.discussions)
                .iter()
                .filter(|id| **id == created)
                .count()
                == 2
        });
        let moved = id(0x103);
        let incoming = scope
            .root
            .path()
            .join(format!("incoming-{}", moved.value()));
        fs::create_dir(&incoming).unwrap();
        fs::rename(incoming, scope.collection().join(moved.value())).unwrap();
        wait(|| scope.has(&moved));
        fs::rename(
            scope.collection().join(moved.value()),
            scope
                .root
                .path()
                .join(format!("departed-{}", moved.value())),
        )
        .unwrap();
        wait(|| {
            lock(&scope.sink.discussions)
                .iter()
                .filter(|id| **id == moved)
                .count()
                == 2
        });
        watcher.close().unwrap();
        assert_eq!(
            *lock(&scope.sink.discussions),
            vec![created.clone(), created, moved.clone(), moved]
        );
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn nested_dot_plainbase_reaches_neither_content_nor_the_sink() {
        let scope = Scope::new();
        scope.prepare();
        fs::create_dir(scope.root.path().join("docs")).unwrap();
        let (content, rx) = content_watcher(&scope);
        let watcher = scope.start(Duration::from_secs(60));
        let ordinary = id(0x104);
        create(&scope, &ordinary);
        let nested = scope
            .root
            .path()
            .join(format!("docs/.plainbase/discussions/{}", id(0x105).value()));
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("note.md"), "nested marker data").unwrap();
        content_sentinel(
            &scope,
            &content,
            &rx,
            "docs/after.md",
            "ordinary content sentinel",
        );
        watcher.close().unwrap();
        assert_eq!(*lock(&scope.sink.discussions), vec![ordinary]);
        assert!(content.barrier());
        content.close().unwrap();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn the_content_watcher_is_unchanged_and_never_hears_the_collection() {
        let scope = Scope::new();
        scope.prepare();
        fs::create_dir(scope.root.path().join("docs")).unwrap();
        let (content, rx) = content_watcher(&scope);
        let watcher = scope.start(Duration::from_secs(60));
        content_sentinel(
            &scope,
            &content,
            &rx,
            "docs/sentinel.md",
            "plain content sentinel",
        );
        create(&scope, &id(0x106));
        assert!(content.barrier());
        assert!(rx.try_iter().all(|path| !path.starts_with(".plainbase")));
        watcher.close().unwrap();
        content.close().unwrap();
    }

    #[test]
    fn a_symlinked_plainbase_is_never_registered_or_followed() {
        let scope = Scope::new();
        let target = Scope::new();
        target.prepare();
        std::os::unix::fs::symlink(
            target.root.path().join(".plainbase"),
            scope.root.path().join(".plainbase"),
        )
        .unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let calls = attempts.clone();
        let watcher = scope.start_with(
            SHORT,
            Arc::new(move |app, sentinel, options| {
                calls.fetch_add(1, Ordering::Relaxed);
                native_backend(app, sentinel, options)
            }),
        );
        fs::create_dir(target.collection().join(id(0x107).value())).unwrap();
        wait(|| refresh_passes(&watcher) >= 2);
        assert_eq!(attempts.load(Ordering::Relaxed), 0);
        assert!(lock(&scope.sink.discussions).is_empty());
    }

    #[derive(Debug)]
    struct FakeBackend {
        tx: mpsc::Sender<WatchEvent>,
        rx: Mutex<mpsc::Receiver<WatchEvent>>,
        polls: AtomicUsize,
        refreshes: AtomicUsize,
        fail_refresh: AtomicBool,
        crash_refresh: AtomicBool,
        uncovered: Mutex<Vec<PathBuf>>,
        fail_close: AtomicBool,
        closed: AtomicBool,
    }
    impl FakeBackend {
        fn new() -> Arc<Self> {
            let (tx, rx) = mpsc::channel();
            Arc::new(Self {
                tx,
                rx: Mutex::new(rx),
                polls: AtomicUsize::new(0),
                refreshes: AtomicUsize::new(0),
                fail_refresh: AtomicBool::new(false),
                crash_refresh: AtomicBool::new(false),
                uncovered: Mutex::default(),
                fail_close: AtomicBool::new(false),
                closed: AtomicBool::new(false),
            })
        }
        fn emit(&self, event: WatchEvent) {
            self.tx.send(event).unwrap();
        }
        fn created(&self, path: PathBuf) {
            self.emit(WatchEvent::Change {
                path,
                kind: WatchChangeKind::Created,
                directory: true,
            });
        }
    }
    impl WatchBackend for FakeBackend {
        fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
            self.polls.fetch_add(1, Ordering::Relaxed);
            match lock(&self.rx).recv_timeout(timeout) {
                Ok(event) => Ok(Some(event)),
                Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
                Err(error) => Err(RootStoreError::Other(Box::new(error))),
            }
        }
        fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
            self.emit(WatchEvent::Barrier(reply));
            Ok(())
        }
        fn wake(&self) {
            self.emit(WatchEvent::Wake);
        }
        fn flush(&self, _: Instant) -> Result<(), WatchFlushError> {
            Ok(())
        }
        fn sentinel_dir(&self) -> Option<&Path> {
            None
        }
        fn directory_count(&self) -> usize {
            2
        }
        fn refresh(&self) -> Result<WatchRegistration, RootStoreError> {
            self.refreshes.fetch_add(1, Ordering::Relaxed);
            if self.fail_refresh.load(Ordering::Relaxed) {
                return Err(RootStoreError::Io(io::Error::other("registration failed")));
            }
            if self.crash_refresh.load(Ordering::Relaxed) {
                return Err(RootStoreError::Other(Box::new(io::Error::other(
                    "registration crashed",
                ))));
            }
            Ok(WatchRegistration {
                uncovered: lock(&self.uncovered).clone(),
                complete: true,
            })
        }
        fn register_subtree(&self, _: &Path) -> Result<WatchRegistration, RootStoreError> {
            self.refresh()
        }
        fn close(&self) -> Result<(), RootStoreError> {
            self.closed.store(true, Ordering::Release);
            self.wake();
            if self.fail_close.load(Ordering::Relaxed) {
                return Err(RootStoreError::Io(io::Error::other("close failed")));
            }
            Ok(())
        }
    }

    #[test]
    fn discussion_log_start_and_restart_are_silent() {
        let scope = Scope::new();
        scope.prepare();
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = attempts.clone();
        let logs = capture(|| {
            let watcher = scope.start_with(
                SHORT,
                Arc::new(move |_, _, _| {
                    seen.fetch_add(1, Ordering::Relaxed);
                    Ok(FakeBackend::new())
                }),
            );
            fs::rename(scope.collection(), scope.root.path().join("held")).unwrap();
            fs::create_dir(scope.collection()).unwrap();
            wait(|| attempts.load(Ordering::Relaxed) >= 2);
            watcher.close().unwrap();
        });
        assert_eq!(logs, vec![]);
    }

    fn changed_app_logs(change: &str) -> Vec<(tracing::Level, String)> {
        let scope = Scope::new();
        scope.prepare();
        capture(|| {
            let backend = FakeBackend::new();
            let watching = backend.clone();
            let mut root = scope.root_watch();
            let sinks: Sinks = Arc::new(vec![(root.path.clone(), root.sink.clone())]);
            root.refresh(&sinks, Duration::from_secs(60), &move |_, _, _| {
                Ok(watching.clone())
            });
            let app = scope.root.path().join(".plainbase");
            if change == "deleted" {
                fs::remove_dir_all(&app).unwrap();
            } else {
                fs::rename(&app, scope.root.path().join("held")).unwrap();
                if change == "replaced" {
                    let staging = scope.root.path().join("staging");
                    fs::create_dir_all(staging.join("discussions")).unwrap();
                    fs::rename(staging, &app).unwrap();
                }
            }
            // A cancelled app key takes the same probe path as the idle liveness check.
            backend.emit(WatchEvent::KeyCancelled(Some(app)));
            wait(|| root.failed.load(Ordering::Acquire));
            root.stop();
        })
        .into_iter()
        .filter(|(_, message)| !message.starts_with("watching "))
        .collect()
    }

    #[test]
    fn discussion_log_plainbase_renamed_is_silent() {
        assert_eq!(changed_app_logs("renamed"), vec![]);
    }

    #[test]
    fn discussion_log_plainbase_deleted_is_silent() {
        assert_eq!(changed_app_logs("deleted"), vec![]);
    }

    #[test]
    fn discussion_log_plainbase_replaced_by_rename_is_silent() {
        assert_eq!(changed_app_logs("replaced"), vec![]);
    }

    #[test]
    fn discussion_log_collection_replaced_by_rename_is_silent() {
        let scope = Scope::new();
        scope.prepare();
        let logs = capture(|| {
            let backend = FakeBackend::new();
            let watching = backend.clone();
            let watcher = scope.start_with(
                Duration::from_secs(60),
                Arc::new(move |_, _, _| Ok(watching.clone())),
            );
            fs::remove_dir(scope.collection()).unwrap();
            let staging = scope.root.path().join("staging");
            fs::create_dir(&staging).unwrap();
            fs::rename(staging, scope.collection()).unwrap();
            backend.emit(WatchEvent::KeyCancelled(Some(scope.collection())));
            let (tx, rx) = mpsc::channel();
            backend.fence(tx).unwrap();
            rx.recv_timeout(Duration::from_secs(30)).unwrap();
            watcher.close().unwrap();
        });
        assert_eq!(
            logs.into_iter()
                .filter(|(_, message)| !message.starts_with("watching "))
                .collect::<Vec<_>>(),
            vec![]
        );
    }

    #[test]
    fn discussion_log_overflow_is_silent() {
        let scope = Scope::new();
        scope.prepare();
        let logs = capture(|| {
            let backend = FakeBackend::new();
            let watching = backend.clone();
            let watcher = scope.start_with(
                Duration::from_secs(60),
                Arc::new(move |_, _, _| Ok(watching.clone())),
            );
            backend.emit(WatchEvent::Overflow(None));
            let (tx, rx) = mpsc::channel();
            backend.fence(tx).unwrap();
            rx.recv_timeout(Duration::from_secs(30)).unwrap();
            assert_eq!(scope.sink.collections.load(Ordering::Relaxed), 2);
            watcher.close().unwrap();
        });
        assert_eq!(
            logs.into_iter()
                .filter(|(_, message)| !message.starts_with("watching "))
                .collect::<Vec<_>>(),
            vec![]
        );
    }

    #[test]
    fn discussion_log_registration_failure_names_the_path() {
        let scope = Scope::new();
        scope.prepare();
        let logs = capture(|| {
            scope
                .start_with(
                    Duration::from_secs(60),
                    Arc::new(|_, _, _| {
                        let backend = FakeBackend::new();
                        backend.fail_refresh.store(true, Ordering::Relaxed);
                        Ok(backend)
                    }),
                )
                .close()
                .unwrap();
        });
        assert_eq!(
            logs,
            vec![(
                tracing::Level::WARN,
                format!(
                    "discussion watcher could not inspect {}: registration failed; that root will retry on the next tick",
                    scope.root.path().join(".plainbase").display()
                )
            )]
        );
    }

    #[test]
    fn discussion_log_close_failure_has_no_retry_suffix() {
        let scope = Scope::new();
        scope.prepare();
        let backend = FakeBackend::new();
        backend.fail_close.store(true, Ordering::Relaxed);
        let logs = capture(|| {
            let watcher = scope.start_with(
                Duration::from_secs(60),
                Arc::new(move |_, _, _| Ok(backend.clone())),
            );
            watcher.close().unwrap();
        });
        let logs = logs
            .into_iter()
            .filter(|(_, message)| !message.starts_with("watching "))
            .collect::<Vec<_>>();
        assert_eq!(
            logs,
            vec![(
                tracing::Level::WARN,
                "closing the discussion watch service failed: close failed".into()
            )]
        );
    }

    #[test]
    fn discussion_log_failed_tick_uses_retry_failed() {
        let scope = Scope::new();
        scope.prepare();
        let calls = Arc::new(AtomicUsize::new(0));
        let attempts = calls.clone();
        let logs = capture(|| {
            let watcher = scope.start_with(
                SHORT,
                Arc::new(move |_, _, _| {
                    attempts.fetch_add(1, Ordering::Relaxed);
                    Err(RootStoreError::Io(io::Error::other("service unavailable")))
                }),
            );
            wait(|| {
                calls.load(Ordering::Relaxed) >= 2
                    && scope.sink.collections.load(Ordering::Relaxed) >= 2
            });
            watcher.close().unwrap();
        });
        assert_eq!(logs[0], (tracing::Level::WARN, "discussion watch service could not start; periodic scans will retry: service unavailable".into()));
        assert!(logs[1..].iter().all(|entry| *entry == (tracing::Level::WARN, "discussion watch service retry failed; periodic scans will retry: service unavailable".into())), "{logs:?}");
    }

    #[test]
    fn close_inside_a_sink_sets_stopping_before_returning() {
        let scope = Scope::new();
        let watcher = scope.start(Duration::from_secs(60));
        let result = signal(|| {
            assert!(watcher.close().is_err());
            assert!(
                *lock(&watcher.stopping.0),
                "close returned without stopping the supervisor"
            );
        });
        watcher.close().unwrap();
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn dropping_inside_a_sink_stops_the_supervisor_and_backend() {
        struct DropSink(Mutex<Option<DiscussionWatcher>>);
        impl DiscussionWatchSink for DropSink {
            fn discussion_changed(&self, _: &DiscussionId) {
                drop(lock(&self.0).take());
            }
            fn collection_changed(&self) {}
        }
        let scope = Scope::new();
        scope.prepare();
        let sink = Arc::new(DropSink(Mutex::new(None)));
        let backend = FakeBackend::new();
        let watching = backend.clone();
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[scope.root.path().to_owned()],
            scope.sentinels.path(),
            |_| sink.clone(),
            Duration::from_secs(60),
            Arc::new(move |_, _, _| Ok(watching.clone())),
        )
        .unwrap();
        *lock(&sink.0) = Some(watcher);
        backend.created(scope.collection().join(id(1).value()));
        wait(|| backend.closed.load(Ordering::Acquire));
        assert!(lock(&sink.0).is_none());
    }

    #[test]
    fn discussion_log_registration_helper_and_coverage_use_the_profile() {
        let scope = Scope::new();
        scope.prepare();
        let app = scope.root.path().join(".plainbase");
        let logs = capture(|| {
            let backend = FakeBackend::new();
            let watching = backend.clone();
            let watcher = scope.start_with(
                Duration::from_secs(60),
                Arc::new(move |app, _, options| {
                    assert!(!FileWatcher::log_registration_failure(
                        app,
                        &io::Error::from(io::ErrorKind::NotFound)
                    ));
                    let error = io::Error::other("watch limit reached");
                    assert!(FileWatcher::log_registration_failure(app, &error));
                    assert!(FileWatcher::log_registration_failure(app, &error));
                    assert!(FileWatcher::log_registration_failure(
                        &app.join("staging"),
                        &error
                    ));
                    // Both transitions must remain silent, including the content-only inotify advice.
                    watching.emit(WatchEvent::Coverage(vec![app.to_owned()]));
                    watching.emit(WatchEvent::Coverage(vec![]));
                    assert_eq!(options.mode, WatchMode::TwoLevels);
                    Ok(watching.clone())
                }),
            );
            let (tx, rx) = mpsc::channel();
            backend.fence(tx).unwrap();
            rx.recv_timeout(Duration::from_secs(30)).unwrap();
            watcher.close().unwrap();
        });
        assert_eq!(
            logs,
            vec![(
                tracing::Level::WARN,
                format!(
                    "discussion watcher could not inspect {}: watch limit reached; that root will retry on the next tick",
                    app.display()
                )
            )]
        );
    }

    #[test]
    fn discussion_log_registration_uses_the_declared_root_alias() {
        let scope = Scope::new();
        scope.prepare();
        let alias = scope.sentinels.path().join("root-alias");
        std::os::unix::fs::symlink(scope.root.path(), &alias).unwrap();
        let logs = capture(|| {
            DiscussionWatcher::start_with_backend_factory(
                std::slice::from_ref(&alias),
                scope.sentinels.path(),
                |_| scope.sink.clone(),
                Duration::from_secs(60),
                Arc::new(|app, _, _| {
                    assert!(FileWatcher::log_registration_failure(
                        &app.canonicalize().unwrap(),
                        &io::Error::other("watch limit reached")
                    ));
                    Ok(FakeBackend::new())
                }),
            )
            .unwrap()
            .close()
            .unwrap();
        });
        assert_eq!(
            logs,
            vec![(
                tracing::Level::WARN,
                format!(
                    "discussion watcher could not inspect {}: watch limit reached; that root will retry on the next tick",
                    alias.join(".plainbase").display()
                )
            )]
        );
    }

    #[test]
    fn discussion_log_service_failure_warns_and_restarts() {
        let scope = Scope::new();
        scope.prepare();
        let calls = Arc::new(AtomicUsize::new(0));
        let attempts = calls.clone();
        let logs = capture(|| {
            let watcher = scope.start_with(
                SHORT,
                Arc::new(move |_, _, _| {
                    let backend = FakeBackend::new();
                    if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                        backend.emit(WatchEvent::Died(RootStoreError::Io(io::Error::other(
                            "poll failed",
                        ))));
                    }
                    Ok(backend)
                }),
            );
            wait(|| calls.load(Ordering::Relaxed) >= 2);
            watcher.close().unwrap();
        });
        assert_eq!(logs, vec![(tracing::Level::WARN, "discussion watcher fell back to periodic registration; periodic scans will retry: poll failed".into())]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_discussion_log_native_replacements_are_silent() {
        for change in ["renamed", "deleted", "replaced", "collection"] {
            let scope = Scope::new();
            scope.prepare();
            let logs = capture(|| {
                let watcher = scope.start(SHORT);
                let app = scope.root.path().join(".plainbase");
                match change {
                    "deleted" => fs::remove_dir_all(&app).unwrap(),
                    "collection" => {
                        fs::remove_dir(scope.collection()).unwrap();
                        let staging = scope.root.path().join("staging");
                        fs::create_dir(&staging).unwrap();
                        fs::rename(staging, scope.collection()).unwrap();
                    }
                    _ => {
                        fs::rename(&app, scope.root.path().join("held")).unwrap();
                        if change == "replaced" {
                            let staging = scope.root.path().join("staging");
                            fs::create_dir_all(staging.join("discussions")).unwrap();
                            fs::rename(staging, &app).unwrap();
                        }
                    }
                }
                let passes = refresh_passes(&watcher);
                wait(|| refresh_passes(&watcher) >= passes + 2);
                if change == "renamed" || change == "deleted" {
                    scope.prepare();
                    let passes = refresh_passes(&watcher);
                    wait(|| refresh_passes(&watcher) >= passes + 2);
                }
                create(&scope, &id(1));
                watcher.close().unwrap();
            });
            assert_eq!(logs, vec![], "{change}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_discussion_log_registration_io_failure_has_no_content_warning() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            eprintln!("registration permission denial requires a non-root user");
            return;
        }
        let scope = Scope::new();
        scope.prepare();
        fs::set_permissions(scope.collection(), fs::Permissions::from_mode(0o000)).unwrap();
        let logs = capture(|| scope.start(Duration::from_secs(60)).close().unwrap());
        fs::set_permissions(scope.collection(), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert_eq!(logs[0].0, tracing::Level::WARN);
        assert!(
            logs[0].1.starts_with(&format!(
                "discussion watcher could not inspect {}: ",
                scope.collection().display()
            )),
            "{logs:?}"
        );
        assert!(
            logs[0]
                .1
                .ends_with("; that root will retry on the next tick"),
            "{logs:?}"
        );
    }

    const PERMISSION_CASE: &str = "PLAINBASE_DISCUSSION_PERMISSION_CASE";
    const PERMISSION_LINE: &str = "discussion-log\t";
    const SUPERVISOR: &str = "plainbase-discussion-watcher";
    const RESCAN: &str = "plainbase-discussion-rescan";

    // Name, denied directory under the root, its mode, the tick after which it is restored, and the tick count.
    const PERMISSION_CASES: [(&str, &str, u32, Option<usize>, usize); 5] = [
        ("plainbase-000", ".plainbase", 0o000, None, 4),
        ("plainbase-100", ".plainbase", 0o100, None, 4),
        ("discussions-000", ".plainbase/discussions", 0o000, None, 4),
        ("plainbase-100-recovery", ".plainbase", 0o100, Some(2), 5),
        (
            "discussions-000-recovery",
            ".plainbase/discussions",
            0o000,
            Some(2),
            5,
        ),
    ];

    struct Global(Arc<Mutex<Vec<String>>>);
    struct Message(String);
    impl tracing::field::Visit for Message {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }
    impl tracing::Subscriber for Global {
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Also used as a thread-local subscriber, which must not cache another thread's interest globally.
            tracing::subscriber::Interest::sometimes()
        }
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut message = Message(String::new());
            event.record(&mut message);
            let thread = match thread::current().name() {
                Some(name) if name.starts_with("plainbase-") => name.to_owned(),
                _ => "caller".to_owned(),
            };
            let metadata = event.metadata();
            lock(&self.0).push(format!(
                "{thread}\t{}\t{}\t{}",
                metadata.level(),
                metadata.target(),
                message.0
            ));
        }
    }

    /// Like `capture`, but each line also names its thread and target.
    fn capture_lines(block: impl FnOnce()) -> Vec<String> {
        let logs = Arc::new(Mutex::new(Vec::new()));
        let _interest_guard = tracing::Dispatch::new(Global(Arc::clone(&logs)));
        tracing::subscriber::with_default(Global(Arc::clone(&logs)), block);
        lock(&logs).clone()
    }

    #[test]
    fn discussion_log_partial_construction_warns_before_its_close_failure() {
        let scope = Scope::new();
        scope.prepare();
        let logs = capture_lines(|| {
            scope
                .start_with(
                    Duration::from_secs(60),
                    Arc::new(|_, _, _| {
                        let backend = FakeBackend::new();
                        backend.crash_refresh.store(true, Ordering::Relaxed);
                        backend.fail_close.store(true, Ordering::Relaxed);
                        Ok(backend)
                    }),
                )
                .close()
                .unwrap();
        });
        assert_eq!(
            logs,
            vec![
                "caller\tWARN\tplainbase_fs::discussion_watcher\tdiscussion watcher fell back to periodic registration; periodic scans will retry: registration crashed",
                "caller\tWARN\tplainbase_fs::discussion_watcher\tclosing the failed discussion watch service failed: close failed",
            ]
        );
    }

    #[test]
    fn discussion_log_failed_service_close_follows_the_fallback() {
        let scope = Scope::new();
        scope.prepare();
        let calls = Arc::new(AtomicUsize::new(0));
        let attempts = calls.clone();
        let logs = capture_lines(|| {
            let watcher = scope.start_with(
                SHORT,
                Arc::new(move |_, _, _| {
                    let backend = FakeBackend::new();
                    if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                        backend.fail_close.store(true, Ordering::Relaxed);
                        backend.emit(WatchEvent::Died(RootStoreError::Io(io::Error::other(
                            "poll failed",
                        ))));
                    }
                    Ok(backend)
                }),
            );
            wait(|| calls.load(Ordering::Relaxed) >= 2);
            watcher.close().unwrap();
        });
        assert_eq!(
            logs,
            vec![
                "plainbase-file-watcher\tWARN\tplainbase_fs::discussion_watcher\tdiscussion watcher fell back to periodic registration; periodic scans will retry: poll failed",
                "plainbase-discussion-watcher\tWARN\tplainbase_fs::discussion_watcher\tclosing the failed discussion watch service failed: close failed",
            ]
        );
    }

    #[test]
    fn a_directory_that_vanishes_before_registration_is_an_inspection_failure() {
        let scope = Scope::new();
        let root = scope.root_watch();
        let app = scope.root.path().join(".plainbase");
        let logs = capture_lines(|| assert!(root.readable(&app).is_err()));
        assert_eq!(
            logs,
            vec![format!(
                "caller\tWARN\tplainbase_fs::discussion_watcher\tdiscussion watcher could not inspect {}: {}; that root will retry on the next tick",
                app.display(),
                io::Error::from_raw_os_error(libc::ENOENT)
            )]
        );
    }

    #[test]
    fn an_unregistered_app_or_collection_leaves_its_retry_to_the_tick() {
        for (child, retried) in [
            (".plainbase/discussions", true),
            (".plainbase", true),
            (".plainbase/cache", false),
        ] {
            let scope = Scope::new();
            scope.prepare();
            let calls = Arc::new(AtomicUsize::new(0));
            let attempts = calls.clone();
            let uncovered = scope.root.path().join(child);
            let logs = capture_lines(|| {
                let watcher = scope.start_with(
                    SHORT,
                    Arc::new(move |_, _, _| {
                        attempts.fetch_add(1, Ordering::Relaxed);
                        let backend = FakeBackend::new();
                        lock(&backend.uncovered).push(uncovered.clone());
                        Ok(backend)
                    }),
                );
                let passes = refresh_passes(&watcher);
                wait(|| refresh_passes(&watcher) >= passes + 3);
                watcher.close().unwrap();
            });
            assert_eq!(logs, Vec::<String>::new(), "{child}");
            // A failed start is retried on every refresh pass; a watcher missing only an unrelated child keeps running.
            let attempts = calls.load(Ordering::Relaxed);
            if retried {
                assert!(attempts >= 3, "{child}: {attempts}");
            } else {
                assert_eq!(attempts, 1, "{child}");
            }
        }
    }

    struct TickMarks {
        denied: PathBuf,
        restore_after: Option<usize>,
        last: usize,
        ticks: AtomicUsize,
    }
    impl TickMarks {
        /// Runs on the supervisor after each refresh pass, so its mark follows that pass's lines.
        fn after_pass(&self, stopping: &(Mutex<bool>, Condvar)) {
            use std::os::unix::fs::PermissionsExt;
            let tick = self.ticks.fetch_add(1, Ordering::SeqCst) + 1;
            tracing::info!(target: "probe", "-- after tick {tick}");
            if self.restore_after == Some(tick) {
                fs::set_permissions(&self.denied, fs::Permissions::from_mode(0o700)).unwrap();
                tracing::info!(target: "probe", "-- permissions restored");
            }
            if tick == self.last {
                *lock(&stopping.0) = true;
            }
        }
    }

    /// One permission case under a process-global subscriber, so every thread is captured. It does nothing unless
    /// `discussion_permission_logs_follow_the_tick_cadence` runs it in a child process.
    #[test]
    fn discussion_permission_log_child() {
        use std::os::unix::fs::PermissionsExt;
        let Ok(case) = std::env::var(PERMISSION_CASE) else {
            return;
        };
        let fields = case.split('\n').collect::<Vec<_>>();
        let (_, denied, mode, restore_after, last) = PERMISSION_CASES
            .into_iter()
            .find(|case| case.0 == fields[0])
            .unwrap();
        let root = PathBuf::from(fields[1]);
        let logs = Arc::new(Mutex::new(Vec::new()));
        tracing::subscriber::set_global_default(Global(logs.clone())).unwrap();
        let denied = root.join(denied);
        fs::set_permissions(&denied, fs::Permissions::from_mode(mode)).unwrap();
        let marks = Arc::new(TickMarks {
            denied,
            restore_after,
            last,
            ticks: AtomicUsize::new(0),
        });
        // Armed before the supervisor exists, so the hook marks every pass and stops the supervisor after the last.
        let passes = Arc::new(RefreshPasses::default());
        let hook_marks = marks.clone();
        assert!(
            passes
                .after
                .set(Box::new(move |stopping: &(Mutex<bool>, Condvar)| {
                    hook_marks.after_pass(stopping)
                }))
                .is_ok()
        );
        ARMED_PASSES.set(Some(passes));
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[root],
            Path::new(fields[2]),
            |_| Arc::new(NoOpSink),
            SHORT,
            Arc::new(native_backend),
        )
        .unwrap();
        wait(|| marks.ticks.load(Ordering::SeqCst) >= last);
        watcher.close().unwrap();
        for line in lock(&logs).iter() {
            println!("{PERMISSION_LINE}{line}");
        }
    }

    #[test]
    fn discussion_permission_logs_follow_the_tick_cadence() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            eprintln!(
                "permission denial cannot be reproduced as root; run this test as a non-root user"
            );
            return;
        }
        let cause = io::Error::from_raw_os_error(libc::EACCES);
        let (mut observed, mut wanted) = (Vec::new(), Vec::new());
        for (name, denied, _, restore_after, last) in PERMISSION_CASES {
            let scope = Scope::new();
            scope.prepare();
            let denied = scope.root.path().join(denied);
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "discussion_watcher::tests::discussion_permission_log_child",
                    "--nocapture",
                    "--test-threads=1",
                    "-q",
                ])
                .env(
                    PERMISSION_CASE,
                    format!(
                        "{name}\n{}\n{}",
                        scope.root.path().display(),
                        scope.sentinels.path().display()
                    ),
                )
                .output()
                .unwrap();
            let _ = fs::set_permissions(&denied, fs::Permissions::from_mode(0o700));
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "{name}: {stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let warn = |thread: &str| {
                format!(
                    "{thread}\tWARN\tplainbase_fs::discussion_watcher\tdiscussion watcher could not inspect {}: {cause}; that root will retry on the next tick",
                    denied.display()
                )
            };
            let info = format!(
                "{SUPERVISOR}\tINFO\tplainbase_fs::discussion_watcher\tdiscussion watcher resumed attribute checks after {}: {cause}",
                denied.display()
            );
            let mark = |text: &str| format!("{SUPERVISOR}\tINFO\tprobe\t{text}");
            // The watcher warns on the caller at start, then each failing tick resumes and warns again.
            let mut expected = vec![warn("caller")];
            for tick in 1..=last {
                match restore_after {
                    Some(restored) if tick == restored + 1 => expected.push(info.clone()),
                    Some(restored) if tick > restored => {}
                    _ => expected.extend([info.clone(), warn(SUPERVISOR)]),
                }
                expected.push(mark(&format!("-- after tick {tick}")));
                if restore_after == Some(tick) {
                    expected.push(mark("-- permissions restored"));
                }
            }
            let logs = stdout
                .lines()
                .filter_map(|line| line.strip_prefix(PERMISSION_LINE))
                .map(str::to_owned)
                .collect::<Vec<_>>();
            observed.push((name, logs));
            wanted.push((name, expected));
        }
        assert_eq!(observed, wanted);
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_discussion_overflow_rescans_and_never_touches_content() {
        let a = Scope::new();
        let b = Scope::new();
        a.prepare();
        b.prepare();
        fs::create_dir(a.root.path().join("docs")).unwrap();
        let (content, rx) = content_watcher(&a);
        let backend_a = FakeBackend::new();
        let backend_b = FakeBackend::new();
        let fa = backend_a.clone();
        let fb = backend_b.clone();
        let app_a = a.root.path().join(".plainbase");
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[a.root.path().to_owned(), b.root.path().to_owned()],
            a.sentinels.path(),
            |root| {
                if root == a.root.path() {
                    a.sink.clone()
                } else {
                    b.sink.clone()
                }
            },
            // Periodic scans also signal both roots, so keep them outside this test's waits.
            Duration::from_secs(5 * 60),
            Arc::new(move |app, _, _| {
                if app == app_a {
                    Ok(fa.clone())
                } else {
                    Ok(fb.clone())
                }
            }),
        )
        .unwrap();
        backend_a.emit(WatchEvent::Overflow(None));
        wait(|| {
            a.sink.collections.load(Ordering::Relaxed) >= 2
                && b.sink.collections.load(Ordering::Relaxed) >= 2
        });
        let after = id(0x199);
        fs::create_dir(a.collection().join(after.value())).unwrap();
        backend_a.created(a.collection().join(after.value()));
        wait(|| a.has(&after));
        content_sentinel(
            &a,
            &content,
            &rx,
            "docs/positive.md",
            "content still watched",
        );
        watcher.close().unwrap();
        content.close().unwrap();
    }

    #[test]
    fn replacing_the_collection_keeps_only_its_current_watch_key() {
        let scope = Scope::new();
        scope.prepare();
        let app = scope.root.path().join(".plainbase");
        let collection = scope.collection();
        let registrations = Arc::new(Mutex::new(Vec::new()));
        let seen = registrations.clone();
        let watcher = scope.start_with(
            SHORT,
            Arc::new(move |app, _, options| {
                assert_eq!(options.mode, WatchMode::TwoLevels);
                let collection = app.join("discussions");
                let key = identity(&fs::symlink_metadata(&collection).map_err(RootStoreError::Io)?);
                let backend = FakeBackend::new();
                lock(&seen).push((app.to_owned(), collection, key, backend.clone()));
                Ok(backend)
            }),
        );
        let mut current_key = identity(&fs::symlink_metadata(&collection).unwrap());
        for index in 0..5 {
            let held = app.join(format!("discussions-held-{index}"));
            fs::rename(&collection, &held).unwrap();
            fs::create_dir(&collection).unwrap();
            let replacement_key = identity(&fs::symlink_metadata(&collection).unwrap());
            assert_ne!(replacement_key, current_key);
            wait(|| lock(&registrations).len() >= index + 2);
            let registered = lock(&registrations);
            let active = registered
                .iter()
                .filter(|(_, _, _, backend)| !backend.closed.load(Ordering::Acquire))
                .map(|(app, path, key, _)| (app, path, *key))
                .collect::<Vec<_>>();
            assert_eq!(active, vec![(&app, &collection, replacement_key)]);
            drop(registered);
            current_key = replacement_key;
            fs::remove_dir(held).unwrap();
        }
        watcher.close().unwrap();
        assert!(
            lock(&registrations)
                .iter()
                .all(|(_, _, _, backend)| backend.closed.load(Ordering::Acquire))
        );
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_registration_ioexception_on_one_root_keeps_another_root_watched() {
        use std::os::unix::fs::PermissionsExt;

        if rustix::process::geteuid().is_root() {
            eprintln!("directory registration denial requires a non-root user");
            return;
        }
        let a = Scope::new();
        let b = Scope::new();
        let denied = a.root.path().join(".plainbase");
        fs::create_dir(&denied).unwrap();
        b.prepare();
        // FSEvents has one recursive stream. Its directory access is checked before stream creation.
        #[cfg(target_os = "macos")]
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o300)).unwrap();
        #[cfg(target_os = "linux")]
        let denied_at_registration = denied.clone();
        let mut watcher = None;
        let logs = capture(|| {
            watcher = Some(DiscussionWatcher::start_with_backend_factory(
                &[a.root.path().to_owned(), b.root.path().to_owned()],
                a.sentinels.path(),
                |root| {
                    if root == a.root.path() {
                        a.sink.clone()
                    } else {
                        b.sink.clone()
                    }
                },
                Duration::from_secs(60),
                Arc::new(move |app, sentinel, options| {
                    let backend = native_backend(app, sentinel, options)?;
                    // Let the supervisor's access check and backend construction succeed. Deny the
                    // inotify registration walk when it opens the directory for its first key.
                    #[cfg(target_os = "linux")]
                    if app == denied_at_registration {
                        fs::set_permissions(app, fs::Permissions::from_mode(0o300))
                            .map_err(RootStoreError::Io)?;
                    }
                    Ok(backend)
                }),
            ));
        });
        let attributes = fs::symlink_metadata(&denied);
        let opened = fs::read_dir(&denied);
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o700)).unwrap();
        let watcher = watcher.unwrap().unwrap();
        assert!(attributes.unwrap().is_dir());
        assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let failure = format!(
            "discussion watcher could not inspect {}: {}",
            denied.display(),
            io::Error::from_raw_os_error(libc::EACCES)
        );
        assert!(
            logs.iter().any(|(level, message)| {
                *level == tracing::Level::WARN && message.contains(&failure)
            }),
            "{logs:?}"
        );
        create(&b, &id(0x201));
        assert!(lock(&a.sink.discussions).is_empty());
        watcher.close().unwrap();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn an_attribute_failure_on_one_root_keeps_another_root_watched() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            eprintln!(
                "permission denial cannot be reproduced as root; run this test as a non-root user"
            );
            return;
        }
        let a = Scope::new();
        let b = Scope::new();
        a.prepare();
        b.prepare();
        struct Restore<'a>(&'a Path);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o700));
            }
        }
        fs::set_permissions(a.root.path(), fs::Permissions::from_mode(0o000)).unwrap();
        let restore = Restore(a.root.path());
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[a.root.path().to_owned(), b.root.path().to_owned()],
            a.sentinels.path(),
            |root| {
                if root == a.root.path() {
                    a.sink.clone()
                } else {
                    b.sink.clone()
                }
            },
            SHORT,
            Arc::new(native_backend),
        )
        .unwrap();
        create(&b, &id(0x198));
        assert!(lock(&a.sink.discussions).is_empty());
        drop(restore);
        wait(|| a.sink.collections.load(Ordering::Relaxed) >= 2);
        watcher.close().unwrap();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn the_first_registration_pass_signals_each_root_once() {
        struct StartSink {
            sink: Arc<RecordingSink>,
            caller: thread::ThreadId,
            start_signals: AtomicUsize,
        }
        impl DiscussionWatchSink for StartSink {
            fn discussion_changed(&self, id: &DiscussionId) {
                self.sink.discussion_changed(id);
            }
            fn collection_changed(&self) {
                // Native events can arrive while the next root is registering.
                if thread::current().id() == self.caller {
                    self.start_signals.fetch_add(1, Ordering::Relaxed);
                }
                self.sink.collection_changed();
            }
        }

        let a = Scope::new();
        let b = Scope::new();
        a.prepare();
        b.prepare();
        let caller = thread::current().id();
        let [sink_a, sink_b] = [&a, &b].map(|scope| {
            Arc::new(StartSink {
                sink: scope.sink.clone(),
                caller,
                start_signals: AtomicUsize::new(0),
            })
        });
        let registered = Arc::new(Mutex::new(Vec::new()));
        let seen = registered.clone();
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[a.root.path().to_owned(), b.root.path().to_owned()],
            a.sentinels.path(),
            |root| {
                if root == a.root.path() {
                    sink_a.clone()
                } else {
                    sink_b.clone()
                }
            },
            Duration::from_secs(60),
            Arc::new(move |app, sentinel, options| {
                assert_eq!(options.mode, WatchMode::TwoLevels);
                let backend = native_backend(app, sentinel, options)?;
                lock(&seen).push((app.to_owned(), backend.clone()));
                Ok(backend)
            }),
        )
        .unwrap();
        assert_eq!(sink_a.start_signals.load(Ordering::Relaxed), 1);
        assert_eq!(sink_b.start_signals.load(Ordering::Relaxed), 1);
        assert_eq!(
            lock(&registered)
                .iter()
                .map(|(app, backend)| (app.clone(), backend.directory_count()))
                .collect::<Vec<_>>(),
            vec![
                (a.root.path().join(".plainbase"), 2),
                (b.root.path().join(".plainbase"), 2),
            ]
        );
        for scope in [&a, &b] {
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::PermissionsExt;

                // An attribute event named "discussions" comes from the app key, without replacing either key.
                fs::set_permissions(scope.collection(), fs::Permissions::from_mode(0o700)).unwrap();
                wait(|| scope.sink.collections.load(Ordering::Relaxed) >= 2);
            }
            // On Linux, only the collection key can report this child. On macOS it is covered by the app stream.
            create(scope, &id(0x202));
        }
        watcher.close().unwrap();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn the_tick_fires_under_event_traffic_and_re_registers_a_replaced_plainbase() {
        type Registration = (PathBuf, Identity);
        struct TrafficTickSink {
            sink: Arc<RecordingSink>,
            registration: Arc<Mutex<Option<Registration>>>,
            traffic_started: Arc<AtomicBool>,
            ticks: mpsc::Sender<(bool, bool, Option<Registration>)>,
        }
        impl DiscussionWatchSink for TrafficTickSink {
            fn discussion_changed(&self, id: &DiscussionId) {
                self.sink.discussion_changed(id);
            }
            fn collection_changed(&self) {
                self.sink.collection_changed();
                // A native overflow can also signal collection changes while the producer is running. Only the
                // rescan thread is periodic; the supervisor signals after a restart.
                let thread = thread::current();
                if thread.name() == Some(RESCAN) || thread.name() == Some(SUPERVISOR) {
                    let registration = lock(&self.registration).clone();
                    let _ = self.ticks.send((
                        thread.name() == Some(RESCAN),
                        self.traffic_started.load(Ordering::Acquire),
                        registration,
                    ));
                }
            }
        }

        let scope = Scope::new();
        scope.prepare();
        let registration = Arc::new(Mutex::new(None));
        let latest = registration.clone();
        let traffic_started = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let sink = Arc::new(TrafficTickSink {
            sink: scope.sink.clone(),
            registration,
            traffic_started: traffic_started.clone(),
            ticks: tx,
        });
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[scope.root.path().to_owned()],
            scope.sentinels.path(),
            |_| sink.clone(),
            SHORT,
            Arc::new(move |app, sentinel, options| {
                let key = identity(&fs::symlink_metadata(app).map_err(RootStoreError::Io)?);
                let backend = native_backend(app, sentinel, options)?;
                *lock(&latest) = Some((app.to_owned(), key));
                Ok(backend)
            }),
        )
        .unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let traffic_running = running.clone();
        let collection = scope.collection();
        let traffic = thread::spawn(move || {
            let mut index = 0_u64;
            while traffic_running.load(Ordering::Relaxed) {
                let path = collection.join(format!("noise-{index}"));
                if fs::create_dir(&path).is_ok() {
                    traffic_started.store(true, Ordering::Release);
                    let _ = fs::remove_dir(path);
                }
                index = index.wrapping_add(1);
            }
        });
        // Always release traffic before assertions, including a failed deadline.
        let receive_tick = |matches: &dyn Fn(bool, bool, Option<&Registration>) -> bool| {
            let deadline = Instant::now() + WAIT_TIMEOUT;
            while let Ok((periodic, traffic_started, registration)) =
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if matches(periodic, traffic_started, registration.as_ref()) {
                    return true;
                }
            }
            false
        };
        let tick_seen = receive_tick(&|periodic, traffic_started, _| periodic && traffic_started);
        running.store(false, Ordering::Relaxed);
        traffic.join().unwrap();
        assert!(
            tick_seen,
            "the periodic collection callback did not reach the sink during traffic"
        );
        let app = scope.root.path().join(".plainbase");
        let old = identity(&fs::metadata(&app).unwrap());
        fs::rename(&app, scope.root.path().join(".plainbase-held")).unwrap();
        scope.prepare();
        let replacement = (app.clone(), identity(&fs::metadata(&app).unwrap()));
        assert_ne!(old, replacement.1);
        assert!(
            receive_tick(
                &|periodic, _, registration| !periodic && registration == Some(&replacement)
            ),
            "the supervisor did not register the replacement app directory {replacement:?}"
        );
        create(&scope, &id(0x108));
        watcher.close().unwrap();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_watcher_that_cannot_start_never_fails_content() {
        let scope = Scope::new();
        scope.prepare();
        fs::create_dir(scope.root.path().join("docs")).unwrap();
        let (content, rx) = content_watcher(&scope);
        let attempts = Arc::new(AtomicUsize::new(0));
        let calls = attempts.clone();
        let watcher = scope.start_with(
            SHORT,
            Arc::new(move |app, sentinel, options| {
                if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                    Err(RootStoreError::Io(io::Error::other(
                        "watch provider unavailable",
                    )))
                } else {
                    native_backend(app, sentinel, options)
                }
            }),
        );
        content_sentinel(
            &scope,
            &content,
            &rx,
            "docs/sentinel.md",
            "content watcher remains live",
        );
        wait(|| {
            attempts.load(Ordering::Relaxed) >= 2
                && scope.sink.collections.load(Ordering::Relaxed) >= 2
        });
        watcher.close().unwrap();
        content.close().unwrap();
        scope.start(Duration::ZERO).close().unwrap();
        scope.start(Duration::MAX).close().unwrap();
        DiscussionWatcher::start_with_backend_factory(
            &[scope.root.path().to_owned()],
            scope.sentinels.path(),
            |_| panic!("sink factory failed"),
            SHORT,
            Arc::new(native_backend),
        )
        .unwrap()
        .close()
        .unwrap();
    }

    #[test]
    fn two_watches_per_scope_root_and_none_for_other_roots() {
        let scope = Scope::new();
        let readonly = Scope::new();
        scope.prepare();
        readonly.prepare();
        let registered = Arc::new(Mutex::new(Vec::new()));
        let seen = registered.clone();
        let watcher = scope.start_with(
            Duration::from_secs(60),
            Arc::new(move |app, sentinel, options| {
                assert_eq!(options.mode, WatchMode::TwoLevels);
                let backend = native_backend(app, sentinel, options)?;
                lock(&seen).push((app.to_owned(), Arc::clone(&backend)));
                Ok(backend)
            }),
        );
        // Read the count after start: a per-directory backend registers on the watcher's first refresh, not on
        // construction.
        let counts: Vec<_> = lock(&registered)
            .iter()
            .map(|(path, backend)| (path.clone(), backend.directory_count()))
            .collect();
        assert_eq!(counts, vec![(scope.root.path().join(".plainbase"), 2)]);
        assert!(
            lock(&registered)
                .iter()
                .all(|(path, _)| !path.starts_with(readonly.root.path()))
        );
        watcher.close().unwrap();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn collection_events_reach_the_sink_and_never_the_content_callback() {
        let scope = Scope::new();
        fs::create_dir(scope.root.path().join(".plainbase")).unwrap();
        fs::create_dir(scope.root.path().join("docs")).unwrap();
        let (content, rx) = content_watcher(&scope);
        let watcher = scope.start(Duration::from_millis(200));
        fs::create_dir(scope.collection()).unwrap();
        wait(|| scope.sink.collections.load(Ordering::Relaxed) >= 2);
        // A folder created while the supervisor replaces the watch raises no event.
        let passes = refresh_passes(&watcher);
        wait(|| refresh_passes(&watcher) >= passes + 2);
        let discussion = id(1);
        create(&scope, &discussion);
        assert!(content.barrier());
        watcher.close().unwrap();
        content.close().unwrap();
        assert_eq!(*lock(&scope.sink.discussions), vec![discussion]);
        assert!(rx.try_iter().all(|path| !path.starts_with(".plainbase")));
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn folder_create_in_the_collection_raises_discussion_changed() {
        let scope = Scope::new();
        scope.prepare();
        let watcher = scope.start(Duration::from_millis(200));
        let discussion = id(2);
        create(&scope, &discussion);
        watcher.close().unwrap();
        assert_eq!(*lock(&scope.sink.discussions), vec![discussion]);
    }

    #[test]
    fn symlinked_collection_is_never_registered() {
        let scope = Scope::new();
        let outside = temporary_directory();
        fs::create_dir(scope.root.path().join(".plainbase")).unwrap();
        let collection = outside.path().join("discussions");
        fs::create_dir(&collection).unwrap();
        std::os::unix::fs::symlink(&collection, scope.collection()).unwrap();
        let watcher = scope.start(Duration::from_millis(200));
        fs::create_dir(collection.join(id(3).value())).unwrap();
        wait(|| refresh_passes(&watcher) >= 3);
        assert!(lock(&scope.sink.discussions).is_empty());
    }

    #[test]
    fn backend_failure_ends_its_consumer_but_ticks_and_retries_continue() {
        let scope = Scope::new();
        scope.prepare();
        let backends = Arc::new(Mutex::new(Vec::new()));
        let seen = backends.clone();
        let watcher = scope.start_with(
            SHORT,
            Arc::new(move |_, _, _| {
                let backend = FakeBackend::new();
                lock(&seen).push(backend.clone());
                Ok(backend)
            }),
        );
        let first = lock(&backends)[0].clone();
        first.emit(WatchEvent::Died(RootStoreError::Io(io::Error::other(
            "backend failed",
        ))));
        wait(|| lock(&backends).len() >= 2);
        assert!(first.closed.load(Ordering::Acquire));
        let polls = first.polls.load(Ordering::Relaxed);
        let ticks = watcher.tick_count_for_test();
        wait(|| {
            watcher.tick_count_for_test() >= ticks + 2
                && scope.sink.collections.load(Ordering::Relaxed) >= 4
        });
        assert_eq!(first.polls.load(Ordering::Relaxed), polls);
        assert!(watcher.worker_is_alive_for_test());
        assert!(scope.sink.collections.load(Ordering::Relaxed) >= 4);
        let discussion = id(0x109);
        fs::create_dir(scope.collection().join(discussion.value())).unwrap();
        lock(&backends)[1].created(scope.collection().join(discussion.value()));
        wait(|| scope.has(&discussion));
    }

    #[test]
    fn key_cancel_registration_failure_is_retried_by_the_tick() {
        let scope = Scope::new();
        scope.prepare();
        let backends = Arc::new(Mutex::new(Vec::new()));
        let seen = backends.clone();
        let watcher = scope.start_with(
            SHORT,
            Arc::new(move |_, _, _| {
                let backend = FakeBackend::new();
                lock(&seen).push(backend.clone());
                Ok(backend)
            }),
        );
        let first = lock(&backends)[0].clone();
        first.fail_refresh.store(true, Ordering::Relaxed);
        first.emit(WatchEvent::KeyCancelled(Some(
            scope.root.path().join(".plainbase"),
        )));
        wait(|| lock(&backends).len() >= 2);
        assert!(watcher.worker_is_alive_for_test());
    }

    #[test]
    fn failing_sinks_are_contained_and_their_failure_is_logged() {
        struct FailingSink;
        impl DiscussionWatchSink for FailingSink {
            fn discussion_changed(&self, _: &DiscussionId) {
                panic!("discussion callback failed");
            }
            fn collection_changed(&self) {
                panic!("collection callback failed");
            }
        }
        let sink: Arc<dyn DiscussionWatchSink> = Arc::new(FailingSink);
        let logs = capture(|| signal_collection(Path::new("/scope"), &sink));
        assert!(logs.iter().any(|(_, text)| text.contains(
            "discussion collection signal failed for /scope: collection callback failed"
        )));
        assert!(signal(|| sink.discussion_changed(&id(1))).is_err());
        let scope = Scope::new();
        scope.prepare();
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[scope.root.path().to_owned()],
            scope.sentinels.path(),
            |_| sink.clone(),
            SHORT,
            Arc::new(native_backend),
        )
        .unwrap();
        wait(|| watcher.tick_count_for_test() >= 2);
        assert!(watcher.worker_is_alive_for_test());
    }

    #[test]
    fn initial_collection_signal_precedes_events_already_queued_by_the_backend() {
        struct OrderedSink(Mutex<Vec<&'static str>>);
        impl DiscussionWatchSink for OrderedSink {
            fn discussion_changed(&self, _: &DiscussionId) {
                lock(&self.0).push("discussion");
            }
            fn collection_changed(&self) {
                lock(&self.0).push("collection");
            }
        }
        let scope = Scope::new();
        scope.prepare();
        let sink = Arc::new(OrderedSink(Mutex::new(Vec::new())));
        let backend = FakeBackend::new();
        backend.created(scope.collection().join(id(1).value()));
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[scope.root.path().to_owned()],
            scope.sentinels.path(),
            |_| sink.clone(),
            Duration::from_secs(60),
            Arc::new(move |_, _, _| Ok(backend.clone())),
        )
        .unwrap();
        wait(|| lock(&sink.0).len() == 2);
        watcher.close().unwrap();
        assert_eq!(*lock(&sink.0), vec!["collection", "discussion"]);
    }

    #[test]
    fn a_panicking_discussion_signal_does_not_stop_later_events() {
        struct RecoveringSink(AtomicBool, Mutex<Vec<DiscussionId>>);
        impl DiscussionWatchSink for RecoveringSink {
            fn discussion_changed(&self, id: &DiscussionId) {
                if !self.0.swap(true, Ordering::Relaxed) {
                    panic!("first discussion signal failed");
                }
                lock(&self.1).push(id.clone());
            }
            fn collection_changed(&self) {}
        }
        let scope = Scope::new();
        scope.prepare();
        let sink = Arc::new(RecoveringSink(
            AtomicBool::new(false),
            Mutex::new(Vec::new()),
        ));
        let backend = FakeBackend::new();
        let factory_backend = backend.clone();
        let watcher = DiscussionWatcher::start_with_backend_factory(
            &[scope.root.path().to_owned()],
            scope.sentinels.path(),
            |_| sink.clone(),
            Duration::from_secs(60),
            Arc::new(move |_, _, _| Ok(factory_backend.clone())),
        )
        .unwrap();
        backend.created(scope.collection().join(id(1).value()));
        backend.created(scope.collection().join(id(2).value()));
        wait(|| !lock(&sink.1).is_empty());
        watcher.close().unwrap();
        assert_eq!(*lock(&sink.1), vec![id(2)]);
    }

    #[test]
    fn close_wakes_the_tick_joins_workers_and_is_idempotent() {
        let scope = Scope::new();
        scope.prepare();
        let watcher = scope.start(Duration::from_secs(60));
        let start = Instant::now();
        watcher.close().unwrap();
        watcher.close().unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(!watcher.worker_is_alive_for_test());
        assert_eq!(watcher.tick_count_for_test(), 0);
    }

    #[test]
    fn nested_discussion_edits_are_left_to_the_periodic_collection_scan() {
        let scope = Scope::new();
        scope.prepare();
        let discussion = id(1);
        fs::create_dir(scope.collection().join(discussion.value())).unwrap();
        let backend = FakeBackend::new();
        let factory_backend = backend.clone();
        let watcher = scope.start_with(SHORT, Arc::new(move |_, _, _| Ok(factory_backend.clone())));
        fs::write(
            scope.collection().join(discussion.value()).join("note.md"),
            "nested marker data",
        )
        .unwrap();
        backend.created(scope.collection().join(discussion.value()).join("note.md"));
        // The tick counter moves on entry, before that tick's collection signal is delivered.
        wait(|| {
            watcher.tick_count_for_test() >= 2
                && scope.sink.collections.load(Ordering::Relaxed) >= 3
        });
        assert!(lock(&scope.sink.discussions).is_empty());
    }

    #[test]
    fn a_stalled_watcher_restart_cannot_hold_back_the_periodic_rescan() {
        let scope = Scope::new();
        scope.prepare();
        let (stalled, stall_began) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let constructions = AtomicUsize::new(0);
        let watcher = scope.start_with(
            SHORT,
            Arc::new(move |app, sentinel, options| {
                // Every restart blocks, as a native stream start can while fseventsd is slow to answer. The wait
                // outlasts the test's own, and dropping `release` ends it as soon as the test has its answer.
                if constructions.fetch_add(1, Ordering::SeqCst) > 0 {
                    let _ = stalled.send(());
                    let _ = lock(&released).recv_timeout(2 * WAIT_TIMEOUT);
                }
                native_backend(app, sentinel, options)
            }),
        );
        let app = scope.root.path().join(".plainbase");
        fs::rename(scope.collection(), app.join("discussions-displaced")).unwrap();
        fs::create_dir(scope.collection()).unwrap();
        stall_began.recv_timeout(WAIT_TIMEOUT).unwrap();
        // The old watch is closed and the new one is not live, so only a periodic scan can find this discussion.
        let moved = id(0x1a0);
        let staged = scope.root.path().join(format!("staged-{}", moved.value()));
        fs::create_dir(&staged).unwrap();
        fs::rename(&staged, scope.collection().join(moved.value())).unwrap();
        let before = scope.sink.collections.load(Ordering::SeqCst);
        let deadline = Instant::now() + WAIT_TIMEOUT;
        while scope.sink.collections.load(Ordering::SeqCst) == before && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let rescanned = scope.sink.collections.load(Ordering::SeqCst) > before;
        drop(release);
        watcher.close().unwrap();
        assert!(
            rescanned,
            "no collection signal reached the sink while the watcher restart was stalled"
        );
    }
}
