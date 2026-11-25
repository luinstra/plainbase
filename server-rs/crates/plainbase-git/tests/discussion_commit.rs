//! The discussion commit of the git history provider over a real `git`: the commit and ref-update reconciliation tests
//! of `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionCommitTest.kt`, with git shims standing in for a
//! refused, uncertain or unreadable step, read back through the raw-git oracle.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use git_oracle::GitOracle;
use git_repo::{GitRepo, test_identity};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitIdentity, CommitOutcome, HistoryChange};
use plainbase_domain::kt;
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

/// Writes a git stand-in into `home`: the prelude finds the subcommand (`$sub`) past the executor's leading `-c` and
/// `-C` options, `values` become shell variables, and `behavior` decides what each subcommand does.
fn install_shim(home: &Path, behavior: &str, values: &[(&str, &str)]) -> PathBuf {
    let mut script = shim!("shim-prelude.sh").to_owned();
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

fn install_script(path: &Path, script: &str) {
    // A concurrent fork in the test process could inherit a writable script descriptor and make the exec fail with
    // ETXTBSY, so a child process writes the script.
    let status = Command::new("/bin/sh")
        .args([
            "-ec",
            r#"printf '%s' "$2" > "$1"
exec /bin/chmod 755 "$1""#,
            "install-shim",
        ])
        .arg(path)
        .arg(script)
        .status()
        .expect("could not run the shim installer");
    assert!(
        status.success(),
        "installing {} failed: {status}",
        path.display()
    );
}

/// An executor over the repository that runs `shim` as its git.
fn shim_executor(repo: &GitRepo, shim: &Path, timeout_seconds: i64) -> GitExecutor {
    GitExecutor::with_options(
        repo.root(),
        repo.home(),
        timeout_seconds,
        shim,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    )
}

fn page() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

fn commit_base(repo: &GitRepo) {
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), b"base\n", None, None)
        .unwrap();
}

/// The edit every reconciliation case commits: `next` over the base page.
fn edit(provider: &GitCliHistoryProvider) -> CommitOutcome {
    provider.commit_changes(
        &[HistoryChange::Put {
            path: page(),
            bytes: b"next\n".to_vec(),
        }],
        "discussion: edit id",
        &test_identity(),
        &test_identity(),
    )
}

fn head(repo: &GitRepo) -> String {
    GitOracle::open(repo.root())
        .resolve("HEAD")
        .expect("HEAD resolves")
}

/// The live index's paths, read with raw Git outside the executor (the oracle reads stored objects, not the index).
fn live_index_paths(root: &Path) -> Vec<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("ls-files")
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
        "git ls-files failed: {}",
        kt::decode_to_string(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("git printed UTF-8")
        .split_terminator('\n')
        .map(str::to_owned)
        .collect()
}

fn tally_lines(tally: &Path) -> usize {
    fs::read_to_string(tally).unwrap().lines().count()
}

fn temp_indexes(home: &Path) -> Vec<String> {
    fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("idx-"))
        .collect()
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
    assert!(!kt::is_blank(&cause.to_string()));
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
