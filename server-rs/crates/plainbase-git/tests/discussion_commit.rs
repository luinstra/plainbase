//! The discussion commit of the git history provider over a real `git`: the commit and ref-update reconciliation tests
//! of `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionCommitTest.kt`, with git shims standing in for a
//! refused, uncertain or unreadable step, read back through the raw-git oracle.

#[path = "support/discussion.rs"]
pub mod discussion;
#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use discussion::{commit_page, head, install_shim, put, shim_executor};
use git_oracle::GitOracle;
use git_repo::{GitRepo, page, raw_git, temp_indexes};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitIdentity, CommitOutcome, HistoryChange};
use plainbase_git::{GitCliHistoryProvider, GitExecutor, RepoPathError};
use provider::{ProviderOver, provider_over};

macro_rules! shim {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_commit/",
            $name
        ))
    };
}

fn commit_base(repo: &GitRepo) {
    commit_page(repo, b"base\n");
}

/// The edit every reconciliation case commits: `next` over the base page.
fn edit(provider: &GitCliHistoryProvider) -> CommitOutcome {
    put(provider, page(), b"next\n", "discussion: edit id")
}

/// The live index's paths, read with raw Git outside the executor (the oracle reads stored objects, not the index).
fn live_index_paths(root: &Path) -> Vec<String> {
    raw_git(root, &["ls-files"])
        .split_terminator('\n')
        .map(str::to_owned)
        .collect()
}

fn tally_lines(tally: &Path) -> usize {
    fs::read_to_string(tally).unwrap().lines().count()
}

#[test]
fn puts_and_deletes_land_in_one_commit() {
    let repo = GitRepo::new();
    let page = page();
    let discussion_path = "docs/.plainbase/discussions/01900000-0000-7000-8000-000000000001/";
    let removed = TreePath::require(&format!("{discussion_path}old.md")).unwrap();
    let added = TreePath::require(&format!(
        "{discussion_path}01900000-0000-7000-8000-000000000002.md"
    ))
    .unwrap();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    provider.commit(&page, b"keep\n", None, None).unwrap();
    provider.commit(&removed, b"old\n", None, None).unwrap();
    let oracle = GitOracle::open(repo.root());
    let original_head = head(&repo);
    let original_count = oracle.head_commits().len();
    // Beyond the JVM suite: the page commits put both files in the live index, so the discussion commit's live-index
    // sync has a path to remove.
    assert_eq!(
        live_index_paths(repo.root()),
        [removed.value(), page.value()]
    );
    let ada = CommitIdentity {
        name: "Ada".to_owned(),
        email: "ada@example.test".to_owned(),
    };

    let outcome = provider.commit_changes(
        &[
            HistoryChange::Put {
                path: added.clone(),
                bytes: b"comment\n".to_vec(),
            },
            HistoryChange::Delete {
                path: removed.clone(),
            },
        ],
        "discussion: purge 01900000-0000-7000-8000-000000000001",
        &ada,
        &ada,
    );

    let CommitOutcome::Committed { sha, commit } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    assert_eq!(sha, commit.as_ref().map(|commit| commit.sha.clone()));
    assert_eq!(
        commit.map(|commit| commit.message),
        Some("discussion: purge 01900000-0000-7000-8000-000000000001".to_owned())
    );
    let commit_sha = sha.expect("a landed commit has a SHA");
    let committed = oracle.commit(&commit_sha);
    assert_eq!(committed.parents.first(), Some(&original_head));
    assert_eq!(head(&repo), commit_sha);
    assert_eq!(oracle.head_commits().len(), original_count + 1);
    let newest = &oracle.head_commits()[0];
    let mut paths = oracle.tree_paths(newest);
    paths.sort();
    let mut expected = vec![page.value(), added.value()];
    expected.sort();
    assert_eq!(paths, expected);
    assert_eq!(
        oracle.blob_bytes(newest, &added.value()),
        Some(b"comment\n".to_vec())
    );
    // Beyond the JVM suite: the live index follows the commit, the deleted file gone and the comment staged.
    assert_eq!(live_index_paths(repo.root()), [added.value(), page.value()]);
}

#[test]
fn a_real_cas_refusal_is_reconciled_to_not_committed() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    commit_base(&repo);
    assert!(
        exec.run(&["config", "user.useConfigOnly", "true"], &[], None, None)
            .ok()
    );
    let old_head = head(&repo);
    let merge_base_tally = repo.home().join("merge-base-tally");
    let root = repo.root().to_str().unwrap();
    let shim = install_shim(
        repo.home(),
        shim!("real-cas-refusal.sh"),
        &[
            ("repo", root),
            ("mergeBaseTally", merge_base_tally.to_str().unwrap()),
        ],
    );

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        repo.root(),
        repo.home(),
    ));

    let CommitOutcome::NotCommitted { cause } = outcome else {
        panic!("expected NotCommitted, got {outcome:?}");
    };
    assert!(!compat::is_blank(&cause.to_string()));
    assert_ne!(head(&repo), old_head);
    assert_eq!(tally_lines(&merge_base_tally), 1);
}

#[test]
fn a_shimmed_refusal_is_reconciled_to_not_committed() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let old_head = head(&repo);
    let tally = repo.home().join("merge-base-tally");
    let shim = install_shim(
        repo.home(),
        shim!("shimmed-refusal.sh"),
        &[("tally", tally.to_str().unwrap())],
    );

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        repo.root(),
        repo.home(),
    ));

    assert!(
        matches!(outcome, CommitOutcome::NotCommitted { .. }),
        "{outcome:?}"
    );
    assert_eq!(head(&repo), old_head);
    assert_eq!(tally_lines(&tally), 1);
}

#[test]
fn an_uncertain_update_ref_that_landed_is_committed() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let shim = install_shim(repo.home(), shim!("landed-then-timeout.sh"), &[]);

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, 2),
        repo.root(),
        repo.home(),
    ));

    assert!(
        matches!(outcome, CommitOutcome::Committed { .. }),
        "{outcome:?}"
    );
}

#[test]
fn an_uncertain_update_ref_under_an_external_descendant_is_committed() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    commit_base(&repo);
    assert!(
        exec.run(&["config", "user.useConfigOnly", "true"], &[], None, None)
            .ok()
    );
    let shim = install_shim(
        repo.home(),
        shim!("external-descendant.sh"),
        &[("repo", repo.root().to_str().unwrap())],
    );

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        repo.root(),
        repo.home(),
    ));

    let CommitOutcome::Committed { sha, .. } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    let committed_sha = sha.expect("a landed commit has a SHA");
    assert_ne!(head(&repo), committed_sha);
    // Reachable from HEAD: the committed SHA is an ancestor of the external descendant.
    assert!(
        GitOracle::open(repo.root())
            .head_commits()
            .iter()
            .any(|commit| commit.id == committed_sha)
    );
}

#[test]
fn an_uncertain_update_ref_that_never_landed_is_not_committed() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let shim = install_shim(repo.home(), shim!("never-landed.sh"), &[]);

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, 2),
        repo.root(),
        repo.home(),
    ));

    assert!(
        matches!(outcome, CommitOutcome::NotCommitted { .. }),
        "{outcome:?}"
    );
}

#[test]
fn a_nonzero_update_ref_that_landed_is_committed() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let tally = repo.home().join("merge-base-tally");
    let shim = install_shim(
        repo.home(),
        shim!("nonzero-landed.sh"),
        &[("tally", tally.to_str().unwrap())],
    );

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        repo.root(),
        repo.home(),
    ));

    let CommitOutcome::Committed { sha, .. } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    assert_eq!(sha, Some(head(&repo)));
    assert!(!tally.exists());
}

#[test]
fn a_failed_ancestry_query_makes_an_update_ref_outcome_unknown() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let shim = install_shim(repo.home(), shim!("failed-ancestry.sh"), &[]);

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        repo.root(),
        repo.home(),
    ));

    assert!(
        matches!(outcome, CommitOutcome::Unknown { .. }),
        "{outcome:?}"
    );
}

#[test]
fn a_failed_ref_reread_makes_an_update_ref_outcome_unknown() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let landed = repo.root().join("update-ref-landed");
    let shim = install_shim(
        repo.home(),
        shim!("failed-reread.sh"),
        &[("repo", repo.root().to_str().unwrap())],
    );

    let outcome = edit(&provider_over(
        shim_executor(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        repo.root(),
        repo.home(),
    ));

    assert!(
        matches!(outcome, CommitOutcome::Unknown { .. }),
        "{outcome:?}"
    );
    assert!(landed.exists());
}

// Not in the Kotlin suite: an unarmed resolver refuses before anything is staged, so the commit is known not to have
// landed and the writer can undo its files.
#[test]
fn a_failing_resolver_is_not_committed_and_leaves_head_and_no_temp_index() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let old_head = head(&repo);
    let provider = ProviderOver {
        repo_path: Some(Arc::new(|_| {
            Err(RepoPathError::new("object history callbacks are not armed"))
        })),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());

    let outcome = edit(&provider);

    let CommitOutcome::NotCommitted { cause } = outcome else {
        panic!("expected NotCommitted, got {outcome:?}");
    };
    assert_eq!(cause.to_string(), "object history callbacks are not armed");
    assert_eq!(head(&repo), old_head);
    assert_eq!(temp_indexes(repo.home()), Vec::<String>::new());
}

// Not in the Kotlin suite: a panic before the ref update is the same known refusal as an error there.
#[test]
fn a_panic_before_the_ref_update_is_not_committed_and_leaves_head_and_no_temp_index() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let old_head = head(&repo);
    let provider = ProviderOver {
        repo_path: Some(Arc::new(|_| panic!("resolver panicked mid-commit"))),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());

    let outcome = edit(&provider);

    let CommitOutcome::NotCommitted { cause } = outcome else {
        panic!("expected NotCommitted, got {outcome:?}");
    };
    assert_eq!(cause.to_string(), "resolver panicked mid-commit");
    assert_eq!(head(&repo), old_head);
    assert_eq!(temp_indexes(repo.home()), Vec::<String>::new());
}

// Not in the Kotlin suite: a panic after the ref update (here the maintenance hook's) keeps the landed commit
// Committed, hydrated and on HEAD.
#[test]
fn a_panic_after_the_ref_update_keeps_the_landed_commit_committed() {
    let repo = GitRepo::new();
    commit_base(&repo);
    let old_head = head(&repo);
    let dispatches = Arc::new(AtomicUsize::new(0));
    let hook_dispatches = Arc::clone(&dispatches);
    let provider = ProviderOver {
        maintenance: Some(Arc::new(move || {
            hook_dispatches.fetch_add(1, Ordering::SeqCst);
            panic!("maintenance panicked after the ref update")
        })),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());

    let outcome = edit(&provider);

    let CommitOutcome::Committed { sha, commit } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    assert_eq!(dispatches.load(Ordering::SeqCst), 1);
    let new_head = head(&repo);
    assert_ne!(new_head, old_head);
    assert_eq!(sha, Some(new_head.clone()));
    assert_eq!(commit.map(|commit| commit.sha), Some(new_head));
}
