//! Validates the Git oracle and the repository harness against repositories built with raw `git`.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use git_oracle::{GitOracle, OracleCommit, OracleIdent};
use git_repo::{DataDirHarness, FIXED_EPOCH_SECONDS, GitRepo, fixed_clock, test_identity};
use plainbase_domain::history::CommitIdentity;
use time::{Date, Month, OffsetDateTime};

/// Two blobs and six commits: a root commit, a child with a delete, a mode-only change and paths on both sides of
/// the BMP, a side branch, a merge, a lightweight tag and a branch whose commits share a second older than their
/// parent.
const HISTORY: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_oracle/history.fi"
));

const RAW_BIN: &[u8] = b"line one\r\nnul\x00byte\rlone cr \xff\xfe no newline";
const FULLWIDTH: &str = "\u{FF5E}.md";
const SMILE: &str = "\u{1F642}.md";

/// Raw Git for building fixtures, outside the oracle and the executor.
fn raw_git(root: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8(output.stderr).unwrap()
    );
    output.stdout
}

fn raw_line(root: &Path, args: &[&str]) -> String {
    let stdout = String::from_utf8(raw_git(root, args, b"")).unwrap();
    stdout.strip_suffix('\n').unwrap().to_owned()
}

/// Imports the history fixture into a fresh repository and returns fast-import's own mark-to-id table.
fn import_history(object_format: &str) -> (tempfile::TempDir, HashMap<u32, String>) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    raw_git(
        root,
        &[
            "init",
            "--quiet",
            "--object-format",
            object_format,
            "--initial-branch",
            "main",
            ".",
        ],
        b"",
    );
    let marks_file = root.join(".git/fixture-marks");
    let export = format!("--export-marks={}", marks_file.to_str().unwrap());
    raw_git(root, &["fast-import", "--quiet", &export], HISTORY);
    let marks: HashMap<u32, String> = fs::read_to_string(&marks_file)
        .unwrap()
        .split_terminator('\n')
        .map(|line| {
            let (mark, id) = line.split_once(' ').unwrap();
            (
                mark.strip_prefix(':').unwrap().parse().unwrap(),
                id.to_owned(),
            )
        })
        .collect();
    assert_eq!(marks.len(), 8);
    (temp, marks)
}

fn ids(commits: &[OracleCommit]) -> Vec<&str> {
    commits.iter().map(|commit| commit.id.as_str()).collect()
}

fn at<const N: usize>(marks: &HashMap<u32, String>, wanted: [u32; N]) -> [&str; N] {
    wanted.map(|mark| marks[&mark].as_str())
}

fn ident(name: &str, email: &str, when: i64, offset: &str) -> OracleIdent {
    OracleIdent {
        name: name.as_bytes().to_vec(),
        email: email.as_bytes().to_vec(),
        when,
        offset: offset.to_owned(),
    }
}

#[test]
fn head_commits_read_ids_parents_trees_identities_times_and_messages() {
    let (temp, marks) = import_history("sha1");
    let oracle = GitOracle::open(temp.path());

    let commits = oracle.head_commits();
    assert_eq!(ids(&commits), at(&marks, [13, 12, 11, 10]));
    let [merge, side, second, first] = commits.as_slice() else {
        panic!("expected four commits, got {}", commits.len());
    };
    assert_eq!(merge.parents, at(&marks, [11, 12]));
    assert_eq!(side.parents, at(&marks, [10]));
    assert_eq!(second.parents, at(&marks, [10]));
    assert!(first.parents.is_empty());
    for commit in &commits {
        let tree = raw_line(
            temp.path(),
            &["rev-parse", &format!("{}^{{tree}}", commit.id)],
        );
        assert_eq!(commit.tree, tree);
    }

    assert_eq!(
        first.author,
        ident("Alice Author", "alice@example.com", 1_780_272_000, "+0000")
    );
    assert_eq!(
        first.committer,
        ident("Bob Committer", "bob@example.com", 1_780_272_060, "+0200")
    );
    assert_eq!(first.message, b"first commit\n\nbody line\n");
    let plainbase = ident("Plainbase", "plainbase@localhost", 1_780_272_100, "-0700");
    assert_eq!(
        (&second.author, &second.committer),
        (&plainbase, &plainbase)
    );
    assert_eq!(second.message, b"second");
    assert_eq!(
        side.author,
        ident("Carol Side", "carol@example.com", 1_780_272_200, "+0530")
    );
    assert_eq!(side.message, b"side\n");
    assert_eq!(merge.committer.when, 1_780_272_300);
    assert_eq!(merge.message, b"merge side\n");
}

#[test]
fn head_commits_follow_the_chain_when_timestamps_tie_or_go_backwards() {
    let (temp, marks) = import_history("sha1");
    raw_git(
        temp.path(),
        &["symbolic-ref", "HEAD", "refs/heads/skew"],
        b"",
    );
    let oracle = GitOracle::open(temp.path());

    let commits = oracle.head_commits();
    assert_eq!(ids(&commits), at(&marks, [21, 20, 10]));
    assert_eq!(commits[0].committer.when, commits[1].committer.when);
    assert!(commits[1].committer.when < commits[2].committer.when);
}

#[test]
fn an_unborn_head_has_no_commits_and_resolves_to_nothing() {
    let repo = GitRepo::new();
    raw_git(
        repo.root(),
        &["init", "--quiet", "--initial-branch", "main", "."],
        b"",
    );
    let oracle = GitOracle::open(repo.root());

    assert!(oracle.head_commits().is_empty());
    assert_eq!(oracle.resolve("HEAD"), None);
    assert_eq!(oracle.head_ref().as_deref(), Some("refs/heads/main"));
    assert!(oracle.refs().is_empty());
}

#[test]
fn refs_list_every_branch_and_tag_and_a_detached_head_names_no_ref() {
    let (temp, marks) = import_history("sha1");
    let oracle = GitOracle::open(temp.path());

    let expected = [
        ("refs/heads/main", &marks[&13]),
        ("refs/heads/side", &marks[&12]),
        ("refs/heads/skew", &marks[&21]),
        ("refs/tags/v1", &marks[&10]),
    ]
    .map(|(name, id)| (name.to_owned(), id.clone()));
    assert_eq!(oracle.refs(), expected);
    assert_eq!(oracle.head_ref().as_deref(), Some("refs/heads/main"));
    assert_eq!(oracle.resolve("HEAD").as_ref(), Some(&marks[&13]));
    assert_eq!(oracle.resolve("v1").as_ref(), Some(&marks[&10]));
    assert_eq!(oracle.resolve("refs/heads/missing"), None);
    assert_eq!(oracle.commit("side").id, marks[&12]);

    raw_git(
        temp.path(),
        &["update-ref", "--no-deref", "HEAD", &marks[&11]],
        b"",
    );
    assert_eq!(oracle.head_ref(), None);
    assert_eq!(oracle.resolve("HEAD").as_ref(), Some(&marks[&11]));
    assert_eq!(ids(&oracle.head_commits()), at(&marks, [11, 10]));
    assert_eq!(oracle.refs(), expected);
}

#[test]
fn tree_paths_list_every_blob_in_git_tree_order() {
    let (temp, marks) = import_history("sha1");
    let oracle = GitOracle::open(temp.path());

    let cases = [
        (10, vec!["docs/page.md", "keep.md", "raw.bin"]),
        (11, vec!["docs/page.md", "keep.md", FULLWIDTH, SMILE]),
        (12, vec!["docs/page.md", "keep.md", "raw.bin", "side.md"]),
        (
            13,
            vec!["docs/page.md", "keep.md", "side.md", FULLWIDTH, SMILE],
        ),
        (21, vec!["docs/page.md", "keep.md", "raw.bin", "skew.md"]),
    ];
    assert_eq!(cases.len(), 5);
    for (mark, expected) in cases {
        assert_eq!(
            oracle.tree_paths(&oracle.commit(&marks[&mark])),
            expected,
            "commit :{mark}"
        );
    }
}

#[test]
fn changed_paths_compare_against_the_only_parent_and_sort_by_utf16() {
    let (temp, marks) = import_history("sha1");
    let oracle = GitOracle::open(temp.path());

    // The child changes keep.md's mode only, which is not a change; a merge compares against an empty tree.
    let keep = [10, 11].map(|mark| raw_line(temp.path(), &["ls-tree", &marks[&mark], "keep.md"]));
    let [(old_mode, old_id), (new_mode, new_id)] = keep.each_ref().map(|line| {
        let (meta, path) = line.split_once('\t').unwrap();
        assert_eq!(path, "keep.md");
        let fields: Vec<&str> = meta.split(' ').collect();
        assert_eq!(fields[1], "blob");
        (fields[0], fields[2])
    });
    assert_eq!((old_mode, new_mode), ("100644", "100755"));
    assert_eq!(old_id, new_id);
    let cases = [
        (10, vec!["docs/page.md", "keep.md", "raw.bin"]),
        (11, vec!["docs/page.md", "raw.bin", SMILE, FULLWIDTH]),
        (12, vec!["side.md"]),
        (
            13,
            vec!["docs/page.md", "keep.md", "side.md", SMILE, FULLWIDTH],
        ),
        (20, vec!["skew.md"]),
        (21, vec!["skew.md"]),
    ];
    assert_eq!(cases.len(), 6);
    for (mark, expected) in cases {
        assert_eq!(
            oracle.changed_paths(&oracle.commit(&marks[&mark])),
            expected,
            "commit :{mark}"
        );
    }
}

#[test]
fn blob_bytes_read_the_exact_committed_bytes() {
    let (temp, marks) = import_history("sha1");
    let oracle = GitOracle::open(temp.path());
    let first = oracle.commit(&marks[&10]);
    let second = oracle.commit(&marks[&11]);

    let cases: [(&OracleCommit, &str, Option<&[u8]>); 7] = [
        (&first, "raw.bin", Some(RAW_BIN)),
        (&first, "docs/page.md", Some(b"v1\n")),
        (&second, "docs/page.md", Some(b"v2\n")),
        (&second, SMILE, Some(b"smile\n")),
        (&second, "raw.bin", None),
        (&first, "docs", None),
        (&first, "missing.md", None),
    ];
    for (commit, path, expected) in cases {
        assert_eq!(
            oracle.blob_bytes(commit, path).as_deref(),
            expected,
            "{path}"
        );
    }
}

#[test]
fn blob_bytes_skip_a_gitlink_that_tree_paths_lists() {
    let repo = GitRepo::new();
    let root = repo.root();
    let identity = [
        "-c",
        "user.name=Plainbase",
        "-c",
        "user.email=plainbase@localhost",
    ];
    raw_git(
        root,
        &["init", "--quiet", "--initial-branch", "main", "."],
        b"",
    );
    let blob =
        String::from_utf8(raw_git(root, &["hash-object", "-w", "--stdin"], b"page\n")).unwrap();
    let page = format!("100644,{},page.md", blob.strip_suffix('\n').unwrap());
    raw_git(root, &["update-index", "--add", "--cacheinfo", &page], b"");
    let first_tree = raw_line(root, &["write-tree"]);
    let first = raw_line(
        root,
        &[&identity[..], &["commit-tree", &first_tree, "-m", "page"]].concat(),
    );
    // A gitlink names a commit of another repository, so the object need not exist here.
    let sub = format!("160000,{first},sub");
    raw_git(root, &["update-index", "--add", "--cacheinfo", &sub], b"");
    let tree = raw_line(root, &["write-tree"]);
    let linked = raw_line(
        root,
        &[
            &identity[..],
            &["commit-tree", &tree, "-p", &first, "-m", "gitlink"],
        ]
        .concat(),
    );

    let oracle = GitOracle::open(root);
    let commit = oracle.commit(&linked);
    assert_eq!(oracle.tree_paths(&commit), ["page.md", "sub"]);
    let cases: [(&str, Option<&[u8]>); 2] = [("page.md", Some(b"page\n")), ("sub", None)];
    for (path, expected) in cases {
        assert_eq!(
            oracle.blob_bytes(&commit, path).as_deref(),
            expected,
            "{path}"
        );
    }
}

#[test]
fn commit_peels_an_annotated_tag_to_its_commit() {
    let (temp, marks) = import_history("sha1");
    let root = temp.path();
    raw_git(
        root,
        &[
            "-c",
            "user.name=Plainbase",
            "-c",
            "user.email=plainbase@localhost",
            "tag",
            "--annotate",
            "--message",
            "annotated",
            "annotated",
            &marks[&11],
        ],
        b"",
    );
    let tag = raw_line(root, &["rev-parse", "refs/tags/annotated"]);
    assert_eq!(raw_line(root, &["cat-file", "-t", &tag]), "tag");

    let oracle = GitOracle::open(root);
    assert_eq!(oracle.resolve("annotated").as_ref(), Some(&tag));
    let commit = oracle.commit("annotated");
    assert_eq!(commit.id, marks[&11]);
    assert_eq!(oracle.commit(&tag).id, marks[&11]);
    assert_eq!(commit.message, b"second");
}

#[test]
fn blob_bytes_come_from_the_commit_in_a_dirty_worktree() {
    let (temp, marks) = import_history("sha1");
    let root = temp.path();
    raw_git(root, &["reset", "--quiet", "--hard"], b"");
    fs::write(root.join("docs/page.md"), "staged\n").unwrap();
    raw_git(root, &["add", "docs/page.md"], b"");
    fs::write(root.join("docs/page.md"), "worktree\n").unwrap();
    fs::remove_file(root.join("keep.md")).unwrap();
    fs::write(root.join("new.md"), "untracked\n").unwrap();
    let status = raw_git(root, &["status", "--porcelain=v1", "-z"], b"");
    assert_eq!(status, b"MM docs/page.md\0 D keep.md\0?? new.md\0");

    let oracle = GitOracle::open(root);
    let head = oracle.commit("HEAD");
    assert_eq!(head.id, marks[&13]);
    let cases: [(&str, Option<&[u8]>); 3] = [
        ("docs/page.md", Some(b"v2\n")),
        ("keep.md", Some(b"keep\n")),
        ("new.md", None),
    ];
    for (path, expected) in cases {
        assert_eq!(
            oracle.blob_bytes(&head, path).as_deref(),
            expected,
            "{path}"
        );
    }
}

#[test]
fn replace_refs_do_not_change_what_the_oracle_reads() {
    let (temp, marks) = import_history("sha1");
    let root = temp.path();
    let v2 = raw_line(root, &["rev-parse", "main:docs/page.md"]);
    let v1 = raw_line(root, &["rev-parse", "v1:docs/page.md"]);
    raw_git(root, &["replace", &v2, &v1], b"");
    assert_eq!(
        raw_git(root, &["cat-file", "blob", "main:docs/page.md"], b""),
        b"v1\n"
    );

    let oracle = GitOracle::open(root);
    let head = oracle.commit(&marks[&13]);
    assert_eq!(
        oracle.blob_bytes(&head, "docs/page.md").as_deref(),
        Some(&b"v2\n"[..])
    );
}

#[test]
fn a_sha256_repository_reads_64_hex_ids() {
    let (temp, marks) = import_history("sha256");
    let oracle = GitOracle::open(temp.path());

    let commits = oracle.head_commits();
    assert_eq!(ids(&commits), at(&marks, [13, 12, 11, 10]));
    for commit in &commits {
        assert_eq!(commit.id.len(), 64);
        assert_eq!(commit.tree.len(), 64);
    }
    let first = &commits[3];
    assert_eq!(
        oracle.blob_bytes(first, "raw.bin").as_deref(),
        Some(RAW_BIN)
    );
    assert_eq!(
        oracle.changed_paths(&commits[2]),
        ["docs/page.md", "raw.bin", SMILE, FULLWIDTH]
    );
}

#[test]
#[should_panic(expected = "git rev-parse HEAD failed")]
fn a_root_without_git_never_reads_an_ancestor_repository() {
    let (temp, _) = import_history("sha1");
    let inner = temp.path().join("docs");
    fs::create_dir_all(&inner).unwrap();

    let _ = GitOracle::open(&inner).resolve("HEAD");
}

#[test]
fn git_repo_gives_an_empty_tree_and_a_separate_home_both_removed_on_drop() {
    let repo = GitRepo::new();
    let (root, home) = (repo.root().to_path_buf(), repo.home().to_path_buf());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    assert!(home.is_dir());
    assert!(!home.starts_with(&root) && !root.starts_with(&home));

    let init = repo.executor().run(&["init", "--quiet"], &[], None, None);
    assert!(init.ok(), "{}", init.stderr);
    assert!(root.join(".git").is_dir());
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);

    drop(repo);
    assert!(!root.exists() && !home.exists());
}

#[test]
fn data_dir_harness_names_the_trio_under_one_temp_directory() {
    let harness = DataDirHarness::new();
    let data_dir = harness.git_home_dir.parent().unwrap().to_path_buf();
    assert!(data_dir.is_dir());
    let trio = [
        &harness.git_home_dir,
        &harness.tmp_dir,
        &harness.sentinel_path,
    ];
    assert_eq!(
        trio.map(|path| (path.parent() == Some(data_dir.as_path()), path.exists())),
        [(true, false); 3]
    );
    assert_eq!(
        trio.map(|path| path.file_name().unwrap().to_str().unwrap()),
        ["git-home", "tmp", "restore-pending"]
    );

    drop(harness);
    assert!(!data_dir.exists());
}

#[test]
fn fixed_clock_and_test_identity_carry_the_harness_defaults() {
    let now = fixed_clock(FIXED_EPOCH_SECONDS).now();
    assert_eq!(
        now,
        OffsetDateTime::from_unix_timestamp(1_780_272_000).unwrap()
    );
    assert_eq!(
        now.date(),
        Date::from_calendar_date(2026, Month::June, 1).unwrap()
    );
    assert!(now.offset().is_utc());
    assert_eq!(fixed_clock(FIXED_EPOCH_SECONDS).now(), now);

    assert_eq!(
        test_identity(),
        CommitIdentity {
            name: "Plainbase".to_owned(),
            email: "plainbase@localhost".to_owned(),
        }
    );
}
