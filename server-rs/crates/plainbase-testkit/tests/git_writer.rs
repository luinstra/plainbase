//! Ports of the discussion writer and write pipeline tests over a real git repository and `IndexHarness`, from
//! `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionWriterGitTest.kt`,
//! `server/src/test/kotlin/com/plainbase/frameworks/git/WritePipelineGitConcurrencyTest.kt` and
//! `server/src/test/kotlin/com/plainbase/domain/service/IndexBuilderHistoryCoherenceTest.kt`.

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

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::panic;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Barrier, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::discussion::{
    Anchor, Comment, CommentId, CommentRecord, DiscussionCodec, DiscussionId, DiscussionRead,
    DiscussionRecord, DiscussionRecordFields, DiscussionStatus, EntryName, EntryPut,
    FrontmatterExtras, PageRef, StoreWrite,
};
use plainbase_domain::history::{CommitOutcome, HistoryChange, HistoryError, HistoryProvider};
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::principal::grant_for_tests;
use plainbase_domain::repository::DirtyPageRepository;
use plainbase_domain::service::{
    AddComment, CitationFactory, DiscussionCommand, DiscussionWriteOutcome, EditComment,
    PurgeComment, Reattach, RetractComment, ServiceError, SetStatus, Start, WriteIntent,
};
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, write_page};
use regex::Regex;
use tracing::Level;

use git_oracle::GitOracle;
use git_repo::{GitRepo, test_identity};
use git_writer::{
    CommitChangesOverride, GitWriterHarness, ProviderCommitHook, ROOT, author, comment_id,
    discussion_id, discussion_path, expect_done, expect_refused, install_writer_git_shim, now,
    porcelain_status, write,
};
use log_capture::LogCapture;
use provider::provider_over;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

const REFUSED_START_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_writer/refused-start.sh"
));

const REFUSED_EDIT_GIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_writer/refused-edit.sh"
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

/// One comment and a marker on page 0, as a discussion's files hold them, built from records rather than the writer.
fn entry_puts(
    env: &GitWriterHarness,
    discussion: &DiscussionId,
    comment: &CommentId,
    body: &str,
) -> Result<Vec<EntryPut>, Box<dyn Error + Send + Sync>> {
    let comment = CommentRecord {
        id: comment.clone(),
        discussion_id: discussion.clone(),
        author: author(),
        created: now(),
        edited_at: None,
        retraction: None,
        body: body.to_owned(),
        extras: FrontmatterExtras::NONE,
    };
    let marker = DiscussionRecord::new(DiscussionRecordFields {
        id: discussion.clone(),
        page: env.page_ref(0),
        status: DiscussionStatus::Open,
        created: now(),
        started_by: author(),
        status_change: None,
        anchor: env.page_anchor(0),
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })?;
    Ok(vec![
        EntryPut {
            name: comment_entry(&comment.id),
            bytes: DiscussionCodec::encode_comment(&comment)?,
        },
        EntryPut {
            name: EntryName::Marker,
            bytes: DiscussionCodec::encode_discussion(&marker)?,
        },
    ])
}

/// Writes another discussion's files and commits them directly through the provider.
fn seed_other_discussion(env: &GitWriterHarness, id: &DiscussionId) -> TestResult {
    let puts = entry_puts(env, id, &comment_id(90), "other\n")?;
    let changes = puts
        .iter()
        .map(|put| {
            Ok(HistoryChange::Put {
                path: TreePath::require(&discussion_path(id, &put.name))?,
                bytes: put.bytes.clone(),
            })
        })
        .collect::<Result<Vec<_>, Box<dyn Error + Send + Sync>>>()?;
    let written = env.store.create_files(&ROOT, id, puts)?;
    assert!(matches!(written, StoreWrite::Written(_)), "{written:?}");
    let committed = env.provider.commit_changes(
        &changes,
        &format!("discussion: fixture {}", id.value()),
        &test_identity(),
        &test_identity(),
    );
    assert!(
        matches!(committed, CommitOutcome::Committed { .. }),
        "{committed:?}"
    );
    Ok(())
}

/// Waits up to `limit` for the thread to finish, then returns its result or resumes its panic.
fn join_within<T>(handle: JoinHandle<T>, limit: Duration) -> T {
    let deadline = Instant::now() + limit;
    while !handle.is_finished() {
        assert!(
            Instant::now() < deadline,
            "thread did not finish within {limit:?}"
        );
        thread::sleep(Duration::from_millis(5));
    }
    handle
        .join()
        .unwrap_or_else(|payload| panic::resume_unwind(payload))
}

#[test]
fn each_action_is_one_prefixed_commit_touching_only_its_discussion() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let other_id = discussion_id(90);
    seed_other_discussion(&env, &other_id)?;
    let oracle = GitOracle::open(env.root());
    let base_head = oracle
        .resolve("HEAD")
        .expect("the seeded repository has a HEAD");
    let writer = env.writer(None);
    let started = expect_done(
        "start",
        write(
            &writer,
            start(
                env.page_ref(0),
                Anchor::Quote(env.quote_anchor(0)),
                "start\n",
            ),
        ),
    );
    assert_eq!(started.comment_id, Some(comment_id(101)));
    let id = started.id;

    let commented = expect_done(
        "comment",
        write(
            &writer,
            DiscussionCommand::AddComment(AddComment {
                root: ROOT,
                actor: author(),
                id: id.clone(),
                body: "reply\n".to_owned(),
            }),
        ),
    );
    assert_eq!(commented.comment_id, Some(comment_id(102)));
    expect_done(
        "edit",
        write(
            &writer,
            DiscussionCommand::EditComment(EditComment {
                root: ROOT,
                actor: author(),
                id: id.clone(),
                comment_id: comment_id(102),
                body: "edited\n".to_owned(),
            }),
        ),
    );
    expect_done(
        "retract",
        write(
            &writer,
            DiscussionCommand::RetractComment(RetractComment {
                root: ROOT,
                actor: author(),
                id: id.clone(),
                comment_id: comment_id(102),
            }),
        ),
    );
    for (action, target) in [
        ("resolve", DiscussionStatus::Resolved),
        ("reopen", DiscussionStatus::Open),
    ] {
        expect_done(
            action,
            write(
                &writer,
                DiscussionCommand::SetStatus(SetStatus {
                    root: ROOT,
                    actor: author(),
                    id: id.clone(),
                    target,
                }),
            ),
        );
    }
    expect_done(
        "reattach",
        write(
            &writer,
            DiscussionCommand::Reattach(Reattach {
                root: ROOT,
                actor: author(),
                id: id.clone(),
                anchor: env.quote_anchor(0),
            }),
        ),
    );
    expect_done("purge", write(&writer, purge(&id, &comment_id(102))));

    let additions: Vec<_> = oracle
        .head_commits()
        .into_iter()
        .take_while(|commit| commit.id != base_head)
        .collect();
    assert_eq!(additions.len(), 8);
    let marker = discussion_path(&id, &EntryName::Marker);
    let reply = discussion_path(&id, &comment_entry(&comment_id(102)));
    let mut first = vec![
        discussion_path(&id, &comment_entry(&comment_id(101))),
        marker.clone(),
    ];
    first.sort();
    let expected = [
        ("start", first),
        ("comment", vec![reply.clone()]),
        ("edit", vec![reply.clone()]),
        ("retract", vec![reply.clone()]),
        ("resolve", vec![marker.clone()]),
        ("reopen", vec![marker.clone()]),
        ("reattach", vec![marker]),
        ("purge", vec![reply]),
    ];
    for (commit, (action, paths)) in additions.iter().rev().zip(expected) {
        assert_eq!(
            compat::trim_end(&compat::decode_to_string(&commit.message)),
            format!("discussion: {action} {}", id.value())
        );
        assert_eq!(oracle.changed_paths(commit), paths, "{action}");
    }
    let other_prefix = format!(".plainbase/discussions/{}/", other_id.value());
    assert!(
        oracle
            .tree_paths(&additions[0])
            .iter()
            .any(|path| path.starts_with(&other_prefix))
    );
    assert!(!env.root().join(".git/index.lock").exists());
    env.close()
}

#[test]
fn purge_commits_the_deletion_and_leaves_a_clean_worktree() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let writer = env.writer(None);
    let started = expect_done(
        "start",
        write(
            &writer,
            start(env.page_ref(0), env.page_anchor(0), "first\n"),
        ),
    );
    let started_comment = started
        .comment_id
        .expect("a start writes its first comment");
    assert_eq!(porcelain_status(env.root()), "");

    expect_done(
        "purge",
        write(&writer, purge(&started.id, &started_comment)),
    );

    let deleted_path = discussion_path(&started.id, &comment_entry(&started_comment));
    let oracle = GitOracle::open(env.root());
    let head = &oracle.head_commits()[0];
    assert_eq!(oracle.changed_paths(head), vec![deleted_path]);
    let tombstone_prefix = format!(".plainbase/discussions/{}/.pbpurge.", started.id.value());
    assert!(
        oracle
            .tree_paths(head)
            .iter()
            .all(|path| !path.starts_with(&tombstone_prefix))
    );
    assert_eq!(porcelain_status(env.root()), "");
    env.close()
}

#[test]
fn purging_an_uncommitted_file_logs_that_there_is_no_audit_commit() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let id = discussion_id(1);
    let name = comment_entry(&comment_id(101));
    let written = env.store.create_files(
        &ROOT,
        &id,
        entry_puts(&env, &id, &comment_id(101), "uncommitted\n")?,
    )?;
    assert!(matches!(written, StoreWrite::Written(_)), "{written:?}");
    let oracle = GitOracle::open(env.root());
    let old_head = oracle.resolve("HEAD");
    // The provider's own logger at INFO, as the JVM test attaches to its class logger.
    let capture = LogCapture::new(Level::INFO, Some("git_cli_history_provider"));
    let outcome = tracing::subscriber::with_default(capture.clone(), || {
        write(&env.writer(None), purge(&id, &comment_id(101)))
    });
    expect_done("purge", outcome);

    assert_eq!(oracle.resolve("HEAD"), old_head);
    assert!(!env.root().join(discussion_path(&id, &name)).exists());
    let file_name = name.file_name();
    assert!(capture.events().iter().any(|event| {
        event.message.contains("uncommitted")
            && event.message.contains("no audit commit")
            && event.message.contains(&file_name)
    }));
    env.close()
}

#[test]
fn a_refused_start_leaves_no_id_directory() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let oracle = GitOracle::open(env.root());
    let old_head = oracle.resolve("HEAD");
    let shim = install_writer_git_shim(env.home(), env.root(), REFUSED_START_GIT);
    let refusing: Arc<dyn HistoryProvider> = Arc::new(provider_over(
        env.shim_executor(&shim),
        env.root(),
        env.home(),
    ));

    let refusal = expect_refused(write(
        &env.writer(Some(refusing)),
        start(env.page_ref(0), env.page_anchor(0), "start\n"),
    ));

    assert_eq!(refusal.status, 503);
    assert_eq!(refusal.code, "discussion_commit_failed");
    let id = discussion_id(1);
    assert!(
        !env.root()
            .join(format!(".plainbase/discussions/{}", id.value()))
            .exists()
    );
    assert_eq!(oracle.resolve("HEAD"), old_head);
    assert_eq!(porcelain_status(env.root()), "");
    assert_eq!(env.index.publish_count(), 1);
    assert_eq!(env.index.published(&id), Some(DiscussionRead::Absent));
    env.close()
}

#[test]
fn a_symlinked_collection_refuses_a_start_before_git() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let outside = tempfile::Builder::new()
        .prefix("plainbase-discussion-refused-start")
        .tempdir()?;
    fs::create_dir_all(env.root().join(".plainbase"))?;
    // Both supported hosts create symlinks in a temp tree, so a failure here fails the test rather than skipping it.
    std::os::unix::fs::symlink(outside.path(), env.root().join(".plainbase/discussions"))?;
    let oracle = GitOracle::open(env.root());
    let old_head = oracle.resolve("HEAD");

    let refusal = expect_refused(write(
        &env.writer(None),
        start(env.page_ref(0), env.page_anchor(0), "start\n"),
    ));

    assert_eq!(refusal.status, 422);
    assert_eq!(refusal.code, "discussion_path_refused");
    assert!(!outside.path().join(discussion_id(1).value()).exists());
    assert_eq!(oracle.resolve("HEAD"), old_head);
    assert_eq!(env.index.publish_count(), 0);
    env.close()
}

#[test]
fn a_refused_edit_restores_raw_bytes_and_leaves_head_unchanged() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let started = expect_done(
        "start",
        write(
            &env.writer(None),
            start(env.page_ref(0), env.page_anchor(0), "original\n"),
        ),
    );
    let started_comment = started
        .comment_id
        .expect("a start writes its first comment");
    let comment_path = discussion_path(&started.id, &comment_entry(&started_comment));
    let rewritten = compat::decode_to_string(&fs::read(env.root().join(&comment_path))?)
        .replacen("format:", "x_mood: \"calm\"\nformat:", 1)
        .replace('\n', "\r\n");
    write_page(env.root(), &comment_path, &rewritten)?;
    let raw_before_refusal = fs::read(env.root().join(&comment_path))?;
    let oracle = GitOracle::open(env.root());
    let old_head = oracle.resolve("HEAD");
    let shim = install_writer_git_shim(env.home(), env.root(), REFUSED_EDIT_GIT);
    let refusing: Arc<dyn HistoryProvider> = Arc::new(provider_over(
        env.shim_executor(&shim),
        env.root(),
        env.home(),
    ));

    let refusal = expect_refused(write(
        &env.writer(Some(refusing)),
        DiscussionCommand::EditComment(EditComment {
            root: ROOT,
            actor: author(),
            id: started.id.clone(),
            comment_id: started_comment,
            body: "changed\n".to_owned(),
        }),
    ));

    assert_eq!(refusal.status, 503);
    assert_eq!(refusal.code, "discussion_commit_failed");
    assert_eq!(
        fs::read(env.root().join(&comment_path))?,
        raw_before_refusal
    );
    assert_eq!(oracle.resolve("HEAD"), old_head);
    assert_eq!(porcelain_status(env.root()), format!(" M {comment_path}\n"));
    env.close()
}

#[test]
fn a_page_save_cannot_land_inside_a_discussion_commit() -> TestResult {
    let env = GitWriterHarness::new(1)?;
    let (entered, entered_signal) = mpsc::channel();
    let (release, release_signal) = mpsc::channel::<()>();
    let release_signal = Mutex::new(release_signal);
    let pausing: Arc<dyn HistoryProvider> = Arc::new(CommitChangesOverride::new(
        env.provider.clone(),
        Box::new(move |delegate, changes, message, author, committer| {
            // The test may already have stopped waiting; the commit still proceeds once released.
            let _ = entered.send(());
            // A dropped sender also releases, so a failing test never leaves this commit parked.
            let released = release_signal
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
            if matches!(released, Err(RecvTimeoutError::Timeout)) {
                return Err(HistoryError::Other(
                    "test did not release the discussion commit".into(),
                ));
            }
            delegate.commit_changes(changes, message, author, committer)
        }),
    ));
    let writer = env.writer(Some(pausing));
    let pipeline = env.pipeline();
    let page = env.page_ref(0);
    let page_bytes = env.page_bytes(0);
    let edited = compat::decode_to_string(&page_bytes)
        .replace("# Page 0", "# Edited 0")
        .into_bytes();
    let save_intent = WriteIntent {
        page_id: page.page_id,
        root: ROOT,
        path: page.path.clone(),
        base_hash: CitationFactory.content_hash(&page_bytes),
        bytes: edited,
        author: None,
        committer: None,
    };
    let discussion_command = start(page, env.page_anchor(0), "start\n");
    let discussion = thread::Builder::new()
        .name("discussion-commit".to_owned())
        .spawn(move || write(&writer, discussion_command))?;

    assert_eq!(entered_signal.recv_timeout(Duration::from_secs(10)), Ok(()));
    let saver = thread::Builder::new()
        .name("page-save".to_owned())
        .spawn(move || pipeline.write(&grant_for_tests(), &save_intent))?;
    // Rust exposes no blocked thread state, so the JVM check that the saver is BLOCKED on the monitor becomes: after a
    // bounded window the page is unchanged on disk, which the save's compare-and-swap would already have written had
    // it not been waiting for the monitor the discussion commit holds. A host too slow to reach that write in the
    // window would pass falsely; it cannot fail falsely.
    thread::sleep(Duration::from_millis(250));
    let page_untouched = env.page_bytes(0) == page_bytes;
    drop(release);
    let writer_result = join_within(discussion, Duration::from_secs(10));
    let page_result = join_within(saver, Duration::from_secs(10));

    assert!(
        page_untouched,
        "the page save wrote inside the discussion commit"
    );
    assert!(
        matches!(writer_result, Ok(DiscussionWriteOutcome::Done { .. })),
        "{writer_result:?}"
    );
    assert!(
        matches!(page_result, Ok(WriteOutcome::Written { .. })),
        "{page_result:?}"
    );
    assert!(env.harness.dirty_pages.all()?.is_empty());
    assert!(!env.root().join(".git/index.lock").exists());
    assert_eq!(porcelain_status(env.root()), "");
    assert_eq!(GitOracle::open(env.root()).head_commits().len(), 3);
    env.close()
}

/// What each thread of the concurrent test answered.
enum Saved {
    Page(Result<WriteOutcome, ServiceError>),
    Comment(Result<DiscussionWriteOutcome, ServiceError>),
}

#[test]
fn concurrent_page_saves_and_discussion_comments_all_commit() -> TestResult {
    let env = GitWriterHarness::new(11)?;
    let started = expect_done(
        "start",
        write(
            &env.writer(None),
            start(env.page_ref(10), env.page_anchor(10), "start\n"),
        ),
    );
    let oracle = GitOracle::open(env.root());
    let base_head = oracle.resolve("HEAD").expect("the start committed");
    let pipeline = Arc::new(env.pipeline());
    let go = Arc::new(Barrier::new(21));
    let mut threads = Vec::new();
    for index in 0..10 {
        let page = env.page_ref(index);
        let bytes = env.page_bytes(index);
        let intent = WriteIntent {
            page_id: page.page_id,
            root: ROOT,
            path: page.path.clone(),
            base_hash: CitationFactory.content_hash(&bytes),
            bytes: compat::decode_to_string(&bytes)
                .replace(&format!("# Page {index}"), &format!("# Saved {index}"))
                .into_bytes(),
            author: None,
            committer: None,
        };
        let (pipeline, go) = (pipeline.clone(), go.clone());
        threads.push(
            thread::Builder::new()
                .name(format!("page-{}", page.path.value()))
                .spawn(move || {
                    go.wait();
                    Saved::Page(pipeline.write(&grant_for_tests(), &intent))
                })?,
        );
    }
    for index in 0..10 {
        let writer = env.writer(None);
        let command = DiscussionCommand::AddComment(AddComment {
            root: ROOT,
            actor: author(),
            id: started.id.clone(),
            body: format!("reply-{index}\n"),
        });
        let go = go.clone();
        threads.push(
            thread::Builder::new()
                .name(format!("comment-{index}"))
                .spawn(move || {
                    go.wait();
                    Saved::Comment(write(&writer, command))
                })?,
        );
    }
    go.wait();
    let saved: Vec<Saved> = threads
        .into_iter()
        .map(|thread| join_within(thread, Duration::from_secs(30)))
        .collect();

    let mut failures = Vec::new();
    let mut pages = Vec::new();
    let mut comments = Vec::new();
    for result in saved {
        match result {
            Saved::Page(Ok(outcome)) => pages.push(outcome),
            Saved::Comment(Ok(outcome)) => comments.push(outcome),
            Saved::Page(Err(failure)) => failures.push(compat::error_chain(&failure)),
            Saved::Comment(Err(failure)) => failures.push(compat::error_chain(&failure)),
        }
    }
    assert_eq!(failures, Vec::<String>::new());
    assert_eq!(pages.len() + comments.len(), 20);
    let not_written: Vec<String> = pages
        .iter()
        .filter(|outcome| !matches!(outcome, WriteOutcome::Written { .. }))
        .map(|outcome| format!("{outcome:?}"))
        .collect();
    assert_eq!(not_written, Vec::<String>::new());
    assert_eq!(
        pages
            .iter()
            .filter(|outcome| matches!(outcome, WriteOutcome::Written { .. }))
            .count(),
        10
    );
    assert_eq!(
        comments
            .iter()
            .filter(|outcome| matches!(outcome, DiscussionWriteOutcome::Done { .. }))
            .count(),
        10
    );
    assert!(env.harness.dirty_pages.all()?.is_empty());
    assert!(!env.root().join(".git/index.lock").exists());
    assert_eq!(porcelain_status(env.root()), "");
    assert_eq!(
        oracle
            .head_commits()
            .into_iter()
            .take_while(|commit| commit.id != base_head)
            .count(),
        20
    );
    env.close()
}

// Two pages saved concurrently both commit, with no `.git/index.lock` error, producing two one-file commits. Page saves
// and discussion writes both hold the shared content write monitor; the per-operation temp index means neither commit
// ever touches a shared `.git/index` (so there is no lock to contend on), and each commit's tree adds exactly its own
// page.
#[test]
fn two_pages_saved_through_the_monitor_both_commit_no_index_lock_two_one_file_commits() -> TestResult
{
    let repo = GitRepo::new();
    let (page_a, page_b) = ("pages/a.md", "pages/b.md");
    // Seed two pages on disk so the pipeline's compare-and-swap resolves them.
    let seed_a = "---\ntitle: A\n---\n\n# A\n";
    let seed_b = "---\ntitle: B\n---\n\n# B\n";
    write_page(repo.root(), page_a, seed_a)?;
    write_page(repo.root(), page_b, seed_b)?;

    let exec = repo.executor().with_fast_process_observation_for_tests();
    let provider = Arc::new(provider_over(exec, repo.root(), repo.home()));
    let harness = IndexHarness::new(repo.root())?;
    harness.builder.rebuild()?;
    let page_id = |path: &str| {
        harness
            .builder
            .current()
            .pages()
            .iter()
            .find(|page| page.path.value() == path)
            .map(|page| page.id)
            .expect("the seeded page is indexed")
    };
    let intents = [
        (page_a, seed_a, "---\ntitle: A\n---\n\n# A edited\n"),
        (page_b, seed_b, "---\ntitle: B\n---\n\n# B edited\n"),
    ]
    .into_iter()
    .map(|(path, seed, edited)| {
        Ok(WriteIntent {
            page_id: page_id(path),
            root: ROOT,
            path: TreePath::require(path)?,
            base_hash: CitationFactory.content_hash(seed.as_bytes()),
            bytes: edited.as_bytes().to_vec(),
            author: None,
            committer: None,
        })
    })
    .collect::<Result<Vec<_>, Box<dyn Error + Send + Sync>>>()?;
    let pipeline =
        Arc::new(harness.write_pipeline(Some(Arc::new(ProviderCommitHook(provider))), None, None));

    let go = Arc::new(Barrier::new(3));
    let threads = intents
        .into_iter()
        .map(|intent| {
            let (pipeline, go) = (pipeline.clone(), go.clone());
            thread::Builder::new().spawn(move || {
                go.wait();
                pipeline.write(&grant_for_tests(), &intent)
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    go.wait();
    for thread in threads {
        // As in the JVM test, the outcomes are judged by what git recorded.
        let _outcome = join_within(thread, Duration::from_secs(30));
    }

    let oracle = GitOracle::open(repo.root());
    let commits = oracle.head_commits();
    assert_eq!(commits.len(), 2);
    // The two serialized commits between them introduced exactly the two pages: the root commit holds one page, HEAD
    // adds the other, never a two-file commit from a shared index.
    let root_commit = commits
        .iter()
        .find(|commit| commit.parents.is_empty())
        .expect("a root commit");
    let head_commit = commits
        .iter()
        .find(|commit| !commit.parents.is_empty())
        .expect("a child commit");
    assert_eq!(oracle.tree_paths(root_commit).len(), 1);
    assert_eq!(
        oracle
            .tree_paths(head_commit)
            .into_iter()
            .collect::<HashSet<_>>(),
        HashSet::from([page_a.to_owned(), page_b.to_owned()])
    );
    // No .git/index.lock left behind (the live index is never used).
    assert!(!repo.root().join(".git/index.lock").exists());
    harness.close()
}

// After a save (compare-and-swap, history commit, targeted reindex), the final published page pairs the new
// `content_hash` with the new `commit` (the just-made SHA), never the prior commit and never `None`. No locking change is
// involved: the save's own reindex republishes a coherent snapshot, because reindex reads the last commit after the
// history hook commits. Real git over a temp repository, never mocked.
#[test]
fn after_a_save_the_published_page_snapshots_commit_matches_its_content_hash_epoch() -> TestResult {
    let sha = Regex::new("^[0-9a-f]{40}([0-9a-f]{24})?$")?;
    let page_path = "notes/page.md";
    let repo = GitRepo::new();
    let v1 = "---\ntitle: Page\n---\n\n# Page\n\nversion one.\n";
    write_page(repo.root(), page_path, v1)?;

    let exec = repo.executor().with_fast_process_observation_for_tests();
    let provider = Arc::new(provider_over(exec, repo.root(), repo.home()));
    let tree = TreePath::require(page_path)?;
    // The initial committed version.
    provider.commit(&tree, v1.as_bytes(), None, None)?;
    let oracle = GitOracle::open(repo.root());
    let first_sha = oracle.resolve("HEAD");

    let history: Arc<dyn HistoryProvider> = provider.clone();
    let harness = IndexHarness::with_options(
        repo.root(),
        IndexHarnessOptions {
            history: Some(history),
            ..IndexHarnessOptions::default()
        },
    )?;
    harness.builder.rebuild()?;
    let snapshot = harness.builder.current();
    let matching: Vec<_> = snapshot
        .pages()
        .iter()
        .filter(|page| page.path == tree)
        .collect();
    assert_eq!(matching.len(), 1);
    let before = matching[0].clone();
    // Baseline: the page carries its first commit.
    assert_eq!(before.commit, first_sha);

    // Drive a real save: the pipeline's history hook is the same provider, so the save makes a new commit, then its
    // targeted reindex republishes the snapshot with the new commit.
    let pipeline = harness.write_pipeline(Some(Arc::new(ProviderCommitHook(provider))), None, None);
    let v2 = "---\ntitle: Page\n---\n\n# Page\n\nversion two.\n";
    let base_hash = harness
        .builder
        .current()
        .page_at(&before.rooted())
        .expect("the page is published")
        .content_hash
        .clone();
    let outcome = pipeline.write(
        &grant_for_tests(),
        &WriteIntent {
            page_id: before.id,
            root: ROOT,
            path: tree,
            base_hash,
            bytes: v2.as_bytes().to_vec(),
            author: None,
            committer: None,
        },
    )?;
    assert!(
        matches!(outcome, WriteOutcome::Written { .. }),
        "expected a Written outcome, got {outcome:?}"
    );

    let new_sha = oracle.resolve("HEAD");
    let after = harness
        .builder
        .current()
        .page_at(&before.rooted())
        .expect("the page is published")
        .clone();
    assert_eq!(after.markdown, v2);
    assert!(
        after
            .commit
            .as_deref()
            .is_some_and(|commit| sha.is_match(commit)),
        "{:?}",
        after.commit
    );
    // The just-made commit, not the first one and not `None`.
    assert_eq!(after.commit, new_sha);
    assert_ne!(after.commit, first_sha);
    harness.close()
}
