//! Ports of the bundle DR restore truth table, its bucket-failure refusals and the partial `.git` clears, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitBundleDrShipTest.kt`, `GitBundleDrGitStateTest.kt` and
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/GitBundleDrNativeTest.kt`, over a real git and the hybrid
//! object fixture.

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
#[path = "../../plainbase-git/tests/support/provider.rs"]
pub mod provider;

use std::ffi::OsStr;
use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use plainbase_domain::content::TreePath;
use plainbase_git::{
    GitBundleDr, GitBundleDrError, GitBundleDrPorts, GitExecutor, GitPlumbing, GitState, Restored,
};

use git_dr::{bundle_dr_for, bundle_dr_ports, husk_dirs, provider_for};
use git_oracle::GitOracle;
use git_repo::{DataDirHarness, FIXED_EPOCH_SECONDS, fixed_clock, test_identity};
use hybrid_fixture::HybridFixture;

fn path(value: &str) -> TreePath {
    TreePath::require(value).unwrap()
}

fn temp_dir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
}

#[test]
fn _2b_truth_table_complete_git_no_sentinel_not_restored_warm_restart_no_get_issued() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    provider_for(exec.clone(), &hybrid, &harness.git_home_dir)
        .commit(&path("a.md"), b"v1", None, None)
        .unwrap();
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let restored = bundle_dr.restore().unwrap();

    assert_eq!(restored, Restored::NOT_RESTORED);
    assert_eq!(hybrid.fake.get_count(), 0);
}

#[test]
fn _2b_truth_table_complete_git_sentinel_present_restored_tip_head_no_get_reconcile_merely_owed() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    provider_for(exec.clone(), &hybrid, &harness.git_home_dir)
        .commit(&path("a.md"), b"v1", None, None)
        .unwrap();
    let head = GitOracle::open(&hybrid.mirror_root)
        .resolve("HEAD")
        .unwrap();
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let restored = bundle_dr.restore().unwrap();

    assert!(restored.is_restored());
    assert_eq!(restored.tip(), Some(head.as_str()));
    assert_eq!(hybrid.fake.get_count(), 0);
}

#[test]
fn _2b_truth_table_incomplete_absent_git_a_404_bucket_clears_a_stale_sentinel_and_returns_not_restored()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    // A stale sentinel from an earlier abandoned restore attempt.
    fs::write(&harness.sentinel_path, b"").unwrap();
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let restored = bundle_dr.restore().unwrap();

    assert_eq!(restored, Restored::NOT_RESTORED);
    // Cleared, so a 404 plus an incomplete `.git` never owes a restore forever.
    assert!(!harness.sentinel_path.exists());
}

#[test]
fn _2b_truth_table_incomplete_absent_git_a_present_bundle_performs_init_fetch_retarget_reset_tmp_bundle_cleaned_up()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let source_root = temp_dir("plainbase-bundledr-source");
    let source_home = temp_dir("plainbase-bundledr-source-home");
    let source_exec = GitExecutor::new(source_root.path(), source_home.path());
    let source_provider = provider_for(source_exec.clone(), &hybrid, source_home.path())
        .with_repo_path(Arc::new(|path| Ok(path.value())));
    source_provider
        .commit(&path("history.md"), b"from the bundle", None, None)
        .unwrap();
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

    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let restored = bundle_dr.restore().unwrap();

    assert!(restored.is_restored());
    assert!(restored.tip().is_some());
    // The tmp bundle is deleted once the restore's git steps end.
    assert!(!harness.tmp_dir.join("history.bundle").exists());
    // Cleared only by the boot reconcile.
    assert!(harness.sentinel_path.exists());
    assert!(
        GitOracle::open(&hybrid.mirror_root)
            .resolve("HEAD^{commit}")
            .is_some()
    );
}

#[test]
fn hole_c_r16_confirm_fix_a_non_404_bundle_get_connect_refusal_aborts_the_restore_with_the_same_operator_actionable_refusal_object_hydrate_list_uses_not_a_raw_exception_no_repo_is_init_d()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let failure = match bundle_dr.restore() {
        Err(GitBundleDrError::BootRefusal(failure)) => failure,
        other => panic!("expected the object-storage boot refusal, got {other:?}"),
    };

    // The same classification the object hydrate's LIST self-check gives an unreachable endpoint.
    assert!(failure.message().contains("unreachable"), "{failure}");
    // The boot still fails, and no repository was initialized.
    assert!(!hybrid.mirror_root.join(".git").exists());
}

#[test]
fn hole_c_r16_confirm_fix_a_non_404_bundle_get_tls_signature_rejection_aborts_the_restore_naming_the_tls_cause_specifically_never_disable_certificate_validation_no_repo_is_init_d()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    hybrid.fake.tls_rejection.store(true, Ordering::SeqCst);
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let failure = match bundle_dr.restore() {
        Err(GitBundleDrError::BootRefusal(failure)) => failure,
        other => panic!("expected the object-storage boot refusal, got {other:?}"),
    };

    // The TLS-specific refusal, not the generic self-check one (whose text would also match "TLS" through the cause).
    assert!(
        failure
            .message()
            .contains("object storage TLS self-check failed"),
        "{failure}"
    );
    assert!(
        failure
            .message()
            .contains("never disable certificate validation"),
        "{failure}"
    );
    // The boot still fails, and no repository was initialized.
    assert!(!hybrid.mirror_root.join(".git").exists());
}

#[test]
fn husk_fix_an_unborn_empty_git_freshly_init_d_by_prepare_nothing_ever_committed_bundle_404_is_deleted_outright_not_renamed_aside()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    // Exactly what the provider's prepare does on every boot lacking a `.git`: a crash-looping, never-committed container
    // hits this every restart.
    assert!(exec.run(&["init"], &[], None, None).ok());
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let restored = bundle_dr.restore().unwrap();

    assert_eq!(restored, Restored::NOT_RESTORED);
    assert!(!hybrid.mirror_root.join(".git").exists());
    // Deleted outright, so no unbounded husk is left behind.
    assert!(husk_dirs(&hybrid.mirror_root).is_empty());
}

#[test]
fn husk_fix_a_git_carrying_a_real_ref_commit_crash_mid_fetch_after_one_branch_landed_head_still_unborn_still_takes_the_preserve_rename_aside_path()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    assert!(exec.run(&["init"], &[], None, None).ok());
    let empty_tree = GitPlumbing::write_tree(&exec, &[]).unwrap();
    let identity_env = GitPlumbing::identity_env(
        &test_identity(),
        &test_identity(),
        fixed_clock(FIXED_EPOCH_SECONDS).now(),
    );
    let commit_sha = GitPlumbing::commit_tree(
        &exec,
        &[],
        &empty_tree,
        None,
        &identity_env,
        "partial fetch landed this branch",
    )
    .unwrap();
    // A ref lands on a branch OTHER than the unborn default (`main`): exactly what a fetch of
    // `refs/heads/*:refs/heads/*` crashing after one branch update, but before HEAD's symbolic-ref retarget, would leave
    // behind, with HEAD still pointing at the unborn `main`.
    assert!(
        exec.run(
            &["update-ref", "refs/heads/other", &commit_sha],
            &[],
            None,
            None
        )
        .ok()
    );
    let bundle_dr = bundle_dr_for(exec, &hybrid, &harness);

    let restored = bundle_dr.restore().unwrap();

    assert_eq!(restored, Restored::NOT_RESTORED);
    // Moved, not left in place.
    assert!(!hybrid.mirror_root.join(".git").exists());
    // Preserved: a real commit existed on refs/heads/other.
    assert_eq!(husk_dirs(&hybrid.mirror_root).len(), 1);
}

#[test]
fn git_state_a_real_unborn_head_freshly_init_d_repo_classifies_definitively_incomplete() {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);
    assert!(exec.run(&["init"], &[], None, None).ok());

    assert_eq!(
        bundle_dr_for(exec, &hybrid, &harness).git_state(),
        GitState::DefinitivelyIncomplete
    );
}

#[test]
fn git_state_a_real_crash_mid_fetch_partial_git_head_only_no_objects_classifies_definitively_incomplete()
 {
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    fs::create_dir_all(hybrid.mirror_root.join(".git")).unwrap();
    fs::write(
        hybrid.mirror_root.join(".git/HEAD"),
        "ref: refs/heads/main\n",
    )
    .unwrap();
    let exec = GitExecutor::new(&hybrid.mirror_root, &harness.git_home_dir);

    assert_eq!(
        bundle_dr_for(exec, &hybrid, &harness).git_state(),
        GitState::DefinitivelyIncomplete
    );
}

// The JVM suite built its own in-memory bucket client with a mirror store over the missing directory; here the bucket is
// the hybrid fixture's, whose own mirror exists, and only the DR's mirror root and executor point at the missing
// directory. A 404 restore never reads the store's mirror.
#[test]
fn husk_reap_c_an_absent_mirror_root_with_an_empty_bucket_restores_nothing_and_never_throws_d1_boot_safety()
 {
    // Empty: no bundle seeded, so the bundle GET answers 404.
    let hybrid = HybridFixture::default();
    let harness = DataDirHarness::new();
    let parent = temp_dir("plainbase-bundledr-native-huskC-parent");
    // Deliberately NOT created.
    let missing_mirror_root = parent.path().join("mirror-does-not-exist");
    let exec = GitExecutor::new(&missing_mirror_root, &harness.git_home_dir);
    let bundle_dr = GitBundleDr::new(GitBundleDrPorts {
        mirror_root: missing_mirror_root.clone(),
        sentinel_path: parent.path().join("restore-pending"),
        ..bundle_dr_ports(exec, &hybrid, &harness)
    })
    .unwrap();
    assert!(
        !missing_mirror_root.exists(),
        "the mirror dir must not exist at restore() time"
    );

    // The empty-bucket first-boot and lost-DATA_DIR shape: a 404 restore over a mirror directory that does not exist
    // must not fail the boot. It returns a clean NOT_RESTORED.
    let restored = bundle_dr.restore().unwrap();

    assert_eq!(restored, Restored::NOT_RESTORED);
}
