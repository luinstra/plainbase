//! The bundle DR ship and its lifecycle over a real git and the hybrid object fixture, including an ordinary transfer
//! failure, a panicking ship, the per-save hook under `repo_write`, a reconcile against a tip file still on disk, and a
//! stale bundle lock file.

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
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_domain::service::{Alarm, RootStoreError};
use plainbase_git::{
    GitBundleDr, GitBundleDrError, GitBundleDrPorts, GitExecutor, GitRepoLocks, Restored,
    SHIP_MAX_LATENCY_MILLIS, ShipDispatcher, ShipJob, ShipRejected, ShipThread,
};
use plainbase_objectstore::ObjectHydrateError;
use plainbase_testkit::ManualAlarm;
use tracing::Level;

use fake_object_store::FakeObjectStore;
use git_dr::{
    bundle_dr_for, bundle_dr_ports, path, provider_for, raw_git_command, seed_commit, temp_dir,
};
use git_oracle::{GitOracle, OracleCommit};
use git_repo::{DataDirHarness, executor_running, install_git, utf8};
use hybrid_fixture::HybridFixture;
use log_capture::{LogCapture, captured};

/// Raw hermetic git in `root`, outside the executor under test, for what the oracle does not check: whether the
/// repository or a bundle verifies. True when git exits 0.
fn raw_git_succeeds(root: &Path, args: &[&OsStr]) -> bool {
    raw_git_command(root, args)
        .output()
        .expect("git can be started")
        .status
        .success()
}

fn bundle_dr_with_alarm(
    exec: GitExecutor,
    hybrid: &HybridFixture,
    harness: &DataDirHarness,
    alarm: &Arc<ManualAlarm>,
) -> Arc<GitBundleDr<FakeObjectStore>> {
    Arc::new(
        GitBundleDr::new(bundle_dr_ports(exec, hybrid, harness))
            .unwrap()
            .with_alarm(Arc::clone(alarm) as Arc<dyn Alarm>),
    )
}

/// A ship worker that captures submitted jobs and never runs them and, once shut down, refuses every submit, counting
/// the refused attempts, so a test can prove a reservation was released and tried again.
#[derive(Default)]
struct CapturingDispatcher {
    captured: Mutex<Vec<ShipJob>>,
    rejected_attempts: AtomicUsize,
    down: AtomicBool,
}

impl CapturingDispatcher {
    fn captured_count(&self) -> usize {
        self.captured.lock().unwrap().len()
    }

    fn rejected_attempts(&self) -> usize {
        self.rejected_attempts.load(Ordering::SeqCst)
    }

    fn take_captured(&self) -> Vec<ShipJob> {
        std::mem::take(&mut *self.captured.lock().unwrap())
    }
}

impl ShipDispatcher for CapturingDispatcher {
    fn submit(&self, job: ShipJob) -> Result<(), ShipRejected> {
        if self.down.load(Ordering::SeqCst) {
            self.rejected_attempts.fetch_add(1, Ordering::SeqCst);
            return Err(ShipRejected::new("captured executor is shut down"));
        }
        self.captured.lock().unwrap().push(job);
        Ok(())
    }

    fn shutdown(&self) {
        self.down.store(true, Ordering::SeqCst);
    }

    fn await_termination(&self, _: Duration) -> bool {
        self.down.load(Ordering::SeqCst)
    }

    fn join(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(())
    }
}

/// A bundle DR over a fresh mirror with a capturing ship worker, so the reservation and dispatch logic can be asserted
/// without a real git ship: no captured job runs, so no ship shells out. Afterwards the captured jobs are dropped,
/// outside the worker's lock: each holds the DR, which holds the worker.
fn with_lifecycle_harness(
    block: impl FnOnce(&Arc<GitBundleDr<FakeObjectStore>>, &CapturingDispatcher),
) {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let dispatcher = Arc::new(CapturingDispatcher::default());
    let bundle_dr = Arc::new(
        GitBundleDr::new(bundle_dr_ports(exec, &hybrid, &harness))
            .unwrap()
            .with_ship_dispatcher(Arc::clone(&dispatcher) as Arc<dyn ShipDispatcher>),
    );
    block(&bundle_dr, &dispatcher);
    drop(dispatcher.take_captured());
}

const RACE_WAIT: Duration = Duration::from_secs(10);

fn wait_for_race(mut reached: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + RACE_WAIT;
    while !reached() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

#[test]
fn ship_vs_commit_exclusion_concurrent_commits_and_ships_sharing_one_git_repo_locks_never_corrupt_the_repo_real_git_fsck_not_a_mock()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let locks = GitRepoLocks::default();
    seed_commit(&exec, &hybrid, &harness);

    let stand_in = temp_dir("plainbase-ship-race-git");
    let first_update_ref = stand_in.path().join("first-update-ref");
    let commit_entered = first_update_ref.join("entered");
    let release_commit = stand_in.path().join("release-commit");
    let first_create = stand_in.path().join("first-create");
    let bundle_written = first_create.join("written");
    let release_bundle = stand_in.path().join("release");
    let git_binary = install_git(
        stand_in.path(),
        "first-create-holds-git.sh",
        include_str!("fixtures/git_bundle_dr_lifecycle/first-create-holds-git.sh"),
        &[
            ("groups", utf8(&stand_in.path().join("groups"))),
            ("commit_hold", utf8(&first_update_ref)),
            ("commit_release", utf8(&release_commit)),
            ("hold", utf8(&first_create)),
            ("release", utf8(&release_bundle)),
        ],
    );
    let exec = executor_running(&hybrid.mirror_root, &harness.git_home_dir, git_binary);
    let provider = provider_for(exec.clone(), &hybrid, &harness.git_home_dir)
        .with_repo_write_lock(locks.clone());
    let bundle_dr = GitBundleDr::new(GitBundleDrPorts {
        locks: locks.clone(),
        ..bundle_dr_ports(exec, &hybrid, &harness)
    })
    .unwrap();

    thread::scope(|scope| {
        let commit = scope.spawn(|| provider.commit(&path("race.md"), b"race", None, None));
        let commit_held = wait_for_race(|| commit_entered.is_file());
        let commit_owned_repo_write = locks.repo_write.try_lock().is_err();
        let ships: Vec<_> = (0..4).map(|_| scope.spawn(|| bundle_dr.ship())).collect();

        // A ship reaches its own lock while the provider still owns repo_write.
        let ship_contended = wait_for_race(|| locks.ship.try_lock().is_err());
        let bundle_created_while_commit_held = bundle_written.is_file();
        fs::write(&release_commit, b"").unwrap();
        commit.join().unwrap().unwrap();

        // The first real bundle was written, but its Git invocation remains in flight.
        let bundle_held = wait_for_race(|| bundle_written.is_file());
        let ship_owned_repo_write = locks.repo_write.try_lock().is_err();
        let ship_owned_ship = locks.ship.try_lock().is_err();
        fs::write(&release_bundle, b"").unwrap();
        for ship in ships {
            ship.join().unwrap().unwrap();
        }

        assert!(commit_held, "update-ref did not reach its hold");
        assert!(commit_owned_repo_write, "update-ref did not own repo_write");
        assert!(
            ship_contended,
            "no ship reached the lock held by the commit"
        );
        assert!(
            bundle_held,
            "the first bundle create did not reach its hold"
        );
        assert!(!bundle_created_while_commit_held);
        assert!(
            ship_owned_repo_write,
            "bundle create did not own repo_write"
        );
        assert!(ship_owned_ship, "bundle create did not own the ship lock");
    });

    assert!(raw_git_succeeds(
        &hybrid.mirror_root,
        &[OsStr::new("fsck"), OsStr::new("--no-progress")]
    ));
}

#[test]
fn on_alarm_reserves_and_dispatches_atomically_a_second_on_alarm_while_one_is_reserved_dispatches_no_second_worker()
 {
    with_lifecycle_harness(|bundle_dr, dispatcher| {
        // Nothing is reserved yet, so the first alarm reserves and dispatches exactly one worker, which stays captured.
        bundle_dr.on_alarm();
        assert_eq!(dispatcher.captured_count(), 1);

        // A second alarm while the first is still reserved sees the reservation and dispatches NOTHING. Deciding to
        // dispatch apart from setting the reservation would let a second alarm in between dispatch a duplicate.
        bundle_dr.on_alarm();
        assert_eq!(dispatcher.captured_count(), 1);
    });
}

#[test]
fn a_rejected_dispatch_releases_the_reservation_so_the_cadence_cannot_wedge_with_ship_in_flight_stuck_true()
 {
    with_lifecycle_harness(|bundle_dr, dispatcher| {
        // Every submit is refused from here on.
        dispatcher.shutdown();

        // Reserves, the dispatch is refused, and the reservation is released.
        bundle_dr.on_alarm();
        // Must reserve and attempt again; a reservation stuck in place would make this a silent no-op.
        bundle_dr.on_alarm();

        assert_eq!(dispatcher.rejected_attempts(), 2);
    });
}

#[test]
fn close_drains_and_joins_the_owned_ship_executor_before_returning_no_worker_outlives_close() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    // The production worker, also held here, so a slow marker job can be submitted to it directly.
    let ship_thread = Arc::new(ShipThread::new());
    let bundle_dr = GitBundleDr::new(bundle_dr_ports(exec, &hybrid, &harness))
        .unwrap()
        .with_ship_dispatcher(Arc::clone(&ship_thread) as Arc<dyn ShipDispatcher>);
    let (started, job_started) = mpsc::channel();
    let finished = Arc::new(AtomicBool::new(false));
    // A job already running when close is called. The mirror has no `.git`, so only the drain and join are observed.
    assert!(!hybrid.mirror_root.join(".git").exists());
    {
        let finished = Arc::clone(&finished);
        ship_thread
            .submit(Box::new(move || {
                started.send(()).unwrap();
                thread::sleep(Duration::from_millis(200));
                finished.store(true, Ordering::SeqCst);
            }))
            .unwrap();
    }
    job_started.recv_timeout(Duration::from_secs(5)).unwrap();

    bundle_dr.close().unwrap();

    // Close waited for the running job to end.
    assert!(finished.load(Ordering::SeqCst));
    // The worker is shut down and has ended.
    assert_eq!(
        ship_thread.submit(Box::new(|| {})),
        Err(ShipRejected::new("the bundle ship thread is shut down"))
    );
    assert!(ship_thread.await_termination(Duration::ZERO));
}

// An upload refused with an ordinary transport error schedules one retry and removes the tmp bundle.
#[test]
fn an_ordinary_transfer_failure_re_arms_one_retry_and_deletes_the_tmp_bundle() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let alarm = Arc::new(ManualAlarm::default());
    let bundle_dr = bundle_dr_with_alarm(exec, &hybrid, &harness, &alarm);
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);
    let capture = LogCapture::new(Level::WARN, None);

    tracing::subscriber::with_default(capture.clone(), || bundle_dr.ship_best_effort());

    assert_eq!(alarm.delays(), [SHIP_MAX_LATENCY_MILLIS]);
    assert!(!harness.tmp_dir.join("history.bundle").exists());
    // The bundle was created and its upload refused.
    assert_eq!(hybrid.fake.file_put_timeouts().len(), 1);
    assert_eq!(
        captured(&capture),
        [(
            "bundle ship failed (simulated connection refusal); the next commit or cadence tick retries"
                .to_owned(),
            "simulated connection refusal".to_owned()
        )]
    );
}

// A ship that panics is contained like a failing one. It logs its failure, schedules one
// retry, removes the tmp bundle and releases the reservation.
#[test]
fn a_panicking_ship_releases_the_reservation_and_arms_one_retry() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let alarm = Arc::new(ManualAlarm::default());
    let bundle_dr = bundle_dr_with_alarm(exec, &hybrid, &harness, &alarm);
    hybrid
        .fake
        .set_on_network_op(|| panic!("simulated transport panic"));
    let capture = LogCapture::new(Level::WARN, None);

    tracing::subscriber::with_default(capture.clone(), || bundle_dr.ship_best_effort());

    assert_eq!(
        captured(&capture),
        [(
            "bundle ship failed (simulated transport panic); the next commit or cadence tick retries"
                .to_owned(),
            "simulated transport panic".to_owned()
        )]
    );
    assert_eq!(alarm.delays(), [SHIP_MAX_LATENCY_MILLIS]);
    assert!(!harness.tmp_dir.join("history.bundle").exists());
    // The reservation is free: the first commit is due at once.
    assert!(bundle_dr.record_commit());
}

// The per-save hook runs while the commit still holds `repo_write`, which the ship's
// `bundle create` takes, and the lock is not re-entrant. The hook must hand the ship to the worker and return, never
// wait for it.
#[test]
fn on_commit_async_returns_within_a_bound_while_repo_write_is_held() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let locks = GitRepoLocks::default();
    let ship_thread = Arc::new(ShipThread::new());
    let bundle_dr = Arc::new(
        GitBundleDr::new(GitBundleDrPorts {
            locks: locks.clone(),
            ..bundle_dr_ports(exec, &hybrid, &harness)
        })
        .unwrap()
        .with_ship_dispatcher(Arc::clone(&ship_thread) as Arc<dyn ShipDispatcher>),
    );
    let repo_write = locks.lock_repo_write();
    let (returned, hook_returned) = mpsc::channel();
    let committer = {
        let bundle_dr = Arc::clone(&bundle_dr);
        thread::spawn(move || {
            bundle_dr.on_commit_async();
            returned.send(()).unwrap();
        })
    };

    hook_returned
        .recv_timeout(Duration::from_secs(5))
        .expect("on_commit_async returned while repo_write was held");

    // The dispatched ship cannot reach its upload while the lock is held.
    assert!(hybrid.fake.file_put_timeouts().is_empty());
    drop(repo_write);
    committer.join().unwrap();
    // Joined through the worker itself, so the count holds whatever else close comes to do.
    ship_thread.shutdown();
    ship_thread.join().unwrap();
    assert_eq!(hybrid.fake.file_put_timeouts().len(), 1);
    bundle_dr.close().unwrap();
}

// The reconcile's tree is the authority, never what is present on disk. A tip file the
// mirror still holds on disk, but that the authority leaves out (the bucket listing skips dot-prefixed keys), is
// removed from the new tip, and the file itself is left alone.
#[test]
fn reconcile_removes_a_tip_file_present_on_disk_but_absent_from_the_authority() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let provider = provider_for(exec.clone(), &hybrid, &harness.git_home_dir);
    provider
        .commit(&path("keep.md"), b"keep me", None, None)
        .unwrap();
    provider
        .commit(&path(".hidden.md"), b"hidden", None, None)
        .unwrap();
    let oracle = GitOracle::open(&hybrid.mirror_root);
    assert_eq!(
        oracle.tree_paths(&oracle.commit("HEAD")),
        [".hidden.md", "keep.md"]
    );
    hybrid.seed_existing(&path("keep.md"), b"keep me").unwrap();
    let hidden = hybrid.mirror_root.join(".hidden.md");
    fs::write(&hidden, b"hidden").unwrap();
    // A complete .git with the sentinel present: the reconcile is owed against the current tip.
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);
    let restored = bundle_dr.restore().unwrap();
    assert!(restored.is_restored());
    hybrid.hydrate(true).unwrap();
    assert!(hidden.exists());
    let authority: Vec<_> = hybrid
        .store
        .reconcile_files()
        .unwrap()
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert_eq!(authority, [path("keep.md")]);

    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    let head = oracle.commit("HEAD");
    assert_eq!(head.message, b"reconcile: bucket state at boot\n");
    assert_eq!(oracle.tree_paths(&head), ["keep.md"]);
    assert_eq!(fs::read(&hidden).unwrap(), b"hidden");
}

#[test]
fn reconcile_commits_a_root_folder_sidecar_with_invalid_utf8() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let provider = provider_for(exec.clone(), &hybrid, &harness.git_home_dir);
    provider
        .commit(&path("keep.md"), b"keep me", None, None)
        .unwrap();
    hybrid.seed_existing(&path("keep.md"), b"keep me").unwrap();
    let sidecar = b"title: \xff\n";
    hybrid.fake.seed("_folder.yaml", sidecar);
    let oracle = GitOracle::open(&hybrid.mirror_root);
    assert_eq!(oracle.tree_paths(&oracle.commit("HEAD")), ["keep.md"]);
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);
    let restored = bundle_dr.restore().unwrap();
    assert!(restored.is_restored());
    hybrid.hydrate(true).unwrap();

    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    let head = oracle.commit("HEAD");
    assert_eq!(head.message, b"reconcile: bucket state at boot\n");
    assert_eq!(oracle.tree_paths(&head), ["_folder.yaml", "keep.md"]);
    assert_eq!(
        oracle.blob_bytes(&head, "_folder.yaml").as_deref(),
        Some(sidecar.as_slice())
    );
}

/// Commits `keep.md`, lists it in the bucket and owes a reconcile against that tip.
fn owe_reconcile(
    hybrid: &HybridFixture,
    harness: &DataDirHarness,
) -> (Arc<GitBundleDr<FakeObjectStore>>, Restored) {
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    provider_for(exec.clone(), hybrid, &harness.git_home_dir)
        .commit(&path("keep.md"), b"keep me", None, None)
        .unwrap();
    hybrid.seed_existing(&path("keep.md"), b"keep me").unwrap();
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = bundle_dr_for(exec, hybrid, harness);
    let restored = bundle_dr.restore().unwrap();
    assert!(restored.is_restored());
    (bundle_dr, restored)
}

/// Whether the filesystem folds NFC and NFD names into one entry.
fn folds_nfc_names(dir: &Path) -> bool {
    let probe = dir.join("nfc-probe");
    fs::create_dir(&probe).unwrap();
    fs::create_dir(probe.join("caf\u{e9}")).unwrap();
    match fs::create_dir(probe.join("cafe\u{301}")) {
        Ok(()) => false,
        Err(error) => {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            true
        }
    }
}

/// False, after saying so, where the filesystem folds NFC and NFD names into one entry.
fn keeps_nfc_twins_apart(dir: &Path) -> bool {
    let folds = folds_nfc_names(dir);
    if folds {
        eprintln!("skipping NFC twin assertion: this filesystem folds NFC and NFD directory names");
    }
    !folds
}

fn reconcile_head(hybrid: &HybridFixture) -> (GitOracle, OracleCommit) {
    let oracle = GitOracle::open(&hybrid.mirror_root);
    let head = oracle.commit("HEAD");
    assert_eq!(head.message, b"reconcile: bucket state at boot\n");
    (oracle, head)
}

#[test]
fn a_stale_nfd_orphan_folder_heals_and_its_listed_nfc_twin_reaches_the_reconcile_commit() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let harness = DataDirHarness::new();
    let (bundle_dr, restored) = owe_reconcile(&hybrid, &harness);
    let stale = hybrid.mirror_root.join("cafe\u{301}");
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("old.md"), b"old").unwrap();
    hybrid.fake.seed("caf\u{e9}/new.md", b"new");

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    assert!(!stale.exists());
    let (oracle, head) = reconcile_head(&hybrid);
    assert_eq!(oracle.tree_paths(&head), ["caf\u{e9}/new.md", "keep.md"]);
    assert_eq!(
        oracle.blob_bytes(&head, "caf\u{e9}/new.md").as_deref(),
        Some(b"new".as_slice())
    );
}

#[test]
fn a_stale_nfd_twin_never_supplies_the_bytes_of_a_listed_nfc_file() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let harness = DataDirHarness::new();
    let (bundle_dr, restored) = owe_reconcile(&hybrid, &harness);
    let stale = hybrid.mirror_root.join("cafe\u{301}");
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("b.md"), b"stale").unwrap();
    hybrid.fake.seed("caf\u{e9}/b.md", b"fresh");

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    assert!(!stale.exists());
    assert_no_scan_issues(&hybrid);
    assert_eq!(
        hybrid
            .store
            .read(&path("caf\u{e9}/b.md"))
            .unwrap()
            .as_deref(),
        Some(b"fresh".as_slice())
    );
    let (oracle, head) = reconcile_head(&hybrid);
    assert_eq!(oracle.tree_paths(&head), ["caf\u{e9}/b.md", "keep.md"]);
    assert_eq!(
        oracle.blob_bytes(&head, "caf\u{e9}/b.md").as_deref(),
        Some(b"fresh".as_slice())
    );
}

// Where NFC and NFD name one file, the listed NFC key updates the tip's NFD entry instead of
// adding a twin beside it.
#[test]
fn a_listed_nfc_key_updates_the_tip_entry_it_shares_a_file_with() {
    let hybrid = HybridFixture::default();
    if !folds_nfc_names(hybrid.temp.path()) {
        eprintln!("skipping NFC alias assertion: this filesystem keeps NFC and NFD names apart");
        return;
    }
    let harness = DataDirHarness::new();
    let nfd = hybrid.mirror_root.join("cafe\u{301}");
    fs::create_dir(&nfd).unwrap();
    fs::write(nfd.join("b.md"), b"old").unwrap();
    // The resolver takes on-disk spellings from the latest scan.
    hybrid.mirror.scan().unwrap();
    provider_for(
        GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir),
        &hybrid,
        &harness.git_home_dir,
    )
    .commit(&path("caf\u{e9}/b.md"), b"old", None, None)
    .unwrap();
    let (bundle_dr, restored) = owe_reconcile(&hybrid, &harness);
    let oracle = GitOracle::open(&hybrid.mirror_root);
    assert_eq!(
        oracle.tree_paths(&oracle.commit("HEAD")),
        ["cafe\u{301}/b.md", "keep.md"]
    );
    hybrid.fake.seed("caf\u{e9}/b.md", b"new");

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    let (oracle, head) = reconcile_head(&hybrid);
    assert_eq!(oracle.tree_paths(&head), ["cafe\u{301}/b.md", "keep.md"]);
    assert_eq!(
        oracle.blob_bytes(&head, "cafe\u{301}/b.md").as_deref(),
        Some(b"new".as_slice())
    );
}

#[test]
fn a_commit_under_a_listed_folder_the_scan_has_not_seen_stages_the_listing_spelling() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    hybrid.fake.seed("cafe\u{301}/a.md", b"a");
    // A failed GET keeps the listed folder out of the mirror and the scan.
    hybrid.fake.fail_next_get_for("cafe\u{301}/a.md");
    hybrid.hydrate(false).unwrap();

    provider_for(
        GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir),
        &hybrid,
        &harness.git_home_dir,
    )
    .commit(&path("caf\u{e9}/new.md"), b"new", None, None)
    .unwrap();

    let oracle = GitOracle::open(&hybrid.mirror_root);
    assert_eq!(
        oracle.tree_paths(&oracle.commit("HEAD")),
        ["cafe\u{301}/new.md"]
    );
}

/// Commits `tip` files Git-only, so the mirror starts without them as after a lost mirror, lists
/// `listed` in the bucket and returns the reconcile commit's tree. With `mirror_keeps_tip`, the
/// mirror holds the tip files instead, as stale entries a previous boot left behind.
fn reconcile_tree_after_restore(
    tip: &[&str],
    listed: &[&str],
    mirror_keeps_tip: bool,
) -> Vec<String> {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let provider = provider_for(
        GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir),
        &hybrid,
        &harness.git_home_dir,
    );
    for name in tip {
        provider.commit(&path(name), b"tip", None, None).unwrap();
    }
    let (bundle_dr, restored) = owe_reconcile(&hybrid, &harness);
    for name in tip {
        let file = hybrid.mirror_root.join(name);
        if mirror_keeps_tip {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, b"tip").unwrap();
        } else {
            assert!(!file.exists());
        }
    }
    for name in listed {
        hybrid.fake.seed(name, b"listed");
    }

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    let (oracle, head) = reconcile_head(&hybrid);
    oracle.tree_paths(&head)
}

#[test]
fn reconcile_replaces_a_tip_file_with_a_listed_folder_of_the_same_name() {
    assert_eq!(
        reconcile_tree_after_restore(&["img.png"], &["img.png/x.md"], false),
        ["img.png/x.md", "keep.md"]
    );
}

#[test]
fn reconcile_replaces_a_tip_folder_with_a_listed_file_of_the_same_name() {
    assert_eq!(
        reconcile_tree_after_restore(&["docs/x.md"], &["docs"], false),
        ["docs", "keep.md"]
    );
}

#[test]
fn restore_replaces_a_stale_mirror_file_with_a_listed_folder_of_the_same_name() {
    assert_eq!(
        reconcile_tree_after_restore(&["img.png"], &["img.png/x.md"], true),
        ["img.png/x.md", "keep.md"]
    );
}

#[test]
fn restore_replaces_a_stale_mirror_folder_with_a_listed_file_of_the_same_name() {
    assert_eq!(
        reconcile_tree_after_restore(&["docs/x.md"], &["docs"], true),
        ["docs", "keep.md"]
    );
}

#[test]
fn bucket_absent_nfc_twin_orphans_stay_out_of_the_reconcile_commit() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let harness = DataDirHarness::new();
    let (bundle_dr, restored) = owe_reconcile(&hybrid, &harness);
    for folder in ["caf\u{e9}", "cafe\u{301}"] {
        let dir = hybrid.mirror_root.join(folder);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("x.md"), b"orphan").unwrap();
    }
    hybrid.fake.seed("added.md", b"added");

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    for folder in ["caf\u{e9}", "cafe\u{301}"] {
        assert!(!hybrid.mirror_root.join(folder).exists(), "{folder}");
    }
    assert_no_scan_issues(&hybrid);
    assert_eq!(hybrid.store.read(&path("caf\u{e9}/x.md")).unwrap(), None);
    let (oracle, head) = reconcile_head(&hybrid);
    assert_eq!(oracle.tree_paths(&head), ["added.md", "keep.md"]);
}

#[test]
fn a_dirty_file_hidden_in_the_walks_losing_twin_refuses_the_restore_boot() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let harness = DataDirHarness::new();
    let draft = path("caf\u{e9}/draft.md");
    provider_for(
        GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir),
        &hybrid,
        &harness.git_home_dir,
    )
    .commit(&draft, b"draft", None, None)
    .unwrap();
    let (_bundle_dr, _restored) = owe_reconcile(&hybrid, &harness);
    let composed = hybrid.mirror_root.join("caf\u{e9}");
    let decomposed = hybrid.mirror_root.join("cafe\u{301}");
    fs::create_dir_all(&composed).unwrap();
    fs::write(composed.join("draft.md"), b"draft v2").unwrap();
    hybrid.dirty_paths.lock().unwrap().insert(draft);
    fs::create_dir(&decomposed).unwrap();
    fs::write(decomposed.join("a.md"), b"a").unwrap();
    hybrid.fake.seed("cafe\u{301}/a.md", b"a");

    let failure = hybrid
        .hydrate(true)
        .expect_err("a dirty file in a twin must refuse");

    let ObjectHydrateError::Twins(refusal) = &failure else {
        panic!("expected a twin refusal, got {failure:?}");
    };
    assert!(
        refusal.to_string().contains("'caf\u{e9}/draft.md'"),
        "{refusal}"
    );
    assert_eq!(fs::read(composed.join("draft.md")).unwrap(), b"draft v2");
    assert_eq!(fs::read(decomposed.join("a.md")).unwrap(), b"a");
}

fn assert_no_scan_issues(hybrid: &HybridFixture) {
    let scan = hybrid.store.scan().unwrap();
    assert!(scan.issues.is_empty(), "{:?}", scan.issues);
}

// A live write-ahead mark keeps a file the bucket may not list yet. Git must keep it too.
#[test]
fn reconcile_keeps_a_dirty_marked_file_the_bucket_does_not_list() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let draft = path("draft.md");
    provider_for(
        GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir),
        &hybrid,
        &harness.git_home_dir,
    )
    .commit(&draft, b"draft", None, None)
    .unwrap();
    let (bundle_dr, restored) = owe_reconcile(&hybrid, &harness);
    fs::write(hybrid.mirror_root.join("draft.md"), b"draft v2").unwrap();
    hybrid.dirty_paths.lock().unwrap().insert(draft);
    hybrid.fake.seed("added.md", b"added");

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    let (oracle, head) = reconcile_head(&hybrid);
    assert_eq!(
        oracle.tree_paths(&head),
        ["added.md", "draft.md", "keep.md"]
    );
    assert_eq!(
        oracle.blob_bytes(&head, "draft.md").as_deref(),
        Some(b"draft v2".as_slice())
    );
}

// The walk skips links, so it cannot see a dirty file behind a linked mirror directory. Git
// would then commit that file's deletion, so the reconcile refuses instead.
#[test]
fn reconcile_refuses_a_mirror_link_that_could_hide_a_dirty_file() {
    use std::os::unix::fs::symlink;

    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let draft = path("linked/draft.md");
    provider_for(
        GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir),
        &hybrid,
        &harness.git_home_dir,
    )
    .commit(&draft, b"draft", None, None)
    .unwrap();
    let (bundle_dr, restored) = owe_reconcile(&hybrid, &harness);
    let oracle = GitOracle::open(&hybrid.mirror_root);
    let tip = oracle.resolve("HEAD").unwrap();
    let outside = hybrid.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("draft.md"), b"draft v2").unwrap();
    symlink(&outside, hybrid.mirror_root.join("linked")).unwrap();
    hybrid.dirty_paths.lock().unwrap().insert(draft);
    hybrid.hydrate(true).unwrap();
    let capture = LogCapture::new(Level::WARN, Some("object_content_store"));

    let error = tracing::subscriber::with_default(capture.clone(), || {
        bundle_dr.reconcile_boot_commit(&restored)
    })
    .expect_err("reconcile accepted a mirror holding a link");
    assert!(
        matches!(
            error,
            GitBundleDrError::Store(RootStoreError::IncompleteScan)
        ),
        "{error:?}"
    );
    // Other reconcile refusals return the same error, so the warning pins the cause.
    assert_eq!(
        captured(&capture),
        [(
            "restore reconcile refused: the mirror holds a symbolic link at 'linked'".to_owned(),
            String::new()
        )]
    );
    assert_eq!(oracle.resolve("HEAD").as_deref(), Some(tip.as_str()));
    assert!(bundle_dr.sentinel_present());
}

// Git names are bytes. A tip name that is not UTF-8 must not pass for the listed key its lossy
// decoding spells, or the restore commit keeps an entry the bucket does not list.
#[test]
fn reconcile_drops_a_non_utf8_tip_name_whose_lossy_spelling_is_listed() {
    use std::os::unix::ffi::OsStrExt;

    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let root = hybrid.mirror_root.clone();
    let exec = GitExecutor::new(&root, &harness.git_home_dir);
    provider_for(exec.clone(), &hybrid, &harness.git_home_dir)
        .commit(&path("keep.md"), b"keep me", None, None)
        .unwrap();
    hybrid.seed_existing(&path("keep.md"), b"keep me").unwrap();
    // Plumbing takes the raw name even where a filesystem would refuse it.
    let index = harness.git_home_dir.join("odd-name-index");
    let git = |args: &[&OsStr]| {
        let output = raw_git_command(&root, args)
            .env("GIT_INDEX_FILE", &index)
            .output()
            .expect("git can be started");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let blob = git(&[OsStr::new("rev-parse"), OsStr::new("HEAD:keep.md")]);
    git(&[OsStr::new("read-tree"), OsStr::new("HEAD")]);
    let cacheinfo = [format!("100644,{blob},a").as_bytes(), b"\xff.md"].concat();
    git(&[
        OsStr::new("update-index"),
        OsStr::new("--add"),
        OsStr::new("--cacheinfo"),
        OsStr::from_bytes(&cacheinfo),
    ]);
    let tree = git(&[OsStr::new("write-tree")]);
    let commit = git(&[
        OsStr::new("-c"),
        OsStr::new("user.name=Test"),
        OsStr::new("-c"),
        OsStr::new("user.email=test@example.com"),
        OsStr::new("commit-tree"),
        OsStr::new(&tree),
        OsStr::new("-p"),
        OsStr::new("HEAD"),
        OsStr::new("-m"),
        OsStr::new("odd name"),
    ]);
    git(&[
        OsStr::new("update-ref"),
        OsStr::new("HEAD"),
        OsStr::new(&commit),
    ]);
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);
    let restored = bundle_dr.restore().unwrap();
    assert!(restored.is_restored());
    hybrid.fake.seed("a\u{FFFD}.md", b"listed");

    hybrid.hydrate(true).unwrap();
    bundle_dr.reconcile_boot_commit(&restored).unwrap();

    reconcile_head(&hybrid);
    let listing = raw_git_command(
        &root,
        &[
            OsStr::new("ls-tree"),
            OsStr::new("-r"),
            OsStr::new("-z"),
            OsStr::new("--name-only"),
            OsStr::new("HEAD"),
        ],
    )
    .output()
    .expect("git can be started");
    assert!(listing.status.success(), "{listing:?}");
    assert_eq!(
        String::from_utf8_lossy(&listing.stdout),
        "a\u{FFFD}.md\0keep.md\0"
    );
    assert_eq!(listing.stdout, b"a\xef\xbf\xbd.md\0keep.md\0");
}

#[test]
fn reconcile_refuses_an_incomplete_mirror_and_keeps_the_restore_pending() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let provider = provider_for(exec.clone(), &hybrid, &harness.git_home_dir);
    for (name, bytes) in [("keep.md", b"keep"), ("lost.md", b"lost")] {
        let page = path(name);
        provider.commit(&page, bytes, None, None).unwrap();
        hybrid.seed_existing(&page, bytes).unwrap();
    }
    let oracle = GitOracle::open(&hybrid.mirror_root);
    let tip = oracle.resolve("HEAD").unwrap();
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);
    let restored = bundle_dr.restore().unwrap();
    assert!(restored.is_restored());
    hybrid.hydrate(true).unwrap();
    assert!(hybrid.store.scan().unwrap().complete);
    fs::remove_file(hybrid.mirror_root.join("lost.md")).unwrap();
    assert!(!hybrid.store.scan().unwrap().complete);

    let error = bundle_dr
        .reconcile_boot_commit(&restored)
        .expect_err("reconcile accepted an incomplete mirror");
    assert!(
        matches!(
            error,
            GitBundleDrError::Store(RootStoreError::IncompleteScan)
        ),
        "{error:?}"
    );

    assert_eq!(oracle.resolve("HEAD").as_deref(), Some(tip.as_str()));
    assert!(bundle_dr.sentinel_present());
    assert!(hybrid.fake.file_put_timeouts().is_empty());
}

// A `bundle create` killed mid-run leaves git's lock file beside the tmp bundle, which makes
// every later create refuse to start. The next ship deletes it and succeeds.
#[test]
fn a_stale_bundle_lock_is_deleted_and_the_ship_succeeds() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    seed_commit(&exec, &hybrid, &harness);
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);
    fs::create_dir_all(&harness.tmp_dir).unwrap();
    let stale_lock = harness.tmp_dir.join("history.bundle.lock");
    fs::write(&stale_lock, b"").unwrap();

    bundle_dr.ship().unwrap();

    assert!(!stale_lock.exists());
    assert!(!harness.tmp_dir.join("history.bundle").exists());
    assert_eq!(hybrid.fake.file_put_timeouts().len(), 1);
    let shipped = harness.tmp_dir.join("shipped.bundle");
    assert!(hybrid.store.fetch_history_bundle_to(&shipped).unwrap());
    assert!(raw_git_succeeds(
        &hybrid.mirror_root,
        &[
            OsStr::new("bundle"),
            OsStr::new("verify"),
            shipped.as_os_str()
        ]
    ));
}
