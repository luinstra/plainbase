//! The batched `last_commits` read and the `log` and `diff` reads of the git history provider over a real `git`, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt`. Head commits are read back
//! through the raw-git oracle.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Arc;

use git_oracle::GitOracle;
use git_repo::{GitRepo, install_script};
use indexmap::IndexMap;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{Commit, HistoryError};
use plainbase_domain::kt;
use plainbase_git::{GitError, GitExecutor};
use provider::{ProviderOver, provider_over};

const COUNTING_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_last_commits/counting-git.sh"
));
const FATAL_SUBCOMMAND_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_reads/fatal-subcommand.sh"
));

// The hermetic executor nulls global and system config, so raw porcelain `git commit` and `merge` have no user identity;
// this supplies one (the provider sets its own for commit-tree; these commits are test setup).
const IDENTITY_ENV: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "T"),
    ("GIT_AUTHOR_EMAIL", "t@localhost"),
    ("GIT_AUTHOR_DATE", "@100 +0000"),
    ("GIT_COMMITTER_NAME", "T"),
    ("GIT_COMMITTER_EMAIL", "t@localhost"),
    ("GIT_COMMITTER_DATE", "@100 +0000"),
];

fn tree_path(raw: &str) -> TreePath {
    TreePath::require(raw).unwrap()
}

fn page() -> TreePath {
    tree_path("docs/page.md")
}

/// Runs a setup step through the executor and requires it to succeed.
fn git_ok(exec: &GitExecutor, args: &[&str], env: &[(&str, &str)]) {
    let result = exec.run(args, env, None, None);
    assert!(result.ok(), "git {args:?} failed: {}", result.stderr);
}

/// The commit `rev` names, read through the oracle.
fn sha_at(root: &Path, rev: &str) -> String {
    GitOracle::open(root)
        .resolve(rev)
        .unwrap_or_else(|| panic!("{rev} names a commit"))
}

/// The SHA `last_commits` attributed to `path`, or `None` when the map omits the path.
fn sha_for<'a>(map: &'a IndexMap<TreePath, Commit>, path: &TreePath) -> Option<&'a str> {
    map.get(path).map(|commit| commit.sha.as_str())
}

/// Writes a git stand-in into `dir`: `values` become shell variables ahead of `body`. The executor clears the child's
/// environment, so the test process's PATH is exported first; otherwise the stand-in's own `git` would come from the
/// shell's default search path (on macOS the system git), not the git the executor and the oracle run. Values are
/// single-quoted, so no byte of them is expanded; an embedded quote closes, escapes and reopens the quoting.
fn install_git(dir: &Path, body: &str, values: &[(&str, &str)]) -> PathBuf {
    let quote = |value: &str| format!("'{}'", value.replace('\'', r"'\''"));
    let mut script = "#!/bin/sh\n".to_owned();
    if let Ok(path) = std::env::var("PATH") {
        script += &format!("export PATH={}\n", quote(&path));
    }
    for (name, value) in values {
        script += &format!("{name}={}\n", quote(value));
    }
    script += body;
    let file = dir.join("provider-last-commits-git.sh");
    install_script(&file, &script);
    file
}

/// An executor over the repository, homed in its git-home like the harness executor, that runs `git` as its binary.
fn stand_in_executor(repo: &GitRepo, git: &Path) -> GitExecutor {
    GitExecutor::with_options(
        repo.root(),
        repo.home(),
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        git,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    )
}

/// The `log` invocations the counting stand-in recorded in `tally`.
fn log_walks(tally: &Path) -> usize {
    fs::read_to_string(tally)
        .unwrap()
        .split_terminator('\n')
        .filter(|line| *line == "log")
        .count()
}

fn utf8(path: &Path) -> &str {
    path.to_str().expect("temp paths are UTF-8")
}

#[test]
fn last_commits_batches_the_newest_touch_per_path_and_returns_the_right_shas_jgit_oracle() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let a = tree_path("docs/a.md");
    let b = tree_path("docs/b.md");
    provider.commit(&a, b"a1\n", None, None).unwrap();
    let b_commit = provider.commit(&b, b"b1\n", None, None).unwrap();
    // a's newest touch
    let a_commit = provider.commit(&a, b"a2\n", None, None).unwrap();

    let map = provider.last_commits(&[a.clone(), b.clone()]).unwrap();
    assert_eq!(sha_for(&map, &a), Some(a_commit.sha.as_str()));
    assert_eq!(sha_for(&map, &b), Some(b_commit.sha.as_str()));
}

#[test]
fn last_commits_omits_a_path_that_has_no_commit_caller_treats_absent_as_null() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let a = tree_path("docs/a.md");
    let missing = tree_path("docs/missing.md");
    provider.commit(&a, b"a1\n", None, None).unwrap();
    let map = provider.last_commits(&[a.clone(), missing]).unwrap();
    assert_eq!(map.keys().collect::<HashSet<_>>(), HashSet::from([&a]));
}

#[test]
fn last_commits_maps_all_paths_touched_by_one_commit_to_that_commit_dont_stop_at_the_first() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let a = tree_path("docs/a.md");
    let b = tree_path("docs/b.md");
    // One commit staging two paths via the live index (the provider commits one path at a time).
    git_ok(&exec, &["init"], &[]);
    fs::create_dir_all(repo.root().join("docs")).unwrap();
    fs::write(repo.root().join("docs/a.md"), "a\n").unwrap();
    fs::write(repo.root().join("docs/b.md"), "b\n").unwrap();
    git_ok(&exec, &["add", "docs/a.md", "docs/b.md"], &[]);
    git_ok(&exec, &["commit", "-m", "both"], &IDENTITY_ENV);
    let head = sha_at(repo.root(), "HEAD");

    let map = provider.last_commits(&[a.clone(), b.clone()]).unwrap();
    assert_eq!(sha_for(&map, &a), Some(head.as_str()));
    assert_eq!(sha_for(&map, &b), Some(head.as_str()));
}

#[test]
fn last_commits_attributes_a_file_last_changed_by_a_merge_via_first_parent_must_fix_3() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let file = page();
    let on_disk = repo.root().join("docs/page.md");
    git_ok(&exec, &["init"], &[]);
    fs::create_dir_all(on_disk.parent().unwrap()).unwrap();

    // Build the scenario over a real working tree (raw porcelain) so the merge is genuine: a base commit on main, a side
    // branch that resolves the file, then a no-fast-forward merge back into main. The file's last change on main
    // reaches it via the MERGE along first-parent history.
    let commit_working_tree = |message: &str| {
        git_ok(&exec, &["add", "docs/page.md"], &[]);
        git_ok(&exec, &["commit", "-m", message], &IDENTITY_ENV);
    };
    fs::write(&on_disk, "base\n").unwrap();
    commit_working_tree("base");
    git_ok(&exec, &["checkout", "-b", "side"], &[]);
    fs::write(&on_disk, "from side\n").unwrap();
    commit_working_tree("side edit");
    git_ok(&exec, &["checkout", "main"], &[]);
    git_ok(
        &exec,
        &["merge", "--no-ff", "-m", "merge side", "side"],
        &IDENTITY_ENV,
    );
    let merge = sha_at(repo.root(), "HEAD");

    // First-parent attribution: the merge is the last commit touching the file along main.
    let map = provider.last_commits(slice::from_ref(&file)).unwrap();
    assert_eq!(sha_for(&map, &file), Some(merge.as_str()));
    let log = provider.log(&file, None).unwrap();
    assert_eq!(
        log.first().map(|commit| commit.sha.as_str()),
        Some(merge.as_str())
    );
}

#[test]
fn last_commits_issues_one_git_log_process_for_a_normal_batch_of_paths_not_one_per_path() {
    // A counting stand-in git: every `log` invocation appends a line to a tally file. The criterion is independence from
    // per-PAGE spawning, not a hard "exactly one": normal trees (here three short paths) fit a single argv batch under
    // the 128 KiB pathspec budget, so `last_commits` shells out exactly once; only a huge tree splits into O(N/batch)
    // walks (covered by the large-tree test below).
    let repo = GitRepo::new();
    let tally = repo.home().join("git-tally.log");
    let git = install_git(repo.home(), COUNTING_GIT, &[("tally", utf8(&tally))]);
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());
    let a = tree_path("docs/a.md");
    let b = tree_path("docs/b.md");
    let c = tree_path("docs/c.md");
    provider.commit(&a, b"a\n", None, None).unwrap();
    provider.commit(&b, b"b\n", None, None).unwrap();
    provider.commit(&c, b"c\n", None, None).unwrap();
    // Reset the tally after setup.
    fs::write(&tally, "").unwrap();

    provider.last_commits(&[a, b, c]).unwrap();

    assert_eq!(log_walks(&tally), 1);
}

// The index rebuild passes the WHOLE corpus to `last_commits`, so a single `git log -- <every path>` would blow ARG_MAX
// on a large content tree (`Argument list too long`) and kill Git-mode startup or rescan. `last_commits` must instead
// BATCH the pathspecs under a byte budget. With many long synthetic paths whose total bytes clearly exceed one batch,
// every path is still attributed correctly AND the process count is O(N/batch): a small handful of `git log` walks, not
// one per page (which would be hundreds). The counting stand-in tallies the `log` invocations.
#[test]
fn last_commits_batches_a_large_path_set_under_the_argv_budget_correct_attributions_o_n_batch_walks()
 {
    let repo = GitRepo::new();
    let tally = repo.home().join("git-batch-tally.log");
    fs::write(&tally, "").unwrap();
    let git = install_git(repo.home(), COUNTING_GIT, &[("tally", utf8(&tally))]);
    let exec = stand_in_executor(&repo, &git);
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());
    git_ok(&exec, &["init"], &[]);

    // About 400 files, each path about 430 bytes (a deep, long-named directory), so about 170 KiB of pathspecs:
    // comfortably past the 128 KiB per-batch budget, so batching MUST engage (at least 2 walks), yet fast (one big
    // commit).
    let long_segment = "a".repeat(200);
    let paths: Vec<TreePath> = (0..400)
        .map(|n| tree_path(&format!("docs/{long_segment}/{long_segment}/page-{n}.md")))
        .collect();
    for path in &paths {
        let on_disk = repo.root().join(path.value());
        fs::create_dir_all(on_disk.parent().unwrap()).unwrap();
        fs::write(on_disk, format!("seed {path}\n")).unwrap();
    }
    git_ok(&exec, &["add", "-A"], &[]);
    git_ok(&exec, &["commit", "-m", "seed all"], &IDENTITY_ENV);
    let seed_all = sha_at(repo.root(), "HEAD");

    // Re-touch a handful individually so "newest touch per path" is non-trivial across batches.
    let retouched = [&paths[0], &paths[199], paths.last().unwrap()];
    let newest: Vec<String> = retouched
        .iter()
        .map(|path| {
            fs::write(repo.root().join(path.value()), format!("newest {path}\n")).unwrap();
            git_ok(&exec, &["add", &path.value()], &[]);
            git_ok(
                &exec,
                &["commit", "-m", &format!("touch {path}")],
                &IDENTITY_ENV,
            );
            sha_at(repo.root(), "HEAD")
        })
        .collect();
    // Reset the tally after setup.
    fs::write(&tally, "").unwrap();

    let map = provider.last_commits(&paths).unwrap();

    // Every path attributed; the re-touched ones to their newest commit, the rest to the seed commit.
    assert_eq!(
        map.keys().collect::<HashSet<_>>(),
        paths.iter().collect::<HashSet<_>>()
    );
    for (path, sha) in retouched.iter().zip(&newest) {
        assert_eq!(sha_for(&map, path), Some(sha.as_str()));
    }
    for path in paths.iter().filter(|path| !retouched.contains(path)) {
        assert_eq!(sha_for(&map, path), Some(seed_all.as_str()));
    }

    // O(N/batch), NOT O(N): a handful of walks (here 2, 170 KiB / 128 KiB), never about 400. Batching engaged (more than
    // one) yet far below per-page (400).
    let walks = log_walks(&tally);
    assert!((2..=8).contains(&walks), "{walks} log walks");
}

// git's `log -z --name-only` framing prefixes ONLY the FIRST filename of a commit's name list with the separator `\n`
// between the format and the name list; later filenames are raw. A page whose repo-relative path legitimately STARTS
// WITH `\n` (control-character filenames are valid page paths) and is NOT the first file of a multi-file commit must keep
// its leading `\n`: stripping that prefix from every token would strip it, fail to match the requested repo path, and
// drop the citation. Here a single commit touches two files; the SECOND's repo path starts with a literal `\n`. Both
// must be attributed to that commit (the newline-leading one matches, so its commit is present).
#[test]
fn last_commits_attributes_a_leading_newline_filename_in_the_second_name_list_slot_p3() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    git_ok(&exec, &["init"], &[]);
    // The FIRST file must sort BEFORE the leading-newline (0x0A) file so the `\n`-leading one lands in a non-first
    // name-list slot: a leading TAB (0x09) sorts before 0x0A.
    let tab_name = "\ttab.md";
    let nl_name = "\nleadingnl.md";
    let tab_path = tree_path(tab_name);
    let nl_path = tree_path(nl_name);
    fs::write(repo.root().join(tab_name), "tab\n").unwrap();
    fs::write(repo.root().join(nl_name), "nl\n").unwrap();
    git_ok(&exec, &["add", "-A"], &[]);
    git_ok(
        &exec,
        &["commit", "-m", "two files, second leads with newline"],
        &IDENTITY_ENV,
    );
    let head = sha_at(repo.root(), "HEAD");

    let map = provider
        .last_commits(&[tab_path.clone(), nl_path.clone()])
        .unwrap();
    assert_eq!(sha_for(&map, &tab_path), Some(head.as_str()));
    // The leading-`\n` path matches; its commit is present.
    assert_eq!(sha_for(&map, &nl_path), Some(head.as_str()));
}

// A page filename containing pathspec metacharacters (`[`, `*`, `?`, a leading `:`) is interpreted by `git log` and
// `diff` as a GLOB or magic pathspec after `--`, NOT a literal name, so `weird[1].md` would match the sibling
// `weird1.md` (wrong commits or diff) or nothing (a dropped citation). `GIT_LITERAL_PATHSPECS=1` forces literal
// matching. The bracket file must resolve to ITS OWN commits only, never the sibling's.
#[test]
fn read_paths_are_literal_not_globs_a_filename_with_brackets_never_matches_a_sibling_git_literal_pathspecs()
 {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    // As a glob, `weird[1].md` would expand `[1]` to the character class `1` and falsely match `weird1.md`.
    let bracket = tree_path("docs/weird[1].md");
    let sibling = tree_path("docs/weird1.md");
    let sibling_commit = provider
        .commit(&sibling, b"sibling content\n", None, None)
        .unwrap();
    let bracket_v1 = provider
        .commit(&bracket, b"bracket one\n", None, None)
        .unwrap();
    let bracket_v2 = provider
        .commit(&bracket, b"bracket two\n", None, None)
        .unwrap();

    // last_commits: the bracket path resolves to its OWN newest commit, never the sibling's.
    let map = provider.last_commits(slice::from_ref(&bracket)).unwrap();
    assert_eq!(sha_for(&map, &bracket), Some(bracket_v2.sha.as_str()));
    // log: exactly the bracket file's two commits, newest first; the sibling's commit never leaks in.
    let log = provider.log(&bracket, None).unwrap();
    let shas: Vec<&str> = log.iter().map(|commit| commit.sha.as_str()).collect();
    assert_eq!(shas, [bracket_v2.sha.as_str(), bracket_v1.sha.as_str()]);
    assert!(log.iter().all(|commit| commit.sha != sibling_commit.sha));
    // diff: the bracket file's own change between its two commits, not the sibling's content.
    let diff = provider
        .diff(&bracket_v1.sha, &bracket_v2.sha, &bracket)
        .unwrap();
    assert!(diff.unified_diff.contains("-bracket one"));
    assert!(diff.unified_diff.contains("+bracket two"));
    assert!(!diff.unified_diff.contains("sibling content"));
}

#[test]
fn last_commits_log_diff_use_the_raw_repo_path_not_the_nfc_tree_path_value_r6b() {
    let repo = GitRepo::new();
    // NFD on disk, NFC TreePath: the provider must read on the raw on-disk repo path.
    // café, decomposed
    let nfd = "cafe\u{301}.md";
    let nfc = tree_path("caf\u{e9}.md");
    let provider = ProviderOver {
        repo_path: Some(Arc::new(move |_| Ok(nfd.to_owned()))),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());
    provider.commit(&nfc, b"decomposed\n", None, None).unwrap();

    let map = provider.last_commits(slice::from_ref(&nfc)).unwrap();
    assert_eq!(map.keys().collect::<HashSet<_>>(), HashSet::from([&nfc]));
    assert_eq!(provider.log(&nfc, None).unwrap().len(), 1);
}

#[test]
fn diff_between_two_shas_yields_the_unified_diff_for_the_path() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    provider
        .commit(&page(), b"first line\n", None, None)
        .unwrap();
    provider
        .commit(&page(), b"second line\n", None, None)
        .unwrap();
    let old = sha_at(repo.root(), "HEAD~1");
    let new = sha_at(repo.root(), "HEAD");

    let diff = provider.diff(&old, &new, &page()).unwrap();
    assert_eq!(diff.from, old);
    assert_eq!(diff.to, new);
    assert!(diff.unified_diff.contains("-first line"));
    assert!(diff.unified_diff.contains("+second line"));
}

#[test]
fn diff_of_an_unknown_sha_surfaces_an_unknown_revision_exception_route_404_never_a_silent_empty() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    provider.commit(&page(), b"content\n", None, None).unwrap();
    // The route maps the narrow unknown-revision failure to 404; it IS a command failure, so the commit path's catch of
    // command failures stays correct. A bad ref ("bad object" or "unknown revision") classifies here.
    let failure = provider
        .diff("deadbeef", "HEAD", &page())
        .expect_err("an unknown sha surfaces");
    let HistoryError::Command(command) = &failure else {
        panic!(
            "a failed diff reaches the port as a command failure, got {}",
            kt::error_chain(&failure)
        );
    };
    let Some(GitError::UnknownRevision {
        step, exit_code, ..
    }) = command.source().and_then(|source| source.downcast_ref())
    else {
        panic!(
            "an unknown sha is the unknown-revision failure, got {}",
            kt::error_chain(&failure)
        );
    };
    assert_eq!(step, "diff deadbeef..HEAD");
    assert_eq!(*exit_code, 128);
}

// An OPERATIONAL diff failure (timeout, corrupt or inaccessible repo, unsupported flag) is NOT a bad ref: it must
// propagate as a plain command failure (route 500), never collapse to the 404 unknown-revision failure that would hide
// it as "no diff". A stand-in `git` whose `diff` exits 128 with an operational fatal (NOT a bad-object or
// unknown-revision signature) proves the classification splits.
#[test]
fn diff_surfaces_an_operational_failure_as_a_plain_git_command_exception_not_unknown_revision_exception_p2()
 {
    let repo = GitRepo::new();
    let git = install_git(
        repo.home(),
        FATAL_SUBCOMMAND_GIT,
        &[
            ("subcommand", "diff"),
            ("stderr", "fatal: unable to read tree object"),
        ],
    );
    let provider = provider_over(stand_in_executor(&repo, &git), repo.root(), repo.home());

    let failure = provider
        .diff("HEAD~1", "HEAD", &page())
        .expect_err("an operational diff failure surfaces");
    let HistoryError::Command(command) = &failure else {
        panic!(
            "a failed diff reaches the port as a command failure, got {}",
            kt::error_chain(&failure)
        );
    };
    // Operational, so the 500 command failure, not the 404 ref error.
    assert_eq!(
        command.source().and_then(|source| source.downcast_ref()),
        Some(&GitError::Command {
            step: "diff HEAD~1..HEAD".to_owned(),
            exit_code: 128,
            stderr: "fatal: unable to read tree object\n".to_owned(),
        })
    );
}
