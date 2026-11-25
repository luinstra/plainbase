//! Port of the repository harness in `server/src/test/kotlin/com/plainbase/frameworks/git/GitTestHarness.kt`, plus the
//! executable-script installer the provider tests share.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use plainbase_domain::history::CommitIdentity;
use plainbase_domain::kt::Clock;
use plainbase_git::GitExecutor;
use time::OffsetDateTime;

/// A canonical, reproducible commit time (2026-06-01T00:00:00Z) for the pinned-SHA tests.
pub const FIXED_EPOCH_SECONDS: i64 = 1_780_272_000;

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
