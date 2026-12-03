//! Discussion writes enforce author and state rules and account for persistence and history outcomes.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Barrier, Mutex, Once};
use std::thread;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::Clock;
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{
    Actor, Anchor, AnchorSelection, ApplicableUpdate, Author, AuthorKind, BootTombstone,
    CollectionVisit, Comment, CommentId, CommentRecord, Decoded, DiscussionAssembly,
    DiscussionCodec, DiscussionCountError, DiscussionId, DiscussionIndex,
    DiscussionPersistenceFailure, DiscussionRead, DiscussionRecord, DiscussionRecordFields,
    DiscussionRowData, DiscussionRows, DiscussionStatus, DiscussionStore, EntriesRead,
    Entry as HeadingEntry, EntryListing, EntryName, EntryPath, EntryPut, EntryVersion, Failed,
    FrontmatterExtras, HeadingPath, MAX_MARKER_BYTES, PageRef, Quote, QuoteCapture,
    QuoteCaptureFields, RawEntry, Refused, RowUpdate, Stamp, StoreWrite, Symlinked, Tombstone,
    TooMany, Upsert,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{Human, Principal, SubjectKey, discussion_grant_for_tests};
use plainbase_domain::repository::{Role, RoleRepository};
use plainbase_domain::root::{RootName, UnavailableCause};
use plainbase_domain::service::{
    AddComment, ContentWriteMonitor, DiscussionAction, DiscussionCommand, DiscussionFacts,
    DiscussionIdProvider, DiscussionWriteOutcome, DiscussionWriter, DiscussionWriterPorts,
    EditComment, PolicyService, PurgeComment, Reattach, ReliedOn, RetractComment, RootStoreError,
    RootSync, RootUnavailable, RootedResource, ServiceError, SetStatus, Start,
};
use plainbase_fs::close_file;
use plainbase_git::NoOpHistoryProvider;
use plainbase_store::sqldelight::{
    DatabaseFactory, SqlDelightApiTokenRepository, SqlDelightAuditRepository,
    SqlDelightRoleRepository,
};
use plainbase_testkit::{DiscussionWorld, DiscussionWorldOptions};
use rusqlite::Connection;
use time::{Date, Month, OffsetDateTime};
use tracing::Level;

const PAGE_BYTES: &[u8] = b"# Setup\n\nRun make.\n";
const ROOT: RootName = RootName::PRIMARY;

fn page() -> PageRef {
    PageRef {
        page_id: PageId::require("01900000-0000-7000-8000-000000000010").unwrap(),
        path: TreePath::require("guides/setup.md").unwrap(),
    }
}

fn person(id: &str, label: &str) -> Author {
    Author {
        actor: Actor {
            subject: SubjectKey::new("builtin", id).unwrap(),
            label: label.to_owned(),
        },
        kind: AuthorKind::Human,
    }
}

fn author() -> Author {
    person("u-1", "Ada")
}

fn relied_author() -> Author {
    person("u-comment", "Comment author")
}

fn relied_starter() -> Author {
    person("u-starter", "Discussion starter")
}

fn id() -> DiscussionId {
    DiscussionWorld::discussion_id(1).unwrap()
}

fn start_id() -> DiscussionId {
    DiscussionId::require("01900000-0000-7000-8000-000000000101").unwrap()
}

fn numbered_comment(number: u32) -> CommentId {
    CommentId::require(&format!("01900000-0000-7000-8000-{number:012}")).unwrap()
}

fn comment_name() -> EntryName {
    EntryName::Comment(Comment {
        id: numbered_comment(2),
    })
}

struct WriterClock;

impl Clock for WriterClock {
    fn now(&self) -> OffsetDateTime {
        Date::from_calendar_date(2026, Month::September, 25)
            .unwrap()
            .with_hms_micro(12, 34, 56, 789_123)
            .unwrap()
            .assume_utc()
    }
}

struct FixedIds {
    discussion: DiscussionId,
    comments: Mutex<VecDeque<CommentId>>,
    next: AtomicU32,
}

impl FixedIds {
    fn new(discussion: DiscussionId, comments: impl Into<VecDeque<CommentId>>) -> Self {
        Self {
            discussion,
            comments: Mutex::new(comments.into()),
            next: AtomicU32::new(200),
        }
    }
}

impl DiscussionIdProvider for FixedIds {
    fn next_discussion(&self) -> DiscussionId {
        self.discussion.clone()
    }

    fn next_comment(&self) -> CommentId {
        self.comments
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| numbered_comment(self.next.fetch_add(1, Relaxed)))
    }
}

struct WriterHistory {
    requests: AtomicUsize,
    outcome: fn() -> Result<CommitOutcome, HistoryError>,
}

fn committed() -> Result<CommitOutcome, HistoryError> {
    Ok(CommitOutcome::Committed {
        sha: None,
        commit: None,
    })
}

fn refused_commit() -> Result<CommitOutcome, HistoryError> {
    Ok(CommitOutcome::NotCommitted {
        cause: io::Error::other("update ref refused").into(),
    })
}

fn unknown_commit() -> Result<CommitOutcome, HistoryError> {
    Ok(CommitOutcome::Unknown {
        cause: io::Error::other("cannot reconcile").into(),
    })
}

impl HistoryProvider for WriterHistory {
    fn enabled(&self) -> bool {
        NoOpHistoryProvider.enabled()
    }

    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        NoOpHistoryProvider.commit(path, bytes, author, committer)
    }

    fn commit_changes(
        &self,
        _: &[HistoryChange],
        _: &str,
        _: &CommitIdentity,
        _: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        self.requests.fetch_add(1, Relaxed);
        (self.outcome)()
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        NoOpHistoryProvider.last_commits(paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        NoOpHistoryProvider.log(path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        NoOpHistoryProvider.diff(from, to, path)
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.prepare()
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.gate_check()
    }

    fn current_head(&self) -> Option<String> {
        NoOpHistoryProvider.current_head()
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        NoOpHistoryProvider.is_ancestor(ancestor, descendant)
    }

    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        NoOpHistoryProvider.deleted_in(from, to)
    }
}

struct WriterFixture {
    world: DiscussionWorld,
    history: Arc<WriterHistory>,
    ports: DiscussionWriterPorts,
}

impl WriterFixture {
    fn new() -> Self {
        Self::with_history(committed)
    }

    fn with_history(outcome: fn() -> Result<CommitOutcome, HistoryError>) -> Self {
        let world = DiscussionWorld::with_options(DiscussionWorldOptions {
            page_bytes: PAGE_BYTES.to_vec(),
            ..DiscussionWorldOptions::default()
        })
        .unwrap();
        let history = Arc::new(WriterHistory {
            requests: AtomicUsize::new(0),
            outcome,
        });
        let history_port = history.clone();
        let pages = world.page_bytes.clone();
        let ports = DiscussionWriterPorts {
            monitor: Arc::new(ContentWriteMonitor::default()),
            store: world.store.clone(),
            pages: Arc::new(move |_: &RootName, _: &PageRef| {
                Ok(ContentRead::Bytes(pages.to_vec()))
            }),
            histories: Arc::new(move |_| history_port.clone()),
            index: world.index.clone(),
            ids: Arc::new(FixedIds::new(start_id(), [])),
            clock: Arc::new(WriterClock),
        };
        Self {
            world,
            history,
            ports,
        }
    }

    fn write(&self, command: DiscussionCommand) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.write_relied(command, ReliedOn::default())
    }

    fn write_relied(
        &self,
        command: DiscussionCommand,
        relied: ReliedOn,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let grant = discussion_grant_for_tests(ROOT, command.action(), relied);
        self.writer().write(&grant, command)
    }

    fn writer(&self) -> DiscussionWriter {
        DiscussionWriter::new(DiscussionWriterPorts {
            monitor: self.ports.monitor.clone(),
            store: self.ports.store.clone(),
            pages: self.ports.pages.clone(),
            histories: self.ports.histories.clone(),
            index: self.ports.index.clone(),
            ids: self.ports.ids.clone(),
            clock: self.ports.clock.clone(),
        })
    }

    fn directory(&self, id: &DiscussionId) -> PathBuf {
        self.world
            .root_path
            .join(".plainbase/discussions")
            .join(id.value())
    }

    fn raw(&self, name: &EntryName) -> Vec<u8> {
        self.raw_in(&id(), name)
    }

    fn raw_in(&self, id: &DiscussionId, name: &EntryName) -> Vec<u8> {
        let only = IndexSet::from([name.clone()]);
        let EntriesRead::Present { mut entries, .. } =
            self.world.store.read(&ROOT, id, Some(&only)).unwrap()
        else {
            panic!("expected a stored entry");
        };
        entries
            .iter_mut()
            .find(|entry| entry.name == *name)
            .unwrap()
            .take()
            .unwrap()
    }

    fn comment_bytes(&self, author: Author) -> Vec<u8> {
        Self::comment_put(numbered_comment(2), "hello\n".to_owned(), author).bytes
    }

    fn comment_put(comment_id: CommentId, body: String, author: Author) -> EntryPut {
        let name = EntryName::Comment(Comment {
            id: comment_id.clone(),
        });
        let bytes = DiscussionCodec::encode_comment(&CommentRecord {
            id: comment_id,
            discussion_id: id(),
            author,
            created: WriterClock.now(),
            edited_at: None,
            retraction: None,
            body,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap();
        EntryPut { name, bytes }
    }

    fn marker_bytes(&self, anchor: Anchor, status: DiscussionStatus, starter: Author) -> Vec<u8> {
        let marker = DiscussionRecord::new(Self::marker_fields(anchor, status, starter)).unwrap();
        DiscussionCodec::encode_discussion(&marker).unwrap()
    }

    fn marker_fields(
        anchor: Anchor,
        status: DiscussionStatus,
        starter: Author,
    ) -> DiscussionRecordFields {
        DiscussionRecordFields {
            id: id(),
            page: page(),
            status,
            created: WriterClock.now(),
            started_by: starter,
            status_change: None,
            anchor,
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        }
    }

    fn put_entries(&self, comment: Vec<u8>, marker: Vec<u8>) {
        self.install_entries(
            vec![EntryPut {
                name: comment_name(),
                bytes: comment,
            }],
            marker,
        );
    }

    fn install_entries(&self, mut comments: Vec<EntryPut>, marker: Vec<u8>) {
        comments.push(EntryPut {
            name: EntryName::Marker,
            bytes: marker,
        });
        let result = self.world.store.create_files(&ROOT, &id(), comments);
        assert!(matches!(result, Ok(StoreWrite::Written(_))), "{result:?}");
    }

    fn install(&self, anchor: Anchor, status: DiscussionStatus, starter: Author, author: Author) {
        self.put_entries(
            self.comment_bytes(author),
            self.marker_bytes(anchor, status, starter),
        );
    }

    fn install_default(&self) {
        self.install(
            self.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
            author(),
        );
    }

    fn quote(&self, commit: Option<&str>, byte_start: i64) -> Quote {
        Quote {
            content_hash: self.world.page_anchor.content_hash().to_owned(),
            commit: commit.map(str::to_owned),
            capture: QuoteCapture::new(QuoteCaptureFields {
                quote: "x".to_owned(),
                prefix: String::new(),
                suffix: String::new(),
                // The anchor persists byte offsets, including values too wide for the decoder.
                byte_start,
                byte_end: byte_start + 1,
                body_start: 0,
                line: 1,
                selection: AnchorSelection::Narrowed,
                heading_path: HeadingPath::EMPTY,
            })
            .unwrap(),
        }
    }

    fn assert_no_publication(&self, id: &DiscussionId) {
        assert!(self.world.row_observer.applies().is_empty());
        assert!(self.world.rows.row(&ROOT, id).unwrap().is_none());
    }

    fn assert_empty_collection_and_history(&self) {
        assert_eq!(
            self.world
                .store
                .visit(&ROOT, &mut |_, _| Ok(ControlFlow::Continue(())))
                .unwrap(),
            CollectionVisit::Absent
        );
        assert_eq!(self.history.requests.load(Relaxed), 0);
    }
}

fn start(anchor: Anchor, body: &str) -> DiscussionCommand {
    DiscussionCommand::Start(Start {
        root: ROOT,
        actor: author(),
        page: page(),
        anchor,
        body: body.to_owned(),
    })
}

fn add(id: DiscussionId, body: &str) -> DiscussionCommand {
    DiscussionCommand::AddComment(AddComment {
        root: ROOT,
        actor: author(),
        id,
        body: body.to_owned(),
    })
}

fn edit(comment_id: CommentId, body: &str) -> DiscussionCommand {
    DiscussionCommand::EditComment(EditComment {
        root: ROOT,
        actor: author(),
        id: id(),
        comment_id,
        body: body.to_owned(),
    })
}

fn retract() -> DiscussionCommand {
    DiscussionCommand::RetractComment(RetractComment {
        root: ROOT,
        actor: author(),
        id: id(),
        comment_id: numbered_comment(2),
    })
}

fn status(target: DiscussionStatus) -> DiscussionCommand {
    DiscussionCommand::SetStatus(SetStatus {
        root: ROOT,
        actor: author(),
        id: id(),
        target,
    })
}

fn reattach(anchor: Quote) -> DiscussionCommand {
    DiscussionCommand::Reattach(Reattach {
        root: ROOT,
        actor: author(),
        id: id(),
        anchor,
    })
}

fn expect_done(outcome: Result<DiscussionWriteOutcome, ServiceError>) {
    assert!(
        matches!(outcome, Ok(DiscussionWriteOutcome::Done { .. })),
        "{outcome:?}"
    );
}

fn expect_refusal(outcome: Result<DiscussionWriteOutcome, ServiceError>, status: i32, code: &str) {
    let outcome = outcome.unwrap();
    let DiscussionWriteOutcome::Refused(refusal) = outcome else {
        panic!("expected {status} {code}, got {outcome:?}");
    };
    assert_eq!(refusal.status, status);
    assert_eq!(refusal.code, code);
}

#[test]
fn a_discussion_grant_cannot_be_reused_for_another_action() {
    let fixture = WriterFixture::new();
    fixture.install_default();
    let before = fixture.raw(&comment_name());
    let command = edit(numbered_comment(2), "changed");
    let grant = discussion_grant_for_tests(ROOT, DiscussionAction::Comment, ReliedOn::default());

    let failure = fixture.writer().write(&grant, command).unwrap_err();

    assert!(matches!(failure, ServiceError::Internal(_)), "{failure:?}");
    assert_eq!(
        failure.to_string(),
        "discussion grant does not match command"
    );
    assert_eq!(fixture.raw(&comment_name()), before);
}

#[test]
fn start_and_comment_mint_comment_ids_from_the_provider() {
    let mut fixture = WriterFixture::new();
    let first_id = start_id();
    let first_comment = numbered_comment(102);
    let next_comment = numbered_comment(103);
    fixture.ports.ids = Arc::new(FixedIds::new(
        first_id.clone(),
        [first_comment.clone(), next_comment.clone()],
    ));

    for (command, expected) in [
        (
            start(fixture.world.page_anchor.clone(), "start body\n"),
            first_comment,
        ),
        (add(first_id.clone(), "next body\n"), next_comment),
    ] {
        let DiscussionWriteOutcome::Done { id, comment_id, .. } = fixture.write(command).unwrap()
        else {
            panic!("expected a completed write");
        };
        assert_eq!(id, first_id);
        assert_eq!(comment_id.as_ref(), Some(&expected));
        let name = EntryName::Comment(Comment { id: expected });
        let only = IndexSet::from([name.clone()]);
        let EntriesRead::Present { mut entries, .. } =
            fixture.world.store.read(&ROOT, &id, Some(&only)).unwrap()
        else {
            panic!("expected a stored comment");
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, name);
        let Decoded::Ok(value) = DiscussionCodec::decode_comment(&entries[0].take().unwrap())
        else {
            panic!("expected a readable comment");
        };
        assert_eq!(value.author, author());
        assert!(
            fixture
                .world
                .rows
                .entry(&ROOT, &id, &name)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn a_comment_on_a_missing_discussion_is_not_found() {
    let fixture = WriterFixture::new();
    expect_refusal(
        fixture.write(add(id(), "hello")),
        404,
        "discussion_not_found",
    );
    fixture.assert_no_publication(&id());
}

#[test]
fn a_comment_on_an_incomplete_discussion_is_not_found() {
    let fixture = WriterFixture::new();
    let directory = fixture.directory(&id());
    fs::create_dir_all(&directory).unwrap();
    let mut comment = File::create(directory.join(comment_name().file_name())).unwrap();
    comment.write_all(&fixture.comment_bytes(author())).unwrap();
    close_file(comment).unwrap();
    let EntriesRead::Present { entries, .. } =
        fixture.world.store.read(&ROOT, &id(), None).unwrap()
    else {
        panic!("expected the comment-only directory");
    };
    assert_eq!(
        entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>(),
        vec![comment_name()]
    );

    expect_refusal(
        fixture.write(add(id(), "hello")),
        404,
        "discussion_not_found",
    );
    fixture.assert_no_publication(&id());
}

#[test]
fn a_missing_comment_is_not_found() {
    let fixture = WriterFixture::new();
    fixture.install_default();
    expect_refusal(
        fixture.write(edit(numbered_comment(3), "edit")),
        404,
        "comment_not_found",
    );
    fixture.assert_no_publication(&id());
}

#[test]
fn a_malformed_marker_refuses_writes() {
    let fixture = WriterFixture::new();
    fixture.put_entries(fixture.comment_bytes(author()), vec![1]);

    expect_refusal(
        fixture.write(add(id(), "hello")),
        409,
        "discussion_unreadable",
    );
    fixture.assert_no_publication(&id());
}

#[test]
fn a_changed_page_is_page_changed() {
    let mut fixture = WriterFixture::new();
    fixture.ports.pages =
        Arc::new(|_: &RootName, _: &PageRef| Ok(ContentRead::Bytes(b"changed".to_vec())));
    expect_refusal(
        fixture.write(start(fixture.world.page_anchor.clone(), "body")),
        409,
        "page_changed",
    );

    let quote = fixture.quote(None, 0);
    fixture.install(
        Anchor::Quote(quote.clone()),
        DiscussionStatus::Open,
        author(),
        author(),
    );
    expect_refusal(fixture.write(reattach(quote)), 409, "page_changed");
}

#[test]
fn reattach_reads_the_page_the_marker_names() {
    let mut fixture = WriterFixture::new();
    let quote = fixture.quote(None, 0);
    fixture.install(
        Anchor::Quote(quote.clone()),
        DiscussionStatus::Open,
        author(),
        author(),
    );
    let seen = Arc::new(Mutex::new(None));
    let read_page = seen.clone();
    let bytes = fixture.world.page_bytes.clone();
    fixture.ports.pages = Arc::new(move |_: &RootName, target: &PageRef| {
        *read_page.lock().unwrap() = Some(target.clone());
        Ok(ContentRead::Bytes(bytes.to_vec()))
    });

    expect_done(fixture.write(reattach(quote)));
    assert_eq!(*seen.lock().unwrap(), Some(page()));
}

#[test]
fn edit_relies_on_the_comment_author_rather_than_the_actor_or_discussion_starter() {
    for (relied, allowed) in [
        (relied_author(), true),
        (author(), false),
        (relied_starter(), false),
    ] {
        let fixture = WriterFixture::new();
        fixture.install(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            relied_starter(),
            relied_author(),
        );
        let before = fixture.raw(&comment_name());

        let outcome = fixture.write_relied(
            edit(numbered_comment(2), "edit"),
            ReliedOn {
                author: Some(relied.actor.subject),
                starter: None,
            },
        );
        if allowed {
            expect_done(outcome);
            assert_ne!(fixture.raw(&comment_name()), before);
        } else {
            expect_refusal(outcome, 409, "discussion_changed");
            assert_eq!(fixture.raw(&comment_name()), before);
        }
    }
}

#[test]
fn retract_relies_on_the_comment_author_rather_than_the_actor() {
    for (relied, allowed) in [(relied_author(), true), (author(), false)] {
        let fixture = WriterFixture::new();
        fixture.install(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            relied_starter(),
            relied_author(),
        );
        let before = fixture.raw(&comment_name());

        let outcome = fixture.write_relied(
            retract(),
            ReliedOn {
                author: Some(relied.actor.subject),
                starter: None,
            },
        );
        if allowed {
            expect_done(outcome);
        } else {
            expect_refusal(outcome, 409, "discussion_changed");
            assert_eq!(fixture.raw(&comment_name()), before);
        }
    }
}

#[test]
fn status_relies_on_the_discussion_starter_rather_than_the_actor() {
    for (relied, allowed) in [(relied_starter(), true), (author(), false)] {
        let fixture = WriterFixture::new();
        fixture.install(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            relied_starter(),
            relied_author(),
        );
        let before = fixture.raw(&EntryName::Marker);

        let outcome = fixture.write_relied(
            status(DiscussionStatus::Resolved),
            ReliedOn {
                author: None,
                starter: Some(relied.actor.subject),
            },
        );
        if allowed {
            expect_done(outcome);
        } else {
            expect_refusal(outcome, 409, "discussion_changed");
            assert_eq!(fixture.raw(&EntryName::Marker), before);
        }
    }
}

#[test]
fn reattach_relies_on_the_discussion_starter_rather_than_the_actor() {
    for (relied, allowed) in [(relied_starter(), true), (author(), false)] {
        let fixture = WriterFixture::new();
        let quote = fixture.quote(None, 0);
        fixture.install(
            Anchor::Quote(quote.clone()),
            DiscussionStatus::Open,
            relied_starter(),
            relied_author(),
        );
        let before = fixture.raw(&EntryName::Marker);

        let outcome = fixture.write_relied(
            reattach(quote),
            ReliedOn {
                author: None,
                starter: Some(relied.actor.subject),
            },
        );
        if allowed {
            expect_done(outcome);
        } else {
            expect_refusal(outcome, 409, "discussion_changed");
            assert_eq!(fixture.raw(&EntryName::Marker), before);
        }
    }
}

#[test]
fn an_author_appearing_after_policy_facts_cannot_be_edited_or_retracted_without_a_relied_identity()
{
    for facts in [
        DiscussionFacts::Known {
            state: "ok".to_owned(),
            page_id: Some(page().page_id),
            status: Some("open".to_owned()),
            starter_key: None,
            author_key: None,
        },
        DiscussionFacts::Unknown,
    ] {
        for command in [edit(numbered_comment(2), "unauthorized"), retract()] {
            let fixture = WriterFixture::new();
            let db = Arc::new(DatabaseFactory::create_in_memory_driver().unwrap());
            let roles = Arc::new(SqlDelightRoleRepository::new(db.clone()));
            roles
                .upsert("builtin", "u-1", Role::Viewer, WriterClock.now())
                .unwrap();
            let policy = PolicyService::new(
                roles,
                Arc::new(SqlDelightApiTokenRepository::new(db.clone())),
                Arc::new(SqlDelightAuditRepository::new(db.clone())),
                Arc::new(|| page().page_id),
                Arc::new(WriterClock),
                true,
                |_| true,
            );
            let principal = Principal::Human(Human {
                issuer: "builtin".to_owned(),
                external_id: "u-1".to_owned(),
            });
            let resource = RootedResource {
                root: Some(ROOT),
                resource: format!(
                    "discussion/{}/comment/{}",
                    id().value(),
                    numbered_comment(2).value()
                ),
            };
            let grant = policy
                .check_discussion(&principal, command.action(), &facts, &resource)
                .unwrap();

            // The comment appears only after policy has minted a grant without an author to rely on.
            fixture.install_default();
            let before = fixture.raw(&comment_name());
            expect_refusal(
                fixture.writer().write(&grant, command),
                503,
                "content_unreadable",
            );
            assert_eq!(fixture.raw(&comment_name()), before);
            db.close().unwrap();
        }
    }
}

fn assert_invalid_anchor_refused(fixture: &WriterFixture, anchor: Anchor) {
    let marker = fixture.marker_bytes(anchor.clone(), DiscussionStatus::Open, author());
    assert!(matches!(
        DiscussionCodec::decode_discussion(&marker),
        Decoded::Unreadable(_)
    ));

    let result = fixture.write(start(anchor, "body"));
    assert!(
        matches!(result, Err(ServiceError::Internal(_))),
        "{result:?}"
    );
    assert_eq!(
        result.unwrap_err().to_string(),
        "encoded discussion record cannot be read back"
    );
    assert!(!fixture.directory(&start_id()).exists());
    assert_eq!(fixture.history.requests.load(Relaxed), 0);
}

#[test]
fn writer_refuses_an_invalid_anchor_commit_before_storing_it() {
    let fixture = WriterFixture::new();
    let anchor = Anchor::Quote(fixture.quote(Some("not-a-valid-commit"), 0));
    assert_invalid_anchor_refused(&fixture, anchor);
}

#[test]
fn writer_refuses_an_11_digit_anchor_offset_before_storing_it() {
    let fixture = WriterFixture::new();
    let anchor = Anchor::Quote(fixture.quote(None, 10_000_000_000));
    assert_invalid_anchor_refused(&fixture, anchor);
}

#[test]
fn a_null_relied_field_skips_its_check() {
    let fixture = WriterFixture::new();
    fixture.install_default();
    expect_done(fixture.write_relied(edit(numbered_comment(2), "edited"), ReliedOn::default()));
}

#[test]
fn a_relied_author_is_ignored_on_status() {
    let fixture = WriterFixture::new();
    fixture.install_default();
    expect_done(fixture.write_relied(
        status(DiscussionStatus::Resolved),
        ReliedOn {
            author: Some(SubjectKey::new("builtin", "not-the-comment-author").unwrap()),
            starter: None,
        },
    ));
}

#[test]
fn transition_refusals_and_allowed_edits_follow_the_current_status() {
    let fixture = WriterFixture::new();
    fixture.install(
        fixture.world.page_anchor.clone(),
        DiscussionStatus::Resolved,
        author(),
        author(),
    );

    expect_refusal(
        fixture.write(add(id(), "hello")),
        409,
        "discussion_resolved",
    );
    expect_done(fixture.write(edit(numbered_comment(2), "edited")));
    expect_done(fixture.write(retract()));
    expect_refusal(
        fixture.write(edit(numbered_comment(2), "again")),
        409,
        "comment_retracted",
    );
    expect_refusal(
        fixture.write(status(DiscussionStatus::Resolved)),
        409,
        "already_resolved",
    );
    expect_done(fixture.write(status(DiscussionStatus::Open)));
    expect_refusal(
        fixture.write(status(DiscussionStatus::Open)),
        409,
        "already_open",
    );
}

#[test]
fn reattach_refuses_resolved_and_page_level_discussions_before_reading_the_page() {
    for (status, expected_status, code) in [
        (DiscussionStatus::Resolved, 409, "discussion_resolved"),
        (DiscussionStatus::Open, 422, "reattach_page_level"),
    ] {
        let mut fixture = WriterFixture::new();
        let quote = fixture.quote(None, 0);
        let anchor = if status == DiscussionStatus::Resolved {
            Anchor::Quote(quote.clone())
        } else {
            fixture.world.page_anchor.clone()
        };
        fixture.install(anchor, status, author(), author());
        let reads = Arc::new(AtomicUsize::new(0));
        let seen = reads.clone();
        let bytes = fixture.world.page_bytes.clone();
        fixture.ports.pages = Arc::new(move |_: &RootName, _: &PageRef| {
            seen.fetch_add(1, Relaxed);
            Ok(ContentRead::Bytes(bytes.to_vec()))
        });

        expect_refusal(fixture.write(reattach(quote)), expected_status, code);
        assert_eq!(reads.load(Relaxed), 0);
    }
}

struct StoreProbe {
    store: Arc<dyn DiscussionStore>,
    hide_tombstone: bool,
    read_answer: Mutex<Option<Result<EntriesRead, RootStoreError>>>,
    write_answer: Mutex<Option<WriteAnswer>>,
    reads: ConcurrentCalls,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StoreOperation {
    Create,
    Replace,
    Purge,
    Discard,
}

struct WriteAnswer {
    operation: StoreOperation,
    skip: usize,
    result: Result<StoreWrite, RootStoreError>,
}

impl StoreProbe {
    fn new(fixture: &WriterFixture) -> Self {
        Self {
            store: fixture.world.store.clone(),
            hide_tombstone: false,
            read_answer: Mutex::new(None),
            write_answer: Mutex::new(None),
            reads: ConcurrentCalls::default(),
        }
    }

    fn answering_read(
        fixture: &WriterFixture,
        result: Result<EntriesRead, RootStoreError>,
    ) -> Self {
        Self {
            read_answer: Mutex::new(Some(result)),
            ..Self::new(fixture)
        }
    }

    fn answering_write(
        fixture: &WriterFixture,
        operation: StoreOperation,
        skip: usize,
        result: Result<StoreWrite, RootStoreError>,
    ) -> Self {
        Self {
            write_answer: Mutex::new(Some(WriteAnswer {
                operation,
                skip,
                result,
            })),
            ..Self::new(fixture)
        }
    }

    fn take_write_answer(
        &self,
        operation: StoreOperation,
    ) -> Option<Result<StoreWrite, RootStoreError>> {
        let mut slot = self.write_answer.lock().unwrap();
        let answer = slot.as_mut()?;
        if answer.operation != operation {
            return None;
        }
        if answer.skip > 0 {
            answer.skip -= 1;
            return None;
        }
        slot.take().map(|answer| answer.result)
    }
}

impl DiscussionStore for StoreProbe {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        self.store.visit(root, visitor)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        self.store.stamp(root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.store.sweep_boot_residue(root, now, min_age)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        self.reads.observe(|| {
            if let Some(answer) = self.read_answer.lock().unwrap().take() {
                return answer;
            }
            self.store.read(root, id, only)
        })
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        self.store.list_entries(root, id)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        self.take_write_answer(StoreOperation::Create)
            .unwrap_or_else(|| self.store.create_files(root, id, puts))
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.take_write_answer(StoreOperation::Replace)
            .unwrap_or_else(|| self.store.replace(root, entry, version, bytes))
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        let mut result = self
            .take_write_answer(StoreOperation::Purge)
            .unwrap_or_else(|| self.store.purge(root, entry, version))?;
        if self.hide_tombstone {
            let StoreWrite::Written(written) = &mut result else {
                panic!("expected a successful purge, got {result:?}");
            };
            assert!(written.tombstone.take().is_some());
        }
        Ok(result)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.store.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.take_write_answer(StoreOperation::Discard)
            .unwrap_or_else(|| self.store.discard(root, tombstone))
    }
}

#[test]
fn a_body_change_between_read_and_replace_is_stale_discussion() {
    let mut fixture = WriterFixture::new();
    fixture.install_default();
    fixture.ports.store = Arc::new(StoreProbe::answering_write(
        &fixture,
        StoreOperation::Replace,
        0,
        Ok(StoreWrite::Mismatch { current: None }),
    ));

    expect_refusal(
        fixture.write(edit(numbered_comment(2), "edit")),
        409,
        "stale_discussion",
    );
}

#[derive(Default)]
struct ConcurrentCalls {
    active: AtomicUsize,
    peak: AtomicUsize,
}

impl ConcurrentCalls {
    fn observe<T>(&self, call: impl FnOnce() -> T) -> T {
        struct Leave<'a>(&'a AtomicUsize);

        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Relaxed);
            }
        }

        let active = self.active.fetch_add(1, Relaxed) + 1;
        let _leave = Leave(&self.active);
        self.peak.fetch_max(active, Relaxed);
        // Give unsynchronized callers a chance to overlap even when SQLite or a store read is fast.
        thread::sleep(Duration::from_millis(5));
        call()
    }
}

struct IndexProbe {
    index: Arc<dyn DiscussionIndex>,
    publications: Mutex<Vec<DiscussionRead>>,
    failed_publications: AtomicUsize,
    fail_publish: bool,
    fail_count: bool,
    counts: ConcurrentCalls,
}

impl IndexProbe {
    fn new(fixture: &WriterFixture) -> Self {
        Self {
            index: fixture.world.index.clone(),
            publications: Mutex::new(Vec::new()),
            failed_publications: AtomicUsize::new(0),
            fail_publish: false,
            fail_count: false,
            counts: ConcurrentCalls::default(),
        }
    }

    fn take_publications(&self) -> Vec<DiscussionRead> {
        std::mem::take(&mut *self.publications.lock().unwrap())
    }
}

impl DiscussionIndex for IndexProbe {
    fn page_discussion_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionCountError> {
        self.counts.observe(|| {
            // This probe forces an unexpected failure at the count call, independent of SQLite.
            assert!(!self.fail_count, "count failed");
            self.index.page_discussion_count(root, page_id)
        })
    }

    fn publish(
        &self,
        root: &RootName,
        id: &DiscussionId,
        marker_changed: bool,
        read: &mut dyn FnMut() -> Result<EntriesRead, RootStoreError>,
    ) -> Result<(), RootStoreError> {
        self.index.publish(root, id, marker_changed, &mut || {
            let mut entries = read()?;
            let published = assemble(id, &mut copy_for_assembly(&mut entries));
            self.publications.lock().unwrap().push(published);
            if self.fail_publish {
                return Err(RootStoreError::Other("publish failed".into()));
            }
            Ok(entries)
        })
    }

    fn publish_failed(&self, root: &RootName, cause: &dyn Error) {
        self.failed_publications.fetch_add(1, Relaxed);
        self.index.publish_failed(root, cause);
    }
}

fn assemble(id: &DiscussionId, entries: &mut EntriesRead) -> DiscussionRead {
    DiscussionAssembly::assemble(id, entries, &|_| true, &mut |_| {}).unwrap()
}

fn copy_for_assembly(entries: &mut EntriesRead) -> EntriesRead {
    // Assembly consumes entry bytes. Keep the real SQLite publisher's input intact.
    fn copy_entry(entry: &mut RawEntry) -> RawEntry {
        let bytes = entry.take().unwrap();
        let copy = RawEntry::new(
            entry.name.clone(),
            bytes.clone(),
            entry.version.clone(),
            entry.complete,
            entry.failure_detail.clone(),
        );
        *entry = RawEntry::new(
            entry.name.clone(),
            bytes,
            entry.version.clone(),
            entry.complete,
            entry.failure_detail.take(),
        );
        copy
    }

    match entries {
        EntriesRead::Absent => EntriesRead::Absent,
        EntriesRead::Symlinked(link) => EntriesRead::Symlinked(link.clone()),
        EntriesRead::Failed { cause } => EntriesRead::Failed {
            cause: cause.clone(),
        },
        EntriesRead::TooMany(TooMany { count, marker }) => EntriesRead::TooMany(TooMany {
            count: *count,
            marker: marker.as_mut().map(copy_entry),
        }),
        EntriesRead::Present {
            entries,
            comment_count,
        } => EntriesRead::Present {
            entries: entries.iter_mut().map(copy_entry).collect(),
            comment_count: *comment_count,
        },
    }
}

struct WriterLogs;

thread_local! {
    static CAPTURED_LOGS: RefCell<Option<Vec<WriterLog>>> = const { RefCell::new(None) };
}

struct WriterLog {
    level: Level,
    fields: LogFields,
}

#[derive(Default)]
struct LogFields {
    message: String,
    error: String,
}

impl tracing::field::Visit for LogFields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => self.message = format!("{value:?}"),
            "error" => self.error = format!("{value:?}"),
            _ => {}
        }
    }
}

impl tracing::Subscriber for WriterLogs {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "plainbase_domain::service::discussion_writer"
            && matches!(*metadata.level(), Level::WARN | Level::ERROR)
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        CAPTURED_LOGS.with_borrow_mut(|logs| {
            if let Some(logs) = logs {
                let mut fields = LogFields::default();
                event.record(&mut fields);
                logs.push(WriterLog {
                    level: *event.metadata().level(),
                    fields,
                });
            }
        });
    }
}

fn writer_logs(call: impl FnOnce()) -> Vec<WriterLog> {
    static INSTALL: Once = Once::new();
    // Keep callsite interest stable across parallel tests and collect only this thread's events.
    INSTALL.call_once(|| tracing::subscriber::set_global_default(WriterLogs).unwrap());
    CAPTURED_LOGS.set(Some(Vec::new()));
    call();
    CAPTURED_LOGS.take().unwrap()
}

fn purge() -> DiscussionCommand {
    DiscussionCommand::PurgeComment(PurgeComment {
        root: ROOT,
        actor: author(),
        id: id(),
        comment_id: numbered_comment(2),
    })
}

fn has_tombstone(fixture: &WriterFixture) -> bool {
    fs::read_dir(fixture.directory(&id()))
        .unwrap()
        .any(|entry| {
            entry
                .unwrap()
                .file_name()
                .as_encoded_bytes()
                .starts_with(b".pbpurge.")
        })
}

#[test]
fn a_refused_edit_restores_raw_crlf_bytes_with_an_unknown_key_before_format() {
    let fixture = WriterFixture::with_history(refused_commit);
    let original = String::from_utf8(fixture.comment_bytes(author()))
        .unwrap()
        .replace('\n', "\r\n")
        .replace("format:", "x_future: \"kept\"\r\nformat:")
        .into_bytes();
    fixture.put_entries(
        original.clone(),
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
    );
    assert_eq!(fixture.raw(&comment_name()), original);

    expect_refusal(
        fixture.write(edit(numbered_comment(2), "edited")),
        503,
        "discussion_commit_failed",
    );

    assert_eq!(fixture.raw(&comment_name()), original);
}

#[test]
fn start_onto_an_existing_id_is_an_internal_error() {
    let mut fixture = WriterFixture::new();
    fixture.install_default();
    fixture.ports.ids = Arc::new(FixedIds::new(id(), [numbered_comment(3)]));

    let failure = fixture
        .write(start(fixture.world.page_anchor.clone(), "body"))
        .unwrap_err();

    assert!(matches!(failure, ServiceError::Internal(_)), "{failure:?}");
    assert_eq!(
        failure.to_string(),
        format!("discussion id already exists: {}", id().value())
    );
}

#[test]
fn purge_publishes_the_surviving_comments() {
    let mut fixture = WriterFixture::new();
    let survivor = numbered_comment(3);
    fixture.install_entries(
        vec![
            WriterFixture::comment_put(numbered_comment(2), "hello\n".to_owned(), author()),
            WriterFixture::comment_put(survivor.clone(), "second".to_owned(), author()),
        ],
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
    );
    let index = Arc::new(IndexProbe::new(&fixture));
    fixture.ports.index = index.clone();

    expect_done(fixture.write(purge()));

    let publications = index.take_publications();
    let [DiscussionRead::Ok { files }] = publications.as_slice() else {
        panic!("expected one readable publication, got {publications:?}");
    };
    assert_eq!(
        files
            .comments
            .iter()
            .map(|item| &item.value.id)
            .collect::<Vec<_>>(),
        [&survivor]
    );
    let mut disk = fixture.world.store.read(&ROOT, &id(), None).unwrap();
    assert_eq!(publications, [assemble(&id(), &mut disk)]);
    assert!(
        fixture
            .world
            .rows
            .entry(&ROOT, &id(), &comment_name())
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .world
            .rows
            .entry(&ROOT, &id(), &EntryName::Comment(Comment { id: survivor }))
            .unwrap()
            .is_some()
    );
}

#[test]
fn purge_removes_the_malformed_comment_that_made_a_discussion_unreadable() {
    let fixture = WriterFixture::new();
    fixture.put_entries(
        b"\x01".to_vec(),
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
    );
    fixture.world.reparse_changed(&id()).unwrap();
    let row = || fixture.world.rows.row(&ROOT, &id()).unwrap().unwrap();
    assert_eq!(row().state, "unreadable");
    assert_eq!(
        row().reason,
        Some(format!("bad_value:{}", comment_name().file_name()))
    );

    expect_done(fixture.write(purge()));

    assert_eq!(row().state, "ok");
}

#[test]
fn purge_needs_the_marker_file_but_does_not_decode_it() {
    let fixture = WriterFixture::new();
    let directory = fixture.directory(&id());
    fs::create_dir_all(&directory).unwrap();
    for (name, bytes) in [
        (EntryName::Marker, b"\xff".to_vec()),
        (comment_name(), fixture.comment_bytes(author())),
    ] {
        let mut file = File::create_new(directory.join(name.file_name())).unwrap();
        file.write_all(&bytes).unwrap();
        close_file(file).unwrap();
    }

    expect_done(fixture.write(purge()));

    assert!(!fs::exists(directory.join(comment_name().file_name())).unwrap());
}

#[test]
fn an_unknown_purge_keeps_its_tombstone_and_a_committed_purge_discards_it() {
    let fixture = WriterFixture::with_history(unknown_commit);
    fixture.install_default();
    expect_refusal(fixture.write(purge()), 503, "discussion_commit_uncertain");
    assert!(has_tombstone(&fixture));

    let fixture = WriterFixture::new();
    fixture.install_default();
    expect_done(fixture.write(purge()));
    assert!(!has_tombstone(&fixture));
}

#[test]
fn an_unknown_commit_emits_one_warning() {
    let fixture = WriterFixture::with_history(unknown_commit);
    let logs = writer_logs(|| {
        expect_refusal(
            fixture.write(start(fixture.world.page_anchor.clone(), "body")),
            503,
            "discussion_commit_uncertain",
        );
    });

    assert_eq!(
        logs.iter()
            .filter(|log| log.level == Level::WARN
                && log.fields.message.contains("commit outcome for discussion")
                && log.fields.message.contains("is unknown"))
            .count(),
        1,
    );
}

fn assert_published_absence(fixture: &WriterFixture) {
    let applies = fixture.world.row_observer.applies();
    let [applied] = applies.as_slice() else {
        panic!("expected one publication, got {applies:?}");
    };
    assert_eq!(applied.id, start_id());
    assert_eq!(applied.update, RowUpdate::Delete);
    assert!(
        fixture
            .world
            .rows
            .row(&ROOT, &start_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_refused_commit_logs_its_cause_after_a_successful_undo() {
    let fixture = WriterFixture::with_history(refused_commit);
    let logs = writer_logs(|| {
        expect_refusal(
            fixture.write(start(fixture.world.page_anchor.clone(), "body")),
            503,
            "discussion_commit_failed",
        );
    });

    let discussion = start_id().value();
    assert!(logs.iter().any(|log| {
        log.level == Level::WARN
            && log.fields.message.contains(ROOT.value())
            && log.fields.message.contains(&discussion)
            && log.fields.error == "update ref refused"
    }));
    assert_published_absence(&fixture);
}

#[test]
fn store_write_and_read_failures_log_their_root_discussion_and_cause() {
    let mut fixture = WriterFixture::new();
    let logs = writer_logs(|| {
        fixture.ports.store = Arc::new(StoreProbe::answering_write(
            &fixture,
            StoreOperation::Create,
            0,
            Ok(StoreWrite::Failed(Failed {
                cause: "store fault".to_owned(),
                residual: false,
            })),
        ));
        expect_refusal(
            fixture.write(start(fixture.world.page_anchor.clone(), "body")),
            503,
            "content_unreadable",
        );

        fixture.ports.store = Arc::new(StoreProbe::answering_read(
            &fixture,
            Ok(failed_read("read fault")),
        ));
        expect_refusal(fixture.write(add(id(), "body")), 503, "content_unreadable");

        fixture.ports.store = Arc::new(StoreProbe::answering_read(
            &fixture,
            Ok(failed_read("purge read fault")),
        ));
        expect_refusal(fixture.write(purge()), 503, "content_unreadable");
    });

    for (id, cause) in [
        (start_id(), "store fault"),
        (id(), "read fault"),
        (id(), "purge read fault"),
    ] {
        let discussion = id.value();
        let logged_cause = format!(": {cause}");
        assert!(
            logs.iter().any(|log| {
                log.level == Level::WARN
                    && log.fields.message.contains(ROOT.value())
                    && log.fields.message.contains(&discussion)
                    && log.fields.message.ends_with(&logged_cause)
            }),
            "missing warning for {cause}"
        );
    }
}

#[test]
fn history_lookup_failure_rolls_back_stored_changes() {
    let mut fixture = WriterFixture::new();
    // The provider lookup has no error channel, so force its unwind before the commit call.
    fixture.ports.histories = Arc::new(|_| panic!("history lookup failed"));

    expect_refusal(
        fixture.write(start(fixture.world.page_anchor.clone(), "body")),
        503,
        "discussion_commit_failed",
    );

    assert_published_absence(&fixture);
    assert!(matches!(
        fixture.world.store.read(&ROOT, &start_id(), None).unwrap(),
        EntriesRead::Absent
    ));
}

#[test]
fn a_thrown_commit_call_keeps_stored_changes_as_uncertain() {
    let fixture = WriterFixture::with_history(|| {
        Err(HistoryError::Io(io::Error::other("commit call failed")))
    });

    expect_refusal(
        fixture.write(start(fixture.world.page_anchor.clone(), "body")),
        503,
        "discussion_commit_uncertain",
    );

    assert!(matches!(
        fixture.world.store.read(&ROOT, &start_id(), None).unwrap(),
        EntriesRead::Present { .. }
    ));
    assert_eq!(
        fixture
            .world
            .rows
            .row(&ROOT, &start_id())
            .unwrap()
            .unwrap()
            .state,
        "ok"
    );
}

#[test]
fn a_missing_purge_tombstone_during_undo_logs_an_error_and_leaves_a_residual() {
    let mut fixture = WriterFixture::with_history(refused_commit);
    fixture.install_default();
    fixture.ports.store = Arc::new(StoreProbe {
        hide_tombstone: true,
        ..StoreProbe::new(&fixture)
    });

    let logs = writer_logs(|| {
        expect_refusal(fixture.write(purge()), 503, "discussion_commit_failed");
    });

    let message = format!("undo of {} failed; files left uncommitted", id().value());
    assert!(
        logs.iter()
            .any(|log| log.level == Level::ERROR && log.fields.message == message)
    );
    assert!(has_tombstone(&fixture));
}

#[test]
fn a_publish_failure_never_changes_the_result() {
    for (outcome, expected_code) in [
        (committed as fn() -> _, None),
        (
            || {
                Ok(CommitOutcome::Unknown {
                    cause: io::Error::other("uncertain").into(),
                })
            },
            Some("discussion_commit_uncertain"),
        ),
        (
            || {
                Ok(CommitOutcome::NotCommitted {
                    cause: io::Error::other("refused").into(),
                })
            },
            Some("discussion_commit_failed"),
        ),
    ] {
        let mut fixture = WriterFixture::with_history(outcome);
        let index = Arc::new(IndexProbe {
            fail_publish: true,
            ..IndexProbe::new(&fixture)
        });
        fixture.ports.index = index.clone();
        let result = fixture.write(start(fixture.world.page_anchor.clone(), "body"));

        if let Some(code) = expected_code {
            expect_refusal(result, 503, code);
        } else {
            expect_done(result);
        }
        assert_eq!(index.failed_publications.load(Relaxed), 1);
        assert_eq!(index.take_publications().len(), 1);
        fixture.assert_no_publication(&start_id());
    }
}

#[test]
fn a_post_write_publish_failure_turns_the_root_unsynced_once() {
    let fixture = WriterFixture::new();
    let connection = Connection::open(&fixture.world.database_path).unwrap();
    for table in ["discussion", "discussion_entry", "anchor_match"] {
        for operation in ["INSERT", "UPDATE", "DELETE"] {
            connection
                .execute_batch(&format!(
                    "CREATE TRIGGER fault_{table}_{operation} BEFORE {operation} ON {table}
                 BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;"
                ))
                .unwrap();
        }
    }

    expect_done(fixture.write(start(fixture.world.page_anchor.clone(), "body")));

    assert_eq!(
        fixture.world.sync.current(&ROOT).unwrap(),
        RootSync::Unsynced {
            generation: 1,
            cause: "discussion persistence failed".to_owned()
        },
    );
    fixture.assert_no_publication(&start_id());
}

#[test]
fn a_failed_post_write_reread_reaches_the_index_and_still_returns_the_commit_result() {
    let mut fixture = WriterFixture::new();
    let index = Arc::new(IndexProbe::new(&fixture));
    fixture.ports.index = index.clone();
    let cause = "post-write readback fault";
    fixture.ports.store = Arc::new(StoreProbe::answering_read(&fixture, Ok(failed_read(cause))));

    let logs = writer_logs(|| {
        expect_done(fixture.write(start(fixture.world.page_anchor.clone(), "body")));
    });

    assert_eq!(
        index.take_publications(),
        [DiscussionRead::Failed {
            cause: cause.to_owned()
        }]
    );
    let discussion = start_id().value();
    assert!(logs.iter().any(|log| {
        log.level == Level::WARN
            && log.fields.message.contains(ROOT.value())
            && log.fields.message.contains(&discussion)
            && log.fields.message.contains(cause)
    }));
}

fn fifty_concurrent_writes(
    fixture: &WriterFixture,
    command: DiscussionCommand,
    refusal_code: &str,
) {
    let writer = fixture.writer();
    let grant = discussion_grant_for_tests(ROOT, command.action(), ReliedOn::default());
    let gate = Barrier::new(51);
    thread::scope(|scope| {
        let threads: Vec<_> = (0..50)
            .map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    writer.write(&grant, command.clone()).unwrap()
                })
            })
            .collect();
        gate.wait();
        let mut done = 0;
        let mut refused = 0;
        for thread in threads {
            match thread.join().unwrap() {
                DiscussionWriteOutcome::Done { .. } => done += 1,
                DiscussionWriteOutcome::Refused(refusal) => {
                    assert_eq!(refusal.code, refusal_code);
                    refused += 1;
                }
            }
        }
        assert_eq!((done, refused), (1, 49));
    });
}

#[test]
fn fifty_concurrent_starts_at_199_admit_exactly_one() {
    let mut fixture = WriterFixture::new();
    let seed = RowUpdate::Upsert(Box::new(Upsert {
        row: DiscussionRowData {
            page_id: Some(page().page_id),
            page_path: Some(page().path),
            ..DiscussionRowData::new("ok")
        },
        entries: Vec::new(),
    }));
    fixture
        .world
        .observed_rows()
        .writing(|rows| -> Result<(), DiscussionPersistenceFailure> {
            for number in 1..=199 {
                let id = DiscussionWorld::discussion_id(number).unwrap();
                rows.apply(
                    &ROOT,
                    &id,
                    ApplicableUpdate::try_from(&seed).unwrap(),
                    None,
                    false,
                )?;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        fixture
            .world
            .rows
            .page_count(&ROOT, page().page_id)
            .unwrap(),
        199
    );
    let index = Arc::new(IndexProbe::new(&fixture));
    fixture.ports.index = index.clone();

    fifty_concurrent_writes(
        &fixture,
        start(fixture.world.page_anchor.clone(), "body"),
        "page_discussion_limit",
    );

    assert_eq!(index.counts.peak.load(Relaxed), 1);
    assert_eq!(
        fixture
            .world
            .rows
            .page_count(&ROOT, page().page_id)
            .unwrap(),
        200
    );
}

#[test]
fn fifty_concurrent_comments_at_999_admit_exactly_one() {
    let mut fixture = WriterFixture::new();
    let comments = (1..=999)
        .map(|number| {
            WriterFixture::comment_put(
                numbered_comment(number + 200),
                format!("body {number}"),
                author(),
            )
        })
        .collect();
    fixture.install_entries(
        comments,
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
    );
    let store = Arc::new(StoreProbe::new(&fixture));
    fixture.ports.store = store.clone();
    let index = Arc::new(IndexProbe::new(&fixture));
    fixture.ports.index = index.clone();

    fifty_concurrent_writes(&fixture, add(id(), "body"), "discussion_full");

    let publications = index.take_publications();
    let [DiscussionRead::Ok { files }] = publications.as_slice() else {
        panic!("expected one readable publication, got {publications:?}");
    };
    assert_eq!(files.comments.len(), 1_000);
    let row = fixture.world.rows.row(&ROOT, &id()).unwrap().unwrap();
    assert_eq!(row.state, "ok");
    assert_eq!(row.comment_count, 1_000);
    let only = IndexSet::from([EntryName::Marker]);
    let read = fixture.world.store.read(&ROOT, &id(), Some(&only)).unwrap();
    assert!(matches!(
        read,
        EntriesRead::Present {
            comment_count: 1_000,
            ..
        }
    ));
    assert_eq!(store.reads.peak.load(Relaxed), 1);
}

#[test]
fn a_failing_page_count_writes_nothing() {
    let mut fixture = WriterFixture::new();
    fixture.ports.index = Arc::new(IndexProbe {
        fail_count: true,
        ..IndexProbe::new(&fixture)
    });

    let failure = catch_unwind(AssertUnwindSafe(|| {
        fixture.write(start(fixture.world.page_anchor.clone(), "body"))
    }))
    .unwrap_err();

    assert_eq!(failure.downcast_ref::<&str>(), Some(&"count failed"));
    assert_eq!(
        fixture
            .world
            .store
            .visit(&ROOT, &mut |_, _| Ok(ControlFlow::Continue(())))
            .unwrap(),
        CollectionVisit::Absent,
    );
}

#[test]
fn a_store_residual_is_republished_from_disk() {
    let mut fixture = WriterFixture::new();
    fixture.ports.store = Arc::new(StoreProbe::answering_write(
        &fixture,
        StoreOperation::Create,
        0,
        Ok(StoreWrite::Failed(Failed {
            cause: "partial create".to_owned(),
            residual: true,
        })),
    ));
    let index = Arc::new(IndexProbe::new(&fixture));
    fixture.ports.index = index.clone();

    expect_refusal(
        fixture.write(start(fixture.world.page_anchor.clone(), "body")),
        503,
        "content_unreadable",
    );

    let mut disk = fixture.world.store.read(&ROOT, &start_id(), None).unwrap();
    assert_eq!(
        index.take_publications(),
        [assemble(&start_id(), &mut disk)]
    );
    assert_published_absence(&fixture);
}

struct RewriteClock;

impl Clock for RewriteClock {
    fn now(&self) -> OffsetDateTime {
        Date::from_calendar_date(2026, Month::September, 23)
            .unwrap()
            .with_hms_milli(11, 30, 0, 250)
            .unwrap()
            .assume_utc()
    }
}

#[test]
fn unknown_keys_survive_every_rewrite() {
    let mut fixture = WriterFixture::new();
    fixture.ports.clock = Arc::new(RewriteClock);
    // The golden files preserve field order, leading indentation, blank lines and final newlines.
    let cases = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/discussion-writer/unknown-frontmatter.txt"
    ));
    let files: Vec<_> = cases.split("=== next file ===\n").collect();
    let [marker, initial, resolved, edited, retracted] = files.as_slice() else {
        panic!("expected five frontmatter files");
    };
    let other_comment = numbered_comment(3);
    let second_name = EntryName::Comment(Comment {
        id: other_comment.clone(),
    });
    let second_bytes = initial.replace(&numbered_comment(2).value(), &other_comment.value());
    fixture.install_entries(
        vec![
            EntryPut {
                name: comment_name(),
                bytes: initial.as_bytes().to_vec(),
            },
            EntryPut {
                name: second_name.clone(),
                bytes: second_bytes.into_bytes(),
            },
        ],
        marker.as_bytes().to_vec(),
    );

    let resolve_as_bo = |target| {
        fixture.write(DiscussionCommand::SetStatus(SetStatus {
            root: ROOT,
            actor: person("u-2", "Bo"),
            id: id(),
            target,
        }))
    };
    expect_done(resolve_as_bo(DiscussionStatus::Resolved));
    assert_eq!(fixture.raw(&EntryName::Marker), resolved.as_bytes());

    expect_done(resolve_as_bo(DiscussionStatus::Open));
    let Decoded::Ok(reopened) =
        DiscussionCodec::decode_discussion(&fixture.raw(&EntryName::Marker))
    else {
        panic!("reopened marker must decode");
    };
    let marker_extras = FrontmatterExtras::from_parts(
        Some("  lead: 1\n"),
        &[
            "x_future: \"kept\"",
            "x_list:\n  - \"a\"",
            "# note",
            "x_note: |\n  one\n\n  two",
        ],
    );
    assert_eq!(reopened.fields().extras, marker_extras);

    expect_done(fixture.write(edit(numbered_comment(2), "Edited.\n")));
    assert_eq!(fixture.raw(&comment_name()), edited.as_bytes());

    expect_done(
        fixture.write(DiscussionCommand::RetractComment(RetractComment {
            root: ROOT,
            actor: author(),
            id: id(),
            comment_id: other_comment,
        })),
    );
    let bytes = fixture.raw(&second_name);
    assert_eq!(bytes, retracted.as_bytes());
    let Decoded::Ok(retraction) = DiscussionCodec::decode_comment(&bytes) else {
        panic!("retracted comment must decode");
    };
    assert_eq!(
        retraction.extras,
        FrontmatterExtras::from_parts(None, &["x_mood: \"calm\""])
    );
    assert_eq!(retraction.retraction.unwrap().by, author().actor);
    assert_eq!(retraction.body, "retracted by Ada\n");

    let fixture = WriterFixture::new();
    let quote = fixture.quote(None, 0);
    let extras = FrontmatterExtras::from_parts(Some("  lead: 1\n"), &["x_future: \"kept\""]);
    let marker = DiscussionRecord::new(DiscussionRecordFields {
        extras: extras.clone(),
        ..WriterFixture::marker_fields(
            Anchor::Quote(quote.clone()),
            DiscussionStatus::Open,
            author(),
        )
    })
    .unwrap();
    fixture.put_entries(
        fixture.comment_bytes(author()),
        DiscussionCodec::encode_discussion(&marker).unwrap(),
    );

    expect_done(fixture.write(reattach(quote)));
    let Decoded::Ok(reattached) =
        DiscussionCodec::decode_discussion(&fixture.raw(&EntryName::Marker))
    else {
        panic!("reattached marker must decode");
    };
    assert_eq!(reattached.fields().extras, extras);
}

#[test]
fn a_malformed_other_comment_does_not_block_writes() {
    let mut fixture = WriterFixture::new();
    fixture.install_entries(
        vec![
            WriterFixture::comment_put(numbered_comment(2), "hello\n".to_owned(), author()),
            EntryPut {
                name: EntryName::Comment(Comment {
                    id: numbered_comment(3),
                }),
                bytes: vec![1],
            },
        ],
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
    );
    let index = Arc::new(IndexProbe::new(&fixture));
    fixture.ports.index = index.clone();

    expect_done(fixture.write(add(id(), "added")));
    expect_done(fixture.write(edit(numbered_comment(2), "edited")));
    expect_done(fixture.write(status(DiscussionStatus::Resolved)));

    let publications = index.take_publications();
    let Some(DiscussionRead::Unreadable(read)) = publications.last() else {
        panic!("expected the full publication to remain unreadable, got {publications:?}");
    };
    assert_eq!(read.page_id, Some(page().page_id));
    let row = fixture.world.rows.row(&ROOT, &id()).unwrap().unwrap();
    assert_eq!(row.state, "unreadable");
    assert_eq!(row.page_id, Some(page().page_id));
}

fn install_numbered_comments(fixture: &WriterFixture, count: u32, id_offset: u32) {
    let comments = (1..=count)
        .map(|number| {
            WriterFixture::comment_put(
                numbered_comment(number + id_offset),
                format!("body {number}"),
                author(),
            )
        })
        .collect();
    fixture.install_entries(
        comments,
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
    );
}

#[test]
fn unknown_entries_do_not_count_toward_the_comment_cap() {
    let fixture = WriterFixture::new();
    install_numbered_comments(&fixture, 999, 4_000);
    let mut note = File::create(fixture.directory(&id()).join("operator-note.txt")).unwrap();
    note.write_all(b"unknown").unwrap();
    close_file(note).unwrap();

    expect_done(fixture.write(add(id(), "body")));

    let only = IndexSet::from([EntryName::Marker]);
    let read = fixture.world.store.read(&ROOT, &id(), Some(&only)).unwrap();
    assert!(matches!(
        read,
        EntriesRead::Present {
            comment_count: 1_000,
            ..
        }
    ));
    let row = fixture.world.rows.row(&ROOT, &id()).unwrap().unwrap();
    assert_eq!(row.comment_count, 1_000);
}

fn oversized_quote(fixture: &WriterFixture) -> Quote {
    let mut quote = fixture.quote(None, 0);
    // The heading alone fills the byte budget before the surrounding marker fields are encoded.
    quote.capture = QuoteCapture::new(QuoteCaptureFields {
        heading_path: HeadingPath {
            entries: vec![HeadingEntry::new(1, "h".repeat(512 * 1024)).unwrap()],
        },
        ..quote.capture.fields().clone()
    })
    .unwrap();
    quote
}

#[test]
fn a_start_under_a_heading_larger_than_the_marker_cap_writes_nothing() {
    let fixture = WriterFixture::new();
    expect_refusal(
        fixture.write(start(Anchor::Quote(oversized_quote(&fixture)), "body")),
        422,
        "discussion_too_large",
    );
    fixture.assert_empty_collection_and_history();
    fixture.assert_no_publication(&start_id());
}

#[test]
fn a_reattach_under_a_heading_larger_than_the_marker_cap_writes_nothing() {
    let fixture = WriterFixture::new();
    fixture.install(
        Anchor::Quote(fixture.quote(None, 0)),
        DiscussionStatus::Open,
        author(),
        author(),
    );
    let before = fixture.raw(&EntryName::Marker);

    expect_refusal(
        fixture.write(reattach(oversized_quote(&fixture))),
        422,
        "discussion_too_large",
    );

    assert_eq!(fixture.raw(&EntryName::Marker), before);
    fixture.assert_no_publication(&id());
}

#[test]
fn a_comment_with_oversized_escaped_identities_is_refused_before_storage() {
    let fixture = WriterFixture::new();
    fixture.install_default();
    // Escaping the control characters pushes the stored record over the cap.
    let identity = "x\u{1}".repeat(1_367);
    let actor = Author {
        actor: Actor {
            subject: SubjectKey::new(&identity, &identity).unwrap(),
            label: identity,
        },
        kind: AuthorKind::Human,
    };

    expect_refusal(
        fixture.write(DiscussionCommand::AddComment(AddComment {
            root: ROOT,
            actor,
            id: id(),
            body: "b".repeat(65_536),
        })),
        422,
        "discussion_too_large",
    );
    fixture.assert_no_publication(&id());
}

fn assert_padded_marker_resolve_is_refused(size: usize, final_newline: bool) {
    let fixture = WriterFixture::new();
    fixture.install_default();
    let path = fixture.directory(&id()).join(EntryName::Marker.file_name());
    let marker = String::from_utf8(fixture.raw(&EntryName::Marker)).unwrap();
    let prefix = marker.strip_suffix("---\n").unwrap();
    let field = "x_padding: \"";
    let ending = if final_newline {
        "\"\n---\n"
    } else {
        "\"\n---"
    };
    let padding = "x".repeat(size - prefix.len() - field.len() - ending.len());
    let raw = format!("{prefix}{field}{padding}{ending}");
    let mut file = File::create(&path).unwrap();
    file.write_all(raw.as_bytes()).unwrap();
    close_file(file).unwrap();
    assert!(matches!(
        DiscussionCodec::decode_discussion(raw.as_bytes()),
        Decoded::Ok(marker) if marker.fields().id == id()
    ));

    expect_refusal(
        fixture.write(status(DiscussionStatus::Resolved)),
        422,
        "discussion_too_large",
    );

    assert_eq!(fs::read(path).unwrap(), raw.as_bytes());
}

#[test]
fn resolving_a_hand_placed_marker_ten_bytes_under_the_cap_is_refused() {
    assert_padded_marker_resolve_is_refused(MAX_MARKER_BYTES - 10, true);
}

#[test]
fn resolving_a_cap_sized_marker_without_a_final_newline_is_refused() {
    assert_padded_marker_resolve_is_refused(MAX_MARKER_BYTES, false);
}

fn history_refuses() -> Result<CommitOutcome, HistoryError> {
    Ok(CommitOutcome::NotCommitted {
        cause: io::Error::other("refused").into(),
    })
}

fn observe_index(fixture: &mut WriterFixture) -> Arc<IndexProbe> {
    let index = Arc::new(IndexProbe::new(fixture));
    fixture.ports.index = index.clone();
    index
}

fn assert_republished_from_disk(fixture: &WriterFixture, index: &IndexProbe) {
    let mut disk = fixture.world.store.read(&ROOT, &id(), None).unwrap();
    assert_eq!(index.take_publications(), [assemble(&id(), &mut disk)]);
    assert_eq!(fixture.world.row_observer.applies().len(), 1);
    assert_eq!(
        fixture.world.rows.row(&ROOT, &id()).unwrap().unwrap().state,
        "ok"
    );
}

#[test]
fn a_refused_commit_republishes_after_a_clean_undo() {
    let mut fixture = WriterFixture::with_history(history_refuses);
    fixture.install_default();
    let before = fixture.raw(&comment_name());
    let index = observe_index(&mut fixture);

    expect_refusal(
        fixture.write(edit(numbered_comment(2), "edited")),
        503,
        "discussion_commit_failed",
    );

    assert_eq!(fixture.raw(&comment_name()), before);
    assert_republished_from_disk(&fixture, &index);
}

#[test]
fn a_failed_undo_leaves_the_residual_and_still_republishes() {
    let mut fixture = WriterFixture::with_history(history_refuses);
    fixture.install_default();
    fixture.ports.store = Arc::new(StoreProbe::answering_write(
        &fixture,
        StoreOperation::Replace,
        1,
        Ok(StoreWrite::Failed(Failed {
            cause: "undo failed".to_owned(),
            residual: false,
        })),
    ));
    let index = observe_index(&mut fixture);

    let logs = writer_logs(|| {
        expect_refusal(
            fixture.write(edit(numbered_comment(2), "edited")),
            503,
            "discussion_commit_failed",
        );
    });

    let Decoded::Ok(residual) = DiscussionCodec::decode_comment(&fixture.raw(&comment_name()))
    else {
        panic!("the edited comment must remain readable");
    };
    assert_eq!(residual.body, "edited");
    assert_republished_from_disk(&fixture, &index);
    assert!(logs.iter().any(|log| {
        log.level == Level::ERROR
            && log
                .fields
                .error
                .contains("store undo did not complete: Failed(cause=undo failed, residual=false)")
    }));
}

#[test]
fn an_oversized_purge_under_a_refused_commit_restores_exact_bytes() {
    let fixture = WriterFixture::with_history(history_refuses);
    fixture.install_entries(
        Vec::new(),
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
    );
    let path = fixture.directory(&id()).join(comment_name().file_name());
    // Place the oversized bytes directly because a normal writer would refuse to create them.
    let oversized = vec![b'z'; 600 * 1024];
    let mut file = File::create(&path).unwrap();
    file.write_all(&oversized).unwrap();
    close_file(file).unwrap();

    expect_refusal(fixture.write(purge()), 503, "discussion_commit_failed");

    assert_eq!(fs::read(path).unwrap(), oversized);
    assert!(!has_tombstone(&fixture));
}

#[test]
fn discard_failure_after_a_committed_purge_keeps_the_successful_result() {
    let mut fixture = WriterFixture::new();
    fixture.install_default();
    fixture.ports.store = Arc::new(StoreProbe::answering_write(
        &fixture,
        StoreOperation::Discard,
        0,
        Ok(StoreWrite::Refused(Refused {
            reason: "discard refused".to_owned(),
        })),
    ));
    let index = observe_index(&mut fixture);

    let logs = writer_logs(|| expect_done(fixture.write(purge())));

    assert_eq!(index.take_publications().len(), 1);
    assert_eq!(fixture.world.row_observer.applies().len(), 1);
    assert!(has_tombstone(&fixture));
    assert!(logs.iter().any(|log| {
        log.level == Level::WARN
            && log.fields.message.contains("remains as a tombstone")
            && log
                .fields
                .message
                .contains("Refused(reason=discard refused)")
    }));
}

fn vanished() -> RootStoreError {
    RootStoreError::Unavailable(RootUnavailable {
        root: ROOT,
        reason: UnavailableCause::Vanished,
    })
}

fn expect_vanished(result: Result<DiscussionWriteOutcome, ServiceError>) {
    let Err(ServiceError::RootUnavailable(unavailable)) = result else {
        panic!("expected root loss, got {result:?}");
    };
    assert_eq!(unavailable.root, ROOT);
    assert_eq!(unavailable.reason, UnavailableCause::Vanished);
}

#[test]
fn a_root_lost_during_a_committed_purge_discard_publishes_failure_and_propagates() {
    let mut fixture = WriterFixture::new();
    fixture.install_default();
    fixture.ports.store = Arc::new(StoreProbe::answering_write(
        &fixture,
        StoreOperation::Discard,
        0,
        Err(vanished()),
    ));
    let index = observe_index(&mut fixture);

    expect_vanished(fixture.write(purge()));

    assert_eq!(index.failed_publications.load(Relaxed), 1);
    assert!(index.take_publications().is_empty());
    fixture.assert_no_publication(&id());
}

#[test]
fn a_root_lost_during_undo_publishes_failure_and_propagates() {
    let mut fixture = WriterFixture::with_history(history_refuses);
    fixture.install_default();
    fixture.ports.store = Arc::new(StoreProbe::answering_write(
        &fixture,
        StoreOperation::Replace,
        1,
        Err(vanished()),
    ));
    let index = observe_index(&mut fixture);

    expect_vanished(fixture.write(edit(numbered_comment(2), "edited")));

    assert_eq!(index.failed_publications.load(Relaxed), 1);
    assert!(index.take_publications().is_empty());
    fixture.assert_no_publication(&id());
}

#[test]
fn a_root_lost_during_the_publish_reread_publishes_failure_and_propagates() {
    let mut fixture = WriterFixture::new();
    // Start does not read the discussion before storage, so this fault reaches the publish reread.
    fixture.ports.store = Arc::new(StoreProbe::answering_read(&fixture, Err(vanished())));
    let index = observe_index(&mut fixture);

    expect_vanished(fixture.write(start(fixture.world.page_anchor.clone(), "body")));

    assert_eq!(index.failed_publications.load(Relaxed), 1);
    fixture.assert_no_publication(&start_id());
}

#[test]
fn over_the_comment_bound_comment_is_full_and_purge_restores_readability() {
    let mut fixture = WriterFixture::new();
    install_numbered_comments(&fixture, 1_001, 3_000);
    let index = observe_index(&mut fixture);

    expect_refusal(fixture.write(add(id(), "body")), 409, "discussion_full");
    expect_done(fixture.write(DiscussionCommand::PurgeComment(PurgeComment {
        root: ROOT,
        actor: author(),
        id: id(),
        comment_id: numbered_comment(3_001),
    })));

    let publications = index.take_publications();
    let [DiscussionRead::Ok { files }] = publications.as_slice() else {
        panic!("expected one readable publication, got {publications:?}");
    };
    assert_eq!(files.comments.len(), 1_000);
    let row = fixture.world.rows.row(&ROOT, &id()).unwrap().unwrap();
    assert_eq!(row.state, "ok");
    assert_eq!(row.comment_count, 1_000);
}

#[test]
fn published_records_equal_their_files_at_millisecond_precision() {
    let mut fixture = WriterFixture::new();
    let index = observe_index(&mut fixture);

    expect_done(fixture.write(start(fixture.world.page_anchor.clone(), "body")));

    let publications = index.take_publications();
    let [DiscussionRead::Ok { files }] = publications.as_slice() else {
        panic!("expected one readable publication, got {publications:?}");
    };
    // The fixture clock has finer precision than the record format preserves.
    let expected = Date::from_calendar_date(2026, Month::September, 25)
        .unwrap()
        .with_hms_milli(12, 34, 56, 789)
        .unwrap()
        .assume_utc();
    assert_eq!(files.marker.value.fields().created, expected);
    let raw = fixture.raw_in(&start_id(), &EntryName::Marker);
    let Decoded::Ok(reread) = DiscussionCodec::decode_discussion(&raw) else {
        panic!("the persisted marker must decode");
    };
    assert_eq!(files.marker.value, reread);
    let row = fixture.world.rows.row(&ROOT, &start_id()).unwrap().unwrap();
    assert_eq!(row.created, Some(1_790_339_696_789));
}

fn failed_read(cause: &str) -> EntriesRead {
    EntriesRead::Failed {
        cause: cause.to_owned(),
    }
}

fn linked_comment_read() -> EntriesRead {
    EntriesRead::Symlinked(Symlinked {
        entry: comment_name().file_name(),
    })
}

#[test]
fn the_writer_maps_every_store_and_page_arm() {
    let mut fixture = WriterFixture::new();
    fixture.install_default();
    for (read, expected_status, code) in [
        (failed_read("read"), 503, "content_unreadable"),
        (linked_comment_read(), 409, "discussion_unreadable"),
    ] {
        fixture.ports.store = Arc::new(StoreProbe::answering_read(&fixture, Ok(read)));
        expect_refusal(fixture.write(add(id(), "body")), expected_status, code);
        fixture.assert_no_publication(&id());
    }
    fixture.ports.store = Arc::new(StoreProbe::answering_read(&fixture, Err(vanished())));
    expect_vanished(fixture.write(add(id(), "body")));
    fixture.assert_no_publication(&id());

    let mut fixture = WriterFixture::new();
    let marker = RawEntry::new(
        EntryName::Marker,
        fixture.marker_bytes(
            fixture.world.page_anchor.clone(),
            DiscussionStatus::Open,
            author(),
        ),
        EntryVersion {
            token: "raw".to_owned(),
        },
        true,
        None,
    );
    for (read, expected_status, code) in [
        (EntriesRead::Absent, 404, "discussion_not_found"),
        (
            EntriesRead::Present {
                entries: Vec::new(),
                comment_count: 0,
            },
            404,
            "discussion_not_found",
        ),
        (
            EntriesRead::Present {
                entries: vec![marker],
                comment_count: 0,
            },
            404,
            "comment_not_found",
        ),
        (linked_comment_read(), 409, "discussion_unreadable"),
        (failed_read("read"), 503, "content_unreadable"),
    ] {
        fixture.ports.store = Arc::new(StoreProbe::answering_read(&fixture, Ok(read)));
        expect_refusal(fixture.write(purge()), expected_status, code);
        fixture.assert_no_publication(&id());
    }

    for (read, expected_status, code) in [
        (ContentRead::ConfirmedAbsent, 404, "page_not_found"),
        (ContentRead::AbsenceUnknown, 503, "absence_unverified"),
    ] {
        let mut fixture = WriterFixture::new();
        fixture.ports.pages = Arc::new(move |_: &RootName, _: &PageRef| Ok(read.clone()));
        expect_refusal(
            fixture.write(start(fixture.world.page_anchor.clone(), "body")),
            expected_status,
            code,
        );
        fixture.assert_no_publication(&start_id());
    }
    let mut fixture = WriterFixture::new();
    fixture.ports.pages = Arc::new(|_: &RootName, _: &PageRef| Ok(ContentRead::RootDown));
    expect_vanished(fixture.write(start(fixture.world.page_anchor.clone(), "body")));
    fixture.assert_no_publication(&start_id());

    for (operation, cause) in [
        (StoreOperation::Create, "create"),
        (StoreOperation::Replace, "replace"),
        (StoreOperation::Purge, "purge"),
    ] {
        let mut fixture = WriterFixture::new();
        let (target, command) = match operation {
            StoreOperation::Create => {
                (start_id(), start(fixture.world.page_anchor.clone(), "body"))
            }
            StoreOperation::Replace => (id(), edit(numbered_comment(2), "edit")),
            StoreOperation::Purge => (id(), purge()),
            StoreOperation::Discard => unreachable!(),
        };
        if operation != StoreOperation::Create {
            fixture.install_default();
        }
        let mut cases = vec![
            (StoreWrite::Missing, 409, "stale_discussion"),
            (
                StoreWrite::Refused(Refused {
                    reason: "refused".to_owned(),
                }),
                422,
                "discussion_path_refused",
            ),
            (
                StoreWrite::Failed(Failed {
                    cause: "failed".to_owned(),
                    residual: false,
                }),
                503,
                "content_unreadable",
            ),
        ];
        if operation != StoreOperation::Create {
            cases.insert(
                0,
                (
                    StoreWrite::Mismatch { current: None },
                    409,
                    "stale_discussion",
                ),
            );
        }
        for (answer, expected_status, code) in cases {
            fixture.ports.store = Arc::new(StoreProbe::answering_write(
                &fixture,
                operation,
                0,
                Ok(answer),
            ));
            expect_refusal(fixture.write(command.clone()), expected_status, code);
            fixture.assert_no_publication(&target);
        }
        fixture.ports.store = Arc::new(StoreProbe::answering_write(
            &fixture,
            operation,
            0,
            Err(RootStoreError::Io(io::Error::other(cause))),
        ));
        // The service catch-all carries the original store I/O error to the transport boundary.
        let Err(ServiceError::Internal(error)) = fixture.write(command) else {
            panic!("expected the store I/O error to reach the service boundary");
        };
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().to_string(),
            cause
        );
        fixture.assert_no_publication(&target);
    }
}
