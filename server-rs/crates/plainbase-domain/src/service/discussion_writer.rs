//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionWriter.kt`.

use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use indexmap::IndexSet;
use time::OffsetDateTime;

use super::support::source_chain;
use crate::content::{ContentRead, TreePath};
use crate::discussion::{
    Anchor, Author, Comment, CommentId, CommentRecord, Decoded, DiscussionAssembly,
    DiscussionCodec, DiscussionFiles, DiscussionId, DiscussionIndex, DiscussionPageSource,
    DiscussionRead, DiscussionRecord, DiscussionRecordFields, DiscussionStatus, DiscussionStore,
    EntriesRead, EntryName, EntryPath, EntryPut, EntryVersion, FrontmatterExtras,
    MAX_COMMENT_BYTES, MAX_COMMENT_ENTRIES, MAX_MARKER_BYTES, PageRef, Quote, RawEntry,
    Reattachment, Retraction, StatusChange, StoreWrite, Tombstone, Written,
};
use crate::history::{CommitIdentity, CommitOutcome, HistoryChange, HistoryProvider};
use crate::kt;
use crate::principal::{DiscussionGrant, SubjectKey};
use crate::root::{RootName, UnavailableCause};
use crate::service::{
    CitationFactory, ContentWriteMonitor, DiscussionAction, DiscussionIdProvider, RootStoreError,
    RootUnavailable, ServiceError, synthetic_email,
};

const MAX_PAGE_DISCUSSIONS: i32 = 200;

type BoxError = Box<dyn Error + Send + Sync + 'static>;
type Histories = Arc<dyn Fn(&RootName) -> Arc<dyn HistoryProvider> + Send + Sync>;
type Hasher = Arc<dyn Fn(&[u8]) -> String + Send + Sync>;

/// A discussion mutation, as [`DiscussionWriter::write`] applies it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiscussionCommand {
    Start(Start),
    AddComment(AddComment),
    EditComment(EditComment),
    RetractComment(RetractComment),
    SetStatus(SetStatus),
    Reattach(Reattach),
    PurgeComment(PurgeComment),
}

/// Kotlin `DiscussionCommand.Start`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Start {
    pub root: RootName,
    pub actor: Author,
    pub page: PageRef,
    pub anchor: Anchor,
    pub body: String,
}

/// Kotlin `DiscussionCommand.AddComment`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AddComment {
    pub root: RootName,
    pub actor: Author,
    pub id: DiscussionId,
    pub body: String,
}

/// Kotlin `DiscussionCommand.EditComment`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EditComment {
    pub root: RootName,
    pub actor: Author,
    pub id: DiscussionId,
    pub comment_id: CommentId,
    pub body: String,
}

/// Kotlin `DiscussionCommand.RetractComment`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RetractComment {
    pub root: RootName,
    pub actor: Author,
    pub id: DiscussionId,
    pub comment_id: CommentId,
}

/// Kotlin `DiscussionCommand.SetStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SetStatus {
    pub root: RootName,
    pub actor: Author,
    pub id: DiscussionId,
    pub target: DiscussionStatus,
}

/// Kotlin `DiscussionCommand.Reattach`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reattach {
    pub root: RootName,
    pub actor: Author,
    pub id: DiscussionId,
    pub anchor: Quote,
}

/// Kotlin `DiscussionCommand.PurgeComment`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PurgeComment {
    pub root: RootName,
    pub actor: Author,
    pub id: DiscussionId,
    pub comment_id: CommentId,
}

impl DiscussionCommand {
    pub fn root(&self) -> &RootName {
        match self {
            Self::Start(command) => &command.root,
            Self::AddComment(command) => &command.root,
            Self::EditComment(command) => &command.root,
            Self::RetractComment(command) => &command.root,
            Self::SetStatus(command) => &command.root,
            Self::Reattach(command) => &command.root,
            Self::PurgeComment(command) => &command.root,
        }
    }

    pub fn actor(&self) -> &Author {
        match self {
            Self::Start(command) => &command.actor,
            Self::AddComment(command) => &command.actor,
            Self::EditComment(command) => &command.actor,
            Self::RetractComment(command) => &command.actor,
            Self::SetStatus(command) => &command.actor,
            Self::Reattach(command) => &command.actor,
            Self::PurgeComment(command) => &command.actor,
        }
    }

    /// Kotlin's extension `DiscussionCommand.action()`: the gate action that authorizes this command.
    pub fn action(&self) -> DiscussionAction {
        match self {
            Self::Start(_) => DiscussionAction::Start,
            Self::AddComment(_) => DiscussionAction::Comment,
            Self::EditComment(_) => DiscussionAction::Edit,
            Self::RetractComment(_) => DiscussionAction::Retract,
            Self::SetStatus(command) if command.target == DiscussionStatus::Resolved => {
                DiscussionAction::Resolve
            }
            Self::SetStatus(_) => DiscussionAction::Reopen,
            Self::Reattach(_) => DiscussionAction::Reattach,
            Self::PurgeComment(_) => DiscussionAction::Purge,
        }
    }
}

/// The identities a discussion grant's ownership check relied on: the comment `author` or the discussion `starter`
/// the gate matched the caller against. Kotlin defaults both to null; [`ReliedOn::default`] is that `ReliedOn()`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ReliedOn {
    pub author: Option<SubjectKey>,
    pub starter: Option<SubjectKey>,
}

/// A refused discussion request: the HTTP `status`, the wire `code`, and the authorized roots a client may retry
/// under. Kotlin defaults `candidateRoots` to empty; callers here pass it explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionRefusal {
    pub status: i32,
    pub code: String,
    pub candidate_roots: Vec<RootName>,
}

/// What a discussion write answers: the written ids and the commit, or a refusal.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiscussionWriteOutcome {
    Done {
        id: DiscussionId,
        comment_id: Option<CommentId>,
        commit: Option<String>,
    },
    Refused(DiscussionRefusal),
}

/// What [`DiscussionWriter::new`] wires together. Kotlin's constructor arguments become fields, because that many
/// positional parameters fail the `too_many_arguments` lint. Kotlin's defaulted `hasher` is
/// [`DiscussionWriter::with_hasher`].
pub struct DiscussionWriterPorts {
    /// Shared with the write pipeline: page saves and discussion writes serialize on it.
    pub monitor: Arc<ContentWriteMonitor>,
    pub store: Arc<dyn DiscussionStore>,
    pub pages: Arc<dyn DiscussionPageSource>,
    /// Kotlin `(RootName) -> HistoryProvider`. Production passes the per-root providers' lookup, which panics on an
    /// unregistered root; `commit` contains that panic as Kotlin contains the throw.
    pub histories: Histories,
    pub index: Arc<dyn DiscussionIndex>,
    pub ids: Arc<dyn DiscussionIdProvider>,
    pub clock: Arc<dyn kt::Clock>,
}

impl std::fmt::Debug for DiscussionWriterPorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscussionWriterPorts")
            .finish_non_exhaustive()
    }
}

/// Applies discussion commands to authoritative files, commits accepted changes, then republishes disk state.
pub struct DiscussionWriter {
    ports: DiscussionWriterPorts,
    hasher: Hasher,
}

impl std::fmt::Debug for DiscussionWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscussionWriter").finish_non_exhaustive()
    }
}

/// One accepted change: the history change set, and how to undo the store write if the commit is refused.
struct Mutation {
    id: DiscussionId,
    comment_id: Option<CommentId>,
    actor: Author,
    action: &'static str,
    marker_changed: bool,
    changes: Vec<HistoryChange>,
    undo: UndoPlan,
}

enum UndoPlan {
    Create(Vec<EntryName>),
    // hazard 3: Kotlin's `mapOf(name to priorBytes)` (:252, :280, :309, :341) always holds exactly one entry.
    Replace {
        name: EntryName,
        bytes: Vec<u8>,
    },
    /// Kotlin's `Purge` also carries the entry path, but the undo never reads it: it restores `stored.tombstone`.
    Purge,
}

/// The discussion a command rewrites one entry of, and who acts.
struct Target<'a> {
    root: &'a RootName,
    actor: &'a Author,
    id: &'a DiscussionId,
}

/// A narrowed read, assembled: the files and what the write needs from the raw read, or the refusal.
// hazard 11: Kotlin's `checkNotNull(loaded.refusal)` (:210, :236, :261, :288, :321) cannot fail, because a read that
// is not `Ready` carries its refusal; the enum makes that structural.
enum LoadedRead {
    Ready {
        files: Box<DiscussionFiles>,
        comment_count: i32,
        prior_bytes: Option<Vec<u8>>,
    },
    Refused(DiscussionWriteOutcome),
}

impl DiscussionWriter {
    /// A writer hashing page bytes with [`CitationFactory::content_hash`], Kotlin's default `hasher`.
    pub fn new(ports: DiscussionWriterPorts) -> Self {
        Self {
            ports,
            hasher: Arc::new(|bytes: &[u8]| CitationFactory.content_hash(bytes)),
        }
    }

    /// Replaces the page hasher, Kotlin's `hasher` argument.
    pub fn with_hasher(self, hasher: Hasher) -> Self {
        Self { hasher, ..self }
    }

    /// Applies `command` under the shared content write monitor.
    ///
    /// Under the monitor: the store's file IO, the page read (the index snapshot and the content store), the page
    /// count (the rows reader), the history commit (git's own repository lock), then the publish (the rows write lock,
    /// then the full-read permit) or `publish_failed` (the sync state, whose callback only schedules a recovery). None
    /// of these takes the monitor again, and the rows lock and permit are always taken after it, never before.
    // hazard 11: Kotlin throws `RootUnavailable` (a downed page root, a vanished store root), `AbsenceUnverified` (the
    // page source), `DiscussionReadFailed` (the page count) and anything else the store or the codec throws. The facade
    // calls this outside any catch (GuardedDiscussionFacade.kt:192, :257, :285); REST's `guarded` (RouteSupport.kt:401,
    // :411, :453) answers the first three, the StatusPages catch-all (KtorServer.kt:605) the rest as 500, and MCP's
    // `catchingDiscussionErrors` (PlainbaseMcpServer.kt:219-226) maps them the same way. Here they are `ServiceError`
    // variants, every other failure `Internal`.
    pub fn write(
        &self,
        grant: &DiscussionGrant,
        command: DiscussionCommand,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        // hazard 11: Kotlin's `require` throws IllegalArgumentException, which no caller catches (the catch-all 500
        // above). A grant for another command is a caller bug, so this panics with the same message.
        assert!(
            grant.root() == Some(command.root()) && grant.action() == command.action(),
            "discussion grant does not match command"
        );
        if grant.ownership_required() {
            let relied_on = grant.relied_on();
            let proved = match grant.action() {
                DiscussionAction::Edit | DiscussionAction::Retract => relied_on.author.is_some(),
                DiscussionAction::Resolve
                | DiscussionAction::Reopen
                | DiscussionAction::Reattach => relied_on.starter.is_some(),
                DiscussionAction::Start | DiscussionAction::Comment | DiscussionAction::Purge => {
                    true
                }
            };
            if !proved {
                return Ok(refused(503, "content_unreadable"));
            }
        }
        self.ports
            .monitor
            .with_lock(|| self.write_locked(&command, grant.relied_on()))
    }

    fn write_locked(
        &self,
        command: &DiscussionCommand,
        relied_on: &ReliedOn,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        match command {
            DiscussionCommand::Start(command) => self.start(command),
            DiscussionCommand::AddComment(command) => self.add_comment(command),
            DiscussionCommand::EditComment(command) => self.rewrite_comment(
                Target {
                    root: &command.root,
                    actor: &command.actor,
                    id: &command.id,
                },
                &command.comment_id,
                relied_on,
                "edit",
                |comment, now| CommentRecord {
                    edited_at: Some(now),
                    body: command.body.clone(),
                    ..comment.clone()
                },
            ),
            DiscussionCommand::RetractComment(command) => self.rewrite_comment(
                Target {
                    root: &command.root,
                    actor: &command.actor,
                    id: &command.id,
                },
                &command.comment_id,
                relied_on,
                "retract",
                |comment, now| CommentRecord {
                    retraction: Some(Retraction {
                        by: command.actor.actor.clone(),
                        at: now,
                    }),
                    body: format!("retracted by {}\n", command.actor.actor.label),
                    ..comment.clone()
                },
            ),
            DiscussionCommand::SetStatus(command) => self.set_status(command, relied_on),
            DiscussionCommand::Reattach(command) => self.reattach(command, relied_on),
            DiscussionCommand::PurgeComment(command) => self.purge_comment(command),
        }
    }

    fn start(&self, command: &Start) -> Result<DiscussionWriteOutcome, ServiceError> {
        let id = self.ports.ids.next_discussion();
        let comment_id = self.ports.ids.next_comment();
        let comment_name = comment_entry(&comment_id);
        let now = self.now()?;
        let page_bytes = match self.ports.pages.read(&command.root, &command.page)? {
            ContentRead::Bytes(bytes) => bytes,
            other => return page_failure(&command.root, other),
        };
        if (self.hasher)(&page_bytes) != command.anchor.content_hash() {
            return Ok(refused(409, "page_changed"));
        }
        if self
            .ports
            .index
            .page_discussion_count(&command.root, command.page.page_id)?
            >= MAX_PAGE_DISCUSSIONS
        {
            return Ok(refused(409, "page_discussion_limit"));
        }
        let comment = CommentRecord {
            id: comment_id.clone(),
            discussion_id: id.clone(),
            author: command.actor.clone(),
            created: now,
            edited_at: None,
            retraction: None,
            body: command.body.clone(),
            extras: FrontmatterExtras::NONE,
        };
        let marker = record(DiscussionRecordFields {
            id: id.clone(),
            page: command.page.clone(),
            status: DiscussionStatus::Open,
            created: now,
            started_by: command.actor.clone(),
            status_change: None,
            anchor: command.anchor.clone(),
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })?;
        let comment_bytes = encode_comment_record(&comment)?;
        let marker_bytes = encode_discussion_record(&marker)?;
        if comment_bytes.len() > MAX_COMMENT_BYTES || marker_bytes.len() > MAX_MARKER_BYTES {
            return Ok(refused(422, "discussion_too_large"));
        }
        let mutation = Mutation {
            id: id.clone(),
            comment_id: Some(comment_id),
            actor: command.actor.clone(),
            action: "start",
            marker_changed: true,
            changes: vec![
                put(&id, &comment_name, &comment_bytes),
                put(&id, &EntryName::Marker, &marker_bytes),
            ],
            undo: UndoPlan::Create(vec![EntryName::Marker, comment_name.clone()]),
        };
        let write = self.ports.store.create_files(
            &command.root,
            &id,
            vec![
                EntryPut {
                    name: comment_name,
                    bytes: comment_bytes,
                },
                EntryPut {
                    name: EntryName::Marker,
                    bytes: marker_bytes,
                },
            ],
        )?;
        self.persist(&command.root, mutation, write)
    }

    fn add_comment(&self, command: &AddComment) -> Result<DiscussionWriteOutcome, ServiceError> {
        let id = &command.id;
        let (files, comment_count) =
            match self.load(&command.root, id, IndexSet::from([EntryName::Marker]), None)? {
                LoadedRead::Ready {
                    files,
                    comment_count,
                    ..
                } => (files, comment_count),
                LoadedRead::Refused(refusal) => return Ok(refusal),
            };
        if files.marker.value.fields().status == DiscussionStatus::Resolved {
            return Ok(refused(409, "discussion_resolved"));
        }
        // Kotlin compares two `Int`s; a negative count is below the cap there too.
        if usize::try_from(comment_count).is_ok_and(|count| count >= MAX_COMMENT_ENTRIES) {
            return Ok(refused(409, "discussion_full"));
        }
        let comment_id = self.ports.ids.next_comment();
        let name = comment_entry(&comment_id);
        let bytes = encode_comment_record(&CommentRecord {
            id: comment_id.clone(),
            discussion_id: id.clone(),
            author: command.actor.clone(),
            created: self.now()?,
            edited_at: None,
            retraction: None,
            body: command.body.clone(),
            extras: FrontmatterExtras::NONE,
        })?;
        if bytes.len() > MAX_COMMENT_BYTES {
            return Ok(refused(422, "discussion_too_large"));
        }
        let mutation = Mutation {
            id: id.clone(),
            comment_id: Some(comment_id),
            actor: command.actor.clone(),
            action: "comment",
            marker_changed: false,
            changes: vec![put(id, &name, &bytes)],
            undo: UndoPlan::Create(vec![name.clone()]),
        };
        let write =
            self.ports
                .store
                .create_files(&command.root, id, vec![EntryPut { name, bytes }])?;
        self.persist(&command.root, mutation, write)
    }

    /// Kotlin's `editComment` and `retractComment`, which differ only in the rewritten record and the action.
    fn rewrite_comment(
        &self,
        target: Target<'_>,
        comment_id: &CommentId,
        relied_on: &ReliedOn,
        action: &'static str,
        rewrite: impl FnOnce(&CommentRecord, OffsetDateTime) -> CommentRecord,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let Target { root, actor, id } = target;
        let name = comment_entry(comment_id);
        let only = IndexSet::from([EntryName::Marker, name.clone()]);
        let (files, prior_bytes) = match self.load(root, id, only, Some(&name))? {
            LoadedRead::Ready {
                files, prior_bytes, ..
            } => (files, prior_bytes),
            LoadedRead::Refused(refusal) => return Ok(refusal),
        };
        let Some(comment) = files.comments.iter().find(|comment| comment.name == name) else {
            return Ok(refused(404, "comment_not_found"));
        };
        if let Some(refusal) =
            check_relied(relied_on, &files.marker.value, Some(&comment.value), true)
        {
            return Ok(refusal);
        }
        if comment.value.retraction.is_some() {
            return Ok(refused(409, "comment_retracted"));
        }
        // hazard 11: Kotlin's `error()` marks a bug: `load` retains the target's bytes whenever the read had it. It
        // stays a panic with the same message.
        let prior_bytes =
            prior_bytes.expect("the narrowed read did not retain the target comment's bytes");
        let bytes = encode_comment_record(&rewrite(&comment.value, self.now()?))?;
        if bytes.len() > MAX_COMMENT_BYTES {
            return Ok(refused(422, "discussion_too_large"));
        }
        let mutation = Mutation {
            id: id.clone(),
            comment_id: Some(comment_id.clone()),
            actor: actor.clone(),
            action,
            marker_changed: false,
            changes: vec![put(id, &name, &bytes)],
            undo: UndoPlan::Replace {
                name: name.clone(),
                bytes: prior_bytes,
            },
        };
        let entry = EntryPath {
            id: id.clone(),
            name,
        };
        let write = self
            .ports
            .store
            .replace(root, &entry, &comment.version, &bytes)?;
        self.persist(root, mutation, write)
    }

    fn set_status(
        &self,
        command: &SetStatus,
        relied_on: &ReliedOn,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let only = IndexSet::from([EntryName::Marker]);
        let (marker, prior_bytes) =
            match self.load(&command.root, &command.id, only, Some(&EntryName::Marker))? {
                LoadedRead::Ready {
                    files, prior_bytes, ..
                } => (files.marker, prior_bytes),
                LoadedRead::Refused(refusal) => return Ok(refusal),
            };
        if let Some(refusal) = check_relied(relied_on, &marker.value, None, false) {
            return Ok(refusal);
        }
        let status = marker.value.fields().status;
        if command.target == DiscussionStatus::Resolved && status == DiscussionStatus::Resolved {
            return Ok(refused(409, "already_resolved"));
        }
        if command.target == DiscussionStatus::Open && status == DiscussionStatus::Open {
            return Ok(refused(409, "already_open"));
        }
        // hazard 11: as in `rewrite_comment`.
        let prior_bytes =
            prior_bytes.expect("the narrowed read did not retain the target marker's bytes");
        let next = record(DiscussionRecordFields {
            status: command.target,
            status_change: Some(StatusChange {
                by: command.actor.actor.clone(),
                at: self.now()?,
            }),
            ..marker.value.fields().clone()
        })?;
        let action = if command.target == DiscussionStatus::Resolved {
            "resolve"
        } else {
            "reopen"
        };
        let target = Target {
            root: &command.root,
            actor: &command.actor,
            id: &command.id,
        };
        self.replace_marker(target, action, &marker.version, &next, prior_bytes)
    }

    fn reattach(
        &self,
        command: &Reattach,
        relied_on: &ReliedOn,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let only = IndexSet::from([EntryName::Marker]);
        let (marker, prior_bytes) =
            match self.load(&command.root, &command.id, only, Some(&EntryName::Marker))? {
                LoadedRead::Ready {
                    files, prior_bytes, ..
                } => (files.marker, prior_bytes),
                LoadedRead::Refused(refusal) => return Ok(refusal),
            };
        if let Some(refusal) = check_relied(relied_on, &marker.value, None, false) {
            return Ok(refusal);
        }
        let fields = marker.value.fields();
        if fields.status == DiscussionStatus::Resolved {
            return Ok(refused(409, "discussion_resolved"));
        }
        if matches!(fields.anchor, Anchor::Page { .. }) {
            return Ok(refused(422, "reattach_page_level"));
        }
        let page_bytes = match self.ports.pages.read(&command.root, &fields.page)? {
            ContentRead::Bytes(bytes) => bytes,
            other => return page_failure(&command.root, other),
        };
        if (self.hasher)(&page_bytes) != command.anchor.content_hash {
            return Ok(refused(409, "page_changed"));
        }
        // hazard 11: as in `rewrite_comment`.
        let prior_bytes =
            prior_bytes.expect("the narrowed read did not retain the target marker's bytes");
        let next = record(DiscussionRecordFields {
            reattachment: Some(Reattachment {
                by: command.actor.actor.clone(),
                at: self.now()?,
                anchor: command.anchor.clone(),
            }),
            ..fields.clone()
        })?;
        let target = Target {
            root: &command.root,
            actor: &command.actor,
            id: &command.id,
        };
        self.replace_marker(target, "reattach", &marker.version, &next, prior_bytes)
    }

    /// The tail `set_status` and `reattach` share: encode, check the cap, replace the marker and commit.
    fn replace_marker(
        &self,
        target: Target<'_>,
        action: &'static str,
        version: &EntryVersion,
        next: &DiscussionRecord,
        prior_bytes: Vec<u8>,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let Target { root, actor, id } = target;
        let bytes = encode_discussion_record(next)?;
        if bytes.len() > MAX_MARKER_BYTES {
            return Ok(refused(422, "discussion_too_large"));
        }
        let mutation = Mutation {
            id: id.clone(),
            comment_id: None,
            actor: actor.clone(),
            action,
            marker_changed: true,
            changes: vec![put(id, &EntryName::Marker, &bytes)],
            undo: UndoPlan::Replace {
                name: EntryName::Marker,
                bytes: prior_bytes,
            },
        };
        let entry = EntryPath {
            id: id.clone(),
            name: EntryName::Marker,
        };
        let write = self.ports.store.replace(root, &entry, version, &bytes)?;
        self.persist(root, mutation, write)
    }

    fn purge_comment(
        &self,
        command: &PurgeComment,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let id = &command.id;
        let name = comment_entry(&command.comment_id);
        // hazard 3: Kotlin's `setOf` keeps insertion order; the store only tests membership.
        let only = IndexSet::from([EntryName::Marker, name.clone()]);
        let mut entries = match self.ports.store.read(&command.root, id, Some(&only))? {
            EntriesRead::Absent => return Ok(refused(404, "discussion_not_found")),
            EntriesRead::Failed { cause } => {
                tracing::warn!(
                    "discussion read failed for root {}, discussion {}: {cause}",
                    command.root.value(),
                    id.value()
                );
                return Ok(refused(503, "content_unreadable"));
            }
            EntriesRead::Symlinked(_) | EntriesRead::TooMany(_) => {
                return Ok(refused(409, "discussion_unreadable"));
            }
            EntriesRead::Present { entries, .. } => entries,
        };
        // A purge needs the marker file to exist but never decodes it, so an unreadable marker cannot block it.
        // hazard 1: the `take` calls (:368, :370, :392) hand over an entry's bytes; no string is indexed.
        let Some(marker) = entries
            .iter_mut()
            .find(|entry| entry.name == EntryName::Marker)
        else {
            return Ok(refused(404, "discussion_not_found"));
        };
        marker.take();
        let Some(target) = entries.iter_mut().find(|entry| entry.name == name) else {
            return Ok(refused(404, "comment_not_found"));
        };
        target.take();
        let mutation = Mutation {
            id: id.clone(),
            comment_id: Some(command.comment_id.clone()),
            actor: command.actor.clone(),
            action: "purge",
            marker_changed: false,
            changes: vec![HistoryChange::Delete {
                path: entry_path(id, &name),
            }],
            undo: UndoPlan::Purge,
        };
        let entry = EntryPath {
            id: id.clone(),
            name,
        };
        let write = self
            .ports
            .store
            .purge(&command.root, &entry, &target.version)?;
        self.persist(&command.root, mutation, write)
    }

    // hazard 3: `only` is Kotlin's `setOf(..)`, whose insertion order the store never observes (it tests membership).
    fn load(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: IndexSet<EntryName>,
        undo_name: Option<&EntryName>,
    ) -> Result<LoadedRead, ServiceError> {
        let mut read = self.ports.store.read(root, id, Some(&only))?;
        let EntriesRead::Present {
            entries,
            comment_count,
        } = &mut read
        else {
            return Ok(loaded_read(root, id, assemble(id, &mut read), 0, None));
        };
        let comment_count = *comment_count;
        // hazard 13: Kotlin rebuilds only the entry that is `===` the one `firstOrNull` found (:398), never a later
        // entry with the same name. The position of that first match is that identity.
        let prior_bytes = undo_name
            .and_then(|name| entries.iter().position(|entry| &entry.name == name))
            .map(|at| {
                let undo_entry = &mut entries[at];
                let bytes = undo_entry.take();
                *undo_entry = RawEntry::new(
                    undo_entry.name.clone(),
                    bytes.clone(),
                    undo_entry.version.clone(),
                    undo_entry.complete,
                    undo_entry.failure_detail.clone(),
                );
                bytes
            });
        Ok(loaded_read(
            root,
            id,
            assemble(id, &mut read),
            comment_count,
            prior_bytes,
        ))
    }

    fn persist(
        &self,
        root: &RootName,
        mutation: Mutation,
        write: StoreWrite,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        match write {
            StoreWrite::Written(stored) => self.commit(root, mutation, stored),
            StoreWrite::Exists => Err(ServiceError::Internal(
                format!("discussion id already exists: {}", mutation.id.value()).into(),
            )),
            StoreWrite::Missing | StoreWrite::Mismatch { .. } => {
                Ok(refused(409, "stale_discussion"))
            }
            StoreWrite::Refused(_) => Ok(refused(422, "discussion_path_refused")),
            StoreWrite::Failed(failed) => {
                let result = refused(503, "content_unreadable");
                if failed.residual {
                    tracing::error!(
                        "store residual for root {}, discussion {}: {}",
                        root.value(),
                        mutation.id.value(),
                        failed.cause
                    );
                    self.publish_current(root, &mutation.id, mutation.marker_changed, result)
                } else {
                    tracing::warn!(
                        "discussion store write failed for root {}, discussion {}: {}",
                        root.value(),
                        mutation.id.value(),
                        failed.cause
                    );
                    Ok(result)
                }
            }
        }
    }

    fn commit(
        &self,
        root: &RootName,
        mutation: Mutation,
        stored: Written,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let actor = &mutation.actor.actor;
        let identity = CommitIdentity {
            name: actor.label.clone(),
            email: synthetic_email(actor.subject.issuer(), actor.subject.id()),
        };
        let message = format!("discussion: {} {}", mutation.action, mutation.id.value());
        // hazard 11: Kotlin's two `catch (failure: Exception)` (:475, :489) turn any failure into an outcome: a failed
        // provider lookup was never committed, a failed commit call may have landed. A panic stands for the Kotlin
        // RuntimeException, so each call runs under `catch_unwind`; the commit call's `Err` is Unknown too. Kotlin's
        // `checkNotNull(historyProvider)` (:483) cannot fail and has no counterpart.
        let commit_outcome = match contained(|| (self.ports.histories)(root)) {
            Err(failure) => CommitOutcome::NotCommitted { cause: failure },
            Ok(history) => match contained(|| {
                history.commit_changes(&mutation.changes, &message, &identity, &identity)
            }) {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(failure)) => CommitOutcome::Unknown {
                    cause: Box::new(failure),
                },
                Err(failure) => CommitOutcome::Unknown { cause: failure },
            },
        };
        // hazard 11: Kotlin's typed `catch (failure: RootUnavailable)` (:517-520) reports it to the index and rethrows
        // it; only the discard and the undo can raise it, and each contains every other failure, a panic included,
        // itself. Kotlin catches nothing else here, so there is no unwind catch around this block.
        let outcome = match self.settle(root, &mutation, &stored, &commit_outcome) {
            Ok(outcome) => outcome,
            Err(unavailable) => {
                self.ports.index.publish_failed(root, &unavailable);
                return Err(unavailable.into());
            }
        };
        let marker_changed =
            mutation.marker_changed || matches!(commit_outcome, CommitOutcome::NotCommitted { .. });
        self.publish_current(root, &mutation.id, marker_changed, outcome)
    }

    /// The commit outcome's consequence for the files on disk, and the write's result.
    fn settle(
        &self,
        root: &RootName,
        mutation: &Mutation,
        stored: &Written,
        commit_outcome: &CommitOutcome,
    ) -> Result<DiscussionWriteOutcome, RootUnavailable> {
        Ok(match commit_outcome {
            CommitOutcome::Committed { sha, .. } => {
                if let Some(tombstone) = &stored.tombstone {
                    self.discard_after_commit(root, &mutation.id, tombstone)?;
                }
                DiscussionWriteOutcome::Done {
                    id: mutation.id.clone(),
                    comment_id: mutation.comment_id.clone(),
                    commit: sha.clone(),
                }
            }
            // The commit may have landed, so the files stay as they are; the write answers that it is uncertain.
            CommitOutcome::Unknown { cause } => {
                tracing::warn!(
                    error = %source_chain(&**cause),
                    "commit outcome for discussion {} is unknown",
                    mutation.id.value()
                );
                refused(503, "discussion_commit_uncertain")
            }
            CommitOutcome::NotCommitted { cause } => {
                match self.undo(root, mutation, stored)? {
                    Some(failure) => tracing::error!(
                        error = %source_chain(&*failure),
                        "undo of {} failed; files left uncommitted",
                        mutation.id.value()
                    ),
                    None => tracing::warn!(
                        error = %source_chain(&**cause),
                        "discussion commit failed for root {}, discussion {}; changes were undone",
                        root.value(),
                        mutation.id.value()
                    ),
                }
                refused(503, "discussion_commit_failed")
            }
        })
    }

    // hazard 11: Kotlin rethrows `RootUnavailable` (:537-538) and contains every other exception as a warning (:539-540),
    // so a failed discard never changes the committed result. Here the store's `Unavailable` is returned, its other
    // errors and a panic (under `catch_unwind`) are logged.
    fn discard_after_commit(
        &self,
        root: &RootName,
        id: &DiscussionId,
        tombstone: &Tombstone,
    ) -> Result<(), RootUnavailable> {
        let failure: BoxError = match contained(|| self.ports.store.discard(root, tombstone)) {
            Ok(Ok(StoreWrite::Written(_))) => return Ok(()),
            Ok(Ok(result)) => {
                tracing::warn!(
                    "purged discussion comment {} remains as a tombstone for {}: {}",
                    tombstone.entry.name.file_name(),
                    id.value(),
                    kotlin_text(Some(&result))
                );
                return Ok(());
            }
            Ok(Err(RootStoreError::Unavailable(unavailable))) => return Err(unavailable),
            Ok(Err(failure)) => Box::new(failure),
            Err(failure) => failure,
        };
        tracing::warn!(
            error = %source_chain(&*failure),
            "purged discussion comment remains as a tombstone for {}",
            id.value()
        );
        Ok(())
    }

    /// Reverts the store write of a commit that was refused. `Ok(Some(..))` is the failure that left files uncommitted.
    // hazard 11: Kotlin rethrows `RootUnavailable` (:573-574) and returns every other exception as the failure
    // (:575-576). Here the store's `Unavailable` is the `Err`, and its other errors and a panic (under `catch_unwind`)
    // are the failure.
    fn undo(
        &self,
        root: &RootName,
        mutation: &Mutation,
        stored: &Written,
    ) -> Result<Option<BoxError>, RootUnavailable> {
        match contained(|| self.undo_steps(root, mutation, stored)) {
            Ok(Ok(failure)) => Ok(failure),
            Ok(Err(RootStoreError::Unavailable(unavailable))) => Err(unavailable),
            Ok(Err(failure)) => Ok(Some(Box::new(failure))),
            Err(failure) => Ok(Some(failure)),
        }
    }

    fn undo_steps(
        &self,
        root: &RootName,
        mutation: &Mutation,
        stored: &Written,
    ) -> Result<Option<BoxError>, RootStoreError> {
        let store = &self.ports.store;
        let entry = |name: &EntryName| EntryPath {
            id: mutation.id.clone(),
            name: name.clone(),
        };
        let mut failed_write: Option<StoreWrite> = None;
        // Kotlin's `all { .. }` stops at the first step that fails.
        let success = match &mutation.undo {
            UndoPlan::Create(names) => {
                let mut success = true;
                for name in names {
                    let Some(version) = stored.versions.get(name) else {
                        success = false;
                        break;
                    };
                    let purge = store.purge(root, &entry(name), version)?;
                    let StoreWrite::Written(Written {
                        tombstone: Some(tombstone),
                        ..
                    }) = &purge
                    else {
                        failed_write = Some(purge);
                        success = false;
                        break;
                    };
                    let discarded = store.discard(root, tombstone)?;
                    if !matches!(discarded, StoreWrite::Written(_)) {
                        failed_write = Some(discarded);
                        success = false;
                        break;
                    }
                }
                success
            }
            UndoPlan::Replace { name, bytes } => match stored.versions.get(name) {
                None => false,
                Some(version) => {
                    let replaced = store.replace(root, &entry(name), version, bytes)?;
                    let written = matches!(replaced, StoreWrite::Written(_));
                    if !written {
                        failed_write = Some(replaced);
                    }
                    written
                }
            },
            UndoPlan::Purge => {
                let Some(tombstone) = &stored.tombstone else {
                    return Ok(Some("purge undo has no tombstone".into()));
                };
                let restored = store.restore(root, tombstone)?;
                let written = matches!(restored, StoreWrite::Written(_));
                if !written {
                    failed_write = Some(restored);
                }
                written
            }
        };
        Ok((!success).then(|| {
            format!(
                "store undo did not complete: {}",
                kotlin_text(failed_write.as_ref())
            )
            .into()
        }))
    }

    /// Republishes what the files now hold, whatever the write did, and returns `result` unchanged.
    // hazard 11: Kotlin reports every publish failure to the index (:595-603) and rethrows only `RootUnavailable`
    // (:595-597); the rest never changes the result. Here the store's `Unavailable` is the one `Err`; the publish's
    // other errors and a panic (under `catch_unwind`) are reported and contained.
    fn publish_current(
        &self,
        root: &RootName,
        id: &DiscussionId,
        marker_changed: bool,
        result: DiscussionWriteOutcome,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let index = &self.ports.index;
        let published = contained(|| {
            index.publish(root, id, marker_changed, &mut || {
                let read = self.ports.store.read(root, id, None);
                if let Ok(EntriesRead::Failed { cause }) = &read {
                    tracing::warn!(
                        "discussion pre-publish read failed for root {}, discussion {}: {cause}",
                        root.value(),
                        id.value()
                    );
                }
                read
            })
        });
        match published {
            Ok(Ok(())) => {}
            Ok(Err(RootStoreError::Unavailable(unavailable))) => {
                index.publish_failed(root, &unavailable);
                return Err(unavailable.into());
            }
            Ok(Err(failure)) => index.publish_failed(root, &failure),
            Err(failure) => index.publish_failed(root, &*failure),
        }
        Ok(result)
    }

    /// The clock's instant in whole milliseconds, as Kotlin's `Instant.fromEpochMilliseconds(toEpochMilliseconds())`.
    /// The codec writes milliseconds, so a finer instant would fail the read-back check in `encode_*`.
    fn now(&self) -> Result<OffsetDateTime, ServiceError> {
        // Kotlin's `toEpochMilliseconds` floors: an instant's nanoseconds of the second are never negative.
        let millis = self
            .ports
            .clock
            .now()
            .unix_timestamp_nanos()
            .div_euclid(1_000_000);
        OffsetDateTime::from_unix_timestamp_nanos(millis * 1_000_000)
            .map_err(|failure| ServiceError::Internal(Box::new(failure)))
    }
}

fn loaded_read(
    root: &RootName,
    id: &DiscussionId,
    read: DiscussionRead,
    comment_count: i32,
    prior_bytes: Option<Vec<u8>>,
) -> LoadedRead {
    match read {
        DiscussionRead::Absent | DiscussionRead::Incomplete { .. } => {
            LoadedRead::Refused(refused(404, "discussion_not_found"))
        }
        DiscussionRead::Unreadable(_) => LoadedRead::Refused(refused(409, "discussion_unreadable")),
        DiscussionRead::Failed { cause } => {
            tracing::warn!(
                "discussion read failed for root {}, discussion {}: {cause}",
                root.value(),
                id.value()
            );
            LoadedRead::Refused(refused(503, "content_unreadable"))
        }
        DiscussionRead::Ok { files } => LoadedRead::Ready {
            files,
            comment_count,
            prior_bytes,
        },
    }
}

/// Kotlin's `DiscussionAssembly.assemble(id, read)`, keeping every comment.
fn assemble(id: &DiscussionId, read: &mut EntriesRead) -> DiscussionRead {
    DiscussionAssembly::assemble(id, read, &|_| true, &mut |_| {})
}

fn check_relied(
    relied_on: &ReliedOn,
    marker: &DiscussionRecord,
    comment: Option<&CommentRecord>,
    check_author: bool,
) -> Option<DiscussionWriteOutcome> {
    if let Some(author) = &relied_on.author
        && check_author
        && comment.map(|comment| &comment.author.actor.subject) != Some(author)
    {
        return Some(refused(409, "discussion_changed"));
    }
    if let Some(starter) = &relied_on.starter
        && starter != &marker.fields().started_by.actor.subject
    {
        return Some(refused(409, "discussion_changed"));
    }
    None
}

fn page_failure(
    root: &RootName,
    read: ContentRead,
) -> Result<DiscussionWriteOutcome, ServiceError> {
    match read {
        ContentRead::ConfirmedAbsent => Ok(refused(404, "page_not_found")),
        ContentRead::AbsenceUnknown => Ok(refused(503, "absence_unverified")),
        // hazard 11: Kotlin throws `RootUnavailable` before any write, outside every catch; it leaves `write` as the
        // trait's note says (503 `root_unavailable`).
        ContentRead::RootDown => Err(RootUnavailable {
            root: root.clone(),
            reason: UnavailableCause::Vanished,
        }
        .into()),
        // hazard 11: Kotlin's `error()` marks a bug: the callers pass every arm but `Bytes`.
        ContentRead::Bytes(_) => panic!("page bytes were read twice"),
    }
}

/// Kotlin re-runs the record's `init` on construction and `copy`. No write can fail it (only a page anchor with a
/// reattachment does, and `reattach` refuses page anchors first), but Kotlin would answer it as an internal error.
fn record(fields: DiscussionRecordFields) -> Result<DiscussionRecord, ServiceError> {
    DiscussionRecord::new(fields).map_err(|failure| ServiceError::Internal(Box::new(failure)))
}

// hazard 11: Kotlin throws IllegalArgumentException from the codec's `require`s and from the read-back `require`
// (:613); no caller catches either (the catch-all 500 on `write`). They depend on the request's text (extras, an
// anchor commit, an offset), so they are `Internal`, not a panic.
fn encode_discussion_record(record: &DiscussionRecord) -> Result<Vec<u8>, ServiceError> {
    let bytes = DiscussionCodec::encode_discussion(record)
        .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
    if bytes.len() <= MAX_MARKER_BYTES
        && !matches!(DiscussionCodec::decode_discussion(&bytes), Decoded::Ok(decoded) if &decoded == record)
    {
        return Err(ServiceError::Internal(
            "encoded discussion record cannot be read back".into(),
        ));
    }
    Ok(bytes)
}

// hazard 11: as `encode_discussion_record`, the read-back `require` at :624.
fn encode_comment_record(record: &CommentRecord) -> Result<Vec<u8>, ServiceError> {
    let bytes = DiscussionCodec::encode_comment(record)
        .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
    if bytes.len() <= MAX_COMMENT_BYTES
        && !matches!(DiscussionCodec::decode_comment(&bytes), Decoded::Ok(decoded) if &decoded == record)
    {
        return Err(ServiceError::Internal(
            "encoded comment record cannot be read back".into(),
        ));
    }
    Ok(bytes)
}

fn comment_entry(id: &CommentId) -> EntryName {
    EntryName::Comment(Comment { id: id.clone() })
}

fn put(id: &DiscussionId, name: &EntryName, bytes: &[u8]) -> HistoryChange {
    HistoryChange::Put {
        path: entry_path(id, name),
        bytes: bytes.to_vec(),
    }
}

fn entry_path(id: &DiscussionId, name: &EntryName) -> TreePath {
    // hazard 11: Kotlin's `TreePath.require` throws only for an invalid path. A canonical id and an entry file name
    // always make a valid one.
    TreePath::require(&format!(
        ".plainbase/discussions/{}/{}",
        id.value(),
        name.file_name()
    ))
    .expect("a discussion entry path is a valid tree path")
}

fn refused(status: i32, code: &str) -> DiscussionWriteOutcome {
    DiscussionWriteOutcome::Refused(DiscussionRefusal {
        status,
        code: code.to_owned(),
        candidate_roots: Vec::new(),
    })
}

/// Runs `body`, turning a panic into an error carrying the panic's text. A Kotlin `catch (failure: Exception)` also
/// takes a bug-class RuntimeException, which a panic stands for.
fn contained<T>(body: impl FnOnce() -> T) -> Result<T, BoxError> {
    catch_unwind(AssertUnwindSafe(body)).map_err(|payload| {
        let text = super::support::panic_text(&*payload, "a panic without a message");
        text.into()
    })
}

/// Kotlin's data-class `toString` of a store answer (`null` for none), which the discard and undo messages interpolate.
// hazard 13: the text is the compiler-generated `toString` of Kotlin's data classes and data objects, written out here.
fn kotlin_text(write: Option<&StoreWrite>) -> String {
    let version = |version: &EntryVersion| format!("EntryVersion(token={})", version.token);
    let name = |name: &EntryName| match name {
        EntryName::Marker => "Marker".to_owned(),
        EntryName::Comment(comment) => format!("Comment(id={})", comment.id.value()),
    };
    match write {
        None => "null".to_owned(),
        Some(StoreWrite::Exists) => "Exists".to_owned(),
        Some(StoreWrite::Missing) => "Missing".to_owned(),
        Some(StoreWrite::Mismatch { current }) => format!(
            "Mismatch(current={})",
            current.as_ref().map_or_else(|| "null".to_owned(), version)
        ),
        Some(StoreWrite::Refused(refused)) => format!("Refused(reason={})", refused.reason),
        Some(StoreWrite::Failed(failed)) => {
            format!(
                "Failed(cause={}, residual={})",
                failed.cause, failed.residual
            )
        }
        // hazard 3: Kotlin's map renders in the store's insertion order, which `IndexMap` keeps.
        Some(StoreWrite::Written(written)) => {
            let versions: Vec<String> = written
                .versions
                .iter()
                .map(|(entry, token)| format!("{}={}", name(entry), version(token)))
                .collect();
            let tombstone = written.tombstone.as_ref().map_or_else(
                || "null".to_owned(),
                |tombstone| {
                    format!(
                        "Tombstone(entry=EntryPath(id={}, name={}), fileName={})",
                        tombstone.entry.id.value(),
                        name(&tombstone.entry.name),
                        tombstone.file_name
                    )
                },
            );
            format!(
                "Written(versions={{{}}}, tombstone={tombstone})",
                versions.join(", ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io;
    use std::ops::ControlFlow;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Barrier, Mutex};
    use std::thread;
    use std::time::Duration;

    use indexmap::{IndexMap, IndexSet};
    use time::{Date, Month, PrimitiveDateTime, Time};

    use super::*;
    use crate::discussion::{
        Actor, AnchorSelection, AuthorKind, BootTombstone, CollectionVisit,
        DiscussionReadUnreadable, Entry, EntryListing, Failed, HeadingPath, QuoteCapture,
        QuoteCaptureFields, Refused, Stamp, Symlinked, TooMany, UnreadableReason,
    };
    use crate::history::{Commit, FileDiff, HistoryError};
    use crate::page::PageId;
    use crate::principal::discussion_grant_for_tests;
    use crate::service::{AbsenceUnverified, GrantMint};

    // The Rust-only tests below drive the writer over fakes of its ports. Their inputs follow DiscussionWriterTest's
    // fixture (`WriterFixture`), whose own tests need the filesystem store (`ledger/domain/service.md`).

    const PAGE_BYTES: &[u8] = b"# Setup\n\nRun make.\n";

    fn root() -> RootName {
        RootName::PRIMARY
    }

    fn id() -> DiscussionId {
        DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap()
    }

    fn start_id() -> DiscussionId {
        DiscussionId::require("01900000-0000-7000-8000-000000000101").unwrap()
    }

    fn comment_id() -> CommentId {
        CommentId::require("01900000-0000-7000-8000-000000000002").unwrap()
    }

    fn numbered_comment(number: u32) -> CommentId {
        CommentId::require(&format!("01900000-0000-7000-8000-{number:012}")).unwrap()
    }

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

    /// Kotlin's `WRITER_NOW`, `2026-09-25T12:34:56.789123Z`: finer than a millisecond on purpose.
    fn writer_now() -> OffsetDateTime {
        let date = Date::from_calendar_date(2026, Month::September, 25).unwrap();
        PrimitiveDateTime::new(date, Time::from_hms_micro(12, 34, 56, 789_123).unwrap())
            .assume_utc()
    }

    fn writer_now_millis() -> OffsetDateTime {
        let date = Date::from_calendar_date(2026, Month::September, 25).unwrap();
        PrimitiveDateTime::new(date, Time::from_hms_milli(12, 34, 56, 789).unwrap()).assume_utc()
    }

    fn page_hash() -> String {
        CitationFactory.content_hash(PAGE_BYTES)
    }

    fn page_anchor() -> Anchor {
        Anchor::Page {
            content_hash: page_hash(),
            commit: None,
        }
    }

    fn quote_with(commit: Option<&str>, heading_path: HeadingPath) -> Quote {
        Quote {
            content_hash: page_hash(),
            commit: commit.map(str::to_owned),
            capture: QuoteCapture::new(QuoteCaptureFields {
                quote: "x".to_owned(),
                prefix: String::new(),
                suffix: String::new(),
                byte_start: 0,
                byte_end: 1,
                body_start: 0,
                line: 1,
                selection: AnchorSelection::Narrowed,
                heading_path,
            })
            .unwrap(),
        }
    }

    fn quote_anchor() -> Quote {
        quote_with(None, HeadingPath::EMPTY)
    }

    fn vanished() -> RootUnavailable {
        RootUnavailable {
            root: root(),
            reason: UnavailableCause::Vanished,
        }
    }

    fn comment_record(author: Author) -> CommentRecord {
        CommentRecord {
            id: comment_id(),
            discussion_id: id(),
            author,
            created: writer_now(),
            edited_at: None,
            retraction: None,
            body: "hello\n".to_owned(),
            extras: FrontmatterExtras::NONE,
        }
    }

    fn marker_record(
        anchor: Anchor,
        status: DiscussionStatus,
        starter: Author,
    ) -> DiscussionRecord {
        DiscussionRecord::new(DiscussionRecordFields {
            id: id(),
            page: page(),
            status,
            created: writer_now(),
            started_by: starter,
            status_change: None,
            anchor,
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap()
    }

    fn marker_bytes(marker: &DiscussionRecord) -> Vec<u8> {
        DiscussionCodec::encode_discussion(marker).unwrap()
    }

    fn comment_bytes(comment: &CommentRecord) -> Vec<u8> {
        DiscussionCodec::encode_comment(comment).unwrap()
    }

    fn raw(name: EntryName, bytes: Vec<u8>) -> RawEntry {
        RawEntry::new(
            name,
            bytes,
            EntryVersion {
                token: "raw".to_owned(),
            },
            true,
            None,
        )
    }

    fn written(names: &[EntryName], tombstone: Option<Tombstone>) -> StoreWrite {
        let versions = names
            .iter()
            .map(|name| {
                let version = EntryVersion {
                    token: "v1".to_owned(),
                };
                (name.clone(), version)
            })
            .collect();
        StoreWrite::Written(Written {
            versions,
            tombstone,
        })
    }

    type ReadAnswer = Box<dyn FnOnce() -> Result<EntriesRead, RootStoreError> + Send>;
    type WriteAnswer = Box<dyn FnOnce() -> Result<StoreWrite, RootStoreError> + Send>;
    type Files = Vec<(EntryName, Vec<u8>)>;

    /// A discussion store in memory: `create_files` keeps the files and `read` returns them, narrowed by `only`; every
    /// other write succeeds without changing them. A scripted answer replaces the next call of its operation, and
    /// every call is logged. `stamp`, `visit` and the boot calls fail the test.
    #[derive(Default)]
    struct FakeStore {
        files: Mutex<IndexMap<DiscussionId, Files>>,
        reads: Mutex<VecDeque<ReadAnswer>>,
        writes: Mutex<IndexMap<&'static str, VecDeque<WriteAnswer>>>,
        calls: Mutex<Vec<&'static str>>,
        replaced: Mutex<Vec<Vec<u8>>>,
    }

    impl FakeStore {
        fn install(&self, id: &DiscussionId, entries: Vec<(EntryName, Vec<u8>)>) {
            self.files.lock().unwrap().insert(id.clone(), entries);
        }

        fn install_discussion(&self, marker: &DiscussionRecord, comments: &[CommentRecord]) {
            let mut entries = vec![(EntryName::Marker, marker_bytes(marker))];
            entries.extend(
                comments
                    .iter()
                    .map(|comment| (comment_entry(&comment.id), comment_bytes(comment))),
            );
            self.install(&marker.fields().id, entries);
        }

        fn answer_read(
            &self,
            answer: impl FnOnce() -> Result<EntriesRead, RootStoreError> + Send + 'static,
        ) {
            self.reads.lock().unwrap().push_back(Box::new(answer));
        }

        fn answer(
            &self,
            operation: &'static str,
            answer: impl FnOnce() -> Result<StoreWrite, RootStoreError> + Send + 'static,
        ) {
            self.writes
                .lock()
                .unwrap()
                .entry(operation)
                .or_default()
                .push_back(Box::new(answer));
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }

        fn replaced(&self) -> Vec<Vec<u8>> {
            self.replaced.lock().unwrap().clone()
        }

        fn write(
            &self,
            operation: &'static str,
            default: impl FnOnce() -> StoreWrite,
        ) -> Result<StoreWrite, RootStoreError> {
            self.calls.lock().unwrap().push(operation);
            let scripted = self
                .writes
                .lock()
                .unwrap()
                .get_mut(operation)
                .and_then(VecDeque::pop_front);
            match scripted {
                Some(answer) => answer(),
                None => Ok(default()),
            }
        }
    }

    impl DiscussionStore for FakeStore {
        fn visit(
            &self,
            _: &RootName,
            _: &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
        ) -> Result<CollectionVisit, RootStoreError> {
            unreachable!("visit")
        }

        fn stamp(&self, _: &RootName, _: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
            unreachable!("stamp")
        }

        fn sweep_boot_residue(
            &self,
            _: &RootName,
            _: OffsetDateTime,
            _: Duration,
        ) -> Result<Vec<BootTombstone>, RootStoreError> {
            unreachable!("sweep_boot_residue")
        }

        fn read(
            &self,
            _: &RootName,
            id: &DiscussionId,
            only: Option<&IndexSet<EntryName>>,
        ) -> Result<EntriesRead, RootStoreError> {
            self.calls.lock().unwrap().push("read");
            let scripted = self.reads.lock().unwrap().pop_front();
            if let Some(answer) = scripted {
                return answer();
            }
            let files = self.files.lock().unwrap();
            let Some(stored) = files.get(id) else {
                return Ok(EntriesRead::Absent);
            };
            let comment_count = stored
                .iter()
                .filter(|(name, _)| matches!(name, EntryName::Comment(_)))
                .count();
            Ok(EntriesRead::Present {
                entries: stored
                    .iter()
                    .filter(|(name, _)| only.is_none_or(|only| only.contains(name)))
                    .map(|(name, bytes)| raw(name.clone(), bytes.clone()))
                    .collect(),
                comment_count: i32::try_from(comment_count).unwrap(),
            })
        }

        fn list_entries(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<EntryListing, RootStoreError> {
            unreachable!("list_entries")
        }

        fn create_files(
            &self,
            _: &RootName,
            id: &DiscussionId,
            puts: Vec<EntryPut>,
        ) -> Result<StoreWrite, RootStoreError> {
            self.write("create_files", || {
                let names: Vec<EntryName> = puts.iter().map(|put| put.name.clone()).collect();
                let mut files = self.files.lock().unwrap();
                let stored = files.entry(id.clone()).or_default();
                stored.extend(puts.into_iter().map(|put| (put.name, put.bytes)));
                written(&names, None)
            })
        }

        fn replace(
            &self,
            _: &RootName,
            entry: &EntryPath,
            _: &EntryVersion,
            bytes: &[u8],
        ) -> Result<StoreWrite, RootStoreError> {
            self.replaced.lock().unwrap().push(bytes.to_vec());
            self.write("replace", || {
                written(std::slice::from_ref(&entry.name), None)
            })
        }

        fn purge(
            &self,
            _: &RootName,
            entry: &EntryPath,
            _: &EntryVersion,
        ) -> Result<StoreWrite, RootStoreError> {
            let tombstone = Tombstone {
                entry: entry.clone(),
                file_name: ".pbpurge.1".to_owned(),
            };
            self.write("purge", || written(&[], Some(tombstone)))
        }

        fn restore(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            self.write("restore", || written(&[], None))
        }

        fn discard(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            self.write("discard", || written(&[], None))
        }
    }

    #[derive(Clone, Copy)]
    enum PublishFault {
        Fails,
        Unavailable,
        Panics,
    }

    /// Kotlin's `FakeDiscussionIndex`: the page count is the seed plus the publications naming the page, each count
    /// read is timed so overlapping reads show, and `publish` assembles the read before it records or fails.
    /// `count_fails` makes every count fail as an unsynced root's does.
    #[derive(Default)]
    struct FakeIndex {
        count_fails: AtomicBool,
        seeds: Mutex<IndexMap<(RootName, PageId), i32>>,
        latest: Mutex<IndexMap<(RootName, DiscussionId), DiscussionRead>>,
        active_counts: AtomicUsize,
        max_counts: AtomicUsize,
        fault: Mutex<Option<PublishFault>>,
        published: Mutex<Vec<(DiscussionId, bool, DiscussionRead)>>,
        failed: Mutex<Vec<String>>,
    }

    impl FakeIndex {
        fn published(&self) -> Vec<(DiscussionId, bool, DiscussionRead)> {
            self.published.lock().unwrap().clone()
        }

        fn failed(&self) -> Vec<String> {
            self.failed.lock().unwrap().clone()
        }
    }

    fn page_id_of(read: &DiscussionRead) -> Option<PageId> {
        match read {
            DiscussionRead::Ok { files } => Some(files.marker.value.fields().page.page_id),
            DiscussionRead::Unreadable(unreadable) => unreadable.page_id,
            _ => None,
        }
    }

    impl DiscussionIndex for FakeIndex {
        fn page_discussion_count(
            &self,
            root: &RootName,
            page_id: PageId,
        ) -> Result<i32, crate::service::DiscussionReadFailed> {
            if self.count_fails.load(Ordering::SeqCst) {
                return Err(crate::service::DiscussionReadFailed::new(
                    root.clone(),
                    "unsynced",
                ));
            }
            let active = self.active_counts.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_counts.fetch_max(active, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(5));
            let published = self
                .latest
                .lock()
                .unwrap()
                .iter()
                .filter(|((at, _), read)| at == root && page_id_of(read) == Some(page_id))
                .count();
            let seeded = self
                .seeds
                .lock()
                .unwrap()
                .get(&(root.clone(), page_id))
                .copied();
            self.active_counts.fetch_sub(1, Ordering::SeqCst);
            Ok(seeded.unwrap_or(0) + i32::try_from(published).unwrap())
        }

        fn publish(
            &self,
            root: &RootName,
            id: &DiscussionId,
            marker_changed: bool,
            read: &mut dyn FnMut() -> Result<EntriesRead, RootStoreError>,
        ) -> Result<(), RootStoreError> {
            let assembled = assemble(id, &mut read()?);
            let fault = *self.fault.lock().unwrap();
            match fault {
                Some(PublishFault::Fails) => {
                    return Err(RootStoreError::Other("publish failed".into()));
                }
                Some(PublishFault::Unavailable) => return Err(vanished().into()),
                Some(PublishFault::Panics) => panic!("publish panicked"),
                None => {}
            }
            self.published
                .lock()
                .unwrap()
                .push((id.clone(), marker_changed, assembled.clone()));
            self.latest
                .lock()
                .unwrap()
                .insert((root.clone(), id.clone()), assembled);
            Ok(())
        }

        fn publish_failed(&self, _: &RootName, cause: &dyn Error) {
            self.failed.lock().unwrap().push(cause.to_string());
        }
    }

    #[derive(Clone, Copy)]
    enum CommitScript {
        Committed,
        NotCommitted,
        Unknown,
        Fails,
        Panics,
    }

    struct CommitRequest {
        changes: Vec<HistoryChange>,
        message: String,
        author: CommitIdentity,
        committer: CommitIdentity,
    }

    /// Kotlin's `WriterHistory`: records each commit request and answers it as scripted.
    struct FakeHistory {
        script: CommitScript,
        requests: Mutex<Vec<CommitRequest>>,
    }

    impl FakeHistory {
        fn answering(script: CommitScript) -> Self {
            Self {
                script,
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    impl HistoryProvider for FakeHistory {
        fn enabled(&self) -> bool {
            true
        }

        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            unreachable!("commit")
        }

        fn commit_changes(
            &self,
            changes: &[HistoryChange],
            message: &str,
            author: &CommitIdentity,
            committer: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            self.requests.lock().unwrap().push(CommitRequest {
                changes: changes.to_vec(),
                message: message.to_owned(),
                author: author.clone(),
                committer: committer.clone(),
            });
            match self.script {
                CommitScript::Committed => Ok(CommitOutcome::Committed {
                    sha: Some("c0ffee".to_owned()),
                    commit: None,
                }),
                CommitScript::NotCommitted => Ok(CommitOutcome::NotCommitted {
                    cause: Box::new(io::Error::other("update ref refused")),
                }),
                CommitScript::Unknown => Ok(CommitOutcome::Unknown {
                    cause: Box::new(io::Error::other("cannot reconcile")),
                }),
                CommitScript::Fails => {
                    Err(HistoryError::Io(io::Error::other("commit call failed")))
                }
                CommitScript::Panics => panic!("commit call panicked"),
            }
        }

        fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            unreachable!("last_commits")
        }

        fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            unreachable!("log")
        }

        fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
            unreachable!("diff")
        }

        fn prepare(&self) -> Result<(), HistoryError> {
            unreachable!("prepare")
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            unreachable!("gate_check")
        }

        fn current_head(&self) -> Option<String> {
            unreachable!("current_head")
        }

        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            unreachable!("is_ancestor")
        }

        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            unreachable!("deleted_in")
        }
    }

    /// Kotlin's `FixedDiscussionIds`: one discussion id, the listed comment ids, then numbered ones from 200.
    struct FixedIds {
        discussion: DiscussionId,
        comments: Mutex<VecDeque<CommentId>>,
        next: AtomicU32,
    }

    impl FixedIds {
        fn new(discussion: DiscussionId, comments: Vec<CommentId>) -> Self {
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
            let listed = self.comments.lock().unwrap().pop_front();
            listed.unwrap_or_else(|| numbered_comment(self.next.fetch_add(1, Ordering::SeqCst)))
        }
    }

    struct FixedClock(OffsetDateTime);

    impl kt::Clock for FixedClock {
        fn now(&self) -> OffsetDateTime {
            self.0
        }
    }

    fn pages_answering(read: ContentRead) -> Arc<dyn DiscussionPageSource> {
        Arc::new(
            move |_: &RootName, _: &PageRef| -> Result<ContentRead, ServiceError> {
                Ok(read.clone())
            },
        )
    }

    /// Kotlin's `WriterFixture`, over fakes.
    struct Fixture {
        store: Arc<FakeStore>,
        index: Arc<FakeIndex>,
        history: Arc<FakeHistory>,
        monitor: Arc<ContentWriteMonitor>,
        pages: Arc<dyn DiscussionPageSource>,
        histories: Option<Histories>,
        ids: Arc<FixedIds>,
        now: OffsetDateTime,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                store: Arc::default(),
                index: Arc::default(),
                history: Arc::new(FakeHistory::answering(CommitScript::Committed)),
                monitor: Arc::default(),
                pages: pages_answering(ContentRead::Bytes(PAGE_BYTES.to_vec())),
                histories: None,
                ids: Arc::new(FixedIds::new(start_id(), Vec::new())),
                now: writer_now(),
            }
        }

        fn committing(script: CommitScript) -> Self {
            Self {
                history: Arc::new(FakeHistory::answering(script)),
                ..Self::new()
            }
        }

        fn writer(&self) -> DiscussionWriter {
            let history = Arc::clone(&self.history);
            let histories: Histories = self.histories.clone().unwrap_or_else(|| {
                Arc::new(move |_: &RootName| -> Arc<dyn HistoryProvider> { history.clone() })
            });
            DiscussionWriter::new(DiscussionWriterPorts {
                monitor: Arc::clone(&self.monitor),
                store: self.store.clone(),
                pages: Arc::clone(&self.pages),
                histories,
                index: self.index.clone(),
                ids: self.ids.clone(),
                clock: Arc::new(FixedClock(self.now)),
            })
            .with_hasher(Arc::new(|bytes: &[u8]| CitationFactory.content_hash(bytes)))
        }

        fn requests(&self) -> usize {
            self.history.requests.lock().unwrap().len()
        }
    }

    /// Kotlin's `DiscussionWriterTestSupport.write`: a rooted test grant for the command's own action.
    fn write(
        writer: &DiscussionWriter,
        command: DiscussionCommand,
        relied_on: ReliedOn,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let grant = discussion_grant_for_tests(command.root().clone(), command.action(), relied_on);
        writer.write(&grant, command)
    }

    #[test]
    fn out_of_range_clock_returns_internal_error_before_writing() {
        for now in [
            time::PrimitiveDateTime::MIN.assume_offset(time::UtcOffset::from_hms(1, 0, 0).unwrap()),
            time::PrimitiveDateTime::MAX
                .assume_offset(time::UtcOffset::from_hms(-1, 0, 0).unwrap()),
        ] {
            let fixture = Fixture {
                now,
                ..Fixture::new()
            };
            let failure = write(
                &fixture.writer(),
                start(page_anchor(), "body"),
                ReliedOn::default(),
            )
            .unwrap_err();
            let ServiceError::Internal(cause) = failure else {
                panic!("expected an internal clock error");
            };
            assert!(
                cause
                    .downcast_ref::<time::error::ComponentRange>()
                    .is_some()
            );
            assert_eq!(fixture.requests(), 0);
            assert!(fixture.store.files.lock().unwrap().is_empty());
        }
    }

    fn start(anchor: Anchor, body: &str) -> DiscussionCommand {
        DiscussionCommand::Start(Start {
            root: root(),
            actor: author(),
            page: page(),
            anchor,
            body: body.to_owned(),
        })
    }

    fn add_comment(body: &str) -> DiscussionCommand {
        DiscussionCommand::AddComment(AddComment {
            root: root(),
            actor: author(),
            id: id(),
            body: body.to_owned(),
        })
    }

    fn edit(comment: CommentId, body: &str) -> DiscussionCommand {
        DiscussionCommand::EditComment(EditComment {
            root: root(),
            actor: author(),
            id: id(),
            comment_id: comment,
            body: body.to_owned(),
        })
    }

    fn retract(actor: Author) -> DiscussionCommand {
        DiscussionCommand::RetractComment(RetractComment {
            root: root(),
            actor,
            id: id(),
            comment_id: comment_id(),
        })
    }

    fn set_status(target: DiscussionStatus) -> DiscussionCommand {
        DiscussionCommand::SetStatus(SetStatus {
            root: root(),
            actor: author(),
            id: id(),
            target,
        })
    }

    fn reattach(anchor: Quote) -> DiscussionCommand {
        DiscussionCommand::Reattach(Reattach {
            root: root(),
            actor: author(),
            id: id(),
            anchor,
        })
    }

    fn purge() -> DiscussionCommand {
        DiscussionCommand::PurgeComment(PurgeComment {
            root: root(),
            actor: author(),
            id: id(),
            comment_id: comment_id(),
        })
    }

    #[track_caller]
    fn expect_refusal(
        outcome: Result<DiscussionWriteOutcome, ServiceError>,
        status: i32,
        code: &str,
    ) {
        match outcome {
            Ok(DiscussionWriteOutcome::Refused(refusal)) => {
                assert_eq!((refusal.status, refusal.code.as_str()), (status, code));
            }
            other => panic!("expected {status} {code}, got {other:?}"),
        }
    }

    #[track_caller]
    fn expect_done(
        outcome: Result<DiscussionWriteOutcome, ServiceError>,
    ) -> (DiscussionId, Option<CommentId>, Option<String>) {
        match outcome {
            Ok(DiscussionWriteOutcome::Done {
                id,
                comment_id,
                commit,
            }) => (id, comment_id, commit),
            other => panic!("expected Done, got {other:?}"),
        }
    }

    #[track_caller]
    fn expect_root_unavailable(outcome: Result<DiscussionWriteOutcome, ServiceError>) {
        assert!(
            matches!(
                outcome,
                Err(ServiceError::RootUnavailable(RootUnavailable {
                    reason: UnavailableCause::Vanished,
                    ..
                }))
            ),
            "expected RootUnavailable, got {outcome:?}"
        );
    }

    fn decoded_comment(bytes: &[u8]) -> CommentRecord {
        match DiscussionCodec::decode_comment(bytes) {
            Decoded::Ok(comment) => comment,
            Decoded::Unreadable(unreadable) => panic!("unreadable comment: {unreadable:?}"),
        }
    }

    fn put_bytes(change: &HistoryChange) -> &[u8] {
        match change {
            HistoryChange::Put { bytes, .. } => bytes,
            HistoryChange::Delete { path } => panic!("expected a put, got the delete of {path}"),
        }
    }

    // Not in the Kotlin suite: DiscussionWriter.kt:103-111, the gate action that authorizes each command.
    #[test]
    fn each_command_names_the_gate_action_that_authorizes_it() {
        let cases = [
            (start(page_anchor(), "body"), DiscussionAction::Start),
            (add_comment("body"), DiscussionAction::Comment),
            (edit(comment_id(), "body"), DiscussionAction::Edit),
            (retract(author()), DiscussionAction::Retract),
            (
                set_status(DiscussionStatus::Resolved),
                DiscussionAction::Resolve,
            ),
            (set_status(DiscussionStatus::Open), DiscussionAction::Reopen),
            (reattach(quote_anchor()), DiscussionAction::Reattach),
            (purge(), DiscussionAction::Purge),
        ];
        for (command, action) in cases {
            assert_eq!(command.action(), action, "{command:?}");
            assert_eq!((command.root(), command.actor()), (&root(), &author()));
        }
    }

    // DiscussionWriterTest: page absence is classified. Kotlin's fixture builds the filesystem store, but no arm here
    // reaches it; the fake store logs any call, and none is made.
    #[test]
    fn page_absence_is_classified() {
        let mut fixture = Fixture::new();

        fixture.pages = pages_answering(ContentRead::ConfirmedAbsent);
        let absent = write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        );
        expect_refusal(absent, 404, "page_not_found");

        fixture.pages = pages_answering(ContentRead::AbsenceUnknown);
        let unknown = write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        );
        expect_refusal(unknown, 503, "absence_unverified");

        fixture.pages = pages_answering(ContentRead::RootDown);
        expect_root_unavailable(write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        ));
        assert!(fixture.index.published().is_empty());
        assert!(fixture.store.calls().is_empty());
    }

    // DiscussionWriterTest: unreadable discussions count toward the page cap. No store call is reached.
    #[test]
    fn unreadable_discussions_count_toward_the_page_cap() {
        let fixture = Fixture::new();
        fixture
            .index
            .seeds
            .lock()
            .unwrap()
            .insert((root(), page().page_id), 199);
        fixture.index.latest.lock().unwrap().insert(
            (root(), id()),
            DiscussionRead::Unreadable(DiscussionReadUnreadable {
                reason: UnreadableReason::BadValue,
                entry: "x.md".to_owned(),
                page_id: Some(page().page_id),
                detail: None,
            }),
        );

        expect_refusal(
            write(
                &fixture.writer(),
                start(page_anchor(), "body"),
                ReliedOn::default(),
            ),
            409,
            "page_discussion_limit",
        );
        assert!(fixture.store.calls().is_empty());
    }

    // Not in the Kotlin suite: the commit message, the identity, the entry paths and the change order are the git
    // surface (DiscussionWriter.kt:466-469, :485, :632), and the records keep whole milliseconds (:607).
    #[test]
    fn a_start_commits_one_change_set_with_the_kotlin_message_identity_and_entry_paths() {
        let mut fixture = Fixture::new();
        fixture.ids = Arc::new(FixedIds::new(start_id(), vec![comment_id()]));

        let (written_id, written_comment, commit) = expect_done(write(
            &fixture.writer(),
            start(page_anchor(), "start body\n"),
            ReliedOn::default(),
        ));

        assert_eq!(
            (written_id, written_comment, commit.as_deref()),
            (start_id(), Some(comment_id()), Some("c0ffee"))
        );
        let requests = fixture.history.requests.lock().unwrap();
        let [request] = requests.as_slice() else {
            panic!("expected one commit request");
        };
        assert_eq!(
            request.message,
            "discussion: start 01900000-0000-7000-8000-000000000101"
        );
        let identity = CommitIdentity {
            name: "Ada".to_owned(),
            email: "u-1@builtin.plainbase.local".to_owned(),
        };
        assert_eq!(
            (&request.author, &request.committer),
            (&identity, &identity)
        );
        let paths: Vec<String> = request
            .changes
            .iter()
            .map(|change| change.path().value())
            .collect();
        assert_eq!(
            paths,
            [
                ".plainbase/discussions/01900000-0000-7000-8000-000000000101/01900000-0000-7000-8000-000000000002.md",
                ".plainbase/discussions/01900000-0000-7000-8000-000000000101/discussion.md",
            ]
        );
        let comment = decoded_comment(put_bytes(&request.changes[0]));
        assert_eq!(
            (comment.created, comment.body.as_str()),
            (writer_now_millis(), "start body\n")
        );
        assert_eq!(fixture.store.calls(), ["create_files", "read"]);
        let published = fixture.index.published();
        let [(published_id, true, DiscussionRead::Ok { files })] = published.as_slice() else {
            panic!("expected one marker-changing publication of the files, got {published:?}");
        };
        assert_eq!(published_id, &start_id());
        assert_eq!(files.marker.value.fields().created, writer_now_millis());
    }

    // Not in the Kotlin suite: the retraction body names the retracting actor's label (DiscussionWriter.kt:270), and
    // its time is the clock's in whole milliseconds.
    #[test]
    fn a_retraction_rewrites_the_body_with_the_actor_label_at_a_whole_millisecond() {
        let fixture = Fixture::new();
        let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
        fixture
            .store
            .install_discussion(&marker, &[comment_record(author())]);
        let grace = person("u-2", "Grace");

        let (_, written_comment, _) = expect_done(write(
            &fixture.writer(),
            retract(grace.clone()),
            ReliedOn::default(),
        ));

        assert_eq!(written_comment, Some(comment_id()));
        let replaced = fixture.store.replaced();
        let comment = decoded_comment(&replaced[0]);
        assert_eq!(comment.body, "retracted by Grace\n");
        assert_eq!(
            comment.retraction,
            Some(Retraction {
                by: grace.actor,
                at: writer_now_millis(),
            })
        );
        assert_eq!(comment.author, author());
        let requests = fixture.history.requests.lock().unwrap();
        assert_eq!(
            requests[0].message,
            "discussion: retract 01900000-0000-7000-8000-000000000001"
        );
        assert!(matches!(
            fixture.index.published().as_slice(),
            [(_, false, _)]
        ));
    }

    // Not in the Kotlin suite: Kotlin's `toEpochMilliseconds` floors, so an instant just before the epoch keeps
    // 23:59:59.999 of the day before; truncating toward zero would give the epoch itself.
    #[test]
    fn the_clock_is_floored_to_the_millisecond_before_the_epoch() {
        let mut fixture = Fixture::new();
        fixture.now = OffsetDateTime::UNIX_EPOCH - time::Duration::nanoseconds(1);

        expect_done(write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        ));

        let requests = fixture.history.requests.lock().unwrap();
        let comment = decoded_comment(put_bytes(&requests[0].changes[0]));
        let date = Date::from_calendar_date(1969, Month::December, 31).unwrap();
        let expected = PrimitiveDateTime::new(date, Time::from_hms_milli(23, 59, 59, 999).unwrap())
            .assume_utc();
        assert_eq!(comment.created, expected);
    }

    // Not in the Kotlin suite: the provider lookup site (DiscussionWriter.kt:472-478). A lookup that panics, as the
    // per-root providers' lookup does on an unregistered root, was never committed, so the created files are undone
    // (purged, then their tombstones discarded) and the marker-changing result republishes.
    #[test]
    fn a_history_lookup_that_panics_is_not_committed_and_undoes_the_created_files() {
        let mut fixture = Fixture::new();
        fixture.histories = Some(Arc::new(|_: &RootName| -> Arc<dyn HistoryProvider> {
            panic!("no history provider for root 'docs'")
        }));

        let outcome = write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        );

        expect_refusal(outcome, 503, "discussion_commit_failed");
        assert_eq!(
            fixture.store.calls(),
            [
                "create_files",
                "purge",
                "discard",
                "purge",
                "discard",
                "read"
            ]
        );
        assert_eq!(fixture.requests(), 0);
        assert!(matches!(
            fixture.index.published().as_slice(),
            [(_, true, _)]
        ));
    }

    // Not in the Kotlin suite: the commit call site (DiscussionWriter.kt:482-491) and the `discussion_commit_uncertain`
    // 503 (:503). A commit call that fails or panics, like an Unknown outcome, may have landed: the files are kept
    // (no purge, discard, replace or restore) and republished.
    #[test]
    fn a_failed_or_panicking_commit_call_is_uncertain_and_keeps_the_files() {
        for script in [
            CommitScript::Fails,
            CommitScript::Panics,
            CommitScript::Unknown,
        ] {
            let fixture = Fixture::committing(script);

            let outcome = write(
                &fixture.writer(),
                start(page_anchor(), "body"),
                ReliedOn::default(),
            );

            expect_refusal(outcome, 503, "discussion_commit_uncertain");
            assert_eq!(fixture.store.calls(), ["create_files", "read"]);
            assert!(matches!(
                fixture.index.published().as_slice(),
                [(_, true, DiscussionRead::Ok { .. })]
            ));
        }
    }

    // Not in the Kotlin suite: the undo of a refused commit (DiscussionWriter.kt:505-514) writes back the exact prior
    // bytes, CRLF and an unknown key included, as DiscussionWriterTest's "a refused edit restores raw CRLF bytes with an
    // unknown key before format" does over the filesystem store. Those bytes come from the entry `load` rebuilt
    // (:396-405): without the rebuild, the assembly's second take of that entry would panic.
    #[test]
    fn a_refused_commit_writes_back_the_exact_prior_comment_bytes() {
        let fixture = Fixture::committing(CommitScript::NotCommitted);
        let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
        let original = String::from_utf8(comment_bytes(&comment_record(author())))
            .unwrap()
            .replace('\n', "\r\n")
            .replace("format:", "x_future: \"kept\"\r\nformat:")
            .into_bytes();
        fixture.store.install(
            &id(),
            vec![
                (EntryName::Marker, marker_bytes(&marker)),
                (comment_entry(&comment_id()), original.clone()),
            ],
        );

        let outcome = write(
            &fixture.writer(),
            edit(comment_id(), "edited"),
            ReliedOn::default(),
        );

        expect_refusal(outcome, 503, "discussion_commit_failed");
        let replaced = fixture.store.replaced();
        assert_eq!(replaced.len(), 2);
        assert_eq!(decoded_comment(&replaced[0]).body, "edited");
        assert_eq!(replaced[1], original);
        assert_eq!(
            fixture.store.calls(),
            ["read", "replace", "replace", "read"]
        );
        assert!(matches!(
            fixture.index.published().as_slice(),
            [(_, true, _)]
        ));
    }

    // Not in the Kotlin suite: the undo site (DiscussionWriter.kt:544-577). A failed undo step, a store error and a
    // panic are all the failure that left files uncommitted; the write still answers commit failed and republishes.
    #[test]
    fn an_undo_that_fails_errs_or_panics_still_answers_commit_failed_and_republishes() {
        type UndoAnswer = fn() -> Result<StoreWrite, RootStoreError>;
        let answers: [UndoAnswer; 3] = [
            || {
                Ok(StoreWrite::Failed(Failed {
                    cause: "undo failed".to_owned(),
                    residual: false,
                }))
            },
            || Err(RootStoreError::Io(io::Error::other("EIO"))),
            || panic!("undo panicked"),
        ];
        for answer in answers {
            let fixture = Fixture::committing(CommitScript::NotCommitted);
            let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
            fixture
                .store
                .install_discussion(&marker, &[comment_record(author())]);
            fixture.store.answer("replace", || {
                Ok(written(&[comment_entry(&comment_id())], None))
            });
            fixture.store.answer("replace", answer);

            let outcome = write(
                &fixture.writer(),
                edit(comment_id(), "edited"),
                ReliedOn::default(),
            );

            expect_refusal(outcome, 503, "discussion_commit_failed");
            assert_eq!(fixture.index.published().len(), 1);
            assert!(fixture.index.failed().is_empty());
        }
    }

    // Not in the Kotlin suite: what `undo` returns at each exit of DiscussionWriter.kt:544-577, with the Kotlin text of
    // the store answer that stopped it (the strings DiscussionWriterTest asserts in its logs).
    #[test]
    fn undo_returns_the_failure_that_stopped_it_and_only_a_lost_root_as_err() {
        let fixture = Fixture::new();
        let writer = fixture.writer();
        let name = comment_entry(&comment_id());
        let mutation = |undo: UndoPlan| Mutation {
            id: id(),
            comment_id: Some(comment_id()),
            actor: author(),
            action: "edit",
            marker_changed: false,
            changes: Vec::new(),
            undo,
        };
        let replace = || {
            mutation(UndoPlan::Replace {
                name: name.clone(),
                bytes: b"prior".to_vec(),
            })
        };
        let StoreWrite::Written(stored) = written(std::slice::from_ref(&name), None) else {
            unreachable!("`written` builds a Written")
        };
        let text = |result: Result<Option<BoxError>, RootUnavailable>| {
            result.unwrap().map(|failure| failure.to_string())
        };

        assert_eq!(text(writer.undo(&root(), &replace(), &stored)), None);
        assert_eq!(
            fixture.store.replaced().last().map(Vec::as_slice),
            Some(&b"prior"[..])
        );

        fixture.store.answer("replace", || {
            Ok(StoreWrite::Failed(Failed {
                cause: "undo failed".to_owned(),
                residual: false,
            }))
        });
        assert_eq!(
            text(writer.undo(&root(), &replace(), &stored)).as_deref(),
            Some("store undo did not complete: Failed(cause=undo failed, residual=false)")
        );

        let unversioned = Written {
            versions: IndexMap::new(),
            tombstone: None,
        };
        assert_eq!(
            text(writer.undo(&root(), &replace(), &unversioned)).as_deref(),
            Some("store undo did not complete: null")
        );
        assert_eq!(
            text(writer.undo(&root(), &mutation(UndoPlan::Purge), &stored)).as_deref(),
            Some("purge undo has no tombstone")
        );

        fixture.store.answer("purge", || {
            Ok(StoreWrite::Written(Written {
                versions: IndexMap::new(),
                tombstone: None,
            }))
        });
        assert_eq!(
            text(writer.undo(
                &root(),
                &mutation(UndoPlan::Create(vec![name.clone()])),
                &stored
            ))
            .as_deref(),
            Some("store undo did not complete: Written(versions={}, tombstone=null)")
        );

        fixture.store.answer("replace", || panic!("undo panicked"));
        assert_eq!(
            text(writer.undo(&root(), &replace(), &stored)).as_deref(),
            Some("undo panicked")
        );

        fixture.store.answer("replace", || Err(vanished().into()));
        assert!(writer.undo(&root(), &replace(), &stored).is_err());
    }

    // Not in the Kotlin suite: the typed catch of DiscussionWriter.kt:517-520 over the undo's rethrow (:573-574). The
    // lost root is reported to the index and propagates, and nothing is republished.
    #[test]
    fn a_root_lost_during_the_undo_is_reported_and_propagates_without_a_publish() {
        let fixture = Fixture::committing(CommitScript::NotCommitted);
        let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
        fixture
            .store
            .install_discussion(&marker, &[comment_record(author())]);
        fixture.store.answer("replace", || {
            Ok(written(&[comment_entry(&comment_id())], None))
        });
        fixture.store.answer("replace", || Err(vanished().into()));

        expect_root_unavailable(write(
            &fixture.writer(),
            edit(comment_id(), "edited"),
            ReliedOn::default(),
        ));

        assert_eq!(
            fixture.index.failed(),
            ["root 'docs' is not serving (VANISHED)"]
        );
        assert!(fixture.index.published().is_empty());
    }

    // Not in the Kotlin suite: the discard site (DiscussionWriter.kt:528-542). After a committed purge, a refused or
    // failed discard, a store error and a panic all leave the tombstone and keep the committed result; a lost root is
    // reported and propagates (:517-520).
    #[test]
    fn a_committed_purge_keeps_its_result_whatever_the_discard_does_but_a_lost_root() {
        type DiscardAnswer = fn() -> Result<StoreWrite, RootStoreError>;
        let kept: [Option<DiscardAnswer>; 4] = [
            None,
            Some(|| {
                Ok(StoreWrite::Refused(Refused {
                    reason: "discard refused".to_owned(),
                }))
            }),
            Some(|| Err(RootStoreError::Io(io::Error::other("EIO")))),
            Some(|| panic!("discard panicked")),
        ];
        let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
        for answer in kept {
            let fixture = Fixture::new();
            fixture
                .store
                .install_discussion(&marker, &[comment_record(author())]);
            if let Some(answer) = answer {
                fixture.store.answer("discard", answer);
            }

            let (_, _, commit) =
                expect_done(write(&fixture.writer(), purge(), ReliedOn::default()));

            assert_eq!(commit.as_deref(), Some("c0ffee"));
            assert_eq!(fixture.store.calls(), ["read", "purge", "discard", "read"]);
            assert_eq!(fixture.index.published().len(), 1);
        }

        let fixture = Fixture::new();
        fixture
            .store
            .install_discussion(&marker, &[comment_record(author())]);
        fixture.store.answer("discard", || Err(vanished().into()));
        expect_root_unavailable(write(&fixture.writer(), purge(), ReliedOn::default()));
        assert_eq!(fixture.index.failed().len(), 1);
        assert!(fixture.index.published().is_empty());
    }

    // Not in the Kotlin suite: the publish site (DiscussionWriter.kt:579-605). A failed or panicking publish is
    // reported with its text and the write's result stands; a lost root, from the publish or from its read, is
    // reported and propagates (:595-597).
    #[test]
    fn a_publish_failure_never_changes_the_result_and_only_a_lost_root_propagates() {
        for (fault, text) in [
            (PublishFault::Fails, "publish failed"),
            (PublishFault::Panics, "publish panicked"),
        ] {
            let fixture = Fixture::new();
            *fixture.index.fault.lock().unwrap() = Some(fault);

            expect_done(write(
                &fixture.writer(),
                start(page_anchor(), "body"),
                ReliedOn::default(),
            ));

            assert_eq!(fixture.index.failed(), [text]);
        }

        let fixture = Fixture::new();
        *fixture.index.fault.lock().unwrap() = Some(PublishFault::Unavailable);
        expect_root_unavailable(write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        ));
        assert_eq!(
            fixture.index.failed(),
            ["root 'docs' is not serving (VANISHED)"]
        );

        let fixture = Fixture::new();
        fixture.store.answer_read(|| Err(vanished().into()));
        expect_root_unavailable(write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        ));
        assert_eq!(fixture.index.failed().len(), 1);
        assert!(fixture.index.published().is_empty());
    }

    // Not in the Kotlin suite: every store write arm of `persist` (DiscussionWriter.kt:445-462) and a thrown store
    // call, after DiscussionWriterTest's "the writer maps every store and page arm".
    #[test]
    fn every_store_write_arm_maps_to_its_refusal() {
        type WriteArm = fn() -> StoreWrite;
        let arms: [(WriteArm, i32, &str, usize); 5] = [
            (|| StoreWrite::Missing, 409, "stale_discussion", 0),
            (
                || StoreWrite::Mismatch { current: None },
                409,
                "stale_discussion",
                0,
            ),
            (
                || {
                    StoreWrite::Refused(Refused {
                        reason: "refused".to_owned(),
                    })
                },
                422,
                "discussion_path_refused",
                0,
            ),
            (
                || {
                    StoreWrite::Failed(Failed {
                        cause: "failed".to_owned(),
                        residual: false,
                    })
                },
                503,
                "content_unreadable",
                0,
            ),
            (
                || {
                    StoreWrite::Failed(Failed {
                        cause: "partial create".to_owned(),
                        residual: true,
                    })
                },
                503,
                "content_unreadable",
                1,
            ),
        ];
        for (arm, status, code, publications) in arms {
            let fixture = Fixture::new();
            fixture.store.answer("create_files", move || Ok(arm()));
            expect_refusal(
                write(
                    &fixture.writer(),
                    start(page_anchor(), "body"),
                    ReliedOn::default(),
                ),
                status,
                code,
            );
            assert_eq!(fixture.index.published().len(), publications, "{code}");
            assert_eq!(fixture.requests(), 0);
        }

        let fixture = Fixture::new();
        fixture.store.answer("create_files", || {
            Err(RootStoreError::Io(io::Error::other("create")))
        });
        let failure = write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        )
        .unwrap_err();
        assert!(matches!(&failure, ServiceError::Internal(_)), "{failure:?}");
        assert_eq!(failure.to_string(), "create");
    }

    // Not in the Kotlin suite: every read arm of `load` (DiscussionWriter.kt:410-419) and of the purge read
    // (:354-369), after DiscussionWriterTest's "the writer maps every store and page arm".
    #[test]
    fn every_store_read_arm_maps_to_its_refusal() {
        type ReadArm = fn() -> EntriesRead;
        let marker = marker_bytes(&marker_record(
            page_anchor(),
            DiscussionStatus::Open,
            author(),
        ));
        let comment = comment_bytes(&comment_record(author()));
        let load_arms: [(ReadArm, i32, &str); 5] = [
            (|| EntriesRead::Absent, 404, "discussion_not_found"),
            (
                || EntriesRead::Present {
                    entries: vec![raw(
                        comment_entry(&comment_id()),
                        comment_bytes(&comment_record(author())),
                    )],
                    comment_count: 1,
                },
                404,
                "discussion_not_found",
            ),
            (
                || EntriesRead::Present {
                    entries: vec![raw(EntryName::Marker, vec![1])],
                    comment_count: 0,
                },
                409,
                "discussion_unreadable",
            ),
            (
                || {
                    EntriesRead::Symlinked(Symlinked {
                        entry: "x.md".to_owned(),
                    })
                },
                409,
                "discussion_unreadable",
            ),
            (
                || EntriesRead::Failed {
                    cause: "read".to_owned(),
                },
                503,
                "content_unreadable",
            ),
        ];
        for (arm, status, code) in load_arms {
            let fixture = Fixture::new();
            fixture.store.answer_read(move || Ok(arm()));
            expect_refusal(
                write(&fixture.writer(), add_comment("body"), ReliedOn::default()),
                status,
                code,
            );
            assert!(fixture.index.published().is_empty());
        }

        let purge_arms: Vec<(EntriesRead, i32, &str)> = vec![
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
                    entries: vec![raw(EntryName::Marker, marker.clone())],
                    comment_count: 0,
                },
                404,
                "comment_not_found",
            ),
            (
                EntriesRead::Symlinked(Symlinked {
                    entry: "x.md".to_owned(),
                }),
                409,
                "discussion_unreadable",
            ),
            (
                EntriesRead::TooMany(TooMany {
                    count: 1_001,
                    marker: None,
                }),
                409,
                "discussion_unreadable",
            ),
            (
                EntriesRead::Failed {
                    cause: "read".to_owned(),
                },
                503,
                "content_unreadable",
            ),
        ];
        for (read, status, code) in purge_arms {
            let fixture = Fixture::new();
            fixture.store.answer_read(move || Ok(read));
            expect_refusal(
                write(&fixture.writer(), purge(), ReliedOn::default()),
                status,
                code,
            );
            assert!(fixture.index.published().is_empty());
        }

        // A purge needs the marker file but does not decode it.
        let fixture = Fixture::new();
        fixture.store.install(
            &id(),
            vec![
                (EntryName::Marker, vec![0xff]),
                (comment_entry(&comment_id()), comment),
            ],
        );
        expect_done(write(&fixture.writer(), purge(), ReliedOn::default()));

        let fixture = Fixture::new();
        fixture.store.answer_read(|| Err(vanished().into()));
        expect_root_unavailable(write(
            &fixture.writer(),
            add_comment("body"),
            ReliedOn::default(),
        ));
        assert!(fixture.index.published().is_empty());
    }

    // Not in the Kotlin suite: the page reads of a start and a reattach (DiscussionWriter.kt:161, :326) are outside
    // every catch, so the page source's failure leaves `write` unchanged, before any store write, commit or publish.
    #[test]
    fn a_page_source_failure_leaves_a_start_and_a_reattach_before_any_store_write() {
        let unverified = |root: &RootName, page: &PageRef| -> Result<ContentRead, ServiceError> {
            Err(AbsenceUnverified {
                root: root.clone(),
                subject: page.page_id.value(),
            }
            .into())
        };
        let quoted = marker_record(
            Anchor::Quote(quote_anchor()),
            DiscussionStatus::Open,
            author(),
        );
        let cases: [(DiscussionCommand, &[&str]); 2] = [
            (start(page_anchor(), "body"), &[]),
            (reattach(quote_anchor()), &["read"]),
        ];
        for (command, calls) in cases {
            let mut fixture = Fixture::new();
            fixture.store.install_discussion(&quoted, &[]);
            fixture.pages = Arc::new(unverified);

            let outcome = write(&fixture.writer(), command, ReliedOn::default());

            assert!(
                matches!(&outcome, Err(ServiceError::AbsenceUnverified(absence)) if absence.root == root()),
                "{outcome:?}"
            );
            assert_eq!(fixture.store.calls(), calls);
            assert_eq!(fixture.requests(), 0);
            assert!(fixture.index.published().is_empty());
            assert!(fixture.index.failed().is_empty());
        }
    }

    // Not in the Kotlin suite: the page count (DiscussionWriter.kt:164) is outside every catch, so the index's
    // `DiscussionReadFailed` leaves `write` as itself, after the page read and before any store call.
    #[test]
    fn a_failed_page_count_is_a_discussion_read_failure_before_any_store_call() {
        let fixture = Fixture::new();
        fixture.index.count_fails.store(true, Ordering::SeqCst);

        let outcome = write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        );

        match &outcome {
            Err(ServiceError::DiscussionReadFailed(failed)) => {
                assert_eq!(
                    (&failed.root, failed.reason.as_str()),
                    (&root(), "unsynced")
                );
            }
            other => panic!("expected DiscussionReadFailed, got {other:?}"),
        }
        assert!(fixture.store.calls().is_empty());
        assert_eq!(fixture.requests(), 0);
        assert!(fixture.index.published().is_empty());
    }

    // Not in the Kotlin suite: the replace of an edit and of a status change (DiscussionWriter.kt:254, :314) is an
    // argument to `persist`, so its failure leaves `write` before the commit, any undo and the publish.
    #[test]
    fn a_failed_replace_leaves_an_edit_and_a_status_change_before_the_commit() {
        let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
        for command in [
            edit(comment_id(), "edited"),
            set_status(DiscussionStatus::Resolved),
        ] {
            let fixture = Fixture::new();
            fixture
                .store
                .install_discussion(&marker, &[comment_record(author())]);
            fixture.store.answer("replace", || {
                Err(RootStoreError::Io(io::Error::other("replace")))
            });

            let failure = write(&fixture.writer(), command, ReliedOn::default()).unwrap_err();

            assert!(matches!(&failure, ServiceError::Internal(_)), "{failure:?}");
            assert_eq!(failure.to_string(), "replace");
            assert_eq!(fixture.store.calls(), ["read", "replace"]);
            assert_eq!(fixture.requests(), 0);
            assert!(fixture.index.published().is_empty());
            assert!(fixture.index.failed().is_empty());
        }
    }

    // Not in the Kotlin suite: the purge call (DiscussionWriter.kt:380) is an argument to `persist`, so its failure leaves
    // `write` before the commit, the discard and the publish.
    #[test]
    fn a_failed_purge_leaves_the_write_before_the_commit() {
        let fixture = Fixture::new();
        let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
        fixture
            .store
            .install_discussion(&marker, &[comment_record(author())]);
        fixture.store.answer("purge", || {
            Err(RootStoreError::Io(io::Error::other("purge")))
        });

        let failure = write(&fixture.writer(), purge(), ReliedOn::default()).unwrap_err();

        assert!(matches!(&failure, ServiceError::Internal(_)), "{failure:?}");
        assert_eq!(failure.to_string(), "purge");
        assert_eq!(fixture.store.calls(), ["read", "purge"]);
        assert_eq!(fixture.requests(), 0);
        assert!(fixture.index.published().is_empty());
        assert!(fixture.index.failed().is_empty());
    }

    // Not in the Kotlin suite: the refusals that follow the discussion's state and the relied identities
    // (DiscussionWriter.kt:135-142, :212-213, :238-240, :291-296, :324-328, :429-434), after the DiscussionWriterTest
    // tests named in each block.
    #[test]
    fn the_refusal_codes_follow_the_discussion_state_and_the_relied_identities() {
        let starter = person("u-starter", "Discussion starter");
        let commenter = person("u-comment", "Comment author");
        let installed = |status: DiscussionStatus, anchor: Anchor, comments: &[CommentRecord]| {
            let fixture = Fixture::new();
            let marker = marker_record(anchor, status, starter.clone());
            fixture.store.install_discussion(&marker, comments);
            fixture
        };
        let relying_on_author = |subject: &Author| ReliedOn {
            author: Some(subject.actor.subject.clone()),
            starter: None,
        };
        let relying_on_starter = |subject: &Author| ReliedOn {
            author: None,
            starter: Some(subject.actor.subject.clone()),
        };
        let open = || {
            installed(
                DiscussionStatus::Open,
                page_anchor(),
                &[comment_record(commenter.clone())],
            )
        };

        // "a missing comment is not found"
        let fixture = open();
        let other = numbered_comment(3);
        expect_refusal(
            write(&fixture.writer(), edit(other, "edit"), ReliedOn::default()),
            404,
            "comment_not_found",
        );

        // "edit relies on the comment author rather than the actor or discussion starter"
        let fixture = open();
        expect_done(write(
            &fixture.writer(),
            edit(comment_id(), "edit"),
            relying_on_author(&commenter),
        ));
        for wrong in [author(), starter.clone()] {
            let fixture = open();
            let outcome = write(
                &fixture.writer(),
                edit(comment_id(), "edit"),
                relying_on_author(&wrong),
            );
            expect_refusal(outcome, 409, "discussion_changed");
        }

        // "status relies on the discussion starter rather than the actor" and "a relied author is ignored on status"
        let fixture = open();
        let outcome = write(
            &fixture.writer(),
            set_status(DiscussionStatus::Resolved),
            relying_on_starter(&author()),
        );
        expect_refusal(outcome, 409, "discussion_changed");
        let fixture = open();
        expect_done(write(
            &fixture.writer(),
            set_status(DiscussionStatus::Resolved),
            relying_on_author(&author()),
        ));

        // "transition refusals and allowed edits follow the current status"
        let resolved = installed(
            DiscussionStatus::Resolved,
            page_anchor(),
            &[comment_record(commenter.clone())],
        );
        let writer = resolved.writer();
        expect_refusal(
            write(&writer, add_comment("hello"), ReliedOn::default()),
            409,
            "discussion_resolved",
        );
        let outcome = write(
            &writer,
            set_status(DiscussionStatus::Resolved),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 409, "already_resolved");
        let fixture = open();
        let outcome = write(
            &fixture.writer(),
            set_status(DiscussionStatus::Open),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 409, "already_open");
        let retracted = CommentRecord {
            retraction: Some(Retraction {
                by: commenter.actor.clone(),
                at: writer_now_millis(),
            }),
            ..comment_record(commenter.clone())
        };
        let fixture = installed(DiscussionStatus::Open, page_anchor(), &[retracted]);
        let outcome = write(
            &fixture.writer(),
            edit(comment_id(), "again"),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 409, "comment_retracted");

        // "reattach refuses resolved and page-level discussions before reading the page" and "a changed page is page
        // changed"
        let quote = Anchor::Quote(quote_anchor());
        let fixture = installed(DiscussionStatus::Resolved, quote.clone(), &[]);
        let outcome = write(
            &fixture.writer(),
            reattach(quote_anchor()),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 409, "discussion_resolved");
        let fixture = installed(DiscussionStatus::Open, page_anchor(), &[]);
        let outcome = write(
            &fixture.writer(),
            reattach(quote_anchor()),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 422, "reattach_page_level");
        let mut fixture = installed(DiscussionStatus::Open, quote, &[]);
        fixture.pages = pages_answering(ContentRead::Bytes(b"changed".to_vec()));
        let outcome = write(
            &fixture.writer(),
            reattach(quote_anchor()),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 409, "page_changed");
        let outcome = write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 409, "page_changed");

        // "over the comment bound comment is full and purge restores readability"
        let fixture = Fixture::new();
        let marker = marker_bytes(&marker_record(
            page_anchor(),
            DiscussionStatus::Open,
            starter.clone(),
        ));
        fixture.store.answer_read(move || {
            Ok(EntriesRead::Present {
                entries: vec![raw(EntryName::Marker, marker)],
                comment_count: 1_000,
            })
        });
        expect_refusal(
            write(&fixture.writer(), add_comment("body"), ReliedOn::default()),
            409,
            "discussion_full",
        );

        // "an author appearing after policy facts cannot be edited or retracted without a relied identity"
        for (action, command) in [
            (DiscussionAction::Edit, edit(comment_id(), "unauthorized")),
            (DiscussionAction::Retract, retract(author())),
        ] {
            let fixture = open();
            let grant = DiscussionGrant::new(
                &GrantMint::for_tests(),
                Some(root()),
                action,
                ReliedOn::default(),
                true,
            );
            expect_refusal(
                fixture.writer().write(&grant, command),
                503,
                "content_unreadable",
            );
            assert!(fixture.store.calls().is_empty());
        }
    }

    // Not in the Kotlin suite: records over a cap are refused before any store call or commit, after
    // DiscussionWriterTest's "a comment with oversized escaped identities is refused before storage" and "a start under
    // a heading larger than the marker cap writes nothing".
    #[test]
    fn oversized_records_are_refused_before_storage() {
        let fixture = Fixture::new();
        let marker = marker_record(page_anchor(), DiscussionStatus::Open, author());
        fixture.store.install_discussion(&marker, &[]);
        let outcome = write(
            &fixture.writer(),
            add_comment(&"b".repeat(MAX_COMMENT_BYTES)),
            ReliedOn::default(),
        );
        expect_refusal(outcome, 422, "discussion_too_large");
        assert_eq!(fixture.store.calls(), ["read"]);

        let fixture = Fixture::new();
        let heading = HeadingPath {
            entries: vec![Entry::new(1, "h".repeat(512 * 1024)).unwrap()],
        };
        let anchor = Anchor::Quote(quote_with(None, heading));
        expect_refusal(
            write(
                &fixture.writer(),
                start(anchor, "body"),
                ReliedOn::default(),
            ),
            422,
            "discussion_too_large",
        );
        assert!(fixture.store.calls().is_empty());
        assert_eq!(fixture.requests(), 0);
    }

    // Not in the Kotlin suite: the read-back check (DiscussionWriter.kt:613) refuses a record the codec cannot read
    // back as an internal error before any write, after DiscussionWriterTest's "writer refuses an invalid anchor
    // commit before storing it".
    #[test]
    fn a_record_that_cannot_be_read_back_is_an_internal_error_before_any_write() {
        let fixture = Fixture::new();
        let anchor = Anchor::Quote(quote_with(Some("not-a-valid-commit"), HeadingPath::EMPTY));

        let failure = write(
            &fixture.writer(),
            start(anchor, "body"),
            ReliedOn::default(),
        )
        .unwrap_err();

        assert!(matches!(&failure, ServiceError::Internal(_)), "{failure:?}");
        assert_eq!(
            failure.to_string(),
            "encoded discussion record cannot be read back"
        );
        assert!(fixture.store.calls().is_empty());
        assert_eq!(fixture.requests(), 0);
    }

    // Not in the Kotlin suite: Kotlin's `require` (DiscussionWriter.kt:134), after DiscussionWriterTest's "a discussion
    // grant cannot be reused for another action".
    #[test]
    #[should_panic(expected = "discussion grant does not match command")]
    fn a_grant_for_another_action_panics() {
        let fixture = Fixture::new();
        let grant =
            discussion_grant_for_tests(root(), DiscussionAction::Comment, ReliedOn::default());
        let _ = fixture
            .writer()
            .write(&grant, edit(comment_id(), "changed"));
    }

    #[test]
    fn a_start_onto_an_existing_id_returns_internal() {
        let fixture = Fixture::new();
        fixture
            .store
            .answer("create_files", || Ok(StoreWrite::Exists));
        let failure = write(
            &fixture.writer(),
            start(page_anchor(), "body"),
            ReliedOn::default(),
        )
        .unwrap_err();
        assert!(matches!(&failure, ServiceError::Internal(_)), "{failure:?}");
        assert_eq!(
            failure.to_string(),
            format!("discussion id already exists: {}", start_id().value())
        );
        assert_eq!(fixture.requests(), 0);
    }

    // Not in the Kotlin suite: writes serialize on the shared monitor, so of concurrent starts at 199 discussions only
    // the first is admitted and no two page counts overlap, after DiscussionWriterTest's "fifty concurrent starts at 199
    // admit exactly one".
    #[test]
    fn concurrent_starts_at_199_admit_exactly_one() {
        let fixture = Fixture::new();
        fixture
            .index
            .seeds
            .lock()
            .unwrap()
            .insert((root(), page().page_id), 199);
        let writer = Arc::new(fixture.writer());
        let gate = Arc::new(Barrier::new(50));
        let threads: Vec<_> = (0..50)
            .map(|_| {
                let (writer, gate) = (Arc::clone(&writer), Arc::clone(&gate));
                thread::spawn(move || {
                    gate.wait();
                    write(&writer, start(page_anchor(), "body"), ReliedOn::default()).unwrap()
                })
            })
            .collect();
        let outcomes: Vec<DiscussionWriteOutcome> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();

        let done = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, DiscussionWriteOutcome::Done { .. }))
            .count();
        let limited = outcomes
            .iter()
            .filter(|outcome| {
                matches!(outcome, DiscussionWriteOutcome::Refused(refusal) if refusal.code == "page_discussion_limit")
            })
            .count();
        assert_eq!((done, limited), (1, 49));
        assert_eq!(fixture.index.max_counts.load(Ordering::SeqCst), 1);
    }

    // Not in the Kotlin suite: the store answers the discard and undo messages interpolate render as Kotlin's
    // data-class `toString`, including the two strings DiscussionWriterTest asserts in its logs (:1363, :1407).
    #[test]
    fn store_answers_render_as_the_kotlin_data_class_text() {
        let tombstone = Tombstone {
            entry: EntryPath {
                id: id(),
                name: comment_entry(&comment_id()),
            },
            file_name: ".pbpurge.1".to_owned(),
        };
        let cases = [
            (None, "null".to_owned()),
            (Some(StoreWrite::Exists), "Exists".to_owned()),
            (Some(StoreWrite::Missing), "Missing".to_owned()),
            (
                Some(StoreWrite::Mismatch { current: None }),
                "Mismatch(current=null)".to_owned(),
            ),
            (
                Some(StoreWrite::Mismatch {
                    current: Some(EntryVersion {
                        token: "t1".to_owned(),
                    }),
                }),
                "Mismatch(current=EntryVersion(token=t1))".to_owned(),
            ),
            (
                Some(StoreWrite::Refused(Refused {
                    reason: "discard refused".to_owned(),
                })),
                "Refused(reason=discard refused)".to_owned(),
            ),
            (
                Some(StoreWrite::Failed(Failed {
                    cause: "undo failed".to_owned(),
                    residual: false,
                })),
                "Failed(cause=undo failed, residual=false)".to_owned(),
            ),
            (
                Some(written(
                    &[EntryName::Marker, comment_entry(&comment_id())],
                    Some(tombstone),
                )),
                "Written(versions={Marker=EntryVersion(token=v1), \
                 Comment(id=01900000-0000-7000-8000-000000000002)=EntryVersion(token=v1)}, \
                 tombstone=Tombstone(entry=EntryPath(id=01900000-0000-7000-8000-000000000001, \
                 name=Comment(id=01900000-0000-7000-8000-000000000002)), fileName=.pbpurge.1))"
                    .to_owned(),
            ),
        ];
        for (write, expected) in cases {
            assert_eq!(kotlin_text(write.as_ref()), expected);
        }
    }
}
