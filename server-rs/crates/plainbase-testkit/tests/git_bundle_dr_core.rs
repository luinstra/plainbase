//! Ports of the bundle DR tests over a real git and the hybrid object fixture, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitBundleDrGitStateTest.kt` and `GitBundleDrShipTest.kt`, with
//! Rust-only tests for the restore fetch's panic path, a failing reconcile resolver, the reconcile's ship, close
//! joining a running scheduled ship, an alarm action that runs after close, refused alarm schedules, and a failed ship
//! whose log subscriber panics.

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

use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::service::{Alarm, AlarmAction};
use plainbase_git::{
    GitBundleDr, GitBundleDrError, GitBundleDrPorts, GitExecutor, GitRepoLocks, GitState,
    RepoPathError, SHIP_COMMIT_THRESHOLD, SHIP_MAX_LATENCY_MILLIS, ShipDispatcher, ShipJob,
    ShipRejected, ShipThread,
};
use tracing::Level;

use fake_object_store::FakeObjectStore;
use git_dr::{bundle_dr_for, bundle_dr_ports, provider_for};
use git_oracle::GitOracle;
use git_repo::DataDirHarness;
use hybrid_fixture::HybridFixture;
use log_capture::LogCapture;

const DUBIOUS_OWNERSHIP_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_bundle_dr_core/dubious-ownership-git.sh"
));

const UNREADABLE_MIRROR_REFUSAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_bundle_dr_core/unreadable-mirror-refusal.txt"
));

fn path(value: &str) -> TreePath {
    TreePath::require(value).unwrap()
}

fn temp_dir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
}

/// Writes an executable fake `git` in `dir`.
fn install_fake_git(dir: &Path, script: &str) -> PathBuf {
    let fake_git = dir.join("fake-git-bundledr.sh");
    git_repo::install_script(&fake_git, script);
    fake_git
}

/// Raw hermetic git in `root`, for what the oracle does not read: the worktree's status and a bundle file's heads.
fn raw_git(root: &Path, args: &[&OsStr]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
    kt::decode_to_string(&output.stdout)
}

fn porcelain_status(root: &Path) -> String {
    raw_git(root, &[OsStr::new("status"), OsStr::new("--porcelain")])
}

/// Commits `files` in order in a fresh source repository, bundles every ref and puts the bundle in the bucket. The
/// source provider's work tree is the mirror and its resolver the path's own value, as the JVM helper call builds it.
fn put_source_bundle(hybrid: &HybridFixture, files: &[(&str, &[u8])]) {
    let source_root = temp_dir("plainbase-bundledr-source");
    let source_home = temp_dir("plainbase-bundledr-source-home");
    let source_exec = GitExecutor::new(source_root.path(), source_home.path());
    let source_provider = provider_for(source_exec.clone(), hybrid, source_home.path())
        .with_repo_path(Arc::new(|path| Ok(path.value())));
    for (name, bytes) in files {
        source_provider
            .commit(&path(name), bytes, None, None)
            .unwrap();
    }
    let source_bundle = source_root.path().join("src.bundle");
    assert!(
        source_exec
            .run(
                &[
                    OsStr::new("bundle"),
                    OsStr::new("create"),
                    source_bundle.as_os_str(),
                    OsStr::new("--all"),
                ],
                &[],
                None,
                None,
            )
            .ok()
    );
    hybrid
        .store
        .put_history_bundle(&fs::read(&source_bundle).unwrap())
        .unwrap();
}

/// One commit in the mirror, so `bundle create` has something to bundle.
fn seed_commit(exec: &GitExecutor, hybrid: &HybridFixture, harness: &DataDirHarness) {
    provider_for(exec.clone(), hybrid, &harness.git_home_dir)
        .commit(&path("seed.md"), b"seed", None, None)
        .unwrap();
}

/// Records every schedule and keeps each accepted action for the test to run; refuses the next `refusals` schedules.
#[derive(Default)]
struct FakeAlarm {
    delays: Mutex<Vec<i64>>,
    actions: Mutex<Vec<Option<AlarmAction>>>,
    refusals: AtomicUsize,
}

impl FakeAlarm {
    fn delays(&self) -> Vec<i64> {
        self.delays.lock().unwrap().clone()
    }

    fn accepted(&self) -> usize {
        self.actions.lock().unwrap().len()
    }

    fn refuse_next(&self, count: usize) {
        self.refusals.store(count, Ordering::SeqCst);
    }

    fn take_action(&self, index: usize) -> AlarmAction {
        self.actions.lock().unwrap()[index]
            .take()
            .expect("each accepted action runs once")
    }
}

impl Alarm for FakeAlarm {
    fn after(
        &self,
        delay_millis: i64,
        action: AlarmAction,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.delays.lock().unwrap().push(delay_millis);
        if self
            .refusals
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            return Err("simulated alarm refusal".into());
        }
        self.actions.lock().unwrap().push(Some(action));
        Ok(())
    }
}

fn bundle_dr_with_alarm(
    exec: GitExecutor,
    hybrid: &HybridFixture,
    harness: &DataDirHarness,
    alarm: &Arc<FakeAlarm>,
) -> GitBundleDr<FakeObjectStore> {
    GitBundleDr::new(bundle_dr_ports(exec, hybrid, harness))
        .unwrap()
        .with_alarm(Arc::clone(alarm) as Arc<dyn Alarm>)
}

/// The production ship worker, counting submitted jobs, reporting when the first one starts and flagging each job's
/// end.
struct RecordingDispatcher {
    inner: ShipThread,
    submitted: AtomicUsize,
    started: Mutex<Option<mpsc::Sender<()>>>,
    finished: Arc<AtomicBool>,
}

impl ShipDispatcher for RecordingDispatcher {
    fn submit(&self, job: ShipJob) -> Result<(), ShipRejected> {
        self.submitted.fetch_add(1, Ordering::SeqCst);
        let started = self.started.lock().unwrap().take();
        let finished = Arc::clone(&self.finished);
        self.inner.submit(Box::new(move || {
            if let Some(started) = started {
                started.send(()).unwrap();
            }
            job();
            finished.store(true, Ordering::SeqCst);
        }))
    }

    fn shutdown(&self) {
        self.inner.shutdown();
    }

    fn await_termination(&self, timeout: Duration) -> bool {
        self.inner.await_termination(timeout)
    }

    fn join(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.inner.join()
    }
}

/// Each captured event's message and error field, in order.
fn captured(capture: &LogCapture) -> Vec<(String, String)> {
    capture
        .events()
        .iter()
        .map(|event| (event.message.clone(), event.error.clone()))
        .collect()
}

const UNSCHEDULED_WARN: &str =
    "could not schedule the next bundle ship; the next commit schedules it again";

#[test]
fn git_state_a_real_genuinely_absent_git_classifies_definitively_incomplete() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    assert!(!hybrid.mirror_root.join(".git").exists());
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);

    assert_eq!(
        bundle_dr_for(exec, &hybrid, &harness).git_state(),
        GitState::DefinitivelyIncomplete
    );
}

#[test]
fn git_state_a_real_complete_repo_an_actual_commit_classifies_complete() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    provider_for(exec.clone(), &hybrid, &harness.git_home_dir)
        .commit(&path("a.md"), b"v1", None, None)
        .unwrap();

    assert_eq!(
        bundle_dr_for(exec, &hybrid, &harness).git_state(),
        GitState::Complete
    );
}

#[test]
fn restore_a_complete_but_unreadable_mirror_dubious_ownership_aborts_the_boot_never_deletes_git_and_never_gets_the_bucket_bundle()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    // A .git IS present.
    fs::create_dir_all(hybrid.mirror_root.join(".git")).unwrap();
    let bin = temp_dir("fake-git-bundledr");
    let fake_git = install_fake_git(bin.path(), DUBIOUS_OWNERSHIP_GIT);
    let exec = GitExecutor::with_options(
        &hybrid.mirror_root,
        &harness.git_home_dir,
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        &fake_git,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    );
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let error = match bundle_dr.restore() {
        Err(GitBundleDrError::MirrorUnreadable(error)) => error,
        other => panic!("expected the unreadable-mirror refusal, got {other:?}"),
    };

    assert!(error.to_string().contains("ownership"));
    // Also the whole operator text, which startup prints as its refusal.
    let mirror_root = kt::decode_to_string(hybrid.mirror_root.as_os_str().as_encoded_bytes());
    assert_eq!(
        error.to_string(),
        UNREADABLE_MIRROR_REFUSAL
            .strip_suffix('\n')
            .unwrap()
            .replace("{mirror_root}", &mirror_root)
    );
    // Never deleted.
    assert!(hybrid.mirror_root.join(".git").exists());
    // Never even reached the bucket GET.
    assert_eq!(hybrid.fake.get_count(), 0);
}

#[test]
fn hole_a_blocking_4_reconcile_force_removes_a_tip_file_absent_from_authority_incl_a_leading_dash_hostile_name_and_blocking_3_the_live_index_matches_the_new_tip_afterward()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    // The bundle's tip has TWO files, one with a HOSTILE leading-dash name: the argument-injection surface
    // `update-index --force-remove` must not misread as a flag.
    put_source_bundle(
        &hybrid,
        &[
            ("keep.md", b"keep me"),
            ("--stdin.md", b"remove me (hostile leading-dash name)"),
        ],
    );

    // The authority (bucket and mirror) has ONLY "keep.md"; "--stdin.md" is absent, so the reconcile must force-remove
    // it from the recovered tip.
    hybrid.seed_existing(&path("keep.md"), b"keep me").unwrap();

    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let restored = bundle_dr.restore().unwrap();
    assert!(restored.is_restored());

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    // The hostile-named file is gone from the recovered tree, which proves the `--` separator: without it,
    // `update-index --force-remove --stdin.md` silently misreads as the `--stdin` flag and never removes the entry.
    let oracle = GitOracle::open(&hybrid.mirror_root);
    assert_eq!(oracle.tree_paths(&oracle.commit("HEAD")), ["keep.md"]);

    // The live index was resynced after the reconcile's ref mutation, so `git status` shows no phantom differences.
    assert_eq!(kt::trim(&porcelain_status(&hybrid.mirror_root)), "");
}

// Not in the Kotlin suite: the restore fetch contains a panic as it contains an error. The stale tmp bundle is
// deleted, the boot refusal carries the panic's text, and no repo is initialized.
#[test]
fn a_panicking_bundle_fetch_deletes_the_tmp_bundle_and_refuses_the_boot_with_the_panic_text() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    fs::create_dir_all(&harness.tmp_dir).unwrap();
    let tmp_bundle = harness.tmp_dir.join("history.bundle");
    fs::write(&tmp_bundle, b"stale bundle bytes").unwrap();
    hybrid
        .fake
        .set_on_network_op(|| panic!("simulated transport panic"));
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);

    let refusal = match bundle_dr_for(exec, &hybrid, &harness).restore() {
        Err(GitBundleDrError::BootRefusal(refusal)) => refusal,
        other => panic!("expected the object-storage boot refusal, got {other:?}"),
    };

    assert_eq!(
        refusal.message(),
        "object storage self-check failed: simulated transport panic. Check the endpoint, bucket, credentials, and \
         this host's clock (SigV4); never disable certificate validation to fix this."
    );
    assert!(!tmp_bundle.exists());
    assert!(!hybrid.mirror_root.join(".git").exists());
}

// Not in the Kotlin suite: a reconcile whose repo path resolver cannot answer propagates that failure. The temp index
// is deleted, HEAD does not move and the restore-pending sentinel stays, so the next boot owes the reconcile again.
#[test]
fn a_failing_reconcile_resolver_propagates_with_the_temp_index_deleted_and_the_sentinel_kept() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    provider_for(exec.clone(), &hybrid, &harness.git_home_dir)
        .commit(&path("keep.md"), b"keep me", None, None)
        .unwrap();
    let oracle = GitOracle::open(&hybrid.mirror_root);
    let head = oracle.resolve("HEAD").unwrap();
    hybrid.seed_existing(&path("keep.md"), b"keep me").unwrap();
    // A complete .git with the sentinel present: a crash landed between a restore and its reconcile.
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = Arc::new(
        GitBundleDr::new(GitBundleDrPorts {
            repo_path: Arc::new(|_| {
                Err(RepoPathError::new("object history callbacks are not armed"))
            }),
            ..bundle_dr_ports(exec, &hybrid, &harness)
        })
        .unwrap(),
    );
    let restored = bundle_dr.restore().unwrap();
    assert_eq!(restored.tip(), Some(head.as_str()));
    hybrid.hydrate(true).unwrap();

    let failure = match bundle_dr.reconcile_boot_commit(&restored) {
        Err(GitBundleDrError::RepoPath(failure)) => failure,
        other => panic!("expected the resolver failure, got {other:?}"),
    };

    assert_eq!(
        failure.to_string(),
        "object history callbacks are not armed"
    );
    assert!(harness.sentinel_path.exists());
    assert_eq!(oracle.resolve("HEAD"), Some(head));
    let temp_indexes: Vec<_> = fs::read_dir(&harness.git_home_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.as_encoded_bytes().starts_with(b"idx-"))
        .collect();
    assert!(
        temp_indexes.is_empty(),
        "temp indexes left: {temp_indexes:?}"
    );
}

#[test]
fn cadence_record_commit_ships_on_the_first_commit_defers_2_19_ships_at_the_20_commit_threshold_resetting_the_pending_alarm_and_the_300s_debounce_alarm_path_never_throws()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let alarm = Arc::new(FakeAlarm::default());
    let bundle_dr = Arc::new(bundle_dr_with_alarm(
        exec.clone(),
        &hybrid,
        &harness,
        &alarm,
    ));
    // An unborn repo cannot `bundle create`.
    seed_commit(&exec, &hybrid, &harness);

    // The FIRST-EVER commit of this process ships immediately: no alarm armed.
    assert!(bundle_dr.record_commit());
    assert!(alarm.delays().is_empty());
    // Marks the DR as having shipped, as the real per-save wiring would.
    bundle_dr.ship_best_effort();

    // Commits 2 to 19 defer, arming exactly ONE debounce alarm, never re-armed while it is pending.
    for _ in 0..18 {
        assert!(!bundle_dr.record_commit());
    }
    assert_eq!(alarm.delays(), [SHIP_MAX_LATENCY_MILLIS]);
    assert_eq!(alarm.accepted(), 1);
    // The 19th deferred commit: still armed, no re-arm. The JVM test compared the stored action's identity; one
    // schedule in all says the same.
    assert!(!bundle_dr.record_commit());
    assert_eq!(alarm.delays().len(), 1);

    // The 20th commit crosses the threshold and ships NOW, whatever alarm is pending.
    assert!(bundle_dr.record_commit());
    bundle_dr.ship_best_effort();

    // The 300 s debounce alarm firing later (a redundant, harmless extra ship, since there is no cancel) must not panic.
    alarm.take_action(0)();
    // Joins the extra ship that action dispatched before the fixture is removed.
    bundle_dr.close().unwrap();
}

// Not in the Kotlin suite: a reconcile that lands a commit ships the refreshed bundle on the calling thread before it
// returns, and says so at INFO. The bucket's bundle then names the reconcile commit.
#[test]
fn a_landed_reconcile_commit_ships_the_refreshed_bundle_before_reconcile_returns() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    put_source_bundle(&hybrid, &[("keep.md", b"keep me"), ("drop.md", b"drop me")]);
    hybrid.seed_existing(&path("keep.md"), b"keep me").unwrap();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);
    let restored = bundle_dr.restore().unwrap();
    hybrid.hydrate(true).unwrap();
    assert!(hybrid.fake.file_put_timeouts().is_empty());

    let capture = LogCapture::new(Level::INFO, None);
    tracing::subscriber::with_default(capture.clone(), || {
        bundle_dr.reconcile_boot_commit(&restored)
    })
    .unwrap();

    // Exactly one streamed bundle upload, finished before the reconcile returned.
    assert_eq!(hybrid.fake.file_put_timeouts().len(), 1);
    let oracle = GitOracle::open(&hybrid.mirror_root);
    let head = oracle.commit("HEAD");
    assert_eq!(head.message, b"reconcile: bucket state at boot\n");
    let shipped = harness.tmp_dir.join("shipped.bundle");
    assert!(hybrid.store.fetch_history_bundle_to(&shipped).unwrap());
    let heads = raw_git(
        &hybrid.mirror_root,
        &[
            OsStr::new("bundle"),
            OsStr::new("list-heads"),
            shipped.as_os_str(),
        ],
    );
    assert!(heads.contains(&head.id), "{heads}");
    assert!(
        captured(&capture).iter().any(|(message, _)| message
            == "boot reconcile committed; shipping the refreshed DR bundle synchronously before serving (a slow upload here is not a hang)"),
        "{:?}",
        captured(&capture)
    );
}

// Not in the Kotlin suite: close waits for a scheduled ship already running on the ship worker, and once closed a
// commit dispatches nothing.
#[test]
fn close_joins_an_in_flight_scheduled_ship_and_a_later_commit_is_not_dispatched() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let locks = GitRepoLocks::default();
    let (started, ship_started) = mpsc::channel();
    let dispatcher = Arc::new(RecordingDispatcher {
        inner: ShipThread::new(),
        submitted: AtomicUsize::new(0),
        started: Mutex::new(Some(started)),
        finished: Arc::new(AtomicBool::new(false)),
    });
    let bundle_dr = Arc::new(
        GitBundleDr::new(GitBundleDrPorts {
            locks: locks.clone(),
            ..bundle_dr_ports(exec, &hybrid, &harness)
        })
        .unwrap()
        .with_ship_dispatcher(Arc::clone(&dispatcher) as Arc<dyn ShipDispatcher>),
    );
    // Holding the ship lock keeps the scheduled ship from finishing.
    let held_ship = locks.lock_ship();
    bundle_dr.on_commit_async();
    ship_started.recv_timeout(Duration::from_secs(10)).unwrap();

    let (closed, close_returned) = mpsc::channel();
    let closer = {
        let bundle_dr = Arc::clone(&bundle_dr);
        thread::spawn(move || {
            let result = bundle_dr.close();
            closed.send(()).unwrap();
            result
        })
    };
    assert_eq!(
        close_returned.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout),
        "close returned while the scheduled ship was still running"
    );
    assert!(!dispatcher.finished.load(Ordering::SeqCst));
    drop(held_ship);
    closer.join().unwrap().unwrap();
    assert!(dispatcher.finished.load(Ordering::SeqCst));

    // Enough commits to reach the threshold, which an open DR would ship at.
    for _ in 0..SHIP_COMMIT_THRESHOLD {
        bundle_dr.on_commit_async();
    }
    assert_eq!(dispatcher.submitted.load(Ordering::SeqCst), 1);
    assert!(!bundle_dr.record_commit());
}

// Not in the Kotlin suite: a debounce action that runs after close, as an alarm can fire late, dispatches no ship.
#[test]
fn an_alarm_action_that_runs_after_close_dispatches_no_ship() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let alarm = Arc::new(FakeAlarm::default());
    let dispatcher = Arc::new(RecordingDispatcher {
        inner: ShipThread::new(),
        submitted: AtomicUsize::new(0),
        started: Mutex::new(None),
        finished: Arc::new(AtomicBool::new(false)),
    });
    let bundle_dr = Arc::new(
        bundle_dr_with_alarm(exec, &hybrid, &harness, &alarm)
            .with_ship_dispatcher(Arc::clone(&dispatcher) as Arc<dyn ShipDispatcher>),
    );
    assert!(bundle_dr.record_commit());
    bundle_dr.ship_best_effort();
    // The second commit arms the debounce.
    assert!(!bundle_dr.record_commit());
    assert_eq!(alarm.accepted(), 1);

    bundle_dr.close().unwrap();
    alarm.take_action(0)();

    assert_eq!(dispatcher.submitted.load(Ordering::SeqCst), 0);
}

/// Panics on any warning or error, as a broken log subscriber might.
struct PanickingSubscriber {
    // A second registered subscriber: with only one, tracing caches a callsite as off when another test thread reaches
    // it first.
    _peer: tracing::Dispatch,
}

impl tracing::Subscriber for PanickingSubscriber {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        panic!("log subscriber panicked");
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

// Not in the Kotlin suite: a failed ship whose warning panics in the log subscriber still releases its reservation and
// arms its retry, so the cadence cannot wedge with a ship reserved forever.
#[test]
fn a_panicking_log_subscriber_on_a_failed_ship_still_releases_the_reservation_and_arms_the_retry() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    // No commit: `bundle create` fails, so the ship logs its failure.
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let alarm = Arc::new(FakeAlarm::default());
    let bundle_dr = Arc::new(bundle_dr_with_alarm(exec, &hybrid, &harness, &alarm));
    let subscriber = PanickingSubscriber {
        _peer: tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
    };

    let shipped = tracing::subscriber::with_default(subscriber, || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bundle_dr.ship_best_effort()
        }))
    });

    assert!(
        shipped.is_err(),
        "the failure warning reached the subscriber"
    );
    assert_eq!(alarm.accepted(), 1);
    // The reservation is free: the first commit is due at once.
    assert!(bundle_dr.record_commit());
}

// Not in the Kotlin suite: a commit whose debounce schedule the alarm refuses leaves the cadence disarmed and logs it,
// so the next commit schedules again. The JVM server stayed armed and scheduled nothing.
#[test]
fn a_refused_debounce_schedule_on_a_commit_disarms_and_logs_so_the_next_commit_schedules_again() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let alarm = Arc::new(FakeAlarm::default());
    let capture = LogCapture::new(Level::WARN, None);
    tracing::subscriber::with_default(capture.clone(), || {
        let bundle_dr = Arc::new(bundle_dr_with_alarm(exec, &hybrid, &harness, &alarm));
        assert!(bundle_dr.record_commit());
        bundle_dr.ship_best_effort();

        alarm.refuse_next(1);
        assert!(!bundle_dr.record_commit());
        assert!(!bundle_dr.record_commit());
    });

    assert_eq!(alarm.delays().len(), 2);
    assert_eq!(alarm.accepted(), 1);
    assert_eq!(
        captured(&capture),
        [(
            UNSCHEDULED_WARN.to_owned(),
            "simulated alarm refusal".to_owned()
        )]
    );
}

// Not in the Kotlin suite: after a refused dispatch releases the reservation, a refused retry schedule leaves the
// cadence disarmed and logs it, so the next commit schedules again.
#[test]
fn a_refused_retry_schedule_after_a_rejected_dispatch_disarms_and_logs_so_the_next_commit_schedules_again()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let alarm = Arc::new(FakeAlarm::default());
    let dispatcher = Arc::new(ShipThread::new());
    dispatcher.shutdown();
    let capture = LogCapture::new(Level::WARN, None);
    tracing::subscriber::with_default(capture.clone(), || {
        let bundle_dr = Arc::new(
            bundle_dr_with_alarm(exec, &hybrid, &harness, &alarm)
                .with_ship_dispatcher(Arc::clone(&dispatcher) as Arc<dyn ShipDispatcher>),
        );
        alarm.refuse_next(1);
        // The first commit is due at once; its dispatch is rejected and the retry schedule refused.
        bundle_dr.on_commit_async();
        bundle_dr.on_commit_async();
    });

    assert_eq!(alarm.delays().len(), 2);
    assert_eq!(alarm.accepted(), 1);
    assert_eq!(
        captured(&capture),
        [
            (
                "bundle ship dispatch rejected (shutting down?); the graceful-shutdown flush covers the latest state"
                    .to_owned(),
                "the bundle ship thread is shut down".to_owned()
            ),
            (
                UNSCHEDULED_WARN.to_owned(),
                "simulated alarm refusal".to_owned()
            ),
        ]
    );
}

// Not in the Kotlin suite: a failed ship whose retry schedule the alarm refuses leaves the cadence disarmed and logs it,
// so the next commit schedules again; and a debounce action accepted before the refusal still ships when it runs.
#[test]
fn a_refused_retry_schedule_after_a_failed_ship_disarms_and_logs_and_an_earlier_debounce_action_still_ships()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let alarm = Arc::new(FakeAlarm::default());
    let capture = LogCapture::new(Level::WARN, None);
    tracing::subscriber::with_default(capture.clone(), || {
        let ship_thread = Arc::new(ShipThread::new());
        let bundle_dr = Arc::new(
            bundle_dr_with_alarm(exec, &hybrid, &harness, &alarm)
                .with_ship_dispatcher(Arc::clone(&ship_thread) as Arc<dyn ShipDispatcher>),
        );
        assert!(bundle_dr.record_commit());
        bundle_dr.ship_best_effort();
        // The second commit arms the debounce; the 20th ships at the threshold.
        for _ in 0..19 {
            assert!(!bundle_dr.record_commit());
        }
        assert!(bundle_dr.record_commit());

        hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);
        alarm.refuse_next(1);
        bundle_dr.ship_best_effort();
        assert!(!bundle_dr.record_commit());
        assert_eq!(alarm.delays().len(), 3);
        assert_eq!(alarm.accepted(), 2);

        hybrid.fake.connect_refusal.store(false, Ordering::SeqCst);
        let uploads = hybrid.fake.file_put_timeouts().len();
        alarm.take_action(0)();
        // Joined through the worker itself, so the count holds whatever else close comes to do.
        ship_thread.shutdown();
        ship_thread.join().unwrap();
        assert_eq!(hybrid.fake.file_put_timeouts().len(), uploads + 1);
        bundle_dr.close().unwrap();
    });

    let events = captured(&capture);
    assert_eq!(
        events
            .iter()
            .map(|(message, _)| message.as_str())
            .collect::<Vec<_>>(),
        [
            "bundle ship failed (simulated connection refusal); the next commit or cadence tick retries",
            UNSCHEDULED_WARN,
        ]
    );
    assert_eq!(events[1].1, "simulated alarm refusal");
}
