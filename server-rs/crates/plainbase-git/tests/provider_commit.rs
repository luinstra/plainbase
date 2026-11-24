//! The per-save commit of the git history provider over a real `git`: the tests of
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitByteFidelityTest.kt` and the commit tests of
//! `server/src/test/kotlin/com/plainbase/frameworks/git/GitCliHistoryProviderTest.kt`, read back through the raw-git
//! oracle.

#[path = "support/git_oracle.rs"]
pub mod git_oracle;
#[path = "support/git_repo.rs"]
pub mod git_repo;
#[path = "support/provider.rs"]
pub mod provider;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use git_oracle::GitOracle;
use git_repo::{FIXED_EPOCH_SECONDS, GitRepo, fixed_clock, test_identity};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::kt;
use plainbase_git::{GitCliHistoryProvider, MaintenanceHook, RepoPathError};
use provider::{ProviderOver, provider_over};

const FAILING_PRE_COMMIT_HOOK: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/provider_commit/pre-commit.sh"
));

/// Raw Git for the reads the oracle does not offer (a path-limited log, the live index), outside the executor.
fn raw_git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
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
        kt::decode_to_string(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git printed UTF-8")
}

fn temp_indexes(home: &Path) -> Vec<String> {
    fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("idx-"))
        .collect()
}

// Byte fidelity: the committed blob is EXACTLY the hook bytes, filter-free and disk-independent. `hash-object
// --no-filters -w --stdin` (no `--path`) means NO attribute lookup fires, so CRLF, a hostile clean filter, an LFS
// pattern and `working-tree-encoding` are all mooted by construction, and the bytes committed are the hook bytes even
// when disk bytes differ (poison).

fn page() -> TreePath {
    TreePath::require("page.md").unwrap()
}

fn committed_bytes(root: &Path) -> Option<Vec<u8>> {
    let repo = GitOracle::open(root);
    let head = repo
        .head_commits()
        .into_iter()
        .next()
        .expect("HEAD has a commit");
    repo.blob_bytes(&head, "page.md")
}

#[test]
fn crlf_survives_to_the_committed_blob() {
    let repo = GitRepo::new();
    // A hostile .gitattributes that would mangle EOL and encoding IF an attribute lookup fired.
    fs::write(
        repo.root().join(".gitattributes"),
        "*.md text eol=lf working-tree-encoding=UTF-16\n",
    )
    .unwrap();
    let crlf = b"line one\r\nline two\r\n";
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), crlf, None, None)
        .unwrap();
    assert_eq!(committed_bytes(repo.root()), Some(crlf.to_vec()));
}

#[test]
fn a_hostile_clean_filter_does_not_alter_the_committed_blob() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    // Configure a clean filter that would uppercase everything, plus an attribute binding it. No repository exists yet,
    // so git refuses the config, as it did in the JVM server's test. The attribute then names a filter with no driver,
    // which git passes through unchanged, so this case cannot fail even if staging honoured attributes; the next test
    // defines the filter. The ceiling keeps git from finding an enclosing repository when the temp directory sits
    // inside one, and writing to its config.
    let ceiling = repo.root().parent().unwrap().to_str().unwrap();
    let configured = exec.run(
        &["config", "filter.evil.clean", "tr a-z A-Z"],
        &[("GIT_CEILING_DIRECTORIES", ceiling)],
        None,
        None,
    );
    assert!(!configured.ok());
    fs::write(repo.root().join(".gitattributes"), "*.md filter=evil\n").unwrap();
    let bytes = b"lowercase content\n";
    provider_over(exec, repo.root(), repo.home())
        .commit(&page(), bytes, None, None)
        .unwrap();
    // Never uppercased: no attribute lookup ran.
    assert_eq!(committed_bytes(repo.root()), Some(bytes.to_vec()));
}

// Not in the Kotlin suite: the same filter, defined in the repository's own config, so a staging step that honoured
// attributes would commit uppercased bytes.
#[test]
fn a_clean_filter_defined_in_the_repository_does_not_alter_the_committed_blob() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = provider_over(exec.clone(), repo.root(), repo.home());
    provider.prepare().unwrap();
    let configured = exec.run(
        &["config", "filter.evil.clean", "tr a-z A-Z"],
        &[],
        None,
        None,
    );
    assert!(configured.ok(), "{}", configured.stderr);
    fs::write(repo.root().join(".gitattributes"), "*.md filter=evil\n").unwrap();
    let bytes = b"lowercase content\n";
    provider.commit(&page(), bytes, None, None).unwrap();
    assert_eq!(committed_bytes(repo.root()), Some(bytes.to_vec()));
}

#[test]
fn an_lfs_pattern_does_not_alter_the_committed_blob() {
    let repo = GitRepo::new();
    fs::write(
        repo.root().join(".gitattributes"),
        "*.md filter=lfs diff=lfs merge=lfs -text\n",
    )
    .unwrap();
    let bytes = b"real content not an lfs pointer\n";
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), bytes, None, None)
        .unwrap();
    assert_eq!(committed_bytes(repo.root()), Some(bytes.to_vec()));
}

#[test]
fn working_tree_encoding_utf_16_does_not_alter_the_committed_blob() {
    let repo = GitRepo::new();
    fs::write(
        repo.root().join(".gitattributes"),
        "*.md working-tree-encoding=UTF-16\n",
    )
    .unwrap();
    let utf8 = b"utf-8 bytes stay utf-8\n";
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), utf8, None, None)
        .unwrap();
    // Never re-encoded to UTF-16.
    assert_eq!(committed_bytes(repo.root()), Some(utf8.to_vec()));
}

#[test]
fn the_committed_blob_is_the_hook_bytes_when_disk_bytes_differ_poison() {
    let repo = GitRepo::new();
    // Disk holds DIFFERENT bytes than the hook passes: the commit must capture the HOOK bytes (staged from stdin),
    // proving it never re-reads disk.
    fs::write(repo.root().join("page.md"), "POISON disk content\n").unwrap();
    let hook_bytes = b"the real hook bytes\n";
    provider_over(repo.executor(), repo.root(), repo.home())
        .commit(&page(), hook_bytes, None, None)
        .unwrap();
    assert_eq!(committed_bytes(repo.root()), Some(hook_bytes.to_vec()));
}

// The provider over a real `git`: the author/committer split, N saves giving N commits including the unborn first
// commit, the failing-pre-commit-hook skip, the SHA-from-commit-tree guarantee and idempotent recovery re-commits.

fn path() -> TreePath {
    TreePath::require("docs/page.md").unwrap()
}

#[test]
fn commit_records_configured_author_and_committer_jgit_oracle() {
    let repo = GitRepo::new();
    let author = CommitIdentity {
        name: "Alice Author".to_owned(),
        email: "alice@example.com".to_owned(),
    };
    let committer = CommitIdentity {
        name: "Bob Committer".to_owned(),
        email: "bob@example.com".to_owned(),
    };
    let provider = ProviderOver {
        author,
        committer,
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());

    let commit = provider.commit(&path(), b"hello\n", None, None).unwrap();

    let commits = GitOracle::open(repo.root()).head_commits();
    assert_eq!(commits.len(), 1);
    let head = &commits[0];
    assert_eq!(head.id, commit.sha);
    assert_eq!(head.author.name, b"Alice Author");
    assert_eq!(head.author.email, b"alice@example.com");
    assert_eq!(head.committer.name, b"Bob Committer");
    assert_eq!(head.committer.email, b"bob@example.com");
}

#[test]
fn first_commit_in_a_fresh_unborn_repo_commits_exactly_one_file_no_index_file_smaller_than_expected()
 {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    provider.commit(&path(), b"first\n", None, None).unwrap();

    let oracle = GitOracle::open(repo.root());
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 1);
    let head = &commits[0];
    assert_eq!(oracle.tree_paths(head), ["docs/page.md"]);
    // A root commit: no -p.
    assert!(head.parents.is_empty());
}

#[test]
fn n_consecutive_saves_produce_n_commits() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    for n in 0..5 {
        provider
            .commit(&path(), format!("version {n}\n").as_bytes(), None, None)
            .unwrap();
    }

    let oracle = GitOracle::open(repo.root());
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 5);
    assert_eq!(oracle.tree_paths(&commits[0]), ["docs/page.md"]);
}

#[test]
fn a_re_commit_of_unchanged_bytes_is_a_no_op_idempotent_recovery() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    let bytes = b"same\n";
    let first = provider.commit(&path(), bytes, None, None).unwrap();
    // A recovery re-commit of identical bytes.
    let second = provider.commit(&path(), bytes, None, None).unwrap();

    assert_eq!(second.sha, first.sha);
    assert_eq!(GitOracle::open(repo.root()).head_commits().len(), 1);
}

#[test]
fn commit_succeeds_despite_a_failing_pre_commit_hook() {
    let repo = GitRepo::new();
    let provider = provider_over(repo.executor(), repo.root(), repo.home());
    // Initializes the repo and .git/hooks.
    provider.commit(&path(), b"seed\n", None, None).unwrap();

    // A pre-commit hook that always fails: the plumbing recipe runs no hooks, and core.hooksPath is pinned to
    // /dev/null besides, so the commit still lands.
    let hook = repo.root().join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, FAILING_PRE_COMMIT_HOOK).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    provider
        .commit(&path(), b"after hook\n", None, None)
        .unwrap();
    assert_eq!(GitOracle::open(repo.root()).head_commits().len(), 2);
}

#[test]
fn the_returned_commit_sha_is_commit_trees_own_sha_never_a_post_update_ref_rev_parse_head_f7() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    // A maintenance dispatcher that, AFTER update-ref, advances HEAD out-of-band with an unrelated commit, modelling a
    // concurrent external committer. The returned SHA must still be OUR commit, not the racing HEAD a post-update-ref
    // rev-parse would observe. A UNIQUE file per invocation guarantees a real delta to commit (the post-commit
    // live-index sync leaves index == HEAD).
    let external_seq = Arc::new(AtomicUsize::new(0));
    // The provider logs and drops a failing hook, so the hook counts its successful external commits for the test.
    let external_commits = Arc::new(AtomicUsize::new(0));
    let maintenance: MaintenanceHook = {
        let exec = exec.clone();
        let root = repo.root().to_path_buf();
        let external_commits = Arc::clone(&external_commits);
        Arc::new(move || {
            // Stage and commit an UNRELATED change directly via the live index (the "external" actor).
            let name = format!(
                "external-{}.txt",
                external_seq.fetch_add(1, Ordering::SeqCst) + 1
            );
            fs::write(root.join(&name), "out of band\n")?;
            let added = exec.run(&["add", name.as_str()], &[], None, None).ok();
            let committed = exec
                .run(
                    &["commit", "-m", "external"],
                    &[
                        ("GIT_AUTHOR_NAME", "Ext"),
                        ("GIT_AUTHOR_EMAIL", "ext@x"),
                        ("GIT_AUTHOR_DATE", "@1780000000 +0000"),
                        ("GIT_COMMITTER_NAME", "Ext"),
                        ("GIT_COMMITTER_EMAIL", "ext@x"),
                        ("GIT_COMMITTER_DATE", "@1780000000 +0000"),
                    ],
                    None,
                    None,
                )
                .ok();
            if added && committed {
                external_commits.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        })
    };
    let provider = GitCliHistoryProvider::new(
        exec,
        repo.root(),
        repo.home(),
        test_identity(),
        test_identity(),
        fixed_clock(FIXED_EPOCH_SECONDS),
    )
    .with_maintenance(maintenance);
    // Born HEAD.
    provider.commit(&path(), b"seed\n", None, None).unwrap();
    let ours = provider.commit(&path(), b"ours\n", None, None).unwrap();
    assert_eq!(external_commits.load(Ordering::SeqCst), 2);

    // HEAD is now the external commit; our returned SHA is the one we created, a parent of HEAD.
    let oracle = GitOracle::open(repo.root());
    let head_sha = oracle.resolve("HEAD").expect("HEAD resolves");
    assert_ne!(head_sha, ours.sha);
    assert!(
        oracle
            .head_commits()
            .iter()
            .any(|commit| commit.id == ours.sha)
    );
}

// The provider must stage the path the injected resolver returns (the RAW on-disk repo-relative path,
// raw-name-preserving), NOT the NFC `path.value()`. On a normalization-preserving filesystem the on-disk name is the
// NFD byte-form while the TreePath is NFC, so staging the path's value would commit a phantom path that does not match
// the real file (history diverges; path-keyed history citations miss it). The resolver here returns a DISTINCT raw
// string (not a normalization variant: git's macOS core.precomposeUnicode would silently NFC-fold a bare NFD arg,
// masking the staged value); the committed tree entry, `git log`, the live index and the message ALL use the
// resolver's string, proving the provider never falls back to the path's value.
#[test]
fn commit_stages_the_raw_on_disk_path_from_the_resolver_not_the_nfc_tree_path_value_r6b() {
    let repo = GitRepo::new();
    let root = repo.root();
    // What the write pipeline hands the provider (NFC).
    let nfc_path = TreePath::require("notes/page.md").unwrap();
    // What the resolver returns (the real on-disk path).
    let raw_repo_path = "notes/raw-on-disk-name.md";
    let bytes = b"page content\n";
    // A resolver that maps THIS TreePath to the raw path (a stand-in for the local store's resolver). Write the file
    // under the raw name so `git log -- <raw>` has a real match.
    fs::create_dir_all(root.join("notes")).unwrap();
    fs::write(root.join(raw_repo_path), bytes).unwrap();
    let resolved = nfc_path.clone();
    let provider = ProviderOver {
        repo_path: Some(Arc::new(move |path| {
            Ok(if *path == resolved {
                raw_repo_path.to_owned()
            } else {
                path.value()
            })
        })),
        ..ProviderOver::default()
    }
    .build(repo.executor(), root, repo.home());

    let committed = provider.commit(&nfc_path, bytes, None, None).unwrap();

    // The committed tree entry is the RESOLVER's raw path, never the NFC phantom.
    let oracle = GitOracle::open(root);
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 1);
    let paths = oracle.tree_paths(&commits[0]);
    assert_eq!(paths, [raw_repo_path]);
    // "notes/page.md" (the path's value) was NOT staged.
    assert!(!paths.contains(&nfc_path.value()));
    // `git log -- <raw path>` finds the commit (history is keyed on the real on-disk path).
    assert_eq!(
        kt::trim(&raw_git(root, &["log", "--format=%H", "--", raw_repo_path])),
        committed.sha
    );
    // The live index reflects the raw path too (the sync staged the same string).
    assert!(kt::lines(&raw_git(root, &["ls-files"])).any(|line| line == raw_repo_path));
    // The commit message uses the raw path (consistency).
    assert_eq!(committed.message, format!("Update {raw_repo_path}"));
}

// Not in the Kotlin suite: an unarmed resolver fails the save as a non-command failure (the write pipeline keeps the
// page dirty) before any temp index exists or anything is staged.
#[test]
fn a_failing_resolver_makes_commit_return_other_with_nothing_staged_and_the_temp_index_deleted() {
    let repo = GitRepo::new();
    let unarmed = TreePath::require("docs/unarmed.md").unwrap();
    let refused = unarmed.clone();
    let provider = ProviderOver {
        repo_path: Some(Arc::new(move |path| {
            if *path == refused {
                Err(RepoPathError::new("object history callbacks are not armed"))
            } else {
                Ok(path.value())
            }
        })),
        ..ProviderOver::default()
    }
    .build(repo.executor(), repo.root(), repo.home());
    let first = provider.commit(&path(), b"armed\n", None, None).unwrap();

    let failure = provider
        .commit(&unarmed, b"never staged\n", None, None)
        .unwrap_err();

    assert!(matches!(failure, HistoryError::Other(_)), "{failure:?}");
    assert_eq!(
        failure.to_string(),
        "object history callbacks are not armed"
    );
    let oracle = GitOracle::open(repo.root());
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].id, first.sha);
    assert_eq!(oracle.tree_paths(&commits[0]), ["docs/page.md"]);
    assert_eq!(raw_git(repo.root(), &["ls-files"]), "docs/page.md\n");
    assert_eq!(temp_indexes(repo.home()), Vec::<String>::new());
}
