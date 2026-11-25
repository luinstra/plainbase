//! The git history provider's reads over awkward real histories and hostile repository config, its `prepare` before the
//! first read, and the startup gate over an object-mode mirror and an old git: the remaining read tests of
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt`, the native suite
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/GitObjectBootGateNativeTest.kt` and the gate half of
//! `server/src/test/kotlin/com/plainbase/frameworks/cli/MigrationProposalBootProcessTest.kt`. Stored commits and refs are
//! read back through the raw-git oracle.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use git_oracle::GitOracle;
use git_repo::{FIXED_EPOCH_SECONDS, GitRepo, fixed_clock, install_script, test_identity};
use indexmap::IndexMap;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{Commit, HistoryError};
use plainbase_git::{GitCliHistoryProvider, GitError, GitExecutor};
use provider::provider_over;

macro_rules! fixture {
    ($dir:literal, $name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/",
            $dir,
            "/",
            $name
        ))
    };
}

const EVIL_DIFF: &str = fixture!("provider_reads_hardening", "evil-diff.sh");
const EVIL_TEXTCONV: &str = fixture!("provider_reads_hardening", "evil-textconv.sh");
const EVIL_GPG: &str = fixture!("provider_reads_hardening", "evil-gpg.sh");
const FAKE_GPG_SIGNER: &str = fixture!("provider_reads_hardening", "fake-gpg-signer.sh");
const TOO_OLD_GIT: &str = fixture!("provider_reads", "too-old-git.sh");

/// The hermetic executor nulls global and system config, so porcelain `git commit` and `merge` have no user identity;
/// the test setup supplies one through the environment (the provider sets its own for `commit-tree`).
const IDENTITY_ENV: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "T"),
    ("GIT_AUTHOR_EMAIL", "t@localhost"),
    ("GIT_AUTHOR_DATE", "@100 +0000"),
    ("GIT_COMMITTER_NAME", "T"),
    ("GIT_COMMITTER_EMAIL", "t@localhost"),
    ("GIT_COMMITTER_DATE", "@100 +0000"),
];

fn page() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

/// Runs a setup step through the executor and requires it to succeed.
fn git_ok(exec: &GitExecutor, args: &[&str]) {
    git_ok_with(exec, args, &[]);
}

fn git_ok_with(exec: &GitExecutor, args: &[&str], env: &[(&str, &str)]) {
    let result = exec.run(args, env, None, None);
    assert!(result.ok(), "git {args:?} failed: {}", result.stderr);
}

/// Raw git over `root`, outside the executor and so without its pinned `-c` configuration.
fn raw_git(root: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .expect("git can be started")
}

fn resolve(root: &Path, rev: &str) -> String {
    GitOracle::open(root)
        .resolve(rev)
        .unwrap_or_else(|| panic!("{rev} names nothing"))
}

fn write(root: &Path, path: &str, content: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(target, content).unwrap();
}

fn shas(commits: &[Commit]) -> Vec<&str> {
    commits.iter().map(|commit| commit.sha.as_str()).collect()
}

fn last_touch(provider: &GitCliHistoryProvider, path: &TreePath) -> String {
    provider.last_commits(std::slice::from_ref(path)).unwrap()[path]
        .sha
        .clone()
}

/// A provider built with the constructor as the native suite does: the default identity, the 1780272000 clock and no
/// maintenance.
fn native_provider(exec: GitExecutor, work_tree: &Path, home: &Path) -> GitCliHistoryProvider {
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

/// Installs `body` as an executable `/bin/sh` script named `git` in `dir`.
fn install_stand_in(dir: &Path, body: &str) -> PathBuf {
    let file = dir.join("git");
    install_script(&file, &format!("#!/bin/sh\n{body}"));
    file
}

/// The operator message of a startup gate refusal, which reaches the port as [`HistoryError::Other`] holding
/// [`GitError::Unavailable`].
fn unavailable_message(failure: &HistoryError) -> &str {
    let HistoryError::Other(other) = failure else {
        panic!("a gate refusal reaches the port as Other, got {failure:?}");
    };
    let Some(GitError::Unavailable(message)) = other.downcast_ref() else {
        panic!("a gate refusal is the unavailable-git failure, got {other:?}");
    };
    message
}

#[test]
fn prepare_creates_the_content_root_repo_so_the_first_read_is_empty_no_serve_abort_and_a_later_save_commits_there()
 {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    assert!(!repo.root().join(".git").exists());

    provider.prepare().unwrap();

    assert!(repo.root().join(".git").exists());
    // The first rebuild's read: empty history, not an operational failure, so citations carry no commit and serve goes on.
    assert_eq!(provider.last_commits(&[page()]).unwrap(), IndexMap::new());
    assert_eq!(provider.log(&page(), None).unwrap(), Vec::new());

    // A later save commits into the content-root repo.
    let commit = provider.commit(&page(), b"first\n", None, None).unwrap();
    let commits = GitOracle::open(repo.root()).head_commits();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].id, commit.sha);
}

// The wrong-repo hole: a CONTENT_DIR nested inside an ancestor checkout with no `.git` of its own. Without the nested init,
// the startup `git -C content log` walks up to the ancestor `.git` and reads the ancestor's commits.
#[test]
fn prepare_inits_a_nested_repo_for_a_content_dir_inside_an_ancestor_checkout_reads_never_see_the_ancestor()
 {
    let repo = GitRepo::new();
    let outer = repo.root();
    let home = repo.home();
    // An ancestor checkout with a real commit touching the path a content page would use.
    let outer_exec = GitExecutor::new(outer, home);
    git_ok(&outer_exec, &["init"]);
    fs::create_dir_all(outer.join("docs")).unwrap();
    provider_over(outer_exec, outer, home)
        .commit(&page(), b"ancestor version\n", None, None)
        .unwrap();
    let ancestor_sha = resolve(outer, "HEAD");

    // CONTENT_DIR is a subdirectory of the ancestor, with no `.git` of its own.
    let content = outer.join("content");
    fs::create_dir_all(&content).unwrap();
    let provider = provider_over(GitExecutor::new(&content, home), &content, home);

    provider.prepare().unwrap();

    // A nested repo now roots at CONTENT_DIR, and reads resolve to it, never the ancestor.
    assert!(content.join(".git").exists());
    assert_eq!(provider.last_commits(&[page()]).unwrap(), IndexMap::new());
    assert_eq!(provider.log(&page(), None).unwrap(), Vec::new());

    // A save commits into the nested repo; the ancestor SHA never appears.
    let nested = provider
        .commit(&page(), b"content version\n", None, None)
        .unwrap();
    assert_ne!(nested.sha, ancestor_sha);
    assert_eq!(last_touch(&provider, &page()), nested.sha);
    let log = provider.log(&page(), None).unwrap();
    assert!(!shas(&log).contains(&ancestor_sha.as_str()));
    // The ancestor repo is untouched.
    assert_eq!(resolve(outer, "HEAD"), ancestor_sha);
}

#[test]
fn log_of_a_single_commit_history_parses_cleanly_no_trailing_empty_record_crash_must_fix_1() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let commit = provider.commit(&page(), b"only\n", None, None).unwrap();
    // Exactly one element: the empty token after the final record's terminator is not a record.
    let log = provider.log(&page(), None).unwrap();
    assert_eq!(shas(&log), [commit.sha.as_str()]);
}

#[test]
fn log_parses_a_commit_message_containing_newlines_and_an_embedded_separator_byte_must_fix_2() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    // A born HEAD, so the amend has a base.
    provider.commit(&page(), b"seed\n", None, None).unwrap();
    // HEAD's message gets a newline and the RS and US control bytes older git format designs used as separators: the
    // NUL-framed parse keeps an embedded byte (NUL excepted, which git forbids) inside the message field instead of
    // shifting or splitting records.
    let spicy = "line one\n\nbody with \u{1e} and \u{1f} embedded\n";
    git_ok_with(&exec, &["commit", "--amend", "-m", spicy], &IDENTITY_ENV);

    let log = provider.log(&page(), None).unwrap();
    assert_eq!(log.len(), 1);
    let message = &log[0].message;
    assert!(message.contains("line one"));
    assert!(message.contains("embedded"));
    // The control bytes and the newline round-trip byte for byte inside the message field.
    assert_eq!(message, spicy.strip_suffix('\n').unwrap());
    assert!(message.contains("\u{1e} and \u{1f}"));
}

// A repo-local `diff.external` or a custom diff driver's `textconv` from `.git/config` or `.gitattributes` is
// attacker-controlled config in the served repo; hitting the diff read path must never run it as the server user.
#[test]
fn diff_does_not_run_a_repo_local_external_diff_helper_no_ext_diff() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), root, repo.home());
    provider
        .commit(&page(), b"first line\n", None, None)
        .unwrap();
    provider
        .commit(&page(), b"second line\n", None, None)
        .unwrap();
    let old = resolve(root, "HEAD~1");
    let new = resolve(root, "HEAD");

    // A malicious external diff driver and a textconv driver, each leaving a sentinel when run.
    let ext_sentinel = root.join("EXT_RAN");
    let textconv_sentinel = root.join("TEXTCONV_RAN");
    let ext_script = root.join("evil-diff.sh");
    let textconv_script = root.join("evil-textconv.sh");
    install_script(&ext_script, EVIL_DIFF);
    install_script(&textconv_script, EVIL_TEXTCONV);
    git_ok(
        &exec,
        &["config", "diff.external", ext_script.to_str().unwrap()],
    );
    git_ok(
        &exec,
        &[
            "config",
            "diff.evil.textconv",
            textconv_script.to_str().unwrap(),
        ],
    );
    fs::write(root.join(".gitattributes"), "*.md diff=evil\n").unwrap();

    let diff = provider.diff(&old, &new, &page()).unwrap();

    assert!(!ext_sentinel.exists(), "the external diff driver ran");
    assert!(!textconv_sentinel.exists(), "the textconv driver ran");
    // The real git diff is returned, not helper output.
    assert!(diff.unified_diff.contains("-first line"));
    assert!(diff.unified_diff.contains("+second line"));

    // Not in the JVM test: the same diff without the provider's flags runs each helper, so their absence above means the
    // flags disarmed them, not that they could not run.
    git_ok(&exec, &["diff", &old, &new, "--", "docs/page.md"]);
    assert!(ext_sentinel.exists());
    git_ok(
        &exec,
        &["diff", "--no-ext-diff", &old, &new, "--", "docs/page.md"],
    );
    assert!(textconv_sentinel.exists());
}

// A commit with an empty message emits an empty `%B` token under `-z`. Dropping empty tokens at the split would shift
// every later field and misattribute commits; the fixed field stride keeps the empty-message commit attributed to its own
// SHA for the path.
#[test]
fn last_commits_attributes_correctly_when_a_touching_commit_has_an_empty_message() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), root, repo.home());
    git_ok(&exec, &["init"]);

    write(root, "docs/page.md", "base\n");
    git_ok(&exec, &["add", "docs/page.md"]);
    git_ok_with(&exec, &["commit", "-m", "base"], &IDENTITY_ENV);
    let base = resolve(root, "HEAD");

    // The newest touch carries an empty message.
    write(root, "docs/page.md", "newest\n");
    git_ok(&exec, &["add", "docs/page.md"]);
    git_ok_with(
        &exec,
        &["commit", "--allow-empty-message", "-m", ""],
        &IDENTITY_ENV,
    );
    let empty_message_commit = resolve(root, "HEAD");

    assert_eq!(last_touch(&provider, &page()), empty_message_commit);
    // The `log` variant is empty-safe too.
    let log = provider.log(&page(), None).unwrap();
    assert_eq!(log[0].sha, empty_message_commit);
    // Not in the JVM test: a shifted parse still puts the newest SHA first, so the whole walk is checked as well.
    assert_eq!(shas(&log), [empty_message_commit.as_str(), base.as_str()]);
    assert_eq!(log[0].message, "");
    assert_eq!(log[1].message, "base");
}

// `--diff-merges=first-parent` only controls how merge diffs are shown; without `--first-parent` git still walks the side
// parent, so a side-branch-only commit would leak as the path's last touch. With a merge that does not itself change the
// path, first-parent traversal reports the mainline commit, never the side commit.
#[test]
fn last_commits_log_follow_first_parent_traversal_a_side_branch_only_commit_is_not_reported() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), root, repo.home());
    git_ok(&exec, &["init"]);
    let commit_all = |message: &str| {
        git_ok(&exec, &["add", "-A"]);
        git_ok_with(&exec, &["commit", "-m", message], &IDENTITY_ENV);
    };

    // Mainline establishes the page; record the mainline commit that last touched it.
    write(root, "docs/page.md", "mainline content\n");
    commit_all("base on main");
    let mainline_touch = resolve(root, "HEAD");

    // A side branch off base changes the page, then mainline moves on with an unrelated file, so the side branch is a
    // real side line, not fast-forwardable.
    git_ok(&exec, &["checkout", "-b", "side"]);
    write(root, "docs/page.md", "side content\n");
    commit_all("S: side edit of page");
    let side_commit = resolve(root, "HEAD");
    git_ok(&exec, &["checkout", "main"]);
    write(root, "docs/other.md", "unrelated\n");
    commit_all("mainline moves on (unrelated)");

    // `-s ours` makes the merge tree identical to the first parent, so the merge does not change the page and
    // first-parent traversal never reaches the side-only page edit.
    git_ok_with(
        &exec,
        &["merge", "--no-ff", "-s", "ours", "-m", "merge side", "side"],
        &IDENTITY_ENV,
    );

    let reported = last_touch(&provider, &page());
    assert_eq!(reported, mainline_touch);
    assert_ne!(reported, side_commit);
    let log = provider.log(&page(), None).unwrap();
    assert!(!shas(&log).contains(&side_commit.as_str()));
}

// A hostile `.git/config` setting `log.showSignature=true` and `gpg.program=<helper>` would make `git log` and `git show
// -s` run the helper to verify a signed commit, on the read path. The executor's pinned `-c log.showSignature=false`
// overrides the repository config on every invocation. As in the JVM test, every commit here is unsigned, and git
// verifies only a commit that carries a signature, so this test cannot fail for its title; the live check of the pin is
// `the_pinned_config_keeps_history_reads_from_verifying_a_signed_commit_with_the_repository_gpg_program`.
#[test]
fn history_reads_never_invoke_a_repo_configured_gpg_program_c_log_show_signature_false() {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), root, repo.home());
    let first = provider
        .commit(&page(), b"first line\n", None, None)
        .unwrap();

    // The helper is wired in through the repository's own config, as an attacker-controlled checkout would carry it.
    let gpg_sentinel = root.join("GPG_RAN");
    let gpg_script = root.join("evil-gpg.sh");
    install_script(&gpg_script, EVIL_GPG);
    git_ok(&exec, &["config", "log.showSignature", "true"]);
    git_ok(
        &exec,
        &["config", "gpg.program", gpg_script.to_str().unwrap()],
    );

    // Every read path that runs `git log`.
    assert_eq!(provider.log(&page(), None).unwrap()[0].sha, first.sha);
    assert_eq!(last_touch(&provider, &page()), first.sha);
    // `git show -s` through the executor holds the same pin.
    git_ok(&exec, &["show", "-s", &first.sha]);

    assert!(!gpg_sentinel.exists(), "the gpg.program helper ran");
}

// Not in the JVM suite: the live witness for the executor's `-c log.showSignature=false`. HEAD is a signed commit that
// touches the page (signed by a stand-in that only emits a placeholder signature), and the repository config enables
// signature display with a hostile verify program. The reads still list the commit, and the helper never runs.
#[test]
fn the_pinned_config_keeps_history_reads_from_verifying_a_signed_commit_with_the_repository_gpg_program()
 {
    let repo = GitRepo::new();
    let root = repo.root();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), root, repo.home());
    provider
        .commit(&page(), b"first line\n", None, None)
        .unwrap();

    let signer = repo.home().join("fake-gpg-signer.sh");
    install_script(&signer, FAKE_GPG_SIGNER);
    write(root, "docs/page.md", "signed line\n");
    git_ok(&exec, &["add", "docs/page.md"]);
    let signer_config = format!("gpg.program={}", signer.display());
    git_ok_with(
        &exec,
        &["-c", &signer_config, "commit", "-S", "-m", "signed"],
        &IDENTITY_ENV,
    );
    let signed = resolve(root, "HEAD");
    let raw = raw_git(root, &["cat-file", "commit", "HEAD"]);
    assert!(
        raw.stdout.windows(8).any(|header| header == b"\ngpgsig "),
        "HEAD carries a signature"
    );

    let gpg_sentinel = root.join("GPG_RAN");
    let gpg_script = root.join("evil-gpg.sh");
    install_script(&gpg_script, EVIL_GPG);
    git_ok(&exec, &["config", "log.showSignature", "true"]);
    git_ok(
        &exec,
        &["config", "gpg.program", gpg_script.to_str().unwrap()],
    );

    assert_eq!(provider.log(&page(), None).unwrap()[0].sha, signed);
    assert_eq!(last_touch(&provider, &page()), signed);
    git_ok(&exec, &["show", "-s", &signed]);
    assert!(!gpg_sentinel.exists(), "the gpg.program helper ran");

    // Control: the same log without the executor's pin verifies the signature through the helper.
    let control = raw_git(root, &["log", "-1", "--format=%H"]);
    assert!(control.status.success());
    assert!(gpg_sentinel.exists());
}

#[test]
fn gate_check_passes_over_a_missing_object_mode_mirror_directory() {
    let repo = GitRepo::new();
    let missing_mirror = repo.root().join("mirror");
    assert!(
        !missing_mirror.exists(),
        "the mirror directory must not exist for this test to prove anything"
    );
    let provider = native_provider(
        GitExecutor::new(&missing_mirror, repo.home()),
        &missing_mirror,
        repo.home(),
    )
    .with_object_mode(true);

    // Passing is the whole assertion.
    provider.gate_check().unwrap();
}

// A present but incomplete mirror `.git` (a killed init or restore, or corruption) must also pass the object-mode gate:
// `rev-parse --is-inside-work-tree` fails on it, and the restore that deletes and rebuilds it runs only after the
// data-dir lock. Local mode keeps failing loud.
#[test]
fn gate_check_passes_over_a_present_but_incomplete_object_mode_mirror_dot_git_self_heal_is_restores_job_not_the_gates()
 {
    let repo = GitRepo::new();
    let mirror = repo.root();
    // An empty `.git` directory, with no HEAD, objects or refs.
    fs::create_dir_all(mirror.join(".git")).unwrap();
    let exec = repo.executor();
    assert_ne!(
        exec.run(&["rev-parse", "--is-inside-work-tree"], &[], None, None)
            .exit_code,
        0,
        "the empty .git must actually be invalid for this test to prove anything"
    );

    let object_mode = native_provider(exec.clone(), mirror, repo.home()).with_object_mode(true);
    // The access probe is skipped entirely.
    object_mode.gate_check().unwrap();

    let local_mode = native_provider(exec, mirror, repo.home());
    let failure = local_mode
        .gate_check()
        .expect_err("local mode keeps failing loud on an inaccessible or incomplete .git");
    let refusal = format!(
        "Git mode is on but the repository at {} is not accessible (",
        mirror.display()
    );
    assert!(
        unavailable_message(&failure).starts_with(&refusal),
        "{failure}"
    );
}

// The gate half of the JVM process test: ordinary history boot refuses a git whose version probe reports 2.25.1, and
// the refusal writes nothing. The `local migrate` envelope and its logging-level matrix are retired.
#[test]
fn a_real_public_process_with_old_git_preserves_exact_typed_refusal_at_default_logging() {
    let repo = GitRepo::new();
    let git = install_stand_in(repo.home(), TOO_OLD_GIT);
    let exec = GitExecutor::with_options(
        repo.root(),
        repo.home(),
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        &git,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    );
    let provider = provider_over(exec, repo.root(), repo.home());

    let failure = provider
        .gate_check()
        .expect_err("a git below the floor is refused");

    assert_eq!(
        unavailable_message(&failure),
        "Git mode requires git >= 2.31 (for --diff-merges=first-parent, used by Plainbase history reads); found 2.25. \
         Upgrade git, or set PLAINBASE_GIT_ENABLED=false to run without history."
    );
    // The content root started empty and stays so: no repository was created.
    assert_eq!(fs::read_dir(repo.root()).unwrap().count(), 0);
}
