//! The discussion commit outcomes of the git history provider over a real `git`: the hung ref update, failures before
//! and after the ref update, the same-tree no-op and its HEAD races, and hydration, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionCommitTest.kt`, with git shims standing in for each
//! failing or racing step, read back through the raw-git oracle.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use git_oracle::GitOracle;
use git_repo::{GitRepo, install_script, test_identity};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitOutcome, HistoryChange};
use plainbase_domain::kt;
use plainbase_git::{GitCliHistoryProvider, GitExecutor};
use provider::{ProviderOver, provider_over};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{Interest, NoSubscriber};
use tracing::{Dispatch, Event, Level, Metadata, Subscriber};

macro_rules! shim {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_commit_outcomes/",
            $name
        ))
    };
}

/// How long the JVM suite waited for a hung ref update to land and then for the commit to return once interrupted
/// (10 s each). The shims hang for 60 s, so returning inside this bound shows the executor ended the hung process.
const HUNG_UPDATE_BOUND: Duration = Duration::from_secs(20);

/// Writes a git stand-in into `home`: the prelude finds the subcommand (`$sub`) past the executor's leading `-c` and
/// `-C` options, `values` become shell variables, and `behavior` decides what each subcommand does.
fn install_shim(home: &Path, behavior: &str, values: &[(&str, &str)]) -> PathBuf {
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

/// A provider with every harness default over the repository, running `shim` as its git.
fn shim_provider(repo: &GitRepo, shim: &Path, timeout_seconds: i64) -> GitCliHistoryProvider {
    provider_over(
        shim_executor(repo, shim, timeout_seconds),
        repo.root(),
        repo.home(),
    )
}

fn page() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

fn commit_page(repo: &GitRepo, bytes: &[u8]) {
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), bytes, None, None)
        .unwrap();
}

/// Commits one put as a discussion commit, with the test identity as author and committer.
fn put(
    provider: &GitCliHistoryProvider,
    path: TreePath,
    bytes: &[u8],
    message: &str,
) -> CommitOutcome {
    provider.commit_changes(
        &[HistoryChange::Put {
            path,
            bytes: bytes.to_vec(),
        }],
        message,
        &test_identity(),
        &test_identity(),
    )
}

fn head(repo: &GitRepo) -> String {
    GitOracle::open(repo.root())
        .resolve("HEAD")
        .expect("HEAD resolves")
}

/// `git status --porcelain`, read with raw Git outside the executor (the oracle reads stored objects, not the index or
/// the working tree).
fn porcelain_status(root: &Path) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain"])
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
        "git status failed: {}",
        kt::decode_to_string(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git printed UTF-8")
}

/// The provider's WARN messages logged while a body runs, as the JVM suite's appender on the provider's logger saw them.
#[derive(Clone, Default)]
struct ProviderWarnings(Arc<Mutex<Vec<String>>>);

impl ProviderWarnings {
    fn capture<T>(&self, body: impl FnOnce() -> T) -> T {
        // A second live dispatcher keeps tracing off its single-dispatcher fast path, which would cache a callsite's
        // interest from whichever test thread reached it first.
        let _peer = Dispatch::new(NoSubscriber::new());
        tracing::subscriber::with_default(self.clone(), body)
    }

    fn any_contains(&self, text: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.contains(text))
    }
}

#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for ProviderWarnings {
    // Other tests reach the same callsites without this subscriber.
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() == Level::WARN && metadata.target().ends_with("git_cli_history_provider")
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut message = Message::default();
        event.record(&mut message);
        self.0.lock().unwrap().push(message.0);
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[test]
fn an_interrupted_commit_after_update_ref_is_unknown_when_reconciliation_cannot_read_the_ref() {
    let repo = GitRepo::new();
    commit_page(&repo, b"base\n");
    let updated = repo.home().join("update-ref-landed");
    let shim = install_shim(
        repo.home(),
        shim!("hung-unreadable-ref.sh"),
        &[
            ("updated", updated.to_str().unwrap()),
            ("repo", repo.root().to_str().unwrap()),
        ],
    );
    // Nothing in the Rust server interrupts threads: the executor's timeout ends the update-ref that hangs after the ref
    // landed, where the JVM suite interrupted the committing thread. There is no interrupt flag to find on return.
    let started = Instant::now();

    let outcome = put(
        &shim_provider(&repo, &shim, 2),
        page(),
        b"next\n",
        "discussion: edit id",
    );

    assert!(
        started.elapsed() < HUNG_UPDATE_BOUND,
        "{:?}",
        started.elapsed()
    );
    assert!(updated.exists());
    assert!(
        matches!(outcome, CommitOutcome::Unknown { .. }),
        "{outcome:?}"
    );
}

// Not in the Kotlin suite, whose interrupted counterpart is Unknown only because the restored interrupt also interrupts
// the ref reread: a ref update that hangs after the ref landed and times out is reconciled by a reread that succeeds.
#[test]
fn an_update_ref_timed_out_after_the_ref_landed_is_committed_after_the_ref_reread() {
    let repo = GitRepo::new();
    commit_page(&repo, b"base\n");
    let updated = repo.home().join("update-ref-landed");
    let shim = install_shim(
        repo.home(),
        shim!("hung-after-landing.sh"),
        &[
            ("repo", repo.root().to_str().unwrap()),
            ("updated", updated.to_str().unwrap()),
        ],
    );
    let started = Instant::now();

    let outcome = put(
        &shim_provider(&repo, &shim, 2),
        page(),
        b"next\n",
        "discussion: edit id",
    );

    assert!(
        started.elapsed() < HUNG_UPDATE_BOUND,
        "{:?}",
        started.elapsed()
    );
    assert!(updated.exists());
    let CommitOutcome::Committed { sha, .. } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    assert_eq!(sha, Some(head(&repo)));
}

#[test]
fn a_failure_before_update_ref_is_not_committed() {
    let repo = GitRepo::new();
    commit_page(&repo, b"base\n");
    let old_head = head(&repo);
    let shim = install_shim(repo.home(), shim!("commit-tree-fails.sh"), &[]);

    let outcome = put(
        &shim_provider(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        page(),
        b"next\n",
        "discussion: edit id",
    );

    assert!(
        matches!(outcome, CommitOutcome::NotCommitted { .. }),
        "{outcome:?}"
    );
    assert_eq!(head(&repo), old_head);
}

#[test]
fn hydration_failure_after_exit_zero_stays_committed() {
    let repo = GitRepo::new();
    let warnings = ProviderWarnings::default();
    let shim = install_shim(repo.home(), shim!("show-fails.sh"), &[]);

    let outcome = warnings.capture(|| {
        put(
            &shim_provider(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
            page(),
            b"new\n",
            "discussion: start id",
        )
    });

    let CommitOutcome::Committed { sha, commit } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    assert_eq!(sha, Some(head(&repo)));
    assert_eq!(commit, None);
    assert!(warnings.any_contains("landed but could not be read back"));
}

#[test]
fn an_unchanged_tree_resyncs_the_live_index_without_maintenance() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let page = page();
    let maintenance_calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = Arc::clone(&maintenance_calls);
    let provider = ProviderOver {
        maintenance: Some(Arc::new(move || {
            hook_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })),
        ..ProviderOver::default()
    }
    .build(exec.clone(), repo.root(), repo.home());
    let file = repo.root().join(page.value());
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "same\n").unwrap();
    provider.commit(&page, b"same\n", None, None).unwrap();
    maintenance_calls.store(0, Ordering::SeqCst);
    assert!(
        exec.run(
            &[
                "update-index",
                "--force-remove",
                "--",
                page.value().as_str()
            ],
            &[],
            None,
            None
        )
        .ok()
    );

    let outcome = put(&provider, page, b"same\n", "discussion: edit id");

    let CommitOutcome::Committed { sha, .. } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    assert_eq!(sha, Some(head(&repo)));
    assert_eq!(maintenance_calls.load(Ordering::SeqCst), 0);
    assert_eq!(porcelain_status(repo.root()), "");
}

#[test]
fn a_moved_head_during_a_same_tree_write_is_not_accepted_as_a_no_op() {
    assert_no_op_head_race("moved");
}

#[test]
fn an_absent_head_during_a_same_tree_write_is_not_accepted_as_a_no_op() {
    assert_no_op_head_race("absent");
}

#[test]
fn a_failed_head_read_during_a_same_tree_write_is_not_accepted_as_a_no_op() {
    assert_no_op_head_race("failed");
}

#[test]
fn a_no_op_hydration_failure_stays_committed() {
    let repo = GitRepo::new();
    commit_page(&repo, b"same\n");
    let old_head = head(&repo);
    let warnings = ProviderWarnings::default();
    let shim = install_shim(repo.home(), shim!("show-fails.sh"), &[]);

    let outcome = warnings.capture(|| {
        put(
            &shim_provider(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
            page(),
            b"same\n",
            "discussion: edit id",
        )
    });

    let CommitOutcome::Committed { sha, commit } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    assert_eq!(sha, Some(old_head));
    assert_eq!(commit, None);
    assert!(warnings.any_contains("landed but could not be read back"));
}

#[test]
fn hydration_reports_the_created_commit_when_head_advances_first() {
    let repo = GitRepo::new();
    let path = TreePath::require(".plainbase/discussions/id/discussion.md").unwrap();
    let external_made = repo.root().join("external-before-hydration");
    let shim = install_shim(
        repo.home(),
        shim!("external-before-hydration.sh"),
        &[("repo", repo.root().to_str().unwrap())],
    );

    let outcome = put(
        &shim_provider(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        path,
        b"marker\n",
        "discussion: start id",
    );

    let CommitOutcome::Committed { sha, commit } = outcome else {
        panic!("expected Committed, got {outcome:?}");
    };
    let final_head = head(&repo);
    let hydrated_sha = commit.map(|commit| commit.sha);
    assert_eq!(hydrated_sha, sha);
    assert_ne!(hydrated_sha, Some(final_head));
    assert!(external_made.exists());
}

/// A same-tree write whose HEAD, after the shim moves the branch to an external commit with the same tree on the first
/// `write-tree`, reads as `read_outcome`: `moved` (the external commit), `absent` (exit 1) or `failed` (exit 128).
fn assert_no_op_head_race(read_outcome: &str) {
    let repo = GitRepo::new();
    commit_page(&repo, b"same\n");
    let old_head = head(&repo);
    let write_tree_seen = repo.home().join("write-tree-seen");
    let update_ref_tally = repo.home().join("update-ref-tally");
    let shim = install_shim(
        repo.home(),
        shim!("no-op-head-race.sh"),
        &[
            ("repo", repo.root().to_str().unwrap()),
            ("writeTreeSeen", write_tree_seen.to_str().unwrap()),
            ("updateRefTally", update_ref_tally.to_str().unwrap()),
            ("readOutcome", read_outcome),
        ],
    );

    let outcome = put(
        &shim_provider(&repo, &shim, GitExecutor::DEFAULT_TIMEOUT_SECONDS),
        page(),
        b"same\n",
        "discussion: edit id",
    );

    assert!(
        matches!(outcome, CommitOutcome::NotCommitted { .. }),
        "{outcome:?}"
    );
    assert!(write_tree_seen.exists());
    assert_ne!(head(&repo), old_head);
    assert!(!update_ref_tally.exists());
}
