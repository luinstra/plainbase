//! Ports of `server/src/test/kotlin/com/plainbase/frameworks/git/Stage0cW3DrShutdownTest.kt`: the bundle DR's close
//! inside the resource owner's teardown, over a real git, the real S3 client and a loopback bucket endpoint, with no
//! server run around it.
//!
//! The held worker shortens the real termination waits that must expire, while recording the bounds requested by the
//! DR and observing the warning that ends each grace. Nothing in the Rust server interrupts threads: where the JVM
//! test interrupted a worker or the closing thread, the port either requests the ship's stop through close's own grace,
//! as production does, or has no counterpart.
//!
//! Rust-only cases: a scheduled upload whose body the endpoint stops reading, and one whose response headers it
//! withholds, are each cancelled by the stop after the grace and the final flush still uploads; close's failure keeps
//! the alarm's failure as its primary and a panicking ship thread as its one secondary; and a final flush that fails or
//! panics only warns.

#[path = "../../plainbase-objectstore/tests/support/fake_object_store.rs"]
pub mod fake_object_store;
#[path = "support/git_dr.rs"]
pub mod git_dr;
#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;
#[path = "../../plainbase-objectstore/tests/support/hybrid_fixture.rs"]
pub mod hybrid_fixture;
#[path = "support/log_capture.rs"]
pub mod log_capture;
#[path = "../../plainbase-git/tests/support/provider.rs"]
pub mod provider;

use std::ffi::OsStr;
use std::fs;
use std::future::poll_fn;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_domain::compat;
use plainbase_domain::root::{BindingEpoch, RowsAtStart};
use plainbase_domain::service::{Alarm, AlarmAction};
use plainbase_fs::{DataDirLock, IgnoreRules, Marker};
use plainbase_git::{
    GitBundleDr, GitBundleDrPorts, GitCliHistoryProvider, GitExecutor, GitRepoLocks,
    SHIP_MAX_LATENCY_MILLIS, ShipDispatcher, ShipJob, ShipRejected, ShipThread,
};
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_lifecycle::{CleanupReport, Closer, Phase, ServerResources};
use plainbase_objectstore::{
    ClientError, FetchedObject, Listing, ObjectContentStoreFactory, ObjectFuture, ObjectStat,
    ObjectStoreClient, PutCondition, PutOutcome, S3ObjectClient,
};
use tracing::Level;

use fake_object_store::FakeObjectStore;
use git_dr::{bundle_dr_for, bundle_dr_ports, path, provider_for, raw_git_command, temp_dir};
use git_oracle::GitOracle;
use git_repo::{DataDirHarness, FIXED_EPOCH_SECONDS, fixed_clock, test_identity};
use hybrid_fixture::HybridFixture;
use log_capture::LogCapture;
use provider::ProviderOver;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

const ALARM_TEST_GRACE_MILLIS: i64 = 100;
const PARENT_WATCHDOG: Duration = Duration::from_secs(180);
const INTERRUPT_WATCHDOG: Duration = Duration::from_secs(45);
const DR_GRACE: Duration = Duration::from_secs(30);
const SHORT_GRACE: Duration = Duration::from_millis(250);
const HISTORY_BUNDLE_KEY: &str = ".plainbase/history.bundle";
const HISTORY_BUNDLE_SUFFIX: &str = "/.plainbase/history.bundle";

const FIRST_GRACE_WARNING: &str =
    "a bundle ship worker did not finish within 30s of shutdown; interrupting it";
const SECOND_GRACE_WARNING: &str = "a bundle ship worker is still running after interrupt; waiting for actual termination before the final flush";
const CANCELLED_SHIP_WARNING: &str =
    "bundle ship failed (object operation cancelled); the next commit or cadence tick retries";
/// Longer than the grace, so a stalled upload is still pending when close stops it rather than failing on its own.
const STALLED_SOCKET_GAP_MILLIS: u64 = 120_000;
/// How soon after the stop a cancelled upload must have ended its ship.
const CANCEL_LATENCY: Duration = Duration::from_secs(10);
/// Larger than both loopback socket buffers together on macOS and Linux, so the endpoint's stall blocks the body write.
const STALLED_BODY_BYTES: usize = 32 * 1024 * 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Cleanup runs after a failed assertion too, so a poisoned fixture lock must not hide the first failure.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A one-shot latch that threads wait on and futures await, so a held upload stays a pending future the stop can drop.
#[derive(Default)]
struct Gate {
    state: Mutex<GateState>,
    changed: Condvar,
}

#[derive(Default)]
struct GateState {
    opened_at: Option<Instant>,
    wakers: Vec<Waker>,
}

impl Gate {
    fn open(&self) {
        let mut state = lock(&self.state);
        state.opened_at.get_or_insert_with(Instant::now);
        state.wakers.drain(..).for_each(Waker::wake);
        self.changed.notify_all();
    }

    fn opened_at(&self) -> Option<Instant> {
        lock(&self.state).opened_at
    }

    fn is_open(&self) -> bool {
        self.opened_at().is_some()
    }

    fn wait(&self, bound: Duration) -> bool {
        let state = lock(&self.state);
        let (state, _) = self
            .changed
            .wait_timeout_while(state, bound, |state| state.opened_at.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        state.opened_at.is_some()
    }

    fn wait_forever(&self) {
        let state = lock(&self.state);
        drop(
            self.changed
                .wait_while(state, |state| state.opened_at.is_none())
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    async fn opened(&self) {
        poll_fn(|context| {
            let mut state = lock(&self.state);
            if state.opened_at.is_some() {
                Poll::Ready(())
            } else {
                state.wakers.push(context.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }
}

/// The JVM suite's parent deadline: every wait in a case is bounded by what is left of it.
struct Deadline(Instant);

impl Deadline {
    fn after(watchdog: Duration) -> Self {
        Self(Instant::now() + watchdog)
    }

    fn remaining(&self) -> Duration {
        self.0.saturating_duration_since(Instant::now())
    }

    fn bounded(&self, bound: Duration) -> Duration {
        bound.min(self.remaining())
    }

    fn await_gate(&self, gate: &Gate, description: &str, bound: Duration) {
        assert!(
            gate.wait(self.bounded(bound)),
            "{description} was not observed"
        );
    }

    fn await_condition(
        &self,
        description: &str,
        bound: Duration,
        mut condition: impl FnMut() -> bool,
    ) {
        let until = Instant::now() + self.bounded(bound);
        while !condition() {
            assert!(Instant::now() < until, "{description} was not observed");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PutReceipt {
    path: String,
    bytes: Vec<u8>,
}

/// How the endpoint holds the first bundle upload instead of answering it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stall {
    /// Reads the request head and never reads the body.
    Body,
    /// Reads the whole body and never answers.
    Headers,
}

struct StalledPut {
    stream: TcpStream,
    declared: usize,
    read: usize,
}

/// The loopback bucket: it stores every `history.bundle` PUT as a receipt, answers 200 with an ETag, and 404s anything
/// else. With a stall it holds the first bundle PUT open instead.
struct BundleEndpoint {
    url: String,
    puts: Arc<Mutex<Vec<PutReceipt>>>,
    failure: Arc<Mutex<Option<String>>>,
    stalled: Arc<Mutex<Vec<StalledPut>>>,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl BundleEndpoint {
    fn start(stall: Option<Stall>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        listener.set_nonblocking(true).unwrap();
        let puts = Arc::<Mutex<Vec<PutReceipt>>>::default();
        let failure = Arc::<Mutex<Option<String>>>::default();
        let stalled = Arc::<Mutex<Vec<StalledPut>>>::default();
        let stop = Arc::new(AtomicBool::new(false));
        let accept = thread::spawn({
            let (puts, failure, stalled, stop) = (
                Arc::clone(&puts),
                Arc::clone(&failure),
                Arc::clone(&stalled),
                Arc::clone(&stop),
            );
            move || {
                let mut stall = stall;
                while !stop.load(Ordering::Relaxed) {
                    let served = match listener.accept() {
                        Ok((stream, _)) => serve(stream, &mut stall, &puts, &stalled),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                            Ok(())
                        }
                        Err(error) => Err(error),
                    };
                    if let Err(error) = served {
                        lock(&failure).get_or_insert_with(|| error.to_string());
                    }
                }
            }
        });
        Self {
            url,
            puts,
            failure,
            stalled,
            stop,
            accept: Some(accept),
        }
    }

    fn puts(&self) -> Vec<PutReceipt> {
        lock(&self.puts).clone()
    }

    fn failure(&self) -> Option<String> {
        lock(&self.failure).clone()
    }

    fn stalled_count(&self) -> usize {
        lock(&self.stalled).len()
    }

    /// For the stalled upload: whether its client closed the connection within `bound`, and the body bytes the endpoint
    /// had read by then.
    fn stalled_close(&self, bound: Duration) -> (bool, usize, usize) {
        let mut stalled = lock(&self.stalled);
        let put = stalled.first_mut().expect("an upload was stalled");
        put.stream.set_read_timeout(Some(bound)).unwrap();
        let mut buffer = vec![0; 64 * 1024];
        let closed = loop {
            match put.stream.read(&mut buffer) {
                Ok(0) => break true,
                Ok(count) => put.read += count,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    break false;
                }
                // A reset is the client's close too.
                Err(_) => break true,
            }
        };
        (closed, put.read, put.declared)
    }

    fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
        lock(&self.stalled).clear();
    }
}

impl Drop for BundleEndpoint {
    fn drop(&mut self) {
        self.close();
    }
}

fn serve(
    mut stream: TcpStream,
    stall: &mut Option<Stall>,
    puts: &Mutex<Vec<PutReceipt>>,
    stalled: &Mutex<Vec<StalledPut>>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte)?;
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let method = request.next().unwrap_or_default();
    let target = request.next().unwrap_or_default();
    let path = target.split('?').next().unwrap_or_default().to_owned();
    let declared = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if method != "PUT" || !path.ends_with(HISTORY_BUNDLE_SUFFIX) {
        return stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    match stall.take() {
        Some(Stall::Body) => {
            lock(stalled).push(StalledPut {
                stream,
                declared,
                read: 0,
            });
            return Ok(());
        }
        Some(Stall::Headers) => {
            let mut body = vec![0; declared];
            stream.read_exact(&mut body)?;
            lock(stalled).push(StalledPut {
                stream,
                declared,
                read: declared,
            });
            return Ok(());
        }
        None => {}
    }
    let mut bytes = vec![0; declared];
    stream.read_exact(&mut bytes)?;
    let count = {
        let mut puts = lock(puts);
        puts.push(PutReceipt { path, bytes });
        puts.len()
    };
    stream.write_all(
        format!("HTTP/1.1 200 OK\r\nETag: \"w3-{count}\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
}

/// The production ship thread, wrapped as the JVM suite wrapped its executor: it records when shutdown begins and what
/// each termination wait returned, signals each job's end, and then keeps the worker alive until the test allows it to
/// end.
struct HeldShipWorker {
    inner: ShipThread,
    shutdown_entered: Gate,
    allow_termination: Arc<Gate>,
    task_completed: Arc<Gate>,
    short_graces: usize,
    /// Each requested bound, when the wait returned, and whether the worker had ended.
    waits: Mutex<Vec<(Duration, Instant, bool)>>,
}

impl HeldShipWorker {
    fn new(short_graces: usize) -> Self {
        Self {
            inner: ShipThread::new(),
            shutdown_entered: Gate::default(),
            allow_termination: Arc::default(),
            task_completed: Arc::default(),
            short_graces,
            waits: Mutex::default(),
        }
    }

    fn terminated(&self) -> bool {
        self.inner.await_termination(Duration::ZERO)
    }

    /// The timed waits that ended with the worker still running.
    fn missed_graces(&self) -> Vec<(Duration, Instant)> {
        lock(&self.waits)
            .iter()
            .filter(|(_, _, ended)| !ended)
            .map(|&(bound, returned, _)| (bound, returned))
            .collect()
    }
}

impl ShipDispatcher for HeldShipWorker {
    fn submit(&self, job: ShipJob) -> Result<(), ShipRejected> {
        let (completed, allow) = (
            Arc::clone(&self.task_completed),
            Arc::clone(&self.allow_termination),
        );
        self.inner.submit(Box::new(move || {
            job();
            completed.open();
            allow.wait_forever();
        }))
    }

    fn shutdown(&self) {
        self.shutdown_entered.open();
        self.inner.shutdown();
    }

    fn await_termination(&self, timeout: Duration) -> bool {
        let wait = if lock(&self.waits).len() < self.short_graces {
            SHORT_GRACE.min(timeout)
        } else {
            timeout
        };
        let ended = self.inner.await_termination(wait);
        lock(&self.waits).push((timeout, Instant::now(), ended));
        ended
    }

    fn join(&self) -> Result<(), BoxError> {
        self.inner.join()
    }
}

struct FirstBundle {
    path: PathBuf,
    existed: bool,
    bytes: Vec<u8>,
}

/// The JVM suite's wrapping client over the real S3 client: it captures the first bundle upload's file at entry and
/// can hold that upload before delegating it, and records whether each bundle upload reached the endpoint.
struct HistoryBundleClient {
    delegate: Arc<S3ObjectClient>,
    hold_first_put: bool,
    release: Gate,
    worker: Arc<HeldShipWorker>,
    first_put: AtomicBool,
    put_count: AtomicUsize,
    first_put_entered: Gate,
    first_bundle: Mutex<Option<FirstBundle>>,
    first_put_dropped: AtomicBool,
    first_delegate_completed: Gate,
    first_delegate_stored: AtomicBool,
    final_put_entered: Gate,
    final_delegate_completed: Gate,
    final_delegate_stored: AtomicBool,
    final_delegate_failure: Mutex<Option<String>>,
    worker_terminated_before_final: AtomicBool,
}

/// Marks the first upload dropped unless it completed: a cancelled upload's future is dropped wherever it waits.
struct DroppedUnlessFinished<'a>(&'a AtomicBool, bool);

impl Drop for DroppedUnlessFinished<'_> {
    fn drop(&mut self) {
        if !self.1 {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

impl HistoryBundleClient {
    fn new(
        delegate: Arc<S3ObjectClient>,
        hold_first_put: bool,
        worker: Arc<HeldShipWorker>,
    ) -> Self {
        Self {
            delegate,
            hold_first_put,
            release: Gate::default(),
            worker,
            first_put: AtomicBool::new(true),
            put_count: AtomicUsize::new(0),
            first_put_entered: Gate::default(),
            first_bundle: Mutex::default(),
            first_put_dropped: AtomicBool::new(false),
            first_delegate_completed: Gate::default(),
            first_delegate_stored: AtomicBool::new(false),
            final_put_entered: Gate::default(),
            final_delegate_completed: Gate::default(),
            final_delegate_stored: AtomicBool::new(false),
            final_delegate_failure: Mutex::default(),
            worker_terminated_before_final: AtomicBool::new(false),
        }
    }

    fn put_count(&self) -> usize {
        self.put_count.load(Ordering::SeqCst)
    }

    fn first_bundle_bytes(&self) -> Vec<u8> {
        lock(&self.first_bundle)
            .as_ref()
            .expect("the first bundle upload was entered")
            .bytes
            .clone()
    }
}

impl ObjectStoreClient for HistoryBundleClient {
    fn head<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
        self.delegate.head(key)
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        max_bytes: Option<i64>,
    ) -> ObjectFuture<'a, Option<FetchedObject>> {
        self.delegate.get(key, max_bytes)
    }

    fn get_to_file<'a>(
        &'a self,
        key: &'a str,
        target: &'a Path,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, bool> {
        self.delegate
            .get_to_file(key, target, request_timeout_millis)
    }

    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
        condition: PutCondition,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        self.delegate
            .put(key, bytes, condition, content_type, request_timeout_millis)
    }

    fn put_from_file<'a>(
        &'a self,
        key: &'a str,
        source: &'a Path,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        let is_bundle = key == HISTORY_BUNDLE_KEY;
        if !is_bundle || !self.first_put.swap(false, Ordering::SeqCst) {
            if is_bundle {
                self.put_count.fetch_add(1, Ordering::SeqCst);
                self.final_put_entered.open();
                self.worker_terminated_before_final
                    .store(self.worker.terminated(), Ordering::SeqCst);
            }
            return Box::pin(async move {
                let outcome = self
                    .delegate
                    .put_from_file(key, source, content_type, request_timeout_millis)
                    .await;
                if is_bundle {
                    match &outcome {
                        Ok(stored) => self
                            .final_delegate_stored
                            .store(matches!(stored, PutOutcome::Stored(_)), Ordering::SeqCst),
                        Err(failure) => {
                            *lock(&self.final_delegate_failure) = Some(failure.to_string())
                        }
                    }
                    self.final_delegate_completed.open();
                }
                outcome
            });
        }
        self.put_count.fetch_add(1, Ordering::SeqCst);
        *lock(&self.first_bundle) = Some(FirstBundle {
            path: source.to_owned(),
            existed: source.exists(),
            bytes: fs::read(source).unwrap_or_default(),
        });
        self.first_put_entered.open();
        Box::pin(async move {
            let mut unfinished = DroppedUnlessFinished(&self.first_put_dropped, false);
            if self.hold_first_put {
                self.release.opened().await;
            }
            let outcome = self
                .delegate
                .put_from_file(key, source, content_type, request_timeout_millis)
                .await;
            unfinished.1 = true;
            self.first_delegate_stored.store(
                matches!(outcome, Ok(PutOutcome::Stored(_))),
                Ordering::SeqCst,
            );
            self.first_delegate_completed.open();
            outcome
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()> {
        self.delegate.delete(key)
    }

    fn list<'a>(
        &'a self,
        prefix: &'a str,
        continuation_token: Option<&'a str>,
        max_keys: Option<i32>,
    ) -> ObjectFuture<'a, Listing> {
        self.delegate.list(prefix, continuation_token, max_keys)
    }

    fn close(&self) {
        self.delegate.close();
    }
}

/// The JVM suite's holding alarm over a real alarm: it records the requested delay, schedules the action on the real
/// alarm at once, and holds the real alarm's worker inside it until the test releases it.
struct HoldingAlarm {
    real: Arc<ExecutorAlarm>,
    release: Arc<Gate>,
    after_calls: AtomicUsize,
    requested_delay_millis: Mutex<Option<i64>>,
    delegated_delay_millis: Mutex<Option<i64>>,
    worker_entered: Arc<Gate>,
    callback_completed: Arc<Gate>,
    callback_invocations: Arc<AtomicUsize>,
    callback_failure: Arc<Mutex<Option<String>>>,
    close_entered: Gate,
    close_completed: Gate,
}

impl HoldingAlarm {
    fn new(real: Arc<ExecutorAlarm>) -> Self {
        Self {
            real,
            release: Arc::default(),
            after_calls: AtomicUsize::new(0),
            requested_delay_millis: Mutex::default(),
            delegated_delay_millis: Mutex::default(),
            worker_entered: Arc::default(),
            callback_completed: Arc::default(),
            callback_invocations: Arc::default(),
            callback_failure: Arc::default(),
            close_entered: Gate::default(),
            close_completed: Gate::default(),
        }
    }
}

impl Alarm for HoldingAlarm {
    fn after(&self, delay_millis: i64, action: AlarmAction) -> Result<(), BoxError> {
        self.after_calls.fetch_add(1, Ordering::SeqCst);
        *lock(&self.requested_delay_millis) = Some(delay_millis);
        *lock(&self.delegated_delay_millis) = Some(0);
        let (entered, release, invocations, failure, completed) = (
            Arc::clone(&self.worker_entered),
            Arc::clone(&self.release),
            Arc::clone(&self.callback_invocations),
            Arc::clone(&self.callback_failure),
            Arc::clone(&self.callback_completed),
        );
        self.real.after(
            0,
            Box::new(move || {
                entered.open();
                release.wait_forever();
                invocations.fetch_add(1, Ordering::SeqCst);
                if catch_unwind(AssertUnwindSafe(action)).is_err() {
                    *lock(&failure) = Some("the cadence callback panicked".to_owned());
                }
                completed.open();
            }),
        )
    }

    fn close(&self) -> Result<(), BoxError> {
        self.close_entered.open();
        let closed = self.real.close();
        self.close_completed.open();
        closed
    }
}

struct GraphOptions {
    watchdog: Duration,
    alarm: Option<Arc<dyn Alarm>>,
    hold_first_put: bool,
    short_ship_graces: usize,
    stall: Option<Stall>,
    /// The S3 client's socket gap and default request bound.
    request_timeout_millis: Option<u64>,
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            watchdog: PARENT_WATCHDOG,
            alarm: None,
            hold_first_put: false,
            short_ship_graces: 0,
            stall: None,
            request_timeout_millis: None,
        }
    }
}

/// The JVM suite's real graph: a resource owner holding the DR, the object transport and the DATA_DIR lock, over an
/// object-mode provider whose store talks to the loopback endpoint through the real S3 client.
struct Graph {
    deadline: Deadline,
    endpoint: BundleEndpoint,
    events: Arc<Mutex<Vec<&'static str>>>,
    capture: LogCapture,
    real_client: Arc<S3ObjectClient>,
    client: Arc<HistoryBundleClient>,
    worker: Arc<HeldShipWorker>,
    mirror_root: PathBuf,
    data_dir: PathBuf,
    provider: GitCliHistoryProvider,
    dr: Arc<GitBundleDr<HistoryBundleClient>>,
    owner: Option<ServerResources>,
    close: Option<(JoinHandle<()>, Receiver<CleanupReport>)>,
    report: Option<CleanupReport>,
    dr_close_completed_at: Arc<Mutex<Option<Instant>>>,
    dr_closed: Arc<AtomicBool>,
    transport_closed: Arc<AtomicBool>,
    lock_closed: Arc<AtomicBool>,
    _subscriber: tracing::subscriber::DefaultGuard,
    _content: tempfile::TempDir,
    _data: tempfile::TempDir,
}

fn object_config(content: &Path, data: &Path, endpoint: &str) -> PlainbaseConfig {
    let env: IndexMap<String, String> = [
        ("CONTENT_DIR", content.to_str().unwrap()),
        ("DATA_DIR", data.to_str().unwrap()),
        ("PLAINBASE_STORAGE_BACKEND", "object"),
        ("PLAINBASE_S3_ENDPOINT", endpoint),
        ("PLAINBASE_S3_BUCKET", "docs"),
        ("PLAINBASE_S3_ACCESS_KEY_ID", "key"),
        ("PLAINBASE_S3_SECRET_ACCESS_KEY", "secret"),
        ("PLAINBASE_INSECURE_HTTP", "1"),
        ("PLAINBASE_GIT_ENABLED", "true"),
        ("PLAINBASE_HOST", "127.0.0.1"),
        ("PLAINBASE_PORT", "0"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    ConfigLoader::from_env(&env, data).unwrap()
}

impl Graph {
    fn new(options: GraphOptions) -> Self {
        let capture = LogCapture::new(Level::WARN, None);
        // The ship thread logs through the dispatcher of the thread that builds it.
        let subscriber = tracing::subscriber::set_default(capture.clone());
        let content = temp_dir("plainbase-w3-content");
        let data = temp_dir("plainbase-w3-data");
        let data_dir = data.path().to_owned();
        let endpoint = BundleEndpoint::start(options.stall);
        let events = Arc::<Mutex<Vec<&'static str>>>::default();
        let mut owner = ServerResources::new();

        let lock_closed = Arc::new(AtomicBool::new(false));
        let data_dir_lock = DataDirLock::try_acquire(&data_dir, Marker::DataDir)
            .unwrap()
            .expect("the fresh DATA_DIR lock is free");
        owner.own(
            Phase::DataDirLock,
            "DATA_DIR lock",
            Closer::new({
                let (events, closed) = (Arc::clone(&events), Arc::clone(&lock_closed));
                move || {
                    lock(&events).push("data-dir-lock-close-enter");
                    let released = data_dir_lock.release();
                    closed.store(true, Ordering::SeqCst);
                    lock(&events).push("data-dir-lock-close-exit");
                    Ok(released?)
                }
            }),
        );

        let worker = Arc::new(HeldShipWorker::new(options.short_ship_graces));
        let config = object_config(content.path(), &data_dir, &endpoint.url);
        let real_client_slot = Arc::<Mutex<Option<Arc<S3ObjectClient>>>>::default();
        let client_slot = Arc::<Mutex<Option<Arc<HistoryBundleClient>>>>::default();
        let store = ObjectContentStoreFactory::build_with_client(
            &config,
            |mut client_config, io| {
                if let Some(millis) = options.request_timeout_millis {
                    client_config.request_timeout_millis = millis;
                }
                let real = Arc::new(S3ObjectClient::new(client_config, io)?);
                *lock(&real_client_slot) = Some(Arc::clone(&real));
                let client = Arc::new(HistoryBundleClient::new(
                    real,
                    options.hold_first_put,
                    Arc::clone(&worker),
                ));
                *lock(&client_slot) = Some(Arc::clone(&client));
                Ok::<_, ClientError>(client)
            },
            |client, io| {
                ObjectContentStoreFactory::build_store(
                    client,
                    io,
                    &config,
                    IgnoreRules::default(),
                    Arc::new(|_| Ok(false)),
                    Arc::new(|| {
                        Ok(RowsAtStart {
                            rows: IndexSet::new(),
                            binding_epoch: BindingEpoch::new(0),
                        })
                    }),
                )
                .map_err(Into::into)
            },
        )
        .unwrap();
        let store = Arc::new(store);
        let real_client = lock(&real_client_slot).take().unwrap();
        let client = lock(&client_slot).take().unwrap();
        let transport_closed = Arc::new(AtomicBool::new(false));
        owner.own(
            Phase::ObjectTransport,
            "object store transport",
            Closer::new({
                let (events, closed, store) = (
                    Arc::clone(&events),
                    Arc::clone(&transport_closed),
                    Arc::clone(&store),
                );
                move || {
                    lock(&events).push("object-transport-close-enter");
                    store.close();
                    closed.store(true, Ordering::SeqCst);
                    lock(&events).push("object-transport-close-exit");
                    Ok(())
                }
            }),
        );

        let mirror_root = data_dir.join("mirror");
        fs::create_dir_all(&mirror_root).unwrap();
        let git_home = data_dir.join("git-home");
        let exec = GitExecutor::new(&mirror_root, &git_home);
        let locks = GitRepoLocks::default();
        let mirror = Arc::clone(store.mirror());
        let repo_path: plainbase_git::RepoPathResolver =
            Arc::new(move |path| Ok(mirror.resolve_repo_relative_path(path)));
        let provider = ProviderOver {
            repo_path: Some(Arc::clone(&repo_path)),
            ..ProviderOver::default()
        }
        .build(exec.clone(), &mirror_root, &git_home)
        .with_repo_write_lock(locks.clone())
        .with_object_mode(true);
        let mut dr = GitBundleDr::new(GitBundleDrPorts {
            exec: exec.clone(),
            object_store: Arc::clone(&store),
            mirror_root: mirror_root.clone(),
            tmp_dir: data_dir.join("tmp"),
            sentinel_path: data_dir.join("restore-pending"),
            identity: test_identity(),
            clock: fixed_clock(FIXED_EPOCH_SECONDS),
            repo_path,
            git_home,
            locks,
        })
        .unwrap()
        .with_ship_dispatcher(Arc::clone(&worker) as Arc<dyn ShipDispatcher>);
        if let Some(alarm) = options.alarm {
            dr = dr.with_alarm(alarm);
        }
        let dr = Arc::new(dr);
        let dr_closed = Arc::new(AtomicBool::new(false));
        let dr_close_completed_at = Arc::<Mutex<Option<Instant>>>::default();
        owner.own(
            Phase::DisasterRecovery,
            "git bundle DR",
            Closer::new({
                let (events, closed, completed_at, dr) = (
                    Arc::clone(&events),
                    Arc::clone(&dr_closed),
                    Arc::clone(&dr_close_completed_at),
                    Arc::clone(&dr),
                );
                move || {
                    lock(&events).push("dr-close-enter");
                    let result = dr.close();
                    if result.is_ok() {
                        *lock(&completed_at) = Some(Instant::now());
                    }
                    closed.store(true, Ordering::SeqCst);
                    lock(&events).push("dr-close-exit");
                    Ok(result?)
                }
            }),
        );

        Self {
            deadline: Deadline::after(options.watchdog),
            endpoint,
            events,
            capture,
            real_client,
            client,
            worker,
            mirror_root,
            data_dir,
            provider,
            dr,
            owner: Some(owner),
            close: None,
            report: None,
            dr_close_completed_at,
            dr_closed,
            transport_closed,
            lock_closed,
            _subscriber: subscriber,
            _content: content,
            _data: data,
        }
    }

    fn commit(&self, name: &str, bytes: &[u8]) -> String {
        self.provider
            .commit(&path(name), bytes, None, None)
            .unwrap();
        GitOracle::open(&self.mirror_root)
            .resolve("HEAD")
            .expect("the commit produced HEAD")
    }

    fn start_owner_close(&mut self) {
        self.try_start_owner_close()
            .expect("the owner close thread starts");
    }

    /// Starts the owner's teardown on its own thread, once; cleanup ignores a thread that cannot start.
    fn try_start_owner_close(&mut self) -> io::Result<()> {
        let Some(owner) = self.owner.take() else {
            return Ok(());
        };
        let capture = self.capture.clone();
        let (sent, report) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("plainbase-stage0c-w3-owner-close".to_owned())
            .spawn(move || {
                let _ = sent.send(tracing::subscriber::with_default(capture, || {
                    owner.shutdown()
                }));
            })?;
        self.close = Some((thread, report));
        Ok(())
    }

    fn close_thread_alive(&self) -> bool {
        self.close
            .as_ref()
            .is_some_and(|(thread, _)| !thread.is_finished())
    }

    fn join_owner(&mut self, description: &str) -> &CleanupReport {
        if self.report.is_none() {
            let (thread, report) = self.close.take().expect("the owner close was started");
            let report = report
                .recv_timeout(self.deadline.remaining())
                .unwrap_or_else(|_| panic!("{description} did not finish"));
            thread.join().unwrap();
            self.report = Some(report);
        }
        self.report.as_ref().unwrap()
    }

    fn events(&self) -> Vec<&'static str> {
        lock(&self.events).clone()
    }

    fn event_index(&self, event: &str) -> usize {
        self.events()
            .iter()
            .position(|recorded| *recorded == event)
            .unwrap_or_else(|| panic!("{event} was not recorded"))
    }

    fn warnings(&self, message: &str) -> usize {
        self.capture
            .events()
            .iter()
            .filter(|event| event.message == message)
            .count()
    }

    /// Whether this process still holds the DATA_DIR lock, probed by trying to take it.
    fn probe(&self) -> &'static str {
        match DataDirLock::try_acquire(&self.data_dir, Marker::DataDir).unwrap() {
            Some(probe) => {
                probe.release().unwrap();
                "AVAILABLE"
            }
            None => "HELD",
        }
    }

    /// The receipt is a bundle git verifies, whose heads include `head`.
    fn verify_bundle_receipt(&self, receipt: &PutReceipt, head: &str, name: &str) {
        let target = self.data_dir.join(name);
        fs::write(&target, &receipt.bytes).unwrap();
        raw_git(&self.mirror_root, &["bundle", "verify"], &target);
        let heads = raw_git(&self.mirror_root, &["bundle", "list-heads"], &target);
        assert!(
            compat::lines(&heads).any(|line| compat::trim(line).starts_with(head)),
            "{name} did not contain HEAD {head}: {heads}"
        );
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        // A failed case still releases every hold and lets the owner finish before its fixtures are removed.
        self.client.release.open();
        self.worker.allow_termination.open();
        let _ = self.try_start_owner_close();
        if let Some((thread, report)) = self.close.take()
            && report.recv_timeout(Duration::from_secs(90)).is_ok()
        {
            let _ = thread.join();
        }
        self.endpoint.close();
    }
}

/// Raw hermetic git in `root` with `target` appended, for what the oracle does not read: a bundle file.
fn raw_git(root: &Path, args: &[&str], target: &Path) -> String {
    let os_args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    let output = raw_git_command(root, &os_args)
        .arg(target)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
    compat::decode_to_string(&output.stdout)
}

// The admitted scheduled ship's upload is held inside the client. Close waits the worker's shortened grace, warns
// and requests the stop, which cancels the held upload where the JVM interrupt left it running. The injected worker
// then stays alive after its job, so the second grace also runs out and close warns again and keeps waiting while the
// transport and the DATA_DIR lock are still owned. Once the worker may end, the final flush uploads before the
// transport closes. Partial: the cancelled upload never reaches the endpoint, so one receipt arrives where the JVM
// test saw two, and the held upload's own delegation and its bytes as the first receipt have no counterpart.
#[test]
fn w3_a_real_ship_is_joined_before_the_final_put_and_before_transport_close() {
    let mut graph = Graph::new(GraphOptions {
        hold_first_put: true,
        short_ship_graces: 2,
        ..GraphOptions::default()
    });
    let expected_head = graph.commit("w3-ship.md", b"ship\n");
    graph.dr.on_commit_async();
    let deadline = Deadline::after(PARENT_WATCHDOG);
    deadline.await_gate(
        &graph.client.first_put_entered,
        "the named history.bundle upload's entry",
        Duration::from_secs(20),
    );
    graph.start_owner_close();
    deadline.await_gate(
        &graph.worker.shutdown_entered,
        "the ship worker's shutdown",
        Duration::from_secs(10),
    );
    let shutdown_at = graph.worker.shutdown_entered.opened_at().unwrap();
    deadline.await_condition(
        "the second grace warning",
        2 * SHORT_GRACE + Duration::from_secs(15),
        || graph.warnings(SECOND_GRACE_WARNING) == 1,
    );
    let missed = graph.worker.missed_graces();
    assert_eq!(missed.len(), 2, "both graces ran out: {missed:?}");
    assert!(missed.iter().all(|&(bound, _)| bound == DR_GRACE));
    assert!(
        missed[1].1 - shutdown_at >= 2 * SHORT_GRACE,
        "the second grace warning came before both graces elapsed"
    );
    assert_eq!(graph.warnings(FIRST_GRACE_WARNING), 1);
    assert!(graph.close_thread_alive());
    assert!(!graph.real_client.is_closed_for_test());
    assert!(!graph.events().contains(&"object-transport-close-enter"));
    assert!(!graph.events().contains(&"data-dir-lock-close-enter"));
    assert_eq!(graph.endpoint.puts(), []);
    {
        let first = lock(&graph.client.first_bundle);
        let first = first.as_ref().unwrap();
        assert!(first.existed);
        assert!(!first.bytes.is_empty());
        assert_eq!(first.path, graph.data_dir.join("tmp/history.bundle"));
    }
    assert_eq!(graph.probe(), "HELD");
    // The stop cancelled the held upload before it delegated, so the scheduled ship failed and its job ended.
    deadline.await_gate(
        &graph.worker.task_completed,
        "the cancelled ship job's completion",
        CANCEL_LATENCY,
    );
    assert!(graph.client.first_put_dropped.load(Ordering::SeqCst));
    assert!(!graph.client.first_delegate_completed.is_open());
    assert!(graph.worker.task_completed.is_open());
    assert_eq!(graph.warnings(CANCELLED_SHIP_WARNING), 1);
    assert!(!graph.client.final_put_entered.is_open());

    let held_work_released_at = Instant::now();
    graph.client.release.open();
    graph.worker.allow_termination.open();
    let report = graph.join_owner("the owner close");
    assert!(report.is_clean(), "{:?}", report.failures());
    assert_eq!(graph.warnings(SECOND_GRACE_WARNING), 1);
    assert!(lock(&graph.dr_close_completed_at).unwrap() > held_work_released_at);
    assert_eq!(graph.probe(), "AVAILABLE");

    assert_eq!(graph.endpoint.failure(), None);
    assert!(graph.client.final_delegate_completed.is_open());
    assert_eq!(*lock(&graph.client.final_delegate_failure), None);
    assert!(graph.client.final_delegate_stored.load(Ordering::SeqCst));
    assert!(graph.worker.terminated());
    assert_eq!(graph.client.put_count(), 2);
    let receipts = graph.endpoint.puts();
    assert_eq!(receipts.len(), 1);
    assert!(receipts[0].path.ends_with(HISTORY_BUNDLE_SUFFIX));
    graph.verify_bundle_receipt(&receipts[0], &expected_head, "verify-history-final.bundle");
    assert!(
        graph
            .client
            .worker_terminated_before_final
            .load(Ordering::SeqCst)
    );
    assert!(graph.real_client.is_closed_for_test());
    assert!(graph.dr_closed.load(Ordering::SeqCst));
    assert!(graph.transport_closed.load(Ordering::SeqCst));
    assert!(graph.lock_closed.load(Ordering::SeqCst));
    assert!(graph.event_index("dr-close-exit") < graph.event_index("object-transport-close-enter"));
    assert!(
        graph.event_index("object-transport-close-exit")
            < graph.event_index("data-dir-lock-close-enter")
    );
}

// The real cadence alarm, holding its debounce action, keeps the DR's close inside the alarm's close past both of the
// alarm's shortened graces (its test seam is kept), so the ship worker is not even shut down and the transport and the
// DATA_DIR lock stay owned. Once released, the action finds the DR closed and dispatches nothing, and the final flush
// uploads the newest head before the transport closes. Not ported: the held action's identity against the supplied one,
// since a Rust closure has no object identity to compare, and the interrupts the alarm's worker observed and the flag it
// restored, since nothing in the Rust server interrupts threads.
#[test]
fn w3_the_real_cadence_callback_drains_before_final_flush_and_transport_close() {
    let real = Arc::new(ExecutorAlarm::with_thread_name("plainbase-stage0c-w3-cadence").unwrap());
    let grace_exhausted = Arc::new(Gate::default());
    let grace_exhausted_invocations = Arc::new(AtomicUsize::new(0));
    real.configure_shutdown_wait_for_test(ALARM_TEST_GRACE_MILLIS, {
        let (exhausted, invocations) = (
            Arc::clone(&grace_exhausted),
            Arc::clone(&grace_exhausted_invocations),
        );
        move || {
            invocations.fetch_add(1, Ordering::SeqCst);
            exhausted.open();
        }
    })
    .unwrap();
    let alarm = Arc::new(HoldingAlarm::new(Arc::clone(&real)));
    let mut graph = Graph::new(GraphOptions {
        alarm: Some(Arc::clone(&alarm) as Arc<dyn Alarm>),
        ..GraphOptions::default()
    });
    let deadline = Deadline::after(PARENT_WATCHDOG);
    let first_head = graph.commit("w3-cadence.md", b"cadence-1\n");
    graph.dr.on_commit();
    deadline.await_gate(
        &graph.client.first_delegate_completed,
        "the cadence warm-up upload",
        PARENT_WATCHDOG,
    );
    assert!(graph.client.first_delegate_stored.load(Ordering::SeqCst));

    let final_head = graph.commit("w3-cadence.md", b"cadence-2\n");
    graph.dr.on_commit_async();
    deadline.await_gate(
        &alarm.worker_entered,
        "the supplied cadence callback's entry",
        PARENT_WATCHDOG,
    );
    graph.start_owner_close();
    deadline.await_gate(
        &alarm.close_entered,
        "the delegated cadence alarm close",
        PARENT_WATCHDOG,
    );
    let close_entry = alarm.close_entered.opened_at().unwrap();
    deadline.await_gate(
        &grace_exhausted,
        "the cadence alarm's grace exhaustion",
        Duration::from_secs(5),
    );
    assert!(
        grace_exhausted.opened_at().unwrap() - close_entry
            >= Duration::from_millis(2 * ALARM_TEST_GRACE_MILLIS as u64),
        "the cadence alarm's grace callback fired before both grace periods elapsed"
    );

    assert_eq!(alarm.after_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *lock(&alarm.requested_delay_millis),
        Some(SHIP_MAX_LATENCY_MILLIS)
    );
    assert_eq!(*lock(&alarm.delegated_delay_millis), Some(0));
    assert_eq!(alarm.callback_invocations.load(Ordering::SeqCst), 0);
    assert!(!alarm.callback_completed.is_open());
    assert!(!real.is_terminated_for_test());
    assert!(graph.close_thread_alive());
    assert!(!graph.worker.shutdown_entered.is_open());
    assert_eq!(graph.endpoint.puts().len(), 1);
    assert!(!graph.client.final_put_entered.is_open());
    assert!(!graph.events().contains(&"object-transport-close-enter"));
    assert!(!graph.events().contains(&"data-dir-lock-close-enter"));
    assert_eq!(graph.probe(), "HELD");

    let held_work_released_at = Instant::now();
    alarm.release.open();
    deadline.await_gate(
        &alarm.callback_completed,
        "the supplied cadence callback's completion",
        PARENT_WATCHDOG,
    );
    deadline.await_gate(
        &alarm.close_completed,
        "the real cadence alarm's termination",
        PARENT_WATCHDOG,
    );
    assert_eq!(grace_exhausted_invocations.load(Ordering::SeqCst), 1);
    assert!(alarm.close_completed.opened_at().unwrap() > held_work_released_at);
    assert_eq!(alarm.callback_invocations.load(Ordering::SeqCst), 1);
    assert_eq!(*lock(&alarm.callback_failure), None);
    assert!(real.is_terminated_for_test());
    deadline.await_gate(
        &graph.worker.shutdown_entered,
        "the ship worker's shutdown",
        Duration::from_secs(10),
    );
    deadline.await_condition(
        "the ship worker's termination",
        Duration::from_secs(10),
        || graph.worker.terminated(),
    );
    graph.worker.allow_termination.open();
    let report = graph.join_owner("the cadence owner close");
    assert!(report.is_clean(), "{:?}", report.failures());
    assert!(graph.dr_closed.load(Ordering::SeqCst));
    assert!(graph.transport_closed.load(Ordering::SeqCst));
    assert_eq!(graph.endpoint.failure(), None);
    deadline.await_gate(
        &graph.client.final_delegate_completed,
        "the cadence final upload",
        PARENT_WATCHDOG,
    );
    assert!(graph.client.final_delegate_stored.load(Ordering::SeqCst));
    assert!(
        graph
            .client
            .worker_terminated_before_final
            .load(Ordering::SeqCst)
    );
    assert_eq!(graph.client.put_count(), 2);
    let receipts = graph.endpoint.puts();
    assert_eq!(receipts.len(), 2);
    assert!(
        receipts
            .iter()
            .all(|receipt| receipt.path.ends_with(HISTORY_BUNDLE_SUFFIX))
    );
    assert_eq!(receipts[0].bytes, graph.client.first_bundle_bytes());
    graph.verify_bundle_receipt(&receipts[0], &first_head, "verify-cadence-warmup.bundle");
    graph.verify_bundle_receipt(&receipts[1], &final_head, "verify-cadence-final.bundle");
    assert!(graph.real_client.is_closed_for_test());
    assert!(graph.worker.terminated());
    assert!(graph.lock_closed.load(Ordering::SeqCst));
    assert_eq!(graph.probe(), "AVAILABLE");
    assert!(graph.event_index("dr-close-exit") < graph.event_index("object-transport-close-enter"));
    assert!(
        graph.event_index("object-transport-close-exit")
            < graph.event_index("data-dir-lock-close-enter")
    );
}

// The admitted scheduled ship's upload is held inside the client while close drains the worker. The JVM test
// interrupted the closing thread twice; nothing in the Rust server interrupts threads, so those two interrupted waits
// and the interrupt flag close returned with have no counterpart. What stays: close keeps waiting with the transport and
// the DATA_DIR lock owned, the held upload is stored once released inside the grace, and the final flush still uploads
// after the worker ends.
#[test]
fn w3_repeated_interrupts_during_real_executor_drain_preserve_the_final_attempt() {
    let real = Arc::new(
        ExecutorAlarm::with_thread_name("plainbase-stage0c-w3-repeated-interrupt").unwrap(),
    );
    let mut graph = Graph::new(GraphOptions {
        watchdog: INTERRUPT_WATCHDOG,
        alarm: Some(real as Arc<dyn Alarm>),
        hold_first_put: true,
        ..GraphOptions::default()
    });
    let deadline = Deadline::after(INTERRUPT_WATCHDOG);
    let expected_head = graph.commit("w3-interrupt.md", b"interrupt\n");
    graph.dr.on_commit_async();
    deadline.await_gate(
        &graph.client.first_put_entered,
        "the admitted held upload's entry",
        INTERRUPT_WATCHDOG,
    );
    graph.start_owner_close();
    deadline.await_gate(
        &graph.worker.shutdown_entered,
        "the held worker's shutdown",
        INTERRUPT_WATCHDOG,
    );
    assert_eq!(graph.client.put_count(), 1);
    assert!(!graph.client.final_put_entered.is_open());
    assert_eq!(graph.endpoint.puts().len(), 0);
    assert!(graph.close_thread_alive());
    assert!(!graph.events().contains(&"object-transport-close-enter"));
    assert!(!graph.events().contains(&"data-dir-lock-close-enter"));

    graph.client.release.open();
    deadline.await_gate(
        &graph.client.first_delegate_completed,
        "the admitted held upload's completion",
        INTERRUPT_WATCHDOG,
    );
    assert!(graph.client.first_delegate_stored.load(Ordering::SeqCst));
    graph.worker.allow_termination.open();
    deadline.await_gate(
        &graph.worker.task_completed,
        "the admitted ship job's completion",
        INTERRUPT_WATCHDOG,
    );
    deadline.await_condition("the held worker's termination", INTERRUPT_WATCHDOG, || {
        graph.worker.terminated()
    });
    deadline.await_gate(
        &graph.client.final_delegate_completed,
        "the final upload",
        INTERRUPT_WATCHDOG,
    );
    assert!(graph.client.final_delegate_stored.load(Ordering::SeqCst));
    assert!(
        graph
            .client
            .worker_terminated_before_final
            .load(Ordering::SeqCst)
    );
    let report = graph.join_owner("the owner close");
    assert!(report.is_clean(), "{:?}", report.failures());
    assert!(graph.dr_closed.load(Ordering::SeqCst));
    assert!(graph.transport_closed.load(Ordering::SeqCst));
    assert_eq!(graph.endpoint.failure(), None);
    assert_eq!(graph.client.put_count(), 2);
    let receipts = graph.endpoint.puts();
    assert_eq!(receipts.len(), 2);
    assert!(
        receipts
            .iter()
            .all(|receipt| receipt.path.ends_with(HISTORY_BUNDLE_SUFFIX))
    );
    assert_eq!(receipts[0].bytes, graph.client.first_bundle_bytes());
    graph.verify_bundle_receipt(
        &receipts[0],
        &expected_head,
        "verify-interrupt-admitted.bundle",
    );
    graph.verify_bundle_receipt(
        &receipts[1],
        &expected_head,
        "verify-interrupt-final.bundle",
    );
    // The held upload finished inside the grace, so close never stopped it.
    assert_eq!(graph.warnings(FIRST_GRACE_WARNING), 0);
    assert!(graph.real_client.is_closed_for_test());
    assert!(graph.worker.terminated());
    assert!(graph.lock_closed.load(Ordering::SeqCst));
    assert_eq!(graph.probe(), "AVAILABLE");
    assert!(graph.event_index("dr-close-exit") < graph.event_index("object-transport-close-enter"));
    assert!(
        graph.event_index("object-transport-close-exit")
            < graph.event_index("data-dir-lock-close-enter")
    );
}

/// Bytes zlib cannot shrink, so the bundle that carries them is as large as they are.
fn incompressible(length: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// A scheduled upload the endpoint holds open the way `stall` says: close's first grace runs out, its stop cancels the
/// upload within the cancel latency and the endpoint sees the connection closed; the worker then ends, so there is no
/// second grace, and the final flush, which nothing stops, uploads the same head. Returns the stalled upload's body
/// bytes read and declared.
fn a_stalled_scheduled_upload_is_cancelled_after_the_grace_and_the_final_flush_uploads(
    stall: Stall,
    content: &[u8],
) -> (usize, usize) {
    let mut graph = Graph::new(GraphOptions {
        stall: Some(stall),
        short_ship_graces: 1,
        request_timeout_millis: Some(STALLED_SOCKET_GAP_MILLIS),
        ..GraphOptions::default()
    });
    graph.worker.allow_termination.open();
    let deadline = Deadline::after(PARENT_WATCHDOG);
    let head = graph.commit("w3-stall.md", content);
    graph.dr.on_commit_async();
    deadline.await_condition("the stalled upload", Duration::from_secs(60), || {
        graph.endpoint.stalled_count() == 1
    });
    assert!(graph.client.first_put_entered.is_open());
    graph.start_owner_close();
    let report = graph.join_owner("the owner close");
    assert!(report.is_clean(), "{:?}", report.failures());

    let missed = graph.worker.missed_graces();
    assert_eq!(missed.len(), 1, "only the first grace ran out: {missed:?}");
    assert_eq!(missed[0].0, DR_GRACE);
    assert_eq!(graph.warnings(FIRST_GRACE_WARNING), 1);
    assert_eq!(graph.warnings(SECOND_GRACE_WARNING), 0);
    let ship_ended = graph.worker.task_completed.opened_at().unwrap();
    assert!(
        ship_ended > missed[0].1 && ship_ended - missed[0].1 < CANCEL_LATENCY,
        "the cancelled upload did not end its ship within the cancel latency"
    );
    assert!(graph.client.first_put_dropped.load(Ordering::SeqCst));
    assert!(!graph.client.first_delegate_completed.is_open());
    assert_eq!(graph.warnings(CANCELLED_SHIP_WARNING), 1);
    let (closed, read, declared) = graph.endpoint.stalled_close(Duration::from_secs(10));
    assert!(closed, "the cancelled upload's connection stayed open");

    assert_eq!(graph.endpoint.failure(), None);
    assert!(graph.client.final_delegate_stored.load(Ordering::SeqCst));
    assert!(
        graph
            .client
            .worker_terminated_before_final
            .load(Ordering::SeqCst)
    );
    assert_eq!(graph.client.put_count(), 2);
    let receipts = graph.endpoint.puts();
    assert_eq!(receipts.len(), 1);
    assert!(receipts[0].path.ends_with(HISTORY_BUNDLE_SUFFIX));
    graph.verify_bundle_receipt(&receipts[0], &head, "verify-stalled-final.bundle");
    assert!(graph.real_client.is_closed_for_test());
    assert!(graph.event_index("dr-close-exit") < graph.event_index("object-transport-close-enter"));
    assert_eq!(graph.probe(), "AVAILABLE");
    (read, declared)
}

// Not in the Kotlin suite: the endpoint reads the request head and never reads a body larger than both socket buffers,
// so the upload waits inside a body write, where no check between chunks could fire.
#[test]
fn a_stalled_body_scheduled_upload_is_cancelled_after_the_grace_and_the_final_flush_uploads() {
    let (read, declared) =
        a_stalled_scheduled_upload_is_cancelled_after_the_grace_and_the_final_flush_uploads(
            Stall::Body,
            &incompressible(STALLED_BODY_BYTES),
        );
    assert!(declared > STALLED_BODY_BYTES);
    assert!(
        read < declared,
        "the endpoint read the whole body: {read} of {declared}"
    );
}

// Not in the Kotlin suite: the endpoint reads the whole body and never answers, so the upload waits for response
// headers, where no check between chunks could fire.
#[test]
fn a_withheld_header_scheduled_upload_is_cancelled_after_the_grace_and_the_final_flush_uploads() {
    let (read, declared) =
        a_stalled_scheduled_upload_is_cancelled_after_the_grace_and_the_final_flush_uploads(
            Stall::Headers,
            b"withheld\n",
        );
    assert!(declared > 0);
    assert_eq!(read, declared);
}

/// An alarm whose close fails.
struct FailingCloseAlarm;

impl Alarm for FailingCloseAlarm {
    fn after(&self, _: i64, _: AlarmAction) -> Result<(), BoxError> {
        Ok(())
    }

    fn close(&self) -> Result<(), BoxError> {
        Err("simulated alarm close failure".into())
    }
}

// Not in the Kotlin suite: close keeps going after the alarm's close fails, and the ship thread that panicked is the
// one later failure, in that order.
#[test]
fn a_failing_alarm_close_and_a_panicking_ship_thread_give_the_alarm_failure_as_primary_and_the_drain_failure_as_the_one_secondary()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let ship_thread = Arc::new(ShipThread::new());
    ship_thread
        .submit(Box::new(|| panic!("simulated ship thread panic")))
        .unwrap();
    let dr = GitBundleDr::new(bundle_dr_ports(exec, &hybrid, &harness))
        .unwrap()
        .with_alarm(Arc::new(FailingCloseAlarm))
        .with_ship_dispatcher(ship_thread);

    let failure = dr.close().unwrap_err();

    assert_eq!(
        failure.primary().to_string(),
        "simulated alarm close failure"
    );
    assert_eq!(failure.to_string(), "simulated alarm close failure");
    let secondaries: Vec<String> = failure
        .secondaries()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(secondaries, ["simulated ship thread panic"]);
}

/// Closes a DR over a committed mirror inside a resource owner after `arm` breaks its bucket, returning the owner's
/// report and every final-flush warning's message and error.
fn close_with_a_broken_final_flush(
    arm: impl FnOnce(&FakeObjectStore),
) -> (CleanupReport, Vec<(String, String)>, i32) {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    provider_for(exec.clone(), &hybrid, &harness.git_home_dir)
        .commit(&path("flush.md"), b"flush\n", None, None)
        .unwrap();
    let dr = bundle_dr_for(exec, &hybrid, &harness);
    arm(&hybrid.fake);
    let mut owner = ServerResources::new();
    owner.own(
        Phase::DisasterRecovery,
        "git bundle DR",
        Closer::new(move || Ok(dr.close()?)),
    );
    let capture = LogCapture::new(Level::WARN, None);
    let report = tracing::subscriber::with_default(capture.clone(), || owner.shutdown());
    let warnings = capture
        .events()
        .iter()
        .filter(|event| event.message.starts_with("graceful-shutdown bundle ship"))
        .map(|event| (event.message.clone(), event.error.clone()))
        .collect();
    (report, warnings, hybrid.fake.put_count())
}

// Not in the Kotlin suite: a final flush whose upload fails is a warning only; close succeeds and the owner records no
// cleanup failure.
#[test]
fn a_final_flush_that_returns_an_error_only_warns_and_records_no_cleanup_failure() {
    let (report, warnings, puts) = close_with_a_broken_final_flush(|bucket| {
        bucket.connect_refusal.store(true, Ordering::SeqCst);
    });

    assert!(report.is_clean(), "{:?}", report.failures());
    assert_eq!(puts, 1);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(
        warnings[0].0,
        "graceful-shutdown bundle ship failed (simulated connection refusal); the DR bundle stays as of the last successful ship"
    );
    assert!(
        warnings[0].1.contains("simulated connection refusal"),
        "{warnings:?}"
    );
}

// Not in the Kotlin suite: a final flush that panics is a warning only, in the panic's words; close succeeds and the
// owner records no cleanup failure.
#[test]
fn a_final_flush_that_panics_only_warns_and_records_no_cleanup_failure() {
    let (report, warnings, _) = close_with_a_broken_final_flush(|bucket| {
        bucket.set_on_network_op(|| panic!("simulated transport panic"));
    });

    assert!(report.is_clean(), "{:?}", report.failures());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(
        warnings[0].0,
        "graceful-shutdown bundle ship failed (simulated transport panic); the DR bundle stays as of the last successful ship"
    );
    assert_eq!(warnings[0].1, "simulated transport panic");
}
