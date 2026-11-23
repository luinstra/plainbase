//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/DiscussionReadProjection.kt`.

use std::{collections::HashMap, sync::Arc};

use plainbase_domain::{
    content::{ContentRead, TreePath},
    discussion::{
        Actor, Anchor, AnchorMatch, Author, CommentId, DiscussionId, DiscussionRead, DiscussionRow,
        IdentityDigest, IdentityDigestError, MatchRange, PageBytes, Placement, Quote,
    },
    page::{Heading, IndexedPage, PageId, PageIndex},
    render::MarkdownRenderer,
    root::{RootName, RootStores, RootedPath, UnavailableCause},
    service::{
        AbsenceClassifier, AnchorMatches, Content as DiscussionDetailContent, DetailPage,
        DiscussionAnchorMatch, DiscussionPageResolution, DiscussionPageResolver,
        DiscussionReadFailed, DiscussionReads, DiscussionRefusal, DiscussionSummary, Match,
        RootStoreError, RootUnavailable, ServiceError,
    },
};
use plainbase_markdown::PulldownRenderer;
use plainbase_protocol::{
    DiscussionActorDto, DiscussionCandidatesDto, DiscussionCommentDto, DiscussionDetailDto,
    DiscussionItemDto, DiscussionListDto, DiscussionPageDto, DiscussionPlacementDto,
    DiscussionRangeDto,
};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;

/// Projects derived discussion rows against one caller-owned page snapshot.
#[derive(Debug)]
pub struct DiscussionReadProjection {
    reads: Arc<DiscussionReads>,
    pages: Arc<DiscussionPageResolver>,
    matches: Arc<AnchorMatches>,
    absence: Arc<AbsenceClassifier>,
    stores: Arc<RootStores>,
}

impl DiscussionReadProjection {
    /// Wires the discussion read services to the per-root page stores.
    pub fn new(
        reads: Arc<DiscussionReads>,
        pages: Arc<DiscussionPageResolver>,
        matches: Arc<AnchorMatches>,
        absence: Arc<AbsenceClassifier>,
        stores: Arc<RootStores>,
    ) -> Self {
        Self {
            reads,
            pages,
            matches,
            absence,
            stores,
        }
    }

    /// Projects the requested page's discussions, preserving the read service's order and cursor.
    pub fn page_list(
        &self,
        root: &RootName,
        page: &IndexedPage,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<DiscussionListDto, ServiceError> {
        let mut cache = PageSupplierCache {
            snapshot,
            current: None,
        };
        let result = self
            .reads
            .page_discussions(root, page, snapshot, after, limit)?;
        let discussions = result
            .discussions
            .iter()
            .map(|summary| {
                let location = self.location(root, summary, &mut cache)?;
                project(summary, &location)
            })
            .collect::<Result<_, _>>()?;
        Ok(list(discussions, result.next))
    }

    /// Filters on the projected state within the supplied root, keeping the cursor from the scan.
    pub fn root_list(
        &self,
        root: &RootName,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
        state: Option<&str>,
    ) -> Result<DiscussionListDto, ServiceError> {
        // State tokens are exact wire spellings, including case.
        if state.is_some_and(|state| !STATES.contains(&state)) {
            return Err(refused(400, "invalid_query"));
        }
        let mut cache = PageSupplierCache {
            snapshot,
            current: None,
        };
        // Only look up by id here. The read service determines the result order and cursor.
        let mut projected = HashMap::new();
        let page = self
            .reads
            .root_discussions(root, after, limit, &mut |summary| {
                let location = self.location(root, summary, &mut cache)?;
                let item = project(summary, &location)?;
                let accepted = state.is_none_or(|state| item.state == state);
                projected.insert(summary.id.clone(), item);
                Ok(accepted)
            })?;
        let discussions = page
            .discussions
            .into_iter()
            .map(|summary| {
                projected.remove(&summary.id).ok_or_else(|| {
                    ServiceError::Internal(
                        format!("Key {} is missing in the map.", summary.id.value()).into(),
                    )
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(list(discussions, page.next))
    }

    /// Projects one discussion and its comment window, rendering links against the supplied root view.
    pub fn detail(
        &self,
        root: &RootName,
        id: &DiscussionId,
        snapshot: &PageIndex,
        after: Option<&CommentId>,
        limit: i32,
    ) -> Result<DiscussionDetailDto, ServiceError> {
        let DetailPage::Content(content) = self.reads.detail(root, id, after, limit)? else {
            return Err(refused(404, "discussion_not_found"));
        };
        self.project_detail(root, snapshot, &content)
    }

    fn project_detail(
        &self,
        root: &RootName,
        snapshot: &PageIndex,
        content: &DiscussionDetailContent,
    ) -> Result<DiscussionDetailDto, ServiceError> {
        let files = match &content.read {
            DiscussionRead::Ok { files } => Some(files),
            _ => None,
        };
        let record = files.map(|files| files.marker.value.fields());
        let mut cache = PageSupplierCache {
            snapshot,
            current: None,
        };
        let location = self.location(root, &content.summary, &mut cache)?;
        // Comment rendering uses the current location, including after a rename. It falls back
        // to the original marker path when the projection has no path.
        let path = location
            .path
            .as_ref()
            .or_else(|| record.map(|record| &record.page.path));
        let mut item = project(&content.summary, &location)?;
        if let Some(record) = record {
            item.starter = Some(author(&record.started_by)?);
        }
        let Value::Object(mut discussion) = serde_json::to_value(item)
            .map_err(|failure| ServiceError::Internal(Box::new(failure)))?
        else {
            return Err(ServiceError::Internal(
                "discussion item did not serialize as an object".into(),
            ));
        };
        // Keep the list item's field order and append the two nullable detail fields.
        discussion.insert(
            "anchor".into(),
            record.map_or(Value::Null, |record| anchor(&record.anchor)),
        );
        let reattachment = record
            .and_then(|record| record.reattachment.as_ref())
            .map(|reattachment| {
                Ok::<_, ServiceError>(json!({
                    "by": actor(&reattachment.by)?,
                    "at": instant_time(reattachment.at)?,
                    "anchor": quote_anchor(&reattachment.anchor),
                }))
            })
            .transpose()?;
        discussion.insert("reattachment".into(), reattachment.unwrap_or(Value::Null));

        let view = path.map(|_| snapshot.view(root));
        let renderer = view.as_deref().map(PulldownRenderer::new);
        let comments = files
            .into_iter()
            .flat_map(|files| &files.comments)
            .map(|stored| {
                let comment = &stored.value;
                Ok(DiscussionCommentDto {
                    id: comment.id.value(),
                    author: author(&comment.author)?,
                    created: instant_time(comment.created)?,
                    edited_at: comment.edited_at.map(instant_time).transpose()?,
                    retracted: comment.retraction.is_some(),
                    html: path
                        .zip(renderer.as_ref())
                        .map_or_else(String::new, |(path, renderer)| {
                            renderer.render_fragment(path, &comment.body)
                        }),
                    markdown: comment.body.clone(),
                })
            })
            .collect::<Result<_, ServiceError>>()?;
        Ok(DiscussionDetailDto {
            discussion: Some(discussion),
            comments,
            next: content.next_comment.as_ref().map(CommentId::value),
            discussions_available: true,
            reason: None,
        })
    }

    fn location(
        &self,
        root: &RootName,
        summary: &DiscussionSummary,
        cache: &mut PageSupplierCache<'_>,
    ) -> Result<Location, ServiceError> {
        let recorded = summary.page_path.as_ref();
        match summary.state.as_str() {
            "incomplete" => return Ok(Location::new("incomplete", "unknown", None)),
            "unreadable" | "failed" => return Ok(Location::new("unreadable", "unknown", recorded)),
            _ => {}
        }
        let Some(page_id) = summary.page_id else {
            return Ok(Location::new("orphaned", "orphaned", recorded));
        };
        let location = match self
            .pages
            .resolve(root, page_id, recorded, cache.snapshot)?
        {
            DiscussionPageResolution::Orphaned => Location::new("orphaned", "orphaned", recorded),
            DiscussionPageResolution::Unavailable => {
                Location::new("unavailable", "unavailable", recorded)
            }
            DiscussionPageResolution::Found { page, matched } => {
                let row = match_row(root, summary);
                // Page-level anchors and valid quote cache hits never ask to read the page.
                let mut matches = self
                    .matches
                    .for_page(root, page.id, &page.content_hash, &[row], || {
                        cache.get(&self.absence, &self.stores, &page)
                    })?
                    .into_iter();
                let Some(anchor_match) = matches.find(|matched| matched.id == summary.id) else {
                    return Ok(Location::new("unreadable", "unknown", recorded));
                };
                Location {
                    state: match_state(&anchor_match.r#match),
                    resolution: match matched {
                        Match::ById => "by_id",
                        Match::ByPath => "by_path",
                    },
                    path: Some(page.path.clone()),
                    anchor_match: Some(anchor_match),
                }
            }
        };
        Ok(location)
    }
}

const STATES: [&str; 9] = [
    "page_level",
    "exact",
    "moved",
    "ambiguous",
    "changed",
    "orphaned",
    "unavailable",
    "unreadable",
    "incomplete",
];

fn refused(status: i32, code: &str) -> ServiceError {
    ServiceError::DiscussionRefused(DiscussionRefusal {
        status,
        code: code.to_owned(),
        candidate_roots: Vec::new(),
    })
}

fn list(discussions: Vec<DiscussionItemDto>, next: Option<DiscussionId>) -> DiscussionListDto {
    DiscussionListDto {
        discussions,
        next: next.as_ref().map(DiscussionId::value),
        discussions_available: true,
        reason: None,
    }
}

#[derive(Debug)]
struct Location {
    state: &'static str,
    resolution: &'static str,
    path: Option<TreePath>,
    anchor_match: Option<DiscussionAnchorMatch>,
}

impl Location {
    fn new(state: &'static str, resolution: &'static str, path: Option<&TreePath>) -> Self {
        Self {
            state,
            resolution,
            path: path.cloned(),
            anchor_match: None,
        }
    }
}

fn project(
    summary: &DiscussionSummary,
    location: &Location,
) -> Result<DiscussionItemDto, ServiceError> {
    let masked = matches!(location.state, "incomplete" | "unreadable");
    let reason = public_reason(summary, location);
    let (range, candidates, placement) = match location.anchor_match.as_ref().map(|m| &m.r#match) {
        Some(AnchorMatch::Exact { range } | AnchorMatch::Moved { range }) => {
            (Some(range_dto(*range)?), None, None)
        }
        Some(AnchorMatch::Ambiguous(candidate)) => {
            let candidates = DiscussionCandidatesDto {
                count: wire_int(candidate.count)?,
                items: candidate
                    .candidates
                    .iter()
                    .take(20)
                    .copied()
                    .map(range_dto)
                    .collect::<Result<_, _>>()?,
                truncated: candidate.truncated,
            };
            (None, Some(candidates), None)
        }
        Some(AnchorMatch::Changed { placement }) => (None, None, Some(placement_dto(placement))),
        Some(AnchorMatch::PageLevel) | None => (None, None, None),
    };
    let range_content_hash = if range.is_some() {
        location
            .anchor_match
            .as_ref()
            .and_then(|m| m.page_hash.clone())
    } else {
        None
    };
    let starter = if masked {
        None
    } else {
        summary.starter_key.as_ref().map(|key| DiscussionActorDto {
            key: key.clone(),
            kind: summary
                .starter_kind
                .as_deref()
                .unwrap_or("human")
                .to_owned(),
            label: summary.starter_label.clone().unwrap_or_default(),
        })
    };
    Ok(DiscussionItemDto {
        id: summary.id.value(),
        page: DiscussionPageDto {
            id: summary
                .page_id
                .filter(|_| location.state != "incomplete")
                .map(|id| id.value()),
            path: location.path.as_ref().map(TreePath::value),
            resolution: location.resolution.to_owned(),
        },
        status: if masked { None } else { summary.status.clone() },
        state: location.state.to_owned(),
        reason,
        range,
        range_content_hash,
        candidates,
        placement,
        quote: if masked {
            None
        } else {
            summary.quote_preview.clone()
        },
        comment_count: summary.comment_count,
        starter,
        created: summary.created.filter(|_| !masked).map(time).transpose()?,
        updated: summary.updated.filter(|_| !masked).map(time).transpose()?,
    })
}

fn public_reason(summary: &DiscussionSummary, location: &Location) -> Option<String> {
    if location.state != "unreadable" {
        return None;
    }
    // Failed reparses can carry filesystem or parser diagnostics. The public reason is stable.
    let reason = match summary.state.as_str() {
        "failed" => "read_failure",
        "unreadable" => summary.reason.as_deref().unwrap_or("content_unreadable"),
        _ => "anchor_unavailable",
    };
    Some(reason.to_owned())
}

fn match_state(value: &AnchorMatch) -> &'static str {
    match value {
        AnchorMatch::PageLevel => "page_level",
        AnchorMatch::Exact { .. } => "exact",
        AnchorMatch::Moved { .. } => "moved",
        AnchorMatch::Ambiguous(_) => "ambiguous",
        AnchorMatch::Changed { .. } => "changed",
    }
}

fn placement_dto(placement: &Placement) -> DiscussionPlacementDto {
    match placement {
        Placement::Heading { id } => DiscussionPlacementDto {
            kind: "heading".to_owned(),
            id: Some(id.clone()),
            line: None,
        },
        Placement::Line { line } => DiscussionPlacementDto {
            kind: "line".to_owned(),
            id: None,
            line: Some(*line),
        },
    }
}

fn match_row(root: &RootName, summary: &DiscussionSummary) -> DiscussionRow {
    DiscussionRow {
        root: root.clone(),
        id: summary.id.clone(),
        state: summary.state.clone(),
        reason: summary.reason.clone(),
        stamp: None,
        page_id: summary.page_id,
        page_path: summary.page_path.clone(),
        status: summary.status.clone(),
        anchor_kind: summary.anchor_kind.clone(),
        anchor_hash: summary.anchor_hash.clone(),
        starter_key: summary.starter_key.clone(),
        created: summary.created,
        updated: summary.updated,
        comment_count: summary.comment_count,
        starter_kind: summary.starter_kind.clone(),
        starter_label: summary.starter_label.clone(),
        quote_preview: summary.quote_preview.clone(),
    }
}

struct PageSupplierCache<'a> {
    snapshot: &'a PageIndex,
    current: Option<CachedPage>,
}

struct CachedPage {
    id: PageId,
    raw: Vec<u8>,
    headings: Vec<Heading>,
}

impl PageSupplierCache<'_> {
    fn get(
        &mut self,
        absence: &AbsenceClassifier,
        stores: &RootStores,
        page: &IndexedPage,
    ) -> Result<PageBytes, ServiceError> {
        if let Some(current) = &self.current
            && current.id == page.id
        {
            return Ok(current.matcher_bytes());
        }
        // A change of page evicts the old entry even if loading the new page fails.
        self.current = None;
        let store = stores.find(&page.root).ok_or_else(|| RootStoreError::Other(
            format!("no store for root '{}': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first", page.root).into(),
        ))?;
        let target = RootedPath {
            root: page.root.clone(),
            path: page.path.clone(),
        };
        let raw = match absence.read(store.as_ref(), &target)? {
            ContentRead::Bytes(bytes) => bytes,
            ContentRead::RootDown => {
                return Err(RootUnavailable {
                    root: page.root.clone(),
                    reason: UnavailableCause::Vanished,
                }
                .into());
            }
            ContentRead::AbsenceUnknown | ContentRead::ConfirmedAbsent => {
                return Err(
                    DiscussionReadFailed::new(page.root.clone(), "page unavailable").into(),
                );
            }
        };
        let view = self.snapshot.view(&page.root);
        let headings = PulldownRenderer::new(view.as_ref())
            .render(&page.path, &raw)
            .headings;
        let current = CachedPage {
            id: page.id,
            raw,
            headings,
        };
        let page_bytes = current.matcher_bytes();
        self.current = Some(current);
        Ok(page_bytes)
    }
}

impl CachedPage {
    fn matcher_bytes(&self) -> PageBytes {
        // The matcher takes ownership of its input. Retain the original source and headings so the
        // next quote on this page needs neither a store read nor a second render.
        PageBytes::of(self.raw.clone(), self.headings.clone())
    }
}

fn range_dto(value: MatchRange) -> Result<DiscussionRangeDto, ServiceError> {
    // Match ranges use half-open offsets into the raw bytes, including frontmatter and multibyte text.
    Ok(DiscussionRangeDto {
        byte_start: wire_int(value.byte_start)?,
        byte_end: wire_int(value.byte_end)?,
    })
}

fn wire_int(value: usize) -> Result<i32, ServiceError> {
    // Byte arrays and match counts in the JVM server fit the wire's signed 32-bit fields.
    i32::try_from(value).map_err(|failure| ServiceError::Internal(Box::new(failure)))
}

fn author(value: &Author) -> Result<DiscussionActorDto, IdentityDigestError> {
    Ok(DiscussionActorDto {
        key: IdentityDigest::of(&value.actor.subject)?,
        kind: value.kind.wire().to_owned(),
        label: value.actor.label.clone(),
    })
}

fn actor(value: &Actor) -> Result<Value, IdentityDigestError> {
    Ok(json!({
        "key": IdentityDigest::of(&value.subject)?,
        "label": value.label,
    }))
}

fn anchor(value: &Anchor) -> Value {
    match value {
        Anchor::Page {
            content_hash,
            commit,
        } => Value::Object(anchor_fields("page", content_hash, commit.as_deref())),
        Anchor::Quote(quote) => quote_anchor(quote),
    }
}

fn anchor_fields(kind: &str, content_hash: &str, commit: Option<&str>) -> Map<String, Value> {
    let mut projected = Map::new();
    projected.insert("kind".into(), json!(kind));
    projected.insert("content_hash".into(), json!(content_hash));
    projected.insert("commit".into(), json!(commit));
    projected
}

fn quote_anchor(value: &Quote) -> Value {
    let mut projected = anchor_fields("quote", &value.content_hash, value.commit.as_deref());
    let capture = value.capture.fields();
    projected.insert("quote".into(), json!(capture.quote));
    projected.insert("prefix".into(), json!(capture.prefix));
    projected.insert("suffix".into(), json!(capture.suffix));
    projected.insert("byte_start".into(), json!(capture.byte_start));
    projected.insert("byte_end".into(), json!(capture.byte_end));
    projected.insert("body_start".into(), json!(capture.body_start));
    projected.insert("line".into(), json!(capture.line));
    projected.insert("selection".into(), json!(capture.selection.wire()));
    let heading_path: Vec<_> = capture
        .heading_path
        .entries
        .iter()
        .map(|entry| json!({ "level": entry.level(), "text": entry.text() }))
        .collect();
    projected.insert("heading_path".into(), Value::Array(heading_path));
    Value::Object(projected)
}

fn instant_time(value: OffsetDateTime) -> Result<String, ServiceError> {
    // The Unix second is floored, including before 1970. Sub-millisecond digits are discarded.
    time(value.unix_timestamp() * 1000 + i64::from(value.millisecond()))
}

fn time(epoch_ms: i64) -> Result<String, ServiceError> {
    // Summary rows store signed epoch milliseconds. The Gregorian calendar repeats after 400
    // years, so a representative date lets us format even years beyond OffsetDateTime's range.
    const CYCLE_MS: i64 = (400 * 365 + 97) * 86_400_000;
    let representative = OffsetDateTime::from_unix_timestamp_nanos(
        i128::from(epoch_ms.rem_euclid(CYCLE_MS)) * 1_000_000,
    )
    .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
    let year = i64::from(representative.year()) + 400 * epoch_ms.div_euclid(CYCLE_MS);
    // The wire pads to four year digits, with a minus for negative years and a plus for expanded years.
    let year = match year {
        ..0 => format!("-{:04}", -year),
        10_000.. => format!("+{year}"),
        _ => format!("{year:04}"),
    };
    Ok(format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        u8::from(representative.month()),
        representative.day(),
        representative.hour(),
        representative.minute(),
        representative.second(),
        representative.millisecond(),
    ))
}

#[cfg(test)]
mod tests {
    use std::{ops::ControlFlow, sync::Mutex, time::Duration};

    use indexmap::{IndexMap, IndexSet};
    use plainbase_domain::{
        content::{
            CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult,
            ScanResult, StoreRead, WatchCallbacks, WatchHandle,
        },
        discussion::{
            AnchorSelection, ApplicableUpdate, AuthorKind, BootTombstone, CollectionVisit, Comment,
            CommentRecord, DiscussionCodec, DiscussionRecord, DiscussionRecordFields,
            DiscussionRowData, DiscussionRows, DiscussionStatus, DiscussionStore, EntriesRead,
            EntryListing, EntryName, EntryPath, EntryPut, EntryVersion, FrontmatterExtras, PageRef,
            Present, Quote, QuoteCapture, RawEntry, Reattachment, Retraction, RowUpdate, Stamp,
            StoreWrite, Tombstone, Upsert,
        },
        kt::SystemClock,
        page::{Frontmatter, RootSection},
        principal::{EditGrant, SubjectKey},
        repository::{IdMapRepository, Supersession},
        root::{RootAvailability, RootStoreEntry},
        service::{CitationFactory, DiscussionFullReads, DiscussionSyncState},
    };
    use plainbase_store::{
        discussion::{DiscussionDb, JdbcDiscussionRows},
        sqldelight::{DatabaseFactory, SqlDelightIdMapRepository},
    };

    use super::*;

    const MAIN: RootName = RootName::PRIMARY;
    const SOURCE: &str = "---\ntitle: Note\n---\n\n# Heading\n\né🙂 quote\n";
    const REPARSE_CAUSE: &str = "/private/content/.plainbase/discussions: read failed";
    const VERSION: &str = "marker-v1";

    type Entries = Vec<(EntryName, Vec<u8>)>;

    #[derive(Default)]
    struct Discussions {
        entries: Mutex<HashMap<(RootName, DiscussionId), Entries>>,
    }

    impl DiscussionStore for Discussions {
        fn list_entries(
            &self,
            root: &RootName,
            id: &DiscussionId,
        ) -> Result<EntryListing, RootStoreError> {
            let entries = self.entries.lock().unwrap();
            let Some(entries) = entries.get(&(root.clone(), id.clone())) else {
                return Ok(EntryListing::Absent);
            };
            let comments: Vec<_> = entries
                .iter()
                .filter_map(|(name, _)| match name {
                    EntryName::Comment(comment) => Some(comment.clone()),
                    EntryName::Marker => None,
                })
                .collect();
            Ok(EntryListing::Present(Present {
                marker_present: entries.iter().any(|(name, _)| *name == EntryName::Marker),
                comment_count: i32::try_from(comments.len()).unwrap(),
                comments,
            }))
        }

        fn read(
            &self,
            root: &RootName,
            id: &DiscussionId,
            only: Option<&IndexSet<EntryName>>,
        ) -> Result<EntriesRead, RootStoreError> {
            let entries = self.entries.lock().unwrap();
            let Some(entries) = entries.get(&(root.clone(), id.clone())) else {
                return Ok(EntriesRead::Absent);
            };
            Ok(EntriesRead::Present {
                entries: entries
                    .iter()
                    .filter(|(name, _)| only.is_none_or(|only| only.contains(name)))
                    .map(|(name, bytes)| {
                        RawEntry::new(
                            name.clone(),
                            bytes.clone(),
                            EntryVersion {
                                token: VERSION.to_owned(),
                            },
                            true,
                            None,
                        )
                    })
                    .collect(),
                comment_count: i32::try_from(
                    entries
                        .iter()
                        .filter(|(name, _)| matches!(name, EntryName::Comment(_)))
                        .count(),
                )
                .unwrap(),
            })
        }

        fn visit(
            &self,
            _: &RootName,
            _: &mut dyn FnMut(&DiscussionId, bool) -> std::io::Result<ControlFlow<()>>,
        ) -> Result<CollectionVisit, RootStoreError> {
            panic!("unexpected collection visit")
        }

        fn stamp(&self, _: &RootName, _: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
            panic!("unexpected discussion stamp")
        }

        fn sweep_boot_residue(
            &self,
            _: &RootName,
            _: OffsetDateTime,
            _: Duration,
        ) -> Result<Vec<BootTombstone>, RootStoreError> {
            panic!("unexpected residue sweep")
        }

        fn create_files(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: Vec<EntryPut>,
        ) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected discussion creation")
        }

        fn replace(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
            _: &[u8],
        ) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected discussion replacement")
        }

        fn purge(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
        ) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected discussion purge")
        }

        fn restore(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected discussion restoration")
        }

        fn discard(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            panic!("unexpected tombstone discard")
        }
    }

    struct PageStore {
        reads: Mutex<Vec<TreePath>>,
        response: fn() -> Result<StoreRead, RootStoreError>,
    }

    impl ContentStore for PageStore {
        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.reads.lock().unwrap().push(path.clone());
            (self.response)()
        }

        fn available(&self) -> Result<bool, RootStoreError> {
            panic!("unexpected availability probe")
        }
        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            panic!("unexpected content scan")
        }
        fn read(&self, _: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            panic!("unexpected unclassified read")
        }
        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("unexpected content list")
        }
        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("unexpected content stat")
        }
        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            panic!("unexpected content write")
        }
        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            panic!("unexpected content replacement")
        }
        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("unexpected content creation")
        }
        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("unexpected asset creation")
        }
        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            panic!("unexpected watcher launch")
        }
    }

    struct Fixture {
        projection: DiscussionReadProjection,
        rows: Arc<dyn DiscussionRows>,
        files: Arc<Discussions>,
        store: Arc<PageStore>,
        id_map: Arc<dyn IdMapRepository>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new(response: fn() -> Result<StoreRead, RootStoreError>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Arc::new(DiscussionDb::new(&dir.path().join("discussions.db")).unwrap());
            let rows: Arc<dyn DiscussionRows> = Arc::new(JdbcDiscussionRows::new(db));
            let files = Arc::new(Discussions::default());
            let store = Arc::new(PageStore {
                reads: Mutex::default(),
                response,
            });
            let stores = Arc::new(RootStores::new(IndexMap::from([(
                MAIN,
                RootStoreEntry {
                    store: store.clone(),
                    manifests: None,
                },
            )])));
            let sync = Arc::new(DiscussionSyncState::new([MAIN, other_root()]));
            let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
            let full = Arc::new(DiscussionFullReads::new(files.clone()));
            let id_map: Arc<dyn IdMapRepository> = Arc::new(SqlDelightIdMapRepository::new(
                Arc::new(DatabaseFactory::create_in_memory_driver().unwrap()),
            ));
            let absence = Arc::new(AbsenceClassifier::new(
                id_map.clone(),
                IndexMap::from([(MAIN, ContentPathPolicy::all())]),
            ));
            let reads = Arc::new(DiscussionReads::new(
                rows.clone(),
                files.clone(),
                full.clone(),
                sync.clone(),
                availability.clone(),
            ));
            let matches = Arc::new(AnchorMatches::new(
                rows.clone(),
                files.clone(),
                full,
                sync.clone(),
            ));
            let pages = Arc::new(DiscussionPageResolver::new(
                sync,
                availability,
                absence.clone(),
            ));
            let projection = DiscussionReadProjection::new(reads, pages, matches, absence, stores);
            Self {
                projection,
                rows,
                files,
                store,
                id_map,
                _dir: dir,
            }
        }

        fn write_row(&self, root: &RootName, id: &DiscussionId, update: RowUpdate) {
            self.rows
                .writing(|writer| {
                    writer.apply(
                        root,
                        id,
                        ApplicableUpdate::try_from(&update).unwrap(),
                        None,
                        false,
                    )
                })
                .unwrap();
        }

        fn row(&self, root: &RootName, id: &DiscussionId, row: DiscussionRowData) {
            self.write_row(
                root,
                id,
                RowUpdate::Upsert(Box::new(Upsert {
                    row,
                    entries: Vec::new(),
                })),
            );
        }

        fn cache(&self, id: &DiscussionId, page: &IndexedPage, matched: &AnchorMatch) {
            self.rows
                .writing(|writer| {
                    writer.store_match(&MAIN, id, VERSION, &page.content_hash, matched)
                })
                .unwrap();
        }

        fn entries(
            &self,
            id: &DiscussionId,
            marker: &DiscussionRecord,
            comments: &[CommentRecord],
        ) {
            let mut entries = vec![(
                EntryName::Marker,
                DiscussionCodec::encode_discussion(marker).unwrap(),
            )];
            entries.extend(comments.iter().map(|comment| {
                (
                    EntryName::Comment(Comment {
                        id: comment.id.clone(),
                    }),
                    DiscussionCodec::encode_comment(comment).unwrap(),
                )
            }));
            self.files
                .entries
                .lock()
                .unwrap()
                .insert((MAIN, id.clone()), entries);
        }
    }

    fn no_page_read() -> Result<StoreRead, RootStoreError> {
        panic!("unexpected page read")
    }

    fn other_root() -> RootName {
        RootName::require("other").unwrap()
    }

    fn page_id(n: u32) -> PageId {
        PageId::require(&format!("01900000-0000-7000-8000-{n:012x}")).unwrap()
    }

    fn discussion_id(n: u32) -> DiscussionId {
        DiscussionId::require(&page_id(n).value()).unwrap()
    }

    fn comment_id(n: u32) -> CommentId {
        CommentId::require(&page_id(n).value()).unwrap()
    }

    fn path(value: &str) -> TreePath {
        TreePath::require(value).unwrap()
    }

    fn page(root: RootName, id: PageId, source_path: &str, url: &str) -> Arc<IndexedPage> {
        Arc::new(IndexedPage {
            root,
            id,
            path: path(source_path),
            slug: source_path.to_owned(),
            url_path: Some(path(url)),
            title: "Note".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash: CitationFactory.content_hash(SOURCE.as_bytes()),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        })
    }

    fn snapshot(pages: Vec<Arc<IndexedPage>>) -> PageIndex {
        let mut groups = IndexMap::<RootName, Vec<_>>::new();
        for page in pages {
            groups.entry(page.root.clone()).or_default().push(page);
        }
        PageIndex::new(
            groups
                .into_iter()
                .map(|(root, pages)| RootSection {
                    root,
                    pages,
                    folders: Vec::new(),
                    assets: IndexSet::new(),
                })
                .collect(),
        )
        .unwrap()
    }

    fn row_for(page: &IndexedPage, kind: &str) -> DiscussionRowData {
        DiscussionRowData {
            page_id: Some(page.id),
            page_path: Some(page.path.clone()),
            status: Some("open".to_owned()),
            anchor_kind: Some(kind.to_owned()),
            anchor_hash: Some(VERSION.to_owned()),
            starter_key: Some("indexed-starter".to_owned()),
            created: Some(-1),
            updated: Some(0),
            comment_count: 2,
            quote_preview: Some("preview".to_owned()),
            ..DiscussionRowData::new("ok")
        }
    }

    fn byte_range() -> MatchRange {
        let quote = "é🙂 quote";
        let start = SOURCE.find(quote).unwrap();
        MatchRange {
            byte_start: start,
            byte_end: start + quote.len(),
        }
    }

    fn quote() -> Quote {
        let range = byte_range();
        Quote {
            content_hash: CitationFactory.content_hash(SOURCE.as_bytes()),
            commit: None,
            capture: QuoteCapture::at(
                SOURCE.as_bytes(),
                range.byte_start,
                range.byte_end,
                &[],
                AnchorSelection::Narrowed,
            )
            .unwrap(),
        }
    }

    fn test_author() -> Author {
        Author {
            kind: AuthorKind::Agent,
            actor: Actor {
                subject: SubjectKey::new("test", "author").unwrap(),
                label: "Author".to_owned(),
            },
        }
    }

    fn marker(
        id: &DiscussionId,
        page: &IndexedPage,
        reattachment: Option<Reattachment>,
    ) -> DiscussionRecord {
        DiscussionRecord::new(DiscussionRecordFields {
            id: id.clone(),
            page: PageRef {
                page_id: page.id,
                path: page.path.clone(),
            },
            status: DiscussionStatus::Open,
            created: OffsetDateTime::UNIX_EPOCH,
            started_by: test_author(),
            status_change: None,
            anchor: Anchor::Quote(quote()),
            reattachment,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap()
    }

    #[test]
    fn failed_reparse_projects_stable_reason_in_list_and_detail() {
        let fixture = Fixture::new(no_page_read);
        let id = discussion_id(1);
        let page = page(MAIN, page_id(1), "note.md", "note");
        let snapshot = snapshot(vec![page.clone()]);
        fixture.row(&MAIN, &id, row_for(&page, "page"));
        fixture.write_row(
            &MAIN,
            &id,
            RowUpdate::Failed {
                reason: REPARSE_CAUSE.to_owned(),
            },
        );

        let list = fixture
            .projection
            .root_list(&MAIN, &snapshot, None, 5, Some("unreadable"))
            .unwrap();
        let item = &list.discussions[0];
        assert_eq!(item.reason.as_deref(), Some("read_failure"));
        assert_eq!(item.page.id, Some(page.id.value()));
        assert_eq!(item.page.path, Some(page.path.value()));
        assert_eq!(item.page.resolution, "unknown");
        assert_eq!(item.comment_count, 2);
        assert!(item.status.is_none());
        assert!(item.quote.is_none());
        assert!(item.starter.is_none());
        assert!(item.created.is_none());
        assert!(item.updated.is_none());
        let detail = fixture
            .projection
            .detail(&MAIN, &id, &snapshot, None, 5)
            .unwrap();
        let detail = detail.discussion.unwrap();
        assert_eq!(detail["reason"], "read_failure");
        for key in [
            "status",
            "quote",
            "starter",
            "created",
            "updated",
            "range",
            "range_content_hash",
            "anchor",
            "reattachment",
        ] {
            assert_eq!(detail.get(key), Some(&Value::Null), "{key}");
        }
        assert_eq!(
            detail
                .keys()
                .rev()
                .take(2)
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["reattachment", "anchor"]
        );
    }

    #[test]
    fn lists_keep_scope_projected_state_case_and_scan_cursor() {
        let fixture = Fixture::new(no_page_read);
        let main = page(MAIN, page_id(1), "current.md", "current");
        let other = page(other_root(), main.id, "other.md", "other");
        let unrelated = page(other_root(), page_id(22), "unrelated.md", "unrelated");
        let snapshot = snapshot(vec![main.clone(), other.clone(), unrelated.clone()]);
        let (incomplete, selected, fallback, orphaned) = (
            discussion_id(1),
            discussion_id(2),
            discussion_id(3),
            discussion_id(4),
        );
        fixture.row(
            &MAIN,
            &incomplete,
            DiscussionRowData {
                state: "incomplete".to_owned(),
                ..row_for(&main, "page")
            },
        );
        fixture.row(
            &MAIN,
            &selected,
            DiscussionRowData {
                page_path: Some(path("old.md")),
                ..row_for(&main, "page")
            },
        );
        fixture.row(
            &MAIN,
            &fallback,
            DiscussionRowData {
                page_id: Some(page_id(11)),
                ..row_for(&main, "page")
            },
        );
        fixture.row(&MAIN, &orphaned, row_for(&unrelated, "page"));
        // A different root holds the same discussion ID and page ID without affecting the selected root.
        fixture.row(&other.root, &selected, row_for(&other, "page"));

        let Err(ServiceError::DiscussionRefused(invalid)) =
            fixture
                .projection
                .root_list(&MAIN, &snapshot, None, 1, Some("PAGE_LEVEL"))
        else {
            panic!("uppercase state was accepted");
        };
        assert_eq!(
            (invalid.status, invalid.code.as_str()),
            (400, "invalid_query")
        );
        assert!(invalid.candidate_roots.is_empty());

        let list = fixture
            .projection
            .root_list(&MAIN, &snapshot, None, 1, Some("page_level"))
            .unwrap();
        assert_eq!(list.next, Some(selected.value()));
        assert!(list.discussions_available);
        assert!(list.reason.is_none());
        let item = &list.discussions[0];
        assert_eq!(item.id, selected.value());
        assert_eq!(item.page.path, Some(main.path.value()));
        assert_eq!(item.page.resolution, "by_id");
        assert_eq!(item.starter.as_ref().unwrap().kind, "human");
        assert_eq!(item.starter.as_ref().unwrap().label, "");
        assert_eq!(
            (item.created.as_deref(), item.updated.as_deref()),
            (
                Some("1969-12-31T23:59:59.999Z"),
                Some("1970-01-01T00:00:00.000Z")
            ),
        );

        let list = fixture
            .projection
            .page_list(&MAIN, &main, &snapshot, Some(&selected), 5)
            .unwrap();
        let [item] = list.discussions.as_slice() else {
            panic!("expected only the by-path attachment")
        };
        assert_eq!(item.id, fallback.value());
        assert_eq!(item.page.id, Some(page_id(11).value()));
        assert_eq!(item.page.resolution, "by_path");
        assert_eq!(item.page.path, Some(main.path.value()));

        let list = fixture
            .projection
            .root_list(&MAIN, &snapshot, None, 5, None)
            .unwrap();
        assert_eq!(
            list.discussions
                .iter()
                .map(|item| item.state.as_str())
                .collect::<Vec<_>>(),
            ["incomplete", "page_level", "page_level", "orphaned"]
        );
        let first = &list.discussions[0];
        assert_eq!(first.page.resolution, "unknown");
        assert!(first.page.id.is_none());
        assert!(first.page.path.is_none());

        let Err(ServiceError::DiscussionRefused(missing)) =
            fixture
                .projection
                .detail(&MAIN, &discussion_id(99), &snapshot, None, 1)
        else {
            panic!("missing discussion was accepted");
        };
        assert_eq!(
            (missing.status, missing.code.as_str()),
            (404, "discussion_not_found")
        );
        assert!(missing.candidate_roots.is_empty());
    }

    #[test]
    fn quote_hits_skip_io_and_misses_only_keep_the_last_page() {
        let fixture = Fixture::new(|| Ok(StoreRead::Bytes(SOURCE.as_bytes().to_vec())));
        let first = page(MAIN, page_id(1), "a.md", "a");
        let second = page(MAIN, page_id(2), "b.md", "b");
        let snapshot = snapshot(vec![first.clone(), second.clone()]);
        let hit = discussion_id(1);
        fixture.row(&MAIN, &hit, row_for(&first, "quote"));
        let range = byte_range();
        fixture.cache(&hit, &first, &AnchorMatch::Moved { range });
        for (n, current) in [(2, &first), (3, &first), (4, &second), (5, &first)] {
            let id = discussion_id(n);
            fixture.row(&MAIN, &id, row_for(current, "quote"));
            fixture.entries(&id, &marker(&id, current, None), &[]);
        }

        let list = fixture
            .projection
            .root_list(&MAIN, &snapshot, None, 10, None)
            .unwrap();
        assert_eq!(fixture.projection.matches.hits(), 1);
        assert_eq!(fixture.projection.matches.computations(), 4);
        assert_eq!(
            *fixture.store.reads.lock().unwrap(),
            [first.path.clone(), second.path.clone(), first.path.clone()]
        );
        assert_eq!(list.discussions.len(), 5);
        for (i, item) in list.discussions.iter().enumerate() {
            assert_eq!(item.state, if i == 0 { "moved" } else { "exact" });
            let projected = item.range.as_ref().unwrap();
            assert_eq!(
                usize::try_from(projected.byte_start).unwrap(),
                range.byte_start
            );
            assert_eq!(usize::try_from(projected.byte_end).unwrap(), range.byte_end);
            assert_eq!(
                item.range_content_hash.as_deref(),
                Some(first.content_hash.as_str())
            );
        }

        let direct = fixture
            .projection
            .root_list(&MAIN, &snapshot, None, 1, Some("moved"))
            .unwrap();
        assert_eq!(direct.discussions.len(), 1);
        assert_eq!(fixture.store.reads.lock().unwrap().len(), 3);
    }

    #[test]
    fn unreadable_outcomes_keep_public_reasons_and_typed_read_failures() {
        let fixture = Fixture::new(|| Ok(StoreRead::Bytes(SOURCE.as_bytes().to_vec())));
        let current = page(MAIN, page_id(1), "current.md", "current");
        let snapshot = snapshot(vec![current.clone()]);
        let quote_missing = discussion_id(1);
        fixture.row(
            &MAIN,
            &quote_missing,
            DiscussionRowData {
                page_path: Some(path("recorded.md")),
                ..row_for(&current, "quote")
            },
        );
        fixture.row(
            &MAIN,
            &discussion_id(2),
            DiscussionRowData {
                state: "unreadable".to_owned(),
                reason: Some("bad_value".to_owned()),
                ..row_for(&current, "page")
            },
        );
        fixture.row(
            &MAIN,
            &discussion_id(3),
            DiscussionRowData {
                state: "unreadable".to_owned(),
                ..row_for(&current, "page")
            },
        );
        let list = fixture
            .projection
            .root_list(&MAIN, &snapshot, None, 10, Some("unreadable"))
            .unwrap();
        let reasons: Vec<_> = list
            .discussions
            .iter()
            .map(|item| item.reason.as_deref().unwrap())
            .collect();
        assert_eq!(
            reasons,
            ["anchor_unavailable", "bad_value", "content_unreadable"]
        );
        assert_eq!(
            list.discussions[0].page.path.as_deref(),
            Some("recorded.md")
        );

        let missing = Fixture::new(|| Ok(StoreRead::NoBytes));
        missing.row(&MAIN, &quote_missing, row_for(&current, "quote"));
        let check_absence = || {
            let Err(ServiceError::DiscussionReadFailed(failed)) = missing
                .projection
                .root_list(&MAIN, &snapshot, None, 10, None)
            else {
                panic!("expected typed page read failure");
            };
            assert_eq!(failed.reason, "page unavailable");
        };
        check_absence();
        missing
            .id_map
            .bind(
                &RootedPath {
                    root: MAIN,
                    path: current.path.clone(),
                },
                current.id,
                true,
                &Supersession::none(),
            )
            .unwrap();
        check_absence();
        let unavailable = missing
            .projection
            .root_list(&MAIN, &super::tests::snapshot(Vec::new()), None, 10, None)
            .unwrap();
        assert_eq!(unavailable.discussions[0].state, "unavailable");

        let gone = Fixture::new(|| Ok(StoreRead::RootDown));
        gone.row(&MAIN, &quote_missing, row_for(&current, "quote"));
        let Err(ServiceError::RootUnavailable(gone)) =
            gone.projection.root_list(&MAIN, &snapshot, None, 10, None)
        else {
            panic!("expected typed root loss");
        };
        assert_eq!(gone.root, MAIN);
        assert_eq!(gone.reason, UnavailableCause::Vanished);

        let broken = Fixture::new(|| {
            Err(RootStoreError::Io(std::io::Error::other(
                "page probe failed",
            )))
        });
        broken.row(&MAIN, &quote_missing, row_for(&current, "quote"));
        let Err(ServiceError::Internal(failure)) = broken
            .projection
            .root_list(&MAIN, &snapshot, None, 10, None)
        else {
            panic!("expected the store error at the request boundary");
        };
        assert_eq!(failure.to_string(), "page probe failed");
        assert!(failure.is::<std::io::Error>());
    }

    #[test]
    fn ambiguous_candidates_and_changed_placements_have_no_matched_range_hash() {
        let fixture = Fixture::new(no_page_read);
        let current = page(MAIN, page_id(1), "current.md", "current");
        let snapshot = snapshot(vec![current.clone()]);
        let mut candidates = (0..24)
            .map(|start| MatchRange {
                byte_start: start,
                byte_end: start + 1,
            })
            .collect::<Vec<_>>();
        candidates.reverse();
        let ambiguous = discussion_id(1);
        fixture.row(&MAIN, &ambiguous, row_for(&current, "quote"));
        fixture.cache(
            &ambiguous,
            &current,
            &AnchorMatch::Ambiguous(plainbase_domain::discussion::Ambiguous {
                count: 50,
                candidates,
                truncated: true,
            }),
        );
        for (n, placement) in [
            (
                2,
                Placement::Heading {
                    id: "heading".to_owned(),
                },
            ),
            (3, Placement::Line { line: 9000 }),
        ] {
            let id = discussion_id(n);
            fixture.row(&MAIN, &id, row_for(&current, "quote"));
            fixture.cache(&id, &current, &AnchorMatch::Changed { placement });
        }

        let list = fixture
            .projection
            .root_list(&MAIN, &snapshot, None, 10, None)
            .unwrap();
        let [ambiguous, heading, line] = list.discussions.as_slice() else {
            panic!("expected three discussions")
        };
        let candidates = ambiguous.candidates.as_ref().unwrap();
        assert_eq!(ambiguous.state, "ambiguous");
        assert_eq!(candidates.count, 50);
        assert!(candidates.truncated);
        assert_eq!(
            candidates
                .items
                .iter()
                .map(|range| range.byte_start)
                .collect::<Vec<_>>(),
            (4..24).rev().collect::<Vec<_>>()
        );
        let heading = heading.placement.as_ref().unwrap();
        assert_eq!(heading.kind, "heading");
        assert_eq!(heading.id.as_deref(), Some("heading"));
        assert!(heading.line.is_none());
        let line = line.placement.as_ref().unwrap();
        assert_eq!(line.kind, "line");
        assert!(line.id.is_none());
        assert_eq!(line.line, Some(9000));
        assert!(
            list.discussions
                .iter()
                .all(|item| item.range.is_none() && item.range_content_hash.is_none())
        );
    }

    #[test]
    fn detail_uses_current_page_links_and_keeps_original_anchor_and_comment_window()
    -> Result<(), IdentityDigestError> {
        let fixture = Fixture::new(no_page_read);
        let current = page(MAIN, page_id(1), "current/note.md", "current/note");
        let old = page(MAIN, current.id, "old/note.md", "old/note");
        let snapshot = snapshot(vec![
            current.clone(),
            page(MAIN, page_id(2), "current/link.md", "current/link"),
            page(MAIN, page_id(3), "old/link.md", "old/link"),
        ]);
        let id = discussion_id(1);
        let by = test_author().actor;
        let instant = OffsetDateTime::from_unix_timestamp_nanos(-1_000_000).unwrap();
        let marker = marker(
            &id,
            &old,
            Some(Reattachment {
                by: by.clone(),
                at: instant,
                anchor: quote(),
            }),
        );
        let body = "[other page](link.md)\n";
        let comment = CommentRecord {
            id: comment_id(11),
            discussion_id: id.clone(),
            author: test_author(),
            created: instant,
            edited_at: Some(OffsetDateTime::UNIX_EPOCH),
            retraction: Some(Retraction {
                by: by.clone(),
                at: OffsetDateTime::UNIX_EPOCH,
            }),
            body: body.to_owned(),
            extras: FrontmatterExtras::NONE,
        };
        let later = CommentRecord {
            id: comment_id(12),
            ..comment.clone()
        };
        fixture.entries(&id, &marker, &[comment.clone(), later]);
        fixture.row(&MAIN, &id, row_for(&old, "quote"));
        fixture.cache(
            &id,
            &current,
            &AnchorMatch::Exact {
                range: byte_range(),
            },
        );

        let detail = fixture
            .projection
            .detail(&MAIN, &id, &snapshot, None, 1)
            .unwrap();
        let item = detail.discussion.unwrap();
        let original = &item["anchor"];
        let key = IdentityDigest::of(&by.subject)?;
        assert_eq!(item["page"]["path"], current.path.value());
        assert_eq!(item["starter"]["key"], key);
        assert_eq!(item["starter"]["kind"], "agent");
        assert_eq!(original["quote"], "é🙂 quote");
        assert_eq!(original["byte_start"], byte_range().byte_start);
        assert_eq!(original["byte_end"], byte_range().byte_end);
        assert_eq!(original["commit"], Value::Null);
        assert_eq!(item["reattachment"]["anchor"], *original);
        assert_eq!(
            item["reattachment"]["by"],
            json!({ "key": key, "label": by.label })
        );
        assert_eq!(item["reattachment"]["at"], "1969-12-31T23:59:59.999Z");
        let [first] = detail.comments.as_slice() else {
            panic!("expected one paged comment")
        };
        assert_eq!(detail.next, Some(comment.id.value()));
        assert_eq!(first.id, comment.id.value());
        assert_eq!(first.created, "1969-12-31T23:59:59.999Z");
        assert_eq!(first.edited_at.as_deref(), Some("1970-01-01T00:00:00.000Z"));
        assert!(first.retracted);
        assert_eq!(first.markdown, body);
        let view = snapshot.view(&MAIN);
        let renderer = PulldownRenderer::new(view.as_ref());
        assert_eq!(first.html, renderer.render_fragment(&current.path, body));
        assert_ne!(first.html, renderer.render_fragment(&old.path, body));
        assert!(first.html.contains("/current/link"));
        fixture.row(
            &MAIN,
            &id,
            DiscussionRowData {
                page_path: None,
                ..row_for(&old, "quote")
            },
        );
        let orphan_snapshot =
            super::tests::snapshot(vec![page(MAIN, page_id(3), "old/link.md", "old/link")]);
        let DetailPage::Content(mut content) = fixture
            .projection
            .reads
            .detail(&MAIN, &id, Some(&comment.id), 1)
            .unwrap()
        else {
            panic!("expected the orphaned discussion's comment window");
        };
        // A successful detail read fills the summary path from the marker even if the row has none.
        content.summary.page_path = None;
        let orphan = fixture
            .projection
            .project_detail(&MAIN, &orphan_snapshot, &content)
            .unwrap();
        let item = orphan.discussion.unwrap();
        assert_eq!(item["state"], "orphaned");
        assert_eq!(item["page"]["path"], Value::Null);
        assert_eq!(orphan.comments[0].id, comment_id(12).value());
        assert!(orphan.comments[0].html.contains("/old/link"));
        assert!(orphan.next.is_none());
        Ok(())
    }

    #[test]
    fn epoch_millis_match_the_jvm_utc_formatter() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_read_projection/epoch_millis.tsv"
        ));
        assert_eq!(cases.lines().count(), 9);
        for line in cases.lines() {
            let (epoch, expected) = line.split_once('\t').unwrap();
            assert_eq!(time(epoch.parse().unwrap()).unwrap(), expected, "{epoch}");
        }
        let before_epoch = OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap();
        assert_eq!(
            instant_time(before_epoch).unwrap(),
            "1969-12-31T23:59:59.999Z"
        );
    }
}
