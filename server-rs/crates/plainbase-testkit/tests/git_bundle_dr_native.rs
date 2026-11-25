//! Ports of the bundle DR ship-and-restore tests over real `git` subprocesses (no mocked executor) and an in-memory
//! bucket, from `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/GitBundleDrNativeTest.kt`, and of the
//! object-mode recovery test in `server/src/test/kotlin/com/plainbase/frameworks/cli/LostDataDirRecoveryTest.kt`.
//!
//! A bucket-shipped bundle recovers commit-grained history after a total `DATA_DIR` wipe, the boot reconcile captures
//! exactly the divergence between the bucket authority and the bundle tip, a crash mid-fetch self-heals, a crash between
//! restore and reconcile is recovered through the restore-pending sentinel, and the reconcile's blob staging keeps the
//! bucket bytes under a hostile `.gitattributes`, through the same plumbing the provider's commit uses.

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

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::root::RootBinding;
use plainbase_fs::LocalContentStore;
use plainbase_git::{
    GitBundleDr, GitBundleDrPorts, GitCliHistoryProvider, GitExecutor, GitRepoLocks,
    RepoPathResolver,
};
use plainbase_objectstore::{MirrorState, ObjectContentStore, ObjectContentStoreOptions, ObjectIo};

use fake_object_store::FakeObjectStore;
use git_dr::husk_dirs;
use git_oracle::GitOracle;
use git_repo::{FIXED_EPOCH_SECONDS, fixed_clock, test_identity};
use provider::ProviderOver;

// Mirrors production's husk name prefix; kept as a fixture literal so the on-disk prefix stays pinned independently of
// the adapter's own constant.
const HUSK_PREFIX: &str = ".git.pre-restore-";

const PAGE_TWO: &[u8] = b"page two (never committed before the crash)\n";

fn path(value: &str) -> TreePath {
    TreePath::require(value).unwrap()
}

fn temp_dir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
}

fn new_dir(parent: &Path, name: &str) -> PathBuf {
    let dir = parent.join(name);
    fs::create_dir(&dir).unwrap();
    dir
}

/// One bundle DR boot and its collaborators over `mirror_root` and the shared bucket. The caller owns the mirror root
/// and the sentinel path, so successive harnesses over them model successive boots of one `DATA_DIR`; the git-home and
/// tmp directories belong to this boot and are removed with it. Built here rather than through `git_dr::bundle_dr_for`,
/// because the hybrid fixture that helper reads always brings its own fresh bucket and mirror, and these tests share one
/// bucket across several mirrors and reuse a mirror across boots.
struct Harness {
    mirror: Arc<LocalContentStore>,
    object_store: Arc<ObjectContentStore<FakeObjectStore>>,
    exec: GitExecutor,
    provider: GitCliHistoryProvider,
    bundle_dr: Arc<GitBundleDr<FakeObjectStore>>,
    _git_home: tempfile::TempDir,
    _tmp_dir: tempfile::TempDir,
}

impl Harness {
    fn new(fake: &Arc<FakeObjectStore>, mirror_root: &Path, sentinel_path: &Path) -> Self {
        let git_home = temp_dir("plainbase-bundledr-native-home");
        let tmp_dir = temp_dir("plainbase-bundledr-native-tmp");
        let mirror = Arc::new(LocalContentStore::new(mirror_root.to_path_buf()).unwrap());
        let options = ObjectContentStoreOptions::new(
            mirror_root.to_path_buf(),
            RootBinding::new("https://fake|bucket|"),
            String::new(),
            Duration::from_secs(3600),
            Arc::new(|_: &TreePath| Ok(false)),
        );
        let object_store = Arc::new(
            ObjectContentStore::new(
                Arc::clone(fake),
                Arc::new(ObjectIo::new().unwrap()),
                Arc::clone(&mirror),
                Arc::new(MirrorState::new(tmp_dir.path().join("mirror-state"))),
                options,
            )
            .unwrap(),
        );
        let exec = GitExecutor::new(mirror_root, git_home.path());
        let locks = GitRepoLocks::default();
        let repo_path: RepoPathResolver = {
            let mirror = Arc::clone(&mirror);
            Arc::new(move |path| Ok(mirror.resolve_repo_relative_path(path)))
        };
        let provider = ProviderOver {
            repo_path: Some(Arc::clone(&repo_path)),
            ..ProviderOver::default()
        }
        .build(exec.clone(), mirror_root, git_home.path())
        .with_repo_write_lock(locks.clone());
        let bundle_dr = Arc::new(
            GitBundleDr::new(GitBundleDrPorts {
                exec: exec.clone(),
                object_store: Arc::clone(&object_store),
                mirror_root: mirror_root.to_path_buf(),
                tmp_dir: tmp_dir.path().to_path_buf(),
                sentinel_path: sentinel_path.to_path_buf(),
                identity: test_identity(),
                clock: fixed_clock(FIXED_EPOCH_SECONDS),
                repo_path,
                git_home: git_home.path().to_path_buf(),
                locks,
            })
            .unwrap(),
        );
        Self {
            mirror,
            object_store,
            exec,
            provider,
            bundle_dr,
            _git_home: git_home,
            _tmp_dir: tmp_dir,
        }
    }

    fn hydrate(&self, strict: bool) {
        self.object_store
            .hydrate(strict, || Ok(IndexSet::new()))
            .unwrap();
    }

    fn read(&self, value: &str) -> Vec<u8> {
        self.mirror
            .read(&path(value))
            .unwrap()
            .unwrap_or_else(|| panic!("{value} is in the mirror"))
    }

    /// Commits the mirror's bytes at `value`, as a save of a hydrated page would.
    fn commit_mirror_page(&self, value: &str) {
        self.provider
            .commit(&path(value), &self.read(value), None, None)
            .unwrap();
    }

    fn git(&self, args: &[&str]) {
        let result = self.exec.run(args, &[], None, None);
        assert!(result.ok(), "git {args:?} failed: {result:?}");
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.object_store.close();
    }
}

/// A source instance over `mirror_root` seeds `key` in the shared bucket, hydrates it into its mirror, commits it and
/// ships a real bundle.
fn ship_from(
    fake: &Arc<FakeObjectStore>,
    mirror_root: &Path,
    sentinel_path: &Path,
    key: &str,
    bytes: &[u8],
) {
    let source = Harness::new(fake, mirror_root, sentinel_path);
    fake.seed(key, bytes);
    source.hydrate(false);
    source.commit_mirror_page(key);
    source.bundle_dr.ship().unwrap();
}

/// A legacy husk directory holding one marker file.
fn seed_husk(mirror_root: &Path, name: &str) -> PathBuf {
    let dir = new_dir(mirror_root, name);
    fs::write(dir.join("marker"), "x").unwrap();
    dir
}

/// Husks named `<epoch>-<uuid>`, the shape the rename-aside mints, at epochs 1000, 2000, 3000 and 4000 ms, in that
/// order. Any UUID text of that shape will do: the epochs alone order the husks.
fn seed_legacy_husks(mirror_root: &Path) -> [PathBuf; 4] {
    [1000, 2000, 3000, 4000].map(|epoch| {
        let name = format!("{HUSK_PREFIX}{epoch}-00000000-0000-4000-8000-{epoch:012}");
        seed_husk(mirror_root, &name)
    })
}

#[test]
fn restore_reconcile_recovers_content_and_history_after_a_total_data_dir_wipe_capturing_exactly_the_divergence()
 {
    let parent = temp_dir("plainbase-bundledr-native");
    let fake = Arc::new(FakeObjectStore::default());
    let mirror_root = new_dir(parent.path(), "mirror");
    let sentinel_path = parent.path().join("mirror-restore-pending");

    let shipped_tip = {
        let harness = Harness::new(&fake, &mirror_root, &sentinel_path);
        // Day 1: a page lands at the bucket, hydrates into the mirror, and is committed and shipped.
        fake.seed("page1.md", b"page one\n");
        harness.hydrate(false);
        harness.commit_mirror_page("page1.md");
        harness.bundle_dr.ship().unwrap();
        let shipped_tip = GitOracle::open(&mirror_root).resolve("HEAD").unwrap();
        // Day 2: a second page lands at the bucket, but the process crashes before the next routine commit or ship
        // ever ran for it.
        fake.seed("page2.md", PAGE_TWO);
        shipped_tip
    };

    // Disaster: the whole mirror and its .git are gone. A fresh instance over the same bucket.
    fs::remove_dir_all(&mirror_root).unwrap();

    let fresh_mirror_root = new_dir(parent.path(), "mirror2");
    let harness = Harness::new(&fake, &fresh_mirror_root, &sentinel_path);
    let restored = harness.bundle_dr.restore().unwrap();
    assert!(
        restored.is_restored(),
        "a bundle exists at the bucket - restore must be owed"
    );
    assert_eq!(restored.tip(), Some(shipped_tip.as_str()));

    // Strict on the restore path, so the reconcile cannot read missing mirror bytes as deletions.
    harness.hydrate(restored.is_restored());

    // A hostile .gitattributes with a clean filter in the recovered worktree (a local git-only artifact, never
    // bucket-managed) must not alter page2.md's committed bytes: the reconcile stages blobs without filters.
    harness.git(&["config", "filter.evil.clean", "tr a-z A-Z"]);
    fs::write(
        fresh_mirror_root.join(".gitattributes"),
        "*.md filter=evil\n",
    )
    .unwrap();

    harness.bundle_dr.reconcile_boot_commit(&restored).unwrap();

    // Content: both pages are back, byte for byte; the clean filter never touched page2.md.
    assert_eq!(harness.read("page1.md"), b"page one\n");
    assert_eq!(harness.read("page2.md"), PAGE_TWO);

    // History: exactly two commits, the shipped one and the reconcile, whose parent is the shipped tip, whose message is
    // the reconcile message, and whose committed page2.md blob is exactly the bucket bytes.
    let oracle = GitOracle::open(&fresh_mirror_root);
    assert_eq!(oracle.head_commits().len(), 2);
    let head = oracle.commit("HEAD");
    assert_eq!(head.parents, [shipped_tip]);
    assert_eq!(head.message, b"reconcile: bucket state at boot\n");
    assert_eq!(oracle.resolve("HEAD"), Some(head.id.clone()));
    assert_eq!(
        oracle.blob_bytes(&head, "page2.md").as_deref(),
        Some(PAGE_TWO)
    );

    // The sentinel is cleared: the reconcile obligation is fully discharged.
    assert!(!sentinel_path.exists());
}

#[test]
fn a_crash_mid_fetch_a_partial_dot_git_from_an_earlier_interrupted_restore_self_heals_on_the_next_restore()
 {
    let parent = temp_dir("plainbase-bundledr-native");
    let fake = Arc::new(FakeObjectStore::default());
    let source_root = new_dir(parent.path(), "source");
    ship_from(
        &fake,
        &source_root,
        &parent.path().join("source-restore-pending"),
        "page.md",
        b"content\n",
    );

    let mirror_root = new_dir(parent.path(), "heal");
    let harness = Harness::new(
        &fake,
        &mirror_root,
        &parent.path().join("heal-restore-pending"),
    );
    // An earlier interrupted restore left a .git that is INCOMPLETE (no valid HEAD commit). Git says "not a git
    // repository", a definitive signature, so the state classifies definitively incomplete, never unreadable, and
    // restore renames this partial state aside and re-fetches cleanly rather than failing on a half-built repo.
    fs::create_dir_all(mirror_root.join(".git")).unwrap();
    fs::write(mirror_root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

    let restored = harness.bundle_dr.restore().unwrap();

    assert!(restored.is_restored());
    assert!(
        GitOracle::open(&mirror_root)
            .resolve("HEAD^{commit}")
            .is_some(),
        "the repo must be complete after the heal"
    );
}

#[test]
fn a_crash_between_restore_and_reconcile_is_recovered_via_the_fork_2_sentinel_on_the_next_boot() {
    let parent = temp_dir("plainbase-bundledr-native");
    let fake = Arc::new(FakeObjectStore::default());
    let source_root = new_dir(parent.path(), "source");
    ship_from(
        &fake,
        &source_root,
        &parent.path().join("source-restore-pending"),
        "page.md",
        b"content\n",
    );

    let mirror_root = new_dir(parent.path(), "sentinel");
    let sentinel_path = parent.path().join("sentinel-restore-pending");

    // Boot 1: restore runs and leaves the sentinel present, but the process "crashes" (this harness goes away) before
    // the reconcile ever runs.
    let first = Harness::new(&fake, &mirror_root, &sentinel_path)
        .bundle_dr
        .restore()
        .unwrap();
    assert!(first.is_restored());
    assert!(
        sentinel_path.exists(),
        "the sentinel must survive an interrupted process (a plain file, not a ref)"
    );

    // Boot 2: a fresh process over the same, now complete, mirror. The gate sees a complete .git with the sentinel
    // present, so the reconcile is merely owed and nothing is fetched again.
    let harness = Harness::new(&fake, &mirror_root, &sentinel_path);
    let second = harness.bundle_dr.restore().unwrap();
    assert!(second.is_restored());
    assert_eq!(first.tip(), second.tip());

    harness.hydrate(true);
    harness.bundle_dr.reconcile_boot_commit(&second).unwrap();

    assert!(!sentinel_path.exists());
}

#[test]
fn husk_reap_a_the_rename_aside_mints_a_husk_and_the_reap_keeps_only_the_newest_husk_keep_count() {
    let parent = temp_dir("plainbase-bundledr-native");
    let fake = Arc::new(FakeObjectStore::default());

    // A source instance ships a real bundle into the shared bucket; the fresh mirror below must restore from the same
    // bucket, or its restore finds no bundle.
    let source_root = new_dir(parent.path(), "husk-a-source");
    ship_from(
        &fake,
        &source_root,
        &parent.path().join("husk-a-source-restore-pending"),
        "page1.md",
        b"page one\n",
    );

    let fresh_mirror_root = new_dir(parent.path(), "husk-a-mirror");
    let sentinel_path = parent.path().join("husk-a-mirror-restore-pending");

    // Four parsable legacy husks of the minted shape and one sibling that does not match it, each marked.
    let [husk_1000, husk_2000, husk_3000, husk_4000] = seed_legacy_husks(&fresh_mirror_root);
    let non_matching = seed_husk(&fresh_mirror_root, &format!("{HUSK_PREFIX}not-an-epoch"));

    let harness = Harness::new(&fake, &fresh_mirror_root, &sentinel_path);
    // A real-content incomplete .git: a ref lands, then HEAD is retargeted to an unborn branch, so `rev-parse --verify
    // HEAD^{commit}` fails with "Needed a single revision" (definitively incomplete) while `show-ref` still lists
    // refs/heads/main: the rename-aside branch that mints a husk.
    fs::write(fresh_mirror_root.join("seed.md"), "x\n").unwrap();
    harness.git(&["init"]);
    harness
        .provider
        .commit(&path("seed.md"), b"x\n", None, None)
        .unwrap();
    harness.git(&["symbolic-ref", "HEAD", "refs/heads/unborn"]);

    let restored = harness.bundle_dr.restore().unwrap();

    assert!(
        restored.is_restored(),
        "a bundle exists at the bucket - restore must be owed"
    );
    assert!(
        GitOracle::open(&fresh_mirror_root)
            .resolve("HEAD^{commit}")
            .is_some(),
        "the repo must be complete after restore"
    );

    // The just-minted husk (the fixed clock gives epoch 1_780_272_000_000 ms, the newest) carries the renamed old repo,
    // so its HEAD file survives.
    let minted_prefix = format!("{HUSK_PREFIX}1780272000000-");
    let minted: Vec<PathBuf> = husk_dirs(&fresh_mirror_root)
        .into_iter()
        .filter(|husk| {
            husk.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&minted_prefix))
        })
        .collect();
    assert_eq!(minted.len(), 1, "{minted:?}");
    assert!(
        minted[0].join("HEAD").exists(),
        "the minted husk preserves the renamed .git"
    );

    // Keep the newest 3: the minted husk, 4000 and 3000 survive; 2000 and 1000 are reaped; the non-matching sibling is
    // skipped, never deleted.
    assert!(husk_4000.exists());
    assert!(husk_3000.exists());
    assert!(!husk_2000.exists());
    assert!(!husk_1000.exists());
    assert!(non_matching.exists());
}

#[test]
fn husk_reap_b_the_absent_git_clear_branch_bounds_legacy_husks_even_when_none_are_minted() {
    let parent = temp_dir("plainbase-bundledr-native");
    let fake = Arc::new(FakeObjectStore::default());
    let source_root = new_dir(parent.path(), "husk-b-source");
    ship_from(
        &fake,
        &source_root,
        &parent.path().join("husk-b-source-restore-pending"),
        "page.md",
        b"content\n",
    );

    let fresh_mirror_root = new_dir(parent.path(), "husk-b-mirror");
    let sentinel_path = parent.path().join("husk-b-mirror-restore-pending");
    // Four matching legacy husks and no .git at all: the clear branch for an absent .git, where nothing is minted.
    let [husk_1000, husk_2000, husk_3000, husk_4000] = seed_legacy_husks(&fresh_mirror_root);
    // Not in the JVM test: a sibling with a newer-looking epoch but no UUID after it lacks the minted shape, so the reap
    // skips it, and it never counts toward the newest 3.
    let no_uuid = seed_husk(&fresh_mirror_root, &format!("{HUSK_PREFIX}5000-not-a-uuid"));

    let harness = Harness::new(&fake, &fresh_mirror_root, &sentinel_path);
    let restored = harness.bundle_dr.restore().unwrap();
    assert!(restored.is_restored());

    // The reap runs on a clear branch that mints nothing: only the newest 3 legacy husks survive.
    assert!(husk_4000.exists());
    assert!(husk_3000.exists());
    assert!(husk_2000.exists());
    assert!(!husk_1000.exists());
    assert_eq!(fs::read(no_uuid.join("marker")).unwrap(), b"x");
}

// The local-mode drill survives a DATA_DIR loss by construction, since CONTENT_DIR and its .git live outside it. In
// object mode the mirror IS what is lost, so this runs startup's order (restore, then strict hydrate, then the boot
// reconcile) and checks that commit-grained history recovers, not just content.
#[test]
fn object_mode_git_enabled_a_lost_data_dir_recovers_commit_grained_history_via_the_bundle_dr_restore()
 {
    const DEPLOY_GUIDE: &[u8] = b"# Deploy Guide\n\nRolling deploy checklist.\n";
    let parent = temp_dir("pb-lost-datadir-object");
    let fake = Arc::new(FakeObjectStore::default());
    let sentinel_path = parent.path().join("restore-pending");

    let mirror_root_a = new_dir(parent.path(), "mirror-a");
    ship_from(
        &fake,
        &mirror_root_a,
        &sentinel_path,
        "deploy-guide.md",
        DEPLOY_GUIDE,
    );
    let shipped_tip = GitOracle::open(&mirror_root_a).resolve("HEAD").unwrap();

    // Disaster: the whole object-mode DATA_DIR analog (the mirror, its .git and the git-home) is gone; only the bucket
    // survives.
    fs::remove_dir_all(&mirror_root_a).unwrap();

    let mirror_root_b = new_dir(parent.path(), "mirror-b");
    let boot = Harness::new(&fake, &mirror_root_b, &sentinel_path);
    let restored = boot.bundle_dr.restore().unwrap();
    assert!(restored.is_restored());
    assert_eq!(restored.tip(), Some(shipped_tip.as_str()));

    boot.hydrate(restored.is_restored());
    boot.bundle_dr.reconcile_boot_commit(&restored).unwrap();

    // History recovers, not just content: the pre-wipe commit is HEAD. Nothing diverged between the shipped tip and the
    // bucket, so the reconcile is a clean no-op.
    let oracle = GitOracle::open(&mirror_root_b);
    assert!(oracle.resolve("HEAD^{commit}").is_some());
    assert_eq!(oracle.resolve("HEAD"), Some(shipped_tip));
    assert_eq!(oracle.commit("HEAD").message, b"Update deploy-guide.md\n");
    assert_eq!(boot.read("deploy-guide.md"), DEPLOY_GUIDE);
}
