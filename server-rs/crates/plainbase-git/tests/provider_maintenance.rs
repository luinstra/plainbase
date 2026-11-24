//! Auto-maintenance of the git history provider over a real `git`: the tests of
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitMaintenanceTest.kt` and the hostile-remote maintenance test
//! of `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt`.
//!
//! Plumbing commits skip the auto-GC that porcelain runs, so a best-effort maintenance dispatcher fires after each
//! successful commit, and a maintenance failure never fails the save. Most cases inject the dispatcher; the real one
//! runs git off the write-pipeline monitor.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use git_oracle::GitOracle;
use git_repo::GitRepo;
use plainbase_domain::content::TreePath;
use plainbase_git::{GitCliHistoryProvider, GitExecutor, run_auto_maintenance};
use provider::ProviderOver;

const NO_MAINTENANCE_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_maintenance/no-maintenance-git.sh"
));
const EVIL_EXT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_maintenance/evil-ext.sh"
));

fn page() -> TreePath {
    TreePath::require("page.md").unwrap()
}

/// A provider whose maintenance dispatcher only counts its calls, and that count.
fn counting_provider(repo: &GitRepo) -> (GitCliHistoryProvider, Arc<AtomicUsize>) {
    let fired = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&fired);
    let provider = ProviderOver {
        maintenance: Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());
    (provider, fired)
}

fn head_commit_count(root: &Path) -> usize {
    GitOracle::open(root).head_commits().len()
}

/// Writes an executable script. A child process writes it, because a sibling test forking git while this process
/// held a writable descriptor on the script would make its later exec fail with ETXTBSY.
fn install_script(path: &Path, script: &str) {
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
        .expect("the script installer can be started");
    assert!(
        status.success(),
        "installing {} failed: {status}",
        path.display()
    );
}

/// The absolute path of the git this test process would run. The executor clears PATH, so a stand-in that delegates
/// to git must be told where it is.
fn real_git() -> String {
    let output = Command::new("/bin/sh")
        .args(["-c", "command -v git"])
        .stdin(Stdio::null())
        .output()
        .expect("a shell can be started");
    assert!(output.status.success(), "no git on PATH");
    let path = String::from_utf8(output.stdout).expect("the git path is UTF-8");
    path.strip_suffix('\n').unwrap_or(&path).to_owned()
}

#[test]
fn the_maintenance_dispatcher_fires_once_per_successful_commit() {
    let repo = GitRepo::new();
    let (provider, fired) = counting_provider(&repo);
    for n in 0..4 {
        provider
            .commit(&page(), format!("v{n}\n").as_bytes(), None, None)
            .unwrap();
    }
    assert_eq!(fired.load(Ordering::SeqCst), 4);
}

#[test]
fn a_no_op_idempotent_commit_still_returns_and_does_not_over_fire_maintenance() {
    let repo = GitRepo::new();
    let (provider, fired) = counting_provider(&repo);
    let bytes = b"same\n";
    provider.commit(&page(), bytes, None, None).unwrap();
    // An idempotent no-op returns early, before the maintenance dispatch.
    provider.commit(&page(), bytes, None, None).unwrap();
    assert_eq!(fired.load(Ordering::SeqCst), 1);
}

#[test]
fn a_maintenance_dispatcher_that_throws_does_not_fail_the_save_non_fatal() {
    let repo = GitRepo::new();
    let provider = ProviderOver {
        maintenance: Some(Arc::new(|| Err("maintenance boom".into()))),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());
    // The commit must still succeed and return despite the failing dispatcher.
    let commit = provider.commit(&page(), b"content\n", None, None).unwrap();
    let commits = GitOracle::open(repo.root()).head_commits();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].id, commit.sha);
}

#[test]
fn the_default_dispatcher_runs_git_maintenance_after_every_commit_without_disturbing_history() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    // No injected dispatcher: the real default (`git maintenance run --auto`, falling back to `gc --auto` on old git)
    // runs inline here. It must complete cleanly and leave history intact; the dispatch is best-effort and non-fatal,
    // and git's own --auto heuristics decide when to pack.
    let provider = ProviderOver {
        maintenance: None,
        ..ProviderOver::default()
    }
    .build(exec.clone(), repo.root(), repo.home());
    for n in 0..6 {
        provider
            .commit(&page(), format!("version {n}\n").as_bytes(), None, None)
            .unwrap();
    }
    assert_eq!(head_commit_count(repo.root()), 6);
    // The object store stays consistent through maintenance.
    assert!(exec.run(&["fsck"], &[], None, None).ok());
}

#[test]
fn an_explicit_gc_through_the_off_monitor_dispatcher_bounds_loose_object_growth_f3_outcome() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    // The protection auto-maintenance gives, here forced through an explicit gc on the same dispatcher seam: packing
    // loose objects bounds .git/objects growth, which would otherwise grow without limit because plumbing commits
    // never trigger auto-GC.
    let gc = exec.clone();
    let provider = ProviderOver {
        maintenance: Some(Arc::new(move || {
            gc.run(&["gc", "--quiet"], &[], None, None);
            Ok(())
        })),
        ..ProviderOver::default()
    }
    .build(exec, repo.root(), repo.home());
    for n in 0..8 {
        provider
            .commit(&page(), format!("version {n}\n").as_bytes(), None, None)
            .unwrap();
    }

    let packs = fs::read_dir(repo.root().join(".git/objects/pack"))
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".pack")
        })
        .count();
    assert!(packs > 0, "no pack was written");
    assert_eq!(head_commit_count(repo.root()), 8);
}

// When `git maintenance run` is unavailable (git older than 2.30, here a stand-in that exits non-zero for it), the
// shared auto-maintenance helper falls back to `gc --auto`, so old hosts still get auto-GC. The JVM test spied on the
// executor; the Rust executor runs a real process, so a stand-in git refuses `maintenance` and hands every other call
// to the real git.
#[test]
fn auto_maintenance_falls_back_to_gc_auto_when_git_maintenance_is_unavailable_p2_c() {
    let repo = GitRepo::new();
    let home = repo.home();
    fs::write(home.join("real-git"), format!("{}\n", real_git())).unwrap();
    let stand_in = home.join("git");
    install_script(&stand_in, NO_MAINTENANCE_GIT);
    let exec = GitExecutor::with_options(
        repo.root(),
        home,
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        &stand_in,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    );
    // A real repository, so gc --auto has something to run against.
    let init = exec.run(&["init"], &[], None, None);
    assert!(init.ok(), "{}", init.stderr);

    run_auto_maintenance(&exec);

    // The fallback fired: gc --auto ran after the maintenance probe failed.
    let calls = fs::read_to_string(home.join("calls")).unwrap();
    assert_eq!(
        calls.split_terminator('\n').collect::<Vec<_>>(),
        ["init", "maintenance run --auto --quiet", "gc --auto"]
    );
}

// The `ext::` transport lets a remote URL run an arbitrary command. This test pairs an `ext::` remote with a prefetch
// setting and runs auto-maintenance, as the JVM test did, but it cannot fail for that reason: `maintenance.prefetch` is
// not a key git reads, `git maintenance run --auto` never schedules the prefetch task even when it is enabled, `gc
// --auto` (the fallback for a git without `maintenance`) does local housekeeping only, and git refuses `ext::` by
// default anyway. The live check of the executor's pinned `-c protocol.ext.allow=never` is
// `the_pinned_config_refuses_an_ext_remote_that_the_repository_config_allows`. What this test does show: maintenance
// completes over the hostile config, the helper never runs and the object store stays consistent.
#[test]
fn auto_maintenance_never_runs_an_ext_remote_even_with_a_hostile_prefetch_config_c_protocol_ext_allow_never()
 {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = ProviderOver {
        maintenance: None,
        ..ProviderOver::default()
    }
    .build(exec.clone(), root, repo.home());
    provider
        .commit(
            &TreePath::require("docs/page.md").unwrap(),
            b"content\n",
            None,
            None,
        )
        .unwrap();

    // The ext:: helper writes a sentinel if the ext transport ever runs it.
    let ext_sentinel = root.join("EXT_REMOTE_RAN");
    let ext_script = root.join("evil-ext.sh");
    install_script(&ext_script, EVIL_EXT);
    // The JVM test's hostile config: a remote whose URL is an ext:: transport invoking the helper, beside a prefetch
    // setting git does not read.
    let ext_url = format!("ext::{} %S", ext_script.display());
    for args in [
        vec!["config", "maintenance.prefetch", "true"],
        vec!["remote", "add", "evil", ext_url.as_str()],
        vec![
            "config",
            "remote.evil.fetch",
            "+refs/heads/*:refs/remotes/evil/*",
        ],
    ] {
        let configured = exec.run(&args, &[], None, None);
        assert!(configured.ok(), "git {args:?}: {}", configured.stderr);
    }

    // The real default dispatcher: `maintenance run --auto`, else `gc --auto`.
    run_auto_maintenance(&exec);

    // The helper never ran.
    assert!(!ext_sentinel.exists());
    // The object store stays consistent after maintenance; this does not show that GC did any work.
    assert!(exec.run(&["fsck"], &[], None, None).ok());

    // Not in the JVM test: the helper does write its sentinel once the transport is allowed, so its absence above
    // means it never ran, not that it could not write.
    let control = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "protocol.ext.allow=always", "ls-remote", "evil"])
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .expect("git can be started");
    assert!(!control.status.success());
    assert!(ext_sentinel.exists());
}

// Not in the JVM suite: a dispatcher that panics is contained like one that fails, so the landed commit still returns.
#[test]
fn a_maintenance_dispatcher_that_panics_does_not_fail_the_save() {
    let repo = GitRepo::new();
    let provider = ProviderOver {
        maintenance: Some(Arc::new(|| panic!("maintenance panicked"))),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());
    let commit = provider.commit(&page(), b"content\n", None, None).unwrap();
    let commits = GitOracle::open(repo.root()).head_commits();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].id, commit.sha);
}

// Not in the JVM suite: the live witness for the executor's `-c protocol.ext.allow=never`. git refuses the ext
// transport by default, so the hostile repository also allows it in its own config, as an attacker-controlled checkout
// could; the pinned command-line value overrides that, and the helper never runs.
#[test]
fn the_pinned_config_refuses_an_ext_remote_that_the_repository_config_allows() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let ext_sentinel = root.join("EXT_REMOTE_RAN");
    let ext_script = root.join("evil-ext.sh");
    install_script(&ext_script, EVIL_EXT);
    let ext_url = format!("ext::{} %S", ext_script.display());
    for args in [
        vec!["init"],
        vec!["config", "protocol.ext.allow", "always"],
        vec!["remote", "add", "evil", ext_url.as_str()],
    ] {
        let configured = exec.run(&args, &[], None, None);
        assert!(configured.ok(), "git {args:?}: {}", configured.stderr);
    }

    let listed = exec.run(&["ls-remote", "evil"], &[], None, None);

    assert!(!listed.ok());
    assert!(
        listed.stderr.contains("transport 'ext' not allowed"),
        "{}",
        listed.stderr
    );
    assert!(!ext_sentinel.exists());
}
