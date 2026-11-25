//! The startup gate, `prepare` over a repository that cannot be initialized, `log`'s limit and unbuilt paths, and
//! `blob_id` in both object formats, over a real `git` or a git stand-in, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/HistoryGateCheckTest.kt`,
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt` and the native suite
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/DiscussionGitCommitNativeTest.kt`.

#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use git_repo::{GitRepo, install_script};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::HistoryError;
use plainbase_domain::kt;
use plainbase_git::{GitError, GitExecutor};
use provider::provider_over;

/// Answers `--version` with `$banner`; every other call prints nothing and exits 0.
const VERSION_BANNER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_gate/version-banner.sh"
));
/// The subcommand named `$subcommand` prints `$stderr` and exits 128; every other call runs the real git.
const FATAL_SUBCOMMAND: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_reads/fatal-subcommand.sh"
));

fn page() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

/// Writes a git stand-in into `dir`: `values` become shell variables ahead of `body`. The executor clears the child's
/// environment, so the test process's PATH is exported first; otherwise a stand-in that runs `git` would get the
/// shell's default search path (on macOS the system git), not the git the other tests run. Values are single-quoted,
/// so no byte of them is expanded; an embedded quote closes, escapes and reopens the quoting.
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
    let file = dir.join("provider-gate-git.sh");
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

/// The operator message of a gate refusal, which reaches the port as `Other` holding the unavailable-git failure.
fn refusal(failure: &HistoryError) -> &str {
    let HistoryError::Other(other) = failure else {
        panic!("a gate refusal reaches the port as Other, got {failure:?}");
    };
    let Some(GitError::Unavailable(message)) = other.downcast_ref() else {
        panic!("a gate refusal is the unavailable-git failure, got {other:?}");
    };
    message
}

// With Git on but the binary missing, the gate fails fast with an actionable message, and it runs before any commit
// can fire: it never touches the repository or makes a commit.
#[test]
fn git_mode_on_with_git_absent_fails_fast_with_an_actionable_message_and_no_commit() {
    let repo = GitRepo::new();
    let absent_git = stand_in_executor(&repo, Path::new("/nonexistent/git"));
    let provider = provider_over(absent_git, repo.root(), repo.home());

    let failure = provider
        .gate_check()
        .expect_err("a missing git binary is refused");
    let message = refusal(&failure);
    assert!(message.contains("git"));
    assert!(message.contains("PLAINBASE_GIT_ENABLED=false"));
    // Every refusal names git, so this pins the missing-binary refusal itself.
    assert!(message.contains("binary is unavailable"));
    // The gate never created a repo or a commit: it ran before any write path.
    assert!(!repo.root().join(".git").exists());
}

#[test]
fn git_mode_on_with_git_present_passes_the_gate_cleanly() {
    let repo = GitRepo::new();
    provider_over(repo.executor(), repo.root(), repo.home())
        .gate_check()
        .unwrap();
}

// `git --version` succeeds without opening the work tree, so a `.git` that is present but INACCESSIBLE (a Docker uid
// mismatch's dubious ownership, permissions, a corrupt `.git`) would slip past a version-only gate and only error on
// the FIRST save, defeating fail-fast. The gate validates repository ACCESS (`rev-parse --is-inside-work-tree`) when a
// repo is present, refusing at startup with an actionable message.
#[test]
fn git_mode_on_with_a_present_but_inaccessible_repo_fails_the_gate_with_an_actionable_message() {
    let repo = GitRepo::new();
    // A repo IS present, so access is validated.
    fs::create_dir(repo.root().join(".git")).unwrap();
    // `rev-parse` fails with git's dubious-ownership fatal (exit 128); `--version` reaches the real git.
    let git = install_git(
        repo.home(),
        FATAL_SUBCOMMAND,
        &[
            ("subcommand", "rev-parse"),
            ("stderr", "fatal: detected dubious ownership in repository"),
        ],
    );
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());

    let failure = provider
        .gate_check()
        .expect_err("an inaccessible repository is refused");
    let message = refusal(&failure);
    assert!(message.contains("not accessible"));
    // The remediation must be one that ACTUALLY works under the executor's hermetic git config: ownership, not
    // `safe.directory`, which git ignores from local and `-c` config. "change ownership" is the remediation's own
    // text; "ownership" alone would also match the probe's injected stderr.
    assert!(message.contains("change ownership"));
    assert!(message.contains("PLAINBASE_GIT_ENABLED=false"));
    // The access probe ran and its failure is what the operator sees.
    assert!(message.contains("fatal: detected dubious ownership in repository"));
}

// Forced on without a `.git`: the repo is created lazily at the first commit, so there is nothing to validate at the
// gate and only the version check applies. The gate must not refuse.
#[test]
fn git_mode_forced_on_without_a_git_passes_the_gate_repo_init_deferred_to_first_commit() {
    let repo = GitRepo::new();
    assert!(!repo.root().join(".git").exists());
    provider_over(repo.executor(), repo.root(), repo.home())
        .gate_check()
        .unwrap();
}

// A modern vendor banner (an `(Apple Git-154)` suffix) parses to 2.39 and passes: the version parse tolerates the
// trailing vendor string.
#[test]
fn git_mode_on_with_a_modern_vendor_suffixed_git_passes_the_version_gate() {
    let repo = GitRepo::new();
    let git = install_git(
        repo.home(),
        VERSION_BANNER,
        &[("banner", "git version 2.39.5 (Apple Git-154)")],
    );
    provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home())
        .gate_check()
        .unwrap();
}

// An unparseable banner REFUSES. The gate exists to establish the 2.31 floor, and a banner it cannot read establishes
// nothing. What actually answers `--version` with prose is a WRAPPER script standing where git should be, and letting
// it through only moves the failure to the first rebuild's `--diff-merges=first-parent`, where the operator meets it
// as a doomed exit code instead of a message. A gate that cannot prove the property it gates on must refuse.
#[test]
fn git_mode_on_with_an_unparseable_version_banner_fails_the_gate_an_unreadable_version_is_not_a_passing_one()
 {
    let repo = GitRepo::new();
    let git = install_git(
        repo.home(),
        VERSION_BANNER,
        &[("banner", "totally unexpected banner")],
    );
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());

    let failure = provider
        .gate_check()
        .expect_err("an unreadable banner is refused");
    let message = refusal(&failure);
    // The operator sees what it actually said.
    assert!(message.contains("totally unexpected banner"));
    assert!(message.contains("2.31"));
    assert!(message.contains("PLAINBASE_GIT_ENABLED=false"));
    assert_eq!(
        message,
        "Git mode is on but the `git --version` banner is unrecognizable ('totally unexpected banner'), so the \
         required version (git >= 2.31, for --diff-merges=first-parent, used by Plainbase history reads) cannot be \
         established. Point PATH at a real git, or set PLAINBASE_GIT_ENABLED=false to run without history."
    );
}

// `prepare` runs at startup inside the data-dir lock and the operator-message catch. A forced-on Git that cannot
// initialize its content-root repo must fail, so startup can present the operator-facing `serve:` message.
#[test]
fn prepare_throws_an_actionable_git_failure_when_the_content_root_repo_cannot_be_initialized() {
    let repo = GitRepo::new();
    // No `.git` present, so `prepare` runs `git init`, which the stand-in fails with exit 128.
    let git = install_git(
        repo.home(),
        FATAL_SUBCOMMAND,
        &[
            ("subcommand", "init"),
            (
                "stderr",
                "fatal: could not create work tree dir: Permission denied",
            ),
        ],
    );
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());

    let failure = provider
        .prepare()
        .expect_err("a repository that cannot be initialized fails prepare");
    let HistoryError::Command(command) = &failure else {
        panic!("a failed init reaches the port as a command failure, got {failure:?}");
    };
    assert!(command.message().contains("git init"));
    assert_eq!(
        command.source().and_then(|source| source.downcast_ref()),
        Some(&GitError::Command {
            step: "init".to_owned(),
            exit_code: 128,
            stderr: "fatal: could not create work tree dir: Permission denied\n".to_owned(),
        })
    );
}

#[test]
fn log_respects_limit() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    for n in 0..4 {
        provider
            .commit(&page(), format!("v{n}\n").as_bytes(), None, None)
            .unwrap();
    }
    assert_eq!(provider.log(&page(), Some(2)).unwrap().len(), 2);
}

#[test]
fn log_of_an_unbuilt_path_is_empty_no_commit_no_crash() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    provider.commit(&page(), b"seed\n", None, None).unwrap();
    let never = TreePath::require("docs/never.md").unwrap();
    assert_eq!(provider.log(&never, None).unwrap(), Vec::new());
}

#[test]
fn blob_id_equals_hash_object_for_sha1_and_sha256_repositories() {
    let bytes = b"native blob identity\n";
    let hash_object = |exec: &GitExecutor| {
        let result = exec.run(&["hash-object", "--stdin"], &[], Some(bytes), None);
        assert!(result.ok(), "git hash-object failed: {}", result.stderr);
        kt::trim(&result.stdout_text()).to_owned()
    };

    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    provider.prepare().unwrap();
    let expected = hash_object(&exec);
    assert_eq!(provider.blob_id(bytes), Some(expected));

    let repo = GitRepo::new();
    let exec = repo.executor();
    let init = exec.run(&["init", "--object-format=sha256"], &[], None, None);
    assert!(init.ok(), "git init failed: {}", init.stderr);
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let expected = hash_object(&exec);
    // A sha256 id, so this half reaches the sha256 digest rather than repeating the first.
    assert_eq!(expected.len(), 64);
    assert_eq!(provider.blob_id(bytes), Some(expected));
}
