//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionReads.kt`.
//!
//! Every Kotlin `catch (failure: InterruptedException)` arm here sets the thread's interrupt flag again and rethrows
//! (hazard 12). Rust threads cannot be interrupted, so none is ported; each site carries a `// D5:` marker.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use indexmap::IndexSet;
use time::OffsetDateTime;

use crate::content::TreePath;
use crate::discussion::{
    Accumulator, Anchor, CollectionVisit, Comment, CommentId, CommentRecord, DiscussionAssembly,
    DiscussionId, DiscussionRead, DiscussionReadUnreadable, DiscussionRow, DiscussionRowData,
    DiscussionRows, DiscussionStore, EntriesRead, EntryListing, EntryName, IdentityDigest,
    PageAttachment, Present, RawEntry, RowDerivation, RowReadError, RowUpdate, Stored,
    UnreadableReason,
};
use crate::kt;
use crate::page::{IndexedPage, PageId, PageIndex};
use crate::root::{RootAvailability, RootName, RootedPageId};
use crate::service::{
    DiscussionFullReads, DiscussionReadFailed, DiscussionSyncState, DiscussionSyncStateError,
    RootStoreError, RootUnavailable, ServiceError,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiscussionFacts {
    Missing,
    Unknown,
    Known {
        state: String,
        page_id: Option<PageId>,
        status: Option<String>,
        starter_key: Option<String>,
        author_key: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiscussionClaim {
    Present(DiscussionFacts),
    Absent,
    Unknown,
}

/// Kotlin defaults `starter_kind`, `starter_label` and `quote_preview` to null; every construction here writes them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionSummary {
    pub id: DiscussionId,
    pub state: String,
    pub reason: Option<String>,
    pub page_id: Option<PageId>,
    pub page_path: Option<TreePath>,
    pub status: Option<String>,
    pub anchor_kind: Option<String>,
    pub anchor_hash: Option<String>,
    pub starter_key: Option<String>,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    pub comment_count: i32,
    pub starter_kind: Option<String>,
    pub starter_label: Option<String>,
    pub quote_preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PagedDiscussionSummaries {
    pub discussions: Vec<DiscussionSummary>,
    pub next: Option<DiscussionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DetailPage {
    Absent,
    // Boxed because the read and its summary are far larger than `Absent` (clippy `large_enum_variant`).
    Content(Box<Content>),
}

/// Kotlin `DetailPage.Content`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Content {
    pub read: DiscussionRead,
    pub next_comment: Option<CommentId>,
    pub summary: DiscussionSummary,
}

/// What can fail inside a `DiscussionReads` body before its Kotlin catch routes it: the two lifted conditions, the
/// discussion store's other failures, and the one translated check (DiscussionReads.kt:371).
#[derive(Debug)]
enum ReadFailure {
    Unavailable(RootUnavailable),
    Failed(DiscussionReadFailed),
    /// `Io` or `Other`, never `Unavailable`: `From` lifts that one.
    Store(RootStoreError),
    /// Kotlin's `IllegalStateException` with this message, which detail's catch-all turns into `DiscussionReadFailed`.
    State(&'static str),
}

impl From<RootStoreError> for ReadFailure {
    fn from(failure: RootStoreError) -> Self {
        match failure {
            RootStoreError::Unavailable(unavailable) => Self::Unavailable(unavailable),
            other => Self::Store(other),
        }
    }
}

impl From<RootUnavailable> for ReadFailure {
    fn from(unavailable: RootUnavailable) -> Self {
        Self::Unavailable(unavailable)
    }
}

impl From<DiscussionReadFailed> for ReadFailure {
    fn from(failed: DiscussionReadFailed) -> Self {
        Self::Failed(failed)
    }
}

/// A failure that leaves the service uncaught, as Kotlin's would: the lifted conditions keep their variant, and the
/// rest are `Internal`, the edge 500. Only the lifted two arrive here: every body that can produce the others routes
/// them through [`rethrow_lifted`] first.
impl From<ReadFailure> for ServiceError {
    fn from(failure: ReadFailure) -> Self {
        match failure {
            ReadFailure::Unavailable(unavailable) => Self::RootUnavailable(unavailable),
            ReadFailure::Failed(failed) => Self::DiscussionReadFailed(failed),
            ReadFailure::Store(failure) => Self::from(failure),
            ReadFailure::State(message) => Self::Internal(message.into()),
        }
    }
}

/// The discussion reads behind authorization facts, the page and root lists, and detail: the discussions.db rows while
/// a root is synced, the discussion files otherwise.
pub struct DiscussionReads {
    rows: Arc<dyn DiscussionRows>,
    store: Arc<dyn DiscussionStore>,
    full_reads: Arc<DiscussionFullReads>,
    sync: Arc<DiscussionSyncState>,
    availability: Arc<RootAvailability>,
    #[cfg(test)]
    detail_state_failure: Option<&'static str>,
}

impl DiscussionReads {
    pub const PAGE_LIMIT: i32 = 200;
    pub const ROOT_LIMIT: i32 = 50;
    pub const DETAIL_LIMIT: i32 = 50;

    pub fn new(
        rows: Arc<dyn DiscussionRows>,
        store: Arc<dyn DiscussionStore>,
        full_reads: Arc<DiscussionFullReads>,
        sync: Arc<DiscussionSyncState>,
        availability: Arc<RootAvailability>,
    ) -> Self {
        Self {
            rows,
            store,
            full_reads,
            sync,
            availability,
            #[cfg(test)]
            detail_state_failure: None,
        }
    }

    /// Kotlin defaults `comment` to null; callers pass `None`.
    pub fn facts(
        &self,
        root: &RootName,
        id: &DiscussionId,
        comment: Option<&CommentId>,
    ) -> DiscussionFacts {
        match self.claim(root, id, comment) {
            DiscussionClaim::Present(facts) => facts,
            DiscussionClaim::Absent => DiscussionFacts::Missing,
            DiscussionClaim::Unknown => DiscussionFacts::Unknown,
        }
    }

    /// Kotlin defaults `comment` to null; callers pass `None`.
    pub fn claim(
        &self,
        root: &RootName,
        id: &DiscussionId,
        comment: Option<&CommentId>,
    ) -> DiscussionClaim {
        in_scope(self.sync.current(root));
        if !in_scope(self.sync.is_unsynced(root)) {
            match self.indexed_claim(root, id, comment) {
                Ok(claim) => return claim,
                // D5: DiscussionReads.kt:99 interruption arm not ported
                // hazard 11: Kotlin's catch-all (:102-104): a persistence failure and a decode failure (the
                // IllegalArgumentException of a stored id) both mark the root unsynced with their text and fall through
                // to the files. Kotlin's `RootUnavailable` arm (:97-98) answers `Unknown`, but no rows read can raise
                // one: the rows port fails only with `RowReadError`, and JdbcDiscussionRows never throws
                // `RootUnavailable`. Kotlin's fallback text "discussion facts query failed" is for a failure without a
                // message; a `RowReadError` always has one.
                Err(failure) => in_scope(self.sync.enter(root, &failure.to_string())),
            }
        }
        if !self.available(root) {
            return DiscussionClaim::Unknown;
        }
        match self.files_claim(root, id, comment) {
            Ok(claim) => claim,
            // D5: DiscussionReads.kt:142 interruption arm not ported
            // hazard 11: Kotlin answers `Unknown` from its `RootUnavailable` arm (:140-141) and from its catch-all
            // (:145-146), so this wildcard absorbs the lifted `Unavailable` as well as `Io` and `Other` (D3 rule 3).
            Err(_) => DiscussionClaim::Unknown,
        }
    }

    /// Kotlin's try body at DiscussionReads.kt:92-96.
    fn indexed_claim(
        &self,
        root: &RootName,
        id: &DiscussionId,
        comment: Option<&CommentId>,
    ) -> Result<DiscussionClaim, RowReadError> {
        let Some(row) = self.rows.row(root, id)? else {
            return Ok(if self.available(root) {
                DiscussionClaim::Absent
            } else {
                DiscussionClaim::Unknown
            });
        };
        if !self.available(root) || row.state == "failed" {
            return Ok(DiscussionClaim::Present(DiscussionFacts::Unknown));
        }
        let author_key = match comment {
            Some(comment) => self
                .rows
                .entry(root, id, &comment_entry(comment))?
                .map(|entry| entry.author_key),
            None => None,
        };
        Ok(DiscussionClaim::Present(DiscussionFacts::Known {
            state: row.state,
            page_id: row.page_id,
            status: row.status,
            starter_key: row.starter_key,
            author_key,
        }))
    }

    /// Kotlin's try body at DiscussionReads.kt:108-139.
    fn files_claim(
        &self,
        root: &RootName,
        id: &DiscussionId,
        comment: Option<&CommentId>,
    ) -> Result<DiscussionClaim, RootStoreError> {
        // hazard 3: Kotlin's `buildSet` keeps insertion order. The store only tests membership; `IndexSet` keeps the
        // order anyway.
        let mut only = IndexSet::from([EntryName::Marker]);
        if let Some(comment) = comment {
            only.insert(comment_entry(comment));
        }
        let assembled = self.full_reads.with_narrowed(|| {
            let mut read = self.store.read(root, id, Some(&only))?;
            if matches!(read, EntriesRead::Symlinked(_) | EntriesRead::Failed { .. }) {
                return Ok::<_, RootStoreError>(None);
            }
            Ok(Some(DiscussionAssembly::assemble(
                id,
                &mut read,
                &|it| Some(&it.id) == comment,
                &mut |_| {},
            )))
        })?;
        Ok(match assembled {
            None | Some(DiscussionRead::Failed { .. }) => DiscussionClaim::Unknown,
            Some(DiscussionRead::Absent) => DiscussionClaim::Absent,
            Some(DiscussionRead::Ok { files }) => {
                let marker = files.marker.value.fields();
                let author_key = comment.and_then(|name| {
                    files
                        .comments
                        .iter()
                        .find(|it| it.name == comment_entry(name))
                        .map(|it| IdentityDigest::of(&it.value.author.actor.subject))
                });
                DiscussionClaim::Present(DiscussionFacts::Known {
                    state: "ok".to_owned(),
                    page_id: Some(marker.page.page_id),
                    status: Some(marker.status.wire().to_owned()),
                    starter_key: Some(IdentityDigest::of(&marker.started_by.actor.subject)),
                    author_key,
                })
            }
            Some(DiscussionRead::Unreadable(unreadable)) => {
                if unreadable.reason == UnreadableReason::Symlink {
                    DiscussionClaim::Unknown
                } else {
                    DiscussionClaim::Present(known_without_fields("unreadable", unreadable.page_id))
                }
            }
            Some(DiscussionRead::Incomplete { .. }) => {
                DiscussionClaim::Present(known_without_fields("incomplete", None))
            }
        })
    }

    /// Kotlin defaults `after` to null and `limit` to `PAGE_LIMIT`; callers pass both.
    // hazard 11: Kotlin throws `RootUnavailable` and `DiscussionReadFailed` out of this method; through
    // DiscussionReadProjection.kt:74 and GuardedDiscussionFacade the REST funnel answers them 503 `root_unavailable`
    // (RouteSupport.kt:401) and 503 `content_unreadable` (RouteSupport.kt:453), and MCP's `catchingDiscussionErrors`
    // (PlainbaseMcpServer.kt:219-226) maps them too. Here they are the matching `ServiceError` variants.
    pub fn page_discussions(
        &self,
        root: &RootName,
        page: &IndexedPage,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<PagedDiscussionSummaries, ServiceError> {
        // hazard 11: Kotlin's `require` throws IllegalArgumentException("Failed requirement.") outside every try, which
        // the edge answers 500. Every caller passes a limit DiscussionRequestParser.kt:85-86 and :111 bounded to
        // 1..PAGE_LIMIT, so this panic marks a bug. The bound also keeps `PageAttachment::rows`, which panics outside
        // 1..=200 (its RAW_BATCH_SIZE, equal to PAGE_LIMIT), from ever panicking at :162.
        assert!(
            (1..=Self::PAGE_LIMIT).contains(&limit),
            "Failed requirement."
        );
        in_scope(self.sync.current(root));
        self.require_available(root)?;
        if !in_scope(self.sync.is_unsynced(root)) {
            match PageAttachment::rows(self.rows.as_ref(), root, page, snapshot, after, limit) {
                Ok(paged) => {
                    return Ok(PagedDiscussionSummaries {
                        discussions: paged.rows.iter().map(summary).collect(),
                        next: paged.next,
                    });
                }
                // D5: DiscussionReads.kt:166 interruption arm not ported
                // hazard 11: Kotlin's catch-all (:169-171): a persistence failure and a decode failure both mark the
                // root unsynced with their text, and the files answer. Its `RootUnavailable` rethrow (:164-165) has
                // nothing to rethrow: no rows read can raise one.
                Err(failure) => in_scope(self.sync.enter(root, &failure.to_string())),
            }
        }
        self.page_files(root, page, snapshot, after, limit)
            .map_err(ServiceError::from)
    }

    /// Kotlin defaults `after` to null, `limit` to `ROOT_LIMIT` and `accepts` to accept every summary; callers pass all
    /// three. Kotlin's `accepts` may throw (DiscussionReadProjection.kt:88-92 projects inside it, and the projection
    /// can throw `DiscussionReadFailed` at :260), so here it returns `Err`, which this method returns unchanged: Kotlin
    /// calls it outside every try (:465, :489).
    // hazard 11: Kotlin throws `RootUnavailable` and `DiscussionReadFailed` out of this method; contained as on
    // `page_discussions`, through DiscussionReadProjection.kt:88.
    pub fn root_discussions(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
        accepts: &mut dyn FnMut(&DiscussionSummary) -> Result<bool, ServiceError>,
    ) -> Result<PagedDiscussionSummaries, ServiceError> {
        // hazard 11: as on `page_discussions`; DiscussionRequestParser.kt:85-86 and :111 bound it to 1..ROOT_LIMIT.
        assert!(
            (1..=Self::ROOT_LIMIT).contains(&limit),
            "Failed requirement."
        );
        in_scope(self.sync.current(root));
        self.require_available(root)?;
        if !in_scope(self.sync.is_unsynced(root))
            && let Some(paged) = self.root_rows(root, after, limit, accepts)?
        {
            return Ok(paged);
        }
        self.root_files(root, after, limit, accepts)
    }

    /// Kotlin defaults `after_comment` to null and `limit` to `DETAIL_LIMIT`; callers pass both.
    // hazard 11: Kotlin throws `RootUnavailable` and `DiscussionReadFailed` out of this method; contained as on
    // `page_discussions`, through DiscussionReadProjection.kt:103.
    pub fn detail(
        &self,
        root: &RootName,
        id: &DiscussionId,
        after_comment: Option<&CommentId>,
        limit: i32,
    ) -> Result<DetailPage, ServiceError> {
        // hazard 11: as on `page_discussions`; DiscussionRequestParser.kt:96-97 and :111 bound it to 1..DETAIL_LIMIT.
        assert!(
            (1..=Self::DETAIL_LIMIT).contains(&limit),
            "Failed requirement."
        );
        in_scope(self.sync.current(root));
        self.require_available(root)?;
        // D5: DiscussionReads.kt:208 interruption arm not ported
        // hazard 11: Kotlin's catch (:204-212): `RootUnavailable` and `DiscussionReadFailed` are rethrown, and anything
        // else, a store `Io` or `Other` or the present-discussion check reached from :300, becomes
        // `DiscussionReadFailed` with its text, a 503 rather than the edge 500.
        self.detail_body(root, id, after_comment, limit)
            .map_err(|failure| rethrow_lifted(root, failure).into())
    }

    /// Kotlin's try body at DiscussionReads.kt:201-203.
    fn detail_body(
        &self,
        root: &RootName,
        id: &DiscussionId,
        after_comment: Option<&CommentId>,
        limit: i32,
    ) -> Result<DetailPage, ReadFailure> {
        // The store guards currently prevent the summary check from failing; inject it to test detail's catch.
        #[cfg(test)]
        if let Some(message) = self.detail_state_failure {
            return Err(ReadFailure::State(message));
        }
        let indexed = self.indexed_detail_row(root, id);
        if let Some(projected) = indexed.as_ref().and_then(indexed_detail_projection) {
            return Ok(projected);
        }
        self.full_reads
            .with_permit(|| self.read_window(root, id, after_comment, limit, indexed.as_ref()))
    }

    fn indexed_detail_row(&self, root: &RootName, id: &DiscussionId) -> Option<DiscussionRow> {
        if in_scope(self.sync.is_unsynced(root)) {
            return None;
        }
        match self.rows.row(root, id) {
            Ok(row) => row,
            // D5: DiscussionReads.kt:221 interruption arm not ported
            // hazard 11: Kotlin's catch-all (:224-226): a persistence failure and a decode failure both mark the root
            // unsynced with their text, and detail reads the files.
            Err(failure) => {
                in_scope(self.sync.enter(root, &failure.to_string()));
                None
            }
        }
    }

    fn read_window(
        &self,
        root: &RootName,
        id: &DiscussionId,
        after: Option<&CommentId>,
        limit: i32,
        indexed: Option<&DiscussionRow>,
    ) -> Result<DetailPage, ReadFailure> {
        // hazard 11: Kotlin throws `DiscussionReadFailed` here (:242, :252) and in `readPresentWindow` (:290); detail's
        // catch (:206-207) rethrows it to the caller, so each is an `Err` that `detail` returns as it is.
        for _ in 0..2 {
            match self.store.list_entries(root, id)? {
                EntryListing::Absent => return Ok(DetailPage::Absent),
                EntryListing::Failed { cause } => {
                    return Err(DiscussionReadFailed::new(root.clone(), cause).into());
                }
                EntryListing::Symlinked { entry } => {
                    let count = indexed.map_or(0, |row| row.comment_count);
                    return metadata_unreadable(
                        id,
                        UnreadableReason::Symlink,
                        entry,
                        indexed,
                        count,
                    );
                }
                EntryListing::TooMany { count } => {
                    let entry = format!("{}/", id.value());
                    return metadata_unreadable(
                        id,
                        UnreadableReason::TooManyComments,
                        entry,
                        indexed,
                        count,
                    );
                }
                EntryListing::Present(before) => {
                    if let Some(content) =
                        self.read_present_window(root, id, after, limit, indexed, &before)?
                    {
                        return Ok(DetailPage::Content(Box::new(content)));
                    }
                }
            }
        }
        Err(DiscussionReadFailed::new(
            root.clone(),
            "discussion entries changed during detail read",
        )
        .into())
    }

    fn read_present_window(
        &self,
        root: &RootName,
        id: &DiscussionId,
        after: Option<&CommentId>,
        limit: i32,
        indexed: Option<&DiscussionRow>,
        before: &Present,
    ) -> Result<Option<Content>, ReadFailure> {
        // hazard 2: Kotlin's `it.id.value > after.value` compares the canonical id text in UTF-16 order.
        let names: Vec<&Comment> = before
            .comments
            .iter()
            .filter(|it| {
                after.is_none_or(|after| {
                    kt::cmp_utf16(&it.id.value(), &after.value()) == Ordering::Greater
                })
            })
            .collect();
        let limit = usize::try_from(limit).expect("detail checks the limit is positive");
        // hazard 1: `take` counts list elements, not text units.
        let window: Vec<Comment> = names.iter().take(limit).map(|&it| it.clone()).collect();
        // hazard 3: Kotlin's `setOf(Marker) + window` keeps insertion order; the store only tests membership.
        let mut selected = IndexSet::from([EntryName::Marker]);
        selected.extend(window.iter().cloned().map(EntryName::Comment));
        let (raw, streamed_latest) = if indexed.is_some_and(|row| row.state == "ok") {
            let mut entries = self.store.read(root, id, Some(&selected))?;
            if selected_entries(&mut entries, &selected, before.marker_present).is_none() {
                (None, None)
            } else {
                let assembled = DiscussionAssembly::assemble(
                    id,
                    &mut entries,
                    &|it| window.contains(it),
                    &mut |_| {},
                );
                (Some(assembled), None)
            }
        } else {
            self.stream_entries(root, id, before, &window)?
        };
        // Kotlin reads the listing again before it looks at `raw`.
        let unchanged = matches!(self.store.list_entries(root, id)?, EntryListing::Present(now) if now == *before);
        let Some(raw) = raw.filter(|_| unchanged) else {
            return Ok(None);
        };
        if let DiscussionRead::Failed { cause } = &raw {
            return Err(DiscussionReadFailed::new(root.clone(), cause.clone()).into());
        }
        let next = names
            .get(limit)
            .and(window.last())
            .map(|last| last.id.clone());
        // hazard 2: `maxOrNull` over epoch milliseconds compares `Long`s, which `max` on `i64` does too.
        let selected_latest = match &raw {
            DiscussionRead::Ok { files } => files
                .comments
                .iter()
                .flat_map(|stored| comment_times(&stored.value))
                .max(),
            _ => None,
        };
        let latest = [
            streamed_latest,
            indexed.and_then(|row| row.updated),
            selected_latest,
        ]
        .into_iter()
        .flatten()
        .max();
        // The present-discussion check (:371) is reached from here (:300); detail's catch turns it into
        // `DiscussionReadFailed`.
        let fresh = file_summary(id, &raw, before.comment_count, latest)?;
        let projected = if matches!(raw, DiscussionRead::Unreadable(_)) {
            DiscussionSummary {
                page_id: fresh.page_id.or(indexed.and_then(|row| row.page_id)),
                page_path: indexed.and_then(|row| row.page_path.clone()),
                ..fresh
            }
        } else {
            fresh
        };
        Ok(Some(Content {
            read: raw,
            next_comment: next,
            summary: projected,
        }))
    }

    fn stream_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
        listing: &Present,
        window: &[Comment],
    ) -> Result<(Option<DiscussionRead>, Option<i64>), ReadFailure> {
        // hazard 3: Kotlin's `setOf(EntryName.Marker)` and `setOf(name)` hold one element, so order cannot matter.
        let marker_only = IndexSet::from([EntryName::Marker]);
        let mut marker_read = self.store.read_known_entry(root, id, &EntryName::Marker)?;
        let Some(marker_entries) =
            selected_entries(&mut marker_read, &marker_only, listing.marker_present)
        else {
            return Ok((None, None));
        };
        // hazard 3: Kotlin's `toSet` is only tested for membership.
        let chosen: HashSet<&Comment> = window.iter().collect();
        let retain = |it: &Comment| chosen.contains(it);
        let mut latest: Option<i64> = None;
        // hazard 2: `maxOrNull` over epoch milliseconds compares `Long`s, which `max` on `i64` does too.
        let mut on_comment = |stored: &Stored<CommentRecord>| {
            latest = latest.into_iter().chain(comment_times(&stored.value)).max();
        };
        let mut accumulator = Accumulator::new(id.clone(), &retain, &mut on_comment);
        for entry in marker_entries {
            accumulator.accept(entry);
        }
        for name in &listing.comments {
            let entry_name = EntryName::Comment(name.clone());
            let mut read = self.store.read_known_entry(root, id, &entry_name)?;
            let Some(entries) = selected_entries(&mut read, &IndexSet::from([entry_name]), false)
            else {
                return Ok((None, None));
            };
            for entry in entries {
                accumulator.accept(entry);
            }
        }
        let assembled = accumulator.finish();
        Ok((Some(assembled), latest))
    }

    fn page_files(
        &self,
        root: &RootName,
        page: &IndexedPage,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<PagedDiscussionSummaries, ReadFailure> {
        let limit = usize::try_from(limit).expect("page_discussions checks the limit is positive");
        // hazard 2: Kotlin's `PriorityQueue(limit + 1, compareByDescending { it.id.value })` keeps the largest id text
        // at its head; `ById` orders by that text in UTF-16 order, and `BinaryHeap`, a max-heap, keeps the same head.
        let mut selected: BinaryHeap<ById<DiscussionSummary>> =
            BinaryHeap::with_capacity(limit + 1);
        let mut survivors = 0_usize;
        self.visit(root, &mut |id, _| {
            if after.is_some_and(|after| id_order(id, after) != Ordering::Greater) {
                return Ok(());
            }
            let Some(update) = self
                .full_reads
                .with_narrowed(|| self.marker_update(root, id))?
            else {
                return Ok(());
            };
            if update.state() == Some("incomplete") {
                return Ok(());
            }
            let Some(row) = to_discussion_row(update, root, id)? else {
                return Ok(());
            };
            if row.page_id.is_none() && row.page_path.is_none() {
                return Ok(());
            }
            if belongs_to_page(&row, root, page, snapshot) {
                let candidate = ById::new(id, summary(&row));
                survivors += 1;
                if selected.len() < limit {
                    selected.push(candidate);
                } else if selected
                    .peek()
                    .is_some_and(|largest| candidate.cmp(largest) == Ordering::Less)
                {
                    selected.pop();
                    selected.push(candidate);
                }
            }
            Ok(())
        })?;
        // hazard 2: Kotlin's `sortedBy { it.id.value }`; `into_sorted_vec` sorts ascending in the same order.
        let candidates: Vec<DiscussionSummary> = selected
            .into_sorted_vec()
            .into_iter()
            .map(|entry| entry.item)
            .collect();
        let mut summaries = Vec::new();
        for candidate in &candidates {
            let Some(full) = self.full_summary(root, &candidate.id)? else {
                continue;
            };
            if full.state == "failed" {
                summaries.push(DiscussionSummary {
                    page_id: candidate.page_id,
                    page_path: candidate.page_path.clone(),
                    status: candidate.status.clone(),
                    anchor_kind: candidate.anchor_kind.clone(),
                    anchor_hash: candidate.anchor_hash.clone(),
                    starter_key: candidate.starter_key.clone(),
                    ..full
                });
            } else if full.page_id == Some(page.id)
                || (full.page_path.as_ref() == Some(&page.path)
                    && full
                        .page_id
                        .and_then(|it| {
                            snapshot.page_at(&RootedPageId {
                                root: root.clone(),
                                id: it,
                            })
                        })
                        .is_none())
            {
                summaries.push(full);
            }
        }
        let next = if survivors > limit {
            candidates.last().map(|last| last.id.clone())
        } else {
            None
        };
        Ok(PagedDiscussionSummaries {
            discussions: summaries,
            next,
        })
    }

    /// Kotlin's narrowed read inside the page visit (DiscussionReads.kt:385-402).
    fn marker_update(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<RowUpdate>, ReadFailure> {
        // hazard 3: Kotlin's `setOf(EntryName.Marker)` holds one element, so order cannot matter.
        let only = IndexSet::from([EntryName::Marker]);
        // D5: DiscussionReads.kt:390 interruption arm not ported
        // hazard 11: Kotlin's try (:386-395): `RootUnavailable` is rethrown, and any other store failure becomes
        // `DiscussionReadFailed` with its text, which stops the visit (:539-542 rethrows it).
        let mut marker = self
            .store
            .read(root, id, Some(&only))
            .map_err(|failure| rethrow_lifted(root, failure.into()))?;
        // hazard 11: Kotlin throws `DiscussionReadFailed` out of the visitor for a failed or symlinked marker
        // (:397-398); `visit` (:541-542) rethrows it, so `page_discussions` returns it.
        match &marker {
            EntriesRead::Failed { cause } => {
                Err(DiscussionReadFailed::new(root.clone(), cause.clone()).into())
            }
            EntriesRead::Symlinked(_) => {
                Err(DiscussionReadFailed::new(root.clone(), "symlink").into())
            }
            EntriesRead::Absent => Ok(None),
            EntriesRead::TooMany(_) | EntriesRead::Present { .. } => {
                Ok(Some(RowDerivation::derive(id, &mut marker).update))
            }
        }
    }

    fn root_files(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
        accepts: &mut dyn FnMut(&DiscussionSummary) -> Result<bool, ServiceError>,
    ) -> Result<PagedDiscussionSummaries, ServiceError> {
        let limit = usize::try_from(limit).expect("root_discussions checks the limit is positive");
        // hazard 14: Kotlin `Int` arithmetic; `limit` is at most ROOT_LIMIT, so `4 * limit + 1` cannot overflow.
        let cap = 4 * limit + 1;
        // hazard 2: Kotlin's `PriorityQueue(cap, compareByDescending { it.value })`, as in `page_files`.
        let mut selected: BinaryHeap<ById<DiscussionId>> = BinaryHeap::with_capacity(cap);
        let mut count = 0_usize;
        self.visit(root, &mut |id, _| {
            if after.is_some_and(|after| id_order(id, after) != Ordering::Greater) {
                return Ok(());
            }
            count += 1;
            let entry = ById::new(id, id.clone());
            if selected.len() < cap {
                selected.push(entry);
            } else if selected
                .peek()
                .is_some_and(|largest| entry.cmp(largest) == Ordering::Less)
            {
                selected.pop();
                selected.push(entry);
            }
            Ok(())
        })?;
        // hazard 2: Kotlin's `sortedBy { it.value }`; `into_sorted_vec` sorts ascending in the same order.
        let ids: Vec<DiscussionId> = selected
            .into_sorted_vec()
            .into_iter()
            .map(|entry| entry.item)
            .collect();
        let mut output = Vec::with_capacity(limit);
        let mut inspected = 0_usize;
        while inspected < (4 * limit).min(ids.len()) && output.len() < limit {
            let summary = self.full_summary(root, &ids[inspected])?;
            inspected += 1;
            if let Some(summary) = summary
                && accepts(&summary)?
            {
                output.push(summary);
            }
        }
        // `inspected` is at least 1 here: a positive `count` put an id in `selected`, so the loop ran.
        let next = (inspected < count).then(|| ids[inspected - 1].clone());
        Ok(PagedDiscussionSummaries {
            discussions: output,
            next,
        })
    }

    /// `None` when a rows query failed, so the files must answer.
    fn root_rows(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
        accepts: &mut dyn FnMut(&DiscussionSummary) -> Result<bool, ServiceError>,
    ) -> Result<Option<PagedDiscussionSummaries>, ServiceError> {
        let limit = usize::try_from(limit).expect("root_discussions checks the limit is positive");
        let mut output = Vec::with_capacity(limit);
        let mut cursor = after.cloned();
        let mut inspected = 0_usize;
        // hazard 14: Kotlin `Int` arithmetic; `limit` is at most ROOT_LIMIT, so nothing here can overflow.
        let budget = 4 * limit;
        while inspected < budget && output.len() < limit {
            let batch_limit = (limit - output.len()).min(budget - inspected);
            let rows_limit = i32::try_from(batch_limit).expect("a batch is at most 4 * ROOT_LIMIT");
            let Some(batch) = self.query_rows(root, || {
                self.rows.rows_after(root, cursor.as_ref(), rows_limit)
            }) else {
                return Ok(None);
            };
            if batch.is_empty() {
                return Ok(Some(PagedDiscussionSummaries {
                    discussions: output,
                    next: None,
                }));
            }
            let fetched = batch.len();
            for row in batch {
                inspected += 1;
                cursor = Some(row.id.clone());
                let candidate = summary(&row);
                if accepts(&candidate)? {
                    output.push(candidate);
                }
            }
            if fetched < batch_limit {
                return Ok(Some(PagedDiscussionSummaries {
                    discussions: output,
                    next: None,
                }));
            }
        }
        let next = match cursor {
            Some(cursor) => {
                let Some(ids) = self.query_rows(root, || self.rows.ids(root, Some(&cursor), 1))
                else {
                    return Ok(None);
                };
                (!ids.is_empty()).then_some(cursor)
            }
            None => None,
        };
        Ok(Some(PagedDiscussionSummaries {
            discussions: output,
            next,
        }))
    }

    /// `None` when `query` failed and the root is now unsynced.
    fn query_rows<T>(
        &self,
        root: &RootName,
        query: impl FnOnce() -> Result<T, RowReadError>,
    ) -> Option<T> {
        match query() {
            Ok(value) => Some(value),
            // D5: DiscussionReads.kt:509 interruption arm not ported
            // hazard 11: Kotlin's catch-all (:512-514): a persistence failure and a decode failure both mark the root
            // unsynced with their text, and the files answer. Its rethrows of `RootUnavailable`, `DiscussionReadFailed`
            // and `AbsenceUnverified` (:503-508) have nothing to rethrow: no rows query can raise them.
            Err(failure) => {
                in_scope(self.sync.enter(root, &failure.to_string()));
                None
            }
        }
    }

    // hazard 11: Kotlin rethrows `RootUnavailable` (:527-528) out of the lists; contained as on `page_discussions`.
    fn full_summary(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<DiscussionSummary>, RootUnavailable> {
        let summary = self.full_reads.with_full_read(root, id, |mut read| {
            let derived = RowDerivation::derive(id, &mut read);
            Ok::<_, RootStoreError>(match derived.update {
                RowUpdate::Delete => None,
                RowUpdate::Unknown { cause } => Some(failed_summary(id, cause)),
                RowUpdate::Failed { reason } => Some(failed_summary(id, reason)),
                RowUpdate::Upsert(upsert) => Some(to_summary(&upsert.row, id)),
            })
        });
        match summary {
            Ok(summary) => Ok(summary),
            Err(RootStoreError::Unavailable(unavailable)) => Err(unavailable),
            // D5: DiscussionReads.kt:529 interruption arm not ported
            // hazard 11: Kotlin's catch-all (:532-533): a store `Io` or `Other` failure becomes a failed summary with
            // its text. Kotlin's fallback text "discussion read failed" is for a failure without a message; a Rust
            // error always has one.
            Err(failure) => Ok(Some(failed_summary(id, failure.to_string()))),
        }
    }

    /// Hands each discussion id to `visitor`. A visitor failure stops the walk and is returned before the store's own
    /// answer is looked at, so the caller skips everything after the visit, as Kotlin's throw out of the visitor did.
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> Result<(), ReadFailure>,
    ) -> Result<(), ReadFailure> {
        let mut kept = None;
        let visited = self
            .store
            .visit(root, &mut |id, symlinked| match visitor(id, symlinked) {
                Ok(()) => ControlFlow::Continue(()),
                Err(failure) => {
                    kept = Some(failure);
                    ControlFlow::Break(())
                }
            });
        // D5: DiscussionReads.kt:543 interruption arm not ported
        // hazard 11: Kotlin's catch (:539-547): `RootUnavailable` and `DiscussionReadFailed`, from the visitor or the
        // store, are rethrown, and any other failure becomes `DiscussionReadFailed` with its text.
        if let Some(failure) = kept {
            return Err(rethrow_lifted(root, failure));
        }
        // hazard 11: Kotlin throws `DiscussionReadFailed` for a symlinked or failed walk (:553-554), outside every try
        // in the lists; contained as on `page_discussions`.
        match visited.map_err(|failure| rethrow_lifted(root, failure.into()))? {
            CollectionVisit::Visited { .. } | CollectionVisit::Absent => Ok(()),
            CollectionVisit::Symlinked => {
                Err(DiscussionReadFailed::new(root.clone(), "symlink").into())
            }
            CollectionVisit::Failed { cause } => {
                Err(DiscussionReadFailed::new(root.clone(), cause).into())
            }
        }
    }

    fn available(&self, root: &RootName) -> bool {
        self.availability.current().is_available(root)
    }

    // hazard 11: Kotlin throws `RootUnavailable` outside every try; contained as on `page_discussions`.
    fn require_available(&self, root: &RootName) -> Result<(), RootUnavailable> {
        match self.availability.current().unavailable().get(root) {
            None => Ok(()),
            Some(unavailable) => Err(RootUnavailable {
                root: root.clone(),
                reason: unavailable.cause,
            }),
        }
    }
}

/// Kotlin's catch that rethrows `RootUnavailable` and `DiscussionReadFailed` and turns any other failure into
/// `DiscussionReadFailed(root, message)` (DiscussionReads.kt:204-212, :388-394, :539-547). Kotlin passes no cause, so
/// none is kept. Kotlin's fallback texts are for a failure without a message; a Rust error always has one.
fn rethrow_lifted(root: &RootName, failure: ReadFailure) -> ReadFailure {
    match failure {
        lifted @ (ReadFailure::Unavailable(_) | ReadFailure::Failed(_)) => lifted,
        ReadFailure::Store(failure) => {
            DiscussionReadFailed::new(root.clone(), failure.to_string()).into()
        }
        ReadFailure::State(message) => DiscussionReadFailed::new(root.clone(), message).into(),
    }
}

/// A sync-state answer for a root that must be in the scope.
// hazard 11: Kotlin's refusal is an IllegalArgumentException from `DiscussionSyncState`, raised first by the `current`
// call at :89, :158, :183 and :198, outside every try. GuardedDiscussionFacade and the routes do not catch it, so it
// reaches the StatusPages catch-all 500 (KtorServer.kt:605), and MCP's `catchingDiscussionErrors` answers it
// `internal`, as each edge answers a panic. It marks a bug, so this panics with the same message. The later
// `isUnsynced` and `enter` calls cannot refuse: the scope never changes and `current` already passed for the same root.
fn in_scope<T>(answer: Result<T, DiscussionSyncStateError>) -> T {
    answer.unwrap_or_else(|refused| panic!("{refused}"))
}

fn comment_entry(comment: &CommentId) -> EntryName {
    EntryName::Comment(Comment {
        id: comment.clone(),
    })
}

fn known_without_fields(state: &str, page_id: Option<PageId>) -> DiscussionFacts {
    DiscussionFacts::Known {
        state: state.to_owned(),
        page_id,
        status: None,
        starter_key: None,
        author_key: None,
    }
}

fn indexed_detail_projection(row: &DiscussionRow) -> Option<DetailPage> {
    if !matches!(row.state.as_str(), "unreadable" | "failed") {
        return None;
    }
    let read = DiscussionRead::Unreadable(DiscussionReadUnreadable {
        reason: UnreadableReason::BadValue,
        entry: row
            .reason
            .clone()
            .unwrap_or_else(|| "discussion".to_owned()),
        page_id: row.page_id,
        detail: None,
    });
    Some(DetailPage::Content(Box::new(Content {
        read,
        next_comment: None,
        summary: summary(row),
    })))
}

fn metadata_unreadable(
    id: &DiscussionId,
    reason: UnreadableReason,
    entry: String,
    indexed: Option<&DiscussionRow>,
    comment_count: i32,
) -> Result<DetailPage, ReadFailure> {
    let read = DiscussionRead::Unreadable(DiscussionReadUnreadable {
        reason,
        entry,
        page_id: indexed.and_then(|row| row.page_id),
        detail: None,
    });
    let projected = DiscussionSummary {
        page_path: indexed.and_then(|row| row.page_path.clone()),
        ..file_summary(id, &read, comment_count, None)?
    };
    Ok(DetailPage::Content(Box::new(Content {
        read,
        next_comment: None,
        summary: projected,
    })))
}

/// Kotlin's `hasSelected`, returning the entries: those of `read` when it is present and holds exactly the `selected`
/// names, the marker only when `marker_present`. Returning them replaces Kotlin's later `as EntriesRead.Present` casts.
// hazard 3: Kotlin compares two sets with `==`, which ignores order; `HashSet` equality does too.
fn selected_entries<'a>(
    read: &'a mut EntriesRead,
    selected: &IndexSet<EntryName>,
    marker_present: bool,
) -> Option<&'a mut Vec<RawEntry>> {
    let EntriesRead::Present { entries, .. } = read else {
        return None;
    };
    let read_names: HashSet<&EntryName> = entries.iter().map(|entry| &entry.name).collect();
    let wanted: HashSet<&EntryName> = selected
        .iter()
        .filter(|it| **it != EntryName::Marker || marker_present)
        .collect();
    (read_names == wanted).then_some(entries)
}

fn file_summary(
    id: &DiscussionId,
    read: &DiscussionRead,
    count: i32,
    latest: Option<i64>,
) -> Result<DiscussionSummary, ReadFailure> {
    match read {
        DiscussionRead::Ok { files } => {
            let marker = files.marker.value.fields();
            // hazard 2: `maxOrNull` over epoch milliseconds compares `Long`s, which `max` on `i64` does too.
            let updated = [
                Some(epoch_millis(marker.created)),
                marker
                    .status_change
                    .as_ref()
                    .map(|change| epoch_millis(change.at)),
                marker
                    .reattachment
                    .as_ref()
                    .map(|reattachment| epoch_millis(reattachment.at)),
                latest,
            ]
            .into_iter()
            .flatten()
            .max();
            let anchor_kind = match marker.anchor {
                Anchor::Page { .. } => "page",
                Anchor::Quote(_) => "quote",
            };
            let quote = match (&marker.reattachment, &marker.anchor) {
                (Some(reattachment), _) => Some(&reattachment.anchor.capture),
                (None, Anchor::Quote(quote)) => Some(&quote.capture),
                (None, Anchor::Page { .. }) => None,
            };
            Ok(DiscussionSummary {
                id: id.clone(),
                state: "ok".to_owned(),
                reason: None,
                page_id: Some(marker.page.page_id),
                page_path: Some(marker.page.path.clone()),
                status: Some(marker.status.wire().to_owned()),
                anchor_kind: Some(anchor_kind.to_owned()),
                anchor_hash: Some(files.marker.version.token.clone()),
                starter_key: Some(IdentityDigest::of(&marker.started_by.actor.subject)),
                created: Some(epoch_millis(marker.created)),
                updated,
                comment_count: count,
                starter_kind: Some(marker.started_by.kind.wire().to_owned()),
                starter_label: Some(RowDerivation::clip_utf8(&marker.started_by.actor.label)),
                quote_preview: quote
                    .map(|capture| RowDerivation::clip_utf8(&capture.fields().quote)),
            })
        }
        DiscussionRead::Incomplete { .. } => Ok(bare_summary(id, "incomplete", None, None, count)),
        DiscussionRead::Unreadable(unreadable) => Ok(bare_summary(
            id,
            "unreadable",
            Some(format!("{}:{}", unreadable.reason.wire(), unreadable.entry)),
            unreadable.page_id,
            count,
        )),
        // hazard 11: the Kotlin `IllegalStateException` (:371). It sits inside detail's try, which answers it as
        // `DiscussionReadFailed` (a 503), so it is an `Err`, not a panic.
        DiscussionRead::Absent | DiscussionRead::Failed { .. } => Err(ReadFailure::State(
            "detail summary requires a present discussion",
        )),
    }
}

/// A summary with only its id, state, reason, page id and count; Kotlin passes null for the rest.
fn bare_summary(
    id: &DiscussionId,
    state: &str,
    reason: Option<String>,
    page_id: Option<PageId>,
    comment_count: i32,
) -> DiscussionSummary {
    DiscussionSummary {
        id: id.clone(),
        state: state.to_owned(),
        reason,
        page_id,
        page_path: None,
        status: None,
        anchor_kind: None,
        anchor_hash: None,
        starter_key: None,
        created: None,
        updated: None,
        comment_count,
        starter_kind: None,
        starter_label: None,
        quote_preview: None,
    }
}

/// Kotlin's file-level `failedSummary`.
fn failed_summary(id: &DiscussionId, reason: String) -> DiscussionSummary {
    bare_summary(id, "failed", Some(reason), None, 0)
}

/// The epoch milliseconds of a comment's creation, edit and retraction.
fn comment_times(comment: &CommentRecord) -> impl Iterator<Item = i64> {
    [
        Some(comment.created),
        comment.edited_at,
        comment.retraction.as_ref().map(|retraction| retraction.at),
    ]
    .into_iter()
    .flatten()
    .map(epoch_millis)
}

/// Kotlin `Instant.toEpochMilliseconds()`: floored, so an instant before 1970 rounds down.
fn epoch_millis(instant: OffsetDateTime) -> i64 {
    i64::try_from(instant.unix_timestamp_nanos().div_euclid(1_000_000))
        .expect("the time crate's year range fits in i64 milliseconds")
}

fn summary(row: &DiscussionRow) -> DiscussionSummary {
    DiscussionSummary {
        id: row.id.clone(),
        state: row.state.clone(),
        reason: row.reason.clone(),
        page_id: row.page_id,
        page_path: row.page_path.clone(),
        status: row.status.clone(),
        anchor_kind: row.anchor_kind.clone(),
        anchor_hash: row.anchor_hash.clone(),
        starter_key: row.starter_key.clone(),
        created: row.created,
        updated: row.updated,
        comment_count: row.comment_count,
        starter_kind: row.starter_kind.clone(),
        starter_label: row.starter_label.clone(),
        quote_preview: row.quote_preview.clone(),
    }
}

/// Kotlin's `RowUpdate.toDiscussionRow`.
// hazard 11: Kotlin throws `DiscussionReadFailed` (:585-586) inside the page visitor; `visit` (:541-542) rethrows it,
// so `page_discussions` returns it.
fn to_discussion_row(
    update: RowUpdate,
    root: &RootName,
    id: &DiscussionId,
) -> Result<Option<DiscussionRow>, DiscussionReadFailed> {
    match update {
        RowUpdate::Delete => Ok(None),
        RowUpdate::Unknown { cause } => Err(DiscussionReadFailed::new(root.clone(), cause)),
        RowUpdate::Failed { reason } => Err(DiscussionReadFailed::new(root.clone(), reason)),
        RowUpdate::Upsert(upsert) => Ok(Some(to_row(to_summary(&upsert.row, id), root))),
    }
}

/// Kotlin's `DiscussionSummary.toRow`, with no stamp.
fn to_row(summary: DiscussionSummary, root: &RootName) -> DiscussionRow {
    DiscussionRow {
        root: root.clone(),
        id: summary.id,
        state: summary.state,
        reason: summary.reason,
        stamp: None,
        page_id: summary.page_id,
        page_path: summary.page_path,
        status: summary.status,
        anchor_kind: summary.anchor_kind,
        anchor_hash: summary.anchor_hash,
        starter_key: summary.starter_key,
        created: summary.created,
        updated: summary.updated,
        comment_count: summary.comment_count,
        starter_kind: summary.starter_kind,
        starter_label: summary.starter_label,
        quote_preview: summary.quote_preview,
    }
}

/// Kotlin's `DiscussionRowData.toSummary`.
fn to_summary(row: &DiscussionRowData, id: &DiscussionId) -> DiscussionSummary {
    DiscussionSummary {
        id: id.clone(),
        state: row.state.clone(),
        reason: row.reason.clone(),
        page_id: row.page_id,
        page_path: row.page_path.clone(),
        status: row.status.clone(),
        anchor_kind: row.anchor_kind.clone(),
        anchor_hash: row.anchor_hash.clone(),
        starter_key: row.starter_key.clone(),
        created: row.created,
        updated: row.updated,
        comment_count: row.comment_count,
        starter_kind: row.starter_kind.clone(),
        starter_label: row.starter_label.clone(),
        quote_preview: row.quote_preview.clone(),
    }
}

/// Kotlin's `belongsToPage`. A null page id counts as "names no live page", which is Kotlin's `!= false` on a null
/// test.
fn belongs_to_page(
    row: &DiscussionRow,
    root: &RootName,
    page: &IndexedPage,
    snapshot: &PageIndex,
) -> bool {
    row.page_id == Some(page.id)
        || (row.page_path.as_ref() == Some(&page.path)
            && row.page_id.is_none_or(|id| {
                snapshot
                    .page_at(&RootedPageId {
                        root: root.clone(),
                        id,
                    })
                    .is_none()
            }))
}

/// Kotlin's `id.value <= after.value` and `id.value < ...`.
// hazard 2: Kotlin compares the canonical id text, a `String`, in UTF-16 order: `kt::cmp_utf16`. On canonical
// lowercase UUID text that is also the order of the UUIDs.
fn id_order(a: &DiscussionId, b: &DiscussionId) -> Ordering {
    kt::cmp_utf16(&a.value(), &b.value())
}

/// A heap entry ordered by its discussion id text, as Kotlin's queue comparators `{ it.id.value }` and `{ it.value }`.
struct ById<T> {
    key: String,
    item: T,
}

impl<T> ById<T> {
    fn new(id: &DiscussionId, item: T) -> Self {
        Self {
            key: id.value(),
            item,
        }
    }
}

impl<T> PartialEq for ById<T> {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl<T> Eq for ById<T> {}

impl<T> PartialOrd for ById<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for ById<T> {
    // hazard 2: UTF-16 order of the id text, as Kotlin's `String` comparator.
    fn cmp(&self, other: &Self) -> Ordering {
        kt::cmp_utf16(&self.key, &other.key)
    }
}

// Every Kotlin test of `DiscussionReads` needs the real adapters (`LocalDiscussionStore`, `JdbcDiscussionRows`) or
// `DiscussionWorld` (`ledger/domain/service.md`, "Round 6 U2 DiscussionReads"). The tests below are Rust-only, over
// fakes of the two ports; one that names a Kotlin test makes that test's assertions over the fakes.
#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::atomic::{AtomicUsize, Ordering as Count};
    use std::time::Duration;

    use indexmap::IndexMap;
    use time::{Date, Month};

    use super::*;
    use crate::discussion::{
        Actor, Author, AuthorKind, BootTombstone, CachedMatch, DiscussionCodec, DiscussionIdError,
        DiscussionPersistenceFailure, DiscussionRecord, DiscussionRecordFields, DiscussionStatus,
        EntryPath, EntryPut, EntryRow, EntryVersion, FrontmatterExtras, PageRef, RowWriterBody,
        Stamp, StoreWrite, Symlinked, Tombstone,
    };
    use crate::kt::SystemClock;
    use crate::page::{Frontmatter, RootSection};
    use crate::principal::SubjectKey;
    use crate::root::UnavailableCause;
    use crate::service::RootSync;

    type Files = Vec<(EntryName, Vec<u8>)>;
    type ReadHook = Box<
        dyn Fn(&DiscussionId, bool) -> Option<Result<EntriesRead, RootStoreError>> + Send + Sync,
    >;
    type ListingHook =
        Box<dyn Fn(usize) -> Option<Result<EntryListing, RootStoreError>> + Send + Sync>;
    type VisitAnswer = Box<dyn Fn() -> Result<CollectionVisit, RootStoreError> + Send + Sync>;

    /// The discussion files of one root in memory, each id's entries in the order given; the walk visits the ids in
    /// that order. A hook replaces an answer: `read` sees the id and whether the read is full (`only` is `None`), and
    /// `listing` sees how many listings came before it. Any write fails the test.
    #[derive(Default)]
    struct FakeStore {
        files: IndexMap<DiscussionId, Files>,
        read: Option<ReadHook>,
        listing: Option<ListingHook>,
        /// The store's answer after its walk, whether the walk ran to the end or was stopped.
        visit_answer: Option<VisitAnswer>,
        reads: AtomicUsize,
        full_reads: AtomicUsize,
        visited: AtomicUsize,
        listings: AtomicUsize,
    }

    impl FakeStore {
        fn with(files: impl IntoIterator<Item = (DiscussionId, Files)>) -> Self {
            Self {
                files: files.into_iter().collect(),
                ..Self::default()
            }
        }
    }

    impl DiscussionStore for FakeStore {
        fn visit(
            &self,
            _: &RootName,
            visitor: &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
        ) -> Result<CollectionVisit, RootStoreError> {
            let mut count = 0;
            for id in self.files.keys() {
                self.visited.fetch_add(1, Count::SeqCst);
                count += 1;
                if visitor(id, false).is_break() {
                    break;
                }
            }
            match &self.visit_answer {
                Some(answer) => answer(),
                None => Ok(CollectionVisit::Visited { count }),
            }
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
            self.reads.fetch_add(1, Count::SeqCst);
            if only.is_none() {
                self.full_reads.fetch_add(1, Count::SeqCst);
            }
            if let Some(answer) = self.read.as_ref().and_then(|hook| hook(id, only.is_none())) {
                return answer;
            }
            let Some(entries) = self.files.get(id) else {
                return Ok(EntriesRead::Absent);
            };
            let comments = entries
                .iter()
                .filter(|(name, _)| matches!(name, EntryName::Comment(_)))
                .count();
            Ok(EntriesRead::Present {
                entries: entries
                    .iter()
                    .filter(|(name, _)| only.is_none_or(|only| only.contains(name)))
                    .map(|(name, bytes)| {
                        RawEntry::new(name.clone(), bytes.clone(), version(bytes), true, None)
                    })
                    .collect(),
                comment_count: i32::try_from(comments).unwrap(),
            })
        }

        fn list_entries(
            &self,
            _: &RootName,
            id: &DiscussionId,
        ) -> Result<EntryListing, RootStoreError> {
            let before = self.listings.fetch_add(1, Count::SeqCst);
            if let Some(answer) = self.listing.as_ref().and_then(|hook| hook(before)) {
                return answer;
            }
            let Some(entries) = self.files.get(id) else {
                return Ok(EntryListing::Absent);
            };
            let mut comments: Vec<Comment> = entries
                .iter()
                .filter_map(|(name, _)| match name {
                    EntryName::Comment(comment) => Some(comment.clone()),
                    EntryName::Marker => None,
                })
                .collect();
            comments.sort_by_key(Comment::file_name);
            Ok(EntryListing::Present(Present {
                marker_present: entries.iter().any(|(name, _)| *name == EntryName::Marker),
                comment_count: i32::try_from(comments.len()).unwrap(),
                comments,
            }))
        }

        fn create_files(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: Vec<EntryPut>,
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("create_files")
        }

        fn replace(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
            _: &[u8],
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("replace")
        }

        fn purge(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("purge")
        }

        fn restore(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            unreachable!("restore")
        }

        fn discard(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            unreachable!("discard")
        }
    }

    /// The rows port over fixed rows and entries of one root. `rows_after`, `ids` and `on_page_raw` keep the cursor,
    /// order and limit of JdbcDiscussionRows' SQL (`id > ? ORDER BY id LIMIT ?`). `failure` fails every read, and
    /// `fail_ids` only `ids`. Any write fails the test.
    #[derive(Default)]
    struct FakeRows {
        rows: Vec<DiscussionRow>,
        entries: Vec<EntryRow>,
        failure: Option<fn() -> RowReadError>,
        fail_ids: bool,
        reads: AtomicUsize,
    }

    impl FakeRows {
        fn read(&self) -> Result<(), RowReadError> {
            self.reads.fetch_add(1, Count::SeqCst);
            self.failure.map_or(Ok(()), |failure| Err(failure()))
        }

        fn after(
            &self,
            after: Option<&DiscussionId>,
            limit: i32,
            keep: impl Fn(&DiscussionRow) -> bool,
        ) -> Vec<DiscussionRow> {
            let mut matched: Vec<DiscussionRow> = self
                .rows
                .iter()
                .filter(|row| keep(row) && after.is_none_or(|after| row.id.uuid() > after.uuid()))
                .cloned()
                .collect();
            matched.sort_by_key(|row| row.id.uuid());
            matched.truncate(usize::try_from(limit).unwrap());
            matched
        }
    }

    impl DiscussionRows for FakeRows {
        fn write(&self, _: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("write")
        }

        fn try_write(&self, _: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
            unreachable!("try_write")
        }

        fn page_count(&self, _: &RootName, _: PageId) -> Result<i32, DiscussionPersistenceFailure> {
            unreachable!("page_count")
        }

        fn row(
            &self,
            _: &RootName,
            id: &DiscussionId,
        ) -> Result<Option<DiscussionRow>, RowReadError> {
            self.read()?;
            Ok(self.rows.iter().find(|row| row.id == *id).cloned())
        }

        fn entry(
            &self,
            _: &RootName,
            id: &DiscussionId,
            name: &EntryName,
        ) -> Result<Option<EntryRow>, RowReadError> {
            self.read()?;
            Ok(self
                .entries
                .iter()
                .find(|entry| entry.id == *id && entry.name == *name)
                .cloned())
        }

        fn on_page_raw(
            &self,
            _: &RootName,
            page_id: PageId,
            path: &TreePath,
            after: Option<&DiscussionId>,
            limit: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            self.read()?;
            Ok(self.after(after, limit, |row| {
                (row.page_id == Some(page_id) || row.page_path.as_ref() == Some(path))
                    && matches!(row.state.as_str(), "ok" | "unreadable" | "failed")
            }))
        }

        fn ids(
            &self,
            _: &RootName,
            after: Option<&DiscussionId>,
            limit: i32,
        ) -> Result<Vec<DiscussionId>, RowReadError> {
            self.read()?;
            if self.fail_ids {
                return Err(persistence());
            }
            Ok(self
                .after(after, limit, |_| true)
                .into_iter()
                .map(|row| row.id)
                .collect())
        }

        fn rows_after(
            &self,
            _: &RootName,
            after: Option<&DiscussionId>,
            limit: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            self.read()?;
            Ok(self.after(after, limit, |_| true))
        }

        fn cached(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
            unreachable!("cached")
        }
    }

    struct World {
        store: Arc<FakeStore>,
        rows: Arc<FakeRows>,
        sync: Arc<DiscussionSyncState>,
        availability: Arc<RootAvailability>,
        reads: DiscussionReads,
    }

    /// Kotlin `reads(rows, store, sync)` in DiscussionUnsyncedTest, with the root entered unsynced first when
    /// `unsynced`.
    fn world(rows: FakeRows, store: FakeStore, unsynced: bool) -> World {
        let (rows, store) = (Arc::new(rows), Arc::new(store));
        let sync = Arc::new(DiscussionSyncState::new([root()]));
        if unsynced {
            sync.enter(&root(), "rows failed").unwrap();
        }
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let reads = DiscussionReads::new(
            rows.clone(),
            store.clone(),
            Arc::new(DiscussionFullReads::new(store.clone())),
            sync.clone(),
            availability.clone(),
        );
        World {
            store,
            rows,
            sync,
            availability,
            reads,
        }
    }

    fn root() -> RootName {
        RootName::PRIMARY
    }

    /// Kotlin `discussionId(value)` in DiscussionUnsyncedTest.
    fn discussion(value: u32) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }

    fn comment(value: u32) -> CommentId {
        CommentId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }

    /// Kotlin `COMMENT_ID` in DiscussionUnsyncedTest.
    fn comment_id() -> CommentId {
        comment(2)
    }

    /// Kotlin `pageId(value)` in DiscussionUnsyncedTest.
    fn page_id(value: u32) -> PageId {
        PageId::require(&format!("01900000-0000-4000-8000-{value:012x}")).unwrap()
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    /// `2026-09-26T10:<minute>:00Z`.
    fn at(minute: u8) -> OffsetDateTime {
        Date::from_calendar_date(2026, Month::September, 26)
            .unwrap()
            .with_hms(10, minute, 0)
            .unwrap()
            .assume_utc()
    }

    /// The expected epoch milliseconds of `at(minute)`, computed without the code under test.
    fn millis(minute: u8) -> i64 {
        at(minute).unix_timestamp() * 1_000
    }

    fn author(issuer: &str, id: &str, label: &str) -> Author {
        Author {
            actor: Actor {
                subject: SubjectKey::new(issuer, id).unwrap(),
                label: label.to_owned(),
            },
            kind: AuthorKind::Human,
        }
    }

    fn starter_key() -> String {
        IdentityDigest::of(&SubjectKey::new("issuer-a", "starter-a").unwrap())
    }

    fn author_key() -> String {
        IdentityDigest::of(&SubjectKey::new("issuer-b", "commenter-b").unwrap())
    }

    fn version(bytes: &[u8]) -> EntryVersion {
        EntryVersion {
            token: format!("sha256:{}", bytes.len()),
        }
    }

    /// Kotlin `writeReadableDiscussion`, with one comment per id in `comments`, each created at minute `1 + index`.
    fn discussion_files(
        id: &DiscussionId,
        page: PageId,
        page_path: &str,
        comments: &[CommentId],
    ) -> Files {
        let marker = DiscussionRecord::new(DiscussionRecordFields {
            id: id.clone(),
            page: PageRef {
                page_id: page,
                path: path(page_path),
            },
            status: DiscussionStatus::Open,
            created: at(0),
            started_by: author("issuer-a", "starter-a", "Starter"),
            status_change: None,
            anchor: Anchor::Page {
                content_hash: format!("sha256:{}", "a".repeat(64)),
                commit: None,
            },
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap();
        let mut files: Files = comments
            .iter()
            .zip(1_u8..)
            .map(|(comment, minute)| {
                let record = CommentRecord {
                    id: comment.clone(),
                    discussion_id: id.clone(),
                    author: author("issuer-b", "commenter-b", "Commenter"),
                    created: at(minute),
                    edited_at: None,
                    retraction: None,
                    body: "Comment body\n".to_owned(),
                    extras: FrontmatterExtras::NONE,
                };
                (
                    comment_entry(comment),
                    DiscussionCodec::encode_comment(&record).unwrap(),
                )
            })
            .collect();
        files.push((
            EntryName::Marker,
            DiscussionCodec::encode_discussion(&marker).unwrap(),
        ));
        files
    }

    /// Kotlin `writeReadableDiscussion(store, id, linkedPageId, linkedPagePath)`.
    fn readable(id: &DiscussionId, page: PageId, page_path: &str) -> (DiscussionId, Files) {
        (
            id.clone(),
            discussion_files(id, page, page_path, &[comment_id()]),
        )
    }

    /// Kotlin `indexedPage(id)` in DiscussionUnsyncedTest, at `file` with URL path `url`.
    fn indexed_page(id: PageId, file: &str, url: &str) -> IndexedPage {
        IndexedPage {
            id,
            root: root(),
            path: path(file),
            slug: url.to_owned(),
            url_path: Some(path(url)),
            title: "Guide".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: "body".to_owned(),
            content_hash: format!("sha256:{}", "b".repeat(64)),
            commit: None,
            html: "<p>body</p>".to_owned(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        }
    }

    fn guide() -> IndexedPage {
        indexed_page(page_id(1), "guide.md", "guide")
    }

    /// Kotlin `PageIndex(listOf(RootSection(ROOT, pages, emptyList(), emptySet())))`.
    fn snapshot(pages: &[IndexedPage]) -> PageIndex {
        PageIndex::new(vec![RootSection {
            root: root(),
            pages: pages.iter().cloned().map(Arc::new).collect(),
            folders: Vec::new(),
            assets: IndexSet::new(),
        }])
        .unwrap()
    }

    fn row(
        id: &DiscussionId,
        state: &str,
        page: Option<PageId>,
        page_path: Option<&str>,
    ) -> DiscussionRow {
        DiscussionRow {
            root: root(),
            id: id.clone(),
            state: state.to_owned(),
            reason: None,
            stamp: None,
            page_id: page,
            page_path: page_path.map(path),
            status: Some("open".to_owned()),
            anchor_kind: Some("page".to_owned()),
            anchor_hash: Some(format!("anchor-{id}")),
            starter_key: Some("starter".to_owned()),
            created: Some(1),
            updated: Some(2),
            comment_count: 1,
            starter_kind: None,
            starter_label: None,
            quote_preview: None,
        }
    }

    fn known(
        state: &str,
        page: Option<PageId>,
        status: Option<&str>,
        starter: Option<String>,
        author: Option<String>,
    ) -> DiscussionFacts {
        DiscussionFacts::Known {
            state: state.to_owned(),
            page_id: page,
            status: status.map(str::to_owned),
            starter_key: starter,
            author_key: author,
        }
    }

    fn vanished() -> RootStoreError {
        RootStoreError::Unavailable(RootUnavailable {
            root: root(),
            reason: UnavailableCause::Vanished,
        })
    }

    fn io(text: &str) -> RootStoreError {
        RootStoreError::Io(std::io::Error::other(text.to_owned()))
    }

    fn persistence() -> RowReadError {
        RowReadError::Persistence(DiscussionPersistenceFailure::new(std::io::Error::other(
            "disk I/O error",
        )))
    }

    fn decode() -> RowReadError {
        RowReadError::Decode(Box::new(DiscussionIdError::NotValid("bad".to_owned())))
    }

    /// A rows failure and the text Kotlin's `failure.message` gives it.
    type RowsFailure = (fn() -> RowReadError, &'static str);

    fn rows_failures() -> [RowsFailure; 2] {
        [
            (persistence, "discussion persistence failed"),
            (decode, "not a valid discussion id: 'bad'"),
        ]
    }

    fn every(_: &DiscussionSummary) -> Result<bool, ServiceError> {
        Ok(true)
    }

    fn ids(paged: &PagedDiscussionSummaries) -> Vec<DiscussionId> {
        paged.discussions.iter().map(|it| it.id.clone()).collect()
    }

    fn content(page: Result<DetailPage, ServiceError>) -> Content {
        match page {
            Ok(DetailPage::Content(content)) => *content,
            other => panic!("expected content, got {other:?}"),
        }
    }

    fn read_failed<T: std::fmt::Debug>(result: Result<T, ServiceError>) -> DiscussionReadFailed {
        match result {
            Err(ServiceError::DiscussionReadFailed(failed)) => failed,
            other => panic!("expected DiscussionReadFailed, got {other:?}"),
        }
    }

    fn is_lost<T>(result: &Result<T, ServiceError>) -> bool {
        matches!(
            result,
            Err(ServiceError::RootUnavailable(RootUnavailable {
                reason: UnavailableCause::Vanished,
                ..
            }))
        )
    }

    fn unsynced_cause(sync: &DiscussionSyncState) -> Option<String> {
        match sync.current(&root()).unwrap() {
            RootSync::Unsynced { cause, .. } => Some(cause),
            RootSync::Synced { .. } => None,
        }
    }

    fn page_list(
        world: &World,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<PagedDiscussionSummaries, ServiceError> {
        let page = guide();
        world.reads.page_discussions(
            &root(),
            &page,
            &snapshot(std::slice::from_ref(&page)),
            after,
            limit,
        )
    }

    fn root_list(
        world: &World,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<PagedDiscussionSummaries, ServiceError> {
        world
            .reads
            .root_discussions(&root(), after, limit, &mut every)
    }

    // --- facts and claim: the synced try (DiscussionReads.kt:91-104) and the files try (:107-147) ---

    #[test]
    fn a_synced_claim_answers_from_the_row_and_its_comment_entry() {
        let id = discussion(1);
        let rows = FakeRows {
            rows: vec![
                row(&id, "ok", Some(page_id(1)), Some("guide.md")),
                row(&discussion(2), "failed", None, None),
            ],
            entries: vec![EntryRow {
                root: root(),
                id: id.clone(),
                name: comment_entry(&comment_id()),
                sha256: "digest".to_owned(),
                version: "version".to_owned(),
                author_key: "author".to_owned(),
            }],
            ..FakeRows::default()
        };
        let world = world(rows, FakeStore::default(), false);

        assert_eq!(
            world.reads.facts(&root(), &id, Some(&comment_id())),
            known(
                "ok",
                Some(page_id(1)),
                Some("open"),
                Some("starter".to_owned()),
                Some("author".to_owned())
            )
        );
        assert_eq!(
            world.reads.facts(&root(), &id, None),
            known(
                "ok",
                Some(page_id(1)),
                Some("open"),
                Some("starter".to_owned()),
                None
            )
        );
        assert_eq!(
            world.reads.claim(&root(), &discussion(2), None),
            DiscussionClaim::Present(DiscussionFacts::Unknown)
        );
        assert_eq!(
            world.reads.claim(&root(), &discussion(3), None),
            DiscussionClaim::Absent
        );
        assert_eq!(
            world.reads.facts(&root(), &discussion(3), None),
            DiscussionFacts::Missing
        );
        assert_eq!(world.store.reads.load(Count::SeqCst), 0);
        assert_eq!(world.sync.is_unsynced(&root()), Ok(false));
    }

    // DiscussionUnsyncedTest: an unreadable database serves facts and lists from the files (the facts half).
    #[test]
    fn a_rows_failure_in_a_claim_enters_unsynced_with_its_text_and_answers_from_the_files() {
        for (failure, text) in rows_failures() {
            let id = discussion(1);
            let world = world(
                FakeRows {
                    failure: Some(failure),
                    ..FakeRows::default()
                },
                FakeStore::with([readable(&id, page_id(1), "guide.md")]),
                false,
            );

            let facts = world.reads.facts(&root(), &id, Some(&comment_id()));

            assert_eq!(
                facts,
                known(
                    "ok",
                    Some(page_id(1)),
                    Some("open"),
                    Some(starter_key()),
                    Some(author_key())
                )
            );
            assert_eq!(unsynced_cause(&world.sync).as_deref(), Some(text));
            assert_eq!(world.store.full_reads.load(Count::SeqCst), 0);
        }
    }

    // DiscussionUnsyncedTest: facts keep known degraded states and reserve unknown for failed or symlinked reads.
    #[test]
    fn a_files_claim_keeps_known_degraded_states_and_reserves_unknown_for_failed_and_symlinked_reads()
     {
        let (incomplete, unreadable, failed, symlinked) = (
            discussion(2_001),
            discussion(2_002),
            discussion(2_003),
            discussion(2_004),
        );
        let (failing, linked) = (failed.clone(), symlinked.clone());
        let store = FakeStore {
            read: Some(Box::new(move |id, _| {
                if *id == failing {
                    Some(Ok(EntriesRead::Failed {
                        cause: "disk failed".to_owned(),
                    }))
                } else if *id == linked {
                    Some(Ok(EntriesRead::Symlinked(Symlinked {
                        entry: "discussion.md".to_owned(),
                    })))
                } else {
                    None
                }
            })),
            ..FakeStore::with([
                (incomplete.clone(), Vec::new()),
                (unreadable.clone(), vec![(EntryName::Marker, vec![0xff])]),
            ])
        };
        let world = world(FakeRows::default(), store, true);

        let incomplete_facts = world.reads.facts(&root(), &incomplete, None);
        assert_eq!(
            incomplete_facts,
            known("incomplete", None, None, None, None)
        );
        assert_eq!(
            world.reads.claim(&root(), &incomplete, None),
            DiscussionClaim::Present(incomplete_facts)
        );
        let unreadable_facts = world.reads.facts(&root(), &unreadable, None);
        assert_eq!(
            unreadable_facts,
            known("unreadable", None, None, None, None)
        );
        assert_eq!(
            world.reads.claim(&root(), &unreadable, None),
            DiscussionClaim::Present(unreadable_facts)
        );
        assert_eq!(
            world.reads.facts(&root(), &failed, None),
            DiscussionFacts::Unknown
        );
        assert_eq!(
            world.reads.facts(&root(), &symlinked, None),
            DiscussionFacts::Unknown
        );
        assert_eq!(
            world.reads.claim(&root(), &failed, None),
            DiscussionClaim::Unknown
        );
        assert_eq!(
            world.reads.claim(&root(), &symlinked, None),
            DiscussionClaim::Unknown
        );
        assert_eq!(world.rows.reads.load(Count::SeqCst), 0);
    }

    // The wildcard at DiscussionReads.kt:140-146 answers `Unknown` for the lifted `Unavailable` and for a store error.
    #[test]
    fn a_files_claim_answers_unknown_for_a_lost_root_and_a_store_error() {
        let failures: [fn() -> RootStoreError; 3] = [
            vanished,
            || io("EIO"),
            || RootStoreError::Other("bad".into()),
        ];
        for failure in failures {
            let id = discussion(1);
            let store = FakeStore {
                read: Some(Box::new(move |_, _| Some(Err(failure())))),
                ..FakeStore::with([readable(&id, page_id(1), "guide.md")])
            };
            let world = world(FakeRows::default(), store, true);

            assert_eq!(
                world.reads.claim(&root(), &id, None),
                DiscussionClaim::Unknown
            );
            assert_eq!(world.store.reads.load(Count::SeqCst), 1);
        }
    }

    // DiscussionUnsyncedTest: an unavailable root returns unknown facts and refuses lists.
    #[test]
    fn an_unavailable_root_answers_unknown_facts_and_refuses_lists_and_detail() {
        let world = world(FakeRows::default(), FakeStore::default(), false);
        world
            .availability
            .mark_unavailable(&root(), UnavailableCause::Vanished);

        assert_eq!(
            world.reads.facts(&root(), &discussion(1), None),
            DiscussionFacts::Unknown
        );
        assert!(is_lost(&root_list(
            &world,
            None,
            DiscussionReads::ROOT_LIMIT
        )));
        assert!(is_lost(&world.reads.detail(
            &root(),
            &discussion(1),
            None,
            DiscussionReads::DETAIL_LIMIT
        )));
        assert!(is_lost(&page_list(
            &world,
            None,
            DiscussionReads::PAGE_LIMIT
        )));
        assert_eq!(world.store.reads.load(Count::SeqCst), 0);
        assert_eq!(world.store.listings.load(Count::SeqCst), 0);
        assert_eq!(world.rows.reads.load(Count::SeqCst), 1);
    }

    // DiscussionUnsyncedTest: facts return the same digests synced and unsynced. The rows are those `RowDerivation`
    // derives from the same files, as Kotlin's `publish` writes them.
    #[test]
    fn facts_from_derived_rows_equal_facts_from_the_files() {
        let id = discussion(1);
        let store = FakeStore::with([readable(&id, page_id(1), "guide.md")]);
        let mut read = store.read(&root(), &id, None).unwrap();
        let RowUpdate::Upsert(upsert) = RowDerivation::derive(&id, &mut read).update else {
            panic!("a readable discussion derives an upsert");
        };
        let comment_row = upsert
            .entries
            .iter()
            .find(|entry| entry.name == comment_entry(&comment_id()))
            .unwrap();
        let rows = FakeRows {
            rows: vec![to_row(to_summary(&upsert.row, &id), &root())],
            entries: vec![EntryRow {
                root: root(),
                id: id.clone(),
                name: comment_row.name.clone(),
                sha256: comment_row.sha256.clone(),
                version: comment_row.version.clone(),
                author_key: comment_row.author_key.clone(),
            }],
            ..FakeRows::default()
        };
        let world = world(rows, store, false);

        let synced = world.reads.facts(&root(), &id, Some(&comment_id()));
        world.sync.enter(&root(), "force files arm").unwrap();
        let unsynced = world.reads.facts(&root(), &id, Some(&comment_id()));

        assert_eq!(synced, unsynced);
        assert_eq!(
            world.reads.claim(&root(), &id, Some(&comment_id())),
            DiscussionClaim::Present(synced)
        );
    }

    // --- page lists: the synced try (:161-171), the page visit and its marker read (:383-417, :386-395) ---

    #[test]
    fn a_synced_page_list_answers_from_the_rows_without_the_files() {
        let attached = row(&discussion(1), "ok", None, Some("guide.md"));
        let rows = FakeRows {
            rows: vec![
                row(&discussion(2), "ok", Some(page_id(1)), Some("guide.md")),
                attached.clone(),
                row(&discussion(3), "ok", Some(page_id(9)), Some("other.md")),
            ],
            ..FakeRows::default()
        };
        let world = world(rows, FakeStore::default(), false);

        let listed = page_list(&world, None, DiscussionReads::PAGE_LIMIT).unwrap();

        assert_eq!(ids(&listed), [discussion(1), discussion(2)]);
        assert_eq!(listed.discussions[0], summary(&attached));
        assert_eq!(listed.next, None);
        assert_eq!(world.store.visited.load(Count::SeqCst), 0);
    }

    // DiscussionUnsyncedTest: an unreadable database serves facts and lists from the files (the page list half).
    #[test]
    fn a_page_rows_failure_enters_unsynced_with_its_text_and_lists_from_the_files() {
        for (failure, text) in rows_failures() {
            let id = discussion(1);
            let world = world(
                FakeRows {
                    failure: Some(failure),
                    ..FakeRows::default()
                },
                FakeStore::with([readable(&id, page_id(1), "guide.md")]),
                false,
            );

            let listed = page_list(&world, None, DiscussionReads::PAGE_LIMIT).unwrap();

            assert_eq!(ids(&listed), [id]);
            assert_eq!(listed.discussions[0].comment_count, 1);
            assert_eq!(unsynced_cause(&world.sync).as_deref(), Some(text));
        }
    }

    // DiscussionUnsyncedTest: post then an immediate list and detail are served from the files.
    #[test]
    fn files_serve_an_immediate_root_list_page_list_and_detail() {
        let id = discussion(1);
        let files = readable(&id, page_id(1), "guide.md");
        let marker_version = version(&files.1[1].1).token;
        let world = world(FakeRows::default(), FakeStore::with([files]), true);

        let listed = root_list(&world, None, DiscussionReads::ROOT_LIMIT).unwrap();
        let page_listed = page_list(&world, None, DiscussionReads::PAGE_LIMIT).unwrap();
        let detail = content(
            world
                .reads
                .detail(&root(), &id, None, DiscussionReads::DETAIL_LIMIT),
        );

        let expected = DiscussionSummary {
            id: id.clone(),
            state: "ok".to_owned(),
            reason: None,
            page_id: Some(page_id(1)),
            page_path: Some(path("guide.md")),
            status: Some("open".to_owned()),
            anchor_kind: Some("page".to_owned()),
            anchor_hash: Some(marker_version),
            starter_key: Some(starter_key()),
            created: Some(millis(0)),
            updated: Some(millis(1)),
            comment_count: 1,
            starter_kind: Some("human".to_owned()),
            starter_label: Some("Starter".to_owned()),
            quote_preview: None,
        };
        assert_eq!(listed.discussions, std::slice::from_ref(&expected));
        assert_eq!(page_listed.discussions, std::slice::from_ref(&expected));
        let DiscussionRead::Ok { files } = &detail.read else {
            panic!("expected an ok read, got {:?}", detail.read);
        };
        assert_eq!(files.comments.len(), 1);
        assert_eq!(detail.summary, expected);
        assert_eq!(detail.next_comment, None);
    }

    // DiscussionUnsyncedTest: a degraded page list is bounded and keeps the keep rule (same inputs).
    #[test]
    fn a_degraded_page_list_is_bounded_and_keeps_the_keep_rule() {
        let page = guide();
        let other = indexed_page(page_id(2), "archive.md", "archive");
        let mut files: IndexMap<DiscussionId, Files> = IndexMap::new();
        for n in 1..=300 {
            files.extend([readable(&discussion(n), page_id(2), "guide.md")]);
        }
        for n in 1_000..1_250 {
            files.extend([readable(&discussion(n), page_id(1), "guide.md")]);
        }
        files.insert(discussion(2_000), Vec::new());
        let world = world(
            FakeRows::default(),
            FakeStore {
                files,
                ..FakeStore::default()
            },
            true,
        );
        let index = snapshot(&[page.clone(), other]);

        let first = world
            .reads
            .page_discussions(&root(), &page, &index, None, 200)
            .unwrap();
        let second = world
            .reads
            .page_discussions(&root(), &page, &index, first.next.as_ref(), 200)
            .unwrap();

        assert_eq!(first.discussions.len(), 200);
        assert!(
            first
                .discussions
                .iter()
                .all(|it| it.id.value() >= discussion(1_000).value())
        );
        assert_eq!(second.discussions.len(), 50);
        assert_eq!(second.next, None);
        let all: HashSet<DiscussionId> = ids(&first).into_iter().chain(ids(&second)).collect();
        assert_eq!(all.len(), 250);
    }

    // hazard 2: the bounded queues keep the smallest ids by their text, whatever order the walk finds them in.
    #[test]
    fn the_file_lists_keep_the_smallest_ids_in_text_order_whatever_the_visit_order() {
        let order = [7, 4, 1, 6, 5, 3, 2];
        let world = world(
            FakeRows::default(),
            FakeStore::with(order.map(|n| readable(&discussion(n), page_id(1), "guide.md"))),
            true,
        );

        let first = page_list(&world, None, 2).unwrap();
        assert_eq!(ids(&first), [discussion(1), discussion(2)]);
        assert_eq!(first.next, Some(discussion(2)));
        let second = page_list(&world, first.next.as_ref(), 2).unwrap();
        assert_eq!(ids(&second), [discussion(3), discussion(4)]);
        assert_eq!(second.next, Some(discussion(4)));
        let last = page_list(&world, Some(&discussion(6)), 2).unwrap();
        assert_eq!(ids(&last), [discussion(7)]);
        assert_eq!(last.next, None);

        // A limit of 1 keeps 4 * 1 + 1 ids; the first inspected one is the smallest.
        let rooted = root_list(&world, None, 1).unwrap();
        assert_eq!(ids(&rooted), [discussion(1)]);
        assert_eq!(rooted.next, Some(discussion(1)));
        let rooted = root_list(&world, Some(&discussion(5)), 1).unwrap();
        assert_eq!(ids(&rooted), [discussion(6)]);
        assert_eq!(rooted.next, Some(discussion(6)));
    }

    // DiscussionUnsyncedTest: a marker read failure does not hide an unknown page. The `DiscussionStore::visit`
    // obligation: the visitor's failure stops the walk, wins over the store's own answer, and the list skips every
    // full read after the visit.
    #[test]
    fn a_marker_failure_inside_a_page_visit_stops_the_walk_and_skips_the_full_reads() {
        let store = FakeStore {
            read: Some(Box::new(|_, full| {
                (!full).then(|| {
                    Ok(EntriesRead::Failed {
                        cause: "marker failed".to_owned(),
                    })
                })
            })),
            visit_answer: Some(Box::new(|| {
                Ok(CollectionVisit::Failed {
                    cause: "visit failed".to_owned(),
                })
            })),
            ..FakeStore::with([1, 2, 3].map(|n| readable(&discussion(n), page_id(1), "guide.md")))
        };
        let world = world(FakeRows::default(), store, true);

        let failed = read_failed(page_list(&world, None, DiscussionReads::PAGE_LIMIT));

        assert_eq!(
            failed.to_string(),
            "discussion read failed for root docs: marker failed"
        );
        assert_eq!(world.store.visited.load(Count::SeqCst), 1);
        assert_eq!(world.store.full_reads.load(Count::SeqCst), 0);
    }

    // DiscussionUnsyncedTest: a symlinked marker is rejected during a page listing (the symlink row). The try at
    // DiscussionReads.kt:386-395 rethrows `RootUnavailable` and turns another store failure into
    // `DiscussionReadFailed`.
    #[test]
    fn a_marker_read_error_inside_a_page_visit_is_a_read_failure_or_a_lost_root() {
        type Answer = fn() -> Result<EntriesRead, RootStoreError>;
        let cases: [(Answer, Option<&str>); 4] = [
            (|| Err(io("EIO")), Some("EIO")),
            (
                || Err(RootStoreError::Other("bad marker".into())),
                Some("bad marker"),
            ),
            (
                || {
                    Ok(EntriesRead::Symlinked(Symlinked {
                        entry: "discussion.md".to_owned(),
                    }))
                },
                Some("symlink"),
            ),
            (|| Err(vanished()), None),
        ];
        for (answer, reason) in cases {
            let store = FakeStore {
                read: Some(Box::new(move |_, full| (!full).then(answer))),
                ..FakeStore::with([1, 2].map(|n| readable(&discussion(n), page_id(1), "guide.md")))
            };
            let world = world(FakeRows::default(), store, true);

            let listed = page_list(&world, None, DiscussionReads::PAGE_LIMIT);

            match reason {
                Some(reason) => {
                    let failed = read_failed(listed);
                    assert_eq!(failed.reason, reason);
                    assert!(failed.source().is_none());
                }
                None => assert!(is_lost(&listed)),
            }
            assert_eq!(world.store.visited.load(Count::SeqCst), 1);
            assert_eq!(world.store.full_reads.load(Count::SeqCst), 0);
        }
    }

    // DiscussionUnsyncedTest: an unreadable marker without a page is omitted from degraded page results; and
    // DiscussionWatchFreshnessTest: incomplete is listed on the root and never on the page.
    #[test]
    fn a_marker_without_a_page_and_an_incomplete_discussion_are_listed_on_the_root_and_never_on_the_page()
     {
        let world = world(
            FakeRows::default(),
            FakeStore::with([
                (discussion(2_500), vec![(EntryName::Marker, vec![0xff])]),
                (discussion(2_501), Vec::new()),
            ]),
            true,
        );

        assert_eq!(
            page_list(&world, None, DiscussionReads::PAGE_LIMIT)
                .unwrap()
                .discussions,
            []
        );
        let rooted = root_list(&world, None, DiscussionReads::ROOT_LIMIT).unwrap();
        let states: Vec<&str> = rooted
            .discussions
            .iter()
            .map(|it| it.state.as_str())
            .collect();
        assert_eq!(ids(&rooted), [discussion(2_500), discussion(2_501)]);
        assert_eq!(states, ["unreadable", "incomplete"]);
    }

    // DiscussionUnsyncedTest: a disappeared full read is omitted from degraded lists.
    #[test]
    fn a_disappeared_full_read_is_left_off_both_degraded_lists() {
        let store = FakeStore {
            read: Some(Box::new(|_, full| full.then(|| Ok(EntriesRead::Absent)))),
            ..FakeStore::with([readable(&discussion(2_501), page_id(1), "guide.md")])
        };
        let world = world(FakeRows::default(), store, true);

        assert_eq!(
            root_list(&world, None, DiscussionReads::ROOT_LIMIT)
                .unwrap()
                .discussions,
            []
        );
        assert_eq!(
            page_list(&world, None, DiscussionReads::PAGE_LIMIT)
                .unwrap()
                .discussions,
            []
        );
    }

    // DiscussionUnsyncedTest: a degraded root listing shows a failed id as failed. The full read's catch-all
    // (DiscussionReads.kt:532-533) makes a store error a failed summary too; its `RootUnavailable` arm (:527-528)
    // rethrows.
    #[test]
    fn a_failed_full_read_is_a_failed_summary_and_a_lost_root_fails_the_list() {
        type Answer = fn() -> Result<EntriesRead, RootStoreError>;
        let id = discussion(1);
        let files = readable(&id, page_id(1), "guide.md");
        let marker_version = version(&files.1[1].1).token;
        let cases: [(Answer, &str); 3] = [
            (
                || {
                    Ok(EntriesRead::Failed {
                        cause: "disk failed".to_owned(),
                    })
                },
                "disk failed",
            ),
            (|| Err(io("EIO")), "EIO"),
            (|| Err(RootStoreError::Other("bad".into())), "bad"),
        ];
        for (answer, reason) in cases {
            let store = FakeStore {
                read: Some(Box::new(move |_, full| full.then(answer))),
                ..FakeStore::with([files.clone()])
            };
            let world = world(FakeRows::default(), store, true);

            let failed = failed_summary(&id, reason.to_owned());
            assert_eq!(
                root_list(&world, None, DiscussionReads::ROOT_LIMIT)
                    .unwrap()
                    .discussions,
                std::slice::from_ref(&failed)
            );
            // A failed full read keeps the page fields its marker gave the candidate.
            let paged = DiscussionSummary {
                page_id: Some(page_id(1)),
                page_path: Some(path("guide.md")),
                status: Some("open".to_owned()),
                anchor_kind: Some("page".to_owned()),
                anchor_hash: Some(marker_version.clone()),
                starter_key: Some(starter_key()),
                ..failed
            };
            assert_eq!(
                page_list(&world, None, DiscussionReads::PAGE_LIMIT)
                    .unwrap()
                    .discussions,
                [paged]
            );
        }

        let store = FakeStore {
            read: Some(Box::new(|_, full| full.then(|| Err(vanished())))),
            ..FakeStore::with([files])
        };
        let world = world(FakeRows::default(), store, true);
        assert!(is_lost(&root_list(
            &world,
            None,
            DiscussionReads::ROOT_LIMIT
        )));
        assert!(is_lost(&page_list(
            &world,
            None,
            DiscussionReads::PAGE_LIMIT
        )));
    }

    // DiscussionUnsyncedTest: a failed or partial visit is never served (the failed answer). The catch at
    // DiscussionReads.kt:539-547 and the result check at :549-555.
    #[test]
    fn a_failed_symlinked_or_lost_visit_is_never_served() {
        type Answer = fn() -> Result<CollectionVisit, RootStoreError>;
        let cases: [(Answer, Option<&str>); 5] = [
            (
                || {
                    Ok(CollectionVisit::Failed {
                        cause: "visit failed".to_owned(),
                    })
                },
                Some("visit failed"),
            ),
            (|| Ok(CollectionVisit::Symlinked), Some("symlink")),
            (|| Err(io("EIO")), Some("EIO")),
            (
                || Err(RootStoreError::Other("bad walk".into())),
                Some("bad walk"),
            ),
            (|| Err(vanished()), None),
        ];
        for (answer, reason) in cases {
            let store = FakeStore {
                visit_answer: Some(Box::new(answer)),
                ..FakeStore::with([readable(&discussion(1), page_id(1), "guide.md")])
            };
            let world = world(FakeRows::default(), store, true);

            for listed in [
                root_list(&world, None, DiscussionReads::ROOT_LIMIT),
                page_list(&world, None, DiscussionReads::PAGE_LIMIT),
            ] {
                match reason {
                    Some(reason) => assert_eq!(read_failed(listed).reason, reason),
                    None => assert!(is_lost(&listed)),
                }
            }
            // Neither list reads a full discussion after a failed visit.
            assert_eq!(world.store.full_reads.load(Count::SeqCst), 0);
        }
    }

    // Kotlin's catch at :545-547 wraps a visitor exception other than the two lifted ones.
    #[test]
    fn a_visitor_failure_stops_the_walk_and_wins_over_the_store_answer() {
        let store = FakeStore {
            visit_answer: Some(Box::new(|| Err(vanished()))),
            ..FakeStore::with([1, 2].map(|n| readable(&discussion(n), page_id(1), "guide.md")))
        };
        let world = world(FakeRows::default(), store, true);

        let failure = world
            .reads
            .visit(&root(), &mut |_, _| Err(ReadFailure::Store(io("EIO"))))
            .unwrap_err();

        let ReadFailure::Failed(failed) = failure else {
            panic!("expected Failed, got {failure:?}");
        };
        assert_eq!(failed.reason, "EIO");
        assert_eq!(world.store.visited.load(Count::SeqCst), 1);
    }

    // --- root lists: the rows queries (:471-515) ---

    // DiscussionReadsTest: a rows query failure still enters file fallback.
    #[test]
    fn a_root_rows_failure_enters_unsynced_with_its_text_and_lists_from_the_files() {
        for (failure, text) in rows_failures() {
            let id = discussion(1);
            let world = world(
                FakeRows {
                    failure: Some(failure),
                    ..FakeRows::default()
                },
                FakeStore::with([readable(&id, page_id(1), "guide.md")]),
                false,
            );

            let listed = root_list(&world, None, DiscussionReads::ROOT_LIMIT).unwrap();

            assert_eq!(ids(&listed), [id]);
            assert_eq!(listed.discussions[0].comment_count, 1);
            assert_eq!(unsynced_cause(&world.sync).as_deref(), Some(text));
        }
    }

    #[test]
    fn a_failed_lookahead_falls_back_to_the_files_after_inspected_rows() {
        let rows = FakeRows {
            rows: [1, 2, 3]
                .map(|n| row(&discussion(n), "ok", None, None))
                .to_vec(),
            fail_ids: true,
            ..FakeRows::default()
        };
        let world = world(
            rows,
            FakeStore::with([readable(&discussion(7), page_id(1), "guide.md")]),
            false,
        );

        let listed = root_list(&world, None, 2).unwrap();

        assert_eq!(ids(&listed), [discussion(7)]);
        assert_eq!(
            unsynced_cause(&world.sync).as_deref(),
            Some("discussion persistence failed")
        );
    }

    #[test]
    fn a_synced_root_list_inspects_rows_until_the_limit_and_looks_ahead_one_id() {
        let rows = FakeRows {
            rows: [1, 2, 3]
                .map(|n| row(&discussion(n), "ok", None, None))
                .to_vec(),
            ..FakeRows::default()
        };
        let world = world(rows, FakeStore::default(), false);
        let mut seen = Vec::new();

        let listed = world
            .reads
            .root_discussions(&root(), None, 2, &mut |summary| {
                seen.push(summary.id.clone());
                Ok(summary.id != discussion(2))
            })
            .unwrap();

        assert_eq!(ids(&listed), [discussion(1), discussion(3)]);
        assert_eq!(listed.next, None);
        assert_eq!(seen, [discussion(1), discussion(2), discussion(3)]);
        // Two batches and the one-id lookahead.
        assert_eq!(world.rows.reads.load(Count::SeqCst), 3);
        assert_eq!(world.store.visited.load(Count::SeqCst), 0);

        let listed = root_list(&world, None, 2).unwrap();
        assert_eq!(ids(&listed), [discussion(1), discussion(2)]);
        assert_eq!(listed.next, Some(discussion(2)));
    }

    // DiscussionReadsTest: projection callback failures do not mark a synced root unsynced or retry file reads.
    #[test]
    fn an_accepts_failure_returns_unchanged_without_entering_unsynced_or_reading_files() {
        let world = world(
            FakeRows {
                rows: vec![row(&discussion(1), "ok", None, None)],
                ..FakeRows::default()
            },
            FakeStore::with([readable(&discussion(1), page_id(1), "guide.md")]),
            false,
        );

        let failed = read_failed(world.reads.root_discussions(&root(), None, 2, &mut |_| {
            Err(DiscussionReadFailed::new(root(), "projection failed").into())
        }));

        assert_eq!(failed.reason, "projection failed");
        assert_eq!(world.sync.is_unsynced(&root()), Ok(false));
        assert_eq!(world.store.reads.load(Count::SeqCst), 0);

        world.sync.enter(&root(), "force files").unwrap();
        let failed = read_failed(world.reads.root_discussions(&root(), None, 2, &mut |_| {
            Err(DiscussionReadFailed::new(root(), "projection failed").into())
        }));
        assert_eq!(failed.reason, "projection failed");
        assert_eq!(world.store.full_reads.load(Count::SeqCst), 1);
    }

    // --- detail: its try (:200-213) and the row read inside it (:219-227) ---

    // DiscussionUnsyncedTest: a failed detail read throws.
    #[test]
    fn a_failed_detail_listing_is_a_discussion_read_failure() {
        let store = FakeStore {
            listing: Some(Box::new(|_| {
                Some(Ok(EntryListing::Failed {
                    cause: "disk failed".to_owned(),
                }))
            })),
            ..FakeStore::default()
        };
        let world = world(FakeRows::default(), store, false);

        let failed = read_failed(world.reads.detail(
            &root(),
            &discussion(1),
            None,
            DiscussionReads::DETAIL_LIMIT,
        ));

        assert_eq!(failed.reason, "disk failed");
    }

    // DiscussionUnsyncedTest: a root lost mid read propagates; and the catch-all (:211-212) for a store error.
    #[test]
    fn a_lost_root_in_detail_propagates_and_a_store_error_is_a_read_failure_with_its_text() {
        type Answer = fn() -> RootStoreError;
        let cases: [(Answer, Option<&str>); 3] = [
            (vanished, None),
            (|| io("EIO"), Some("EIO")),
            (
                || RootStoreError::Other("bad listing".into()),
                Some("bad listing"),
            ),
        ];
        for (answer, reason) in cases {
            let store = FakeStore {
                listing: Some(Box::new(move |_| Some(Err(answer())))),
                ..FakeStore::default()
            };
            let world = world(FakeRows::default(), store, false);

            let detail =
                world
                    .reads
                    .detail(&root(), &discussion(1), None, DiscussionReads::DETAIL_LIMIT);

            match reason {
                Some(reason) => {
                    let failed = read_failed(detail);
                    assert_eq!(failed.reason, reason);
                    assert!(failed.source().is_none());
                }
                None => assert!(is_lost(&detail)),
            }
        }
    }

    #[test]
    fn a_detail_whose_listing_changes_on_every_read_fails_after_two_attempts() {
        let id = discussion(1);
        let store = FakeStore {
            listing: Some(Box::new(|before| {
                Some(Ok(EntryListing::Present(Present {
                    marker_present: true,
                    comments: Vec::new(),
                    comment_count: i32::try_from(before).unwrap(),
                })))
            })),
            ..FakeStore::with([readable(&id, page_id(1), "guide.md")])
        };
        let world = world(FakeRows::default(), store, false);

        let failed = read_failed(world.reads.detail(
            &root(),
            &id,
            None,
            DiscussionReads::DETAIL_LIMIT,
        ));

        assert_eq!(
            failed.reason,
            "discussion entries changed during detail read"
        );
        assert_eq!(world.store.listings.load(Count::SeqCst), 4);
    }

    // DiscussionUnsyncedTest: detail reads the files on a synced root even when the index says incomplete.
    #[test]
    fn detail_reads_the_files_when_the_row_says_incomplete() {
        let id = discussion(1);
        let world = world(
            FakeRows {
                rows: vec![DiscussionRow {
                    comment_count: 0,
                    ..row(&id, "incomplete", None, None)
                }],
                ..FakeRows::default()
            },
            FakeStore::with([readable(&id, page_id(1), "guide.md")]),
            false,
        );

        let detail = content(
            world
                .reads
                .detail(&root(), &id, None, DiscussionReads::DETAIL_LIMIT),
        );

        let DiscussionRead::Ok { files } = &detail.read else {
            panic!("expected an ok read, got {:?}", detail.read);
        };
        assert_eq!(files.comments.len(), 1);
        assert_eq!(detail.summary.comment_count, 1);
    }

    #[test]
    fn an_unreadable_or_failed_row_projects_detail_without_reading_the_files() {
        for state in ["unreadable", "failed"] {
            let id = discussion(1);
            let indexed = DiscussionRow {
                reason: Some("bad_value:discussion.md".to_owned()),
                ..row(&id, state, Some(page_id(1)), Some("guide.md"))
            };
            let world = world(
                FakeRows {
                    rows: vec![indexed.clone()],
                    ..FakeRows::default()
                },
                FakeStore::default(),
                false,
            );

            let detail = content(world.reads.detail(
                &root(),
                &id,
                None,
                DiscussionReads::DETAIL_LIMIT,
            ));

            assert_eq!(
                detail,
                Content {
                    read: DiscussionRead::Unreadable(DiscussionReadUnreadable {
                        reason: UnreadableReason::BadValue,
                        entry: "bad_value:discussion.md".to_owned(),
                        page_id: Some(page_id(1)),
                        detail: None,
                    }),
                    next_comment: None,
                    summary: summary(&indexed),
                }
            );
            assert_eq!(world.store.listings.load(Count::SeqCst), 0);
        }
    }

    #[test]
    fn a_failed_detail_row_read_enters_unsynced_with_its_text_and_reads_the_files() {
        for (failure, text) in rows_failures() {
            let id = discussion(1);
            let world = world(
                FakeRows {
                    failure: Some(failure),
                    ..FakeRows::default()
                },
                FakeStore::with([readable(&id, page_id(1), "guide.md")]),
                false,
            );

            let detail = content(world.reads.detail(
                &root(),
                &id,
                None,
                DiscussionReads::DETAIL_LIMIT,
            ));

            assert!(matches!(detail.read, DiscussionRead::Ok { .. }));
            assert_eq!(unsynced_cause(&world.sync).as_deref(), Some(text));
        }
    }

    // DiscussionReadsTest: detail rejects too many present comments before reading selected bodies (the summary half).
    #[test]
    fn a_symlinked_or_crowded_listing_reports_metadata_unreadable_with_the_row_page() {
        let id = discussion(1);
        let indexed = DiscussionRow {
            comment_count: 3,
            ..row(&id, "ok", Some(page_id(1)), Some("guide.md"))
        };
        let store = FakeStore {
            listing: Some(Box::new(|_| {
                Some(Ok(EntryListing::Symlinked {
                    entry: "discussion.md".to_owned(),
                }))
            })),
            ..FakeStore::default()
        };
        let world_symlinked = world(
            FakeRows {
                rows: vec![indexed],
                ..FakeRows::default()
            },
            store,
            false,
        );

        let detail = content(world_symlinked.reads.detail(
            &root(),
            &id,
            None,
            DiscussionReads::DETAIL_LIMIT,
        ));

        assert_eq!(
            detail.read,
            DiscussionRead::Unreadable(DiscussionReadUnreadable {
                reason: UnreadableReason::Symlink,
                entry: "discussion.md".to_owned(),
                page_id: Some(page_id(1)),
                detail: None,
            })
        );
        assert_eq!(
            detail.summary,
            DiscussionSummary {
                page_path: Some(path("guide.md")),
                ..bare_summary(
                    &id,
                    "unreadable",
                    Some("symlink:discussion.md".to_owned()),
                    Some(page_id(1)),
                    3
                )
            }
        );
        assert_eq!(world_symlinked.store.reads.load(Count::SeqCst), 0);

        let store = FakeStore {
            listing: Some(Box::new(|_| {
                Some(Ok(EntryListing::TooMany { count: 1_001 }))
            })),
            ..FakeStore::default()
        };
        let crowded = world(FakeRows::default(), store, true);
        let detail = content(crowded.reads.detail(
            &root(),
            &id,
            None,
            DiscussionReads::DETAIL_LIMIT,
        ));
        let entry = format!("{}/", id.value());
        assert_eq!(
            detail.summary,
            bare_summary(
                &id,
                "unreadable",
                Some(format!("too_many_comments:{entry}")),
                None,
                1_001
            )
        );
        assert!(matches!(
            detail.read,
            DiscussionRead::Unreadable(DiscussionReadUnreadable {
                reason: UnreadableReason::TooManyComments,
                ..
            })
        ));
        assert_eq!(crowded.store.reads.load(Count::SeqCst), 0);
    }

    // DiscussionReadsTest: a synced detail reads only marker and selected body while fallback validates each body, and
    // synced detail updated time includes fresh selected comment timestamps (the window and cursor halves).
    #[test]
    fn a_detail_window_returns_the_limit_and_the_next_cursor_from_the_selected_read_and_the_stream()
    {
        let id = discussion(1);
        let comments = [comment(2), comment(3), comment(4)];
        let files = (
            id.clone(),
            discussion_files(&id, page_id(1), "guide.md", &comments),
        );
        for synced in [true, false] {
            let rows = FakeRows {
                rows: vec![DiscussionRow {
                    updated: Some(millis(0)),
                    ..row(&id, "ok", Some(page_id(1)), Some("guide.md"))
                }],
                ..FakeRows::default()
            };
            let world = world(rows, FakeStore::with([files.clone()]), !synced);

            let first = content(world.reads.detail(&root(), &id, None, 2));
            let DiscussionRead::Ok { files: read } = &first.read else {
                panic!("expected an ok read, got {:?}", first.read);
            };
            let names: Vec<EntryName> = read.comments.iter().map(|it| it.name.clone()).collect();
            assert_eq!(
                names,
                [comment_entry(&comment(2)), comment_entry(&comment(3))]
            );
            assert_eq!(first.next_comment, Some(comment(3)));
            assert_eq!(first.summary.comment_count, 3);
            // The selected read sees only the window's comments; the stream folds every comment's times.
            assert_eq!(
                first.summary.updated,
                Some(if synced { millis(2) } else { millis(3) })
            );
            // One full-permit read of the selected entries, or one per entry on the stream; never a full read.
            let expected_reads = if synced { 1 } else { 4 };
            assert_eq!(world.store.reads.load(Count::SeqCst), expected_reads);
            assert_eq!(world.store.full_reads.load(Count::SeqCst), 0);

            let last = content(
                world
                    .reads
                    .detail(&root(), &id, first.next_comment.as_ref(), 2),
            );
            let DiscussionRead::Ok { files: read } = &last.read else {
                panic!("expected an ok read, got {:?}", last.read);
            };
            assert_eq!(read.comments.len(), 1);
            assert_eq!(read.comments[0].name, comment_entry(&comment(4)));
            assert_eq!(last.next_comment, None);
        }
    }

    #[test]
    fn the_present_discussion_summary_check_returns_a_state_failure() {
        let id = discussion(1);
        for read in [
            DiscussionRead::Absent,
            DiscussionRead::Failed {
                cause: "x".to_owned(),
            },
        ] {
            let failure = file_summary(&id, &read, 0, None).unwrap_err();
            assert!(matches!(
                failure,
                ReadFailure::State("detail summary requires a present discussion")
            ));
        }
    }

    // The present-discussion check (DiscussionReads.kt:371) inside detail's try (:200-213).
    #[test]
    fn the_present_discussion_check_is_an_err_that_detail_answers_as_a_read_failure() {
        let mut world = world(FakeRows::default(), FakeStore::default(), false);
        world.reads.detail_state_failure = Some("detail summary requires a present discussion");

        let failed = read_failed(world.reads.detail(&root(), &discussion(1), None, 1));
        assert_eq!(
            failed.reason,
            "detail summary requires a present discussion"
        );
        assert_eq!(failed.root, root());
    }

    // --- the split enum and its conversions (D3 rule 4) ---

    #[test]
    fn a_store_failure_lifts_unavailable_and_keeps_io_and_other_as_store() {
        assert!(matches!(
            ReadFailure::from(vanished()),
            ReadFailure::Unavailable(RootUnavailable {
                reason: UnavailableCause::Vanished,
                ..
            })
        ));
        assert!(matches!(
            ReadFailure::from(io("EIO")),
            ReadFailure::Store(RootStoreError::Io(_))
        ));
        assert!(matches!(
            ReadFailure::from(RootStoreError::Other("bad".into())),
            ReadFailure::Store(RootStoreError::Other(_))
        ));
    }

    #[test]
    fn root_unavailable_lifts_to_unavailable() {
        let lifted = ReadFailure::from(RootUnavailable {
            root: root(),
            reason: UnavailableCause::WatcherFailed,
        });
        assert!(matches!(
            lifted,
            ReadFailure::Unavailable(RootUnavailable {
                reason: UnavailableCause::WatcherFailed,
                ..
            })
        ));
    }

    #[test]
    fn a_discussion_read_failure_lifts_to_failed() {
        let lifted = ReadFailure::from(DiscussionReadFailed::new(root(), "symlink"));
        assert!(matches!(lifted, ReadFailure::Failed(failed) if failed.reason == "symlink"));
    }

    #[test]
    fn a_read_failure_converts_to_its_service_error_variant() {
        assert!(matches!(
            ServiceError::from(ReadFailure::from(vanished())),
            ServiceError::RootUnavailable(_)
        ));
        assert!(matches!(
            ServiceError::from(ReadFailure::from(DiscussionReadFailed::new(root(), "x"))),
            ServiceError::DiscussionReadFailed(failed) if failed.reason == "x"
        ));
        let internal = |failure: ServiceError| match failure {
            ServiceError::Internal(cause) => cause.to_string(),
            other => panic!("expected Internal, got {other:?}"),
        };
        assert_eq!(internal(ReadFailure::from(io("EIO")).into()), "EIO");
        assert_eq!(internal(ReadFailure::State("broken").into()), "broken");
    }

    #[test]
    fn rethrow_lifted_keeps_the_lifted_failures_and_wraps_the_rest_with_their_text() {
        let wrapped = |failure: ReadFailure| match rethrow_lifted(&root(), failure) {
            ReadFailure::Failed(failed) => (failed.reason.clone(), failed.source().is_none()),
            other => panic!("expected Failed, got {other:?}"),
        };
        assert_eq!(
            wrapped(ReadFailure::from(io("EIO"))),
            ("EIO".to_owned(), true)
        );
        assert_eq!(
            wrapped(ReadFailure::from(RootStoreError::Other("bad".into()))),
            ("bad".to_owned(), true)
        );
        assert_eq!(
            wrapped(ReadFailure::State("broken")),
            ("broken".to_owned(), true)
        );
        assert_eq!(
            wrapped(ReadFailure::from(DiscussionReadFailed::new(root(), "kept"))),
            ("kept".to_owned(), true)
        );
        assert!(matches!(
            rethrow_lifted(&root(), ReadFailure::from(vanished())),
            ReadFailure::Unavailable(_)
        ));
    }

    // --- refusals outside every try ---

    #[test]
    #[should_panic(expected = "Failed requirement.")]
    fn a_page_limit_above_page_limit_panics_with_the_kotlin_require_message() {
        let world = world(FakeRows::default(), FakeStore::default(), false);
        let _ = page_list(&world, None, DiscussionReads::PAGE_LIMIT + 1);
    }

    #[test]
    #[should_panic(expected = "Failed requirement.")]
    fn a_root_limit_of_zero_panics_with_the_kotlin_require_message() {
        let world = world(FakeRows::default(), FakeStore::default(), false);
        let _ = root_list(&world, None, 0);
    }

    #[test]
    #[should_panic(expected = "Failed requirement.")]
    fn a_detail_limit_above_detail_limit_panics_with_the_kotlin_require_message() {
        let world = world(FakeRows::default(), FakeStore::default(), false);
        let _ = world.reads.detail(
            &root(),
            &discussion(1),
            None,
            DiscussionReads::DETAIL_LIMIT + 1,
        );
    }

    #[test]
    #[should_panic(expected = "not a discussion root: archive")]
    fn a_root_outside_the_scope_panics_with_the_kotlin_message() {
        let world = world(FakeRows::default(), FakeStore::default(), false);
        let _ = world
            .reads
            .claim(&RootName::require("archive").unwrap(), &discussion(1), None);
    }
}
