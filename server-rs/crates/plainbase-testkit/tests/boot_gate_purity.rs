//! Boot inspection leaves the filesystem, repositories and application database untouched.

#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use indexmap::IndexMap;
use plainbase_cli::boot_gate_for;
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_domain::root::Kind;
use plainbase_testkit::write_page;

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_gate_purity/page.md"
));
const DOCUMENT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_gate_purity/doc.md"
));
const ROOTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_gate_purity/roots.toml"
));
const ROOT_PATH_MARKERS: [&str; 3] = ["@MAIN@", "@CLAIMED@", "@MISSING@"];

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    path: PathBuf,
    size: Option<u64>,
    modified_millis: i128,
}

fn epoch_millis(time: SystemTime) -> i128 {
    let nanos = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos() as i128,
        Err(error) => -(error.duration().as_nanos() as i128),
    };
    nanos.div_euclid(1_000_000)
}

#[test]
fn epoch_millis_rounds_down_on_both_sides_of_the_epoch() {
    let sub_millisecond = std::time::Duration::from_micros(999);
    assert_eq!(epoch_millis(SystemTime::UNIX_EPOCH + sub_millisecond), 0);
    assert_eq!(epoch_millis(SystemTime::UNIX_EPOCH - sub_millisecond), -1);
}

fn snapshot(roots: &[&Path]) -> io::Result<Vec<Entry>> {
    fn visit(path: &Path, entries: &mut Vec<Entry>) -> io::Result<()> {
        let metadata = fs::metadata(path)?;
        entries.push(Entry {
            path: path.to_owned(),
            size: metadata.is_file().then_some(metadata.len()),
            modified_millis: epoch_millis(metadata.modified()?),
        });
        // Record a link's target metadata without walking into a linked directory.
        if fs::symlink_metadata(path)?.is_dir() {
            for child in fs::read_dir(path)? {
                visit(&child?.path(), entries)?;
            }
        }
        Ok(())
    }

    let mut entries = Vec::new();
    for root in roots {
        if root.try_exists()? {
            visit(root, &mut entries)?;
        }
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn local_dirs(base: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let data = base.join("data");
    let main = base.join("main");
    fs::create_dir(&data)?;
    fs::create_dir(&main)?;
    write_page(&main, "page.md", PAGE)?;
    Ok((data, main))
}

fn fixture_path(path: &Path) -> TestResult<&str> {
    path.to_str()
        .ok_or_else(|| format!("boot gate purity fixture path is not valid UTF-8: {path:?}").into())
}

fn config(base: &Path, data: &Path, settings: &[(&str, &str)]) -> TestResult<PlainbaseConfig> {
    let mut env = IndexMap::from([("DATA_DIR".to_owned(), fixture_path(data)?.to_owned())]);
    env.extend(
        settings
            .iter()
            .map(|&(key, value)| (key.to_owned(), value.to_owned())),
    );
    Ok(ConfigLoader::from_env_and_file(&env, base, base)?)
}

#[test]
fn roots_fixture_has_one_placeholder_per_path() {
    for marker in ROOT_PATH_MARKERS {
        assert_eq!(
            ROOTS.matches(marker).count(),
            1,
            "roots.toml marker {marker}"
        );
    }
}

// Candidate validation can run without the server's data lock. Snapshot both the state and
// content trees so even a write to the operator's repository would be visible.
#[test]
fn the_boot_gate_creates_nothing_not_the_git_home_not_a_repo_not_a_single_byte() -> TestResult {
    let base = tempfile::Builder::new()
        .prefix("pb-gate-purity")
        .tempdir()?;
    let (data, main) = local_dirs(base.path())?;
    let claimed = base.path().join("claimed");
    let missing = base.path().join("not-mounted");
    fs::create_dir(&claimed)?;
    write_page(&claimed, "doc.md", DOCUMENT)?;
    // An existing repo exercises read-only auto-detection. The claimed non-repo exercises
    // the native-history refusal.
    git_repo::raw_git(&main, &["init", "-q"]);

    let mut operator = ROOTS.to_owned();
    for (marker, path) in ROOT_PATH_MARKERS
        .into_iter()
        .zip([&main, &claimed, &missing])
    {
        operator = operator.replace(marker, &serde_json::to_string(fixture_path(path)?)?);
    }
    write_page(&data, "plainbase.toml", &operator)?;
    let config = config(base.path(), &data, &[])?;
    let git_home = data.join("git-home");
    assert!(!git_home.try_exists()?, "precondition: git-home is absent");

    let roots = [data.as_path(), main.as_path(), claimed.as_path()];
    let before = snapshot(&roots)?;
    let gate = boot_gate_for(&config)?;
    let after = snapshot(&roots)?;

    assert!(
        gate.refusals
            .iter()
            .any(|refusal| refusal.kind == Kind::GitGate),
        "precondition: the claimed root must be refused"
    );
    assert_eq!(before, after, "the boot gate mutated the filesystem");
    assert!(
        !git_home.try_exists()?,
        "only preparation may create the git-home"
    );
    assert!(
        !claimed.join(".git").try_exists()?,
        "the gate initialized a repo it does not own"
    );
    Ok(())
}

// Forced Git on a primary without a repository is the case where preparation would run git init.
#[test]
fn a_forced_on_git_main_with_no_repository_is_not_git_inited_by_the_gate() -> TestResult {
    let base = tempfile::Builder::new()
        .prefix("pb-gate-purity-init")
        .tempdir()?;
    let (data, main) = local_dirs(base.path())?;
    let git_dir = main.join(".git");
    assert!(!git_dir.try_exists()?, "precondition: main is not a repo");
    let config = config(
        base.path(),
        &data,
        &[
            ("CONTENT_DIR", fixture_path(&main)?),
            ("PLAINBASE_GIT_ENABLED", "true"),
        ],
    )?;

    let roots = [data.as_path(), main.as_path()];
    let before = snapshot(&roots)?;
    boot_gate_for(&config)?;
    let after = snapshot(&roots)?;

    assert!(
        !git_dir.try_exists()?,
        "the gate initialized the operator's repository"
    );
    assert!(
        !data.join("git-home").try_exists()?,
        "the gate created the git-home"
    );
    assert_eq!(before, after, "the boot gate mutated the filesystem");
    Ok(())
}

// The first app database open would run migrations without the server's data lock.
#[test]
fn the_boot_gate_opens_no_database_the_first_open_would_run_the_migration_unlocked() -> TestResult {
    let base = tempfile::Builder::new().prefix("pb-gate-nodb").tempdir()?;
    let (data, main) = local_dirs(base.path())?;
    let config = config(base.path(), &data, &[("CONTENT_DIR", fixture_path(&main)?)])?;
    boot_gate_for(&config)?;

    assert!(
        !config.app_database_path().try_exists()?,
        "the gate opened the app database"
    );
    Ok(())
}
