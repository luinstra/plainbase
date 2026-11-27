//! Port of `frameworks/koin/HistoryModuleRootModeTest.kt`.
//!
//! Main's declared history mode governs both selection and the serving write hook, even inside an existing repo.

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{ServerOpeners, prepare_root_boot_inputs};
use plainbase_cli::{HistoryModule, history_module};
use plainbase_config::{ConfigLoader, RootsConfig, RootsOrigin};
use plainbase_domain::content::TreePath;
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
use plainbase_git::GitExecutor;
use plainbase_testkit::write_page;

use git_oracle::GitOracle;
use git_repo::git_ok;

pub fn with_main_repo<T>(run: impl FnOnce(&Path, &Path) -> T) -> T {
    let content = tempfile::Builder::new()
        .prefix("pb-history-mode")
        .tempdir()
        .unwrap();
    let state = tempfile::Builder::new()
        .prefix("pb-history-mode-data")
        .tempdir()
        .unwrap();
    let git_home = state.path().join("git-home");
    fs::create_dir(&git_home).unwrap();
    let exec = GitExecutor::new(content.path(), git_home);
    git_ok(&exec, &["init"]);
    let seed = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/history_module_root_mode/a.md"
    ));
    write_page(content.path(), "a.md", seed).unwrap();
    git_ok(&exec, &["add", "a.md"]);
    git_ok(
        &exec,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@e",
            "commit",
            "-m",
            "seed",
        ],
    );
    run(content.path(), state.path())
}

/// Read HEAD independently of the history adapter under test.
pub fn commit_count(content: &Path) -> usize {
    GitOracle::open(content).head_commits().len()
}

pub fn with_history_module<T>(
    content: &Path,
    data_dir: &Path,
    history: HistoryMode,
    run: impl FnOnce(&HistoryModule) -> T,
) -> T {
    let env = IndexMap::from([("DATA_DIR".to_owned(), data_dir.to_str().unwrap().to_owned())]);
    let mut config = ConfigLoader::from_env(&env, &std::env::current_dir().unwrap()).unwrap();
    config.content_dir = content.to_owned();
    config.roots = RootsConfig::of(
        vec![Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: content.to_owned(),
            },
            true,
            history,
        )],
        RootsOrigin::Explicit,
        true,
        IndexSet::new(),
    )
    .unwrap()
    .into();
    let inputs = prepare_root_boot_inputs(
        &config,
        &*ServerOpeners::default().open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .unwrap();
    // The history consumers only resolve the prepared providers and hook, so they never open app state.
    run(&history_module(&inputs.history))
}

#[test]
fn main_with_history_off_records_nothing_even_sitting_in_a_real_repository_the_legacy_path_would_commit_into()
 {
    let edited = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/history_module_root_mode/a-edited.md"
    ));
    with_main_repo(|content, data_dir| {
        with_history_module(content, data_dir, HistoryMode::Off, |history| {
            let sha = history
                .write_hook
                .commit_unattributed(
                    &RootName::PRIMARY,
                    &TreePath::require("a.md").unwrap(),
                    edited.as_bytes(),
                )
                .unwrap();
            assert_eq!(sha, None);
            assert_eq!(commit_count(content), 1);
        });
    });
}
