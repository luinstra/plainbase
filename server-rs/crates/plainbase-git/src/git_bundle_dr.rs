//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/GitBundleDr.kt`.

use std::any::Any;
use std::collections::HashSet;
use std::error::Error;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plainbase_domain::compat;
use plainbase_domain::history::CommitIdentity;
use plainbase_domain::service::{Alarm, RootStoreError};
use plainbase_fs::{DirectoryStreamError, GlobError, close_file, with_directory_stream_glob};
use plainbase_lifecycle::CompletionWait;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_objectstore::{
    BUNDLE_TRANSFER_TIMEOUT_MILLIS, ClientError, ObjectContentStore, ObjectStoreClient,
    ObjectStoreException,
};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    GitError, GitExecutor, GitPlumbing, GitRepoLocks, GitResult, RepoPathError, RepoPathResolver,
};

/// What [`GitBundleDr::new`] wires together. The JVM server's constructor parameters become fields here, because that
/// many positional parameters fail the `too_many_arguments` lint.
pub struct GitBundleDrPorts<C: ObjectStoreClient + ?Sized> {
    pub exec: GitExecutor,
    pub object_store: Arc<ObjectContentStore<C>>,
    pub mirror_root: PathBuf,
    /// `DATA_DIR/tmp`: the restore fetch target and the ship-time bundle-create target share one path and name.
    pub tmp_dir: PathBuf,
    /// The restore-pending marker (`DATA_DIR/restore-pending`): a plain file, never a ref, so it survives a wholesale
    /// `.git` delete.
    pub sentinel_path: PathBuf,
    /// The server identity, as both author and committer, for the boot reconcile commit; never a human or agent
    /// identity.
    pub identity: CommitIdentity,
    pub clock: Arc<dyn compat::Clock>,
    /// The same raw-on-disk repo-relative path function supplied to the object-history selection.
    pub repo_path: RepoPathResolver,
    /// Where this type's own per-operation temp indexes live (the reconcile commit); created lazily.
    pub git_home: PathBuf,
    pub locks: GitRepoLocks,
}

impl<C: ObjectStoreClient + ?Sized> fmt::Debug for GitBundleDrPorts<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitBundleDrPorts")
            .field("exec", &self.exec)
            .field("object_store", &self.object_store)
            .field("mirror_root", &self.mirror_root)
            .field("tmp_dir", &self.tmp_dir)
            .field("sentinel_path", &self.sentinel_path)
            .field("identity", &self.identity)
            .field("git_home", &self.git_home)
            .field("locks", &self.locks)
            .finish_non_exhaustive()
    }
}

/// Git-over-mirror disaster recovery for object storage with git enabled: a bucket-shipped `.git` bundle
/// (`<prefix>/.plainbase/history.bundle`) is the recovery artifact a lost or wiped `DATA_DIR` restores from, so a fresh
/// boot recovers commit-grained history, not just content.
///
/// The serve boot sequence calls it strictly around the object store's hydrate:
/// - [`restore`](Self::restore) (before hydrate): the completeness gate and the restore-pending truth table decide
///   whether a real bundle restore is owed, and perform it (init, fetch, retarget, reset) when so.
/// - [`reconcile_boot_commit`](Self::reconcile_boot_commit) (after hydrate, only when `restore` found work owed): ONE
///   plumbing commit capturing exactly the divergence between the bucket authority and the bundle tip, through the same
///   [`GitPlumbing`] chokepoint the history provider's commit uses.
/// - [`on_commit_async`](Self::on_commit_async) (per save, off the write-pipeline monitor): the debounced ship cadence
///   that keeps the bucket bundle fresh, dispatched onto the owned ship worker. [`on_commit`](Self::on_commit) is the
///   synchronous variant, for the boot reconcile and tests.
///
/// The locks are SHARED with the object-mode history provider through the prepared root-history selection:
/// `repo_write` excludes a commit's ref mutation from this type's `bundle create` and reconcile ref mutation; `ship`
/// single-flights the whole ship operation, so an older ship can never land after a newer one, and a graceful-shutdown
/// flush racing an in-flight cadence ship is serialized the same way.
///
/// Strict hydrate is enforced by the CALLER (startup passes `strict = restored.is_restored()` to hydrate), not here:
/// this type only decides WHETHER a restore or reconcile is owed and performs the git-side halves.
///
/// The cadence entry points and the boot reconcile take an `Arc` receiver: the debounce alarm and the ship worker run
/// work on behalf of the DR after the caller has returned.
pub struct GitBundleDr<C: ObjectStoreClient + ?Sized> {
    ports: GitBundleDrPorts<C>,
    alarm: Arc<dyn Alarm>,
    /// The ONE owned worker every ASYNC ship runs on: both the per-save dispatch and the debounce alarm submit to it,
    /// so no ship is ever an unmanaged thread that could outlive [`close`](Self::close). One worker gives the same
    /// in-process single flight the `ship` lock already guarantees, and makes it JOINABLE: close stops and joins it
    /// before the transport closes. Injectable, so a test can drive dispatch deterministically.
    ship_dispatcher: Arc<dyn ShipDispatcher>,
    default_alarm: Weak<ExecutorAlarm>,
    default_ship_dispatcher: Weak<ShipThread>,
    /// What close requests once a scheduled ship outlives its grace.
    ship_stop: ShipStop,
    cadence: Mutex<Cadence>,
}

/// The scheduled ship's stop. Once requested, a running scheduled `bundle create` is killed and reaped and its upload
/// is cancelled; restore, the boot reconcile and the final flush never consult it. Only this module can make one, so no
/// commit, discussion commit, maintenance, restore or rebuild can be handed a stop.
#[derive(Debug)]
pub(crate) struct ShipStop {
    git: AtomicBool,
    put: CancellationToken,
}

impl ShipStop {
    fn new() -> Self {
        Self {
            git: AtomicBool::new(false),
            put: CancellationToken::new(),
        }
    }

    /// Dropping the upload's future also covers a stalled body write and the wait for response headers, where a check
    /// between chunks could never fire.
    fn request(&self) {
        self.git.store(true, Ordering::Release);
        self.put.cancel();
    }

    /// Whether a running git invocation must be cut short.
    #[must_use]
    pub(crate) fn git_stop_requested(&self) -> bool {
        self.git.load(Ordering::Acquire)
    }
}

impl<C: ObjectStoreClient + ?Sized> fmt::Debug for GitBundleDr<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitBundleDr")
            .field("ports", &self.ports)
            .finish_non_exhaustive()
    }
}

/// The ship cadence, all under one lock.
#[derive(Debug, Default)]
struct Cadence {
    pending_commits: i32,
    armed: bool,
    ever_shipped: bool,
    consecutive_ship_failures: i32,
    closed: bool,
    /// At most ONE ship worker at a time. Without it, every commit during a slow first ship would make
    /// `record_commit` return true again (first-ever stays true until the upload completes) and the caller would
    /// dispatch ANOTHER ship, an unbounded backlog all serialized behind the `ship` lock. Set by the dispatcher
    /// (`record_commit`, `on_alarm`) and by a ship's entry; a finishing ship re-arms ONE follow-up if commits
    /// accumulated meanwhile.
    ship_in_flight: bool,
}

/// One scheduled ship, as the ship worker runs it.
pub type ShipJob = Box<dyn FnOnce() + Send>;

/// Where scheduled ships run: one worker taking jobs in submission order. [`ShipThread`] is the production worker; a
/// test may supply one that captures jobs without running them, keeps its thread alive after its last job, or panics.
pub trait ShipDispatcher: Send + Sync {
    /// Queues `job`, or refuses it once [`shutdown`](Self::shutdown) has run or the worker cannot take it.
    fn submit(&self, job: ShipJob) -> Result<(), ShipRejected>;

    /// Stops accepting jobs; queued and running jobs still finish.
    fn shutdown(&self);

    /// After [`shutdown`](Self::shutdown), waits up to `timeout` for the worker to end; true once it has.
    #[must_use]
    fn await_termination(&self, timeout: Duration) -> bool;

    /// After [`shutdown`](Self::shutdown), waits without bound for the worker to end. A worker that panicked returns
    /// the panic as an error carrying its text.
    fn join(&self) -> Result<(), BoxError>;
}

/// A ship job the dispatcher refused: it had stopped accepting, or its worker could not start or had ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ShipRejected {
    message: String,
}

impl ShipRejected {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// The production [`ShipDispatcher`]: one thread named `plainbase-bundle-dr-ship`, fed by a channel. The thread starts
/// with the first job, as the JVM's single-thread executor's did, so a thread that cannot start refuses that job. It
/// logs through the tracing dispatcher of the caller that built it.
pub struct ShipThread {
    dispatch: tracing::Dispatch,
    /// The only sender: dropping it, at shutdown or with this value, ends the worker once its queue drains.
    sender: Mutex<Option<Sender<ShipJob>>>,
    lifecycle: Arc<ShipThreadLifecycle>,
    /// Held while joining, so every concurrent joiner returns only after the actual join.
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for ShipThread {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ShipThread").finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct ShipThreadLifecycle {
    state: Mutex<ShipThreadState>,
    changed: Condvar,
}

#[derive(Debug)]
struct ShipThreadState {
    accepting: bool,
    started: bool,
    finished: bool,
}

impl ShipThreadState {
    fn terminated(&self) -> bool {
        !self.accepting && (!self.started || self.finished)
    }
}

impl Default for ShipThread {
    fn default() -> Self {
        Self::new()
    }
}

impl ShipThread {
    pub fn new() -> Self {
        Self {
            dispatch: tracing::dispatcher::get_default(Clone::clone),
            sender: Mutex::new(None),
            lifecycle: Arc::new(ShipThreadLifecycle {
                state: Mutex::new(ShipThreadState {
                    accepting: true,
                    started: false,
                    finished: false,
                }),
                changed: Condvar::new(),
            }),
            worker: Mutex::new(None),
        }
    }

    fn start(&self) -> io::Result<Sender<ShipJob>> {
        let (sender, jobs) = mpsc::channel::<ShipJob>();
        let lifecycle = Arc::clone(&self.lifecycle);
        let dispatch = self.dispatch.clone();
        let worker = thread::Builder::new()
            .name(SHIP_THREAD_NAME.to_owned())
            .spawn(move || {
                let _finished = WorkerFinished(&lifecycle);
                tracing::dispatcher::with_default(&dispatch, || {
                    jobs.into_iter().for_each(|job| job())
                });
            })?;
        *lock_unpoisoned(&self.worker) = Some(worker);
        Ok(sender)
    }
}

impl ShipDispatcher for ShipThread {
    fn submit(&self, job: ShipJob) -> Result<(), ShipRejected> {
        let refusal = {
            let mut sender = lock_unpoisoned(&self.sender);
            let mut state = lock_unpoisoned(&self.lifecycle.state);
            if !state.accepting {
                Some("the bundle ship thread is shut down".to_owned())
            } else if sender.is_none() {
                match self.start() {
                    Ok(started) => {
                        state.started = true;
                        *sender = Some(started);
                        None
                    }
                    Err(failure) => {
                        Some(format!("the bundle ship thread could not start: {failure}"))
                    }
                }
            } else {
                None
            }
        };
        if let Some(message) = refusal {
            // The refused job is dropped here, outside both locks: it may own the last handle on its DR.
            drop(job);
            return Err(ShipRejected::new(message));
        }
        let sent = lock_unpoisoned(&self.sender)
            .as_ref()
            .map(|sender| sender.send(job));
        match sent {
            Some(Ok(())) => Ok(()),
            // A send fails only after the worker ended, which a panicking job causes.
            Some(Err(_)) => Err(ShipRejected::new("the bundle ship thread has ended")),
            // A shutdown raced this submit between the two locks.
            None => Err(ShipRejected::new("the bundle ship thread is shut down")),
        }
    }

    fn shutdown(&self) {
        let sender = {
            let mut sender = lock_unpoisoned(&self.sender);
            lock_unpoisoned(&self.lifecycle.state).accepting = false;
            self.lifecycle.changed.notify_all();
            sender.take()
        };
        drop(sender);
    }

    fn await_termination(&self, timeout: Duration) -> bool {
        let lifecycle = &self.lifecycle;
        match Instant::now().checked_add(timeout) {
            Some(deadline) => CompletionWait::await_until(
                deadline,
                &lifecycle.state,
                &lifecycle.changed,
                ShipThreadState::terminated,
                || {},
                CompletionWait::WAIT_SLICE_MILLIS,
            ),
            None => {
                CompletionWait::await_forever(
                    &lifecycle.state,
                    &lifecycle.changed,
                    ShipThreadState::terminated,
                    || {},
                );
                true
            }
        }
    }

    fn join(&self) -> Result<(), BoxError> {
        let mut worker = lock_unpoisoned(&self.worker);
        match worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|payload| CaughtPanic::of(&*payload).into()),
            None => Ok(()),
        }
    }
}

/// Publishes the worker's end, a panic included, so a timed termination wait sees it.
struct WorkerFinished<'a>(&'a ShipThreadLifecycle);

impl Drop for WorkerFinished<'_> {
    fn drop(&mut self) {
        lock_unpoisoned(&self.0.state).finished = true;
        self.0.changed.notify_all();
    }
}

/// Why [`GitBundleDr::close`] failed. It reads as its primary failure, the first one close met, and keeps every later
/// failure as a secondary in the order it happened.
#[derive(Debug)]
pub struct GitBundleDrCloseError {
    primary: BoxError,
    secondaries: Vec<BoxError>,
}

impl GitBundleDrCloseError {
    /// The first failure: closing the alarm, or else draining and joining the ship worker, or else classifying the
    /// mirror.
    pub fn primary(&self) -> &(dyn Error + Send + Sync + 'static) {
        &*self.primary
    }

    /// The failures after the primary.
    pub fn secondaries(&self) -> &[BoxError] {
        &self.secondaries
    }
}

impl fmt::Display for GitBundleDrCloseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.primary, formatter)
    }
}

impl Error for GitBundleDrCloseError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.primary.source()
    }
}

/// The three-way outcome of [`GitBundleDr::git_state`]. A bare ok-or-not boolean cannot distinguish a genuinely
/// incomplete or absent `.git` (safe to delete and re-restore, which self-heals a crash mid-fetch) from one that git
/// simply CANNOT READ in this environment (dubious ownership, permissions, a timeout, or any other non-definitive
/// failure). Conflating the two would delete a complete but unreadable repo on a guess, the data-loss hole this type
/// exists to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitState {
    Complete,
    DefinitivelyIncomplete,
    Unreadable,
}

impl GitState {
    /// The pure classification (no I/O, so it is testable apart from [`GitBundleDr::git_state`]) of a `rev-parse
    /// --verify HEAD^{commit}` result, given whether `.git` exists on disk. In order:
    /// 1. ok: [`GitState::Complete`].
    /// 2. `.git` absent entirely: [`GitState::DefinitivelyIncomplete`] (nothing to misread; a fresh install or an
    ///    abandoned restore).
    /// 3. stderr carries git's stable dubious-ownership refusal ("detected dubious ownership"):
    ///    [`GitState::Unreadable`]. The executor clears the environment and pins no `safe.directory`, so its pinned
    ///    config cannot suppress this failure without a `safe.directory=*` security regression; it must fail closed
    ///    here instead.
    /// 4. stderr carries a definitive "no real repo here yet" signature ("not a git repository" for a non-repo
    ///    directory, "Needed a single revision" for an unborn HEAD or a freshly initialized empty repo):
    ///    [`GitState::DefinitivelyIncomplete`].
    /// 5. Anything else (permission denied, a timeout's exit -1, or any other non-definitive failure):
    ///    [`GitState::Unreadable`]. Fail CLOSED by default, never assume incomplete.
    #[must_use]
    pub fn classify(result: &GitResult, git_dir_exists: bool) -> Self {
        if result.ok() {
            return Self::Complete;
        }
        if !git_dir_exists {
            return Self::DefinitivelyIncomplete;
        }
        if result.stderr.contains(DUBIOUS_OWNERSHIP_STDERR) {
            return Self::Unreadable;
        }
        if DEFINITIVELY_INCOMPLETE_STDERR
            .iter()
            .any(|signature| result.stderr.contains(signature))
        {
            return Self::DefinitivelyIncomplete;
        }
        Self::Unreadable
    }
}

/// The restore truth table's outcome: whether a real restore ran and, when it did, the bundle tip the boot reconcile
/// diffs against. A restore always has its tip, so the two cannot disagree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Restored {
    tip: Option<String>,
}

impl Restored {
    pub const NOT_RESTORED: Self = Self { tip: None };

    fn with_tip(tip: String) -> Self {
        Self { tip: Some(tip) }
    }

    #[must_use]
    pub fn is_restored(&self) -> bool {
        self.tip.is_some()
    }

    #[must_use]
    pub fn tip(&self) -> Option<&str> {
        self.tip.as_deref()
    }
}

/// The boot abort when the mirror `.git` classifies [`GitState::Unreadable`]: present, but git cannot positively
/// confirm it as either complete or incomplete in this environment (dubious ownership, permissions, or any other
/// non-definitive failure). Deleting on a guess could destroy a complete, otherwise-healthy repo, so this fails loud
/// instead, with the same actionable-message idiom as the git-unavailable startup refusal. Startup refuses to serve
/// with its message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct GitMirrorUnreadableException {
    message: String,
}

/// Why a restore or a boot reconcile failed. Startup refuses to serve with the message, which every variant shows
/// unchanged.
#[derive(Debug, thiserror::Error)]
pub enum GitBundleDrError {
    /// The mirror `.git` exists but git cannot read it; nothing was deleted and the bucket was never asked.
    #[error(transparent)]
    MirrorUnreadable(#[from] GitMirrorUnreadableException),
    /// The bundle fetch failed for any reason other than a missing bundle, as the object store's actionable boot
    /// refusal.
    #[error(transparent)]
    BootRefusal(#[from] ObjectStoreException),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Enumerating the hydrated mirror failed.
    #[error(transparent)]
    Store(#[from] RootStoreError),
    /// The repo path resolver could not answer, such as object history whose callbacks are not armed yet.
    #[error(transparent)]
    RepoPath(#[from] RepoPathError),
    /// The husk listing's glob did not compile.
    #[error(transparent)]
    Glob(#[from] GlobError),
    /// The bundle upload failed.
    #[error(transparent)]
    Transfer(#[from] ClientError),
}

impl<C: ObjectStoreClient + ?Sized + 'static> GitBundleDr<C> {
    /// A DR with its own debounce alarm thread, `plainbase-bundle-dr-cadence`, and its own [`ShipThread`]. Fails only
    /// when the alarm thread cannot start.
    pub fn new(ports: GitBundleDrPorts<C>) -> io::Result<Self> {
        let alarm = Arc::new(ExecutorAlarm::with_thread_name(CADENCE_THREAD_NAME)?);
        let ship_dispatcher = Arc::new(ShipThread::new());
        Ok(Self {
            ports,
            default_alarm: Arc::downgrade(&alarm),
            default_ship_dispatcher: Arc::downgrade(&ship_dispatcher),
            alarm,
            ship_dispatcher,
            ship_stop: ShipStop::new(),
            cadence: Mutex::new(Cadence::default()),
        })
    }

    #[doc(hidden)]
    pub fn locks(&self) -> &GitRepoLocks {
        &self.ports.locks
    }

    /// Observes termination of both production workers. Injected workers cannot be observed here.
    #[doc(hidden)]
    #[must_use]
    pub fn is_closed_for_test(&self) -> bool {
        self.default_alarm
            .upgrade()
            .is_some_and(|alarm| alarm.is_terminated_for_test())
            && self
                .default_ship_dispatcher
                .upgrade()
                .is_some_and(|ship| lock_unpoisoned(&ship.lifecycle.state).terminated())
    }

    /// Replaces the debounce alarm.
    pub fn with_alarm(mut self, alarm: Arc<dyn Alarm>) -> Self {
        self.alarm = alarm;
        self
    }

    /// Replaces the ship worker.
    pub fn with_ship_dispatcher(mut self, ship_dispatcher: Arc<dyn ShipDispatcher>) -> Self {
        self.ship_dispatcher = ship_dispatcher;
        self
    }

    /// `git rev-parse --verify HEAD^{commit}` classified by [`GitState::classify`]: NEVER whether `.git` exists alone
    /// (an incomplete, mid-fetch `.git` must not read as complete) and NEVER a bare ok-or-not boolean.
    #[must_use]
    pub fn git_state(&self) -> GitState {
        let result =
            self.ports
                .exec
                .run(&["rev-parse", "--verify", "HEAD^{commit}"], &[], None, None);
        GitState::classify(&result, self.ports.mirror_root.join(".git").exists())
    }

    #[must_use]
    pub fn sentinel_present(&self) -> bool {
        self.ports.sentinel_path.exists()
    }

    /// The restore truth table (after the data-dir lock, before the object store's hydrate), keyed on
    /// [`git_state`](Self::git_state):
    /// 1. [`GitState::Complete`], no sentinel: [`Restored::NOT_RESTORED`] (a warm restart; nothing owed, no GET).
    /// 2. [`GitState::Complete`], sentinel present: a crash landed between a prior restore's `reset` and its
    ///    reconcile. The mirror IS current, so reconcile is merely OWED against the current tip: no GET, no re-fetch,
    ///    and the bucket is not touched when the bundle is not even needed.
    /// 3. [`GitState::Unreadable`]: ABORT THE BOOT. Git cannot positively confirm the mirror is incomplete, so
    ///    deleting it would risk destroying a complete, otherwise-healthy repo. Never reaches the GET or the delete.
    /// 4. [`GitState::DefinitivelyIncomplete`]: a real restore is needed. STREAM the bundle to the tmp file. A
    ///    transport failure other than a definitive 404 FAILS THE BOOT, reclassified through the object store's boot
    ///    refusal into the same operator-actionable refusal the hydrate LIST self-check uses, never a raw error; only a
    ///    definitive 404 means "no bundle". A 404 is a fresh install or an abandoned restore: clear a stale sentinel
    ///    (else a 404 plus an incomplete `.git` would owe a restore forever), clear any partial `.git`, and return
    ///    [`Restored::NOT_RESTORED`]. A found bundle: write the sentinel AFTER the fetch lands, clear any partial
    ///    `.git` (healing a crash mid-fetch), then init, fetch with `fetch.fsckObjects=true`, retarget and `reset
    ///    --mixed`, deleting the tmp bundle on every way out of those steps.
    pub fn restore(&self) -> Result<Restored, GitBundleDrError> {
        match self.git_state() {
            GitState::Complete => {
                if !self.sentinel_present() {
                    return Ok(Restored::NOT_RESTORED);
                }
                let tip = self.parse_sha_or_throw(
                    &["rev-parse", "HEAD"],
                    "rev-parse HEAD (complete .git, sentinel present)",
                )?;
                return Ok(Restored::with_tip(tip));
            }
            GitState::Unreadable => return Err(self.unreadable_mirror().into()),
            GitState::DefinitivelyIncomplete => {}
        }
        // A transport, credential or signature failure other than a 404 MUST stay fatal, never read as "no bundle"
        // (which would init fresh and clobber); only the message changes here. This GET is the FIRST network call on
        // the restore path, strictly before hydrate's own LIST self-check, so a raw connect, TLS or object-store
        // failure would otherwise bypass that actionable classification; the same boot refusal keeps the operator's
        // message identical either way.
        fs::create_dir_all(&self.ports.tmp_dir)?;
        let tmp_bundle_path = self.ports.tmp_dir.join(TMP_BUNDLE_FILENAME);
        // STREAM the (possibly large) bundle straight to the tmp file, never into memory. A panic takes the error's
        // path. The JVM server also turned an out-of-memory failure here into the boot refusal; Rust aborts the
        // process on allocation failure instead.
        let fetched = catch_unwind(AssertUnwindSafe(|| {
            self.ports
                .object_store
                .fetch_history_bundle_to(&tmp_bundle_path)
        }));
        let found = match fetched {
            Ok(Ok(found)) => found,
            Ok(Err(failure)) => {
                let _ = delete_if_exists(&tmp_bundle_path);
                return Err(self.ports.object_store.boot_refusal(failure).into());
            }
            Err(payload) => {
                let _ = delete_if_exists(&tmp_bundle_path);
                let failure = CaughtPanic::of(&*payload);
                return Err(self.ports.object_store.boot_refusal(failure).into());
            }
        };
        if !found {
            let _ = delete_if_exists(&tmp_bundle_path);
            // Never owe a restore forever on a stale sentinel plus a 404 plus an incomplete `.git`.
            self.clear_sentinel()?;
            self.delete_partial_git()?;
            // The provider's prepare, or the first commit, inits a fresh empty repo later.
            return Ok(Restored::NOT_RESTORED);
        }
        self.write_sentinel()?;
        // Heal a crash mid-fetch: a partial `.git` left by an earlier interrupted restore.
        self.delete_partial_git()?;
        fs::create_dir_all(&self.ports.mirror_root)?;
        // No disk leak and no stale-bundle hazard: the guard deletes the tmp bundle however the steps below end.
        let _tmp_bundle = ScratchFile(tmp_bundle_path.clone());
        self.run_or_throw(&["init"], "init", None)?;
        // fsck the bundle AT THE SOURCE on this rare restore path. The leading `-c` is NOT added to the executor's
        // pinned config, so the hot path (every other git call) never fscks.
        // `--update-head-ok`: a fresh `init` leaves HEAD symbolically pointing at the unborn `refs/heads/main`, the
        // currently checked-out branch of a non-bare repo, and git REFUSES to fetch into the checked-out branch by
        // default (`fatal: refusing to fetch into branch ... checked out`). `--update-head-ok` is git's documented
        // escape for a caller, not a human, driving the fetch directly.
        self.run_or_throw(
            &[
                OsStr::new("-c"),
                OsStr::new("fetch.fsckObjects=true"),
                OsStr::new("fetch"),
                OsStr::new("--update-head-ok"),
                tmp_bundle_path.as_os_str(),
                OsStr::new("refs/heads/*:refs/heads/*"),
            ],
            "fetch",
            // Size-dependent, so it may exceed the default 30 s.
            Some(BUNDLE_GIT_TIMEOUT_SECONDS),
        )?;
        let branch_ref = self.resolve_bundle_branch(&tmp_bundle_path)?;
        self.run_or_throw(&["symbolic-ref", "HEAD", &branch_ref], "symbolic-ref", None)?;
        let tip = self.parse_sha_or_throw(
            &["rev-parse", &branch_ref],
            &format!("rev-parse {branch_ref}"),
        )?;
        // Index only; never touches worktree files.
        self.run_or_throw(&["reset", "--mixed", &tip], "reset --mixed", None)?;
        Ok(Restored::with_tip(tip))
    }

    /// `git bundle list-heads <tmp bundle>`, its first head ref. Plainbase bundles are `--all` under the pinned
    /// `init.defaultBranch=main`, so `refs/heads/main` is both the typical value and the fallback.
    fn resolve_bundle_branch(&self, tmp_bundle_path: &Path) -> Result<String, GitError> {
        let result = self.run_or_throw(
            &[
                OsStr::new("bundle"),
                OsStr::new("list-heads"),
                tmp_bundle_path.as_os_str(),
            ],
            "bundle list-heads",
            None,
        )?;
        let text = result.stdout_text();
        let reference = compat::lines(&text)
            .find(|line| !compat::is_blank(line))
            .and_then(|line| {
                // A whitespace-run split of a trimmed line, so no token is empty.
                compat::trim(line)
                    .split(is_regex_whitespace)
                    .filter(|token| !token.is_empty())
                    .nth(1)
            });
        Ok(reference
            .filter(|reference| reference.starts_with("refs/"))
            .unwrap_or(DEFAULT_BRANCH_REF)
            .to_owned())
    }

    /// No-op when `restored` is [`Restored::NOT_RESTORED`]: a warm restart or a no-bundle fresh install never gets a
    /// boot commit. Otherwise ONE plumbing commit capturing exactly the divergence between the authority and the
    /// bundle tip, under `repo_write` (the same lock the history provider's commit holds), through the shared
    /// [`GitPlumbing`] chokepoint. Clears the restore-pending sentinel once done, committed or no-op: the reconcile
    /// obligation is discharged either way.
    pub fn reconcile_boot_commit(
        self: &Arc<Self>,
        restored: &Restored,
    ) -> Result<(), GitBundleDrError> {
        let Some(tip) = restored.tip() else {
            return Ok(());
        };
        let committed = {
            let _repo_write = self.ports.locks.lock_repo_write();
            self.reconcile_commit(tip)?
        };
        // A reconcile that commits never passes through the provider's per-save ship trigger, so it arms the ship
        // cadence here. This FIRST ship runs SYNCHRONOUSLY on the boot thread (`bundle create`, then an upload bounded
        // by the transfer timeout) before serving begins; the log keeps a slow recovery upload from reading as a
        // startup hang. It runs after the write lock is released, because a ship takes the `ship` lock and then
        // `repo_write`.
        if committed {
            tracing::info!(
                "boot reconcile committed; shipping the refreshed DR bundle synchronously before serving (a slow upload here is not a hang)"
            );
            self.on_commit();
        }
        self.clear_sentinel()?;
        Ok(())
    }

    /// The reconcile commit; true when a commit landed, false for a clean no-op.
    fn reconcile_commit(&self, tip: &str) -> Result<bool, GitBundleDrError> {
        let exec = &self.ports.exec;
        fs::create_dir_all(&self.ports.git_home)?;
        let index_path = self.ports.git_home.join(format!("idx-{}", Uuid::new_v4()));
        // Git takes the index location as an environment value, which the executor passes as text.
        let index_value = index_path
            .to_str()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "the git home {} is not valid UTF-8, so it cannot hold a temp index",
                        self.ports.git_home.display()
                    ),
                )
            })?
            .to_owned();
        let _index = ScratchFile(index_path);
        let index_env = [("GIT_INDEX_FILE", index_value.as_str())];
        GitPlumbing::seed_index(exec, &index_env, Some(tip))?;
        let tip_files = self.list_tip_files(tip)?;
        let mut authoritative_repo_paths = HashSet::new();
        for path in self.ports.object_store.authoritative_mirror_paths()? {
            let repo_relative_path = (self.ports.repo_path)(&path)?;
            let bytes = fs::read(self.ports.mirror_root.join(&repo_relative_path))?;
            GitPlumbing::stage_blob(exec, &index_env, &repo_relative_path, &bytes)?;
            authoritative_repo_paths.insert(repo_relative_path);
        }
        // The remove set is keyed off the AUTHORITY (the mirror paths after strict hydrate), never raw disk absence:
        // a tip file absent from the authority is force-removed from the index.
        for tip_file in &tip_files {
            if !authoritative_repo_paths.contains(tip_file) {
                GitPlumbing::remove_from_index(exec, &index_env, tip_file)?;
            }
        }
        let new_tree = GitPlumbing::write_tree(exec, &index_env)?;
        let base_tree = format!("{tip}^{{tree}}");
        let base_tree = self.parse_sha_or_throw(
            &["rev-parse", &base_tree],
            &format!("rev-parse {base_tree}"),
        )?;
        if new_tree == base_tree {
            // Even a clean no-op can follow an earlier crash that landed the reconcile commit (update-ref succeeded)
            // but never resynced the live index, such as a retry through the sentinel after exactly that crash. Resync
            // against the tip regardless, so a stale live index never lingers.
            self.sync_live_index_after_reconcile(tip);
            return Ok(false);
        }
        let identity = &self.ports.identity;
        let identity_env = GitPlumbing::identity_env(identity, identity, self.ports.clock.now());
        let new_commit = GitPlumbing::commit_tree(
            exec,
            &index_env,
            &new_tree,
            Some(tip),
            &identity_env,
            RECONCILE_MESSAGE,
        )?;
        let result =
            GitPlumbing::update_ref(exec, self.current_branch_ref().as_deref(), &new_commit, tip);
        if !result.ok() {
            return Err(command_failure("update-ref", result).into());
        }
        // Porcelain parity: the recipe staged into a TEMP index, so the LIVE `.git/index` is still at the OLD tip and
        // `git status` would show phantom differences for every reconciled path. Unlike the provider commit's
        // single-file live-index sync (a surgical `--cacheinfo` add of the one changed blob), a reconcile can span ANY
        // number of adds and removes, so the equivalent here is `reset --mixed` against the NEW commit, the same
        // index-only primitive `restore` uses to seed the index after a fetch.
        self.sync_live_index_after_reconcile(&new_commit);
        Ok(true)
    }

    /// Resyncs the LIVE `.git/index` (never the per-operation temp index) to `commit` through `reset --mixed`: an
    /// index-only operation that never touches worktree files, which already match because the mirror IS the
    /// authority. Best-effort and NON-FATAL, since the commit (or the lack of one) already landed: a failure only leaves
    /// `git status` showing a stale porcelain view and never corrupts history.
    fn sync_live_index_after_reconcile(&self, commit: &str) {
        let result = self
            .ports
            .exec
            .run(&["reset", "--mixed", commit], &[], None, None);
        if !result.ok() {
            tracing::warn!(
                "live-index sync after reconcile failed (commit already landed; non-fatal): {}",
                result.stderr
            );
        }
    }

    /// `git ls-tree -r --name-only -z <tip>`, NUL-parsed, so a name with an embedded newline stays one name.
    fn list_tip_files(&self, tip: &str) -> Result<Vec<String>, GitError> {
        let result = self.run_or_throw(
            &["ls-tree", "-r", "--name-only", "-z", tip],
            "ls-tree",
            None,
        )?;
        Ok(result
            .stdout_text()
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect())
    }

    fn current_branch_ref(&self) -> Option<String> {
        let result = self
            .ports
            .exec
            .run(&["symbolic-ref", "HEAD"], &[], None, None);
        if !result.ok() {
            return None;
        }
        let text = result.stdout_text();
        let reference = compat::trim(&text);
        (!reference.is_empty() && reference.starts_with("refs/")).then(|| reference.to_owned())
    }

    fn write_sentinel(&self) -> io::Result<()> {
        if let Some(parent) = self.ports.sentinel_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if !self.ports.sentinel_path.exists() {
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&self.ports.sentinel_path)?;
            close_file(file)?;
        }
        Ok(())
    }

    fn clear_sentinel(&self) -> io::Result<()> {
        delete_if_exists(&self.ports.sentinel_path)
    }

    /// Clears a `.git` this call has already classified [`GitState::DefinitivelyIncomplete`]; never called on
    /// [`GitState::Unreadable`], which aborts the boot first. Belt and braces: it renames the `.git` ASIDE to a
    /// dot-prefixed `.git.pre-restore-<epoch-millis>-<uuid>` sibling rather than deleting it irreversibly, so an
    /// operator has a last-ditch recovery window if this self-heal ever fires against a mirror that was not actually
    /// incomplete. Dot-prefixed, so the content path policy excludes it from content scans like other hidden paths.
    /// Falls back to an outright delete only if the rename itself fails (cross-device or permission trouble, say), and
    /// never leaves the incomplete `.git` in place to keep being misread as complete-ish debris.
    ///
    /// A `.git` that is unborn and empty (no refs and no objects: a bare `git init` with nothing ever fetched or
    /// committed into it) has NOTHING for the rename-aside to preserve, so it is deleted OUTRIGHT instead. This matters
    /// on a git-enabled object instance that never committed: the provider's `prepare` inits an empty repo on EVERY boot
    /// that lacks one, so a crash-looping container that never lands a save would otherwise rename that empty repo
    /// aside once per restart. A `.git` that DOES carry a ref or an object worth a last-ditch look still takes the
    /// rename-aside path, and the minted husks are bounded by the single trailing reap every branch below reaches.
    ///
    /// After any restore that reaches this method and whose mirror exists, at most [`HUSK_KEEP_COUNT`] minted husks
    /// remain under the mirror; a restore whose mirror directory does not exist yet is a clean no-op here.
    fn delete_partial_git(&self) -> Result<(), GitBundleDrError> {
        let git_dir = self.ports.mirror_root.join(".git");
        if !git_dir.exists() {
            // Absent: nothing to clear; any legacy husks are still reaped below.
        } else if self.is_unborn_and_empty() {
            if let Err(failure) = delete_recursively(&git_dir) {
                tracing::warn!(
                    error = %compat::error_chain(&failure),
                    "could not delete the unborn/empty .git before restore; leaving it in place"
                );
            }
        } else {
            let renamed_aside = self.ports.mirror_root.join(format!(
                "{PRE_RESTORE_HUSK_PREFIX}{}-{}",
                epoch_millis(self.ports.clock.now()),
                Uuid::new_v4()
            ));
            if let Err(failure) = move_without_replacing(&git_dir, &renamed_aside) {
                tracing::warn!(
                    error = %compat::error_chain(&failure),
                    "could not rename aside the incomplete .git before restore; deleting it instead"
                );
                delete_recursively(&git_dir)?;
            }
        }
        self.reap_pre_restore_husks()
    }

    /// Bounds the `.git.pre-restore-*` husks the rename-aside mints: keeps the newest [`HUSK_KEEP_COUNT`] by the
    /// epoch-millis embedded in each name and reaps the rest, best-effort (a failed reap never fails a restore). Only
    /// ever removes what the rename-aside provably minted: a name that does not match the `<epoch>-<uuid>` shape is
    /// SKIPPED, never deleted. Runs boot-serial inside the data-dir lock region before any watcher or pipeline thread
    /// exists, so it needs no lock. On a fresh or lost-`DATA_DIR` boot the partial-git clear runs before the mirror
    /// directory is created; a missing mirror holds no husks, so it is not listed at all.
    fn reap_pre_restore_husks(&self) -> Result<(), GitBundleDrError> {
        let mirror_root = &self.ports.mirror_root;
        if !mirror_root.exists() {
            return Ok(());
        }
        let listed = with_directory_stream_glob(
            mirror_root,
            &format!("{PRE_RESTORE_HUSK_PREFIX}*"),
            |entries| {
                entries
                    .filter_map(|entry| match entry {
                        Err(failure) => Some(Err(failure)),
                        Ok(path) => minted_husk_epoch(&path).map(|epoch| Ok((epoch, path))),
                    })
                    .collect::<io::Result<Vec<_>>>()
            },
        );
        let mut husks = match listed {
            Ok(husks) => husks,
            Err(DirectoryStreamError::Io(failure)) => {
                tracing::warn!(
                    error = %compat::error_chain(&failure),
                    "could not list the mirror to reap pre-restore husks; skipping this reap"
                );
                return Ok(());
            }
            Err(DirectoryStreamError::Glob(failure)) => return Err(failure.into()),
        };
        // Newest first by embedded time, ties by name. A minted name is ASCII, so byte order is the JVM's string order.
        husks.sort_by(|(left_epoch, left), (right_epoch, right)| {
            right_epoch
                .cmp(left_epoch)
                .then_with(|| right.file_name().cmp(&left.file_name()))
        });
        for (_, husk) in husks.into_iter().skip(HUSK_KEEP_COUNT) {
            if let Err(failure) = delete_recursively(&husk) {
                tracing::warn!(
                    error = %compat::error_chain(&failure),
                    "could not reap the pre-restore husk {}; leaving it in place",
                    path_text(&husk)
                );
            }
        }
        Ok(())
    }

    /// True only when the mirror's `.git` holds NO ref and NO object: genuinely nothing an operator could ever recover
    /// from a rename-aside. `git show-ref` is the plumbing check: it exits non-zero with empty stdout when the repo has
    /// no refs at all (a bare `init`, or a crash before any ref was written). ANY ref present, even one whose target
    /// object is missing after an interrupted fetch, is treated as "might be worth a last look" and still takes the
    /// preserve path. Only called on a `.git` this call has already classified [`GitState::DefinitivelyIncomplete`],
    /// so a repo with a resolvable `HEAD^{commit}` never reaches here.
    fn is_unborn_and_empty(&self) -> bool {
        let result = self.ports.exec.run(&["show-ref"], &[], None, None);
        // POSITIVE proof only: git's CLEAN "no refs" outcome is exit 1 with EMPTY stdout AND stderr. A non-zero exit
        // alone conflates that with an UNCERTAIN failure (the executor's exit -1 for a timeout or an abnormal end, or a
        // permission or corruption failure that writes diagnostic stderr), which must fall back to the SAFE
        // rename-aside, never an outright delete of a repo that might hold recoverable state. AND the object database
        // must be empty: refs can be absent while a crashed fetch left dangling but recoverable objects, which also
        // take the preserve path.
        let clean_no_refs = result.exit_code == 1
            && compat::is_blank(&result.stdout_text())
            && compat::is_blank(&result.stderr);
        clean_no_refs && self.object_database_empty()
    }

    /// True only when `git count-objects -v` reports ZERO loose AND ZERO packed objects; any failure or uncertainty is
    /// false, so the repo is preserved rather than deleted on a failed count.
    fn object_database_empty(&self) -> bool {
        let result = self
            .ports
            .exec
            .run(&["count-objects", "-v"], &[], None, None);
        if !result.ok() {
            return false;
        }
        let text = result.stdout_text();
        let (Some(loose), Some(packed)) = (
            object_count(&text, OBJECT_COUNT_LABEL),
            object_count(&text, OBJECT_IN_PACK_LABEL),
        ) else {
            return false;
        };
        loose == 0 && packed == 0
    }

    /// The boot abort for an unreadable mirror: git cannot positively confirm its `.git` is incomplete, so `restore`
    /// refuses to guess and delete it. The message stays actionable and never echoes git's stderr.
    fn unreadable_mirror(&self) -> GitMirrorUnreadableException {
        let mirror_root = path_text(&self.ports.mirror_root);
        GitMirrorUnreadableException {
            message: format!(
                "the object-mode mirror .git at {mirror_root} exists but git cannot read it - most likely a DATA_DIR \
                 ownership/permission change (e.g. a container/host UID mismatch triggering git's dubious-ownership \
                 refusal). Plainbase runs git with a hermetic config (global/system config nulled), so `safe.directory` \
                 cannot fix this - instead change ownership so the server process's user owns {mirror_root}, or \
                 otherwise restore read access to it, then restart. Refusing to delete a repo it cannot positively \
                 confirm is incomplete."
            ),
        }
    }

    /// The in-memory half of the per-save cadence trigger: records a commit and decides whether a ship is owed RIGHT
    /// NOW (the FIRST real commit of this process, so a fresh instance killed early does not lose ALL history; or the
    /// [`SHIP_COMMIT_THRESHOLD`]-commit cadence), arming the debounce alarm for [`SHIP_MAX_LATENCY_MILLIS`] otherwise.
    /// No git and no network call, so it is cheap enough to run on the write-pipeline monitor's own thread, as the
    /// per-save wiring does: the ship OBLIGATION is decided before the save returns success, not raced by an async
    /// dispatch a crash could pre-empt. When this returns true the caller runs the slow ship (`bundle create` and the
    /// upload) OFF that thread, never under `repo_write` or the write-pipeline monitor.
    #[must_use = "true hands the caller the ship reservation, which only running or dispatching the ship releases"]
    pub fn record_commit(self: &Arc<Self>) -> bool {
        let (due, unscheduled) = {
            let mut cadence = lock_unpoisoned(&self.cadence);
            if cadence.closed {
                return false;
            }
            cadence.pending_commits = cadence.pending_commits.wrapping_add(1);
            let first_ever = !cadence.ever_shipped && cadence.pending_commits == 1;
            if first_ever || cadence.pending_commits >= SHIP_COMMIT_THRESHOLD {
                // A debounce alarm armed by an EARLIER commit still fires later and re-ships redundantly (harmless,
                // but wasteful): the alarm has no cancel. Clearing the flag lets the NEXT commit after this ship arm
                // its own fresh alarm rather than no-op against a stale armed flag.
                cadence.armed = false;
                // Single flight: with a ship already running, do not dispatch another. The pending count keeps
                // growing and the running ship re-arms one follow-up when it ends.
                if cadence.ship_in_flight {
                    return false;
                }
                cadence.ship_in_flight = true;
                (true, None)
            } else if !cadence.armed && !cadence.ship_in_flight {
                (false, self.arm(&mut cadence))
            } else {
                (false, None)
            }
        };
        warn_if_unscheduled(unscheduled);
        due
    }

    /// [`record_commit`](Self::record_commit), then, when due, [`ship_best_effort`](Self::ship_best_effort) on the SAME
    /// thread: the synchronous variant for the boot reconcile, which is off any write-pipeline monitor and WANTS the
    /// first ship to land before serving, and for tests. The per-save wiring calls
    /// [`on_commit_async`](Self::on_commit_async) instead.
    pub fn on_commit(self: &Arc<Self>) {
        if self.record_commit() {
            self.ship_best_effort();
        }
    }

    /// The per-save entry: [`record_commit`](Self::record_commit) decides and reserves synchronously, then the slow ship
    /// goes to the owned ship worker, never an unmanaged thread that could run a `bundle create` and an upload AFTER
    /// [`close`](Self::close) drained the worker and the object-store transport closed. Returns at once.
    pub fn on_commit_async(self: &Arc<Self>) {
        if self.record_commit() {
            self.dispatch_ship();
        }
    }

    /// Submits one [`ship_best_effort`](Self::ship_best_effort) run to the ship worker. The caller has already RESERVED
    /// `ship_in_flight` under the cadence lock, so this is the reserve-and-dispatch pair's second half. A REFUSED submit
    /// (the worker is shutting down in close, or has ended) RELEASES the reservation, so the cadence cannot wedge with
    /// `ship_in_flight` stuck true: the graceful-shutdown flush still ships the latest state, and a re-arm covers owed
    /// commits. The scheduled ship carries the DR's stop, so close can cut it short once its grace runs out.
    fn dispatch_ship(self: &Arc<Self>) {
        let dr = Arc::clone(self);
        let Err(refused) = self.ship_dispatcher.submit(Box::new(move || {
            dr.ship_best_effort_with(Some(&dr.ship_stop))
        })) else {
            return;
        };
        let unscheduled = {
            let mut cadence = lock_unpoisoned(&self.cadence);
            cadence.ship_in_flight = false;
            if !cadence.closed && !cadence.armed && cadence.pending_commits > 0 {
                self.arm(&mut cadence)
            } else {
                None
            }
        };
        tracing::warn!(
            error = %compat::error_chain(&refused),
            "bundle ship dispatch rejected (shutting down?); the graceful-shutdown flush covers the latest state"
        );
        warn_if_unscheduled(unscheduled);
    }

    /// The debounce alarm's action. Reserves and dispatches in ONE critical section, so a `record_commit` between a
    /// separate decision and a late reservation cannot dispatch a SECOND ship. Skips once closed (an alarm can fire
    /// after close, and an upload over a closed transport is post-shutdown noise) or while a ship is reserved (single
    /// flight: the running ship re-arms a follow-up when commits are owed).
    pub fn on_alarm(self: &Arc<Self>) {
        let dispatch = {
            let mut cadence = lock_unpoisoned(&self.cadence);
            cadence.armed = false;
            if cadence.closed || cadence.ship_in_flight {
                false
            } else {
                cadence.ship_in_flight = true;
                true
            }
        };
        if dispatch {
            self.dispatch_ship();
        }
    }

    /// A best-effort [`ship`](Self::ship): it never fails and never panics into a save, poll or shutdown. A failure logs
    /// a WARN, escalating to ERROR after [`SHIP_FAILURE_ESCALATION_THRESHOLD`] in a row, and leaves the DR bundle stale
    /// until a ship succeeds. Callable off-thread once `record_commit` or the debounce alarm decided a ship is due. A
    /// panicking ship is contained like a failing one, so the reservation is always released. Allocation failure aborts
    /// the process instead; the JVM server contained an out-of-memory upload here. This runs on the caller's thread and
    /// nothing stops it.
    pub fn ship_best_effort(self: &Arc<Self>) {
        self.ship_best_effort_with(None);
    }

    /// [`ship_best_effort`](Self::ship_best_effort), cut short by `stop` when one is given.
    fn ship_best_effort_with(self: &Arc<Self>, stop: Option<&ShipStop>) {
        {
            let mut cadence = lock_unpoisoned(&self.cadence);
            // Idempotent when a dispatcher reserved it; a direct call sets it here.
            cadence.ship_in_flight = true;
            cadence.pending_commits = 0;
        }
        let failure: Option<BoxError> =
            match catch_unwind(AssertUnwindSafe(|| self.ship_with(stop))) {
                Ok(Ok(())) => {
                    let mut cadence = lock_unpoisoned(&self.cadence);
                    cadence.ever_shipped = true;
                    cadence.consecutive_ship_failures = 0;
                    None
                }
                Ok(Err(failure)) => Some(Box::new(failure)),
                Err(payload) => Some(Box::new(CaughtPanic::of(&*payload))),
            };
        // Releases the reservation and re-arms on every way out from here, a panicking log subscriber included, as the
        // JVM server's `finally` did.
        let _settlement = ShipSettlement {
            dr: self,
            failed: failure.is_some(),
        };
        if let Some(failure) = &failure {
            let failures = {
                let mut cadence = lock_unpoisoned(&self.cadence);
                cadence.consecutive_ship_failures =
                    cadence.consecutive_ship_failures.wrapping_add(1);
                cadence.consecutive_ship_failures
            };
            if failures >= SHIP_FAILURE_ESCALATION_THRESHOLD {
                tracing::error!(
                    error = %compat::error_chain(&**failure),
                    "bundle ship failed {failures} times in a row ({failure}); the DR bundle is stale until a ship succeeds"
                );
            } else {
                tracing::warn!(
                    error = %compat::error_chain(&**failure),
                    "bundle ship failed ({failure}); the next commit or cadence tick retries"
                );
            }
        }
    }

    /// Ends a ship: releases the reservation, then re-arms ONE follow-up when work is owed. A FAILED ship must retry,
    /// and a SUCCESSFUL ship that coalesced commits during its slow upload must ship them next. The alarm is one-shot
    /// and guarded by the armed flag, so this schedules at most one follow-up, never one per commit.
    fn settle_ship(self: &Arc<Self>, failed: bool) {
        let unscheduled = {
            let mut cadence = lock_unpoisoned(&self.cadence);
            cadence.ship_in_flight = false;
            if !cadence.closed && !cadence.armed && (failed || cadence.pending_commits > 0) {
                self.arm(&mut cadence)
            } else {
                None
            }
        };
        warn_if_unscheduled(unscheduled);
    }

    /// Arms the debounce alarm under the cadence lock. The flag is set only once the alarm took the action, whose run
    /// clears it under this same lock; a refused schedule leaves the cadence disarmed, so the next commit arms it again,
    /// and returns the refusal for the caller to log once the lock is released.
    fn arm(self: &Arc<Self>, cadence: &mut Cadence) -> Option<BoxError> {
        let dr = Arc::downgrade(self);
        // The action holds only a weak handle, so a pending alarm does not keep a dropped DR alive.
        let scheduled = self.alarm.after(
            SHIP_MAX_LATENCY_MILLIS,
            Box::new(move || {
                if let Some(dr) = dr.upgrade() {
                    dr.on_alarm();
                }
            }),
        );
        match scheduled {
            Ok(()) => {
                cadence.armed = true;
                None
            }
            Err(failure) => Some(failure),
        }
    }

    /// `bundle create --all` under `repo_write` (mutually exclusive with a concurrent commit's ref mutation, so the
    /// bundle is never torn), then the upload OUTSIDE that lock (never hold it across a network call) but still inside
    /// the `ship` lock: whole ships run single-flight, so a slow older ship can never land after a newer one. Only ships
    /// wait on the `ship` lock; no save ever waits on the network. Nothing stops it.
    pub fn ship(&self) -> Result<(), GitBundleDrError> {
        self.ship_with(None)
    }

    /// [`ship`](Self::ship); with `stop`, its `bundle create` is killed and its upload cancelled once the stop is
    /// requested.
    fn ship_with(&self, stop: Option<&ShipStop>) -> Result<(), GitBundleDrError> {
        let _ship = self.ports.locks.lock_ship();
        fs::create_dir_all(&self.ports.tmp_dir)?;
        let tmp_bundle_path = self.ports.tmp_dir.join(TMP_BUNDLE_FILENAME);
        let _tmp_bundle = ScratchFile(tmp_bundle_path.clone());
        // A `bundle create` killed mid-run leaves git's lock file beside the bundle, and every later create would then
        // refuse to start. Ships are single-flight per DATA_DIR under the `ship` lock, so a lock file seen here is stale.
        delete_if_exists(&self.ports.tmp_dir.join(TMP_BUNDLE_LOCK_FILENAME))?;
        {
            // Once written the bundle is a consistent snapshot, so the upload below streams it OUTSIDE `repo_write`.
            let _repo_write = self.ports.locks.lock_repo_write();
            let args = [
                OsStr::new("bundle"),
                OsStr::new("create"),
                tmp_bundle_path.as_os_str(),
                OsStr::new("--all"),
            ];
            // A full-history bundle can take longer than the default 30 s.
            let timeout = Some(BUNDLE_GIT_TIMEOUT_SECONDS);
            let result = match stop {
                Some(stop) => self.ports.exec.run_stoppable(&args, timeout, stop),
                None => self.ports.exec.run(&args, &[], None, timeout),
            };
            if !result.ok() {
                return Err(command_failure("bundle create", result).into());
            }
        }
        // STREAM the file to the upload, never read it into memory, so a large bundle cannot exhaust a small host. The
        // upload is unconditional: the bucket is a last-writer store, and bundle monotonicity rests ENTIRELY on one
        // instance per DATA_DIR (the data-dir lock) plus the in-process single flight of the `ship` lock. A SECOND
        // bundle-shipping code path (a CLI backup, a future multi-writer) would break the recovery artifact TWO ways:
        // an out-of-order unconditional upload regresses it, and the signing itself breaks, since the request's
        // payload hash is computed from the file before its body streams, so a concurrent grow mismatches the hash and
        // a concurrent shrink sends fewer bytes than the declared length. Single writer, always.
        let store = &self.ports.object_store;
        match stop {
            Some(stop) => store.put_history_bundle_from_cancellable(&tmp_bundle_path, &stop.put)?,
            None => store.put_history_bundle_from(&tmp_bundle_path)?,
        }
        Ok(())
    }

    /// The graceful-shutdown flush: stops accepting new ships, drains the owned ship worker, then makes one best-effort
    /// final ship through the same `ship` lock before the object-store transport closes.
    ///
    /// In order: mark the DR closed, so no later commit or alarm dispatches a ship; close the debounce alarm; stop the
    /// worker and wait up to the grace for it; if it is still running, warn, stop its ship (the `bundle create` is
    /// killed and the upload cancelled) and wait one more grace, warning again if it still runs; join the worker without
    /// bound, so no scheduled ship outlives close; classify the mirror; and only for a complete mirror run the final
    /// flush, which nothing stops. Each step runs under `catch_unwind`, so a failure or panic never skips a later one.
    /// The alarm's failure is the primary; a join failure, a worker panic or a panicking classification is the primary
    /// when there is none, else the next secondary. A failed or panicking final flush only warns and is never part of
    /// the result.
    pub fn close(&self) -> Result<(), GitBundleDrCloseError> {
        // Released before the steps below: the alarm's running action and a running ship both take this lock.
        lock_unpoisoned(&self.cadence).closed = true;
        let mut failures = Vec::new();
        guarded_step(&mut failures, || self.alarm.close());
        // Nothing in the Rust server interrupts threads, so the JVM server's interrupt capture between these steps has
        // no counterpart; the ship stop is the only way close cuts a running ship short.
        let mut drained = false;
        guarded_step(&mut failures, || {
            self.ship_dispatcher.shutdown();
            drained = self.ship_dispatcher.await_termination(SHIP_SHUTDOWN_GRACE);
            if !drained {
                tracing::warn!(
                    "a bundle ship worker did not finish within {SHIP_SHUTDOWN_GRACE_SECONDS}s of shutdown; interrupting it"
                );
            }
            Ok(())
        });
        if !drained {
            guarded_step(&mut failures, || {
                self.ship_stop.request();
                Ok(())
            });
            guarded_step(&mut failures, || {
                if !self.ship_dispatcher.await_termination(SHIP_SHUTDOWN_GRACE) {
                    tracing::warn!(
                        "a bundle ship worker is still running after interrupt; waiting for actual termination before the final flush"
                    );
                }
                Ok(())
            });
        }
        // Every admitted ship is joined before the final attempt and the transport close.
        guarded_step(&mut failures, || self.ship_dispatcher.join());

        // `bundle create --all` refuses to create an empty bundle in a repo with no commit ("fatal: Refusing to create
        // empty bundle"), so a mirror that is not complete skips the flush rather than logging a scary but harmless
        // failure on every clean shutdown of a fresh install that has not committed yet. An UNREADABLE `.git`
        // (permissions flipped mid-run) is NOT that case, so its skip warns, giving the operator a shutdown-side hint.
        let state = match catch_unwind(AssertUnwindSafe(|| self.git_state())) {
            Ok(state) => state,
            Err(payload) => {
                failures.push(Box::new(CaughtPanic::of(&*payload)));
                GitState::Unreadable
            }
        };
        match state {
            GitState::Complete => {
                if let Some(failure) = failure_of(catch_unwind(AssertUnwindSafe(|| self.ship()))) {
                    tracing::warn!(
                        error = %compat::error_chain(&*failure),
                        "graceful-shutdown bundle ship failed ({failure}); the DR bundle stays as of the last successful ship"
                    );
                }
            }
            GitState::Unreadable => tracing::warn!(
                "graceful-shutdown bundle ship skipped: the mirror .git is UNREADABLE (ownership/permissions?); the DR bundle stays as of the last successful ship"
            ),
            GitState::DefinitivelyIncomplete => {}
        }
        let mut failures = failures.into_iter();
        match failures.next() {
            None => Ok(()),
            Some(primary) => Err(GitBundleDrCloseError {
                primary,
                secondaries: failures.collect(),
            }),
        }
    }

    fn run_or_throw(
        &self,
        args: &[impl AsRef<OsStr>],
        step: &str,
        timeout_seconds_override: Option<i64>,
    ) -> Result<GitResult, GitError> {
        let result = self
            .ports
            .exec
            .run(args, &[], None, timeout_seconds_override);
        if result.ok() {
            Ok(result)
        } else {
            Err(command_failure(step, result))
        }
    }

    fn parse_sha_or_throw(
        &self,
        args: &[impl AsRef<OsStr>],
        step: &str,
    ) -> Result<String, GitError> {
        let result = self.run_or_throw(args, step, None)?;
        GitExecutor::parse_sha(&result.stdout).ok_or_else(|| GitError::Command {
            step: step.to_owned(),
            exit_code: result.exit_code,
            stderr: format!("no SHA parsed from: {}", result.stdout_text()),
        })
    }
}

/// Logs a debounce or retry schedule the alarm refused. The JVM server left the cadence marked armed after such a
/// refusal, which could suppress every later debounced ship; here it stays disarmed, so the next commit arms it again.
fn warn_if_unscheduled(unscheduled: Option<BoxError>) {
    if let Some(failure) = unscheduled {
        tracing::warn!(
            error = %compat::error_chain(&*failure),
            "could not schedule the next bundle ship; the next commit schedules it again"
        );
    }
}

fn command_failure(step: &str, result: GitResult) -> GitError {
    GitError::Command {
        step: step.to_owned(),
        exit_code: result.exit_code,
        stderr: result.stderr,
    }
}

/// A scratch file deleted when the guard drops, so every way out of the operation, an error or an unwind included,
/// removes it. A failed delete is ignored: the operation's own outcome stands.
struct ScratchFile(PathBuf);

impl Drop for ScratchFile {
    fn drop(&mut self) {
        let _ = delete_if_exists(&self.0);
    }
}

/// Settles a ship when dropped, so the reservation is released on every way out of `ship_best_effort`.
struct ShipSettlement<'a, C: ObjectStoreClient + ?Sized + 'static> {
    dr: &'a Arc<GitBundleDr<C>>,
    failed: bool,
}

impl<C: ObjectStoreClient + ?Sized + 'static> Drop for ShipSettlement<'_, C> {
    fn drop(&mut self) {
        // A drop must not panic, least of all while a panic unwinds, so a panicking alarm or log subscriber is
        // contained here; the reservation is released before either runs.
        let _ = catch_unwind(AssertUnwindSafe(|| self.dr.settle_ship(self.failed)));
    }
}

type BoxError = Box<dyn Error + Send + Sync>;

/// Runs one close step under `catch_unwind`, keeping its failure in the order it happened.
fn guarded_step(failures: &mut Vec<BoxError>, step: impl FnOnce() -> Result<(), BoxError>) {
    failures.extend(failure_of(catch_unwind(AssertUnwindSafe(step))));
}

/// The failure of a step run under `catch_unwind`: its `Err`, or a panic carried in the panic's own words.
fn failure_of<E: Into<BoxError>>(outcome: thread::Result<Result<(), E>>) -> Option<BoxError> {
    match outcome {
        Ok(Ok(())) => None,
        Ok(Err(failure)) => Some(failure.into()),
        Err(payload) => Some(Box::new(CaughtPanic::of(&*payload))),
    }
}

/// A caught panic, carried as an error in the panic's own words: the bundle fetch's boot refusal cause, a failed
/// ship's logged cause, or a ship worker's end.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct CaughtPanic(String);

impl CaughtPanic {
    fn of(payload: &(dyn Any + Send)) -> Self {
        let text = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("panic with a non-text payload");
        Self(text.to_owned())
    }
}

// The cadence and the ship worker's state guard plain flags and counters, which a panicking holder leaves whole.
fn lock_unpoisoned<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Deletes the entry at `path` as the JVM server's delete-if-exists did: a directory only when it is empty, any other
/// entry (a symbolic link included, never followed) by itself, and nothing when it is already gone.
fn delete_if_exists(path: &Path) -> io::Result<()> {
    delete_entry(path, |dir| fs::remove_dir(dir))
}

/// Deletes whatever entry sits at `path` as the JVM server's recursive delete did: a directory with its contents, any
/// other entry (a symbolic link included, never followed) by itself, and nothing when it is already gone.
fn delete_recursively(path: &Path) -> io::Result<()> {
    delete_entry(path, |dir| fs::remove_dir_all(dir))
}

fn delete_entry(path: &Path, remove_dir: fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let outcome = match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => remove_dir(path),
        Ok(_) => fs::remove_file(path),
        Err(failure) => Err(failure),
    };
    match outcome {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => Ok(()),
        outcome => outcome,
    }
}

/// Moves `source` to `target` the way the JVM server's non-replacing move did: refused when any entry, even a dangling
/// link, already sits at the target, where `std::fs::rename` would replace it.
fn move_without_replacing(source: &Path, target: &Path) -> io::Result<()> {
    if target.symlink_metadata().is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", path_text(target)),
        ));
    }
    fs::rename(source, target)
}

/// The epoch-millis of a name minted by the rename-aside, `<prefix><digits>-<36 of [0-9a-fA-F-]>` and nothing else, or
/// `None` for any other name. An over-long number is skipped, never reaped.
fn minted_husk_epoch(path: &Path) -> Option<i64> {
    let tail = path
        .file_name()?
        .to_str()?
        .strip_prefix(PRE_RESTORE_HUSK_PREFIX)?;
    let digits_end = tail.find(|c: char| !c.is_ascii_digit())?;
    let (digits, rest) = tail.split_at(digits_end);
    let uuid = rest.strip_prefix('-')?;
    let shaped = !digits.is_empty()
        && uuid.len() == 36
        && uuid
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    if !shaped {
        return None;
    }
    compat::to_long_or_null(digits)
}

/// The number on the first `count-objects -v` line that is exactly `<label><ASCII digits>`, or `None` when no line is,
/// or the number overflows. Git prints this block in ASCII with LF endings.
fn object_count(text: &str, label: &str) -> Option<i64> {
    let digits = compat::lines(text).find_map(|line| {
        line.strip_prefix(label)
            .filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
    })?;
    compat::to_long_or_null(digits)
}

/// The whitespace of a JVM regex `\s`: space, tab, newline, vertical tab, form feed and carriage return.
fn is_regex_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r')
}

// `OffsetDateTime` spans the years -9999 to 9999, so its epoch milliseconds always fit in i64; the division floors, as
// the JVM server's epoch milliseconds do for an instant before 1970.
fn epoch_millis(now: OffsetDateTime) -> i64 {
    now.unix_timestamp_nanos().div_euclid(1_000_000) as i64
}

// Paths in messages read as the JVM server decoded them.
fn path_text(path: &Path) -> String {
    compat::decode_to_string(path.as_os_str().as_encoded_bytes())
}

const TMP_BUNDLE_FILENAME: &str = "history.bundle";
/// Git's lock file for `bundle create <tmp>/history.bundle`.
const TMP_BUNDLE_LOCK_FILENAME: &str = "history.bundle.lock";
const DEFAULT_BRANCH_REF: &str = "refs/heads/main";
const CADENCE_THREAD_NAME: &str = "plainbase-bundle-dr-cadence";
const SHIP_THREAD_NAME: &str = "plainbase-bundle-dr-ship";

// Fallback defaults that stand as named constants until a real-environment measurement tunes them.
pub const SHIP_COMMIT_THRESHOLD: i32 = 20;
pub const SHIP_MAX_LATENCY_MILLIS: i64 = 300_000;
pub const SHIP_FAILURE_ESCALATION_THRESHOLD: i32 = 5;
const RECONCILE_MESSAGE: &str = "reconcile: bucket state at boot";

/// The per-invocation git timeout for the size-dependent bundle operations (`bundle create --all`, the restore
/// `fetch`): 600 s, aligned with the 10-minute bundle transfer bound, so a full-history bundle that transfers fine
/// over the network is not then failed by the default 30 s timeout.
const BUNDLE_GIT_TIMEOUT_SECONDS: i64 = 600;

/// Each grace close gives the ship worker before the final flush: after the first it stops the running ship, after the
/// second it waits for actual termination.
const SHIP_SHUTDOWN_GRACE_SECONDS: i64 = 30;
const SHIP_SHUTDOWN_GRACE: Duration = Duration::from_secs(SHIP_SHUTDOWN_GRACE_SECONDS as u64);

/// The close forecast: the two drain graces plus the final flush's own ship, a size-dependent `bundle create` and
/// bucket upload, each with its transfer forecast. Diagnostic input for the graceful-shutdown budget; close still waits
/// for actual termination when a worker outlives it.
pub const CLOSE_BOUND_MILLIS: i64 = 2 * SHIP_SHUTDOWN_GRACE_SECONDS * 1_000
    + BUNDLE_GIT_TIMEOUT_SECONDS * 1_000
    + BUNDLE_TRANSFER_TIMEOUT_MILLIS as i64;

/// The single owner of the rename-aside husk name prefix, shared by the mint and the reap so they cannot drift.
pub const PRE_RESTORE_HUSK_PREFIX: &str = ".git.pre-restore-";

/// How many `.git.pre-restore-*` husks the reap keeps, newest by embedded epoch-millis.
pub const HUSK_KEEP_COUNT: usize = 3;

// The two `git count-objects -v` lines: `count: <loose>` and `in-pack: <packed>`.
const OBJECT_COUNT_LABEL: &str = "count: ";
const OBJECT_IN_PACK_LABEL: &str = "in-pack: ";

// Git's stable dubious-ownership refusal signature under the executor's pinned `LC_ALL=C`: the exact failure the pinned
// config cannot suppress without a blanket `safe.directory=*`, a security regression that would suppress the ownership
// check globally, not just for this mirror.
const DUBIOUS_OWNERSHIP_STDERR: &str = "detected dubious ownership";

// The two DEFINITIVE "no real repo here yet" signatures for `git rev-parse --verify HEAD^{commit}` (verified on Git
// 2.54.0, stable under the pinned `LC_ALL=C`): a genuinely absent or non-repo `.git` ("fatal: not a git repository
// ..."), or an unborn HEAD or freshly initialized empty repo (`--verify` on an unresolvable rev fails "fatal: Needed a
// single revision"). Anything else is NOT definitive and must classify as unreadable instead (fail closed).
const DEFINITIVELY_INCOMPLETE_STDERR: [&str; 2] =
    ["not a git repository", "Needed a single revision"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_executor::tests::{FakeGit, LogCapture, install_test_script, process_gone};
    use rustix::io::Errno;
    use rustix::process::{
        Pid, Signal, WaitOptions, kill_process, kill_process_group, test_kill_process_group,
        waitpid,
    };
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    fn ok_result() -> GitResult {
        GitResult {
            exit_code: 0,
            stdout: b"deadbeef".to_vec(),
            stderr: String::new(),
        }
    }

    fn fail_result(exit_code: i32, stderr: &str) -> GitResult {
        GitResult {
            exit_code,
            stdout: Vec::new(),
            stderr: stderr.to_owned(),
        }
    }

    #[test]
    fn classify_an_ok_result_is_complete_regardless_of_git_presence() {
        assert_eq!(GitState::classify(&ok_result(), true), GitState::Complete);
    }

    #[test]
    fn classify_git_absent_entirely_is_definitively_incomplete_even_if_stderr_looks_unreadable() {
        let result = fail_result(128, "fatal: detected dubious ownership in repository");
        assert_eq!(
            GitState::classify(&result, false),
            GitState::DefinitivelyIncomplete
        );
    }

    #[test]
    fn classify_exit_128_dubious_ownership_stderr_is_unreadable_never_definitively_incomplete() {
        let result = fail_result(
            128,
            "fatal: detected dubious ownership in repository at '/data/mirror'",
        );
        assert_eq!(GitState::classify(&result, true), GitState::Unreadable);
    }

    #[test]
    fn classify_exit_128_not_a_git_repository_a_non_repo_dir_is_definitively_incomplete() {
        let result = fail_result(
            128,
            "fatal: not a git repository (or any of the parent directories): .git",
        );
        assert_eq!(
            GitState::classify(&result, true),
            GitState::DefinitivelyIncomplete
        );
    }

    #[test]
    fn classify_exit_128_needed_a_single_revision_unborn_head_is_definitively_incomplete() {
        let result = fail_result(128, "fatal: Needed a single revision");
        assert_eq!(
            GitState::classify(&result, true),
            GitState::DefinitivelyIncomplete
        );
    }

    #[test]
    fn classify_permission_denied_a_non_definitive_failure_is_unreadable_fail_closed() {
        let result = fail_result(
            128,
            "fatal: cannot open '.git/HEAD' for reading: Permission denied",
        );
        assert_eq!(GitState::classify(&result, true), GitState::Unreadable);
    }

    #[test]
    fn classify_a_timeout_exit_1_no_definitive_stderr_signature_is_unreadable_fail_closed() {
        let result = fail_result(-1, "git timed out while completing the invocation");
        assert_eq!(GitState::classify(&result, true), GitState::Unreadable);
    }

    /// A subscriber a job can recognize as the one installed where its worker was built.
    struct Marker;

    impl tracing::Subscriber for Marker {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            false
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {}
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    // Not in the Kotlin suite: the production ship worker runs jobs in submission order on its named thread, under
    // the tracing dispatcher of the caller that built it.
    #[test]
    fn ship_thread_runs_jobs_in_order_on_its_named_thread_under_the_builders_dispatcher() {
        let ship_thread = tracing::subscriber::with_default(Marker, ShipThread::new);
        let (seen, observed) = mpsc::channel();
        for job in 0..3 {
            let seen = seen.clone();
            ship_thread
                .submit(Box::new(move || {
                    let name = thread::current().name().map(str::to_owned);
                    let dispatcher =
                        tracing::dispatcher::get_default(|dispatch| dispatch.is::<Marker>());
                    seen.send((job, name, dispatcher)).unwrap();
                }))
                .unwrap();
        }
        ship_thread.shutdown();
        ship_thread.join().unwrap();

        let name = Some(SHIP_THREAD_NAME.to_owned());
        assert_eq!(
            observed.try_iter().collect::<Vec<_>>(),
            [
                (0, name.clone(), true),
                (1, name.clone(), true),
                (2, name, true)
            ]
        );
    }

    // Not in the Kotlin suite: once shut down the worker refuses jobs, and it reports termination only after its
    // running job ends. A worker that never started is terminated as soon as it is shut down.
    #[test]
    fn ship_thread_refuses_jobs_after_shutdown_and_terminates_only_when_its_running_job_ends() {
        let ship_thread = ShipThread::new();
        assert!(!ship_thread.await_termination(Duration::ZERO));
        let (started, job_started) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        ship_thread
            .submit(Box::new(move || {
                started.send(()).unwrap();
                released.recv().unwrap();
            }))
            .unwrap();
        job_started.recv_timeout(Duration::from_secs(10)).unwrap();
        ship_thread.shutdown();

        assert_eq!(
            ship_thread.submit(Box::new(|| {})),
            Err(ShipRejected::new("the bundle ship thread is shut down"))
        );
        assert!(!ship_thread.await_termination(Duration::from_millis(50)));
        release.send(()).unwrap();
        assert!(ship_thread.await_termination(Duration::from_secs(10)));
        ship_thread.join().unwrap();

        let never_started = ShipThread::new();
        never_started.shutdown();
        assert!(never_started.await_termination(Duration::ZERO));
        never_started.join().unwrap();
    }

    // Not in the Kotlin suite: a job that panics ends the worker, and joining it returns the panic's text.
    #[test]
    fn ship_thread_join_returns_a_panicking_jobs_text() {
        let ship_thread = ShipThread::new();
        ship_thread
            .submit(Box::new(|| panic!("ship job panicked")))
            .unwrap();
        ship_thread.shutdown();

        let failure = ship_thread.join().unwrap_err();

        assert_eq!(failure.to_string(), "ship job panicked");
        assert!(ship_thread.await_termination(Duration::ZERO));
    }

    fn published_pid(home: &Path, name: &str) -> Pid {
        let path = home.join(name);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            // Publication can be observed between creating the file and writing its complete line.
            let pid = fs::read_to_string(&path)
                .ok()
                .and_then(|text| text.strip_suffix('\n')?.parse().ok())
                .and_then(Pid::from_raw);
            if let Some(pid) = pid {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "the fake git did not publish {name}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Releases the held plain run and kills only this fixture's groups when a case ends early, so a failing case never
    /// strands the runner or touches another test's processes.
    struct FixtureCleanup<'a> {
        home: &'a Path,
        armed: bool,
    }

    impl Drop for FixtureCleanup<'_> {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            let _ = fs::write(self.home.join("release-plain"), b"release\n");
            for name in ["parent.pid", "plain.pid"] {
                let group = fs::read_to_string(self.home.join(name))
                    .ok()
                    .and_then(|text| text.strip_suffix('\n')?.parse().ok())
                    .and_then(Pid::from_raw);
                if let Some(group) = group {
                    let _ = kill_process_group(group, Signal::KILL);
                }
            }
        }
    }

    // The JVM suite interrupted the calling thread; here the bundle ship's stop is requested, the only way anything in
    // the Rust server cuts a git short. Nothing in the Rust server interrupts threads, so the interrupt flag's
    // restoration has no counterpart. A concurrent plain run on the same executor must not see the stop.
    #[test]
    fn interrupting_the_caller_kills_the_entire_git_process_tree_and_restores_its_interrupt_flag() {
        let fixture = FakeGit::new(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/git_bundle_dr/stoppable-git.sh"
        )));
        let mut cleanup = FixtureCleanup {
            home: &fixture.home,
            armed: true,
        };
        let exec = fixture.options(
            30,
            GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
            GitExecutor::DEFAULT_MAX_STDERR_BYTES,
        );
        let stop = Arc::new(ShipStop::new());
        let (stopped_sent, stopped_result) = mpsc::channel();
        let stopped = thread::spawn({
            let (exec, stop) = (exec.clone(), Arc::clone(&stop));
            move || {
                let _ = stopped_sent.send(exec.run_stoppable(&["gc"], None, &stop));
            }
        });
        let (plain_sent, plain_result) = mpsc::channel();
        let plain = thread::spawn(move || {
            let _ = plain_sent.send(exec.run(&["status"], &[], None, None));
        });
        let parent = published_pid(&fixture.home, "parent.pid");
        let child = published_pid(&fixture.home, "child.pid");
        let plain_pid = published_pid(&fixture.home, "plain.pid");

        stop.request();

        let result = stopped_result
            .recv_timeout(Duration::from_secs(10))
            .expect("the stopped run did not return within ten seconds");
        stopped.join().unwrap();
        assert_eq!(result.exit_code, -1, "{result:?}");
        assert_eq!(
            result.stderr,
            "git gc interrupted while completing the invocation"
        );
        assert!(process_gone(parent), "the stopped git survived");
        assert!(process_gone(child), "the stopped git's child survived");
        assert_eq!(test_kill_process_group(parent), Err(Errno::SRCH));

        assert!(
            matches!(plain_result.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "the plain run returned while it was still held"
        );
        assert!(!process_gone(plain_pid), "the stop reached the plain run");
        fs::write(fixture.home.join("release-plain"), b"release\n").unwrap();
        let plain_outcome = plain_result
            .recv_timeout(Duration::from_secs(10))
            .expect("the released plain run did not return within ten seconds");
        plain.join().unwrap();
        cleanup.armed = false;
        assert_eq!(
            plain_outcome,
            GitResult {
                exit_code: 0,
                stdout: b"plain-done\n".to_vec(),
                stderr: String::new(),
            }
        );
    }

    const ESCAPED_PIPE_OWNER: &str = "PLAINBASE_TEST_ESCAPED_PIPE_OWNER";

    /// In a copy of this test binary the fake git re-executes: starts the pipe holder in a process group of its own,
    /// which the invocation's group kill cannot reach, so the invocation stays pending after its own group is gone.
    fn started_escaped_pipe_owner() -> bool {
        let (Some(_), Some(script)) = (
            std::env::var_os(ESCAPED_PIPE_OWNER),
            std::env::var_os("ESCAPED_PIPE_SCRIPT"),
        ) else {
            return false;
        };
        let holder = Command::new("/bin/sh")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .process_group(0)
            .spawn()
            .unwrap();
        drop(holder);
        true
    }

    /// Releases and kills this fixture's group and pipe holder when a case ends early.
    struct EscapedPipeCleanup<'a> {
        home: &'a Path,
        armed: bool,
    }

    impl Drop for EscapedPipeCleanup<'_> {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            let _ = fs::write(self.home.join("start"), b"start\n");
            let _ = fs::write(self.home.join("release-escaped"), b"release\n");
            let pid = |name: &str| {
                fs::read_to_string(self.home.join(name))
                    .ok()
                    .and_then(|text| text.strip_suffix('\n')?.parse().ok())
                    .and_then(Pid::from_raw)
            };
            if let Some(group) = pid("group.pid") {
                let _ = kill_process_group(group, Signal::KILL);
            }
            if let Some(escaped) = pid("escaped.pid") {
                let _ = kill_process(escaped, Signal::KILL);
            }
        }
    }

    /// When a case requests the ship's stop.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum StopAt {
        /// Only once the first cause has killed the group.
        AfterTheFirstCause,
        /// Before the group is killed, so the stop is the first cause, and again once the group is gone.
        FirstAndAgain,
    }

    /// Runs `run_stoppable` over a fake git whose group is killed (by an overflow of the stream `mode` names, by the
    /// deadline for `wait`, or by the stop) while a pipe holder outside that group keeps the invocation pending, and
    /// requests the ship's stop as `stop_at` says. Returns the result and the calling thread's log messages with their
    /// levels.
    fn stopped_while_a_pipe_holder_keeps_it_pending(
        test: &str,
        mode: &str,
        timeout: i64,
        stop_at: StopAt,
    ) -> (GitResult, Vec<(tracing::Level, String)>) {
        let fixture = FakeGit::new(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/git_bundle_dr/first-cause-before-stop.sh"
        )));
        let home = fixture.home.clone();
        install_test_script(
            &home.join("escaped-pipe.sh"),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/executor/escaped-pipe.sh"
            )),
            None,
        );
        let executable = std::env::current_exe().unwrap();
        fs::write(
            home.join("test-executable"),
            executable.as_os_str().as_encoded_bytes(),
        )
        .unwrap();
        fs::write(
            home.join("test-name"),
            format!("git_bundle_dr::tests::{test}"),
        )
        .unwrap();
        fs::write(home.join("mode"), mode).unwrap();
        let mut cleanup = EscapedPipeCleanup {
            home: &home,
            armed: true,
        };
        let exec = fixture.options(timeout, 64 * 1024, 64 * 1024);
        let operation = if mode == "wait" { "status" } else { "log" };
        let stop = Arc::new(ShipStop::new());
        let logs = LogCapture::default();
        let (sent, outcome) = mpsc::channel();
        let caller = thread::spawn({
            let (stop, logs) = (Arc::clone(&stop), logs.clone());
            move || {
                let result = logs.capture(|| exec.run_stoppable(&[operation], None, &stop));
                let _ = sent.send(result);
            }
        });
        let escaped = published_pid(&home, "escaped.pid");
        let group = published_pid(&home, "group.pid");
        fs::write(home.join("start"), b"start\n").unwrap();
        if stop_at == StopAt::FirstAndAgain {
            stop.request();
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while !process_gone(group) {
            assert!(
                Instant::now() < deadline,
                "the fake git's group was not killed"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            matches!(outcome.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "the invocation returned while its pipe holder was alive"
        );
        assert!(!process_gone(escaped));

        stop.request();
        if stop_at == StopAt::FirstAndAgain {
            thread::sleep(Duration::from_millis(100));
            assert!(
                matches!(outcome.try_recv(), Err(mpsc::TryRecvError::Empty)),
                "the invocation returned after a repeated stop while its pipe holder was alive"
            );
        }
        fs::write(home.join("release-escaped"), b"release\n").unwrap();
        let result = outcome
            .recv_timeout(Duration::from_secs(10))
            .expect("the released invocation did not return within ten seconds");
        caller.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !process_gone(escaped) {
            // A Linux subreaper adopts the escaped holder; macOS leaves it to init.
            let _ = waitpid(Some(escaped), WaitOptions::NOHANG);
            assert!(Instant::now() < deadline, "the pipe holder was not reaped");
            thread::sleep(Duration::from_millis(10));
        }
        cleanup.armed = false;
        let messages = lock_unpoisoned(&logs.0)
            .iter()
            .filter_map(|fields| Some((fields.1, fields.0.get("message")?.clone())))
            .collect();
        (result, messages)
    }

    fn overflow_wins_before_a_later_stop(test: &str, stream: &str) {
        let (result, _) = stopped_while_a_pipe_holder_keeps_it_pending(
            test,
            stream,
            30,
            StopAt::AfterTheFirstCause,
        );
        assert_eq!(result.exit_code, -1, "{result:?}");
        assert!(
            result.stderr.contains("exceeded the in-memory read cap"),
            "{result:?}"
        );
        assert!(!result.stderr.contains("interrupted"), "{result:?}");
    }

    // The JVM suite held its overflowing helper thread and then interrupted the caller; here a pipe holder outside the
    // group keeps the invocation pending after the overflow, and the bundle ship's stop arrives then. Nothing in the
    // Rust server interrupts threads, so the interrupt flag's restoration has no counterpart.
    #[test]
    fn stdout_overflow_wins_before_a_later_interruption() {
        if started_escaped_pipe_owner() {
            return;
        }
        overflow_wins_before_a_later_stop(
            "stdout_overflow_wins_before_a_later_interruption",
            "stdout",
        );
    }

    // As the stdout case, with the overflow on stderr while the holder keeps stdout open.
    #[test]
    fn stderr_overflow_wins_before_a_later_interruption() {
        if started_escaped_pipe_owner() {
            return;
        }
        overflow_wins_before_a_later_stop(
            "stderr_overflow_wins_before_a_later_interruption",
            "stderr",
        );
    }

    // The JVM suite held a completed helper after the deadline and then interrupted the caller; here the pipe holder
    // keeps the timed-out invocation pending and the bundle ship's stop arrives then. The deadline is ten seconds where
    // the JVM test used one, so the re-executed holder starts before the deadline kills its group even on a loaded run.
    // Helper-thread counts have no counterpart: the executor drains its pipes on the calling thread.
    #[test]
    fn timeout_wins_before_a_later_interruption() {
        if started_escaped_pipe_owner() {
            return;
        }
        let (result, messages) = stopped_while_a_pipe_holder_keeps_it_pending(
            "timeout_wins_before_a_later_interruption",
            "wait",
            10,
            StopAt::AfterTheFirstCause,
        );
        assert_eq!(result.exit_code, -1, "{result:?}");
        assert_eq!(
            result.stderr,
            "git status timed out while completing the invocation"
        );
        let pending: Vec<_> = messages
            .iter()
            .filter(|(_, message)| message.contains("git status completion pending"))
            .collect();
        assert_eq!(pending.len(), 1, "{messages:?}");
        assert_eq!(pending[0].0, tracing::Level::WARN, "{pending:?}");
        assert!(pending[0].1.ends_with("cause=TIMEOUT"), "{pending:?}");
    }

    // The JVM suite held a descendant's confirmation through its completion observer and interrupted the caller twice;
    // here the stop is requested before the group is killed, the pipe holder keeps the invocation pending, and a second
    // request changes nothing: the invocation keeps waiting for the holder and its one cause is the interruption.
    // Nothing in the Rust server interrupts threads, so the interrupt flag's restoration has no counterpart.
    #[test]
    fn repeated_interruption_keeps_one_sticky_cause_while_confirmation_continues() {
        if started_escaped_pipe_owner() {
            return;
        }
        let (result, messages) = stopped_while_a_pipe_holder_keeps_it_pending(
            "repeated_interruption_keeps_one_sticky_cause_while_confirmation_continues",
            "wait",
            30,
            StopAt::FirstAndAgain,
        );
        assert_eq!(result.exit_code, -1, "{result:?}");
        assert_eq!(
            result.stderr,
            "git status interrupted while completing the invocation"
        );
        let pending: Vec<_> = messages
            .iter()
            .filter(|(_, message)| message.contains("git status completion pending"))
            .collect();
        assert_eq!(pending.len(), 1, "{messages:?}");
        assert_eq!(pending[0].0, tracing::Level::WARN, "{pending:?}");
        assert!(pending[0].1.ends_with("cause=INTERRUPTION"), "{pending:?}");
    }

    #[test]
    fn the_close_forecast_is_two_graces_plus_the_bundle_create_and_upload_bounds() {
        assert_eq!(CLOSE_BOUND_MILLIS, 2 * 30_000 + 600_000 + 600_000);
    }
}
