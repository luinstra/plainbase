//! Port of the bundle DR harness in `server/src/test/kotlin/com/plainbase/frameworks/git/GitBundleDrShipTest.kt`:
//! `providerFor`, `bundleDrFor` and `huskDirs`. Its `withHarness` is `git_repo::DataDirHarness`.
//!
//! Declare each of these once at the test crate root with `#[path]`, then this file beside them as `git_dr`:
//! `fake_object_store` and `hybrid_fixture` from `plainbase-objectstore/tests/support/`, and `git_repo` and `provider`
//! from `plainbase-git/tests/support/`.
//!
//! A test holds its bundle DR in an `Arc`, because the cadence entry points and the boot reconcile take one. To replace
//! the alarm or the ship worker, build `GitBundleDr::new(bundle_dr_ports(..))`, chain `with_alarm` or
//! `with_ship_dispatcher`, and wrap the result.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plainbase_git::{
    GitBundleDr, GitBundleDrPorts, GitCliHistoryProvider, GitExecutor, GitRepoLocks,
    PRE_RESTORE_HUSK_PREFIX, RepoPathResolver,
};

use super::fake_object_store::FakeObjectStore;
use super::git_repo::{DataDirHarness, FIXED_EPOCH_SECONDS, fixed_clock, test_identity};
use super::hybrid_fixture::HybridFixture;
use super::provider::ProviderOver;

/// The mirror's raw-on-disk repo path resolver, as production wires it.
pub fn mirror_repo_path(hybrid: &HybridFixture) -> RepoPathResolver {
    let mirror = Arc::clone(&hybrid.mirror);
    Arc::new(move |path| Ok(mirror.resolve_repo_relative_path(path)))
}

/// A provider whose work tree is the hybrid mirror, with the harness identities, fixed clock and no-op maintenance and
/// the mirror's resolver. It sets no object mode and no write lock; chain `with_repo_path` or `with_repo_write_lock`
/// where the JVM helper took a named argument.
pub fn provider_for(
    exec: GitExecutor,
    hybrid: &HybridFixture,
    git_home_dir: &Path,
) -> GitCliHistoryProvider {
    ProviderOver {
        repo_path: Some(mirror_repo_path(hybrid)),
        ..ProviderOver::default()
    }
    .build(exec, &hybrid.mirror_root, git_home_dir)
}

/// The bundle DR inputs over the hybrid fixture and one DATA_DIR trio: the test identity, the fixed clock, the mirror's
/// resolver and fresh locks. Override a field with struct update syntax where the JVM helper took `locks`.
pub fn bundle_dr_ports(
    exec: GitExecutor,
    hybrid: &HybridFixture,
    harness: &DataDirHarness,
) -> GitBundleDrPorts<FakeObjectStore> {
    GitBundleDrPorts {
        exec,
        object_store: Arc::clone(&hybrid.store),
        mirror_root: hybrid.mirror_root.clone(),
        tmp_dir: harness.tmp_dir.clone(),
        sentinel_path: harness.sentinel_path.clone(),
        identity: test_identity(),
        clock: fixed_clock(FIXED_EPOCH_SECONDS),
        repo_path: mirror_repo_path(hybrid),
        git_home: harness.git_home_dir.clone(),
        locks: GitRepoLocks::default(),
    }
}

/// A bundle DR over [`bundle_dr_ports`] unchanged, with its default alarm and ship worker.
pub fn bundle_dr_for(
    exec: GitExecutor,
    hybrid: &HybridFixture,
    harness: &DataDirHarness,
) -> Arc<GitBundleDr<FakeObjectStore>> {
    Arc::new(
        GitBundleDr::new(bundle_dr_ports(exec, hybrid, harness))
            .expect("the bundle DR's alarm thread starts"),
    )
}

/// The `.git.pre-restore-<epoch-millis>-<uuid>` husk directories, if any, directly under the mirror, sorted.
pub fn husk_dirs(mirror_root: &Path) -> Vec<PathBuf> {
    let mut husks: Vec<PathBuf> = fs::read_dir(mirror_root)
        .expect("the mirror can be listed")
        .map(|entry| entry.expect("a mirror entry can be read").path())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                name.as_encoded_bytes()
                    .starts_with(PRE_RESTORE_HUSK_PREFIX.as_bytes())
            })
        })
        .collect();
    husks.sort();
    husks
}
