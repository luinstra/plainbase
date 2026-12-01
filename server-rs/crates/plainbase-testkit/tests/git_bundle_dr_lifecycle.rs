//! Ports of `server/src/test/kotlin/com/plainbase/frameworks/git/GitBundleDrActualCompletionTest.kt`, of the racing
//! close-flush test in `GitBundleDrShipTest.kt` and of `GitPlumbingNoPorcelainTest.kt`, over a real git, the hybrid
//! object fixture and the production source tree.
//!
//! The JVM suite interrupted a direct ship and held its executor's helper observer. Nothing in the Rust server
//! interrupts threads, so here a scheduled ship runs through a git stand-in whose first `bundle create` writes the
//! bundle and then sleeps; the DR's real close stops it once the worker's shortened first grace runs out, and
//! a test subscriber holds the ship where the executor logs its completion-pending warning, after the kill and before
//! reaping returns.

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
#[path = "support/source_scan.rs"]
pub mod source_scan;

use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, LazyLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plainbase_domain::service::{Alarm, AlarmAction};
use plainbase_git::{
    GitBundleDr, GitBundleDrCloseError, GitBundleDrPorts, GitExecutor, GitRepoLocks,
    ShipDispatcher, ShipJob, ShipRejected, ShipThread,
};
use regex::Regex;
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, Interest};
use tracing::{Event, Level, Metadata, Subscriber};

use fake_object_store::{FakeObjectStore, Latch};
use git_dr::{bundle_dr_for, bundle_dr_ports, path, provider_for, raw_git_command, temp_dir};
use git_oracle::GitOracle;
use git_repo::{DataDirHarness, executor_running, install_git, utf8};
use hybrid_fixture::HybridFixture;
use log_capture::{LogCapture, LogEvent, captured};

type BoxError = Box<dyn Error + Send + Sync>;

const DR_GRACE: Duration = Duration::from_secs(30);
const SHORT_GRACE: Duration = Duration::from_millis(250);
/// How long the ship stays held at its completion-pending warning before the held state is checked.
const MINIMUM_WARNING_HOLD: Duration = Duration::from_millis(1_200);
/// Every other wait: a fixture step, the released ship's end, close's return once the ship worker ended.
const FIXTURE_WAIT: Duration = Duration::from_secs(20);
/// The longest a held thread waits for the test, so a failed case strands nothing.
const HOLD_BOUND: Duration = Duration::from_secs(120);
const SHIP_THREAD: &str = "plainbase-bundle-dr-ship";
const CLOSE_THREAD: &str = "g4-close";
const HISTORY_BUNDLE_KEY: &str = ".plainbase/history.bundle";
const PENDING_WARNING: &str = "git bundle completion pending";
const FIRST_GRACE_WARNING: &str =
    "a bundle ship worker did not finish within 30s of shutdown; interrupting it";
const SECOND_GRACE_WARNING: &str = "a bundle ship worker is still running after interrupt; waiting for actual termination before the final flush";
const STOPPED_SHIP_WARNING: &str = "bundle ship failed (git bundle create failed (exit -1): git bundle interrupted while completing the invocation); the next commit or cadence tick retries";

const STAND_IN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_bundle_dr_lifecycle/first-create-holds-git.sh"
));

const PORCELAIN_CONTROLS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_bundle_dr_lifecycle/porcelain_controls.txt"
));

/// The shared WARN capture with watches: a WARN logged on a watch's `thread` whose message contains its `text` releases
/// its `seen`, and that thread then waits for its `hold`, when one is set. The wait is on the watch's own latch and
/// holds no lock another thread logs through, so the closing thread's grace warnings still record while a ship is held.
#[derive(Clone)]
struct WatchedCapture {
    capture: LogCapture,
    watches: Arc<Vec<Watch>>,
}

struct Watch {
    thread: &'static str,
    text: &'static str,
    seen: Arc<Latch>,
    hold: Option<Arc<Latch>>,
}

impl WatchedCapture {
    fn new(watches: Vec<Watch>) -> Self {
        Self {
            capture: LogCapture::new(Level::WARN, None),
            watches: Arc::new(watches),
        }
    }

    fn messages(&self) -> Vec<String> {
        captured(&self.capture)
            .into_iter()
            .map(|(message, _)| message)
            .collect()
    }

    fn count(&self, message: &str) -> usize {
        self.messages()
            .iter()
            .filter(|logged| *logged == message)
            .count()
    }

    /// Installs this capture for the calling thread. The DR's ship worker logs through the dispatcher of the thread
    /// that builds it, so the DR is built after this.
    fn install(&self) -> DefaultGuard {
        tracing::subscriber::set_default(self.clone())
    }
}

impl Subscriber for WatchedCapture {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.capture.enabled(metadata)
    }

    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        self.capture.register_callsite(metadata)
    }

    fn new_span(&self, attributes: &Attributes<'_>) -> Id {
        self.capture.new_span(attributes)
    }

    fn record(&self, span: &Id, values: &Record<'_>) {
        self.capture.record(span, values);
    }

    fn record_follows_from(&self, span: &Id, follows: &Id) {
        self.capture.record_follows_from(span, follows);
    }

    fn enter(&self, span: &Id) {
        self.capture.enter(span);
    }

    fn exit(&self, span: &Id) {
        self.capture.exit(span);
    }

    fn event(&self, event: &Event<'_>) {
        self.capture.event(event);
        let mut fields = LogEvent::default();
        event.record(&mut fields);
        let thread = thread::current();
        for watch in self.watches.iter() {
            if thread.name() == Some(watch.thread) && fields.message.contains(watch.text) {
                watch.seen.release();
                if let Some(hold) = &watch.hold {
                    let _ = hold.wait(HOLD_BOUND);
                }
            }
        }
    }
}

/// Releases a hold when a case ends, a failed one included.
struct ReleaseOnDrop(Arc<Latch>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// The git stand-in a test's DR runs (`first-create-holds-git.sh`), its record of every invocation and, when it holds,
/// the marker of its first `bundle create`.
struct StandIn {
    binary: PathBuf,
    groups: PathBuf,
    hold: Option<PathBuf>,
    _dir: tempfile::TempDir,
}

impl StandIn {
    fn install(hold_first_create: bool) -> Self {
        let dir = temp_dir("plainbase-g4-stand-in");
        let groups = dir.path().join("groups");
        let hold = hold_first_create.then(|| dir.path().join("first-create"));
        let binary = install_git(
            dir.path(),
            "first-create-holds-git.sh",
            STAND_IN,
            &[
                ("groups", utf8(&groups)),
                ("hold", hold.as_deref().map_or("", utf8)),
            ],
        );
        Self {
            binary,
            groups,
            hold,
            _dir: dir,
        }
    }

    fn executor(&self, hybrid: &HybridFixture, harness: &DataDirHarness) -> GitExecutor {
        executor_running(&hybrid.mirror_root, &harness.git_home_dir, &self.binary)
    }

    /// Whether the held first `bundle create` has written its bundle and gone to sleep.
    fn written(&self) -> bool {
        self.hold
            .as_ref()
            .is_some_and(|hold| hold.join("written").exists())
    }

    /// Each invocation's process group and arguments, in order.
    fn invocations(&self) -> Vec<(u32, String)> {
        fs::read_to_string(&self.groups)
            .unwrap_or_default()
            .split_terminator('\n')
            .map(|line| {
                let (group, args) = line.split_once(' ').expect("a group and its arguments");
                (group.parse().expect("a process group id"), args.to_owned())
            })
            .collect()
    }

    fn bundle_creates(&self) -> usize {
        self.invocations()
            .iter()
            .filter(|(_, args)| args.contains(" bundle create "))
            .count()
    }

    /// Whether git ran at least once and every process group it ran in has ended.
    fn groups_ended(&self) -> bool {
        let invocations = self.invocations();
        !invocations.is_empty() && invocations.iter().all(|&(group, _)| !group_alive(group))
    }
}

/// Whether any process, a zombie included, is left in process group `group`, asked of the shell's `kill -0`, which
/// sends no signal. No `--` before the group: dash's `kill` takes it for an operand and fails on every group.
fn group_alive(group: u32) -> bool {
    Command::new("/bin/sh")
        .args(["-c", r#"kill -0 "-$1" 2>/dev/null"#, "group-probe"])
        .arg(group.to_string())
        .status()
        .expect("/bin/sh can be started")
        .success()
}

/// Raw hermetic git in `root`, outside the executor under test, since the oracle does not verify bundles.
fn bundle_verifies(root: &Path, bundle: &Path) -> bool {
    raw_git_command(
        root,
        &[
            OsStr::new("bundle"),
            OsStr::new("verify"),
            bundle.as_os_str(),
        ],
    )
    .output()
    .expect("git can be started")
    .status
    .success()
}

fn await_condition(description: &str, bound: Duration, mut condition: impl FnMut() -> bool) {
    let until = Instant::now() + bound;
    while !condition() {
        assert!(Instant::now() < until, "{description} was not observed");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Runs the DR's close on its own named thread under `capture`.
fn start_close(
    dr: &Arc<GitBundleDr<FakeObjectStore>>,
    capture: &WatchedCapture,
) -> (JoinHandle<()>, Receiver<Result<(), GitBundleDrCloseError>>) {
    let (sent, closed) = mpsc::channel();
    let thread = thread::Builder::new()
        .name(CLOSE_THREAD.to_owned())
        .spawn({
            let (dr, capture) = (Arc::clone(dr), capture.clone());
            move || {
                let _ = sent.send(tracing::subscriber::with_default(capture, || dr.close()));
            }
        })
        .expect("the close thread starts");
    (thread, closed)
}

// The JVM test interrupted a caller running the ship directly and held the executor's stdout drain helper after it
// completed. Here the per-save hook dispatches the scheduled ship, the stand-in's first `bundle create` writes the
// bundle and sleeps, and the real close requests the stop after the shortened grace; the executor kills the group and logs
// the completion-pending warning before reaping, where the test subscriber holds the ship thread. Beyond the JVM test,
// close's final flush then ships once through the stand-in's second `bundle create`. The restored interrupt flag has no
// counterpart, and the executor drains its pipes on the calling thread, so there are no helper threads to observe.
#[test]
fn g4_interrupted_real_ship_retains_both_shared_locks_and_history_bundle_until_helper_confirmation()
{
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let locks = GitRepoLocks::default();
    let seed_exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    provider_for(seed_exec, &hybrid, &harness.git_home_dir)
        .with_repo_write_lock(locks.clone())
        .commit(&path("g4-seed.md"), b"g4 seed\n", None, None)
        .unwrap();
    let oracle = GitOracle::open(&hybrid.mirror_root);
    let seeded_head = oracle
        .resolve("HEAD")
        .expect("the seed commit produced HEAD");

    let stand_in = StandIn::install(true);
    let release = Arc::new(Latch::default());
    let _release = ReleaseOnDrop(Arc::clone(&release));
    let pending_seen = Arc::new(Latch::default());
    let stopped_release = Arc::new(Latch::default());
    let _stopped_release = ReleaseOnDrop(Arc::clone(&stopped_release));
    let stopped_seen = Arc::new(Latch::default());
    // The second hold keeps the ship worker's job running once the stopped ship has returned, so close cannot start
    // its final flush, which writes and deletes the same tmp bundle, before the stopped ship's own cleanup is checked.
    let capture = WatchedCapture::new(vec![
        Watch {
            thread: SHIP_THREAD,
            text: PENDING_WARNING,
            seen: Arc::clone(&pending_seen),
            hold: Some(Arc::clone(&release)),
        },
        Watch {
            thread: SHIP_THREAD,
            text: STOPPED_SHIP_WARNING,
            seen: Arc::clone(&stopped_seen),
            hold: Some(Arc::clone(&stopped_release)),
        },
    ]);
    let _default = capture.install();
    let dr = Arc::new(
        GitBundleDr::new(GitBundleDrPorts {
            locks: locks.clone(),
            ..bundle_dr_ports(stand_in.executor(&hybrid, &harness), &hybrid, &harness)
        })
        .unwrap()
        .with_ship_dispatcher(Arc::new(HeldWorker::new(None))),
    );
    let bundle_path = harness.tmp_dir.join("history.bundle");

    // The first commit of the process is due at once, so this dispatches the scheduled ship, which carries the stop.
    dr.on_commit_async();
    await_condition(
        "the held bundle create's written bundle",
        FIXTURE_WAIT,
        || stand_in.written(),
    );
    let bundle_bytes = fs::read(&bundle_path).unwrap();
    assert!(!bundle_bytes.is_empty());
    assert!(bundle_verifies(&hybrid.mirror_root, &bundle_path));
    let held = stand_in.invocations();
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(held[0].1.contains(" bundle create "), "{held:?}");
    // The probe sees the held create's group alive now, so its later answer that every group ended is not vacuous.
    assert!(group_alive(held[0].0));

    let (ready_sent, ready) = mpsc::channel();
    let (acquired_sent, acquired) = mpsc::channel();
    for (name, lock) in [
        ("g4-repo-write-contender", Arc::clone(&locks.repo_write)),
        ("g4-ship-contender", Arc::clone(&locks.ship)),
    ] {
        let (ready_sent, acquired_sent) = (ready_sent.clone(), acquired_sent.clone());
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                ready_sent.send(name).unwrap();
                drop(lock.lock().unwrap_or_else(PoisonError::into_inner));
                acquired_sent.send(name).unwrap();
            })
            .unwrap();
    }
    for _ in 0..2 {
        ready
            .recv_timeout(FIXTURE_WAIT)
            .expect("a contender started");
    }

    let close_started = Instant::now();
    let (close_thread, closed) = start_close(&dr, &capture);
    assert!(
        pending_seen.wait(SHORT_GRACE + FIXTURE_WAIT),
        "the ship thread's completion-pending warning was not observed"
    );
    let seen_at = Instant::now();
    thread::sleep(MINIMUM_WARNING_HOLD);

    // Close requested the stop only after its grace ran out.
    assert!(seen_at.duration_since(close_started) >= SHORT_GRACE);
    assert!(
        !close_thread.is_finished(),
        "close returned while the ship was held"
    );
    assert!(closed.try_recv().is_err());
    assert!(
        acquired.try_recv().is_err(),
        "a contender acquired while the ship was held"
    );
    assert!(locks.repo_write.try_lock().is_err());
    assert!(locks.ship.try_lock().is_err());
    assert_eq!(fs::read(&bundle_path).unwrap(), bundle_bytes);
    assert_eq!(hybrid.fake.put_count(), 0);
    let messages = capture.messages();
    let pending: Vec<(usize, &String)> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.contains(PENDING_WARNING))
        .collect();
    assert_eq!(pending.len(), 1, "{messages:?}");
    let (pending_at, pending) = pending[0];
    assert!(pending.contains("cause=INTERRUPTION"), "{pending}");
    assert!(pending.contains("git-stdout-drain"), "{pending}");
    let first_grace_at = messages
        .iter()
        .position(|message| message == FIRST_GRACE_WARNING)
        .expect("the first grace warning precedes the stop");
    assert!(first_grace_at < pending_at, "{messages:?}");
    assert_eq!(capture.count(STOPPED_SHIP_WARNING), 0);

    release.release();
    // Held again at the stopped ship's failure warning: `ship` has returned, so its tmp bundle guard and both locks are
    // gone, while the worker's job, and with it close's final flush, waits.
    assert!(
        stopped_seen.wait(FIXTURE_WAIT),
        "the stopped ship's failure warning was not observed"
    );
    for _ in 0..2 {
        acquired
            .recv_timeout(FIXTURE_WAIT)
            .expect("a contender acquired after the stopped ship returned");
    }
    assert!(
        !bundle_path.exists(),
        "the stopped ship left its tmp bundle"
    );
    assert_eq!(hybrid.fake.put_count(), 0);
    assert_eq!(hybrid.fake.current_bytes(HISTORY_BUNDLE_KEY), None);
    assert_eq!(oracle.resolve("HEAD"), Some(seeded_head));
    assert!(
        !close_thread.is_finished(),
        "close returned before the stopped ship's worker job ended"
    );
    assert!(captured(&capture.capture).contains(&(
        STOPPED_SHIP_WARNING.to_owned(),
        "git bundle create failed (exit -1): git bundle interrupted while completing the invocation".to_owned()
    )));

    stopped_release.release();
    closed
        .recv_timeout(FIXTURE_WAIT)
        .expect("close returned once the ship worker ended")
        .unwrap();
    close_thread.join().unwrap();
    assert_eq!(capture.count(STOPPED_SHIP_WARNING), 1);
    assert_eq!(capture.count(SECOND_GRACE_WARNING), 0);
    // The final flush is the second `bundle create` and the only upload.
    assert_eq!(stand_in.bundle_creates(), 2);
    assert!(stand_in.groups_ended());
    assert_eq!(hybrid.fake.put_count(), 1);
    let shipped = harness.tmp_dir.join("shipped.bundle");
    assert!(hybrid.store.fetch_history_bundle_to(&shipped).unwrap());
    assert!(bundle_verifies(&hybrid.mirror_root, &shipped));
}

/// An alarm with nothing to schedule whose close fails, counting the attempts.
#[derive(Default)]
struct FailingCloseAlarm {
    closes: AtomicUsize,
}

impl Alarm for FailingCloseAlarm {
    fn after(&self, _: i64, _: AlarmAction) -> Result<(), BoxError> {
        Ok(())
    }

    fn close(&self) -> Result<(), BoxError> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        Err("g4 alarm close failure".into())
    }
}

/// Shortens the first real wait, with an optional hold after each job.
struct HeldWorker {
    inner: ShipThread,
    release: Option<Arc<Latch>>,
    first_wait_started: AtomicBool,
    first_wait_expired: AtomicBool,
}

impl HeldWorker {
    fn new(release: Option<Arc<Latch>>) -> Self {
        Self {
            inner: ShipThread::new(),
            release,
            first_wait_started: AtomicBool::new(false),
            first_wait_expired: AtomicBool::new(false),
        }
    }
}

impl ShipDispatcher for HeldWorker {
    fn submit(&self, job: ShipJob) -> Result<(), ShipRejected> {
        let release = self.release.clone();
        self.inner.submit(Box::new(move || {
            job();
            if let Some(release) = release {
                let _ = release.wait(HOLD_BOUND);
            }
        }))
    }

    fn shutdown(&self) {
        self.inner.shutdown();
    }

    fn await_termination(&self, timeout: Duration) -> bool {
        if self.first_wait_started.swap(true, Ordering::SeqCst) {
            return self.inner.await_termination(timeout);
        }
        assert_eq!(timeout, DR_GRACE);
        let ended = self.inner.await_termination(SHORT_GRACE);
        self.first_wait_expired.store(!ended, Ordering::SeqCst);
        ended
    }

    fn join(&self) -> Result<(), BoxError> {
        self.inner.join()
    }
}

// Partial. The JVM test's ship executor had no job; here the worker runs one and then stays alive, apart from the ship
// lock, until close's first grace warning, so the upload's checks observe the final flush waiting for the worker's
// end. The final flush's upload fails, which only warns, so the alarm's failure stays close's primary. The JVM test's
// `Error` primary, its identity checks and its second pass, where both failures were one object, are not applicable:
// a final flush failure never enters close's result, and a Rust failure has no identity to compare.
#[test]
fn g4_final_ship_error_retains_a_distinct_alarm_failure_without_self_suppression() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let data_dir = harness
        .git_home_dir
        .parent()
        .expect("git-home sits in the DATA_DIR")
        .to_owned();
    let locks = GitRepoLocks::default();
    provider_for(
        GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir),
        &hybrid,
        &harness.git_home_dir,
    )
    .with_repo_write_lock(locks.clone())
    .commit(&path("g4-final-ship.md"), b"g4 final ship\n", None, None)
    .unwrap();

    let stand_in = Arc::new(StandIn::install(false));
    let worker_release = Arc::new(Latch::default());
    let _release = ReleaseOnDrop(Arc::clone(&worker_release));
    let capture = WatchedCapture::new(vec![Watch {
        thread: CLOSE_THREAD,
        text: FIRST_GRACE_WARNING,
        seen: Arc::clone(&worker_release),
        hold: None,
    }]);
    let _default = capture.install();
    let worker = Arc::new(HeldWorker::new(Some(Arc::clone(&worker_release))));
    let (ran, job_ran) = mpsc::channel();
    worker
        .submit(Box::new(move || ran.send(()).unwrap()))
        .unwrap();
    job_ran
        .recv_timeout(FIXTURE_WAIT)
        .expect("the worker ran its last job");

    let bundle_path = harness.tmp_dir.join("history.bundle");
    let upload_entries = Arc::new(AtomicUsize::new(0));
    let bundle_present_at_upload = Arc::new(AtomicBool::new(false));
    let creates_at_upload = Arc::new(AtomicUsize::new(0));
    let groups_ended_at_upload = Arc::new(AtomicBool::new(false));
    let worker_ended_at_upload = Arc::new(AtomicBool::new(false));
    hybrid.fake.set_on_network_op({
        let (entries, bundle_present, creates, groups_ended, worker_ended) = (
            Arc::clone(&upload_entries),
            Arc::clone(&bundle_present_at_upload),
            Arc::clone(&creates_at_upload),
            Arc::clone(&groups_ended_at_upload),
            Arc::clone(&worker_ended_at_upload),
        );
        let (stand_in, worker, bundle_path) = (
            Arc::clone(&stand_in),
            Arc::clone(&worker),
            bundle_path.clone(),
        );
        move || {
            if entries.fetch_add(1, Ordering::SeqCst) == 0 {
                bundle_present.store(
                    fs::metadata(&bundle_path)
                        .is_ok_and(|bundle| bundle.is_file() && bundle.len() > 0),
                    Ordering::SeqCst,
                );
                creates.store(stand_in.bundle_creates(), Ordering::SeqCst);
                groups_ended.store(stand_in.groups_ended(), Ordering::SeqCst);
                worker_ended.store(
                    worker.inner.await_termination(Duration::ZERO),
                    Ordering::SeqCst,
                );
                panic!("g4 final ship failure");
            }
        }
    });
    let alarm = Arc::new(FailingCloseAlarm::default());
    let dr = Arc::new(
        GitBundleDr::new(GitBundleDrPorts {
            locks,
            ..bundle_dr_ports(stand_in.executor(&hybrid, &harness), &hybrid, &harness)
        })
        .unwrap()
        .with_alarm(Arc::clone(&alarm) as Arc<dyn Alarm>)
        .with_ship_dispatcher(Arc::clone(&worker) as Arc<dyn ShipDispatcher>),
    );

    let (close_thread, closed) = start_close(&dr, &capture);
    let failure = closed
        .recv_timeout(SHORT_GRACE + FIXTURE_WAIT)
        .expect("close returned once the ship worker ended")
        .unwrap_err();
    close_thread.join().unwrap();

    assert_eq!(alarm.closes.load(Ordering::SeqCst), 1);
    assert!(worker.first_wait_expired.load(Ordering::SeqCst));
    assert_eq!(upload_entries.load(Ordering::SeqCst), 1);
    assert!(bundle_present_at_upload.load(Ordering::SeqCst));
    assert_eq!(
        creates_at_upload.load(Ordering::SeqCst),
        1,
        "the final bundle create was not the only one recorded at the upload"
    );
    assert!(
        groups_ended_at_upload.load(Ordering::SeqCst),
        "a recorded git process group, the final bundle create's included, was alive at the upload"
    );
    assert!(
        worker_ended_at_upload.load(Ordering::SeqCst),
        "the ship worker was alive at the upload"
    );
    assert_eq!(failure.primary().to_string(), "g4 alarm close failure");
    assert!(
        failure.secondaries().is_empty(),
        "{:?}",
        failure.secondaries()
    );
    assert!(!bundle_path.exists());
    assert_eq!(hybrid.fake.current_bytes(HISTORY_BUNDLE_KEY), None);
    assert_eq!(capture.count(FIRST_GRACE_WARNING), 1);
    assert_eq!(capture.count(SECOND_GRACE_WARNING), 0);
    assert!(captured(&capture.capture).contains(&(
        "graceful-shutdown bundle ship failed (g4 final ship failure); the DR bundle stays as of the last successful ship"
            .to_owned(),
        "g4 final ship failure".to_owned()
    )));

    drop(harness);
    assert!(!data_dir.exists());
}

#[test]
fn hole_b_concurrent_ships_and_a_close_flush_racing_them_never_corrupt_the_shipped_bundle() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let provider = provider_for(exec.clone(), &hybrid, &harness.git_home_dir);
    for i in 0..5 {
        provider
            .commit(
                &path(&format!("f{i}.md")),
                format!("v{i}").as_bytes(),
                None,
                None,
            )
            .unwrap();
    }
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    // Every ship and close outcome is ignored: only the shipped bundle is the assertion.
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let _ = bundle_dr.ship();
            });
        }
        scope.spawn(|| {
            let _ = bundle_dr.close();
        });
    });

    let verify_target = harness.tmp_dir.join("verify.bundle");
    assert!(
        hybrid
            .store
            .fetch_history_bundle_to(&verify_target)
            .unwrap()
    );
    assert!(bundle_verifies(&hybrid.mirror_root, &verify_target));
}

/// The bundle DR, the plumbing and the history provider: every commit and ref change goes through them, so they must
/// use only the plumbing recipe.
const PORCELAIN_FREE: [&str; 3] = [
    "plainbase-git/src/git_bundle_dr.rs",
    "plainbase-git/src/git_cli_history_provider.rs",
    "plainbase-git/src/git_plumbing.rs",
];

static PORCELAIN_INVOCATION: LazyLock<Regex> = LazyLock::new(|| argv_starting_with("add|commit"));

/// The start of an argv list (`[`, `&[` or `vec![`, each element a literal or an `OsStr::new` of one) whose first
/// element is one of `subcommands`. The closing quote is part of the match, so `commit-tree` and `--add` never match,
/// and the first element may sit on its own line, as rustfmt lays out a long array.
fn argv_starting_with(subcommands: &str) -> Regex {
    Regex::new(&format!(r#"\[\s*(?:OsStr::new\(\s*)?"(?:{subcommands})""#)).unwrap()
}

/// Each porcelain argv start in `text`'s production code, comments stripped.
fn porcelain_invocations(text: &str) -> Vec<String> {
    PORCELAIN_INVOCATION
        .find_iter(&source_scan::code(text))
        .map(|found| found.as_str().to_owned())
        .collect()
}

// The JVM test scanned each file's lines; here the whole production text is scanned, because rustfmt puts a long
// array's first element on its own line. A file's test module and comments are not production code.
#[test]
fn git_plumbing_kt_git_bundle_dr_kt_and_git_cli_history_provider_kt_never_invoke_porcelain_git_add_or_git_commit()
 {
    let mut controls: Vec<(usize, &str, String)> = Vec::new();
    for line in PORCELAIN_CONTROLS.split('\n') {
        if let Some(header) = line.strip_prefix("== ") {
            let (expected, description) = header
                .split_once(' ')
                .unwrap_or_else(|| panic!("bad case header {line:?}"));
            let expected = expected
                .parse()
                .unwrap_or_else(|error| panic!("bad count in {line:?}: {error}"));
            controls.push((expected, description, String::new()));
        } else if let Some((_, _, text)) = controls.last_mut() {
            text.push_str(line);
            text.push('\n');
        }
    }
    assert_eq!(controls.len(), 7);
    for (expected, description, text) in &controls {
        assert_eq!(
            porcelain_invocations(text).len(),
            *expected,
            "{description}"
        );
    }

    let files: Vec<source_scan::SourceFile> = source_scan::production_files()
        .into_iter()
        .filter(|file| PORCELAIN_FREE.contains(&file.path.as_str()))
        .collect();
    assert_eq!(
        files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        PORCELAIN_FREE
    );
    // The scan sees real argv lists in each file, so a porcelain one could not slip past unread.
    let any_argv = argv_starting_with("[a-z][a-z-]*");
    for file in &files {
        assert!(
            any_argv.is_match(&source_scan::code(&file.text)),
            "{}",
            file.path
        );
    }
    let violations: Vec<String> = files
        .iter()
        .flat_map(|file| {
            porcelain_invocations(&file.text)
                .into_iter()
                .map(move |found| format!("{}: {found}", file.name()))
        })
        .collect();
    assert!(violations.is_empty(), "{violations:?}");
}
