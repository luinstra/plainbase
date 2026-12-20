//! Watches a content root through a native watch backend and turns its events into change callbacks.

use crate::{
    FOLDER_META_NAME, IgnoreRules, WatchBackend, WatchChangeKind, WatchEvent, WatchRegistration,
    absolute_normalized, effective_excluded_directories, root_liveness_probe,
};
use plainbase_domain::compat::error_chain;
use plainbase_domain::content::{
    ContentPathPolicy, ContentStore, TreePath, WatchCallbackResult, WatchCallbacks, WatchCoverage,
    WatchHandle,
};
use plainbase_domain::root::BreakCause;
use plainbase_domain::service::RootStoreError;
use plainbase_lifecycle::{CleanupWarningState, CompletionWait};
use std::cell::RefCell;
use std::error::Error;
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

/// Content events schedule full passes, so even a newly created directory's event is enough to converge.
/// Coverage and observation breaks are separate from availability: an unwatched subtree still serves bytes.
pub struct FileWatcherOptions {
    pub ignore_rules: IgnoreRules,
    pub excluded: Vec<PathBuf>,
    pub policy: Arc<ContentPathPolicy>,
    pub callbacks: WatchCallbacks,
    pub root_is_alive: Box<dyn Fn() -> Result<bool, RootStoreError> + Send + Sync>,
    // Publication is load-bearing: an unmarked lost root keeps serving its carried-forward bytes as available.
    pub on_root_lost: Box<dyn Fn() -> WatchCallbackResult + Send + Sync>,
    pub liveness_interval: Duration,
    pub coverage_retry_interval: Duration,
    /// How long a delivery heartbeat may go unreported before the watcher treats its events as lost.
    pub heartbeat_timeout: Duration,
    pub mode: WatchMode,
    pub(crate) log_profile: WatchLogProfile,
}

type AttributeFailures = Arc<Mutex<Vec<(PathBuf, String)>>>;

#[derive(Debug, Clone, Default)]
pub(crate) enum WatchLogProfile {
    #[default]
    Content,
    Discussion(DiscussionLogProfile),
}

#[derive(Debug, Clone)]
pub(crate) struct DiscussionLogProfile {
    app: PathBuf,
    failures: AttributeFailures,
}

// Discussion lines belong to the discussion watcher, wherever the shared watcher code emits them.
const DISCUSSION_TARGET: &str = "plainbase_fs::discussion_watcher";

impl DiscussionLogProfile {
    /// Only the app and its collection are registered, so only those two directories carry diagnostics.
    fn registered(&self, path: &Path) -> Option<PathBuf> {
        let canonical = self.app.canonicalize().ok();
        let relative = path.strip_prefix(&self.app).or_else(|error| {
            canonical
                .as_ref()
                .ok_or(error)
                .and_then(|app| path.strip_prefix(app))
        });
        match relative {
            Ok(relative) if relative.as_os_str().is_empty() => Some(self.app.clone()),
            Ok(relative) if relative == Path::new("discussions") => Some(self.app.join(relative)),
            _ => None,
        }
    }
}

thread_local! {
    // Linux registration uses a static helper, so carry the caller's profile through backend calls.
    static BACKEND_LOG_PROFILE: RefCell<WatchLogProfile> = const { RefCell::new(WatchLogProfile::Content) };
}

struct RestoreLogProfile(WatchLogProfile);

impl Drop for RestoreLogProfile {
    fn drop(&mut self) {
        BACKEND_LOG_PROFILE.set(self.0.clone());
    }
}

impl WatchLogProfile {
    pub(crate) fn discussion(app: PathBuf, failures: AttributeFailures) -> Self {
        Self::Discussion(DiscussionLogProfile { app, failures })
    }

    fn enter(&self) -> RestoreLogProfile {
        RestoreLogProfile(BACKEND_LOG_PROFILE.replace(self.clone()))
    }

    pub(crate) fn with_backend_logs<T>(&self, body: impl FnOnce() -> T) -> T {
        let _profile = self.enter();
        body()
    }

    pub(crate) fn content(&self, log: impl FnOnce()) {
        if matches!(self, Self::Content) {
            log();
        }
    }

    pub(crate) fn inspect_failure(&self, path: &Path, error: &io::Error) {
        let Self::Discussion(profile) = self else {
            return;
        };
        let Some(path) = profile.registered(path) else {
            return;
        };
        let signature = format!("{}: {error}", path.display());
        let mut failures = lock(&profile.failures);
        if let Some((_, old)) = failures.iter_mut().find(|(p, _)| *p == path) {
            if *old == signature {
                return;
            }
            *old = signature.clone();
        } else {
            failures.push((path, signature.clone()));
        }
        tracing::warn!(
            target: DISCUSSION_TARGET,
            "discussion watcher could not inspect {signature}; that root will retry on the next tick"
        );
    }

    fn registration(
        &self,
        path: &Path,
        body: impl FnOnce() -> Result<WatchRegistration, RootStoreError>,
    ) -> Result<WatchRegistration, RootStoreError> {
        let result = self.with_backend_logs(body);
        let Self::Discussion(profile) = self else {
            return result;
        };
        let failure = match result {
            Err(RootStoreError::Io(error)) => {
                if error.kind() != io::ErrorKind::NotFound {
                    self.inspect_failure(path, &error);
                }
                RootStoreError::Io(error)
            }
            // A directory that could not be registered keeps no key, and the discussion tick retries it.
            // Failing here leaves the retry and its diagnostics to the tick rather than this consumer.
            Ok(registration)
                if registration
                    .uncovered
                    .iter()
                    .any(|uncovered| profile.registered(uncovered).is_some()) =>
            {
                RootStoreError::Io(io::Error::other(
                    "a discussion watch directory is not registered",
                ))
            }
            other => return other,
        };
        Err(RootStoreError::Other(Box::new(
            DiscussionRegistrationFailure(failure),
        )))
    }

    fn worker_failure(&self, root: &Path, failure: &RootStoreError) {
        match self {
            Self::Content => tracing::error!(
                "the watch worker for {} died; changes under it will NOT converge until a restart: {}",
                root.display(),
                error_chain(failure)
            ),
            Self::Discussion(_) if matches!(failure, RootStoreError::Io(error) if error.get_ref().is_some_and(|cause| cause.is::<DiscussionWatchDirectoryChanged>())) =>
                {}
            Self::Discussion(_) if matches!(failure, RootStoreError::Other(error) if error.is::<DiscussionRegistrationFailure>()) =>
                {}
            Self::Discussion(_) => tracing::warn!(
                target: DISCUSSION_TARGET,
                "discussion watcher fell back to periodic registration; periodic scans will retry: {}",
                error_chain(failure)
            ),
        }
    }

    fn close_backend(&self, backend: &dyn WatchBackend) -> Result<(), RootStoreError> {
        self.with_backend_logs(|| backend.close())
    }
}

#[derive(Debug)]
pub(crate) struct DiscussionWatchDirectoryChanged;

impl fmt::Display for DiscussionWatchDirectoryChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("discussion watch directory changed")
    }
}

impl Error for DiscussionWatchDirectoryChanged {}

#[derive(Debug)]
pub(crate) struct DiscussionRegistrationFailure(RootStoreError);

impl fmt::Display for DiscussionRegistrationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Error for DiscussionRegistrationFailure {}

impl fmt::Debug for FileWatcherOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileWatcherOptions")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    Recursive,
    /// Watch the reserved directory and its immediate children, without following deeper discussion trees.
    TwoLevels,
}

impl FileWatcherOptions {
    pub fn new(root: &Path, callbacks: WatchCallbacks) -> Result<Self, RootStoreError> {
        let root = absolute_normalized(root).map_err(RootStoreError::Io)?;
        // Capture the original identity once, just as the store's runtime probe does.
        let probe = root_liveness_probe(&root, || {});
        Ok(Self {
            ignore_rules: IgnoreRules::default(),
            excluded: Vec::new(),
            policy: Arc::new(ContentPathPolicy::legacy()),
            callbacks,
            root_is_alive: Box::new(move || Ok(probe(&root))),
            on_root_lost: Box::new(|| Ok(())),
            liveness_interval: FileWatcher::LIVENESS_INTERVAL,
            coverage_retry_interval: FileWatcher::COVERAGE_RETRY_INTERVAL,
            heartbeat_timeout: FileWatcher::BARRIER_TIMEOUT,
            mode: WatchMode::Recursive,
            log_profile: WatchLogProfile::Content,
        })
    }
}

struct Shared {
    root: PathBuf,
    log_root: PathBuf,
    excluded: Vec<PathBuf>,
    options: FileWatcherOptions,
    backend: Arc<dyn WatchBackend>,
    close_requested: AtomicBool,
    finished: AtomicBool,
    root_gone: AtomicBool,
    partial: AtomicBool,
    failed: AtomicBool,
    consumer: OnceLock<ThreadId>,
    // Each concurrent scan has its own sentinel. No lock is held while flushing or calling application code.
    sentinels: Mutex<Vec<(PathBuf, bool)>>,
    break_generation: AtomicU64,
}

/// One ordered consumer per root. Callbacks run on that consumer, never on a scanning thread.
pub struct FileWatcher {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    closed: Mutex<bool>,
    closed_changed: Condvar,
}

impl fmt::Debug for FileWatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileWatcher")
            .field("root", &self.shared.root)
            .finish_non_exhaustive()
    }
}

impl FileWatcher {
    // Idle liveness must be bounded even when no request or child event probes the root.
    // Five seconds matches the target for an edit to become visible, and a probe this cheap has no reason to run less often.
    pub const LIVENESS_INTERVAL: Duration = Duration::from_secs(5);
    // A retry rebuilds the entire corpus, so degraded coverage must not cause a rebuild every heartbeat.
    pub const COVERAGE_RETRY_INTERVAL: Duration = Duration::from_secs(5 * 60);
    pub const BARRIER_TIMEOUT: Duration = Duration::from_secs(10);

    #[cfg(target_os = "linux")]
    pub fn new(
        root: &Path,
        _sentinel_dir: &Path,
        options: FileWatcherOptions,
    ) -> Result<Self, RootStoreError> {
        let _profile = options.log_profile.enter();
        let backend = Arc::new(crate::LinuxWatchBackend::new(root, &options)?);
        Self::with_backend(root, options, backend)
    }

    #[cfg(target_os = "macos")]
    pub fn new(
        root: &Path,
        sentinel_dir: &Path,
        options: FileWatcherOptions,
    ) -> Result<Self, RootStoreError> {
        let _profile = options.log_profile.enter();
        let backend = Arc::new(crate::MacWatchBackend::new(root, sentinel_dir, &options)?);
        Self::with_backend(root, options, backend)
    }

    /// The backend is already listening; initialization failure closes it before returning the original error.
    pub fn with_backend(
        root: &Path,
        options: FileWatcherOptions,
        backend: Arc<dyn WatchBackend>,
    ) -> Result<Self, RootStoreError> {
        Self::with_backend_initialized(root, options, backend, || {})
    }

    /// Registers before the initial scan signal, then starts event delivery so the initial signal cannot arrive last.
    pub(crate) fn with_backend_initialized(
        root: &Path,
        mut options: FileWatcherOptions,
        backend: Arc<dyn WatchBackend>,
        initialized: impl FnOnce(),
    ) -> Result<Self, RootStoreError> {
        let profile = options.log_profile.clone();
        let _profile = profile.enter();
        let initialized = catch_unwind(AssertUnwindSafe(|| {
            if options.liveness_interval.is_zero() || options.coverage_retry_interval.is_zero() {
                return Err(RootStoreError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "watch intervals must be positive",
                )));
            }
            deadline_after(options.liveness_interval)?;
            deadline_after(options.coverage_retry_interval)?;
            let declared = absolute_normalized(root).map_err(RootStoreError::Io)?;
            // Only exclusions strictly inside the root apply. One at or above it would silence every content path;
            // ignoring it is safe because app writes under an ancestor land outside the watched tree.
            let exclusions = effective_excluded_directories(&declared, &options.excluded)
                .map_err(RootStoreError::Io)?;
            // FSEvents emits canonical paths, even when the configured root uses /tmp or a symlink alias.
            // Resolve once, because deleted and renamed event paths cannot be canonicalized later.
            let root = declared.canonicalize().unwrap_or(declared.clone());
            for dir in &exclusions {
                profile.content(|| tracing::warn!(
                    "{} is nested inside the content root {}: excluded from the watch, so changes under it never trigger rebuilds (DATA_DIR-in-CONTENT_DIR policy)",
                    dir.display(),
                    declared.display()
                ));
            }
            let excluded = exclusions
                .into_iter()
                .map(|path| match path.strip_prefix(&declared) {
                    Ok(tail) => root.join(tail),
                    Err(_) => path,
                })
                .collect::<Vec<_>>();
            options.excluded = excluded.clone();
            let shared = Arc::new(Shared {
                root,
                log_root: declared,
                excluded,
                options,
                backend: Arc::clone(&backend),
                close_requested: AtomicBool::new(false),
                finished: AtomicBool::new(false),
                root_gone: AtomicBool::new(false),
                partial: AtomicBool::new(false),
                failed: AtomicBool::new(false),
                consumer: OnceLock::new(),
                sentinels: Mutex::new(Vec::new()),
                break_generation: AtomicU64::new(0),
            });
            // Publish initial coverage before starting the worker: a stale Whole must never overwrite Partial.
            let uncovered = profile.registration(&shared.log_root, || shared.backend.refresh())?;
            shared.report_registration(&uncovered)?;
            initialized();
            let worker_shared = Arc::clone(&shared);
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            let worker = thread::Builder::new()
                .name("plainbase-file-watcher".into())
                .spawn(move || tracing::dispatcher::with_default(&dispatch, || worker_shared.run()))
                .map_err(RootStoreError::Io)?;
            profile.content(|| tracing::info!("watching {} ({} directories)", shared.log_root.display(), shared.backend.directory_count()));
            Ok(Self {
                shared,
                worker: Mutex::new(Some(worker)),
                closed: Mutex::new(false),
                closed_changed: Condvar::new(),
            })
        }))
        .unwrap_or_else(|payload| Err(panic_error(payload)));
        if let Err(failure) = &initialized {
            // A discussion watch warns before it closes the failed service.
            if matches!(profile, WatchLogProfile::Discussion(_)) {
                profile.worker_failure(root, failure);
            }
            let cleanup = catch_unwind(AssertUnwindSafe(|| profile.close_backend(&*backend)))
                .unwrap_or_else(|payload| Err(panic_error(payload)));
            if let Err(cleanup) = cleanup {
                match &profile {
                    WatchLogProfile::Content => tracing::warn!(
                        "closing a partially constructed file watcher failed: {}",
                        error_chain(&cleanup)
                    ),
                    WatchLogProfile::Discussion(_) => tracing::warn!(
                        target: DISCUSSION_TARGET,
                        "closing the failed discussion watch service failed: {}",
                        error_chain(&cleanup)
                    ),
                }
            }
        }
        initialized
    }

    /// Returns false when earlier gaps cannot be delivered within the single absolute deadline.
    #[must_use]
    pub fn barrier(&self) -> bool {
        let shared = &self.shared;
        let deadline = Instant::now() + Self::BARRIER_TIMEOUT;
        let failure = if shared.consumer.get() == Some(&thread::current().id()) {
            Some("cannot wait on its own callback thread")
        } else if shared.close_requested.load(Ordering::Acquire) {
            Some("was refused because the watcher is closing or closed")
        } else if shared.finished.load(Ordering::Acquire) {
            Some("was refused because the watcher has finished")
        } else if self.barrier_until(deadline) {
            None
        } else if Instant::now() >= deadline {
            Some("deadline expired before delivery completed")
        } else {
            Some("delivery was refused or interrupted")
        };
        if let Some(reason) = failure {
            self.shared.options.log_profile.content(|| {
                tracing::warn!("watch barrier {reason}; the scan is not evidence of absence")
            });
        }
        failure.is_none()
    }

    #[must_use]
    pub fn barrier_until(&self, deadline: Instant) -> bool {
        let shared = &self.shared;
        // A callback can scan, but it cannot wait for a break queued behind itself.
        if shared.consumer.get() == Some(&thread::current().id())
            || shared.close_requested.load(Ordering::Acquire)
            || shared.finished.load(Ordering::Acquire)
            || Instant::now() >= deadline
        {
            return false;
        }
        if let Some(directory) = shared.backend.sentinel_dir() {
            let generation = shared.break_generation.load(Ordering::Acquire);
            let Ok(sentinel) = tempfile::Builder::new()
                .prefix("barrier-")
                .tempfile_in(directory)
            else {
                return false;
            };
            let path = sentinel.path().to_owned();
            // Creation itself emits an event, so install the marker before writing again to avoid missing it.
            lock(&shared.sentinels).push((path.clone(), false));
            let delivered = (|| {
                std::fs::write(&path, b"barrier").ok()?;
                loop {
                    if Instant::now() >= deadline
                        || shared.finished.load(Ordering::Acquire)
                        || shared.close_requested.load(Ordering::Acquire)
                    {
                        return None;
                    }
                    if shared.backend.flush(deadline).is_err() {
                        return None;
                    }
                    if shared.break_generation.load(Ordering::Acquire) != generation
                        || lock(&shared.sentinels)
                            .iter()
                            .any(|(candidate, seen)| candidate == &path && *seen)
                    {
                        return Some(());
                    }
                    // Flush success only skips native latency; kernel-to-daemon delivery can still lag.
                    thread::sleep(
                        Duration::from_millis(1)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
            })()
            .is_some();
            lock(&shared.sentinels).retain(|(candidate, _)| candidate != &path);
            // NamedTempFile removes this scan's sentinel on every return path, including a failed flush.
            drop(sentinel);
            if !delivered {
                return false;
            }
        }
        let (reply, answer) = mpsc::channel();
        if shared.backend.fence(reply).is_err() {
            return false;
        }
        answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_ok()
            && !shared.close_requested.load(Ordering::Acquire)
            && !shared.finished.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn is_closed_for_test(&self) -> bool {
        self.shared.close_requested.load(Ordering::Acquire)
            && self.shared.finished.load(Ordering::Acquire)
    }

    pub fn worker_for_test(&self) -> Option<ThreadId> {
        self.shared.consumer.get().copied()
    }

    /// A deleted directory's child deletes were observed; a still-standing directory may have been replaced.
    /// A delete/recreate race deliberately costs a fresh observation rather than risking a corpus deletion.
    #[must_use]
    pub fn cancellation_is_a_gap(dir: Option<&Path>) -> bool {
        Self::cancellation_is_a_gap_logged(dir, dir, &WatchLogProfile::Content)
    }

    fn cancellation_is_a_gap_logged(
        dir: Option<&Path>,
        log_dir: Option<&Path>,
        profile: &WatchLogProfile,
    ) -> bool {
        let Some(dir) = dir else {
            return true;
        };
        if matches!(std::fs::symlink_metadata(dir), Err(ref error) if error.kind() == io::ErrorKind::NotFound)
        {
            return false;
        }
        // Only NotFound exonerates a cancelled key; an unreadable path fails closed to protect unseen pages.
        profile.content(|| tracing::warn!(
            "the watch key for {} died while the directory is still there (an unmounted submount, a rename-flip, a remount): its pages can change with NO event, so this root's observation is broken until a fresh scan",
            log_dir.unwrap_or(dir).display()
        ));
        true
    }

    /// Missing paths are deletion races; permission and resource failures leave real directories unwatched.
    #[must_use]
    pub fn log_registration_failure(dir: &Path, failure: &io::Error) -> bool {
        let profile = BACKEND_LOG_PROFILE.with_borrow(Clone::clone);
        if failure.kind() == io::ErrorKind::NotFound {
            profile.content(|| {
                tracing::debug!(
                    "directory vanished during watch registration (deletion race): {}",
                    dir.display()
                )
            });
            return false;
        }
        match &profile {
            WatchLogProfile::Content => tracing::warn!(
                "could not watch {}: edits under it will NOT trigger rebuilds until a restart or a manual rescan: {}",
                dir.display(),
                error_chain(failure)
            ),
            WatchLogProfile::Discussion(_) => profile.inspect_failure(dir, failure),
        }
        true
    }
}

impl WatchHandle for FileWatcher {
    fn close(&self) -> Result<(), RootStoreError> {
        if self.shared.consumer.get() == Some(&thread::current().id()) {
            return Err(RootStoreError::Io(io::Error::other(
                "a file watcher cannot join its own callback thread",
            )));
        }
        if self.shared.close_requested.swap(true, Ordering::AcqRel) {
            CompletionWait::await_forever(
                &self.closed,
                &self.closed_changed,
                |closed| *closed,
                || {},
            );
            return Ok(());
        }
        // Close wakes native waits, then joins even when closing the backend fails.
        let primary = catch_unwind(AssertUnwindSafe(|| {
            self.shared.backend.wake();
            self.shared
                .options
                .log_profile
                .close_backend(&*self.shared.backend)
        }))
        .unwrap_or_else(|payload| Err(panic_error(payload)));
        let warnings = CleanupWarningState::new();
        warnings.enter_phase(
            "content watcher close",
            <dyn ContentStore>::WATCH_CLOSE_BOUND_MILLIS,
        );
        if let Some(worker) = lock(&self.worker).take() {
            CompletionWait::await_forever(
                &Mutex::new(()),
                &Condvar::new(),
                |_| worker.is_finished(),
                || self.shared.options.log_profile.content(|| warnings.poll()),
            );
            let _ = worker.join();
        }
        *lock(&self.closed) = true;
        self.closed_changed.notify_all();
        primary
    }
}

impl Shared {
    fn run(&self) {
        let _profile = self.options.log_profile.enter();
        let _ = self.consumer.set(thread::current().id());
        let outcome = catch_unwind(AssertUnwindSafe(|| self.poll_loop()));
        let failure = match outcome {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error),
            Err(payload) => Some(panic_error(payload)),
        };
        if let Some(failure) = failure {
            self.options
                .log_profile
                .worker_failure(&self.log_root, &failure);
            if !self.failed.swap(true, Ordering::AcqRel) {
                // Even a panicking callback must revoke delete authority before failure publication.
                let notify = catch_unwind(AssertUnwindSafe(|| {
                    self.publish_break(BreakCause::WatcherDied)?;
                    (self.options.callbacks.on_failure)(failure).map_err(RootStoreError::Other)
                }));
                match notify {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => self.options.log_profile.content(|| {
                        tracing::error!(
                            "watch failure notification failed: {}",
                            error_chain(&error)
                        )
                    }),
                    Err(_) => self
                        .options
                        .log_profile
                        .content(|| tracing::error!("watch failure notification panicked")),
                }
            }
        }
        self.finished.store(true, Ordering::Release);
    }

    fn poll_loop(&self) -> Result<(), RootStoreError> {
        let mut next_liveness = deadline_after(self.options.liveness_interval)?;
        let mut next_retry = deadline_after(self.options.coverage_retry_interval)?;
        let mut heartbeat = Heartbeat {
            shared: self,
            outstanding: Vec::new(),
            gap: false,
        };
        while !self.close_requested.load(Ordering::Acquire)
            && !self.root_gone.load(Ordering::Acquire)
        {
            let until = if self.partial.load(Ordering::Acquire) {
                next_liveness.min(next_retry)
            } else {
                next_liveness
            };
            let event = self
                .backend
                .poll(until.saturating_duration_since(Instant::now()))?;
            if self.close_requested.load(Ordering::Acquire) {
                return Ok(());
            }
            // The converging pass also runs on the retry that clears the flag: edits made while the subtree was
            // unwatched raise no event, and this is the last pass that goes looking for them.
            if self.partial.load(Ordering::Acquire) && Instant::now() >= next_retry {
                next_retry = deadline_after(self.options.coverage_retry_interval)?;
                let uncovered = self
                    .options
                    .log_profile
                    .registration(&self.log_root, || self.backend.refresh())?;
                self.report_registration(&uncovered)?;
                (self.options.callbacks.on_change)(&<dyn ContentStore>::overflow())
                    .map_err(RootStoreError::Other)?;
            }
            // The liveness probe runs on its deadline even under event traffic, so traffic cannot postpone root-loss
            // detection and retain stale delete authority.
            let tick = Instant::now() >= next_liveness;
            if tick {
                next_liveness = deadline_after(self.options.liveness_interval)?;
                if self.root_lost()? {
                    return Ok(());
                }
            }
            match event {
                Some(WatchEvent::Barrier(reply)) => {
                    let _ = reply.send(());
                }
                Some(WatchEvent::Died(error)) => return Err(error),
                Some(event @ WatchEvent::KeyCancelled(_)) => {
                    self.deliver(event)?;
                }
                Some(event) => self.contain(self.deliver(event))?,
                None => {}
            }
            // Checked after the event, so a heartbeat this event reported counts as delivered.
            if tick && heartbeat.check() {
                self.contain(self.converge_after_gap())?;
            }
        }
        Ok(())
    }

    fn contain(&self, outcome: Result<(), RootStoreError>) -> Result<(), RootStoreError> {
        // Ordinary event errors are recoverable; panics escape to the worker's containment above.
        if let Err(error) = outcome {
            if matches!(self.options.log_profile, WatchLogProfile::Discussion(_)) {
                return Err(error);
            }
            tracing::error!(
                "watch event handling failed; the next rebuild converges regardless: {}",
                error_chain(&error)
            );
        }
        Ok(())
    }

    fn root_lost(&self) -> Result<bool, RootStoreError> {
        if (self.options.root_is_alive)()? {
            return Ok(false);
        }
        // Loss is sticky until restart. Revoke the observation before publishing unavailable state.
        self.publish_break(BreakCause::RootLost)?;
        self.options.log_profile.content(|| tracing::error!(
            "the content root {} is gone (unmounted, renamed, or deleted); marking it unavailable - it will serve 503 until the path is restored and the server restarted",
            self.log_root.display()
        ));
        (self.options.on_root_lost)().map_err(RootStoreError::Other)?;
        self.root_gone.store(true, Ordering::Release);
        Ok(true)
    }

    fn publish_break(&self, cause: BreakCause) -> Result<(), RootStoreError> {
        (self.options.callbacks.on_break)(cause).map_err(RootStoreError::Other)?;
        self.break_generation.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn report_registration(&self, registration: &WatchRegistration) -> Result<(), RootStoreError> {
        if registration.complete || !registration.uncovered.is_empty() {
            self.report_coverage(&registration.uncovered)?;
        }
        Ok(())
    }

    fn report_coverage(&self, uncovered: &[PathBuf]) -> Result<(), RootStoreError> {
        let partial = !uncovered.is_empty();
        if self.partial.swap(partial, Ordering::AcqRel) == partial {
            return Ok(());
        }
        if partial {
            // An inotify-limit failure can name thousands of directories; the warning names only the first few.
            let bounded = uncovered
                .iter()
                .take(3)
                .map(|path| self.log_path(path).display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if uncovered.len() > 3 {
                format!(" (+{} more)", uncovered.len() - 3)
            } else {
                String::new()
            };
            self.options.log_profile.content(|| tracing::warn!(
                "watch coverage for {} is PARTIAL: could not register {bounded}{suffix} - edits under them raise NO event, so this root converges on a full pass every {} until the registration succeeds (the tree is otherwise healthy and serves normally). Raise the inotify watch limit (fs.inotify.max_user_watches), or fix the directory permissions",
                self.log_root.display(),
                duration_text(self.options.coverage_retry_interval)
            ));
        } else {
            // INFO, not WARN: the condition is over, and the state an operator acts on is on the health wire.
            self.options.log_profile.content(|| tracing::info!(
                "watch coverage for {} is WHOLE again: its edits converge on their own events, as normal",
                self.log_root.display()
            ));
        }
        (self.options.callbacks.on_coverage)(if partial {
            WatchCoverage::Partial
        } else {
            WatchCoverage::Whole
        })
        .map_err(RootStoreError::Other)?;
        // Regaining coverage does not restore pages missed while blind; only a fresh scan earns observation.
        if partial {
            self.publish_break(BreakCause::CoverageLost)?;
        }
        Ok(())
    }

    /// What an overflow and a lost heartbeat share once each has logged its own cause.
    fn converge_after_gap(&self) -> Result<(), RootStoreError> {
        // A gap is its own break: the re-registration below can come back whole, and a whole-to-whole report
        // publishes nothing. Re-register before converging, because dropped events may include directory creations.
        self.publish_break(BreakCause::Overflow)?;
        let uncovered = self
            .options
            .log_profile
            .registration(&self.log_root, || self.backend.refresh())?;
        self.report_registration(&uncovered)?;
        (self.options.callbacks.on_change)(&<dyn ContentStore>::overflow())
            .map_err(RootStoreError::Other)
    }

    fn deliver(&self, event: WatchEvent) -> Result<(), RootStoreError> {
        match event {
            WatchEvent::Overflow(dir) => {
                let log_dir = dir
                    .as_deref()
                    .filter(|path| *path != self.root.as_path())
                    .map(|path| self.log_path(path));
                self.options.log_profile.content(|| tracing::warn!(
                    "watch event queue overflow under {}: an UNKNOWN set of events was dropped, so this root's observation has a hole in it. Re-registering the tree and scheduling a full pass",
                    log_dir.as_deref().unwrap_or(&self.log_root).display()
                ));
                self.converge_after_gap()?;
            }
            WatchEvent::Coverage(uncovered) => self.report_coverage(&uncovered)?,
            WatchEvent::KeyCancelled(dir) => {
                // A deleted subdirectory's key cancels itself after its parent's delete event scheduled the rebuild.
                // Nothing above the root is watched, so the root key's death is the only signal there is.
                if dir.as_deref() == Some(&self.root) {
                    // A dead root key over a path still there means the tree was replaced: coverage went with the old
                    // key, and every page the epoch witnessed was witnessed on the tree that just went away.
                    if !self.root_lost()? {
                        self.options.log_profile.content(|| tracing::warn!(
                            "the watch key for {} was invalidated but the path is still there: re-registering the tree",
                            self.log_root.display()
                        ));
                        self.publish_break(BreakCause::WatchKeyCancelled)?;
                        let uncovered = self
                            .options
                            .log_profile
                            .registration(&self.log_root, || self.backend.refresh())?;
                        self.report_registration(&uncovered)?;
                        (self.options.callbacks.on_change)(&<dyn ContentStore>::overflow())
                            .map_err(RootStoreError::Other)?;
                    }
                } else if FileWatcher::cancellation_is_a_gap_logged(
                    dir.as_deref(),
                    dir.as_deref().map(|path| self.log_path(path)).as_deref(),
                    &self.options.log_profile,
                ) {
                    self.publish_break(BreakCause::WatchKeyCancelled)?;
                }
            }
            WatchEvent::Change {
                path,
                kind,
                directory,
            } => {
                if let Some(sentinel_dir) = self.backend.sentinel_dir()
                    && path.starts_with(sentinel_dir)
                {
                    for (candidate, seen) in lock(&self.sentinels).iter_mut() {
                        if *candidate == path {
                            *seen = true;
                        }
                    }
                    return Ok(());
                }
                if self
                    .excluded
                    .iter()
                    .any(|excluded| path.starts_with(excluded))
                {
                    return Ok(());
                }
                let Ok(relative) = path.strip_prefix(&self.root) else {
                    return Ok(());
                };
                // Malformed filename bytes render as replacement characters.
                // These callbacks only schedule a full scan, never resolve or modify the rendered path.
                use std::os::unix::ffi::OsStrExt;
                let relative =
                    plainbase_domain::compat::decode_to_string(relative.as_os_str().as_bytes());
                let Some(tree) = TreePath::of(&relative) else {
                    return Ok(());
                };
                if self.options.mode == WatchMode::TwoLevels {
                    if tree.segments().len() == 1 && kind == WatchChangeKind::Created && directory {
                        let uncovered = self
                            .options
                            .log_profile
                            .registration(&self.log_path(&path), || {
                                self.backend.register_subtree(&path)
                            })?
                            .uncovered;
                        if !uncovered.is_empty() {
                            self.report_coverage(&uncovered)?;
                        }
                    }
                    if tree.segments().len() <= 2 {
                        (self.options.callbacks.on_change)(&tree).map_err(RootStoreError::Other)?;
                    }
                    return Ok(());
                }
                // Recursive native streams also report descendants of ignored directories. Apply the same
                // ancestor pruning as the registration walk, including after a directory has been deleted.
                let mut ancestor = tree.parent();
                while let Some(parent) = ancestor {
                    if !self.options.policy.may_traverse(Some(&parent))
                        || self
                            .options
                            .ignore_rules
                            .is_glob_ignored(&parent.value())
                            .map_err(|error| RootStoreError::Other(Box::new(error)))?
                    {
                        return Ok(());
                    }
                    ancestor = parent.parent();
                }
                if kind == WatchChangeKind::Created
                    && directory
                    && self.options.policy.may_traverse(Some(&tree))
                {
                    let uncovered = self
                        .options
                        .log_profile
                        .registration(&self.log_path(&path), || {
                            self.backend.register_subtree(&path)
                        })?
                        .uncovered;
                    // A branch can only lose coverage; it cannot certify that all other branches recovered.
                    if !uncovered.is_empty() {
                        self.report_coverage(&uncovered)?;
                    }
                }
                if tree.name() == FOLDER_META_NAME {
                    if let Some(parent) = tree
                        .parent()
                        .filter(|parent| self.options.policy.allows_metadata(parent))
                    {
                        (self.options.callbacks.on_change)(&parent)
                            .map_err(RootStoreError::Other)?;
                    }
                    return Ok(());
                }
                let admitted = if directory && kind != WatchChangeKind::Removed {
                    self.options.policy.may_traverse(Some(&tree))
                } else {
                    self.options.policy.allows_file(&tree)
                        || (kind == WatchChangeKind::Removed
                            && self.options.policy.may_traverse(Some(&tree)))
                };
                if !admitted
                    || self
                        .options
                        .ignore_rules
                        .is_glob_ignored(&relative)
                        .map_err(|error| RootStoreError::Other(Box::new(error)))?
                {
                    return Ok(());
                }
                (self.options.callbacks.on_change)(&tree).map_err(RootStoreError::Other)?;
            }
            WatchEvent::Wake | WatchEvent::Barrier(_) | WatchEvent::Died(_) => {}
        }
        Ok(())
    }

    fn log_path(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.root)
            .map_or_else(|_| path.to_owned(), |tail| self.log_root.join(tail))
    }
}

/// FSEvents can stop passing events to the callback, with no drop flag, while fseventsd is saturated by other
/// processes' file activity. A silent stream then looks exactly like an idle tree, so nothing would schedule a pass and
/// the observation epoch would stay open across events it never saw. Each liveness tick writes a heartbeat into the
/// sentinel directory; one still unreported after `heartbeat_timeout` means events were lost. That gets an overflow's
/// break, re-registration and full pass, without its queue-overflow warning, on every tick while the gap lasts and once
/// more when a heartbeat arrives again, so a pass runs after the last edit the gap could have hidden.
struct Heartbeat<'a> {
    shared: &'a Shared,
    outstanding: Vec<(tempfile::NamedTempFile, Instant)>,
    gap: bool,
}

impl Heartbeat<'_> {
    /// Whether this tick needs a converging pass.
    fn check(&mut self) -> bool {
        let shared = self.shared;
        let Some(directory) = shared.backend.sentinel_dir() else {
            return false;
        };
        let now = Instant::now();
        let (mut delivered, mut lost) = (false, false);
        {
            let mut sentinels = lock(&shared.sentinels);
            // Dropping a settled heartbeat removes its file.
            self.outstanding.retain(|(file, written)| {
                let reported = sentinels
                    .iter()
                    .any(|(path, seen)| path == file.path() && *seen);
                let expired = !reported
                    && now.saturating_duration_since(*written) >= shared.options.heartbeat_timeout;
                delivered |= reported;
                lost |= expired;
                if reported || expired {
                    sentinels.retain(|(path, _)| path != file.path());
                }
                !(reported || expired)
            });
        }
        if lost && !self.gap {
            shared.options.log_profile.content(|| tracing::warn!(
                "watch events for {} stopped arriving: a delivery heartbeat went unreported for {}. FSEvents can lose events without any drop flag when fseventsd is saturated, so this root rescans on every liveness tick until delivery resumes",
                shared.log_root.display(),
                duration_text(shared.options.heartbeat_timeout)
            ));
        }
        self.gap |= lost;
        let pass = self.gap;
        if delivered {
            self.gap = false;
        }
        // Only this consumer thread can report the creation, and it registers the file first, so one write is enough.
        // The barrier prefix lets the backend remove a heartbeat a crashed process left behind. A heartbeat that cannot
        // be written is skipped: every scan barrier in the same directory then fails closed instead.
        if let Ok(file) = tempfile::Builder::new()
            .prefix("barrier-heartbeat-")
            .tempfile_in(directory)
        {
            lock(&shared.sentinels).push((file.path().to_owned(), false));
            self.outstanding.push((file, Instant::now()));
        }
        pass
    }
}

impl Drop for Heartbeat<'_> {
    fn drop(&mut self) {
        let mut sentinels = lock(&self.shared.sentinels);
        for (file, _) in &self.outstanding {
            sentinels.retain(|(path, _)| path != file.path());
        }
    }
}

/// Duration text in the form operators already see in watch logs: space-separated `d`, `h` and `m`
/// components with interior zeros kept ("1d 0h 0m 1s"), then seconds with up to nine fraction
/// digits, or a lone `ms`, `us` or `ns` value below one second ("1.234500ms"). Counting fraction
/// digits up to the last nonzero one (leading zeros included), fewer than three are kept as is and
/// more are padded with zeros to a multiple of three ("1.000100s"); zero is "0s". `Duration`'s
/// `Debug` text differs ("90s" for "1m 30s", "1.2µs" for "1.2us").
fn duration_text(duration: Duration) -> String {
    let days = duration.as_secs() / 86_400;
    let hours = duration.as_secs() / 3_600 % 24;
    let minutes = duration.as_secs() / 60 % 60;
    let seconds = duration.as_secs() % 60;
    let nanos = duration.subsec_nanos();
    let has_seconds = seconds != 0 || nanos != 0;
    let mut parts = Vec::new();
    if days != 0 {
        parts.push(format!("{days}d"));
    }
    if hours != 0 || (days != 0 && (minutes != 0 || has_seconds)) {
        parts.push(format!("{hours}h"));
    }
    if minutes != 0 || (has_seconds && (days != 0 || hours != 0)) {
        parts.push(format!("{minutes}m"));
    }
    if has_seconds {
        let (whole, fraction, digits, unit) = if !parts.is_empty() || seconds != 0 {
            (seconds, nanos, 9, "s")
        } else if nanos >= 1_000_000 {
            (u64::from(nanos / 1_000_000), nanos % 1_000_000, 6, "ms")
        } else if nanos >= 1_000 {
            (u64::from(nanos / 1_000), nanos % 1_000, 3, "us")
        } else {
            (u64::from(nanos), 0, 0, "ns")
        };
        let mut text = whole.to_string();
        if fraction != 0 {
            let fraction = format!("{fraction:0digits$}");
            let significant = fraction.trim_end_matches('0').len();
            let width = if significant < 3 {
                significant
            } else {
                significant.div_ceil(3) * 3
            };
            text.push('.');
            text.push_str(&fraction[..width]);
        }
        parts.push(format!("{text}{unit}"));
    }
    if parts.is_empty() {
        "0s".into()
    } else {
        parts.join(" ")
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct WatcherPanic(String);

pub(crate) fn panic_error(payload: Box<dyn std::any::Any + Send>) -> RootStoreError {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("watch callback panicked");
    RootStoreError::Other(Box::new(WatcherPanic(message.to_owned())))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn deadline_after(interval: Duration) -> Result<Instant, RootStoreError> {
    // Caller-supplied durations must not turn a monotonic deadline into an arithmetic panic.
    Instant::now().checked_add(interval).ok_or_else(|| {
        RootStoreError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "watch interval exceeds the monotonic clock range",
        ))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::WatchFlushError;
    use std::sync::atomic::AtomicUsize;

    #[derive(Debug, Clone, Copy)]
    enum Flush {
        Delivered,
        Busy,
        NeverReplies,
    }

    #[derive(Debug)]
    struct FakeBackend {
        sender: mpsc::Sender<WatchEvent>,
        receiver: Mutex<mpsc::Receiver<WatchEvent>>,
        sentinel: Option<PathBuf>,
        flush: Flush,
        uncovered: Mutex<Vec<PathBuf>>,
        closed: AtomicBool,
        flushes: AtomicUsize,
        close_failure: AtomicUsize,
        refresh_failure: AtomicBool,
        refreshes: AtomicUsize,
    }

    impl FakeBackend {
        fn new(sentinel: Option<PathBuf>, flush: Flush) -> Arc<Self> {
            let (sender, receiver) = mpsc::channel();
            Arc::new(Self {
                sender,
                receiver: Mutex::new(receiver),
                sentinel,
                flush,
                uncovered: Mutex::new(Vec::new()),
                closed: AtomicBool::new(false),
                flushes: AtomicUsize::new(0),
                close_failure: AtomicUsize::new(0),
                refresh_failure: AtomicBool::new(false),
                refreshes: AtomicUsize::new(0),
            })
        }
        fn send(&self, event: WatchEvent) {
            self.sender.send(event).unwrap();
        }
        fn change(&self, root: &Path, name: &str) {
            self.send(WatchEvent::Change {
                path: root.canonicalize().unwrap().join(name),
                kind: WatchChangeKind::Changed,
                directory: false,
            });
        }
    }

    impl WatchBackend for FakeBackend {
        fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
            Ok(lock(&self.receiver).recv_timeout(timeout).ok())
        }
        fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
            self.send(WatchEvent::Barrier(reply));
            Ok(())
        }
        fn wake(&self) {
            let _ = self.sender.send(WatchEvent::Wake);
        }
        fn flush(&self, deadline: Instant) -> Result<(), WatchFlushError> {
            self.flushes.fetch_add(1, Ordering::SeqCst);
            match self.flush {
                Flush::Busy => Err(WatchFlushError::Busy),
                Flush::NeverReplies => {
                    let (_sender, receiver) = mpsc::channel::<()>();
                    let _ =
                        receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
                    Err(WatchFlushError::TimedOut)
                }
                Flush::Delivered => {
                    if let Some(dir) = &self.sentinel {
                        for entry in std::fs::read_dir(dir).unwrap() {
                            self.send(WatchEvent::Change {
                                path: entry.unwrap().path(),
                                kind: WatchChangeKind::Created,
                                directory: false,
                            });
                        }
                    }
                    Ok(())
                }
            }
        }
        fn sentinel_dir(&self) -> Option<&Path> {
            self.sentinel.as_deref()
        }
        fn directory_count(&self) -> usize {
            7
        }
        fn refresh(&self) -> Result<WatchRegistration, RootStoreError> {
            self.refreshes.fetch_add(1, Ordering::AcqRel);
            if self.refresh_failure.load(Ordering::Acquire) {
                return Err(RootStoreError::Io(io::Error::other("registration failed")));
            }
            Ok(WatchRegistration {
                uncovered: lock(&self.uncovered).clone(),
                complete: true,
            })
        }
        fn register_subtree(&self, _: &Path) -> Result<WatchRegistration, RootStoreError> {
            Ok(WatchRegistration {
                uncovered: lock(&self.uncovered).clone(),
                complete: true,
            })
        }
        fn close(&self) -> Result<(), RootStoreError> {
            self.closed.store(true, Ordering::Release);
            self.wake();
            match self.close_failure.load(Ordering::Acquire) {
                1 => Err(RootStoreError::Io(io::Error::other("close failed"))),
                2 => panic!("close panicked"),
                _ => Ok(()),
            }
        }
    }

    fn options(root: &Path, callbacks: WatchCallbacks) -> FileWatcherOptions {
        let mut options = FileWatcherOptions::new(root, callbacks).unwrap();
        options.liveness_interval = Duration::from_millis(10);
        options
    }

    /// Reports each file that appears in its sentinel directory as a native creation, unless it is deaf.
    #[derive(Debug)]
    struct RelayBackend {
        sentinel: PathBuf,
        deaf: AtomicBool,
        relayed: Mutex<std::collections::HashSet<PathBuf>>,
        sender: mpsc::Sender<WatchEvent>,
        receiver: Mutex<mpsc::Receiver<WatchEvent>>,
        passes: Arc<AtomicUsize>,
        /// The pass count when the first file was relayed.
        resumed_at: Mutex<Option<usize>>,
    }

    impl RelayBackend {
        fn new(sentinel: &Path, deaf: bool, passes: &Arc<AtomicUsize>) -> Arc<Self> {
            let (sender, receiver) = mpsc::channel();
            Arc::new(Self {
                sentinel: sentinel.to_owned(),
                deaf: AtomicBool::new(deaf),
                relayed: Mutex::default(),
                sender,
                receiver: Mutex::new(receiver),
                passes: Arc::clone(passes),
                resumed_at: Mutex::new(None),
            })
        }
    }

    impl WatchBackend for RelayBackend {
        fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
            if !self.deaf.load(Ordering::Acquire) {
                let mut relayed = lock(&self.relayed);
                for entry in std::fs::read_dir(&self.sentinel).map_err(RootStoreError::Io)? {
                    let path = entry.map_err(RootStoreError::Io)?.path();
                    if relayed.insert(path.clone()) {
                        lock(&self.resumed_at).get_or_insert(self.passes.load(Ordering::SeqCst));
                        return Ok(Some(WatchEvent::Change {
                            path,
                            kind: WatchChangeKind::Created,
                            directory: false,
                        }));
                    }
                }
            }
            Ok(lock(&self.receiver)
                .recv_timeout(timeout.min(Duration::from_millis(2)))
                .ok())
        }
        fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
            self.sender
                .send(WatchEvent::Barrier(reply))
                .map_err(|error| RootStoreError::Other(Box::new(error)))
        }
        fn wake(&self) {
            let _ = self.sender.send(WatchEvent::Wake);
        }
        fn flush(&self, _: Instant) -> Result<(), WatchFlushError> {
            Ok(())
        }
        fn sentinel_dir(&self) -> Option<&Path> {
            Some(&self.sentinel)
        }
        fn directory_count(&self) -> usize {
            1
        }
        fn refresh(&self) -> Result<WatchRegistration, RootStoreError> {
            Ok(WatchRegistration {
                uncovered: Vec::new(),
                complete: true,
            })
        }
        fn register_subtree(&self, _: &Path) -> Result<WatchRegistration, RootStoreError> {
            self.refresh()
        }
        fn close(&self) -> Result<(), RootStoreError> {
            self.wake();
            Ok(())
        }
    }

    /// Options that count overflow passes, with a heartbeat checked every 20 ms.
    fn counting_options(
        root: &Path,
        heartbeat_timeout: Duration,
    ) -> (FileWatcherOptions, Arc<AtomicUsize>) {
        let passes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&passes);
        let mut options = options(
            root,
            WatchCallbacks::new(move |path| {
                assert_eq!(path, &<dyn ContentStore>::overflow());
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        );
        options.liveness_interval = Duration::from_millis(20);
        options.heartbeat_timeout = heartbeat_timeout;
        (options, passes)
    }

    fn await_count(count: &AtomicUsize, at_least: usize, within: Duration) -> usize {
        let deadline = Instant::now() + within;
        while count.load(Ordering::SeqCst) < at_least && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        count.load(Ordering::SeqCst)
    }

    #[test]
    fn a_backend_that_silently_loses_events_still_schedules_a_converging_pass() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        // Delivers nothing and refuses every flush, as a saturated fseventsd did with no drop flag.
        let backend = FakeBackend::new(Some(sentinel.path().to_owned()), Flush::Busy);
        let (mut opts, passes) = counting_options(root.path(), Duration::from_millis(100));
        opts.liveness_interval = Duration::from_millis(50);
        let watcher = FileWatcher::with_backend(root.path(), opts, backend).unwrap();
        std::fs::write(root.path().join("edited.md"), "x").unwrap();
        let seen = await_count(&passes, 1, Duration::from_secs(2));
        watcher.close().unwrap();
        assert!(
            seen >= 1,
            "a stream that delivers nothing must still schedule a converging pass"
        );
        assert_eq!(std::fs::read_dir(sentinel.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_backend_that_delivers_its_heartbeats_gets_no_extra_pass() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let (opts, passes) = counting_options(root.path(), Duration::from_millis(500));
        let backend = RelayBackend::new(sentinel.path(), false, &passes);
        let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
        // About fifty heartbeat ticks.
        thread::sleep(Duration::from_secs(1));
        watcher.close().unwrap();
        let relayed = lock(&backend.relayed).len();
        assert!(relayed >= 10, "only {relayed} heartbeats were relayed");
        assert_eq!(passes.load(Ordering::SeqCst), 0);
        assert_eq!(std::fs::read_dir(sentinel.path()).unwrap().count(), 0);
    }

    #[test]
    fn delivery_resuming_after_a_gap_schedules_exactly_one_more_pass_then_quiet() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let (opts, passes) = counting_options(root.path(), Duration::from_millis(100));
        let backend = RelayBackend::new(sentinel.path(), true, &passes);
        let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
        let during_gap = await_count(&passes, 2, Duration::from_secs(3));
        backend.deaf.store(false, Ordering::Release);
        // Quiet means no pass for twenty-five ticks in a row.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut last = passes.load(Ordering::SeqCst);
        let mut quiet_since = Instant::now();
        while quiet_since.elapsed() < Duration::from_millis(500) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
            let now = passes.load(Ordering::SeqCst);
            if now != last {
                last = now;
                quiet_since = Instant::now();
            }
        }
        watcher.close().unwrap();
        assert!(during_gap >= 2, "only {during_gap} passes while deaf");
        let resumed_at = (*lock(&backend.resumed_at)).expect("delivery never resumed");
        assert_eq!(last - resumed_at, 1, "passes after delivery resumed");
        assert!(quiet_since.elapsed() >= Duration::from_millis(500));
        assert_eq!(std::fs::read_dir(sentinel.path()).unwrap().count(), 0);
    }

    #[test]
    fn heartbeat_bookkeeping_stays_bounded_over_many_ticks() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let (opts, passes) = counting_options(root.path(), Duration::from_millis(500));
        let backend = RelayBackend::new(sentinel.path(), false, &passes);
        let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
        // About a hundred ticks; every settled heartbeat must leave the sentinel list.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut largest = 0;
        while Instant::now() < deadline {
            largest = largest.max(lock(&watcher.shared.sentinels).len());
            thread::sleep(Duration::from_millis(5));
        }
        watcher.close().unwrap();
        let relayed = lock(&backend.relayed).len();
        assert!(relayed >= 50, "only {relayed} heartbeats were relayed");
        assert!(
            largest <= 3,
            "{largest} sentinel entries after {relayed} heartbeats"
        );
        assert_eq!(passes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_sustained_silent_gap_warns_once_and_never_reports_a_queue_overflow() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let (opts, passes) = counting_options(root.path(), Duration::from_millis(100));
        let logs = capture(|| {
            let backend = FakeBackend::new(Some(sentinel.path().to_owned()), Flush::Busy);
            let watcher = FileWatcher::with_backend(root.path(), opts, backend).unwrap();
            await_count(&passes, 5, Duration::from_secs(3));
            watcher.close().unwrap();
        });
        let gap_passes = passes.load(Ordering::SeqCst);
        let warnings = logs
            .iter()
            .filter(|(level, text)| {
                *level == tracing::Level::WARN && text.starts_with("watch events for ")
            })
            .count();
        assert!(gap_passes >= 5, "only {gap_passes} passes during the gap");
        assert_eq!(warnings, 1, "{logs:?}");
        assert!(
            !logs.iter().any(|(_, text)| text.contains("queue overflow")),
            "{logs:?}"
        );
    }

    #[test]
    fn retry_intervals_use_component_duration_text_for_all_units() {
        for (duration, expected) in [
            (FileWatcher::COVERAGE_RETRY_INTERVAL, "5m"),
            (Duration::from_secs(90), "1m 30s"),
            (Duration::ZERO, "0s"),
            (Duration::from_secs(86_401), "1d 0h 0m 1s"),
            (Duration::from_secs(3_660), "1h 1m"),
            (Duration::from_nanos(1), "1ns"),
            (Duration::from_nanos(1_200), "1.2us"),
            (Duration::from_nanos(1_234_500), "1.234500ms"),
            (Duration::from_millis(10), "10ms"),
            (Duration::from_millis(1_010), "1.01s"),
            (Duration::from_nanos(60_000_000_001), "1m 0.000000001s"),
        ] {
            assert_eq!(duration_text(duration), expected, "{duration:?}");
        }
    }

    #[test]
    fn operator_logs_keep_lexical_root_paths_and_warn_before_overflow_breaks() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        std::fs::create_dir_all(real.join("data")).unwrap();
        let alias = base.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let root = alias.join("unused/..");
        let backend = FakeBackend::new(None, Flush::Delivered);
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_break = Box::new(|cause| {
            tracing::info!("break:{}", cause.name());
            Ok(())
        });
        let mut opts = options(&root, callbacks);
        opts.liveness_interval = Duration::from_secs(60);
        opts.root_is_alive = Box::new(|| Ok(false));
        opts.excluded.push(real.join("data"));
        let mut watcher = None;
        let logs = capture(|| {
            let started = FileWatcher::with_backend(&root, opts, backend).unwrap();
            for flags in [0x1, 0x2, 0x4] {
                for event in
                    crate::fsevents_events(&started.shared.root, started.shared.root.clone(), flags)
                {
                    started.shared.deliver(event).unwrap();
                }
            }
            started
                .shared
                .report_coverage(&[started.shared.root.join("sub")])
                .unwrap();
            started.shared.report_coverage(&[]).unwrap();
            started.shared.root_lost().unwrap();
            watcher = Some(started);
        });
        let watcher = watcher.unwrap();
        assert_eq!(
            logs[0],
            (
                tracing::Level::WARN,
                format!(
                    "{} is nested inside the content root {}: excluded from the watch, so changes under it never trigger rebuilds (DATA_DIR-in-CONTENT_DIR policy)",
                    alias.join("data").display(),
                    alias.display()
                )
            )
        );
        assert_eq!(
            logs[1],
            (
                tracing::Level::INFO,
                format!("watching {} (7 directories)", alias.display())
            )
        );
        for index in [2, 4, 6] {
            assert_eq!(
                logs[index],
                (
                    tracing::Level::WARN,
                    format!(
                        "watch event queue overflow under {}: an UNKNOWN set of events was dropped, so this root's observation has a hole in it. Re-registering the tree and scheduling a full pass",
                        alias.display()
                    )
                )
            );
            assert_eq!(logs[index + 1].1, "break:OVERFLOW");
        }
        assert!(
            logs.iter()
                .any(|(level, text)| *level == tracing::Level::WARN
                    && text.contains("full pass every 5m"))
        );
        assert!(
            logs.iter()
                .all(|(_, text)| !text.contains(&real.display().to_string()))
        );
        assert!(capture(|| watcher.close().unwrap()).is_empty());
    }

    #[test]
    fn startup_count_prunes_exclusions_globs_policy_and_symlink_directories() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        for directory in [
            "docs/nested",
            ".git/objects",
            "ignored/deeper",
            "data/themes",
            "blocked/deeper",
        ] {
            std::fs::create_dir_all(root.path().join(directory)).unwrap();
        }
        std::os::unix::fs::symlink(root.path().join("docs"), root.path().join("link")).unwrap();
        let mut opts = options(root.path(), WatchCallbacks::new(|_| Ok(())));
        opts.excluded.push(root.path().join("data"));
        opts.ignore_rules = IgnoreRules::new(vec!["ignored".into()]).unwrap();
        opts.policy = Arc::new(ContentPathPolicy::create(
            |_| true,
            |path| {
                path.is_none_or(|path| {
                    !path.value().starts_with('.') && !path.value().starts_with("blocked")
                })
            },
            |_| true,
        ));
        let logs = capture(|| {
            let watcher = FileWatcher::new(root.path(), sentinel.path(), opts).unwrap();
            assert_eq!(watcher.shared.backend.directory_count(), 3);
            watcher.close().unwrap();
        });
        assert_eq!(
            logs.last().unwrap(),
            &(
                tracing::Level::INFO,
                format!("watching {} (3 directories)", root.path().display())
            )
        );
        assert!(
            !logs
                .iter()
                .any(|(_, text)| text.contains("shutdown complete"))
        );
    }

    #[test]
    fn a_glob_matching_the_empty_path_still_counts_the_root_directory() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("ignored")).unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let mut opts = options(root.path(), WatchCallbacks::new(|_| Ok(())));
        opts.ignore_rules = IgnoreRules::new(vec!["*".into()]).unwrap();
        let watcher = FileWatcher::new(root.path(), sentinel.path(), opts).unwrap();
        assert_eq!(watcher.shared.backend.directory_count(), 1);
        watcher.close().unwrap();
    }

    #[test]
    fn cancellation_metadata_errors_fail_closed_instead_of_exonerating_the_key() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("file");
        std::fs::write(&file, b"not a directory").unwrap();
        assert_eq!(
            std::fs::symlink_metadata(file.join("child"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotADirectory
        );
        assert!(FileWatcher::cancellation_is_a_gap(Some(
            &file.join("child")
        )));
    }

    #[test]
    fn event_traffic_does_not_postpone_liveness_probes() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let handled = Arc::new(AtomicUsize::new(0));
        let events = Arc::clone(&handled);
        let mut opts = options(
            root.path(),
            WatchCallbacks::new(move |_| {
                thread::sleep(Duration::from_millis(1));
                events.fetch_add(1, Ordering::AcqRel);
                Ok(())
            }),
        );
        let (tx, rx) = mpsc::channel();
        opts.root_is_alive = Box::new(move || {
            tx.send(handled.load(Ordering::Acquire)).unwrap();
            Ok(false)
        });
        for _ in 0..100 {
            backend.change(root.path(), "page.md");
        }
        let watcher = FileWatcher::with_backend(root.path(), opts, backend).unwrap();
        let handled_before_probe = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        watcher.close().unwrap();
        assert!(
            handled_before_probe < 100,
            "probe waited for all {handled_before_probe} queued events"
        );
    }

    // Linux has no sentinel files or directories.
    #[cfg(target_os = "macos")]
    #[test]
    fn construction_removes_only_stale_barrier_files_and_creates_private_sentinel_directories() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let base = tempfile::tempdir().unwrap();
        let sentinel = base.path().join("nested/sentinel");
        let watcher = FileWatcher::new(
            root.path(),
            &sentinel,
            options(root.path(), WatchCallbacks::new(|_| Ok(()))),
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(&sentinel).unwrap().permissions().mode() & 0o777,
            0o700
        );
        watcher.close().unwrap();
        std::fs::write(sentinel.join("barrier-crashed"), b"stale").unwrap();
        std::fs::write(sentinel.join("unrelated"), b"keep").unwrap();
        std::fs::create_dir(sentinel.join("barrier-directory")).unwrap();
        let watcher = FileWatcher::new(
            root.path(),
            &sentinel,
            options(root.path(), WatchCallbacks::new(|_| Ok(()))),
        )
        .unwrap();
        assert!(!sentinel.join("barrier-crashed").exists());
        assert_eq!(std::fs::read(sentinel.join("unrelated")).unwrap(), b"keep");
        assert!(sentinel.join("barrier-directory").is_dir());
        watcher.close().unwrap();
    }

    #[test]
    fn root_and_key_failures_end_the_worker_through_watcher_died_once() {
        for case in [
            "root revoke",
            "root publication",
            "root key",
            "subdirectory key",
            "registration",
        ] {
            let root = tempfile::tempdir().unwrap();
            let backend = FakeBackend::new(None, Flush::Delivered);
            let calls = Arc::new(Mutex::new(Vec::new()));
            let breaks = Arc::clone(&calls);
            let failures = Arc::clone(&calls);
            let losses = Arc::clone(&calls);
            let mut callbacks = WatchCallbacks::new(|_| Ok(()));
            callbacks.on_break = Box::new(move |cause| {
                lock(&breaks).push(cause.name().to_owned());
                if (case == "root revoke" && cause == BreakCause::RootLost)
                    || (matches!(case, "root key" | "subdirectory key")
                        && cause == BreakCause::WatchKeyCancelled)
                {
                    return Err(Box::new(WatcherPanic("revoke failed".into())));
                }
                Ok(())
            });
            callbacks.on_failure = Box::new(move |_| {
                lock(&failures).push("failure".into());
                Ok(())
            });
            let mut opts = options(root.path(), callbacks);
            opts.liveness_interval = Duration::from_secs(60);
            opts.root_is_alive =
                Box::new(move || Ok(!matches!(case, "root revoke" | "root publication")));
            opts.on_root_lost = Box::new(move || {
                lock(&losses).push("lost".into());
                Err(Box::new(WatcherPanic("publication failed".into())))
            });
            let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
            backend
                .refresh_failure
                .store(case == "registration", Ordering::Release);
            backend.send(if case == "subdirectory key" {
                WatchEvent::KeyCancelled(None)
            } else {
                WatchEvent::KeyCancelled(Some(root.path().canonicalize().unwrap()))
            });
            // The fence resolves only if the broken worker incorrectly continues consuming events.
            let _ = watcher.barrier_until(Instant::now() + Duration::from_millis(100));
            let deadline = Instant::now() + Duration::from_secs(1);
            while !watcher.shared.finished.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::yield_now();
            }
            let finished = watcher.shared.finished.load(Ordering::Acquire);
            let root_gone = watcher.shared.root_gone.load(Ordering::Acquire);
            watcher.close().unwrap();
            let expected = match case {
                "root revoke" => vec!["ROOT_LOST", "WATCHER_DIED", "failure"],
                "root publication" => vec!["ROOT_LOST", "lost", "WATCHER_DIED", "failure"],
                _ => vec!["WATCH_KEY_CANCELLED", "WATCHER_DIED", "failure"],
            };
            assert_eq!(*lock(&calls), expected, "{case}");
            assert!(finished, "{case}: worker continued after failure");
            assert!(!root_gone, "{case}: loss was not published");
        }
    }

    #[test]
    fn macos_root_events_probe_loss_before_warning_break_registration_and_overflow() {
        for flags in [0x20200, 0x20800, 0x20, 0x40, 0x80] {
            for alive in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let path = root.path().canonicalize().unwrap();
                let backend = FakeBackend::new(None, Flush::Delivered);
                let registration = Arc::clone(&backend);
                let mut callbacks = WatchCallbacks::new(move |change| {
                    assert_eq!(registration.refreshes.load(Ordering::Acquire), 2);
                    tracing::info!("callback:change:{}", change.value());
                    Ok(())
                });
                callbacks.on_break = Box::new(|cause| {
                    tracing::info!("callback:break:{}", cause.name());
                    Ok(())
                });
                let mut opts = options(&path, callbacks);
                opts.liveness_interval = Duration::from_secs(60);
                opts.root_is_alive = Box::new(move || Ok(alive));
                opts.on_root_lost = Box::new(|| {
                    tracing::info!("callback:lost");
                    Ok(())
                });
                let watcher = FileWatcher::with_backend(&path, opts, backend.clone()).unwrap();
                let logs = capture(|| {
                    for event in crate::fsevents_events(&path, path.clone(), flags) {
                        watcher.shared.deliver(event).unwrap();
                    }
                });
                watcher.close().unwrap();
                let observed = logs
                    .into_iter()
                    .filter(|(level, text)| {
                        *level == tracing::Level::WARN || text.starts_with("callback:")
                    })
                    .collect::<Vec<_>>();
                let expected = if alive {
                    vec![
                        (
                            tracing::Level::WARN,
                            format!(
                                "the watch key for {} was invalidated but the path is still there: re-registering the tree",
                                path.display()
                            ),
                        ),
                        (
                            tracing::Level::INFO,
                            "callback:break:WATCH_KEY_CANCELLED".into(),
                        ),
                        (tracing::Level::INFO, "callback:change:(overflow)".into()),
                    ]
                } else {
                    vec![
                        (tracing::Level::INFO, "callback:break:ROOT_LOST".into()),
                        (tracing::Level::INFO, "callback:lost".into()),
                    ]
                };
                assert_eq!(observed, expected, "flags={flags:x}, alive={alive}");
                assert_eq!(
                    backend.refreshes.load(Ordering::Acquire),
                    if alive { 2 } else { 1 }
                );
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_root_key_events_warn_before_break_registration_and_convergence() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let mut callbacks = WatchCallbacks::new(|_| {
            tracing::info!("callback:change");
            Ok(())
        });
        callbacks.on_break = Box::new(|cause| {
            tracing::info!("callback:break:{}", cause.name());
            Ok(())
        });
        let mut opts = options(&path, callbacks);
        opts.liveness_interval = Duration::from_secs(60);
        opts.root_is_alive = Box::new(|| Ok(true));
        let watcher = FileWatcher::with_backend(&path, opts, backend.clone()).unwrap();
        let logs = capture(|| {
            for event in crate::inotify_events(
                &path,
                Some(path.clone()),
                inotify::EventMask::MOVE_SELF,
                None,
            ) {
                watcher.shared.deliver(event).unwrap();
            }
        });
        watcher.close().unwrap();
        assert_eq!(
            logs,
            vec![
                (
                    tracing::Level::WARN,
                    format!(
                        "the watch key for {} was invalidated but the path is still there: re-registering the tree",
                        path.display()
                    )
                ),
                (
                    tracing::Level::INFO,
                    "callback:break:WATCH_KEY_CANCELLED".into()
                ),
                (tracing::Level::INFO, "callback:change".into()),
            ]
        );
        assert_eq!(backend.refreshes.load(Ordering::Acquire), 2);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_root_key_callback_failure_ends_the_native_worker_with_break_before_failure() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("content");
        std::fs::create_dir(&root).unwrap();
        let (tx, rx) = mpsc::channel();
        let breaks = tx.clone();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_break = Box::new(move |cause| {
            breaks.send(cause.name().to_owned()).unwrap();
            if cause == BreakCause::WatchKeyCancelled {
                return Err(Box::new(WatcherPanic("revoke failed".into())));
            }
            Ok(())
        });
        callbacks.on_failure = Box::new(move |error| {
            tx.send(error.to_string()).unwrap();
            Ok(())
        });
        let mut opts = options(&root, callbacks);
        opts.root_is_alive = Box::new(|| Ok(true));
        let watcher = FileWatcher::new(&root, &base.path().join("unused-sentinel"), opts).unwrap();
        std::fs::rename(&root, base.path().join("old-content")).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "WATCH_KEY_CANCELLED"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "WATCHER_DIED"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "revoke failed"
        );
        watcher.close().unwrap();
        assert!(watcher.shared.finished.load(Ordering::Acquire));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn partial_coverage_warning_uses_the_default_five_minute_interval() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        lock(&backend.uncovered).push(root.path().join("blocked"));
        let mut watcher = None;
        let logs = capture(|| {
            watcher = Some(
                FileWatcher::with_backend(
                    root.path(),
                    FileWatcherOptions::new(root.path(), WatchCallbacks::new(|_| Ok(()))).unwrap(),
                    backend,
                )
                .unwrap(),
            );
        });
        watcher.unwrap().close().unwrap();
        assert!(
            logs.iter()
                .any(|(level, message)| *level == tracing::Level::WARN
                    && message.contains("is PARTIAL")
                    && message.contains("every 5m until the registration succeeds"))
        );
    }

    fn reexecute_coverage_test() -> bool {
        let current = thread::current();
        let name = current.name().unwrap();
        if std::env::var("PLAINBASE_COVERAGE_CHILD").as_deref() == Ok(name) {
            return false;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("PLAINBASE_COVERAGE_CHILD", name)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    fn coverage_recorder() -> (Arc<Mutex<Vec<String>>>, WatchCallbacks) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let (changes, coverage, breaks, failures) = (
            Arc::clone(&events),
            Arc::clone(&events),
            Arc::clone(&events),
            Arc::clone(&events),
        );
        let mut callbacks = WatchCallbacks::new(move |path| {
            lock(&changes).push(format!("change:{}", path.value()));
            Ok(())
        });
        callbacks.on_coverage = Box::new(move |value| {
            lock(&coverage).push(format!("coverage:{value:?}"));
            Ok(())
        });
        callbacks.on_break = Box::new(move |cause| {
            lock(&breaks).push(format!("break:{}", cause.name()));
            Ok(())
        });
        callbacks.on_failure = Box::new(move |error| {
            lock(&failures).push(format!("failure:{error}"));
            Ok(())
        });
        (events, callbacks)
    }

    #[test]
    fn abandoned_registration_reports_discovered_gaps_without_claiming_recovery() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (events, callbacks) = coverage_recorder();
        let watcher =
            FileWatcher::with_backend(root.path(), options(root.path(), callbacks), backend)
                .unwrap();
        watcher
            .shared
            .report_registration(&WatchRegistration {
                uncovered: vec![root.path().join("blocked")],
                complete: false,
            })
            .unwrap();
        watcher
            .shared
            .report_registration(&WatchRegistration {
                uncovered: Vec::new(),
                complete: false,
            })
            .unwrap();
        watcher.close().unwrap();
        assert_eq!(*lock(&events), ["coverage:Partial", "break:COVERAGE_LOST"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn recheck_close_during_a_partial_retry_walk() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            eprintln!("skipped: root bypasses mode 000 directory permissions");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let locked = root.path().join("gate/locked");
        std::fs::create_dir_all(&locked).unwrap();
        let armed = Arc::new(AtomicBool::new(false));
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let policy_armed = Arc::clone(&armed);
        let (events, callbacks) = coverage_recorder();
        let mut opts = FileWatcherOptions::new(root.path(), callbacks).unwrap();
        opts.coverage_retry_interval = Duration::from_millis(50);
        opts.policy = Arc::new(ContentPathPolicy::create(
            |_| true,
            move |path| {
                if path.is_some_and(|path| path.value() == "gate")
                    && policy_armed.swap(false, Ordering::AcqRel)
                {
                    entered_tx.send(()).unwrap();
                    lock(&release_rx)
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }
                true
            },
            |_| true,
        ));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let watcher = FileWatcher::new(root.path(), &root.path().join("unused"), opts).unwrap();
        armed.store(true, Ordering::Release);
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let before_close = lock(&events).clone();
        thread::scope(|scope| {
            let closer = scope.spawn(|| watcher.close());
            let deadline = Instant::now() + Duration::from_secs(5);
            // The policy remains held until close has abandoned the native backend.
            while watcher.shared.backend.directory_count() != 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            let backend_closed = watcher.shared.backend.directory_count() == 0;
            release_tx.send(()).unwrap();
            closer.join().unwrap().unwrap();
            assert!(backend_closed, "close did not release native registrations");
        });
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let all = lock(&events).clone();
        assert_eq!(
            &before_close[..2],
            ["coverage:Partial", "break:COVERAGE_LOST"]
        );
        assert_eq!(&all[before_close.len()..], ["change:(overflow)"]);
        assert!(
            !all.iter()
                .any(|event| event.starts_with("failure:") || event == "break:WATCHER_DIED")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn recheck_init_emfile_reaches_the_backend_constructor() {
        if reexecute_coverage_test() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let opts = FileWatcherOptions::new(root.path(), WatchCallbacks::new(|_| Ok(()))).unwrap();
        let open = std::fs::read_dir("/proc/self/fd").unwrap().count() as u64;
        let mut limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
        limit.current = Some(open + 8);
        rustix::process::setrlimit(rustix::process::Resource::Nofile, limit).unwrap();
        let mut filler = Vec::new();
        loop {
            match std::fs::File::open("/dev/null") {
                Ok(file) => filler.push(file),
                Err(error) => {
                    assert_eq!(error.raw_os_error(), Some(libc::EMFILE));
                    break;
                }
            }
        }
        let error = crate::LinuxWatchBackend::new(root.path(), &opts).unwrap_err();
        drop(filler);
        let RootStoreError::Io(error) = error else {
            panic!("not io: {error:?}")
        };
        assert_eq!(
            error.to_string(),
            "User limit of inotify instances reached or too many open files"
        );
    }

    fn native_thread_count() -> usize {
        #[cfg(target_os = "linux")]
        {
            std::fs::read_dir("/proc/self/task").unwrap().count()
        }
        #[cfg(target_os = "macos")]
        {
            // ps -M lists every Mach thread, including a spawned worker before Rust names it.
            let output = std::process::Command::new("/bin/ps")
                .args(["-M", "-p", &std::process::id().to_string()])
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
            let rows = String::from_utf8(output.stdout).unwrap();
            assert!(rows.lines().count() > 1, "{rows}");
            rows.lines().skip(1).count()
        }
    }

    #[cfg(target_os = "linux")]
    fn linux_watcher_worker_exists() -> bool {
        std::fs::read_dir("/proc/self/task").unwrap().any(|entry| {
            std::fs::read_to_string(entry.unwrap().path().join("comm"))
                .is_ok_and(|name| name.trim_end() == "plainbase-file-")
        })
    }

    #[test]
    fn initial_coverage_precedes_native_worker_creation() {
        if reexecute_coverage_test() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        lock(&backend.uncovered).push(root.path().join("locked"));
        let baseline = native_thread_count();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_coverage = Box::new(move |coverage| {
            assert_eq!(coverage, WatchCoverage::Partial);
            assert_eq!(
                native_thread_count(),
                baseline,
                "worker alive at coverage report"
            );
            Ok(())
        });
        let watcher =
            FileWatcher::with_backend(root.path(), options(root.path(), callbacks), backend)
                .unwrap();
        assert!(watcher.barrier());
        assert_eq!(
            native_thread_count(),
            baseline + 1,
            "positive worker control"
        );
        watcher.close().unwrap();
    }

    // FSEvents has no per-directory permission failure or partial coverage.
    #[cfg(target_os = "linux")]
    #[test]
    fn watch_coverage_is_reported_before_the_worker_starts_so_no_report_of_its_can_be_raced_by_a_stale_one()
     {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            eprintln!("skipped: root bypasses mode 000 directory permissions");
            return;
        }
        if reexecute_coverage_test() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let locked = root.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let (tx, rx) = mpsc::channel();
        let breaks = tx.clone();
        let constructing = thread::current().id();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_coverage = Box::new(move |coverage| {
            assert_eq!(thread::current().id(), constructing);
            assert!(
                !linux_watcher_worker_exists(),
                "worker alive at coverage report"
            );
            tx.send(format!("{coverage:?}")).unwrap();
            Ok(())
        });
        callbacks.on_break = Box::new(move |cause| {
            breaks.send(cause.name().to_owned()).unwrap();
            Ok(())
        });
        let opts = FileWatcherOptions::new(root.path(), callbacks).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = FileWatcher::new(root.path(), &root.path().join("unused-sentinel"), opts);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let watcher = result.unwrap();
        watcher.close().unwrap();
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec!["Partial", "COVERAGE_LOST"]
        );
    }

    // FSEvents has no per-directory permission failure or partial coverage.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_fixed_permission_returns_the_tree_to_whole_with_no_restart_and_the_converging_pass_keeps_running_meanwhile()
     {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            eprintln!("skipped: root bypasses mode 000 directory permissions");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let locked = root.path().canonicalize().unwrap().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("page.md"), "# Locked\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let changes = tx.clone();
        let coverage = Arc::new(Mutex::new(Vec::new()));
        let reported = Arc::clone(&coverage);
        // While coverage is partial, the overflow pass is the unwatched subtree's only path to convergence.
        let mut callbacks = WatchCallbacks::new(move |path| {
            if path == &<dyn ContentStore>::overflow() {
                changes.send(path.value()).unwrap();
            }
            Ok(())
        });
        callbacks.on_coverage = Box::new(move |coverage| {
            lock(&reported).push(coverage);
            tx.send(format!("{coverage:?}")).unwrap();
            Ok(())
        });
        let mut opts = FileWatcherOptions::new(root.path(), callbacks).unwrap();
        opts.coverage_retry_interval = Duration::from_millis(20);
        let logs = capture(|| {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let unreadable = std::fs::read_dir(&locked);
            let result = FileWatcher::new(root.path(), &root.path().join("unused-sentinel"), opts);
            let initial = rx.recv_timeout(Duration::from_secs(5));
            let partial_pass = rx.recv_timeout(Duration::from_secs(5));
            // The operator fixes permissions while the watcher is still running.
            // Restore permissions even when the required pass never arrives, so cleanup can remove the tree.
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
            let watcher = result.unwrap();
            assert_eq!(
                unreadable.unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            assert_eq!(initial.unwrap(), "Partial");
            assert_eq!(partial_pass.unwrap(), "(overflow)");
            let recovered_by = Instant::now() + Duration::from_secs(5);
            loop {
                let event = rx
                    .recv_timeout(recovered_by.saturating_duration_since(Instant::now()))
                    .unwrap();
                if event == "Whole" {
                    break;
                }
                assert_eq!(event, "(overflow)");
            }
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                "(overflow)"
            );
            watcher.close().unwrap();
            assert!(!watcher.shared.partial.load(Ordering::Acquire));
            // Each coverage transition is reported once. Repeating it each retry would tell consumers what they already know.
            assert_eq!(
                *lock(&coverage),
                [WatchCoverage::Partial, WatchCoverage::Whole]
            );
        });
        let prune = format!("could not watch {}:", locked.display());
        let pruned = logs.iter().position(|(level, message)| {
            *level == tracing::Level::WARN && message.starts_with(&prune)
        });
        let recovered = logs.iter().position(|(level, message)| {
            *level == tracing::Level::INFO && message.contains("is WHOLE again")
        });
        let (Some(pruned), Some(recovered)) = (pruned, recovered) else {
            panic!("missing prune or recovery evidence: {logs:?}");
        };
        assert!(pruned < recovered, "{logs:?}");
        eprintln!("{}\n{}", logs[pruned].1, logs[recovered].1);
    }

    #[test]
    fn off_root_special_events_name_the_directory_and_only_break() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let subdir = root.path().join("submount");
        let sentinel_path = sentinel.path().to_owned();
        std::fs::create_dir(&subdir).unwrap();
        for (dir, flags) in [(&subdir, 0x40), (&subdir, 0x80), (&sentinel_path, 0x20)] {
            let backend = FakeBackend::new(Some(sentinel.path().to_owned()), Flush::Delivered);
            let mut callbacks =
                WatchCallbacks::new(|_| panic!("off-root cancellation must not converge"));
            callbacks.on_break = Box::new(|cause| {
                tracing::info!("break:{}", cause.name());
                Ok(())
            });
            let mut opts = options(root.path(), callbacks);
            opts.liveness_interval = Duration::from_secs(60);
            opts.root_is_alive =
                Box::new(|| panic!("off-root cancellation must not probe the root"));
            let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
            let logs = capture(|| {
                for event in crate::fsevents_events(&watcher.shared.root, dir.to_owned(), flags) {
                    watcher.shared.deliver(event).unwrap();
                }
            });
            watcher.close().unwrap();
            assert_eq!(backend.refreshes.load(Ordering::Acquire), 1);
            assert_eq!(watcher.shared.break_generation.load(Ordering::Acquire), 1);
            assert_eq!(
                logs,
                vec![
                    (
                        tracing::Level::WARN,
                        format!(
                            "the watch key for {} died while the directory is still there (an unmounted submount, a rename-flip, a remount): its pages can change with NO event, so this root's observation is broken until a fresh scan",
                            dir.display()
                        )
                    ),
                    (tracing::Level::INFO, "break:WATCH_KEY_CANCELLED".into()),
                ]
            );
        }
    }

    #[test]
    fn overflow_warns_with_the_reported_directory_before_break_and_convergence() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        std::fs::create_dir_all(real.join("subdir")).unwrap();
        let alias = base.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let mut callbacks = WatchCallbacks::new(|_| {
            tracing::info!("change");
            Ok(())
        });
        callbacks.on_break = Box::new(|cause| {
            tracing::info!("break:{}", cause.name());
            Ok(())
        });
        let watcher =
            FileWatcher::with_backend(&alias, options(&alias, callbacks), backend).unwrap();
        let native = crate::fsevents_events(
            &watcher.shared.root,
            watcher.shared.root.join("subdir"),
            0x1,
        );
        for (events, dir) in [
            (native, alias.join("subdir")),
            (vec![WatchEvent::Overflow(None)], alias),
        ] {
            let logs = capture(|| {
                for event in events {
                    watcher.shared.deliver(event).unwrap();
                }
            });
            assert_eq!(
                logs,
                vec![
                    (
                        tracing::Level::WARN,
                        format!(
                            "watch event queue overflow under {}: an UNKNOWN set of events was dropped, so this root's observation has a hole in it. Re-registering the tree and scheduling a full pass",
                            dir.display()
                        )
                    ),
                    (tracing::Level::INFO, "break:OVERFLOW".into()),
                    (tracing::Level::INFO, "change".into()),
                ]
            );
        }
        watcher.close().unwrap();
    }

    #[test]
    fn barrier_fence_applies_a_break_queued_behind_a_held_callback() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let broken = Arc::new(AtomicBool::new(false));
        let broken_callback = Arc::clone(&broken);
        let mut callbacks = WatchCallbacks::new(move |path| {
            if path.name() == "held.md" {
                entered_tx.send(()).unwrap();
                lock(&release_rx)
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }
            Ok(())
        });
        callbacks.on_break = Box::new(move |_| {
            broken_callback.store(true, Ordering::Release);
            Ok(())
        });
        let watcher = Arc::new(
            FileWatcher::with_backend(
                root.path(),
                options(root.path(), callbacks),
                backend.clone(),
            )
            .unwrap(),
        );
        backend.change(root.path(), "held.md");
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        backend.send(WatchEvent::Overflow(None));
        let barrier = Arc::clone(&watcher);
        let (result_tx, result_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let complete = barrier.barrier_until(Instant::now() + Duration::from_secs(3));
            result_tx.send(complete).unwrap();
        });
        let premature = result_rx.recv_timeout(Duration::from_millis(100));
        release_tx.send(()).unwrap();
        worker.join().unwrap();
        let complete = premature
            .as_ref()
            .copied()
            .unwrap_or_else(|_| result_rx.recv_timeout(Duration::from_secs(5)).unwrap());
        watcher.close().unwrap();
        assert!(
            premature.is_err(),
            "barrier returned before the held callback and queued break completed"
        );
        assert!(complete);
        assert!(broken.load(Ordering::Acquire));
    }

    #[test]
    fn barrier_warnings_describe_immediate_refusals_truthfully() {
        let rows: Vec<_> = include_str!("../tests/fixtures/store-watch/barrier-warnings.tsv")
            .lines()
            .collect();
        assert_eq!(rows.len(), 4);
        for row in rows {
            let (case, expected) = row.split_once('\t').unwrap();
            let logs = capture(|| {
                let root = tempfile::tempdir().unwrap();
                let sentinel = tempfile::tempdir().unwrap();
                let backend = FakeBackend::new(Some(sentinel.path().to_owned()), Flush::Busy);
                let holder = Arc::new(Mutex::new(None::<std::sync::Weak<FileWatcher>>));
                let callback_holder = Arc::clone(&holder);
                let (sent, received) = mpsc::channel();
                let callbacks = WatchCallbacks::new(move |_| {
                    let watcher = lock(&callback_holder).as_ref().unwrap().upgrade().unwrap();
                    sent.send(watcher.barrier()).unwrap();
                    Ok(())
                });
                let watcher = Arc::new(
                    FileWatcher::with_backend(
                        root.path(),
                        options(root.path(), callbacks),
                        backend.clone(),
                    )
                    .unwrap(),
                );
                *lock(&holder) = Some(Arc::downgrade(&watcher));
                if case == "reentry" {
                    backend.change(root.path(), "page.md");
                    assert!(!received.recv_timeout(Duration::from_secs(5)).unwrap());
                } else {
                    match case {
                        "closed" => watcher
                            .shared
                            .close_requested
                            .store(true, Ordering::Release),
                        "finished" => watcher.shared.finished.store(true, Ordering::Release),
                        "busy" => {}
                        _ => panic!("unknown barrier fixture"),
                    }
                    assert!(!watcher.barrier());
                    watcher
                        .shared
                        .close_requested
                        .store(false, Ordering::Release);
                    watcher.shared.finished.store(false, Ordering::Release);
                }
                watcher.close().unwrap();
            });
            let warnings: Vec<_> = logs
                .into_iter()
                .filter(|(level, _)| *level == tracing::Level::WARN)
                .collect();
            assert_eq!(
                warnings,
                vec![(tracing::Level::WARN, expected.to_owned())],
                "{case}"
            );
        }
    }

    #[test]
    fn a_scan_reentered_from_a_callback_returns_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let holder = Arc::new(Mutex::new(None::<std::sync::Weak<FileWatcher>>));
        let callback_holder = Arc::clone(&holder);
        let (result_tx, result_rx) = mpsc::channel();
        let callbacks = WatchCallbacks::new(move |_| {
            let watcher = lock(&callback_holder).as_ref().unwrap().upgrade().unwrap();
            let started = Instant::now();
            let complete = watcher.barrier_until(started + Duration::from_secs(1));
            result_tx.send((complete, started.elapsed())).unwrap();
            Ok(())
        });
        let watcher = Arc::new(
            FileWatcher::with_backend(
                root.path(),
                options(root.path(), callbacks),
                backend.clone(),
            )
            .unwrap(),
        );
        *lock(&holder) = Some(Arc::downgrade(&watcher));
        backend.change(root.path(), "page.md");
        let (complete, elapsed) = result_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        watcher.close().unwrap();
        assert!(!complete);
        assert!(
            elapsed < Duration::from_millis(200),
            "reentry took {elapsed:?}"
        );
    }

    fn flush_incomplete(flush: Flush) {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(Some(sentinel.path().to_owned()), flush);
        let watcher = FileWatcher::with_backend(
            root.path(),
            options(root.path(), WatchCallbacks::new(|_| Ok(()))),
            backend.clone(),
        )
        .unwrap();
        let start = Instant::now();
        let complete = watcher.barrier_until(start + Duration::from_millis(50));
        let elapsed = start.elapsed();
        watcher.close().unwrap();
        assert!(!complete);
        assert!(elapsed < Duration::from_millis(500));
        assert!(backend.flushes.load(Ordering::SeqCst) <= 1);
        assert_eq!(std::fs::read_dir(sentinel.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_backend_whose_flush_never_replies_returns_incomplete_within_one_deadline() {
        flush_incomplete(Flush::NeverReplies);
    }

    #[test]
    fn a_busy_flusher_returns_incomplete_at_once() {
        flush_incomplete(Flush::Busy);
    }

    #[test]
    fn sentinels_are_consumed_without_content_callbacks_and_removed_after_the_barrier() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(Some(sentinel.path().to_owned()), Flush::Delivered);
        let callbacks = WatchCallbacks::new(|_| panic!("a sentinel is not content"));
        let mut opts = options(root.path(), callbacks);
        // No liveness tick, so no delivery heartbeat shares the directory with the barrier's sentinel.
        opts.liveness_interval = Duration::from_secs(60);
        let watcher = FileWatcher::with_backend(root.path(), opts, backend).unwrap();
        assert!(watcher.barrier_until(Instant::now() + Duration::from_secs(2)));
        assert_eq!(std::fs::read_dir(sentinel.path()).unwrap().count(), 0);
        watcher.close().unwrap();
        assert!(!watcher.barrier());
    }

    #[test]
    fn close_joins_a_held_callback_and_repeated_close_waits_for_completion() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let callbacks = WatchCallbacks::new(move |_| {
            entered_tx.send(()).unwrap();
            lock(&release_rx)
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Ok(())
        });
        let watcher = Arc::new(
            FileWatcher::with_backend(
                root.path(),
                options(root.path(), callbacks),
                backend.clone(),
            )
            .unwrap(),
        );
        backend.change(root.path(), "page.md");
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let first = Arc::clone(&watcher);
        let first_done = done_tx.clone();
        let closer = thread::spawn(move || {
            first.close().unwrap();
            first_done.send(()).unwrap();
        });
        while !backend.closed.load(Ordering::Acquire) {
            thread::yield_now();
        }
        let second = Arc::clone(&watcher);
        let second_closer = thread::spawn(move || {
            second.close().unwrap();
            done_tx.send(()).unwrap();
        });
        let premature = done_rx.recv_timeout(Duration::from_millis(50));
        release_tx.send(()).unwrap();
        closer.join().unwrap();
        second_closer.join().unwrap();
        assert!(premature.is_err());
        assert!(watcher.is_closed_for_test());
    }

    #[test]
    fn an_unexpected_liveness_probe_failure_breaks_the_epoch_before_reporting_the_watcher_dead() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (tx, rx) = mpsc::channel();
        let breaks = tx.clone();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_break = Box::new(move |cause| {
            breaks.send(format!("break:{}", cause.name())).unwrap();
            Ok(())
        });
        callbacks.on_failure = Box::new(move |error| {
            tx.send(format!("failure:{error}")).unwrap();
            Ok(())
        });
        let mut options = options(root.path(), callbacks);
        options.root_is_alive = Box::new(|| {
            Err(RootStoreError::Other(Box::new(WatcherPanic(
                "probe failed".into(),
            ))))
        });
        let watcher = FileWatcher::with_backend(root.path(), options, backend).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "break:WATCHER_DIED"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "failure:probe failed"
        );
        watcher.close().unwrap();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_panicking_handler_breaks_before_failure_while_an_event_error_keeps_watching() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (tx, rx) = mpsc::channel();
        let breaks = tx.clone();
        let mut callbacks = WatchCallbacks::new(|path| {
            if path.name() == "error.md" {
                return Err(Box::new(WatcherPanic("event failed".into())));
            }
            panic!("handler failed")
        });
        callbacks.on_break = Box::new(move |cause| {
            breaks.send(cause.name().to_owned()).unwrap();
            Ok(())
        });
        callbacks.on_failure = Box::new(move |error| {
            tx.send(error.to_string()).unwrap();
            Ok(())
        });
        let watcher = FileWatcher::with_backend(
            root.path(),
            options(root.path(), callbacks),
            backend.clone(),
        )
        .unwrap();
        backend.change(root.path(), "error.md");
        assert!(watcher.barrier_until(Instant::now() + Duration::from_secs(1)));
        backend.change(root.path(), "panic.md");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "WATCHER_DIED"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "handler failed"
        );
        watcher.close().unwrap();
    }

    #[test]
    fn a_root_deleted_before_registration_is_reported_lost_instead_of_crashing_watcher_construction()
     {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("already-gone");
        let (tx, rx) = mpsc::channel();
        let mut options = options(&root, WatchCallbacks::new(|_| Ok(())));
        options.root_is_alive = Box::new(|| Ok(false));
        options.on_root_lost = Box::new(move || {
            tx.send(()).unwrap();
            Ok(())
        });
        let watcher = FileWatcher::new(&root, &parent.path().join("sentinel"), options).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        watcher.close().unwrap();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_regular_file_root_constructs_and_its_first_probe_publishes_only_root_lost() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("file");
        std::fs::write(&root, "not a directory").unwrap();
        let (tx, rx) = mpsc::channel();
        let breaks = tx.clone();
        let failures = tx.clone();
        let mut callbacks = WatchCallbacks::new(|_| panic!("a file root has no content events"));
        callbacks.on_break = Box::new(move |cause| {
            breaks.send(cause.name().to_owned()).unwrap();
            Ok(())
        });
        callbacks.on_failure = Box::new(move |_| {
            failures.send("failure".into()).unwrap();
            Ok(())
        });
        let mut opts = options(&root, callbacks);
        opts.on_root_lost = Box::new(move || {
            tx.send("lost".into()).unwrap();
            Ok(())
        });
        let watcher = FileWatcher::new(&root, &parent.path().join("sentinel"), opts).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "ROOT_LOST"
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "lost");
        watcher.close().unwrap();
        assert!(watcher.shared.root_gone.load(Ordering::Acquire));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn registration_failure_classification_a_vanished_directory_stays_quiet_anything_else_warns_the_consequence()
     {
        assert!(!FileWatcher::log_registration_failure(
            Path::new("/tmp/vanished"),
            &io::Error::from(io::ErrorKind::NotFound)
        ));
        assert!(FileWatcher::log_registration_failure(
            Path::new("/tmp/huge-tree/sub"),
            &io::Error::other("User limit of inotify watches reached")
        ));
    }

    #[test]
    fn a_cancelled_key_over_a_deleted_directory_is_no_gap_one_over_a_directory_still_standing_is_a_gap()
     {
        let root = tempfile::tempdir().unwrap();
        let standing = root.path().join("still-here");
        std::fs::create_dir(&standing).unwrap();
        assert!(!FileWatcher::cancellation_is_a_gap(Some(
            &root.path().join("deleted-subdir")
        )));
        assert!(FileWatcher::cancellation_is_a_gap(Some(&standing)));
        assert!(FileWatcher::cancellation_is_a_gap(None));
    }

    #[test]
    fn two_level_mode_filters_deeper_paths_and_keeps_reserved_directory_changes() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (tx, rx) = mpsc::channel();
        let mut options = options(
            root.path(),
            WatchCallbacks::new(move |path| {
                tx.send(path.value()).unwrap();
                Ok(())
            }),
        );
        options.mode = WatchMode::TwoLevels;
        let watcher = FileWatcher::with_backend(root.path(), options, backend.clone()).unwrap();
        backend.change(root.path(), "discussions/entry");
        backend.change(root.path(), "discussions/entry/deeper");
        assert!(watcher.barrier_until(Instant::now() + Duration::from_secs(1)));
        watcher.close().unwrap();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec!["discussions/entry"]);
    }

    #[test]
    fn coverage_loss_breaks_once_and_recovery_only_reports_the_transition() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (tx, rx) = mpsc::channel();
        let coverage = tx.clone();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_coverage = Box::new(move |value| {
            coverage.send(format!("{value:?}")).unwrap();
            Ok(())
        });
        callbacks.on_break = Box::new(move |value| {
            tx.send(value.name().to_owned()).unwrap();
            Ok(())
        });
        let watcher = FileWatcher::with_backend(
            root.path(),
            options(root.path(), callbacks),
            backend.clone(),
        )
        .unwrap();
        backend.send(WatchEvent::Coverage(vec![root.path().join("sub")]));
        backend.send(WatchEvent::Coverage(vec![root.path().join("sub")]));
        backend.send(WatchEvent::Coverage(Vec::new()));
        assert!(watcher.barrier_until(Instant::now() + Duration::from_secs(1)));
        watcher.close().unwrap();
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec!["Partial", "COVERAGE_LOST", "Whole"]
        );
    }

    #[test]
    fn failed_initial_coverage_callback_closes_the_backend() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        lock(&backend.uncovered).push(root.path().join("sub"));
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_coverage = Box::new(|_| Err(Box::new(WatcherPanic("coverage failed".into()))));
        assert!(
            FileWatcher::with_backend(
                root.path(),
                options(root.path(), callbacks),
                backend.clone()
            )
            .is_err()
        );
        assert!(backend.closed.load(Ordering::Acquire));
    }

    #[test]
    fn a_panicking_initial_coverage_callback_still_closes_the_backend() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        lock(&backend.uncovered).push(root.path().join("sub"));
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_coverage = Box::new(|_| panic!("coverage panicked"));
        let error = FileWatcher::with_backend(
            root.path(),
            options(root.path(), callbacks),
            backend.clone(),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "coverage panicked");
        assert!(backend.closed.load(Ordering::Acquire));
    }

    #[test]
    fn close_errors_and_panics_are_returned_after_joining_and_repeated_close_completes() {
        for mode in 1..=2 {
            let root = tempfile::tempdir().unwrap();
            let backend = FakeBackend::new(None, Flush::Delivered);
            backend.close_failure.store(mode, Ordering::Release);
            let watcher = FileWatcher::with_backend(
                root.path(),
                options(root.path(), WatchCallbacks::new(|_| Ok(()))),
                backend,
            )
            .unwrap();
            let error = watcher.close().unwrap_err();
            assert_eq!(
                error.to_string(),
                if mode == 1 {
                    "close failed"
                } else {
                    "close panicked"
                }
            );
            assert!(watcher.is_closed_for_test());
            watcher.close().unwrap();
        }
    }

    #[test]
    fn unrepresentable_watch_deadlines_return_a_typed_error_and_close_the_backend() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let mut opts = options(root.path(), WatchCallbacks::new(|_| Ok(())));
        opts.liveness_interval = Duration::MAX;
        let error = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap_err();
        assert!(
            matches!(error, RootStoreError::Io(ref error) if error.kind() == io::ErrorKind::InvalidInput)
        );
        assert!(backend.closed.load(Ordering::Acquire));
    }

    fn fixture_rows(data: &str, expected: usize, group: &str, root: &Path) {
        let mut count = 0;
        for row in data.lines().filter(|row| !row.starts_with('#')) {
            count += 1;
            let columns = row.split('\t').collect::<Vec<_>>();
            assert_eq!(columns.len(), 3);
            if columns[0] == group {
                let path = root.join(columns[1]);
                if columns[2] == "-" {
                    std::fs::create_dir_all(path).unwrap();
                    continue;
                }
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, columns[2].replace("\\n", "\n").replace("\\t", "\t")).unwrap();
            }
        }
        assert_eq!(count, expected);
    }

    fn seeded(group: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fixture_rows(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/watcher/seeds.tsv"
            )),
            10,
            group,
            root.path(),
        );
        root
    }

    fn changes(group: &str, root: &Path) {
        fixture_rows(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/watcher/changes.tsv"
            )),
            15,
            group,
            root,
        );
    }

    fn native_filter(
        group: &str,
        ignore: IgnoreRules,
        exclusion: impl FnOnce(&Path) -> PathBuf,
        expected: &str,
    ) {
        let root = seeded(group);
        let sentinel = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut opts = options(
            root.path(),
            WatchCallbacks::new(move |path| {
                tx.send(path.value()).unwrap();
                Ok(())
            }),
        );
        opts.ignore_rules = ignore;
        opts.excluded.push(exclusion(root.path()));
        let watcher = FileWatcher::new(root.path(), sentinel.path(), opts).unwrap();
        changes(group, root.path());
        assert!(watcher.barrier());
        watcher.close().unwrap();
        let seen = rx.try_iter().collect::<Vec<_>>();
        assert!(
            seen.iter().any(|path| path == expected),
            "positive content control missing: {seen:?}"
        );
        assert!(
            !seen.iter().any(|path| path.starts_with("data")
                || path.starts_with(".git")
                || path.starts_with("state")),
            "{seen:?}"
        );
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn git_churn_and_the_excluded_nested_data_dir_never_reach_the_callback_content_events_do_the_exclusion_warns()
     {
        let events = capture(|| {
            native_filter(
                "filtered",
                IgnoreRules::default(),
                |root| root.join("data"),
                "docs/sentinel.md",
            )
        });
        assert_eq!(
            events
                .iter()
                .filter(
                    |(level, message)| *level == tracing::Level::WARN && message.contains("data")
                )
                .count(),
            1
        );
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn watch_registration_skips_a_nested_data_dir_subdirectory() {
        native_filter(
            "nested",
            IgnoreRules::default(),
            |root| root.join("data"),
            "docs/sentinel.md",
        );
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn watch_registration_excludes_a_nested_data_dir_spelled_through_a_root_alias() {
        let root = seeded("alias");
        let base = tempfile::tempdir().unwrap();
        let alias = base.path().join("alias");
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut opts = options(
            root.path(),
            WatchCallbacks::new(move |path| {
                tx.send(path.value()).unwrap();
                Ok(())
            }),
        );
        opts.excluded.push(alias.join("state"));
        let watcher = FileWatcher::new(root.path(), sentinel.path(), opts).unwrap();
        changes("alias", root.path());
        assert!(watcher.barrier());
        watcher.close().unwrap();
        let seen = rx.try_iter().collect::<Vec<_>>();
        assert!(seen.iter().any(|path| path == "docs/sentinel.md"));
        assert!(!seen.iter().any(|path| path.starts_with("state")));
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_legacy_ignore_glob_matching_the_empty_relative_path_does_not_skip_the_root_registration() {
        let root = seeded("emptyglob");
        let sentinel = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut opts = options(
            root.path(),
            WatchCallbacks::new(move |path| {
                tx.send(path.value()).unwrap();
                Ok(())
            }),
        );
        opts.ignore_rules = IgnoreRules::new(vec!["*".into()]).unwrap();
        let watcher = FileWatcher::new(root.path(), sentinel.path(), opts).unwrap();
        changes("emptyglob", root.path());
        assert!(watcher.barrier());
        watcher.close().unwrap();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn an_ancestor_data_dir_content_dir_nested_inside_it_never_excludes_the_tree_the_watcher_still_fires()
     {
        let data = seeded("ancestor");
        let root = data.path().join("content");
        let sentinel = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut opts = options(
            &root,
            WatchCallbacks::new(move |path| {
                tx.send(path.value()).unwrap();
                Ok(())
            }),
        );
        opts.excluded.push(data.path().to_owned());
        let watcher = FileWatcher::new(&root, sentinel.path(), opts).unwrap();
        changes("ancestor", data.path());
        assert!(watcher.barrier());
        watcher.close().unwrap();
        assert!(rx.try_iter().any(|path| path == "touched.md"));
    }

    #[test]
    fn filename_decoding_and_normalization_match_the_callback_text_contract() {
        use std::os::unix::ffi::OsStringExt;
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/watcher/paths.tsv"
        ));
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(None, Flush::Delivered);
        let (tx, rx) = mpsc::channel();
        let watcher = FileWatcher::with_backend(
            root.path(),
            options(
                root.path(),
                WatchCallbacks::new(move |path| {
                    tx.send(path.value()).unwrap();
                    Ok(())
                }),
            ),
            backend.clone(),
        )
        .unwrap();
        let mut count = 0;
        for row in data.lines().filter(|row| !row.starts_with('#')) {
            let (hex, expected) = row.split_once('\t').unwrap();
            let bytes = hex
                .as_bytes()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            let path = root
                .path()
                .canonicalize()
                .unwrap()
                .join(std::ffi::OsString::from_vec(bytes));
            backend.send(WatchEvent::Change {
                path,
                kind: WatchChangeKind::Changed,
                directory: false,
            });
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), expected);
            count += 1;
        }
        watcher.close().unwrap();
        assert_eq!(count, 4);
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn native_watcher_publishes_a_break_after_root_removal_and_recreation() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("site");
        std::fs::create_dir(&root).unwrap();
        let page = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/watcher/page.md"
        ));
        std::fs::write(root.join("page.md"), page).unwrap();
        let sentinel = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut callbacks = WatchCallbacks::new(|_| Ok(()));
        callbacks.on_break = Box::new(move |cause| {
            tx.send(cause).unwrap();
            Ok(())
        });
        let watcher = FileWatcher::new(&root, sentinel.path(), options(&root, callbacks)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("decoy.md"), page).unwrap();
        rx.recv_timeout(Duration::from_secs(20)).unwrap();
        watcher.close().unwrap();
    }

    // Only FSEvents needs a separate sentinel stream and validates its placement.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_sentinel_directory_spelled_through_a_content_alias_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let base = tempfile::tempdir().unwrap();
        let alias = base.path().join("alias");
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        let result = FileWatcher::new(
            root.path(),
            &alias.join("sentinel"),
            options(root.path(), WatchCallbacks::new(|_| Ok(()))),
        );
        assert!(
            matches!(result, Err(RootStoreError::Io(error)) if error.kind() == io::ErrorKind::InvalidInput)
        );
    }

    // Linux fences drain inotify without creating sentinel files.
    #[cfg(target_os = "macos")]
    #[test]
    #[cfg_attr(target_os = "macos", ignore = "waits on live FSEvents delivery")]
    fn a_sentinel_under_excluded_data_is_observed_by_the_barrier_without_content_callbacks() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let sentinel = data.join("runtime/watch-sentinel/root");
        let (tx, rx) = mpsc::channel();
        let mut opts = options(
            root.path(),
            WatchCallbacks::new(move |path| {
                tx.send(path.value()).unwrap();
                Ok(())
            }),
        );
        opts.excluded.push(data.clone());
        let watcher = FileWatcher::new(root.path(), &sentinel, opts).unwrap();
        std::fs::write(data.join("private.md"), "private").unwrap();
        std::fs::write(root.path().join("page.md"), "content").unwrap();
        let complete = watcher.barrier_until(Instant::now() + Duration::from_secs(5));
        watcher.close().unwrap();
        assert!(
            complete,
            "excluded sentinel was not delivered to the barrier"
        );
        let changes = rx.try_iter().collect::<Vec<_>>();
        assert!(changes.iter().any(|path| path == "page.md"), "{changes:?}");
        assert!(
            changes.iter().all(|path| !path.starts_with("data")),
            "{changes:?}"
        );
        assert_eq!(std::fs::read_dir(&sentinel).unwrap().count(), 0);
    }

    // Only FSEvents needs a separate sentinel stream and validates its placement.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_sentinel_inside_content_without_an_exclusion_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let result = FileWatcher::new(
            root.path(),
            &root.path().join("runtime/watch-sentinel/root"),
            options(root.path(), WatchCallbacks::new(|_| Ok(()))),
        );
        assert!(
            matches!(result, Err(RootStoreError::Io(error)) if error.kind() == io::ErrorKind::InvalidInput)
        );
    }

    type Logs = Arc<Mutex<Vec<(tracing::Level, String)>>>;
    struct Capture(Logs);
    struct Message(String);
    impl tracing::field::Visit for Message {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }
    impl tracing::Subscriber for Capture {
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Thread-local subscribers must not cache another thread's interest globally.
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
            lock(&self.0).push((*event.metadata().level(), message.0));
        }
    }
    pub(crate) fn capture(block: impl FnOnce()) -> Vec<(tracing::Level, String)> {
        let logs = Arc::new(Mutex::new(Vec::new()));
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let _interest_guard = tracing::Dispatch::new(Capture(Arc::clone(&logs)));
        tracing::subscriber::with_default(Capture(Arc::clone(&logs)), block);
        lock(&logs).clone()
    }

    #[test]
    fn capture_keeps_callsites_registered_by_threads_without_subscribers_enabled() {
        fn emit() {
            tracing::info!("thread-local capture");
        }
        let logs = capture(|| {
            thread::spawn(emit).join().unwrap();
            emit();
        });
        assert_eq!(
            logs,
            vec![(tracing::Level::INFO, "thread-local capture".into())]
        );
    }

    #[test]
    fn backend_watch_limit_mapping_reaches_the_registration_warning() {
        let failure = crate::watch_backend::inotify_add_watch_error(io::Error::from_raw_os_error(
            libc::ENOSPC,
        ));
        let logs = capture(|| {
            assert!(FileWatcher::log_registration_failure(
                Path::new("/tmp/huge-tree/sub"),
                &failure,
            ));
        });
        assert_eq!(
            logs,
            vec![(
                tracing::Level::WARN,
                "could not watch /tmp/huge-tree/sub: edits under it will NOT trigger rebuilds until a restart or a manual rescan: User limit of inotify watches reached".into(),
            )]
        );
    }

    #[test]
    fn registration_and_exclusion_warning_text_keeps_the_operator_consequence() {
        let logs = capture(|| {
            let _ = FileWatcher::log_registration_failure(
                Path::new("/tmp/vanished"),
                &io::Error::from(io::ErrorKind::NotFound),
            );
            let _ = FileWatcher::log_registration_failure(
                Path::new("/tmp/huge-tree/sub"),
                &io::Error::other("User limit of inotify watches reached"),
            );
        });
        let warnings = logs
            .iter()
            .filter(|(level, _)| *level == tracing::Level::WARN)
            .collect::<Vec<_>>();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].1.contains("/tmp/huge-tree/sub"));
        assert!(warnings[0].1.contains("will NOT trigger rebuilds"));
    }
}
