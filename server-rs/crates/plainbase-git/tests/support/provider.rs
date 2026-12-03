//! Port of `providerOver` in `server/src/test/kotlin/com/plainbase/frameworks/git/GitTestHarness.kt`, plus the
//! constructor-built provider and the gate refusal reader the provider tests share.
//!
//! Include it beside `git_repo.rs` as a sibling module named `git_repo`, which supplies the harness defaults.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use plainbase_domain::compat::Clock;
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_git::{
    GitCliHistoryProvider, GitError, GitExecutor, MaintenanceHook, RepoPathResolver,
};

use super::git_repo::{FIXED_EPOCH_SECONDS, fixed_clock, test_identity};

/// The harness defaults for a provider over a test repository, overridden field by field: the test identity as author
/// and committer, the fixed clock, the provider's own repo path (the path's value) and a no-op maintenance hook, so a
/// test never runs background GC unless it injects its own. `maintenance: None` keeps the provider's real default,
/// [`plainbase_git::run_auto_maintenance`].
pub struct ProviderOver {
    pub author: CommitIdentity,
    pub committer: CommitIdentity,
    pub clock: Arc<dyn Clock>,
    pub repo_path: Option<RepoPathResolver>,
    pub maintenance: Option<MaintenanceHook>,
}

impl Default for ProviderOver {
    fn default() -> Self {
        Self {
            author: test_identity(),
            committer: test_identity(),
            clock: fixed_clock(FIXED_EPOCH_SECONDS),
            repo_path: None,
            maintenance: Some(Arc::new(|| Ok(()))),
        }
    }
}

impl fmt::Debug for ProviderOver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderOver")
            .field("author", &self.author)
            .field("committer", &self.committer)
            .field("repo_path", &self.repo_path.is_some())
            .field("maintenance", &self.maintenance.is_some())
            .finish_non_exhaustive()
    }
}

impl ProviderOver {
    /// A provider over `exec`, whose work tree is `work_tree`, with its temp indexes in `home`, which must be the
    /// executor's home so they land in a real, writable directory.
    pub fn build(self, exec: GitExecutor, work_tree: &Path, home: &Path) -> GitCliHistoryProvider {
        let mut provider = GitCliHistoryProvider::new(
            exec,
            work_tree,
            home,
            self.author,
            self.committer,
            self.clock,
        );
        if let Some(repo_path) = self.repo_path {
            provider = provider.with_repo_path(repo_path);
        }
        if let Some(maintenance) = self.maintenance {
            provider = provider.with_maintenance(maintenance);
        }
        provider
    }
}

/// A provider with every harness default.
pub fn provider_over(exec: GitExecutor, work_tree: &Path, home: &Path) -> GitCliHistoryProvider {
    ProviderOver::default().build(exec, work_tree, home)
}

/// A provider built with the constructor as the native suites do: the default identity, the 1780272000 clock and no
/// maintenance.
pub fn native_provider(exec: GitExecutor, work_tree: &Path, home: &Path) -> GitCliHistoryProvider {
    GitCliHistoryProvider::new(
        exec,
        work_tree,
        home,
        test_identity(),
        test_identity(),
        fixed_clock(FIXED_EPOCH_SECONDS),
    )
    .with_maintenance(Arc::new(|| Ok(())))
}

/// The operator message of a startup gate refusal, which reaches the port as [`HistoryError::Other`] holding
/// [`GitError::Unavailable`].
pub fn unavailable_message(failure: &HistoryError) -> &str {
    let HistoryError::Other(other) = failure else {
        panic!("a gate refusal reaches the port as Other, got {failure:?}");
    };
    let Some(GitError::Unavailable(message)) = other.downcast_ref() else {
        panic!("a gate refusal is the unavailable-git failure, got {other:?}");
    };
    message
}
