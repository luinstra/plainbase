//! The read path, startup gate and history port of the git history provider over a real `git`: `log` and `diff`, the
//! absence oracle's deletion read, `head_blobs`, `blob_id` and the version floor, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt`,
//! `server/src/test/kotlin/com/plainbase/frameworks/git/HistoryGateCheckTest.kt` and the native suites
//! `GitHistoryReadNativeSmokeTest`, `GitAbsenceOracleNativeTest` and `DiscussionGitCommitNativeTest` under
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/`. Commits are read back through the raw-git oracle.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_oracle::GitOracle;
use git_repo::{FIXED_EPOCH_SECONDS, GitRepo, fixed_clock, install_script, test_identity};
use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{HistoryError, HistoryProvider};
use plainbase_git::{
    GitCliHistoryProvider, GitError, GitExecutor, RepoPathError, RepoPathResolver,
};
use provider::{ProviderOver, provider_over};
use time::{Date, Month};

macro_rules! stand_in {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/provider_reads/",
            $name
        ))
    };
}

fn page() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

/// Writes a git stand-in into `dir`: `values` become shell variables ahead of `body`. The executor clears the child's
/// environment, so the test process's PATH is exported first; otherwise the stand-in's own `git` would come from the
/// shell's default search path (on macOS the system git), not the git the executor and the oracle run. Values are
/// single-quoted, so no byte of them is expanded; an embedded quote closes, escapes and reopens the quoting.
fn install_git(dir: &Path, body: &str, values: &[(&str, &str)]) -> PathBuf {
    let quote = |value: &str| format!("'{}'", value.replace('\'', r"'\''"));
    let mut script = "#!/bin/sh\n".to_owned();
    if let Ok(path) = std::env::var("PATH") {
        script += &format!("export PATH={}\n", quote(&path));
    }
    for (name, value) in values {
        script += &format!("{name}={}\n", quote(value));
    }
    script += body;
    let file = dir.join("provider-reads-git.sh");
    install_script(&file, &script);
    file
}

/// An executor over the repository, homed in its git-home like the harness executor, that runs `git` as its binary.
fn stand_in_executor(repo: &GitRepo, git: &Path) -> GitExecutor {
    GitExecutor::with_options(
        repo.root(),
        repo.home(),
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        git,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    )
}

/// Runs a setup step through the executor and requires it to succeed.
fn git_ok(exec: &GitExecutor, args: &[&str]) {
    let result = exec.run(args, &[], None, None);
    assert!(result.ok(), "git {args:?} failed: {}", result.stderr);
}

fn utf8(path: &Path) -> &str {
    path.to_str().expect("temp paths are UTF-8")
}

#[test]
fn a_transient_object_format_probe_failure_is_retried_by_a_later_blob_id() {
    let repo = GitRepo::new();
    let failed_probe = repo.root().join("failed-object-format-probe");
    let git = install_git(
        repo.home(),
        stand_in!("object-format-retry.sh"),
        &[
            ("failed_probe", utf8(&failed_probe)),
            ("root", utf8(repo.root())),
        ],
    );
    let exec = stand_in_executor(&repo, &git);
    git_ok(&exec, &["init"]);
    let provider = provider_over(exec, repo.root(), repo.home());
    let bytes = b"retry the object format probe\n";

    assert_eq!(provider.blob_id(bytes), None);
    // The stand-in failed that probe, rather than the provider skipping it.
    assert!(failed_probe.exists());
    assert!(provider.blob_id(bytes).is_some());
}

#[test]
fn log_returns_the_files_commits_newest_first_one_record_per_commit_jgit_oracle() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    for n in 0..3 {
        provider
            .commit(&page(), format!("version {n}\n").as_bytes(), None, None)
            .unwrap();
    }

    let log = provider.log(&page(), None).unwrap();
    assert_eq!(log.len(), 3);
    let oracle: Vec<String> = GitOracle::open(repo.root())
        .head_commits()
        .into_iter()
        .map(|commit| commit.id)
        .collect();
    let shas: Vec<String> = log.into_iter().map(|commit| commit.sha).collect();
    assert_eq!(shas, oracle);
}

#[test]
fn log_of_an_unborn_repo_is_empty() {
    let repo = GitRepo::new();
    git_ok(&repo.executor(), &["init"]);
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    assert_eq!(provider.log(&page(), None).unwrap(), Vec::new());
}

#[test]
fn log_surfaces_an_operational_git_failure_instead_of_returning_empty() {
    let repo = GitRepo::new();
    let git = install_git(
        repo.home(),
        stand_in!("fatal-subcommand.sh"),
        &[
            ("subcommand", "log"),
            ("stderr", "fatal: unable to read tree object"),
        ],
    );
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());

    let failure = provider
        .log(&page(), None)
        .expect_err("an operational log failure surfaces");
    let HistoryError::Command(command) = &failure else {
        panic!("a failed log reaches the port as a command failure, got {failure:?}");
    };
    assert_eq!(
        command.source().and_then(|source| source.downcast_ref()),
        Some(&GitError::Command {
            step: "log".to_owned(),
            exit_code: 128,
            stderr: "fatal: unable to read tree object\n".to_owned(),
        })
    );
}

#[test]
fn log_and_diff_round_trip_through_git_cli_history_provider_in_the_native_image() {
    let repo = GitRepo::new();
    let provider = GitCliHistoryProvider::new(
        repo.executor(),
        repo.root(),
        repo.home(),
        test_identity(),
        test_identity(),
        fixed_clock(FIXED_EPOCH_SECONDS),
    )
    .with_maintenance(Arc::new(|| Ok(())));

    provider
        .commit(&page(), b"first line\n", None, None)
        .unwrap();
    provider
        .commit(&page(), b"second line\n", None, None)
        .unwrap();

    let log = provider.log(&page(), None).unwrap();
    assert_eq!(log.len(), 2, "expected two commits in the log");
    let newer = &log[0].sha;
    let older = &log[1].sha;
    assert_eq!(
        GitOracle::open(repo.root()).resolve("HEAD").as_ref(),
        Some(newer),
        "newest-first ordering"
    );

    let diff = provider.diff(older, newer, &page()).unwrap();
    assert!(
        diff.unified_diff.contains("-first line"),
        "diff must show the removed line"
    );
    assert!(
        diff.unified_diff.contains("+second line"),
        "diff must show the added line"
    );
}

#[test]
fn git_mode_on_with_a_too_old_git_fails_the_gate_with_an_actionable_upgrade_message() {
    // No `.git`, so only the version check applies; the stand-in reports the Ubuntu 20.04 version.
    let repo = GitRepo::new();
    let git = install_git(repo.home(), stand_in!("too-old-git.sh"), &[]);
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());

    let failure = provider
        .gate_check()
        .expect_err("a git below the floor is refused");
    let HistoryError::Other(other) = &failure else {
        panic!("a gate refusal reaches the port as Other, got {failure:?}");
    };
    let Some(GitError::Unavailable(message)) = other.downcast_ref() else {
        panic!("a gate refusal is the unavailable-git failure, got {other:?}");
    };
    assert!(message.contains("2.31"));
    assert!(message.contains("2.25"));
    assert!(message.contains("PLAINBASE_GIT_ENABLED=false"));
    assert_eq!(
        message,
        "Git mode requires git >= 2.31 (for --diff-merges=first-parent, used by Plainbase history reads); found 2.25. \
         Upgrade git, or set PLAINBASE_GIT_ENABLED=false to run without history."
    );
}

#[test]
fn deleted_in_git_rm_shows_d_a_plain_git_mv_shows_only_the_old_md_path_non_md_deletions_are_dropped()
 {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let write = |path: &str, content: &str| {
        let target = repo.root().join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, content).unwrap();
    };
    // Stages everything and commits with a pinned identity (the executor nulls git's global config), returning HEAD.
    let commit_all = |message: &str| {
        git_ok(&exec, &["add", "-A"]);
        git_ok(
            &exec,
            &[
                "-c",
                "user.name=Plainbase Test",
                "-c",
                "user.email=test@plainbase.local",
                "commit",
                "-m",
                message,
            ],
        );
        GitExecutor::parse_sha(&exec.run(&["rev-parse", "HEAD"], &[], None, None).stdout)
            .expect("HEAD names a commit")
    };

    git_ok(&exec, &["init"]);
    write("guides/a.md", "a\n");
    write("guides/keep.md", "k\n");
    write("note.txt", "n\n");
    let base = commit_all("c1");

    git_ok(&exec, &["rm", "guides/a.md", "note.txt"]);
    let after_rm = commit_all("rm");
    // note.txt is dropped.
    assert_eq!(
        provider.deleted_in(&base, &after_rm),
        Some(IndexSet::from([TreePath::require("guides/a.md").unwrap()]))
    );

    // A plain `git mv` (the --no-renames flag is OUR diff's, not mv's): the range is D keep.md + A moved.md, and only the
    // old path is returned; the new path's file is what the pass's witness refutes with.
    git_ok(&exec, &["mv", "guides/keep.md", "guides/moved.md"]);
    let after_mv = commit_all("mv");
    assert_eq!(
        provider.deleted_in(&after_rm, &after_mv),
        Some(IndexSet::from([
            TreePath::require("guides/keep.md").unwrap()
        ]))
    );
}

#[test]
fn head_blobs_lists_committed_files_and_verifies_an_unborn_head() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    provider.prepare().unwrap();
    let directory =
        TreePath::require(".plainbase/discussions/01900000-0000-7000-8000-000000000021").unwrap();
    assert_eq!(
        provider.head_blobs(std::slice::from_ref(&directory)),
        Some(Default::default())
    );

    let path = directory.resolve_child("discussion.md").unwrap();
    provider
        .commit(&path, b"native boot marker\n", None, None)
        .unwrap();

    let blobs = provider
        .head_blobs(std::slice::from_ref(&directory))
        .expect("a born HEAD's tree verifies");
    assert_eq!(blobs.len(), 1);
    assert!(blobs.contains_key(&path));
}

// Not in the Kotlin suite: the resolver runs for every dir before any git process, and its failure or panic answers
// "cannot verify".
#[test]
fn a_failing_resolver_and_a_panicking_resolver_each_answer_none_with_no_git_process_started() {
    let repo = GitRepo::new();
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), b"seed\n", None, None)
        .unwrap();
    let calls = repo.home().join("calls");
    let git = install_git(
        repo.home(),
        stand_in!("recording-git.sh"),
        &[("calls", utf8(&calls))],
    );
    let dirs = [TreePath::require("docs").unwrap()];

    // Control: with the default resolver the same stand-in runs git and the tree verifies.
    let control = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());
    assert_eq!(control.head_blobs(&dirs).map(|blobs| blobs.len()), Some(1));
    assert!(calls.exists(), "the stand-in records the calls it runs");
    fs::remove_file(&calls).unwrap();

    let failing: RepoPathResolver =
        Arc::new(|_| Err(RepoPathError::new("object history callbacks are not armed")));
    let panicking: RepoPathResolver = Arc::new(|_| panic!("the resolver panicked"));
    for resolver in [failing, panicking] {
        let provider = ProviderOver {
            repo_path: Some(resolver),
            ..ProviderOver::default()
        }
        .build(stand_in_executor(&repo, &git), repo.root(), repo.home());
        assert_eq!(provider.head_blobs(&dirs), None);
        assert!(!calls.exists(), "no git process ran");
    }
}

// Not in the Kotlin suite: the port reaches the provider's own methods, including the reads the port defaults to
// "cannot verify".
#[test]
fn the_history_port_reaches_the_providers_own_commit_and_reads() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let port: &dyn HistoryProvider = &provider;
    let bytes = b"through the port\n";

    assert!(port.enabled());
    let commit = port
        .commit(&page(), bytes, None, None)
        .unwrap()
        .expect("the git provider records a commit");
    assert_eq!(port.log(&page(), None).unwrap(), vec![commit.clone()]);
    assert_eq!(port.current_head(), Some(commit.sha.clone()));
    let docs = [TreePath::require("docs").unwrap()];
    assert_eq!(port.head_blobs(&docs).map(|blobs| blobs.len()), Some(1));
    // The committed blob holds these bytes, so its stored id is the expected blob id.
    let stored = GitOracle::open(repo.root()).resolve("HEAD:docs/page.md");
    assert!(stored.is_some());
    assert_eq!(port.blob_id(bytes), stored);
}

// Not in the Kotlin suite: git accepts a commit time one second past the year 9999, and the commit stays listed with its
// times clamped to the last representable whole second. Git refuses a negative epoch date (`invalid date format`), so
// there is no below-range case to commit.
#[test]
fn a_commit_dated_past_the_year_9999_is_listed_with_its_times_clamped_to_the_last_whole_second() {
    const PAST_9999: [(&str, &str); 6] = [
        ("GIT_AUTHOR_NAME", "Ext"),
        ("GIT_AUTHOR_EMAIL", "ext@example.com"),
        ("GIT_AUTHOR_DATE", "@253402300800 +0000"),
        ("GIT_COMMITTER_NAME", "Ext"),
        ("GIT_COMMITTER_EMAIL", "ext@example.com"),
        ("GIT_COMMITTER_DATE", "@253402300800 +0000"),
    ];
    let repo = GitRepo::new();
    let exec = repo.executor();
    git_ok(&exec, &["init"]);
    fs::create_dir_all(repo.root().join("docs")).unwrap();
    fs::write(repo.root().join("docs/page.md"), "far future\n").unwrap();
    git_ok(&exec, &["add", "-A"]);
    let committed = exec.run(&["commit", "-m", "far future"], &PAST_9999, None, None);
    assert!(committed.ok(), "git commit failed: {}", committed.stderr);
    // Control: git stored the time past the representable range.
    let head = GitOracle::open(repo.root()).commit("HEAD");
    assert_eq!(head.author.when, 253_402_300_800);
    assert_eq!(head.committer.when, 253_402_300_800);

    let log = provider_over(repo.executor(), repo.root(), repo.home())
        .log(&page(), None)
        .unwrap();
    let last_whole_second = Date::from_calendar_date(9999, Month::December, 31)
        .unwrap()
        .with_hms(23, 59, 59)
        .unwrap()
        .assume_utc();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].sha, head.id);
    assert_eq!(log[0].author_time, last_whole_second);
    assert_eq!(log[0].committer_time, last_whole_second);
    assert_eq!(log[0].message, "far future");
}
