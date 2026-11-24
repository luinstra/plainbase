//! The one-file isolation and concurrency guards of the git history provider's commit over a real `git`: the tests of
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitCommitIsolationTest.kt`, read back through the raw-git
//! oracle.
//!
//! The per-operation temp index means a commit captures EXACTLY the captured HEAD tree plus the ONE Plainbase path,
//! never the repo's shared, dirty live index: a stray staged entry (an external `git add`) or crash residue in
//! `.git/index` must not leak into our commit. The ref the save started on is captured with HEAD, so out-of-band moves
//! of HEAD while a commit is in flight never corrupt history or the live index.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use git_oracle::GitOracle;
use git_repo::GitRepo;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::HistoryError;
use plainbase_domain::kt;
use plainbase_git::{GitError, GitExecutor};
use provider::provider_over;

const PAUSING_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_isolation/pausing-git.sh"
));

/// How long the test waits for the provider to reach the pause: well under the executor's 30 s per call, so a call
/// that never pauses is reported here rather than as a timeout inside the provider.
const PAUSE_WAIT: Duration = Duration::from_secs(20);

/// The out-of-band actor's identity, pinned so its commits are reproducible.
const EXTERNAL_IDENTITY: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "Ext"),
    ("GIT_AUTHOR_EMAIL", "ext@example.com"),
    ("GIT_AUTHOR_DATE", "@1780000000 +0000"),
    ("GIT_COMMITTER_NAME", "Ext"),
    ("GIT_COMMITTER_EMAIL", "ext@example.com"),
    ("GIT_COMMITTER_DATE", "@1780000000 +0000"),
];

fn page() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

/// Whether the provider's git call pauses before it runs the real git or after the real git has returned.
#[derive(Debug, Clone, Copy)]
enum Pause {
    Before,
    After,
}

/// A stand-in git binary for the executor the provider owns: every call runs the real git, except that the first call
/// of one subcommand pauses until the test has acted out of band. That opens a race window at an exact step of the
/// commit recipe deterministically. The test acts through a separate executor over the real git, so its own calls are
/// never paused, and they never inherit the paused call's temp index or identity variables.
#[derive(Debug)]
struct PausingGit {
    control: tempfile::TempDir,
    target: &'static str,
}

impl PausingGit {
    fn new(target: &'static str, pause: Pause) -> Self {
        let control = tempfile::Builder::new()
            .prefix("plainbase-pausing-git")
            .tempdir()
            .expect("a temp directory can be created");
        let mut real_git = real_git().into_os_string().into_vec();
        real_git.push(b'\n');
        fs::write(control.path().join("real-git"), real_git).unwrap();
        fs::write(control.path().join("target"), format!("{target}\n")).unwrap();
        let mode = match pause {
            Pause::Before => "before\n",
            Pause::After => "after\n",
        };
        fs::write(control.path().join("mode"), mode).unwrap();
        install_script(&control.path().join("git"), PAUSING_GIT);
        Self { control, target }
    }

    /// An executor over the repository, homed in its git-home like the harness executor, whose git is this stand-in.
    fn executor(&self, repo: &GitRepo) -> GitExecutor {
        GitExecutor::with_options(
            repo.root(),
            repo.home(),
            GitExecutor::DEFAULT_TIMEOUT_SECONDS,
            self.control.path().join("git"),
            GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
            GitExecutor::DEFAULT_MAX_STDERR_BYTES,
        )
    }

    /// Runs `operation` on its own thread and, once its git call reaches the pause, runs `act` on this thread before
    /// releasing the call. Fails when the operation ends without reaching the pause, since then the race it should
    /// open never happened.
    fn run_paused<T: Send>(&self, operation: impl FnOnce() -> T + Send, act: impl FnOnce()) -> T {
        let reached = self.control.path().join("reached");
        thread::scope(|scope| {
            // Armed first, so a failing wait or action still releases a call that pauses later.
            let release = Release(self.control.path().join("released"));
            let operation = scope.spawn(operation);
            let deadline = Instant::now() + PAUSE_WAIT;
            while !reached.exists() {
                assert!(
                    !operation.is_finished(),
                    "the provider never ran git {}",
                    self.target
                );
                assert!(
                    Instant::now() < deadline,
                    "git {} did not reach the pause",
                    self.target
                );
                thread::sleep(Duration::from_millis(10));
            }
            act();
            drop(release);
            operation
                .join()
                .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
        })
    }
}

/// Releases the paused call when dropped, so a failing check never leaves it parked until the executor's timeout.
struct Release(PathBuf);

impl Drop for Release {
    fn drop(&mut self) {
        // A release that cannot be written leaves the call to the executor's timeout; a drop has nobody to tell.
        let _ = fs::write(&self.0, b"");
    }
}

/// The git the default executor runs: the first `git` file on this process's PATH.
fn real_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH names where git is");
    std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| std::path::absolute(candidate).ok())
        .expect("git is on PATH")
}

/// Writes an executable script through a child shell, so this process never holds a writable descriptor to a file it
/// later executes: a parallel test's fork could inherit one and make the exec fail with ETXTBSY.
fn install_script(path: &Path, script: &str) {
    let status = Command::new("/bin/sh")
        .args([
            "-ec",
            r#"printf '%s' "$2" > "$1"
exec /bin/chmod 755 "$1""#,
            "install-script",
        ])
        .arg(path)
        .arg(script)
        .status()
        .expect("/bin/sh can be started");
    assert!(
        status.success(),
        "installing {} failed: {status}",
        path.display()
    );
}

/// Runs a setup step through the executor and requires it to succeed.
fn git_ok(exec: &GitExecutor, args: &[&str]) {
    let result = exec.run(args, &[], None, None);
    assert!(result.ok(), "git {args:?} failed: {}", result.stderr);
}

/// The out-of-band actor's porcelain commit of whatever the live index holds.
fn external_commit(exec: &GitExecutor, message: &str) {
    let result = exec.run(&["commit", "-m", message], &EXTERNAL_IDENTITY, None, None);
    assert!(result.ok(), "git commit failed: {}", result.stderr);
}

/// Raw Git for the reads the oracle does not offer (the live index and status), outside the executor.
fn raw_git(root: &Path, args: &[&str]) -> String {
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
        .stdin(Stdio::null())
        .output()
        .expect("git can be started");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        kt::decode_to_string(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git printed UTF-8")
}

/// The live index's stage line for `docs/page.md`, trimmed.
fn live_index_entry(root: &Path) -> String {
    kt::trim(&raw_git(root, &["ls-files", "--stage", "docs/page.md"])).to_owned()
}

/// The git step a command failure names, read from the adapter error the port carries as its source.
fn failed_step(failure: &HistoryError) -> Option<&str> {
    let HistoryError::Command(_) = failure else {
        return None;
    };
    match failure.source()?.downcast_ref::<GitError>()? {
        GitError::Command { step, .. } => Some(step),
        _ => None,
    }
}

#[test]
fn a_stray_staged_entry_in_the_live_index_does_not_leak() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), root, repo.home());
    // Born HEAD.
    provider.commit(&page(), b"v1\n", None, None).unwrap();

    // An external actor stages a DIFFERENT file into the shared live index (never committed).
    fs::write(root.join("stray.txt"), "stray\n").unwrap();
    git_ok(&exec, &["add", "stray.txt"]);

    // A save of OUR page must commit only docs/page.md: the stray staged entry stays out.
    provider.commit(&page(), b"v2\n", None, None).unwrap();

    let oracle = GitOracle::open(root);
    assert_eq!(
        oracle.tree_paths(&oracle.head_commits()[0]),
        ["docs/page.md"]
    );
}

#[test]
fn crash_residue_staged_entry_does_not_leak() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), root, repo.home());
    provider.commit(&page(), b"v1\n", None, None).unwrap();

    // Crash residue: a half-staged unrelated file left in the live index by a prior interrupted operation (the live
    // index is shared mutable state the provider deliberately never touches).
    fs::write(root.join("residue.bin"), "leftover\n").unwrap();
    git_ok(&exec, &["add", "residue.bin"]);

    provider.commit(&page(), b"v3\n", None, None).unwrap();
    let oracle = GitOracle::open(root);
    assert_eq!(
        oracle.tree_paths(&oracle.head_commits()[0]),
        ["docs/page.md"]
    );
}

// The ref CAS: when HEAD advances OUT OF BAND between the provider's old-head capture and its `update-ref`, the
// `update-ref <ref> <new> <old head>` old-value CAS must REJECT the stale update and fail the save, rather than
// silently clobbering the concurrent commit. The window opens at the provider's first `commit-tree`, the step right
// before `update-ref`, so its captured old head is stale when the CAS runs. This is the same out-of-band advance the
// returned-SHA test makes after `update-ref`.
#[test]
fn an_out_of_band_head_advance_between_capture_and_update_ref_fails_the_cas_and_never_clobbers_the_concurrent_commit()
 {
    let repo = GitRepo::new();
    let root = repo.root();
    // A born repo with an initial commit, so HEAD exists and the CAS has a real old value.
    provider_over(repo.executor(), root, repo.home())
        .commit(&page(), b"initial\n", None, None)
        .unwrap();

    // A separate, real executor for the out-of-band actor, never routed through the stand-in.
    let external = repo.executor();
    let stand_in = PausingGit::new("commit-tree", Pause::Before);
    let provider = provider_over(stand_in.executor(&repo), root, repo.home());
    let mut out_of_band_sha = None;

    // The provider's update-ref CAS (old value = the now-stale pre-advance HEAD) must reject.
    let failure = stand_in
        .run_paused(
            || provider.commit(&page(), b"ours\n", None, None),
            || {
                // The instant the provider runs commit-tree, right before its update-ref, land an unrelated commit on
                // the SAME branch, so the provider's captured old head is stale.
                fs::write(root.join("external.md"), "out of band\n").unwrap();
                git_ok(&external, &["add", "external.md"]);
                external_commit(&external, "external");
                out_of_band_sha = GitOracle::open(root).resolve("HEAD");
            },
        )
        .unwrap_err();
    assert_eq!(failed_step(&failure), Some("update-ref"), "{failure:?}");

    let out_of_band_sha = out_of_band_sha.expect("the external commit is HEAD");
    let oracle = GitOracle::open(root);
    // The branch tip is STILL the out-of-band commit, never clobbered by our rejected update.
    assert_eq!(oracle.resolve("HEAD"), Some(out_of_band_sha));
    // And nothing torn: the external file is committed at the tip.
    assert!(
        oracle
            .tree_paths(&oracle.head_commits()[0])
            .iter()
            .any(|path| path == "external.md")
    );
}

// The target branch ref is captured ATOMICALLY with the old head, not re-read at update-ref. If the user `git
// checkout`s a DIFFERENT branch (pointing at the same commit) mid-commit, the commit must advance the branch the save
// STARTED on, never the switched-to branch. The window opens at the provider's commit-tree, where HEAD is pointed at
// `other` (same tip as `main`): a re-read of HEAD there would advance `other`.
#[test]
fn a_branch_switch_mid_commit_advances_the_branch_the_save_started_on_not_the_switched_to_branch() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    // Born `main`.
    provider_over(exec.clone(), root, repo.home())
        .commit(&page(), b"initial\n", None, None)
        .unwrap();
    // A second branch pointing at the SAME commit as main.
    git_ok(&exec, &["branch", "other"]);
    let oracle = GitOracle::open(root);
    let start_tip = oracle.resolve("main").expect("main is born");

    let stand_in = PausingGit::new("commit-tree", Pause::Before);
    let provider = provider_over(stand_in.executor(&repo), root, repo.home());
    // Started on `main`.
    let ours = stand_in
        .run_paused(
            || provider.commit(&page(), b"v2\n", None, None),
            // At commit-tree (right before update-ref), switch HEAD to `other` (same tip) out of band.
            || git_ok(&exec, &["symbolic-ref", "HEAD", "refs/heads/other"]),
        )
        .unwrap();

    // `main` (the captured ref) advanced to our commit; `other` (the switched-to ref) is UNTOUCHED.
    assert_eq!(oracle.resolve("main"), Some(ours.sha));
    assert_eq!(oracle.resolve("other"), Some(start_tip));
}

// The live-index sync is SURGICAL: it stages only the just-committed path, so a user's unrelated staged work survives
// the commit (a `read-tree HEAD` would wipe it). The saved path stays coherent (its index entry equals HEAD).
#[test]
fn an_unrelated_staged_change_survives_a_commit_the_saved_path_is_coherent_in_the_live_index() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), root, repo.home());
    // Born HEAD.
    provider.commit(&page(), b"v1\n", None, None).unwrap();

    // The user stages an unrelated NEW file into the live index (a real `git add`).
    fs::write(root.join("unrelated.txt"), "user staged work\n").unwrap();
    git_ok(&exec, &["add", "unrelated.txt"]);

    // A Plainbase save commits docs/page.md: the unrelated staged entry must NOT be wiped.
    provider.commit(&page(), b"v2\n", None, None).unwrap();

    // The unrelated file is STILL staged (an added entry in the live index, status A).
    let status = raw_git(root, &["status", "--porcelain"]);
    assert!(
        kt::lines(&status).any(|line| kt::trim(line) == "A  unrelated.txt"),
        "{status}"
    );
    // The saved path is coherent: its live-index entry matches HEAD (no phantom deletion).
    assert_eq!(
        kt::trim(&raw_git(
            root,
            &["diff-index", "--cached", "HEAD", "--", "docs/page.md"]
        )),
        ""
    );
}

// The sync's branch guard: if the user `git checkout`s another branch after the branch ref is captured, the live index
// now belongs to the switched-to branch, and staging our blob onto it would leak the save onto the wrong branch. The
// sync re-reads HEAD and SKIPS when it no longer names the captured branch. HEAD is switched to `other` at commit-tree
// (out of band, before update-ref): `main` still advances (the captured ref), but the live index (now `other`'s) must
// NOT be touched with the new blob.
#[test]
fn a_branch_switch_mid_commit_skips_the_live_index_sync_never_stages_onto_the_switched_to_branch() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), root, repo.home());
    // Born `main`; the live index now has docs/page.md at v1.
    provider.commit(&page(), b"v1\n", None, None).unwrap();
    let v1_index_line = live_index_entry(root);
    // The first save synced, so the comparison below can see a restage.
    assert!(!v1_index_line.is_empty());
    git_ok(&exec, &["branch", "other"]);

    let stand_in = PausingGit::new("commit-tree", Pause::Before);
    let provider = provider_over(stand_in.executor(&repo), root, repo.home());
    // The captured branch is `main`.
    stand_in
        .run_paused(
            || provider.commit(&page(), b"v2\n", None, None),
            || git_ok(&exec, &["symbolic-ref", "HEAD", "refs/heads/other"]),
        )
        .unwrap();

    // The live index (now `other`'s) was NOT restaged with the v2 blob: it still holds the v1 entry.
    assert_eq!(live_index_entry(root), v1_index_line);
}

// The seed read-tree and the idempotency compare are pinned to the CAPTURED old head, never live HEAD. If the user `git
// checkout`s a branch with DIFFERENT files between the capture and the seed, a `read-tree HEAD` would import THAT
// branch's tree and commit it onto the captured branch (history corruption). HEAD is switched to `other` (which has an
// unrelated file) at the seed call; the resulting commit's tree must contain ONLY the captured branch's files plus the
// saved path, never `other`'s file.
#[test]
fn a_branch_switch_before_the_seed_read_tree_builds_the_tree_from_the_captured_base_not_the_switched_to_branch()
 {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), root, repo.home());
    // Born `main`, tree = { docs/page.md }.
    provider
        .commit(&page(), b"main content\n", None, None)
        .unwrap();
    let oracle = GitOracle::open(root);
    let main_tip = oracle.resolve("main").expect("main is born");

    // Build `other` with a DIFFERENT file set (an unrelated file that must NOT leak into our commit).
    git_ok(&exec, &["checkout", "-b", "other"]);
    provider
        .commit(
            &TreePath::require("other-only.txt").unwrap(),
            b"only on other\n",
            None,
            None,
        )
        .unwrap();
    git_ok(&exec, &["checkout", "main"]);

    // Switch HEAD to `other` the instant the provider seeds the temp index (read-tree), AFTER it captured the old head
    // (main). The seed reads the old head (main's tree); a live-HEAD read-tree would pull in other-only.txt.
    let stand_in = PausingGit::new("read-tree", Pause::Before);
    let provider = provider_over(stand_in.executor(&repo), root, repo.home());
    // The captured base is main's tip.
    let ours = stand_in
        .run_paused(
            || provider.commit(&page(), b"v2 content\n", None, None),
            || git_ok(&exec, &["symbolic-ref", "HEAD", "refs/heads/other"]),
        )
        .unwrap();

    // HEAD now points at `other`, and our commit advanced `main`, so read it by its own SHA.
    let committed = oracle.commit(&ours.sha);
    // The tree is the captured base's files plus the saved path: `other-only.txt` never leaked in.
    assert_eq!(
        oracle
            .tree_paths(&committed)
            .into_iter()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["docs/page.md".to_owned()])
    );
    // And the parent is the captured base (main's tip), not whatever HEAD became.
    assert_eq!(committed.parents.first(), Some(&main_tip));
}

// A save that STARTED detached must advance the detached HEAD itself even if an external checkout re-attaches HEAD to
// a branch (same commit) before update-ref. Without `--no-deref`, `update-ref HEAD` dereferences HEAD and would advance
// that branch. HEAD is attached to `main` at commit-tree: the detached HEAD advances, but `main` must NOT move.
#[test]
fn a_detached_save_that_gets_re_attached_mid_commit_advances_head_via_no_deref_not_the_branch() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), root, repo.home());
    // Born `main`.
    provider.commit(&page(), b"v1\n", None, None).unwrap();
    let oracle = GitOracle::open(root);
    let main_tip = oracle.resolve("main").expect("main is born");
    // The save starts DETACHED.
    git_ok(&exec, &["checkout", "--detach"]);

    let stand_in = PausingGit::new("commit-tree", Pause::Before);
    let provider = provider_over(stand_in.executor(&repo), root, repo.home());
    // Captured: detached.
    let ours = stand_in
        .run_paused(
            || provider.commit(&page(), b"v2\n", None, None),
            // Re-attach HEAD to `main` (same tip) right before update-ref: the re-attach race.
            || git_ok(&exec, &["symbolic-ref", "HEAD", "refs/heads/main"]),
        )
        .unwrap();

    // `main` did NOT move: the detached HEAD was advanced via --no-deref, not the re-attached branch.
    assert_eq!(oracle.resolve("main"), Some(main_tip));
    assert_eq!(oracle.resolve("HEAD"), Some(ours.sha));
}

// The live-index sync must verify HEAD still names the commit we made. If another actor advances the SAME branch after
// our update-ref but before the sync, the branch-name guard still matches, so without the HEAD-identity guard we would
// stage our (now-older) blob against a NEWER HEAD, writing a stale revert. `main` advances out of band right after the
// provider's update-ref returns; the sync must then SKIP (HEAD is not our commit), leaving the live index untouched by
// us.
#[test]
fn a_same_branch_advance_after_update_ref_skips_the_live_index_sync_no_stale_revert_staged() {
    let repo = GitRepo::new();
    let root = repo.root();
    let provider = provider_over(repo.executor(), root, repo.home());
    // Born `main`; the live index has docs/page.md at v1.
    provider.commit(&page(), b"v1\n", None, None).unwrap();
    let v1_index_line = live_index_entry(root);
    // The first save synced, so the comparison below can see a restage.
    assert!(!v1_index_line.is_empty());

    let external = repo.executor();
    let stand_in = PausingGit::new("update-ref", Pause::After);
    let provider = provider_over(stand_in.executor(&repo), root, repo.home());
    // Our commit lands, then HEAD moves past it.
    stand_in
        .run_paused(
            || provider.commit(&page(), b"v2\n", None, None),
            || {
                // Immediately AFTER our update-ref lands, an external actor advances `main` past our commit.
                fs::write(root.join("ext.txt"), "external\n").unwrap();
                git_ok(&external, &["add", "ext.txt"]);
                external_commit(&external, "external advance");
            },
        )
        .unwrap();

    // The sync was skipped (HEAD no longer names our commit), so the live index still holds the v1 entry: we never
    // staged our now-older v2 blob over a newer HEAD.
    assert_eq!(live_index_entry(root), v1_index_line);
}

// The idempotent no-op branch must honor the same HEAD-stability rule as the commit path. The tree compare is against
// the STALE captured old head; if an external actor advances HEAD after the capture (committing a DIFFERENT version of
// this path), a bare "no-op success" would let the write pipeline clear the dirty row and silently DROP the user's
// save relative to the new tip. The provider must fail instead, so the page stays dirty and reconcile retries against
// the fresh tip. HEAD advances out of band right after the no-op branch's write-tree (after the old-head capture); the
// save's bytes equal the old head's tree.
#[test]
fn the_no_op_branch_raises_not_silent_no_op_when_head_advanced_out_of_band_after_capture_p2_3() {
    let repo = GitRepo::new();
    let root = repo.root();
    let provider = provider_over(repo.executor(), root, repo.home());
    let same_bytes = b"stable bytes\n";
    // Born `main`; this is the captured base for the re-commit below.
    provider.commit(&page(), same_bytes, None, None).unwrap();

    // An external actor advances `main` with a DIFFERENT version of the SAME path the instant the re-commit's
    // write-tree returns (after it captured the old head, the first commit).
    let external = repo.executor();
    let stand_in = PausingGit::new("write-tree", Pause::After);
    let oracle = GitOracle::open(root);
    // The captured base (the first commit).
    let original_tip = oracle.resolve("main").expect("main is born");

    // Re-committing the SAME bytes is a no-op against the captured old head, but HEAD moved, so the provider must NOT
    // silently no-op; it fails (the write pipeline leaves the page dirty for a fresh-capture reconcile).
    let provider = provider_over(stand_in.executor(&repo), root, repo.home());
    let failure = stand_in
        .run_paused(
            || provider.commit(&page(), same_bytes, None, None),
            || {
                let path = root.join(page().value());
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, "EXTERNAL different version\n").unwrap();
                git_ok(&external, &["add", page().value().as_str()]);
                external_commit(&external, "external different version");
            },
        )
        .unwrap_err();
    assert_eq!(failed_step(&failure), Some("no-op race"), "{failure:?}");

    // HEAD advanced to the external commit (a real second commit), and our no-op neither overwrote it nor fabricated
    // a clean success: exactly the external commit sits on top of the original base.
    let tip_after = oracle.resolve("main").expect("main is born");
    assert_ne!(tip_after, original_tip);
    assert_eq!(oracle.head_commits().len(), 2);
    assert_eq!(oracle.resolve("HEAD~1"), Some(original_tip));
}
