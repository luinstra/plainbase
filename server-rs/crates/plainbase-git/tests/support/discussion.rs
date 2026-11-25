//! The git shims and commit steps the discussion commit suites share.
//!
//! Include it beside `git_oracle.rs`, `git_repo.rs` and `provider.rs` as sibling modules named `git_oracle`,
//! `git_repo` and `provider`. The shim prelude is one of this crate's fixtures, so only this crate's test binaries can
//! include it.

use std::path::{Path, PathBuf};

use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitOutcome, HistoryChange};
use plainbase_git::{GitCliHistoryProvider, GitExecutor};

use super::git_oracle::sha_at;
use super::git_repo::{
    GitRepo, executor_running_with_timeout, install_script, page, test_identity,
};
use super::provider::provider_over;

/// Writes a git stand-in into `home`: the prelude finds the subcommand (`$sub`) past the executor's leading `-c` and
/// `-C` options, `values` become shell variables, and `behavior` decides what each subcommand does.
pub fn install_shim(home: &Path, behavior: &str, values: &[(&str, &str)]) -> PathBuf {
    // The same header in Kotlin's `installShim` and `installNativeShim`.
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
pub fn shim_executor(repo: &GitRepo, shim: &Path, timeout_seconds: i64) -> GitExecutor {
    executor_running_with_timeout(repo.root(), repo.home(), shim, timeout_seconds)
}

/// Commits `bytes` to the page through a provider with every harness default over the real git.
pub fn commit_page(repo: &GitRepo, bytes: &[u8]) {
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), bytes, None, None)
        .unwrap();
}

/// Commits one put as a discussion commit, with the test identity as author and committer.
pub fn put(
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

/// HEAD's commit, read through the oracle.
pub fn head(repo: &GitRepo) -> String {
    sha_at(repo.root(), "HEAD")
}
