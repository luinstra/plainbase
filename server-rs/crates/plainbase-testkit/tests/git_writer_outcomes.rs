//! Ports of the discussion writer's commit outcome tests over a real git repository, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionWriterGitTest.kt`: an uncertain commit, a read-back
//! that fails after the ref landed, a failed or misread HEAD read during a purge, a landed first commit on an unborn HEAD
//! whose re-read finds nothing, and external commits that move the branch after the ref update. Git stand-ins in front
//! of the real `git` inject each failure; stored refs are read back through the raw-git oracle.

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;
#[path = "support/git_writer.rs"]
pub mod git_writer;
#[path = "support/log_capture.rs"]
pub mod log_capture;
#[path = "../../plainbase-git/tests/support/provider.rs"]
pub mod provider;

use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{
    Anchor, Comment, CommentId, DiscussionId, DiscussionRead, EntryName, PageRef,
};
use plainbase_domain::history::{CommitOutcome, HistoryProvider};
use plainbase_domain::page::PageId;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{
    CitationFactory, DiscussionCommand, DiscussionWriter, DiscussionWriterPorts, PurgeComment,
    Start,
};
use plainbase_fs::LocalDiscussionStore;
use plainbase_git::GitExecutor;
use tracing::Level;

use git_oracle::GitOracle;
use git_repo::GitRepo;
use git_writer::{
    CommitChangesOverride, GitWriterHarness, GitWriterIds, GitWriterIndex, ROOT, author,
    comment_id, discussion_id, discussion_path, expect_done, expect_refused,
    install_writer_git_shim, raw_git, write, writer_clock,
};
use log_capture::LogCapture;
use provider::provider_over;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

// The git crate's discussion commit suites hold these four stand-ins with the same bytes as the JVM suite's inline scripts.
const SHOW_FAILS_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../plainbase-git/tests/fixtures/discussion_commit_outcomes/show-fails.sh"
));

const FAILED_COMBINED_HEAD_READ_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../plainbase-git/tests/fixtures/discussion_commit_unborn/failed-combined-head-read.sh"
));

const EXTERNAL_DESCENDANT_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../plainbase-git/tests/fixtures/discussion_commit/external-descendant.sh"
));

const EXTERNAL_BEFORE_HYDRATION_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../plainbase-git/tests/fixtures/discussion_commit_outcomes/external-before-hydration.sh"
));

const BORN_HEAD_MISREAD_AS_ABSENT_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_writer_outcomes/born-head-misread-as-absent.sh"
));

const LANDED_UNBORN_EMPTY_REREAD_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_writer_outcomes/landed-unborn-empty-reread.sh"
));

fn start(page: PageRef, anchor: Anchor, body: &str) -> DiscussionCommand {
    DiscussionCommand::Start(Start {
        root: ROOT,
        actor: author(),
        page,
        anchor,
        body: body.to_owned(),
    })
}

fn purge(id: &DiscussionId, comment_id: &CommentId) -> DiscussionCommand {
    DiscussionCommand::PurgeComment(PurgeComment {
        root: ROOT,
        actor: author(),
        id: id.clone(),
        comment_id: comment_id.clone(),
    })
}

fn comment_entry(id: &CommentId) -> EntryName {
    EntryName::Comment(Comment { id: id.clone() })
}

/// A real provider over the harness repository whose git is a stand-in running `behavior`.
fn shim_provider(env: &GitWriterHarness, behavior: &str) -> Arc<dyn HistoryProvider> {
    let shim = install_writer_git_shim(env.home(), env.root(), behavior);
    Arc::new(provider_over(
        env.shim_executor(&shim),
        env.root(),
        env.home(),
    ))
}

fn head(root: &Path) -> String {
    GitOracle::open(root)
        .resolve("HEAD")
        .expect("HEAD resolves")
}

fn is_ancestor(root: &Path, ancestor: &str, descendant: &str) -> bool {
    raw_git(root, &["merge-base", "--is-ancestor", ancestor, descendant])
        .status
        .success()
}

/// The purge tombstones in a discussion directory, in listing order.
fn tombstones(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(".pbpurge.") {
            found.push(entry.path());
        }
    }
    Ok(found)
}

fn discussion_dir(env: &GitWriterHarness, id: &DiscussionId) -> PathBuf {
    env.root()
        .join(format!(".plainbase/discussions/{}", id.value()))
}

#[test]
fn unknown_commit_outcome_keeps_the_discussion_files() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let uncertain: Arc<dyn HistoryProvider> = Arc::new(CommitChangesOverride::new(
        env.provider.clone(),
        Box::new(|_, _, _, _, _| {
            Ok(CommitOutcome::Unknown {
                cause: Box::new(io::Error::other("reconciliation unavailable")),
            })
        }),
    ));

    let refusal = expect_refused(write(
        &env.writer(Some(uncertain)),
        start(env.page_ref(0), env.page_anchor(0), "start\n"),
    ));

    assert_eq!(refusal.status, 503);
    assert_eq!(refusal.code, "discussion_commit_uncertain");
    let id = discussion_id(1);
    assert!(
        env.root()
            .join(format!(
                ".plainbase/discussions/{}/discussion.md",
                id.value()
            ))
            .exists()
    );
    assert_eq!(env.index.publish_count(), 1);
    env.close()
}

#[test]
fn writer_keeps_files_when_post_update_ref_hydration_fails() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let failing = shim_provider(&env, SHOW_FAILS_GIT);
    // The provider's own logger, as the JVM test attaches to its class logger.
    let capture = LogCapture::new(Level::WARN, Some("git_cli_history_provider"));

    let outcome = tracing::subscriber::with_default(capture.clone(), || {
        write(
            &env.writer(Some(failing)),
            start(env.page_ref(0), env.page_anchor(0), "start\n"),
        )
    });

    let done = expect_done("start", outcome);
    assert_eq!(done.commit, Some(head(env.root())));
    assert!(
        env.root()
            .join(discussion_path(&done.id, &EntryName::Marker))
            .exists()
    );
    assert!(
        env.root()
            .join(discussion_path(&done.id, &comment_entry(&comment_id(101))))
            .exists()
    );
    assert_eq!(env.index.publish_count(), 1);
    assert!(
        capture
            .events()
            .iter()
            .any(|event| event.message.contains("landed but could not be read back"))
    );
    env.close()
}

#[test]
fn a_failed_born_head_read_refuses_purge_and_restores_its_tombstone() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let started = expect_done(
        "start",
        write(
            &env.writer(None),
            start(env.page_ref(0), env.page_anchor(0), "start\n"),
        ),
    );
    let started_comment = started
        .comment_id
        .expect("a start writes its first comment");
    let comment_path = env.root().join(discussion_path(
        &started.id,
        &comment_entry(&started_comment),
    ));
    let original_head = head(env.root());
    let update_ref_tally = env.root().join("unexpected-update-ref");
    // The stand-in keeps both of its marker files in the work tree, as the JVM test's does.
    let behavior = format!(
        "failedHead=\"$repo/failed-combined-head-read\"\nupdateRefTally=\"$repo/unexpected-update-ref\"\n{FAILED_COMBINED_HEAD_READ_GIT}"
    );
    let failing = shim_provider(&env, &behavior);

    let refusal = expect_refused(write(
        &env.writer(Some(failing)),
        purge(&started.id, &started_comment),
    ));

    assert_eq!(refusal.status, 503);
    assert_eq!(refusal.code, "discussion_commit_failed");
    assert!(comment_path.exists());
    assert_eq!(
        tombstones(&discussion_dir(&env, &started.id))?,
        Vec::<PathBuf>::new()
    );
    assert_eq!(head(env.root()), original_head);
    assert!(!update_ref_tally.exists());
    env.close()
}

#[test]
fn a_born_head_misread_as_absent_keeps_the_purge_tombstone() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let started = expect_done(
        "start",
        write(
            &env.writer(None),
            start(env.page_ref(0), env.page_anchor(0), "start\n"),
        ),
    );
    let started_comment = started
        .comment_id
        .expect("a start writes its first comment");
    let comment_path = env.root().join(discussion_path(
        &started.id,
        &comment_entry(&started_comment),
    ));
    let comment_bytes = fs::read(&comment_path)?;
    let original_head = head(env.root());
    let update_ref_tally = env.root().join("unexpected-update-ref");
    let misreading = shim_provider(&env, BORN_HEAD_MISREAD_AS_ABSENT_GIT);

    let refusal = expect_refused(write(
        &env.writer(Some(misreading)),
        purge(&started.id, &started_comment),
    ));

    assert_eq!(refusal.status, 503);
    assert_eq!(refusal.code, "discussion_commit_uncertain");
    assert!(update_ref_tally.exists());
    assert_eq!(head(env.root()), original_head);
    assert!(!comment_path.exists());
    let tombstones = tombstones(&discussion_dir(&env, &started.id))?;
    let tombstone = tombstones.first().expect("the purge tombstone is kept");
    assert_eq!(fs::read(tombstone)?, comment_bytes);
    env.close()
}

#[test]
fn a_landed_unborn_first_commit_with_an_exit_one_empty_reread_keeps_new_files() -> TestResult {
    let repo = GitRepo::new();
    let store = Arc::new(LocalDiscussionStore::new(IndexMap::from([(
        ROOT,
        repo.root().to_owned(),
    )]))?);
    let index = Arc::new(GitWriterIndex::default());
    let page_bytes = b"# Unborn page\n".to_vec();
    let page = PageRef {
        page_id: PageId::require("01900000-0000-7000-8000-000000000099")?,
        path: TreePath::require("pages/unborn.md")?,
    };
    let update_ref_landed = repo.root().join("update-ref-landed");
    let shim = install_writer_git_shim(repo.home(), repo.root(), LANDED_UNBORN_EMPTY_REREAD_GIT);
    let provider: Arc<dyn HistoryProvider> = Arc::new(provider_over(
        GitExecutor::with_options(
            repo.root(),
            repo.home(),
            GitExecutor::DEFAULT_TIMEOUT_SECONDS,
            &shim,
            GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
            GitExecutor::DEFAULT_MAX_STDERR_BYTES,
        ),
        repo.root(),
        repo.home(),
    ));
    let source_bytes = page_bytes.clone();
    let writer = DiscussionWriter::new(DiscussionWriterPorts {
        monitor: Arc::default(),
        store,
        pages: Arc::new(move |_: &RootName, _: &PageRef| {
            Ok(ContentRead::Bytes(source_bytes.clone()))
        }),
        histories: Arc::new(move |_| provider.clone()),
        index: index.clone(),
        ids: Arc::new(GitWriterIds::default()),
        clock: writer_clock(),
    });
    let anchor = Anchor::Page {
        content_hash: CitationFactory.content_hash(&page_bytes),
        commit: None,
    };

    let outcome = write(&writer, start(page, anchor, "start\n"));

    assert!(update_ref_landed.exists());
    assert!(GitOracle::open(repo.root()).resolve("HEAD").is_some());
    let refusal = expect_refused(outcome);
    assert_eq!(refusal.status, 503);
    assert_eq!(refusal.code, "discussion_commit_uncertain");
    assert!(update_ref_landed.exists());
    let id = discussion_id(1);
    assert!(
        repo.root()
            .join(discussion_path(&id, &EntryName::Marker))
            .exists()
    );
    assert!(
        repo.root()
            .join(discussion_path(&id, &comment_entry(&comment_id(101))))
            .exists()
    );
    let published = index.published(&id);
    assert!(
        matches!(published, Some(DiscussionRead::Ok { .. })),
        "{published:?}"
    );
    Ok(())
}

#[test]
fn writer_accepts_an_external_descendant_after_update_ref_without_undoing_files() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    assert!(
        env.exec
            .run(&["config", "user.useConfigOnly", "true"], &[], None, None)
            .ok()
    );
    let racing = shim_provider(&env, EXTERNAL_DESCENDANT_GIT);

    let done = expect_done(
        "start",
        write(
            &env.writer(Some(racing)),
            start(env.page_ref(0), env.page_anchor(0), "start\n"),
        ),
    );

    let head = head(env.root());
    let committed = done.commit.expect("a landed start returns its commit");
    assert_ne!(head, committed);
    assert!(is_ancestor(env.root(), &committed, &head));
    assert!(
        env.root()
            .join(discussion_path(&done.id, &EntryName::Marker))
            .exists()
    );
    assert!(
        env.root()
            .join(discussion_path(&done.id, &comment_entry(&comment_id(101))))
            .exists()
    );
    assert_eq!(env.index.publish_count(), 1);
    env.close()
}

#[test]
fn an_external_commit_before_hydration_still_publishes_the_discussion() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let injected = env.root().join("external-before-hydration");
    let racing = shim_provider(&env, EXTERNAL_BEFORE_HYDRATION_GIT);

    let done = expect_done(
        "start",
        write(
            &env.writer(Some(racing)),
            start(env.page_ref(0), env.page_anchor(0), "start\n"),
        ),
    );

    assert!(injected.exists());
    let head = head(env.root());
    let committed = done.commit.expect("a landed start returns its commit");
    assert_ne!(head, committed);
    assert!(is_ancestor(env.root(), &committed, &head));
    assert!(
        env.root()
            .join(discussion_path(&done.id, &EntryName::Marker))
            .exists()
    );
    assert_eq!(env.index.publish_count(), 1);
    env.close()
}
