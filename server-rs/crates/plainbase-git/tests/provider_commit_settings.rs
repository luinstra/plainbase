//! The git history provider's commit over a real `git`, beyond the recipe itself: the live-index sync on the commit and
//! no-op paths, a content root nested in an outer checkout, a detached HEAD and SHA-256 object ids. Then installed Git
//! under the executor's foreground pins: maintenance and gc stay attached, and the hook and built-in fsmonitor stay off.
//! These are the remaining commit tests of `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt`,
//! the tests of `server/src/test/kotlin/com/plainbase/frameworks/git/GitForegroundSettingsTest.kt` and the native suites
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/GitNativeSmokeTest.kt` and
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/GitForegroundSettingsNativeTest.kt`.
//!
//! Stored commits, refs, trees and blobs are read through the raw-git oracle. A read whose answer depends on the
//! executor's pinned `-c` configuration (the effective config, `status` over a repository whose local config enables an
//! fsmonitor, maintenance itself) goes through the executor, because that configuration is what those tests observe.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use git_oracle::GitOracle;
use git_repo::{FIXED_EPOCH_SECONDS, GitRepo, fixed_clock, install_script, test_identity};
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_git::{GitCliHistoryProvider, GitExecutor, run_auto_maintenance};
use provider::provider_over;

const RECORDING_FSMONITOR_HOOK: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_commit_settings/recording-fsmonitor-hook.sh"
));

const FORCED_PRIMARY_FAILURE_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_commit_settings/forced-primary-failure-git.sh"
));

/// The longest the fallback's automatic pack work may take to settle.
const AUTOMATIC_WORK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long settled pack and object counts must stay unchanged to count as stable.
const WORK_STABILITY: Duration = Duration::from_millis(100);
const WORK_POLL: Duration = Duration::from_millis(25);

/// The hermetic executor nulls global and system config, so porcelain `git commit` has no user identity; the adopted
/// seed commit supplies one through the environment.
const IDENTITY_ENV: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "Plainbase Test"),
    ("GIT_AUTHOR_EMAIL", "test@plainbase.local"),
    ("GIT_AUTHOR_DATE", "@1780272000 +0000"),
    ("GIT_COMMITTER_NAME", "Plainbase Test"),
    ("GIT_COMMITTER_EMAIL", "test@plainbase.local"),
    ("GIT_COMMITTER_DATE", "@1780272000 +0000"),
];

fn path() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

/// Raw Git for the live-index reads the oracle does not offer (`status`, `write-tree` and the object format), outside the
/// executor.
fn raw_git(root: &Path, args: &[&str]) -> String {
    raw_git_with_home(root, None, args)
}

/// `raw_git`, with `HOME` set when given, for a repository hook that writes under it.
fn raw_git_with_home(root: &Path, home: Option<&Path>, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .envs(home.map(|home| ("HOME", home)))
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

/// Runs `args` through the executor and requires success.
fn run_ok(exec: &GitExecutor, args: &[&str]) {
    let result = exec.run(args, &[], None, None);
    assert!(result.ok(), "git {args:?} failed: {}", result.stderr);
}

fn set_local(exec: &GitExecutor, key: &str, value: &str) {
    run_ok(exec, &["config", "--local", key, value]);
}

/// A provider with the harness identity and clock and no maintenance, built with the constructor as the native suites do.
fn native_provider(repo: &GitRepo) -> GitCliHistoryProvider {
    GitCliHistoryProvider::new(
        repo.executor(),
        repo.root(),
        repo.home(),
        test_identity(),
        test_identity(),
        fixed_clock(FIXED_EPOCH_SECONDS),
    )
    // No background GC.
    .with_maintenance(Arc::new(|| Ok(())))
}

// The staging runs under a per-operation temp index, so the LIVE `.git/index` must be synced to HEAD after the commit:
// otherwise an external `git status` shows phantom staged deletions and a bare `git commit` could commit an empty or
// destructive tree. The working tree gets the bytes too, as the content store's write does before the commit, so status
// is fully clean.
#[test]
fn after_a_commit_on_a_fresh_repo_the_live_index_head_and_git_status_is_clean_no_phantom_deletions()
{
    let repo = GitRepo::new();
    let root = repo.root();
    let provider = provider_over(repo.executor(), root, repo.home());
    let bytes = b"live-index synced to head\n";
    // The content store's write, so the WORKING TREE matches the committed blob too.
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/page.md"), bytes).unwrap();

    provider.commit(&path(), bytes, None, None).unwrap();

    // No phantom staged deletions or modifications: the live index and the working tree both match HEAD.
    assert_eq!(kt::trim(&raw_git(root, &["status", "--porcelain"])), "");
    // The live index's tree (`write-tree` over the live index) is HEAD's tree.
    let live_index_tree = raw_git(root, &["write-tree"]);
    assert_eq!(
        kt::trim(&live_index_tree),
        GitOracle::open(root).commit("HEAD").tree
    );
}

// The idempotent path (the new tree equals HEAD's) must ALSO repair the live index. Crash-then-reconcile re-commits
// already-committed bytes: HEAD has them, so it is a no-op, but the live index would still show the page deleted or
// modified. The live index is staled so the page reads as a phantom deletion, then the SAME bytes are re-committed: the
// no-op branch repairs the index though no new commit is made.
#[test]
fn the_idempotent_no_op_recovery_path_repairs_the_live_index_git_status_clean_no_new_commit() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), root, repo.home());
    let bytes = b"recovered bytes\n";
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/page.md"), bytes).unwrap();
    provider.commit(&path(), bytes, None, None).unwrap();

    // Stale the live index so the saved path shows as a phantom deletion (the crash-residue state).
    run_ok(&exec, &["read-tree", "--empty"]);
    let staled = raw_git(root, &["status", "--porcelain"]);
    assert!(
        kt::lines(&staled).any(|line| kt::trim(line) == "D  docs/page.md"),
        "{staled}"
    );

    // Reconcile re-commits the SAME bytes: the no-op branch (tree unchanged) must still repair the index.
    let oracle = GitOracle::open(root);
    let before = oracle.head_commits().len();
    provider.commit(&path(), bytes, None, None).unwrap();
    // No new commit.
    assert_eq!(oracle.head_commits().len(), before);
    // The live index is repaired.
    assert_eq!(kt::trim(&raw_git(root, &["status", "--porcelain"])), "");
}

// When CONTENT_DIR is a SUBDIRECTORY of an outer git checkout (and the configuration forces Git on), `rev-parse
// --is-inside-work-tree` reports "true" against the ANCESTOR repo, so a rev-parse-based init guard would skip init and
// silently advance the surrounding checkout. The provider must instead `git init` a NESTED repo at CONTENT_DIR: the
// commit lands in CONTENT_DIR/.git and the outer repo is untouched.
#[test]
fn content_dir_nested_in_an_outer_repo_gets_its_own_nested_repo_the_outer_repo_is_never_mutated() {
    let outer_repo = GitRepo::new();
    let outer = outer_repo.root();
    let home = outer_repo.home();
    // An outer checkout with a commit, so it has a real HEAD and log to compare against.
    let outer_exec = outer_repo.executor();
    run_ok(&outer_exec, &["init"]);
    fs::write(outer.join("outer.md"), "outer\n").unwrap();
    provider_over(outer_exec, outer, home)
        .commit(
            &TreePath::require("outer.md").unwrap(),
            b"outer\n",
            None,
            None,
        )
        .unwrap();
    let outer_oracle = GitOracle::open(outer);
    let outer_head_before = outer_oracle
        .resolve("HEAD")
        .expect("the outer HEAD is born");
    let outer_log_before = outer_oracle.head_commits().len();

    // CONTENT_DIR is a subdirectory of the outer checkout, with NO .git of its own yet.
    let content = outer.join("content");
    fs::create_dir_all(&content).unwrap();
    assert!(!content.join(".git").exists());

    let content_exec = GitExecutor::new(&content, home);
    let provider = provider_over(content_exec, &content, home);
    provider
        .commit(
            &TreePath::require("page.md").unwrap(),
            b"nested\n",
            None,
            None,
        )
        .unwrap();

    // A nested repo was created at CONTENT_DIR.
    assert!(content.join(".git").exists());
    // The commit landed in CONTENT_DIR/.git, rooted at CONTENT_DIR (its path is relative to it).
    let nested = GitOracle::open(&content);
    let commits = nested.head_commits();
    assert_eq!(commits.len(), 1);
    assert_eq!(nested.tree_paths(&commits[0]), ["page.md"]);
    // The OUTER repo's HEAD and log are UNCHANGED: the nested commit never advanced it.
    assert_eq!(
        outer_oracle.resolve("HEAD").as_deref(),
        Some(outer_head_before.as_str())
    );
    assert_eq!(outer_oracle.head_commits().len(), outer_log_before);
}

// A commit on a DETACHED HEAD advances HEAD itself, with no branch ref: the head capture reports the detached HEAD (its
// symbolic full name is the literal `HEAD`, so there is no branch), and `update-ref --no-deref` moves HEAD.
#[test]
fn a_commit_on_a_detached_head_advances_the_detached_head_itself_not_a_branch() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), repo.root(), repo.home());
    // Born `main`.
    provider.commit(&path(), b"on main\n", None, None).unwrap();
    let oracle = GitOracle::open(repo.root());
    let main_tip_before = oracle.resolve("main").expect("main is born");
    run_ok(&exec, &["checkout", "--detach"]);
    // Sanity: HEAD is detached.
    assert_eq!(oracle.head_ref(), None);

    let ours = provider
        .commit(&path(), b"while detached\n", None, None)
        .unwrap();

    // HEAD now names our commit and stays detached; `main` did NOT move.
    assert_eq!(oracle.resolve("HEAD").as_deref(), Some(ours.sha.as_str()));
    assert_eq!(oracle.head_ref(), None);
    assert_eq!(
        oracle.resolve("main").as_deref(),
        Some(main_tip_before.as_str())
    );
}

// A SHA-256 repo (64-hex object ids) round-trips a commit: SHA parsing must accept 64 hex digits, the seed, commit-tree
// and update-ref plumbing must carry them, and the unborn create-compare-and-swap must expect the 64-zero object id. The
// repo is initialized with --object-format=sha256 first, so the provider finds `.git` and skips its own init.
#[test]
fn a_sha256_repo_round_trips_a_commit_first_commit_a_second_64_hex_ids_throughout_r6e() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    // The object format is fixed at init time.
    run_ok(
        &exec,
        &["init", "--object-format=sha256", "-b", "main", "."],
    );
    assert_eq!(
        kt::trim(&raw_git(
            repo.root(),
            &["rev-parse", "--show-object-format"]
        )),
        "sha256"
    );

    let provider = provider_over(exec, repo.root(), repo.home());
    // Unborn: the create-compare-and-swap expects 64 zeros.
    let first = provider
        .commit(&path(), b"sha256 first\n", None, None)
        .unwrap();
    assert_eq!(kt::utf16_len(&first.sha), 64);
    let second = provider
        .commit(&path(), b"sha256 second\n", None, None)
        .unwrap();
    assert_eq!(kt::utf16_len(&second.sha), 64);

    let oracle = GitOracle::open(repo.root());
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 2);
    assert_eq!(oracle.resolve("HEAD").as_deref(), Some(second.sha.as_str()));
    // Byte fidelity holds on sha256 too.
    assert_eq!(
        oracle.blob_bytes(&commits[0], "docs/page.md"),
        Some(b"sha256 second\n".to_vec())
    );
}

// A REAL stdin, temp-index and root-commit round trip through the production provider against a temp repo, proving
// the plumbing works end to end rather than a hollow `git --version`.
#[test]
fn a_real_commit_round_trips_through_git_cli_history_provider_in_the_native_image() {
    let repo = GitRepo::new();
    let provider = native_provider(&repo);
    let bytes = b"native round-trip\n";
    // Unborn HEAD: a root commit through `read-tree --empty`, no -p.
    let commit = provider.commit(&path(), bytes, None, None).unwrap();

    // One commit reachable from HEAD, and it is the one we created.
    let oracle = GitOracle::open(repo.root());
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 1, "expected exactly one commit");
    assert_eq!(oracle.resolve("HEAD").as_deref(), Some(commit.sha.as_str()));
    assert_eq!(commit.author.name, "Plainbase");
    // Byte fidelity: the committed blob equals the hook bytes (filter-free stdin staging).
    assert_eq!(
        oracle.blob_bytes(&commits[0], "docs/page.md"),
        Some(bytes.to_vec()),
        "committed blob must equal the hook bytes"
    );
}

// Not in the Kotlin suite: an identity is bytes in a commit object, and one another writer stored in Latin-1 without an
// encoding header is not UTF-8. The provider reads commits back through the lenient decode, as the JVM server did, so a
// no-op re-commit over such a HEAD returns its author name with the replacement character while the stored bytes stay
// as written.
#[test]
fn a_no_op_re_commit_over_a_head_with_a_non_utf_8_author_name_returns_it_leniently_decoded() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let bytes = b"adopted from another writer\n";
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/page.md"), bytes).unwrap();
    run_ok(&exec, &["init"]);
    run_ok(&exec, &["add", "--", "docs/page.md"]);
    let tree = exec.run(&["write-tree"], &[], None, None);
    assert!(tree.ok(), "{}", tree.stderr);
    // `git commit` and `commit-tree` read identity bytes that are not UTF-8 as Latin-1 and store them re-encoded as
    // UTF-8, so the object is written directly.
    let object = [
        b"tree ".as_slice(),
        kt::trim(&tree.stdout_text()).as_bytes(),
        b"\nauthor Jos\xE9 <test@plainbase.local> 1780272000 +0000\n",
        b"committer Plainbase Test <test@plainbase.local> 1780272000 +0000\n\nadopted\n",
    ]
    .concat();
    let written = exec.run(
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        &[],
        Some(&object),
        None,
    );
    assert!(written.ok(), "{}", written.stderr);
    let seed = kt::trim(&written.stdout_text()).to_owned();
    run_ok(&exec, &["update-ref", "HEAD", seed.as_str()]);
    let oracle = GitOracle::open(root);
    assert_eq!(oracle.resolve("HEAD").as_deref(), Some(seed.as_str()));

    let commit = provider_over(exec, root, repo.home())
        .commit(&path(), bytes, None, None)
        .unwrap();

    // The same bytes: the no-op path returned the existing HEAD commit.
    assert_eq!(commit.sha, seed);
    assert_eq!(commit.author.name, "Jos\u{FFFD}");
    assert_eq!(oracle.commit("HEAD").author.name, b"Jos\xE9");
}

// The installed Git controls for the executor's shared foreground settings run real Git processes over disposable
// repositories; the only synthetic edge is the explicitly forced primary failure in the fallback case.

#[test]
fn real_git_provider_save_preserves_bytes_and_a_clean_live_index_with_foreground_pins() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    assert!(exec.version_probe().ok(), "installed Git must be runnable");
    assert!(
        exec.run(&["init"], &[], None, None).ok(),
        "the disposable repository must initialize"
    );
    set_local(&exec, "core.fsmonitor", "true");
    let effective = exec.run(
        &[
            "config",
            "--show-origin",
            "--show-scope",
            "--get-regexp",
            "^(maintenance|gc)\\.autodetach$|^core\\.fsmonitor$",
        ],
        &[],
        None,
        None,
    );
    assert!(
        effective.ok(),
        "pinned foreground settings must be readable"
    );
    let effective = effective.stdout_text();
    assert!(
        effective.contains("maintenance.autodetach false"),
        "{effective}"
    );
    assert!(effective.contains("gc.autodetach false"), "{effective}");
    assert_fsmonitor_pinned_off_over_local_true(&effective);

    let path = TreePath::require("docs/native-foreground.md").unwrap();
    let bytes = b"native foreground save\n";
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join(path.value()), bytes).unwrap();
    let commit = native_provider(&repo)
        .commit(&path, bytes, None, None)
        .unwrap();

    let oracle = GitOracle::open(root);
    assert_eq!(oracle.resolve("HEAD").as_deref(), Some(commit.sha.as_str()));
    assert_eq!(
        oracle.blob_bytes(&oracle.commit("HEAD"), &path.value()),
        Some(bytes.to_vec())
    );
    let status = exec.run(&["status", "--porcelain"], &[], None, None);
    assert!(status.ok(), "{}", status.stderr);
    assert_eq!(status.stdout_text(), "");
    assert_eq!(fs::read(root.join(path.value())).unwrap(), bytes);
}

#[test]
fn installed_git_honors_both_detach_pins_over_local_true_values_and_performs_real_primary_work() {
    let repo = GitRepo::new();
    let (root, home) = (repo.root(), repo.home());
    let exec = repo.executor();
    assert!(exec.version_probe().ok());
    run_ok(&exec, &["init"]);
    set_local(&exec, "maintenance.autoDetach", "true");
    set_local(&exec, "gc.autoDetach", "true");

    let provider = provider_over(exec.clone(), root, home);
    for n in 0..4 {
        let page = TreePath::require(&format!("docs/primary-{n}.md")).unwrap();
        provider
            .commit(&page, format!("primary-{n}\n").as_bytes(), None, None)
            .unwrap();
    }
    set_local(&exec, "maintenance.loose-objects.auto", "-1");
    set_local(&exec, "maintenance.loose-objects.enabled", "true");
    set_local(&exec, "maintenance.gc.enabled", "false");

    let effective = exec.run(
        &[
            "config",
            "--show-origin",
            "--show-scope",
            "--get-regexp",
            "^(maintenance|gc)\\.autodetach$",
        ],
        &[],
        None,
        None,
    );
    assert!(effective.ok(), "{}", effective.stderr);
    let effective = effective.stdout_text();
    for expected in [
        "maintenance.autodetach true",
        "gc.autodetach true",
        "maintenance.autodetach false",
        "gc.autodetach false",
    ] {
        assert!(effective.contains(expected), "{expected}:\n{effective}");
    }

    let trace = home.join("primary-trace.json");
    let primary = exec.run(
        &["maintenance", "run", "--auto", "--quiet"],
        &[("GIT_TRACE2_EVENT", utf8_path(&trace))],
        None,
        None,
    );
    assert!(primary.ok(), "{}", primary.stderr);

    let trace = fs::read_to_string(&trace).unwrap();
    assert!(trace.contains("\"name\":\"pack-objects\""), "{trace}");
    assert!(trace.contains("\"child_exit\""), "{trace}");
    let stats = object_stats(&exec);
    assert!(stats["packs"] > 0, "{stats:?}");
    assert!(stats["in-pack"] > 0, "{stats:?}");
}

#[test]
fn forced_primary_failure_delegates_fallback_to_real_git_and_records_automatic_pack_work() {
    let repo = GitRepo::new();
    let (root, home) = (repo.root(), repo.home());
    let exec = repo.executor();
    run_ok(&exec, &["init"]);
    set_local(&exec, "maintenance.autoDetach", "true");
    set_local(&exec, "gc.autoDetach", "true");

    let effective = exec.run(
        &[
            "config",
            "--show-origin",
            "--show-scope",
            "--get-regexp",
            "^(maintenance|gc)\\.autodetach$",
        ],
        &[],
        None,
        None,
    );
    assert!(effective.ok(), "{}", effective.stderr);
    let effective = effective.stdout_text();
    let effective_lines: Vec<&str> = kt::lines(&effective)
        .filter(|line| !kt::is_blank(line))
        .collect();
    let count = |origin: &[&str], setting: &str| {
        effective_lines
            .iter()
            .filter(|line| {
                origin.iter().all(|part| line.contains(part))
                    && kt::trim_end(line).ends_with(setting)
            })
            .count()
    };
    let local = ["local", ".git/config"];
    let command_line = ["command line:"];
    assert_eq!(
        count(&local, "maintenance.autodetach true"),
        1,
        "{effective}"
    );
    assert_eq!(count(&local, "gc.autodetach true"), 1, "{effective}");
    assert_eq!(
        count(&command_line, "maintenance.autodetach false"),
        1,
        "{effective}"
    );
    assert_eq!(
        count(&command_line, "gc.autodetach false"),
        1,
        "{effective}"
    );
    for key in ["maintenance.autoDetach", "gc.autoDetach"] {
        let resolved = exec.run(&["config", "--get", key], &[], None, None);
        assert!(resolved.ok(), "{}", resolved.stderr);
        assert_eq!(kt::trim(&resolved.stdout_text()), "false");
    }

    let provider = provider_over(exec.clone(), root, home);
    for n in 0..4 {
        let page = TreePath::require(&format!("docs/packed-{n}.md")).unwrap();
        provider
            .commit(&page, format!("packed-{n}\n").as_bytes(), None, None)
            .unwrap();
    }
    run_ok(&exec, &["repack", "-ad"]);
    for n in 0..4 {
        let page = TreePath::require(&format!("docs/loose-{n}.md")).unwrap();
        provider
            .commit(&page, format!("loose-{n}\n").as_bytes(), None, None)
            .unwrap();
    }

    let listing = exec
        .run(&["rev-list", "--objects", "--all"], &[], None, None)
        .stdout_text();
    let object_ids: IndexSet<&str> = kt::lines(&listing)
        .map(|line| line.split_once(' ').map_or(line, |(id, _)| id))
        .filter(|id| is_sha1_object_id(id))
        .collect();
    let packed_objects = format!("{}\n", Vec::from_iter(object_ids).join("\n"));
    for prefix in ["foreground-one", "foreground-two"] {
        let pack = format!(".git/objects/pack/{prefix}");
        let packed = exec.run(
            &["pack-objects", "--revs", "--no-reuse-object", pack.as_str()],
            &[],
            Some(packed_objects.as_bytes()),
            None,
        );
        assert!(packed.ok(), "{}", packed.stderr);
    }
    for n in 0..3 {
        let hashed = exec.run(
            &["hash-object", "-w", "--stdin"],
            &[],
            Some(format!("unreachable-{n}\n").as_bytes()),
            None,
        );
        assert!(hashed.ok(), "{}", hashed.stderr);
    }
    set_local(&exec, "gc.auto", "1");
    set_local(&exec, "gc.autoPackLimit", "1");
    let before = object_stats(&exec);
    assert!(before["packs"] > 1, "{before:?}");
    assert!(before["count"] > 0, "{before:?}");

    // The executor has no seam to stub one call, so a stand-in git binary forces the primary failure: it records each
    // maintenance call made with exactly the executor's pinned options, fails `maintenance run --auto --quiet` with exit
    // 17, and runs `gc --auto` through the installed git with a trace2 event log at `fallback-trace.json`.
    let observed = GitExecutor::with_options(
        root,
        home,
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        install_forced_primary_failure_git(home),
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    );

    run_auto_maintenance(&observed);

    let calls = fs::read_to_string(home.join("maintenance-calls")).unwrap();
    let called = |args: &str| kt::lines(&calls).filter(|line| *line == args).count();
    assert_eq!(called("maintenance run --auto --quiet"), 1, "{calls}");
    assert_eq!(called("gc --auto"), 1, "{calls}");
    let (after, settled) = await_automatic_work(&exec, &before);
    let fallback_trace = fs::read_to_string(home.join("fallback-trace.json"))
        .unwrap_or_else(|_| "<absent>".to_owned());
    let counts = format!("before={before:?} after={after:?}\n{fallback_trace}");
    assert!(
        after["packs"] < before["packs"] || after["count"] < before["count"],
        "{counts}"
    );
    assert_eq!(after["count"], 0, "{counts}");
    // The positive completion observation: the counts settled before the timeout.
    assert!(settled, "{counts}");
}

#[test]
fn provider_save_and_live_index_sync_preserve_adopted_bytes_while_hook_and_built_in_fsmonitor_stay_disabled()
 {
    let repo = GitRepo::new();
    let (root, home) = (repo.root(), repo.home());
    let exec = repo.executor();
    let path = TreePath::require("docs/adopted.md").unwrap();
    let file = root.join(path.value());
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"adopted before\n").unwrap();
    run_ok(&exec, &["init"]);
    run_ok(&exec, &["add", "--", path.value().as_str()]);
    let seeded = exec.run(&["commit", "-m", "adopted seed"], &IDENTITY_ENV, None, None);
    assert!(seeded.ok(), "{}", seeded.stderr);

    let hook = home.join("recording-fsmonitor-hook.sh");
    let receipt = home.join("fsmonitor-receipt");
    install_script(&hook, RECORDING_FSMONITOR_HOOK);
    set_local(&exec, "core.fsmonitor", utf8_path(&hook));
    set_local(&exec, "core.fsmonitorHookVersion", "2");

    let new_bytes = b"adopted after\n";
    fs::write(&file, new_bytes).unwrap();
    let saved = provider_over(exec.clone(), root, home)
        .commit(&path, new_bytes, None, None)
        .unwrap();
    assert!(
        !receipt.exists(),
        "the hook ran: {}",
        fs::read_to_string(&receipt).unwrap_or_default()
    );
    let status = exec.run(&["status", "--porcelain"], &[], None, None);
    assert!(status.ok(), "{}", status.stderr);
    assert_eq!(status.stdout_text(), "");
    assert_eq!(fs::read(&file).unwrap(), new_bytes);

    let oracle = GitOracle::open(root);
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].id, saved.sha);
    assert_eq!(
        oracle.blob_bytes(&commits[0], &path.value()),
        Some(new_bytes.to_vec())
    );
    run_ok(&exec, &["write-tree"]);
    // Control: the same local config without the executor's pins runs the hook, so the absent receipt above means the
    // pins kept it off, not that the hook could not run or write.
    raw_git_with_home(root, Some(home), &["status", "--porcelain"]);
    let receipt_text = fs::read_to_string(&receipt).expect("unpinned git ran the hook");
    assert!(receipt_text.starts_with("fsmonitor 2 "), "{receipt_text}");

    set_local(&exec, "core.fsmonitor", "true");
    if let Err(failure) = fs::remove_file(&receipt) {
        assert_eq!(failure.kind(), io::ErrorKind::NotFound, "{failure}");
    }
    let built_in_effective = exec.run(
        &[
            "config",
            "--show-origin",
            "--show-scope",
            "--get-regexp",
            "^core\\.fsmonitor$",
        ],
        &[],
        None,
        None,
    );
    assert!(built_in_effective.ok(), "{}", built_in_effective.stderr);
    assert_fsmonitor_pinned_off_over_local_true(&built_in_effective.stdout_text());
    let built_in_status = exec.run(&["status", "--porcelain"], &[], None, None);
    assert!(built_in_status.ok(), "{}", built_in_status.stderr);
    assert_eq!(built_in_status.stdout_text(), "");
    assert!(!receipt.exists());
    assert!(!root.join(".git/fsmonitor--daemon.ipc").exists());
}

/// The effective `core.fsmonitor` lines: the repository's own `true` and the executor's command-line pin, which sets it
/// to the empty value and so wins.
fn assert_fsmonitor_pinned_off_over_local_true(effective: &str) {
    let core_lines: Vec<&str> = kt::lines(effective)
        .filter(|line| line.contains("core.fsmonitor"))
        .collect();
    assert_eq!(core_lines.len(), 2, "{effective}");
    let local = core_lines
        .iter()
        .filter(|line| {
            line.contains("local")
                && line.contains(".git/config")
                && kt::trim_end(line).ends_with("core.fsmonitor true")
        })
        .count();
    assert_eq!(local, 1, "{effective}");
    let command_line: Vec<&&str> = core_lines
        .iter()
        .filter(|line| line.contains("command line:"))
        .collect();
    assert_eq!(command_line.len(), 1, "{effective}");
    let setting = command_line[0]
        .rsplit_once('\t')
        .map_or(*command_line[0], |(_, setting)| setting);
    assert_eq!(kt::trim(setting), "core.fsmonitor", "{effective}");
}

/// `count-objects -v` as a map from each field to its value; a line without a space or an integer value is skipped.
fn object_stats(exec: &GitExecutor) -> IndexMap<String, i32> {
    let text = exec
        .run(&["count-objects", "-v"], &[], None, None)
        .stdout_text();
    kt::lines(&text)
        .filter_map(|line| {
            let (key, value) = line.split_once(' ')?;
            let key = key.strip_suffix(':').unwrap_or(key);
            let value = kt::to_int_or_null(kt::trim(value))?;
            (!key.is_empty()).then(|| (key.to_owned(), value))
        })
        .collect()
}

/// Polls the object counts until the automatic work has reduced the packs or loose objects, no loose object is left and
/// the counts stay unchanged for a short while, or the timeout passes. Returns the last counts seen and whether they
/// settled (`false` after the timeout). Nothing in the Rust server interrupts threads, so the sleeps need no interrupt
/// handling.
fn await_automatic_work(
    exec: &GitExecutor,
    before: &IndexMap<String, i32>,
) -> (IndexMap<String, i32>, bool) {
    let deadline = Instant::now() + AUTOMATIC_WORK_TIMEOUT;
    let mut latest = object_stats(exec);
    while Instant::now() < deadline {
        let reduced = latest["packs"] < before["packs"] || latest["count"] < before["count"];
        if reduced && latest["count"] == 0 {
            thread::sleep(WORK_STABILITY);
            let stable = object_stats(exec);
            if stable == latest {
                return (stable, true);
            }
            latest = stable;
        } else {
            thread::sleep(WORK_POLL);
            latest = object_stats(exec);
        }
    }
    (latest, false)
}

/// A whole-string match of 40 lowercase hex digits: a SHA-1 object id. Every byte must be ASCII, so the byte count is
/// the character count.
fn is_sha1_object_id(token: &str) -> bool {
    token.len() == 40
        && token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Writes the stand-in git into `home` with the installed git's absolute path filled in, and returns its path.
fn install_forced_primary_failure_git(home: &Path) -> PathBuf {
    let shim = home.join("forced-primary-failure-git.sh");
    let script = FORCED_PRIMARY_FAILURE_GIT.replace("@INSTALLED_GIT@", utf8_path(&installed_git()));
    install_script(&shim, &script);
    shim
}

/// The `git` the executor would run, found on this process's PATH.
fn installed_git() -> PathBuf {
    let search = std::env::var_os("PATH").expect("PATH is set");
    std::env::split_paths(&search)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .map(|git| std::path::absolute(git).unwrap())
        .expect("git is on PATH")
}

fn utf8_path(path: &Path) -> &str {
    path.to_str().expect("temp paths are UTF-8")
}
