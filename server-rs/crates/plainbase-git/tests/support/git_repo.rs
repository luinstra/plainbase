//! Port of the repository harness in `server/src/test/kotlin/com/plainbase/frameworks/git/GitTestHarness.kt`, plus the
//! executable-script installer, git stand-ins, raw-git reads and setup steps the provider tests share.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use plainbase_domain::compat::{self, Clock};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::CommitIdentity;
use plainbase_git::GitExecutor;
use time::OffsetDateTime;

/// A canonical, reproducible commit time (2026-06-01T00:00:00Z) for the pinned-SHA tests.
pub const FIXED_EPOCH_SECONDS: i64 = 1_780_272_000;

/// The hermetic executor nulls global and system config, so porcelain `git commit` and `merge` have no user identity;
/// test setup supplies one through the environment (the provider sets its own for `commit-tree`).
pub const IDENTITY_ENV: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "T"),
    ("GIT_AUTHOR_EMAIL", "t@localhost"),
    ("GIT_AUTHOR_DATE", "@100 +0000"),
    ("GIT_COMMITTER_NAME", "T"),
    ("GIT_COMMITTER_EMAIL", "t@localhost"),
    ("GIT_COMMITTER_DATE", "@100 +0000"),
];

/// A fresh temp content tree and a separate git-home that holds the provider's temp indexes, both removed on drop.
/// The tree is left empty, not initialized, so the provider creates the repository itself.
#[derive(Debug)]
pub struct GitRepo {
    root: tempfile::TempDir,
    home: tempfile::TempDir,
}

impl GitRepo {
    pub fn new() -> Self {
        Self {
            root: temp_dir("plainbase-git-test"),
            home: temp_dir("plainbase-git-home"),
        }
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    pub fn home(&self) -> &Path {
        self.home.path()
    }

    /// The hermetic executor over this tree, homed in this repository's git-home.
    pub fn executor(&self) -> GitExecutor {
        GitExecutor::new(self.root(), self.home())
    }
}

impl Default for GitRepo {
    fn default() -> Self {
        Self::new()
    }
}

/// A fresh DATA_DIR trio for one bundle DR test: the git-home, tmp and restore sentinel paths under one temp
/// directory, removed on drop. None of the three is created.
#[derive(Debug)]
pub struct DataDirHarness {
    pub git_home_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub sentinel_path: PathBuf,
    _data_dir: tempfile::TempDir,
}

impl DataDirHarness {
    pub fn new() -> Self {
        let data_dir = temp_dir("plainbase-bundledr-data");
        Self {
            git_home_dir: data_dir.path().join("git-home"),
            tmp_dir: data_dir.path().join("tmp"),
            sentinel_path: data_dir.path().join("restore-pending"),
            _data_dir: data_dir,
        }
    }
}

impl Default for DataDirHarness {
    fn default() -> Self {
        Self::new()
    }
}

/// A clock pinned at `seconds` past the epoch, for reproducible commit SHAs across runs.
pub fn fixed_clock(seconds: i64) -> Arc<dyn Clock> {
    let instant =
        OffsetDateTime::from_unix_timestamp(seconds).expect("the pinned time is in range");
    Arc::new(FixedClock(instant))
}

/// The default test identity.
pub fn test_identity() -> CommitIdentity {
    CommitIdentity {
        name: "Plainbase".to_owned(),
        email: "plainbase@localhost".to_owned(),
    }
}

/// Writes an executable (mode 755) script through a child shell, so this process never holds a writable descriptor to
/// a file that is later executed: a parallel test's fork could inherit one and make that exec fail with ETXTBSY.
pub fn install_script(path: &Path, script: &str) {
    let status = Command::new("/bin/sh")
        .args([
            "-ec",
            r#"printf '%s' "$2" > "$1"
exec /bin/chmod 755 "$1""#,
            "install-script",
        ])
        .arg(path)
        .arg(script)
        .status()
        .expect("/bin/sh can be started");
    assert!(
        status.success(),
        "installing {} failed: {status}",
        path.display()
    );
}

/// Writes a git stand-in named `file_name` into `dir`: `values` become shell variables ahead of `body`. The executor
/// clears the child's environment, so the test process's PATH is exported first; otherwise the stand-in's own `git`
/// would come from the shell's default search path (on macOS the system git), not the git the executor and the oracle
/// run. Values are single-quoted, so no byte of them is expanded; an embedded quote closes, escapes and reopens the
/// quoting.
pub fn install_git(dir: &Path, file_name: &str, body: &str, values: &[(&str, &str)]) -> PathBuf {
    let quote = |value: &str| format!("'{}'", value.replace('\'', r"'\''"));
    let mut script = "#!/bin/sh\n".to_owned();
    if let Ok(path) = std::env::var("PATH") {
        script += &format!("export PATH={}\n", quote(&path));
    }
    for (name, value) in values {
        script += &format!("{name}={}\n", quote(value));
    }
    script += body;
    let file = dir.join(file_name);
    install_script(&file, &script);
    file
}

/// An executor over `work_tree`, homed in `home`, that runs `binary` as git.
pub fn executor_running(work_tree: &Path, home: &Path, binary: impl Into<OsString>) -> GitExecutor {
    executor_running_with_timeout(
        work_tree,
        home,
        binary,
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
    )
}

/// [`executor_running`] with a per-call timeout of `timeout_seconds`.
pub fn executor_running_with_timeout(
    work_tree: &Path,
    home: &Path,
    binary: impl Into<OsString>,
    timeout_seconds: i64,
) -> GitExecutor {
    GitExecutor::with_options(
        work_tree,
        home,
        timeout_seconds,
        binary,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    )
}

/// The git the default executor runs: the first `git` file on this process's PATH.
pub fn real_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH names where git is");
    std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| std::path::absolute(candidate).ok())
        .expect("git is on PATH")
}

/// Runs a setup step through the executor and requires it to succeed.
pub fn git_ok(exec: &GitExecutor, args: &[&str]) {
    git_ok_with(exec, args, &[]);
}

/// [`git_ok`] with `env` added to the child's environment.
pub fn git_ok_with(exec: &GitExecutor, args: &[&str], env: &[(&str, &str)]) {
    let result = exec.run(args, env, None, None);
    assert!(result.ok(), "git {args:?} failed: {}", result.stderr);
}

/// Raw Git over `root` for the reads the oracle does not offer (the live index, `status`, a path-limited log), outside
/// the executor and so without its pinned `-c` configuration. Requires success and returns stdout.
pub fn raw_git(root: &Path, args: &[&str]) -> String {
    raw_git_with_home(root, None, args)
}

/// [`raw_git`], with `HOME` set when given, for a repository hook that writes under it.
pub fn raw_git_with_home(root: &Path, home: Option<&Path>, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .envs(home.map(|home| ("HOME", home)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .expect("git can be started");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        compat::decode_to_string(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git printed UTF-8")
}

/// Writes `content` to `path` under `root`, creating its parent directories.
pub fn write(root: &Path, path: &str, content: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().unwrap_or(root)).unwrap();
    fs::write(target, content).unwrap();
}

/// The names of the provider's per-operation temp indexes left in `home`.
pub fn temp_indexes(home: &Path) -> Vec<String> {
    fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("idx-"))
        .collect()
}

pub fn tree_path(raw: &str) -> TreePath {
    TreePath::require(raw).unwrap()
}

/// `docs/page.md`, the page most provider tests save.
pub fn page() -> TreePath {
    tree_path("docs/page.md")
}

/// `page.md` at the content root, the page the byte-fidelity and maintenance tests save.
pub fn root_page() -> TreePath {
    tree_path("page.md")
}

pub fn utf8(path: &Path) -> &str {
    path.to_str().expect("temp paths are UTF-8")
}

struct FixedClock(OffsetDateTime);

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        self.0
    }
}

fn temp_dir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .expect("a temp directory can be created")
}
