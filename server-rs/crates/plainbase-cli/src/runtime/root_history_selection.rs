//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/RootHistorySelection.kt`.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use indexmap::IndexMap;
use plainbase_config::{PlainbaseConfig, StorageBackend};
use plainbase_domain::history::{CommitIdentity, HistoryProvider};
use plainbase_domain::kt;
use plainbase_domain::root::{HistoryMode, Root, RootName, RootRegistry};
use plainbase_git::{
    GitCliHistoryProvider, GitExecutor, GitRepoLocks, MaintenanceHook, NoOpHistoryProvider,
    RepoPathResolver,
};

use crate::lifecycle::GitMaintenanceTasks;
use crate::runtime::DeferredObjectHistory;

/// One root's history adapter as selected, before it is widened to the history port. Git off is a variant rather
/// than a shared instance, so a caller tells the two adapters apart with a match.
#[derive(Debug, Clone)]
pub enum SelectedHistory {
    NoOp,
    Git(Arc<GitCliHistoryProvider>),
}

impl SelectedHistory {
    /// The selected adapter as the history port.
    pub fn provider(&self) -> Arc<dyn HistoryProvider> {
        match self {
            Self::NoOp => Arc::new(NoOpHistoryProvider),
            Self::Git(provider) => provider.clone(),
        }
    }
}

/// The per-root history adapters, with the object history callbacks and shared locks the object-mode primary is wired
/// to. The locks are created only when that primary is selected.
#[derive(Debug, Clone)]
pub struct RootHistorySelection {
    pub by_root: IndexMap<RootName, SelectedHistory>,
    pub object_history: Arc<DeferredObjectHistory>,
    pub object_locks: Arc<OnceLock<GitRepoLocks>>,
}

/// A root topology the selection cannot wire. Boot preparation returns it unchanged to its caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootHistorySelectionError {
    /// A `history = native` root has no local path.
    NativeRootNotLocal,
    /// No repository path resolver was supplied for a `history = native` extra root.
    MissingRepoPath(RootName),
}

impl fmt::Display for RootHistorySelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NativeRootNotLocal => f.write_str("a native-history root must be local-backed"),
            Self::MissingRepoPath(name) => write!(f, "Key {name} is missing in the map."),
        }
    }
}

impl Error for RootHistorySelectionError {}

/// Selects every root's history adapter: the primary's from its own `history` mode, then each extra's in registry
/// order. `extra_repo_paths` needs an entry only for the `history = native` extras.
pub fn prepare_root_history_selection(
    config: &PlainbaseConfig,
    registry: &RootRegistry,
    primary_repo_path: RepoPathResolver,
    extra_repo_paths: &HashMap<RootName, RepoPathResolver>,
    object_history: Arc<DeferredObjectHistory>,
    object_locks: Arc<OnceLock<GitRepoLocks>>,
    maintenance_tasks: Arc<GitMaintenanceTasks>,
) -> Result<RootHistorySelection, RootHistorySelectionError> {
    let primary = registry.primary();
    let mut by_root = IndexMap::new();
    by_root.insert(
        primary.name.clone(),
        prepare_primary_history_provider(
            config,
            primary,
            primary_repo_path,
            &object_history,
            &object_locks,
            &maintenance_tasks,
        )?,
    );
    for root in registry.extras() {
        by_root.insert(
            root.name.clone(),
            extra_history_provider(config, root, extra_repo_paths, &maintenance_tasks)?,
        );
    }
    Ok(RootHistorySelection {
        by_root,
        object_history,
        object_locks,
    })
}

fn prepare_primary_history_provider(
    config: &PlainbaseConfig,
    primary: &Root,
    repo_path: RepoPathResolver,
    object_history: &Arc<DeferredObjectHistory>,
    object_locks: &OnceLock<GitRepoLocks>,
    maintenance_tasks: &Arc<GitMaintenanceTasks>,
) -> Result<SelectedHistory, RootHistorySelectionError> {
    Ok(match primary.history {
        HistoryMode::Off => SelectedHistory::NoOp,
        HistoryMode::Native => {
            claimed_root_provider(config, native_root(primary)?, repo_path, maintenance_tasks)
        }
        HistoryMode::Auto => auto_history_provider(
            config,
            repo_path,
            object_history,
            object_locks,
            maintenance_tasks,
        ),
    })
}

fn auto_history_provider(
    config: &PlainbaseConfig,
    repo_path: RepoPathResolver,
    object_history: &Arc<DeferredObjectHistory>,
    object_locks: &OnceLock<GitRepoLocks>,
    maintenance_tasks: &Arc<GitMaintenanceTasks>,
) -> SelectedHistory {
    if config.storage.backend == StorageBackend::Object && config.git.enabled == Some(true) {
        let maintenance_exec = GitExecutor::new(
            config.data_dir.join("mirror"),
            config.data_dir.join("git-home"),
        );
        let tasks = Arc::clone(maintenance_tasks);
        let history = Arc::clone(object_history);
        // The provider runs this hook while the commit still holds `repo_write`, which is not re-entrant, so the armed
        // ship callback must hand its work off and never take that lock itself.
        let object_maintenance: MaintenanceHook = Arc::new(move || {
            tasks.dispatch(&maintenance_exec);
            history.on_commit()
        });
        return select_history_provider(
            config,
            config.main_content_root(),
            repo_path,
            Some(object_maintenance),
            Some(object_locks.get_or_init(GitRepoLocks::default).clone()),
            Arc::clone(maintenance_tasks),
        );
    }
    select_history_provider(
        config,
        config.main_content_root(),
        repo_path,
        None,
        None,
        Arc::clone(maintenance_tasks),
    )
}

fn extra_history_provider(
    config: &PlainbaseConfig,
    root: &Root,
    repo_paths: &HashMap<RootName, RepoPathResolver>,
    maintenance_tasks: &Arc<GitMaintenanceTasks>,
) -> Result<SelectedHistory, RootHistorySelectionError> {
    if root.history != HistoryMode::Native {
        return Ok(SelectedHistory::NoOp);
    }
    let root_path = native_root(root)?;
    let repo_path = repo_paths
        .get(&root.name)
        .cloned()
        .ok_or_else(|| RootHistorySelectionError::MissingRepoPath(root.name.clone()))?;
    Ok(claimed_root_provider(
        config,
        root_path,
        repo_path,
        maintenance_tasks,
    ))
}

fn native_root(root: &Root) -> Result<&Path, RootHistorySelectionError> {
    root.local_path()
        .ok_or(RootHistorySelectionError::NativeRootNotLocal)
}

fn claimed_root_provider(
    config: &PlainbaseConfig,
    root: &Path,
    repo_path: RepoPathResolver,
    maintenance_tasks: &Arc<GitMaintenanceTasks>,
) -> SelectedHistory {
    let git_home = config.data_dir.join("git-home");
    let exec = GitExecutor::new(root, &git_home);
    let maintenance = dispatching(Arc::clone(maintenance_tasks), exec.clone());
    let provider = git_provider(config, exec, root, git_home)
        .with_repo_path(repo_path)
        .with_maintenance(maintenance)
        .with_claimed_repo(true);
    SelectedHistory::Git(Arc::new(provider))
}

/// Selects the history adapter while preserving the configured backend and git-enabled tri-state.
pub fn select_history_provider(
    config: &PlainbaseConfig,
    content_root: &Path,
    repo_path: RepoPathResolver,
    object_maintenance: Option<MaintenanceHook>,
    repo_write_lock: Option<GitRepoLocks>,
    maintenance_tasks: Arc<GitMaintenanceTasks>,
) -> SelectedHistory {
    let git_home = config.data_dir.join("git-home");
    if config.storage.backend == StorageBackend::Object {
        if config.git.enabled != Some(true) {
            return SelectedHistory::NoOp;
        }
        // Mirror validation belongs to post-lock restore; this only wires the deferred provider.
        let mirror_root = config.data_dir.join("mirror");
        let exec = GitExecutor::new(&mirror_root, &git_home);
        let mut provider = git_provider(config, exec, &mirror_root, git_home)
            .with_repo_path(repo_path)
            .with_object_mode(true);
        // Without a hook the provider runs maintenance inline, and without locks it commits unwrapped.
        if let Some(maintenance) = object_maintenance {
            provider = provider.with_maintenance(maintenance);
        }
        if let Some(locks) = repo_write_lock {
            provider = provider.with_repo_write_lock(locks);
        }
        return SelectedHistory::Git(Arc::new(provider));
    }
    let exec = GitExecutor::new(content_root, &git_home);
    if git_enabled(config, content_root, &exec) {
        let maintenance = dispatching(maintenance_tasks, exec.clone());
        let provider = git_provider(config, exec, content_root, git_home)
            .with_repo_path(repo_path)
            .with_maintenance(maintenance);
        SelectedHistory::Git(Arc::new(provider))
    } else {
        SelectedHistory::NoOp
    }
}

/// Detects or honors git mode; only a successful explicit `false` result disables detection.
#[must_use]
pub fn git_enabled(config: &PlainbaseConfig, content_root: &Path, exec: &GitExecutor) -> bool {
    if let Some(enabled) = config.git.enabled {
        return enabled;
    }
    // A .git file is intentional linked-worktree compatibility, not a missing repository.
    if !content_root.join(".git").exists() {
        return false;
    }
    let inside_work_tree = exec.run(&["rev-parse", "--is-inside-work-tree"], &[], None, None);
    // Keep uncertain detection enabled so the startup gate can report the actionable fault.
    if inside_work_tree.ok() && kt::trim(&inside_work_tree.stdout_text()) == "false" {
        return false;
    }
    true
}

/// Hands each commit's maintenance to `tasks` with the provider's own executor.
fn dispatching(tasks: Arc<GitMaintenanceTasks>, exec: GitExecutor) -> MaintenanceHook {
    Arc::new(move || {
        tasks.dispatch(&exec);
        Ok(())
    })
}

/// A provider over `work_tree` that commits as the configured identity at the system clock's time.
fn git_provider(
    config: &PlainbaseConfig,
    exec: GitExecutor,
    work_tree: &Path,
    git_home: PathBuf,
) -> GitCliHistoryProvider {
    let identity = CommitIdentity {
        name: config.git.author_name.clone(),
        email: config.git.author_email.clone(),
    };
    GitCliHistoryProvider::new(
        exec,
        work_tree,
        git_home,
        identity.clone(),
        identity,
        Arc::new(kt::SystemClock),
    )
}

// The shared git test helpers are public so the test build counts the ones these tests do not call as used.
#[cfg(test)]
#[path = "../../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;

#[cfg(test)]
#[path = "../../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::io;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use indexmap::IndexSet;
    use plainbase_config::{ConfigLoader, RootsConfig, RootsOrigin, StorageConfig};
    use plainbase_domain::content::TreePath;
    use plainbase_domain::root::RootBackend;
    use plainbase_git::RepoPathError;

    use super::git_oracle::GitOracle;
    use super::git_repo::install_script;
    use super::*;
    use crate::lifecycle::MaintenanceWork;
    use crate::runtime::ObjectHistoryCallbacks;

    const BOUND: Duration = Duration::from_secs(5);
    /// How long a commit must stay blocked while the test holds the shared lock. An unlocked commit ends well
    /// inside it.
    const LOCK_WINDOW: Duration = Duration::from_secs(1);
    const DUBIOUS_OWNERSHIP_GIT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_history_selection/dubious-ownership-git.sh"
    ));
    const NOT_A_WORK_TREE_GIT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_history_selection/not-a-work-tree-git.sh"
    ));

    type Workers = Arc<Mutex<Vec<JoinHandle<()>>>>;
    type Observed = Arc<Mutex<Vec<(PathBuf, PathBuf)>>>;

    fn temp_dir(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `git -C dir` directly, outside the code under test and without user or system configuration.
    fn run_git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_clear()
            .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        run_git(dir, &["init", "-b", "main", "."]);
    }

    fn page(path: &str) -> TreePath {
        TreePath::require(path).unwrap()
    }

    fn identity_resolver() -> RepoPathResolver {
        Arc::new(|path: &TreePath| Ok(path.value()))
    }

    fn inert() -> Arc<GitMaintenanceTasks> {
        Arc::new(GitMaintenanceTasks::inert())
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn git_provider_of(selected: &SelectedHistory) -> Arc<GitCliHistoryProvider> {
        match selected {
            SelectedHistory::Git(provider) => Arc::clone(provider),
            SelectedHistory::NoOp => panic!("the Git provider was expected, not the no-op adapter"),
        }
    }

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + BOUND;
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    // Detection: `git.enabled` overrides either direction, and `None` auto-detects a repository in CONTENT_DIR,
    // including a `.git` FILE (a linked worktree or submodule), which a directory check would miss and silently fall
    // to the no-op adapter.

    /// The selection for main's content root with every optional input at its default.
    fn resolve(config: &PlainbaseConfig) -> SelectedHistory {
        select_history_provider(
            config,
            config.main_content_root(),
            identity_resolver(),
            None,
            None,
            inert(),
        )
    }

    fn config(content: &Path, data: &Path, enabled: Option<bool>) -> PlainbaseConfig {
        let mut config = PlainbaseConfig::new(
            content.to_owned(),
            data.to_owned(),
            "0.0.0.0".to_owned(),
            8080,
        );
        config.git.enabled = enabled;
        config
    }

    /// A fresh content directory and DATA_DIR, both removed on drop.
    fn with_dirs() -> (tempfile::TempDir, tempfile::TempDir) {
        (
            temp_dir("plainbase-detect-content"),
            temp_dir("plainbase-detect-data"),
        )
    }

    /// Installs `script` as an executable stand-in for git in its own directory, removed on drop.
    fn fake_git(script: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = temp_dir("fake-git");
        let binary = dir.path().join("fake-git.sh");
        install_script(&binary, script);
        (dir, binary)
    }

    fn executor_running(
        content: &Path,
        data: &Path,
        git_binary: impl Into<OsString>,
    ) -> GitExecutor {
        GitExecutor::with_options(
            content,
            data.join("git-home"),
            GitExecutor::DEFAULT_TIMEOUT_SECONDS,
            git_binary,
            GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
            GitExecutor::DEFAULT_MAX_STDERR_BYTES,
        )
    }

    #[test]
    fn no_git_and_enabled_null_auto_selects_no_op() {
        let (content, data) = with_dirs();
        assert!(matches!(
            resolve(&config(content.path(), data.path(), None)),
            SelectedHistory::NoOp
        ));
    }

    #[test]
    fn a_real_repo_dir_and_enabled_null_auto_selects_git_cli_history_provider() {
        let (content, data) = with_dirs();
        init_repo(content.path());
        assert!(matches!(
            resolve(&config(content.path(), data.path(), None)),
            SelectedHistory::Git(_)
        ));
    }

    #[test]
    fn a_linked_worktree_repo_git_is_a_file_auto_selects_git_cli_history_provider_p1_2() {
        let (content, data) = with_dirs();
        // A real repository elsewhere with a linked worktree registered at `content`, where `.git` is a FILE holding a
        // `gitdir:` pointer, not a directory.
        let main_repo = temp_dir("plainbase-main-repo");
        init_repo(main_repo.path());
        // A worktree needs a commit to check out.
        fs::write(main_repo.path().join("seed.txt"), "x").unwrap();
        run_git(main_repo.path(), &["add", "seed.txt"]);
        run_git(
            main_repo.path(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-m",
                "seed",
            ],
        );
        // `worktree add` needs the target absent.
        fs::remove_dir_all(content.path()).unwrap();
        run_git(
            main_repo.path(),
            &["worktree", "add", content.path().to_str().unwrap()],
        );

        assert!(content.path().join(".git").is_file());
        assert!(matches!(
            resolve(&config(content.path(), data.path(), None)),
            SelectedHistory::Git(_)
        ));
    }

    #[test]
    fn enabled_false_overrides_a_present_repo_to_no_op_enabled_true_forces_git_without_a_repo() {
        let (content, data) = with_dirs();
        init_repo(content.path());
        assert!(matches!(
            resolve(&config(content.path(), data.path(), Some(false))),
            SelectedHistory::NoOp
        ));

        let (content, data) = with_dirs();
        assert!(matches!(
            resolve(&config(content.path(), data.path(), Some(true))),
            SelectedHistory::Git(_)
        ));
    }

    // `.git` exists and detection is automatic, but the git binary cannot start (the executor answers exit -1). This
    // must not silently drop to the no-op adapter, which would record no history in a real repository and skip the
    // actionable startup gate; detection stays on so the gate fails loudly.
    #[test]
    fn a_real_repo_with_an_unavailable_git_binary_selects_git_mode_gate_fails_loud_never_silent_no_op()
     {
        let (content, data) = with_dirs();
        init_repo(content.path());
        let absent_git = executor_running(content.path(), data.path(), "/nonexistent/git");
        assert!(git_enabled(
            &config(content.path(), data.path(), None),
            content.path(),
            &absent_git
        ));
    }

    // `.git` exists but `rev-parse` exits non-zero with a real repository error (`fatal: detected dubious
    // ownership`, exit 128, common under a Docker uid mismatch). Git ran and failed, which is not "not a work tree",
    // so Git mode stays on and the gate then fails loudly.
    #[test]
    fn a_real_repo_where_rev_parse_fails_with_dubious_ownership_exit_128_stays_git_mode_never_no_op()
     {
        let (content, data) = with_dirs();
        init_repo(content.path());
        let (_bin, fake_git) = fake_git(DUBIOUS_OWNERSHIP_GIT);
        let exec = executor_running(content.path(), data.path(), fake_git);
        assert!(git_enabled(
            &config(content.path(), data.path(), None),
            content.path(),
            &exec
        ));
    }

    // Git ran successfully and reported "false": definitively not a work tree (a bare repository, or inside
    // `.git`). This is the only case that drops to the no-op adapter.
    #[test]
    fn a_definitive_not_a_work_tree_rev_parse_ok_stdout_false_drops_to_no_op() {
        let (content, data) = with_dirs();
        // `.git` exists, so detection goes on to rev-parse.
        init_repo(content.path());
        let (_bin, fake_git) = fake_git(NOT_A_WORK_TREE_GIT);
        let exec = executor_running(content.path(), data.path(), fake_git);
        assert!(!git_enabled(
            &config(content.path(), data.path(), None),
            content.path(),
            &exec
        ));
    }

    // Main's `history`: enforced exactly like an extra's. Main used to get the legacy detect-or-override provider
    // whatever its `history` said, so `off` still committed into a detected repository and `native` skipped the strict
    // four-check guard and could `git init` a repository Plainbase does not own. These pin the selection; the guard's
    // checks run against real git in the guard's own tests.

    /// A temp content root holding a real one-commit repository, plus a temp DATA_DIR, both removed on drop.
    fn with_main_repo() -> (tempfile::TempDir, tempfile::TempDir) {
        let content = temp_dir("pb-history-mode");
        let data = temp_dir("pb-history-mode-data");
        let exec = GitExecutor::new(content.path(), data.path().join("git-home"));
        fs::create_dir_all(data.path().join("git-home")).unwrap();
        assert!(exec.run(&["init"], &[], None, None).ok());
        fs::write(content.path().join("a.md"), "---\ntitle: A\n---\n\n# A\n").unwrap();
        assert!(exec.run(&["add", "a.md"], &[], None, None).ok());
        let seed = [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@e",
            "commit",
            "-m",
            "seed",
        ];
        assert!(exec.run(&seed, &[], None, None).ok());
        (content, data)
    }

    /// The selection boot prepares over a config whose roots declare main at `content` with `history`.
    fn select_main(content: &Path, data: &Path, history: HistoryMode) -> RootHistorySelection {
        let env = IndexMap::from([("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned())]);
        let mut config = ConfigLoader::from_env(&env, data).unwrap();
        config.content_dir = content.to_owned();
        config.data_dir = data.to_owned();
        let main = Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: content.to_owned(),
            },
            true,
            history,
        );
        config.roots = Arc::new(
            RootsConfig::of(vec![main], RootsOrigin::Explicit, true, IndexSet::new()).unwrap(),
        );
        let registry = RootRegistry::of(config.roots.list().to_vec()).unwrap();
        prepare_root_history_selection(
            &config,
            &registry,
            identity_resolver(),
            &HashMap::new(),
            Arc::new(DeferredObjectHistory::new()),
            Arc::new(OnceLock::new()),
            inert(),
        )
        .unwrap()
    }

    #[test]
    fn main_with_history_off_records_nothing_even_sitting_in_a_real_repository_the_legacy_path_would_commit_into()
     {
        let (content, data) = with_main_repo();
        let selection = select_main(content.path(), data.path(), HistoryMode::Off);
        // The per-root map is what main's single provider resolves through.
        assert_eq!(selection.by_root.len(), 1);
        assert!(matches!(
            selection.by_root[&RootName::PRIMARY],
            SelectedHistory::NoOp
        ));
        assert!(!selection.by_root[&RootName::PRIMARY].provider().enabled());
        // The operator's repository is left exactly as they left it.
        assert_eq!(GitOracle::open(content.path()).head_commits().len(), 1);
    }

    #[test]
    fn main_with_history_native_over_a_foreign_repo_refuses_boot_the_strict_guard_is_not_skippable_for_main()
     {
        let (content, data) = with_main_repo();
        // Main is a plain subdirectory INSIDE somebody else's checkout: `git -C` walks up and finds the ancestor, so an
        // unguarded provider would happily commit our pages onto their branch.
        let nested = content.path().join("docs");
        fs::create_dir_all(&nested).unwrap();

        let selection = select_main(&nested, data.path(), HistoryMode::Native);
        let provider = git_provider_of(&selection.by_root[&RootName::PRIMARY]);
        // Serve's gate loop calls exactly this and turns a failure into an actionable `serve:` refusal.
        assert!(provider.gate_check().is_err());
        // A claimed root is never initialized: Plainbase does not create a repository it does not own.
        assert!(!nested.join(".git").exists());
    }

    #[test]
    fn main_with_history_auto_keeps_the_legacy_detect_or_override_behavior_the_synthesized_config_back_compat_pin()
     {
        let (content, data) = with_main_repo();
        let selection = select_main(content.path(), data.path(), HistoryMode::Auto);
        let provider = git_provider_of(&selection.by_root[&RootName::PRIMARY]);
        assert!(provider.enabled());
        // An owned repository at main's root: the auto arm passes, as it always has.
        provider.gate_check().unwrap();
    }

    // Maintenance wiring: the callbacks of the actual primary, extra-root and object selections, driven by real
    // commits. The injected job runner learns which executor it was handed by running Git through it.

    /// A one-way gate: `open` releases every waiter, now and later.
    #[derive(Default)]
    struct Gate {
        open: Mutex<bool>,
        opened: Condvar,
    }

    impl Gate {
        fn open(&self) {
            *lock(&self.open) = true;
            self.opened.notify_all();
        }

        fn wait(&self, timeout: Duration) -> bool {
            let (open, _) = self
                .opened
                .wait_timeout_while(lock(&self.open), timeout, |open| !*open)
                .unwrap_or_else(PoisonError::into_inner);
            *open
        }
    }

    /// The repository the executor's work tree belongs to, and the HOME it gives Git, which is its git-home.
    fn observe(exec: &GitExecutor) -> (PathBuf, PathBuf) {
        let top = exec.run(&["rev-parse", "--show-toplevel"], &[], None, None);
        let probe = [
            "-c",
            "plainbase.probe=~",
            "config",
            "--type=path",
            "plainbase.probe",
        ];
        let home = exec.run(&probe, &[], None, None);
        (
            PathBuf::from(kt::trim(&top.stdout_text())),
            PathBuf::from(kt::trim(&home.stdout_text())),
        )
    }

    /// Starts each worker as a named thread and keeps its handle, so the test can join it.
    fn tracked_spawner(
        workers: &Workers,
    ) -> impl Fn(String, MaintenanceWork) -> io::Result<()> + Send + Sync + 'static {
        let workers = Arc::clone(workers);
        move |name: String, work: MaintenanceWork| {
            let worker = thread::Builder::new().name(name).spawn(work)?;
            lock(&workers).push(worker);
            Ok(())
        }
    }

    /// Joins every worker started so far; a worker that ended in a panic was not contained.
    fn join_workers(workers: &Workers) {
        let started: Vec<_> = lock(workers).drain(..).collect();
        for worker in started {
            wait_until("a maintenance worker to end", || worker.is_finished());
            assert!(
                worker.join().is_ok(),
                "a maintenance worker ended with an uncaught panic"
            );
        }
    }

    fn spawn_closer(tasks: &Arc<GitMaintenanceTasks>) -> JoinHandle<()> {
        let tasks = Arc::clone(tasks);
        thread::spawn(move || tasks.close())
    }

    fn close_bounded(tasks: &Arc<GitMaintenanceTasks>, workers: &Workers) {
        let closer = spawn_closer(tasks);
        wait_until("product close within the bounded wait", || {
            closer.is_finished()
        });
        assert!(closer.join().is_ok());
        join_workers(workers);
    }

    fn local_config(primary: &Path, extra_root: &Path, data: &Path) -> PlainbaseConfig {
        let mut config = PlainbaseConfig::new(
            primary.to_owned(),
            data.to_owned(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.git.enabled = Some(true);
        let root = |name: RootName, path: &Path| {
            Root::new(
                name,
                RootBackend::Local {
                    path: path.to_owned(),
                },
                true,
                HistoryMode::Native,
            )
        };
        config.roots = Arc::new(
            RootsConfig::of(
                vec![root(RootName::PRIMARY, primary), root(extra(), extra_root)],
                RootsOrigin::Explicit,
                true,
                IndexSet::new(),
            )
            .unwrap(),
        );
        config
    }

    fn object_config(data: &Path) -> PlainbaseConfig {
        let mut config = PlainbaseConfig::new(
            "unused-object-content".into(),
            data.to_owned(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.git.enabled = Some(true);
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some("http://unused-object-endpoint".to_owned()),
            bucket: Some("unused-bucket".to_owned()),
            access_key_id: Some("unused-key".to_owned()),
            secret_access_key: Some("unused-secret".to_owned()),
            ..StorageConfig::default()
        };
        // The constructor synthesized a local main from the default storage; the topology follows the storage.
        config.roots = Arc::new(RootsConfig::synthesized(
            &config.content_dir,
            &config.storage,
        ));
        config
    }

    /// The object history resolver boot preparation passes: the armed callbacks' answer, or their refusal.
    fn deferred_repo_path(history: &Arc<DeferredObjectHistory>) -> RepoPathResolver {
        let history = Arc::clone(history);
        Arc::new(move |path: &TreePath| {
            history
                .repo_path(path)
                .map_err(|failure| RepoPathError::new(failure.to_string()))
        })
    }

    #[test]
    fn all_selected_local_callbacks_use_the_supplied_maintenance_owner_and_exact_provider_executors()
     {
        let primary = temp_dir("rh-select-primary");
        let extra_root = temp_dir("rh-select-extra");
        let data = temp_dir("rh-select-data");
        // Both roots are claimed, so their repositories must exist already: the provider never creates one.
        init_repo(primary.path());
        init_repo(extra_root.path());
        let config = local_config(primary.path(), extra_root.path(), data.path());
        let registry = RootRegistry::of(config.roots.list().to_vec()).unwrap();
        let observed = Observed::default();
        let workers = Workers::default();
        let tasks = Arc::new(
            GitMaintenanceTasks::new()
                .with_spawner(tracked_spawner(&workers))
                .with_job_runner({
                    let observed = Arc::clone(&observed);
                    move |exec: &GitExecutor| {
                        let seen = observe(exec);
                        lock(&observed).push(seen);
                        Ok(())
                    }
                }),
        );
        let object_locks = Arc::new(OnceLock::new());
        let selection = prepare_root_history_selection(
            &config,
            &registry,
            identity_resolver(),
            &HashMap::from([(extra(), identity_resolver())]),
            Arc::new(DeferredObjectHistory::new()),
            Arc::clone(&object_locks),
            Arc::clone(&tasks),
        )
        .unwrap();

        let claimed_primary = git_provider_of(&selection.by_root[&RootName::PRIMARY]);
        let claimed_extra = git_provider_of(&selection.by_root[&extra()]);
        let local_auto = git_provider_of(&select_history_provider(
            &config,
            primary.path(),
            identity_resolver(),
            None,
            None,
            Arc::clone(&tasks),
        ));

        // Only a real commit runs the maintenance callback, once per commit.
        for (provider, path) in [
            (&claimed_primary, "primary.md"),
            (&claimed_extra, "extra.md"),
            (&local_auto, "auto.md"),
        ] {
            provider
                .commit(&page(path), b"# Page\n", None, None)
                .unwrap();
        }
        close_bounded(&tasks, &workers);

        assert!(object_locks.get().is_none());
        let git_home = data.path().join("git-home");
        let primary_repo = fs::canonicalize(primary.path()).unwrap();
        let extra_repo = fs::canonicalize(extra_root.path()).unwrap();
        let mut dispatched = lock(&observed).clone();
        let mut expected = vec![
            (primary_repo.clone(), git_home.clone()),
            (extra_repo, git_home.clone()),
            (primary_repo, git_home),
        ];
        dispatched.sort();
        expected.sort();
        assert_eq!(dispatched, expected);
    }

    #[test]
    fn object_on_commit_follows_a_rejected_maintenance_dispatch_and_keeps_the_supplied_lock_monitor()
     {
        let data = temp_dir("rh-select-object-data");
        let mirror = data.path().join("mirror");
        // The provider creates the mirror's repository at its first commit, which runs inside this directory.
        fs::create_dir(&mirror).unwrap();
        let object_history = Arc::new(DeferredObjectHistory::new());
        let commits = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&commits);
        object_history
            .arm(ObjectHistoryCallbacks {
                repo_path: Arc::new(|path| Ok(path.value())),
                on_commit: Arc::new(move || {
                    counted.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
            })
            .unwrap();
        let accepted_entered = Arc::new(Gate::default());
        let accepted_release = Arc::new(Gate::default());
        let accepted_completed = Arc::new(Gate::default());
        let observed = Observed::default();
        let workers = Workers::default();
        let tasks = Arc::new(
            GitMaintenanceTasks::new()
                .with_spawner(tracked_spawner(&workers))
                .with_job_runner({
                    let observed = Arc::clone(&observed);
                    let (entered, release, completed) = (
                        Arc::clone(&accepted_entered),
                        Arc::clone(&accepted_release),
                        Arc::clone(&accepted_completed),
                    );
                    move |exec: &GitExecutor| {
                        let seen = observe(exec);
                        lock(&observed).push(seen);
                        entered.open();
                        if !release.wait(BOUND) {
                            return Err("accepted maintenance release timed out".into());
                        }
                        completed.open();
                        Ok(())
                    }
                }),
        );
        let config = object_config(data.path());
        let selection = prepare_root_history_selection(
            &config,
            &RootRegistry::of(config.roots.list().to_vec()).unwrap(),
            deferred_repo_path(&object_history),
            &HashMap::new(),
            Arc::clone(&object_history),
            Arc::new(OnceLock::new()),
            Arc::clone(&tasks),
        )
        .unwrap();
        let provider = git_provider_of(&selection.by_root[&RootName::PRIMARY]);
        let expected_locks = selection
            .object_locks
            .get_or_init(GitRepoLocks::default)
            .clone();

        provider
            .commit(&page("a.md"), b"# A\n", None, None)
            .unwrap();
        assert!(accepted_entered.wait(BOUND));
        assert_eq!(
            *lock(&observed),
            [(
                fs::canonicalize(&mirror).unwrap(),
                data.path().join("git-home")
            )]
        );
        // The JVM suite also checked that this executor is a different instance from the provider's own. Both name the
        // mirror and the shared git-home, so instance identity is all that told them apart.
        assert_eq!(commits.load(Ordering::SeqCst), 1);

        let closer = spawn_closer(&tasks);
        wait_until("maintenance admission to close", || {
            tasks.admission_closed_for_test()
        });
        assert!(!closer.is_finished());

        // While the test holds the selection's repo_write lock, a commit cannot reach its maintenance callback: the
        // provider commits under that same lock.
        let held = expected_locks.lock_repo_write();
        let committing = {
            let provider = Arc::clone(&provider);
            thread::spawn(move || {
                provider
                    .commit(&page("b.md"), b"# B\n", None, None)
                    .map(drop)
            })
        };
        thread::sleep(LOCK_WINDOW);
        assert!(!committing.is_finished());
        assert_eq!(commits.load(Ordering::SeqCst), 1);
        drop(held);
        wait_until("the released commit to end", || committing.is_finished());
        committing.join().unwrap().unwrap();
        // Admission is closed, so maintenance was refused, and the commit still reached the ship callback.
        assert_eq!(commits.load(Ordering::SeqCst), 2);
        assert_eq!(lock(&observed).len(), 1);

        accepted_release.open();
        assert!(accepted_completed.wait(BOUND));
        join_workers(&workers);
        wait_until("product close", || closer.is_finished());
        assert!(closer.join().is_ok());
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
    }
}
