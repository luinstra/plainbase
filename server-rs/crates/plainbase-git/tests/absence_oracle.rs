//! The git absence oracle over real `git` subprocesses, from the native suite
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/GitAbsenceOracleNativeTest.kt`, and the batched
//! `last_commits` read's unborn and operational-failure outcomes from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt`.
//!
//! Every fail-closed mode gets a case (a shallow clone, an unresolvable ref, a hostile repo-local diff driver, a
//! replace-ref graft) plus the range reads a boot makes. The name-status stream parser's malformed cases are unit tests
//! beside `parse_name_status_records`; this file is real-git behaviour only. Expected heads are read through the raw-git
//! oracle, never through the executor under test.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use git_oracle::GitOracle;
use git_repo::{GitRepo, install_script};
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::HistoryError;
use plainbase_git::{GitCliHistoryProvider, GitError, GitExecutor};
use provider::provider_over;

/// A throwaway repository rooted at `work_tree`, with the provider under test over it. Setup steps run through the same
/// hermetic executor the provider uses.
struct Repo {
    work_tree: PathBuf,
    exec: GitExecutor,
    provider: GitCliHistoryProvider,
    dirs: GitRepo,
}

impl Repo {
    /// Over the empty, uninitialized tree of a fresh harness repository.
    fn new() -> Self {
        let dirs = GitRepo::new();
        Self::over(dirs.root().to_path_buf(), dirs)
    }

    /// Over `work_tree`, homed in `dirs`' git-home; `dirs` keeps both temp directories alive.
    fn over(work_tree: PathBuf, dirs: GitRepo) -> Self {
        let exec = GitExecutor::new(&work_tree, dirs.home());
        let provider = provider_over(exec.clone(), &work_tree, dirs.home());
        Self {
            work_tree,
            exec,
            provider,
            dirs,
        }
    }

    /// Runs a setup step and requires it to succeed.
    fn run(&self, args: &[&str]) {
        let result = self.exec.run(args, &[], None, None);
        assert!(
            result.ok(),
            "git {} failed: {}",
            args.join(" "),
            result.stderr
        );
    }

    fn write(&self, path: &str, content: &str) {
        let target = self.work_tree.join(path);
        fs::create_dir_all(target.parent().unwrap_or(&self.work_tree)).unwrap();
        fs::write(target, content).unwrap();
    }

    /// Stages everything and commits with a pinned identity (the executor nulls git's global config), returning the new
    /// HEAD.
    fn commit_all(&self, message: &str) -> String {
        self.run(&["add", "-A"]);
        self.run(&[
            "-c",
            "user.name=Plainbase Test",
            "-c",
            "user.email=test@plainbase.local",
            "commit",
            "-m",
            message,
        ]);
        self.oracle()
            .resolve("HEAD")
            .expect("a commit leaves HEAD born")
    }

    fn oracle(&self) -> GitOracle {
        GitOracle::open(&self.work_tree)
    }
}

fn tree_path(raw: &str) -> TreePath {
    TreePath::require(raw).unwrap()
}

fn paths(raws: &[&str]) -> Option<IndexSet<TreePath>> {
    Some(raws.iter().map(|raw| tree_path(raw)).collect())
}

fn utf8(path: &Path) -> &str {
    path.to_str().expect("temp paths are UTF-8")
}

/// An executor over `work_tree`, homed in `home`, that runs `binary` as git.
fn executor_running(work_tree: &Path, home: &Path, binary: impl Into<OsString>) -> GitExecutor {
    GitExecutor::with_options(
        work_tree,
        home,
        GitExecutor::DEFAULT_TIMEOUT_SECONDS,
        binary,
        GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
        GitExecutor::DEFAULT_MAX_STDERR_BYTES,
    )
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
    let file = dir.join("absence-oracle-git.sh");
    install_script(&file, &script);
    file
}

#[test]
fn current_head_a_commit_yields_a_full_sha_no_repo_no_commits_a_shallow_clone_and_a_failed_probe_are_null()
 {
    // A plain directory that is not a git repo: the shallow probe fails, and a failed probe is never a licence.
    assert_eq!(Repo::new().provider.current_head(), None);

    // A repo with no commits: the probe says "false" but HEAD is unborn.
    let fresh = Repo::new();
    fresh.run(&["init"]);
    assert_eq!(fresh.provider.current_head(), None);

    // A real repo with a commit: a full object id.
    let real = Repo::new();
    real.run(&["init"]);
    real.write("a.md", "a\n");
    let sha = real.commit_all("c1");
    assert_eq!(real.provider.current_head(), Some(sha));

    // A shallow clone is disabled outright: a truncated history could miss the deleting commit.
    let src = Repo::new();
    src.run(&["init"]);
    src.write("a.md", "a\n");
    src.commit_all("c1");
    src.write("b.md", "b\n");
    let src_head = src.commit_all("c2");
    let dest = GitRepo::new();
    let shallow_tree = dest.root().join("shallow-dest"); // the clone creates it
    src.run(&[
        "clone",
        "--depth",
        "1",
        &format!("file://{}", utf8(&src.work_tree)),
        utf8(&shallow_tree),
    ]);
    let shallow = Repo::over(shallow_tree, dest);
    // The clone's HEAD is born, so only the shallow gate can answer `None` below.
    assert_eq!(shallow.oracle().resolve("HEAD"), Some(src_head));
    assert_eq!(shallow.provider.current_head(), None);

    // A failed shallow probe: a bogus binary makes every invocation fail, and an inconclusive probe is `None`.
    let bogus = GitRepo::new();
    let run_id = uuid::Uuid::new_v4().to_string();
    let bogus_exec = executor_running(
        bogus.root(),
        bogus.home(),
        format!("definitely-not-git-{}", &run_id[..8]),
    );
    assert_eq!(
        provider_over(bogus_exec, bogus.root(), bogus.home()).current_head(),
        None
    );
}

#[test]
fn is_ancestor_linear_history_is_true_reversed_unrelated_and_unknown_sha_are_false() {
    let repo = Repo::new();
    repo.run(&["init"]);
    repo.write("a.md", "a\n");
    let c1 = repo.commit_all("c1");
    repo.write("b.md", "b\n");
    let c2 = repo.commit_all("c2");
    assert!(repo.provider.is_ancestor(&c1, &c2));
    assert!(!repo.provider.is_ancestor(&c2, &c1)); // not an ancestor (exit 1)
    assert!(!repo.provider.is_ancestor(&"0".repeat(40), &c2)); // unknown sha (exit 128)

    repo.run(&["checkout", "--orphan", "other"]);
    repo.write("c.md", "c\n");
    let orphan = repo.commit_all("orphan");
    assert!(!repo.provider.is_ancestor(&orphan, &c2)); // unrelated lineage (a force-push or a fresh clone)
}

#[test]
fn deleted_in_fails_closed_to_null_on_a_ref_that_does_not_resolve() {
    let repo = Repo::new();
    repo.run(&["init"]);
    repo.write("a.md", "a\n");
    let head = repo.commit_all("c1");
    // An unknown from-ref makes the diff exit non-zero.
    assert_eq!(repo.provider.deleted_in(&"0".repeat(40), &head), None);
}

#[test]
fn deleted_in_maps_an_nfd_named_deletion_to_its_nfc_tree_path_the_form_the_walk_would_have_produced()
 {
    let nfd = "cafe\u{301}.md";
    let nfc = "caf\u{e9}.md";
    let repo = Repo::new();
    repo.run(&["init"]);
    repo.write(nfd, "x\n");
    let base = repo.commit_all("c1");
    // Git stored the decomposed name (the executor pins `core.precomposeUnicode=false`), so the range below carries
    // an NFD path to map.
    let oracle = repo.oracle();
    assert_eq!(oracle.tree_paths(&oracle.commit(&base)), vec![nfd]);
    repo.run(&["rm", nfd]);
    let after = repo.commit_all("rm");
    assert_eq!(repo.provider.deleted_in(&base, &after), paths(&[nfc]));
}

#[test]
fn a_hostile_repo_local_diff_external_cannot_execute_during_deleted_in() {
    let repo = Repo::new();
    repo.run(&["init"]);
    repo.write("a.md", "a\n");
    let base = repo.commit_all("c1");
    repo.run(&["rm", "a.md"]);
    let after = repo.commit_all("rm");

    // Outside the work tree, in the git-home the harness removes.
    let sentinel = repo.dirs.home().join("pwned");
    repo.run(&[
        "config",
        "diff.external",
        &format!("sh -c 'touch {}'", utf8(&sentinel)),
    ]);
    fs::write(repo.work_tree.join(".gitattributes"), "*.md diff=hostile\n").unwrap();

    // A name-status read runs no diff driver even without `--no-ext-diff --no-textconv`, so this pins the outcome; the
    // flags guard the read should it ever produce a patch.
    let deleted = repo.provider.deleted_in(&base, &after);
    assert!(
        !sentinel.exists(),
        "the hostile diff.external ran despite --no-ext-diff"
    );
    assert_eq!(deleted, paths(&["a.md"])); // and the deletion list is still correct

    // The driver was armed: a patch read of the same range without those flags runs it.
    repo.run(&["diff", &base, &after]);
    assert!(sentinel.exists(), "the hostile diff.external never ran");
}

#[test]
fn a_replace_ref_graft_cannot_steer_the_oracle_the_use_replace_refs_false_seal_holds() {
    let repo = Repo::new();
    repo.run(&["init"]);
    repo.write("a.md", "a\n");
    let c1 = repo.commit_all("c1");
    repo.write("b.md", "b\n");
    repo.commit_all("c2");
    repo.write("c.md", "c\n");
    let c3 = repo.commit_all("c3");

    // Graft a lie: c1's parent is now c3 (a descendant). If replace refs were honored, c3 would read as an ancestor of
    // c1; with the seal, ancestry ignores the graft and answers by the real history.
    repo.run(&["replace", "--graft", &c1, &c3]);
    assert!(!repo.provider.is_ancestor(&c3, &c1));

    // The graft is live: the same question asked without the seal follows it.
    let unsealed = repo
        .exec
        .run(&["merge-base", "--is-ancestor", &c3, &c1], &[], None, None);
    assert!(
        unsealed.ok(),
        "an unsealed ancestry check ignored the graft: {unsealed:?}"
    );
}

#[test]
fn a_no_op_boot_gc_no_new_commit_leaves_head_unchanged_so_the_range_is_empty() {
    let repo = Repo::new();
    repo.run(&["init"]);
    repo.write("a.md", "a\n");
    let head = repo.commit_all("c1");
    assert_eq!(repo.provider.current_head(), Some(head.clone()));
    repo.run(&["gc"]);
    assert_eq!(repo.provider.current_head(), Some(head.clone()));
    // An empty range deletes nothing.
    assert_eq!(repo.provider.deleted_in(&head, &head), paths(&[]));
}

#[test]
fn end_to_end_a_real_rm_commit_range_proves_the_deletion_a_sibling_mv_commit_proves_only_the_old_path()
 {
    let repo = Repo::new();
    repo.run(&["init"]);
    repo.write("notes/rollback.md", "# Rollback\n");
    repo.write("notes/keep.md", "# Keep\n");
    let checkpoint = repo.commit_all("seed");

    // The offline delete, `git rm` and a commit: from the recorded checkpoint the range descends and proves it.
    repo.run(&["rm", "notes/rollback.md"]);
    let after_rm = repo.commit_all("rm");
    assert!(repo.provider.is_ancestor(&checkpoint, &after_rm));
    assert_eq!(
        repo.provider.deleted_in(&checkpoint, &after_rm),
        paths(&["notes/rollback.md"])
    );

    // The sibling `git mv`: the range shows only the old path deleted, which the boot pass's own witness refutes, so the
    // page id travels with the file and its permalink never splits.
    repo.run(&["mv", "notes/keep.md", "notes/moved.md"]);
    let after_mv = repo.commit_all("mv");
    assert_eq!(
        repo.provider.deleted_in(&after_rm, &after_mv),
        paths(&["notes/keep.md"])
    );
}

// `git log` on an unborn HEAD is the one benign non-zero exit: "no history yet" is empty, never an operational error.
#[test]
fn last_commits_on_an_unborn_head_empty_repo_returns_empty_not_an_error() {
    let repo = Repo::new();
    repo.run(&["init"]);
    let page = tree_path("docs/page.md");
    assert_eq!(
        repo.provider.last_commits(&[page]).unwrap(),
        IndexMap::new()
    );
}

// An operational `git log` failure must surface, never collapse to empty: an empty answer would record a false "no
// commit" for a page that has history. The stand-in's stderr is not the unborn signature.
#[test]
fn last_commits_surfaces_an_operational_git_failure_instead_of_returning_empty() {
    let repo = GitRepo::new();
    let git = install_git(
        repo.home(),
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/provider_reads/fatal-subcommand.sh"
        )),
        &[
            ("subcommand", "log"),
            ("stderr", "fatal: index file corrupt"),
        ],
    );
    let provider = provider_over(
        executor_running(repo.root(), repo.home(), git),
        repo.root(),
        repo.home(),
    );

    let failure = provider
        .last_commits(&[tree_path("docs/page.md")])
        .expect_err("an operational log failure surfaces");
    let HistoryError::Command(command) = &failure else {
        panic!("a failed log reaches the port as a command failure, got {failure:?}");
    };
    assert_eq!(
        command.source().and_then(|source| source.downcast_ref()),
        Some(&GitError::Command {
            step: "lastCommits".to_owned(),
            exit_code: 128,
            stderr: "fatal: index file corrupt\n".to_owned(),
        })
    );
}
