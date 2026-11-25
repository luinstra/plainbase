//! The discussion commit of the git history provider on an unborn HEAD, and a HEAD read that fails on a born one: the
//! unborn tests of `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionCommitTest.kt` and the commit tests of
//! the native suite `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/DiscussionGitCommitNativeTest.kt`, run as
//! ordinary tests over a real `git`, with git shims standing in for a failing or refused step. Stored commits, refs,
//! trees and blobs are read back through the raw-git oracle.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use git_oracle::GitOracle;
use git_repo::{GitRepo, install_script, test_identity};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitOutcome, HistoryChange, HistoryError};
use plainbase_domain::kt;
use plainbase_git::{GitError, GitExecutor};
use provider::provider_over;

macro_rules! shim {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_commit_unborn/",
            $name
        ))
    };
}

/// Writes a git stand-in into `home`: the prelude finds the subcommand (`$sub`) past the executor's leading `-c` and
/// `-C` options, `values` become shell variables, and `behavior` decides what each subcommand does.
fn install_shim(home: &Path, behavior: &str, values: &[(&str, &str)]) -> PathBuf {
    // The discussion commit suite's prelude: the same header in Kotlin's `installShim` and `installNativeShim`.
    let mut script = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/discussion_commit/shim-prelude.sh"
    ))
    .to_owned();
    // The executor clears the child's environment, so without this the shim's own `git` would come from the shell's
    // default search path (on macOS the system git), not the git the executor and the oracle run.
    // Single-quoted, so no byte of it is expanded; an embedded quote closes, escapes and reopens the quoting.
    if let Ok(path) = std::env::var("PATH") {
        script += &format!("export PATH='{}'\n", path.replace('\'', r"'\''"));
    }
    for (name, value) in values {
        script += &format!("{name}=\"{value}\"\n");
    }
    script += behavior;
    let file = home.join("discussion-git-shim.sh");
    install_script(&file, &script);
    file
}

/// An executor over the repository that runs `shim` as its git, with every other option at its default.
fn shim_executor(repo: &GitRepo, shim: &Path) -> GitExecutor {
    GitExecutor::with_options(
        repo.root(),
        repo.home(),
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        shim,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    )
}

fn head(repo: &GitRepo) -> String {
    GitOracle::open(repo.root())
        .resolve("HEAD")
        .expect("HEAD resolves")
}

/// The commit moved the branch HEAD names rather than detaching HEAD at `sha`. The branch is read from the repository,
/// never assumed to be git's default name. It is read after the commit because reading it first needs `prepare`, which
/// would skip the commit's own init; the provider's commit path never rewrites HEAD's symbolic target.
fn assert_branch_moved(repo: &GitRepo, sha: &str) {
    let oracle = GitOracle::open(repo.root());
    let branch = oracle
        .head_ref()
        .expect("HEAD is still a symbolic ref, not detached at the commit");
    assert_eq!(oracle.resolve(&branch).as_deref(), Some(sha));
}

/// The stand-in that fails the first combined HEAD read (`rev-parse ... --symbolic-full-name ...`) with exit 128 and
/// tallies every update-ref call.
fn failed_combined_head_read_shim(repo: &GitRepo, update_ref_tally: &Path) -> PathBuf {
    let failed_head = repo.home().join("failed-combined-head-read");
    install_shim(
        repo.home(),
        shim!("failed-combined-head-read.sh"),
        &[
            ("repo", repo.root().to_str().unwrap()),
            ("failedHead", failed_head.to_str().unwrap()),
            ("updateRefTally", update_ref_tally.to_str().unwrap()),
        ],
    )
}

/// A command failure as the port carries it, whose source is the adapter's failed git step: Kotlin's
/// `GitCommandException`, the unknown-revision failure included.
fn is_git_command_failure(failure: &HistoryError) -> bool {
    matches!(failure, HistoryError::Command(_))
        && matches!(
            failure
                .source()
                .and_then(|source| source.downcast_ref::<GitError>()),
            Some(GitError::Command { .. } | GitError::UnknownRevision { .. })
        )
}

#[test]
fn a_first_commit_on_an_unborn_head_is_a_root_commit() {
    let repo = GitRepo::new();

    let outcome = provider_over(repo.executor(), repo.root(), repo.home()).commit_changes(
        &[HistoryChange::Put {
            path: TreePath::require("docs/.plainbase/discussions/id/discussion.md").unwrap(),
            bytes: b"marker\n".to_vec(),
        }],
        "discussion: start id",
        &test_identity(),
        &test_identity(),
    );

    let CommitOutcome::Committed { sha, .. } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    let sha = sha.expect("a landed commit has a SHA");
    assert_eq!(GitOracle::open(repo.root()).commit(&sha).parents.len(), 0);
    assert_branch_moved(&repo, &sha);
}

#[test]
fn a_failed_initial_head_read_in_a_born_repository_is_not_an_unborn_delete_no_op() {
    let repo = GitRepo::new();
    let path = TreePath::require(".plainbase/discussions/id/comment.md").unwrap();
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&path, b"comment\n", None, None)
        .unwrap();
    let old_head = head(&repo);
    let update_ref_tally = repo.home().join("unexpected-update-ref");
    let shim = failed_combined_head_read_shim(&repo, &update_ref_tally);

    let outcome = provider_over(shim_executor(&repo, &shim), repo.root(), repo.home())
        .commit_changes(
            &[HistoryChange::Delete { path }],
            "discussion: purge id",
            &test_identity(),
            &test_identity(),
        );

    assert!(
        matches!(outcome, CommitOutcome::NotCommitted { .. }),
        "{outcome:?}"
    );
    assert_eq!(head(&repo), old_head);
    assert!(!update_ref_tally.exists());
}

#[test]
fn the_page_commit_refuses_a_failed_combined_head_read_on_a_born_repository() {
    let repo = GitRepo::new();
    let path = TreePath::require("docs/page.md").unwrap();
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&path, b"base\n", None, None)
        .unwrap();
    let old_head = head(&repo);
    let update_ref_tally = repo.home().join("unexpected-update-ref");
    let shim = failed_combined_head_read_shim(&repo, &update_ref_tally);

    let failure = provider_over(shim_executor(&repo, &shim), repo.root(), repo.home())
        .commit(&path, b"next\n", None, None)
        .expect_err("a failed combined HEAD read on a born repository refuses the commit");

    assert!(is_git_command_failure(&failure), "{failure:?}");
    assert_eq!(head(&repo), old_head);
    assert!(!update_ref_tally.exists());
}

#[test]
fn a_delete_on_an_unborn_head_creates_a_root_audit_commit() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let path =
        TreePath::require(".plainbase/discussions/id/01900000-0000-7000-8000-000000000002.md")
            .unwrap();

    let outcome = provider.commit_changes(
        &[HistoryChange::Delete { path }],
        "discussion: purge id",
        &test_identity(),
        &test_identity(),
    );

    let CommitOutcome::Committed { sha, .. } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    let sha = sha.expect("a landed commit has a SHA");
    assert_eq!(head(&repo), sha);
    assert_branch_moved(&repo, &sha);
    let commit = GitOracle::open(repo.root()).commit(&sha);
    // The subject line, as `git show -s --format=%s` prints it for a one-line message.
    assert_eq!(
        kt::trim(&kt::decode_to_string(&commit.message)),
        "discussion: purge id"
    );
    assert_eq!(commit.parents.len(), 0);
}

#[test]
fn an_unborn_update_ref_refusal_with_no_ref_is_unknown_and_keeps_the_file() {
    let repo = GitRepo::new();
    let path = TreePath::require("docs/.plainbase/discussions/id/discussion.md").unwrap();
    let file = repo.root().join(path.value());
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "marker\n").unwrap();
    let quiet_verify = repo.home().join("quiet-verify-seen");
    let shim = install_shim(
        repo.home(),
        shim!("unborn-update-ref-refusal.sh"),
        &[
            ("repo", repo.root().to_str().unwrap()),
            ("quietVerify", quiet_verify.to_str().unwrap()),
        ],
    );

    let outcome = provider_over(shim_executor(&repo, &shim), repo.root(), repo.home())
        .commit_changes(
            &[HistoryChange::Put {
                path,
                bytes: b"marker\n".to_vec(),
            }],
            "discussion: start id",
            &test_identity(),
            &test_identity(),
        );

    assert!(
        matches!(outcome, CommitOutcome::Unknown { .. }),
        "{outcome:?}"
    );
    assert_eq!(GitOracle::open(repo.root()).resolve("HEAD"), None);
    assert!(quiet_verify.exists());
    assert_eq!(fs::read_to_string(&file).unwrap(), "marker\n");
}

#[test]
fn discussion_commit_with_put_and_delete_touches_only_its_paths() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let keep = TreePath::require("docs/page.md").unwrap();
    let deleted =
        TreePath::require(".plainbase/discussions/01900000-0000-7000-8000-000000000001/old.md")
            .unwrap();
    let added = TreePath::require(
        ".plainbase/discussions/01900000-0000-7000-8000-000000000001/01900000-0000-7000-8000-000000000002.md",
    )
    .unwrap();
    provider.commit(&keep, b"keep\n", None, None).unwrap();
    provider.commit(&deleted, b"old\n", None, None).unwrap();

    let outcome = provider.commit_changes(
        &[
            HistoryChange::Put {
                path: added.clone(),
                bytes: b"new discussion file\n".to_vec(),
            },
            HistoryChange::Delete {
                path: deleted.clone(),
            },
        ],
        "discussion: purge 01900000-0000-7000-8000-000000000001",
        &test_identity(),
        &test_identity(),
    );

    assert!(
        matches!(outcome, CommitOutcome::Committed { .. }),
        "expected committed, got {outcome:?}"
    );
    let oracle = GitOracle::open(repo.root());
    let head = oracle.commit("HEAD");
    let parent = oracle.commit(&head.parents[0]);
    // `diff-tree --name-status` against the parent: exactly these two paths changed, the comment added (absent from the
    // parent's tree, present in HEAD's) and the old file deleted (the reverse).
    assert_eq!(
        oracle.changed_paths(&head),
        [added.value(), deleted.value()]
    );
    let (head_paths, parent_paths) = (oracle.tree_paths(&head), oracle.tree_paths(&parent));
    assert!(head_paths.contains(&added.value()) && !parent_paths.contains(&added.value()));
    assert!(!head_paths.contains(&deleted.value()) && parent_paths.contains(&deleted.value()));
    assert_eq!(
        oracle.blob_bytes(&head, &keep.value()),
        Some(b"keep\n".to_vec())
    );
    assert_eq!(
        oracle.blob_bytes(&head, &added.value()),
        Some(b"new discussion file\n".to_vec())
    );
}

#[test]
fn hydration_failure_after_update_ref_is_committed() {
    let repo = GitRepo::new();
    let shim = install_shim(repo.home(), shim!("native-hydration-unavailable.sh"), &[]);
    let provider = provider_over(shim_executor(&repo, &shim), repo.root(), repo.home());
    let path = TreePath::require(
        ".plainbase/discussions/01900000-0000-7000-8000-000000000001/discussion.md",
    )
    .unwrap();

    let outcome = provider.commit_changes(
        &[HistoryChange::Put {
            path: path.clone(),
            bytes: b"marker\n".to_vec(),
        }],
        "discussion: start 01900000-0000-7000-8000-000000000001",
        &test_identity(),
        &test_identity(),
    );

    let CommitOutcome::Committed { commit, .. } = outcome else {
        panic!("hydration failure must keep the committed outcome, got {outcome:?}");
    };
    // Beyond the native suite: the failed read-back leaves the outcome without a hydrated commit.
    assert_eq!(commit, None);
    let oracle = GitOracle::open(repo.root());
    assert_eq!(
        oracle.blob_bytes(&oracle.commit("HEAD"), &path.value()),
        Some(b"marker\n".to_vec())
    );
}

#[test]
fn refused_update_ref_is_not_committed() {
    let repo = GitRepo::new();
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(
            &TreePath::require("docs/page.md").unwrap(),
            b"base\n",
            None,
            None,
        )
        .unwrap();
    let old_head = head(&repo);
    let shim = install_shim(repo.home(), shim!("native-refused-update-ref.sh"), &[]);
    let provider = provider_over(shim_executor(&repo, &shim), repo.root(), repo.home());
    let added = TreePath::require(
        ".plainbase/discussions/01900000-0000-7000-8000-000000000001/discussion.md",
    )
    .unwrap();

    let outcome = provider.commit_changes(
        &[HistoryChange::Put {
            path: added,
            bytes: b"marker\n".to_vec(),
        }],
        "discussion: start 01900000-0000-7000-8000-000000000001",
        &test_identity(),
        &test_identity(),
    );

    assert!(
        matches!(outcome, CommitOutcome::NotCommitted { .. }),
        "expected a refused commit, got {outcome:?}"
    );
    assert_eq!(head(&repo), old_head);
}
