//! Port of the bundle DR harness in `server/src/test/kotlin/com/plainbase/frameworks/git/GitBundleDrShipTest.kt`:
//! `providerFor`, `bundleDrFor` and `huskDirs`. Its `withHarness` is `git_repo::DataDirHarness`. It also holds the
//! helpers more than one bundle DR test binary needs, since one binary cannot call another's private functions.
//!
//! Declare each of these once at the test crate root with `#[path]`, then this file beside them as `git_dr`:
//! `fake_object_store` and `hybrid_fixture` from `plainbase-objectstore/tests/support/`, and `git_repo` and `provider`
//! from `plainbase-git/tests/support/`.
//!
//! A test holds its bundle DR in an `Arc`, because the cadence entry points and the boot reconcile take one. To replace
//! the alarm or the ship worker, build `GitBundleDr::new(bundle_dr_ports(..))`, chain `with_alarm` or
//! `with_ship_dispatcher`, and wrap the result.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use plainbase_domain::content::TreePath;
use plainbase_git::{
    GitBundleDr, GitBundleDrPorts, GitCliHistoryProvider, GitExecutor, GitRepoLocks,
    PRE_RESTORE_HUSK_PREFIX, RepoPathResolver,
};

use super::fake_object_store::FakeObjectStore;
use super::git_repo::{DataDirHarness, FIXED_EPOCH_SECONDS, fixed_clock, test_identity};
use super::hybrid_fixture::HybridFixture;
use super::provider::ProviderOver;

/// A tree path from a literal the test knows is valid.
pub fn path(value: &str) -> TreePath {
    TreePath::require(value).unwrap()
}

pub fn temp_dir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
}

/// Hermetic git in `root`, outside the executor under test: no ambient config, no optional locks and the C locale.
pub fn raw_git_command(root: &Path, args: &[&OsStr]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C");
    command
}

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

/// One commit in the mirror, so `bundle create` has something to bundle.
pub fn seed_commit(exec: &GitExecutor, hybrid: &HybridFixture, harness: &DataDirHarness) {
    provider_for(exec.clone(), hybrid, &harness.git_home_dir)
        .commit(&path("seed.md"), b"seed", None, None)
        .unwrap();
}

/// Commits `files` in order in a fresh source repository, bundles every ref and puts the bundle in the bucket. The
/// source provider's work tree is the mirror and its resolver the path's own value, as the JVM helper call builds it.
pub fn put_source_bundle(hybrid: &HybridFixture, files: &[(&str, &[u8])]) {
    let source_root = temp_dir("plainbase-bundledr-source");
    let source_home = temp_dir("plainbase-bundledr-source-home");
    let source_exec = GitExecutor::new(source_root.path(), source_home.path());
    let source_provider = provider_for(source_exec.clone(), hybrid, source_home.path())
        .with_repo_path(Arc::new(|path| Ok(path.value())));
    for (name, bytes) in files {
        source_provider
            .commit(&path(name), bytes, None, None)
            .unwrap();
    }
    let source_bundle = source_root.path().join("src.bundle");
    assert!(
        source_exec
            .run(
                &[
                    OsStr::new("bundle"),
                    OsStr::new("create"),
                    source_bundle.as_os_str(),
                    OsStr::new("--all"),
                ],
                &[],
                None,
                None,
            )
            .ok()
    );
    hybrid
        .store
        .put_history_bundle(&fs::read(&source_bundle).unwrap())
        .unwrap();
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
