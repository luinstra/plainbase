//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionCodec.kt`.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

use super::{
    Actor, Anchor, AnchorSelection, Author, AuthorKind, CommentId, CommentRecord, DiscussionId,
    DiscussionRecord, DiscussionRecordFields, DiscussionStatus, Entry, FrontmatterExtras,
    HeadingPath, MAX_COMMENT_BYTES, MAX_MARKER_BYTES, PageRef, Quote, QuoteCapture,
    QuoteCaptureFields, Reattachment, Retraction, StatusChange,
};
use crate::content::TreePath;
use crate::kt;
use crate::page::{Detection, FrontmatterBlock, PageId};
use crate::principal::SubjectKey;

/// The outcome of decoding one discussion entry: the record, or why it cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded<T> {
    Ok(T),
    Unreadable(Unreadable),
}

/// Kotlin `Decoded.Unreadable`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Unreadable {
    pub reason: UnreadableReason,
    pub detail: String,
}

/// Kotlin's `Decoded.Unreadable` is a `Decoded<Nothing>`, so it stands in for any `Decoded<T>`.
impl<T> From<Unreadable> for Decoded<T> {
    fn from(unreadable: Unreadable) -> Self {
        Decoded::Unreadable(unreadable)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnreadableReason {
    DuplicateKey,
    MissingKey,
    WrongKind,
    BadValue,
    Symlink,
    TooManyComments,
}

impl UnreadableReason {
    pub fn wire(self) -> &'static str {
        match self {
            UnreadableReason::DuplicateKey => "duplicate_key",
            UnreadableReason::MissingKey => "missing_key",
            UnreadableReason::WrongKind => "wrong_kind",
            UnreadableReason::BadValue => "bad_value",
            UnreadableReason::Symlink => "symlink",
            UnreadableReason::TooManyComments => "too_many_comments",
        }
    }
}

/// Failures encoding caller-supplied extras or timestamps.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscussionCodecError {
    /// A non-UTC timestamp whose UTC instant is outside the `time` year range. The writer rebuilds its timestamps in
    /// UTC and the decoder reads UTC, so only a record built elsewhere can hold one.
    #[error("the UTC instant is outside the `time` year range")]
    TimestampOutOfRange,
    /// Leading or trailing extras hold a carriage return that is not part of a CRLF.
    #[error("Failed requirement.")]
    CarriageReturn,
    /// A leading extras line is neither empty nor indented.
    #[error("Failed requirement.")]
    LeadingLine,
    /// A trailing extras line opens with a key the record type knows.
    #[error("Failed requirement.")]
    TrailingKnownKey,
}

const DISCUSSION_FORMAT: &str = "plainbase-discussion/1";
const COMMENT_FORMAT: &str = "plainbase-comment/1";

// hazard 3: Kotlin builds `stringKeys`, `integerKeys`, `discussionKeys` and `commentKeys` with `setOf`, whose order is
// insertion order, but the codec only tests membership in them.
// Kotlin also declares `listKeys` (`anchor_heading_path`, `reattach_heading_path`) but never reads it: a known key
// that is neither a string nor an integer key is a list key.
const STRING_KEYS: &[&str] = &[
    "format",
    "id",
    "page_id",
    "page_path",
    "status",
    "started_by_issuer",
    "started_by_id",
    "started_by_label",
    "started_by_kind",
    "status_changed_by_issuer",
    "status_changed_by_id",
    "status_changed_by_label",
    "status_changed_at",
    "anchor_kind",
    "anchor_content_hash",
    "anchor_commit",
    "anchor_quote",
    "anchor_prefix",
    "anchor_suffix",
    "anchor_selection",
    "reattached_by_issuer",
    "reattached_by_id",
    "reattached_by_label",
    "reattached_at",
    "reattach_content_hash",
    "reattach_commit",
    "reattach_quote",
    "reattach_prefix",
    "reattach_suffix",
    "reattach_selection",
    "discussion_id",
    "author_issuer",
    "author_id",
    "author_label",
    "author_kind",
    "created",
    "edited_at",
    "retracted_by_issuer",
    "retracted_by_id",
    "retracted_by_label",
    "retracted_at",
];
const INTEGER_KEYS: &[&str] = &[
    "anchor_byte_start",
    "anchor_byte_end",
    "anchor_body_start",
    "anchor_line",
    "reattach_byte_start",
    "reattach_byte_end",
    "reattach_body_start",
    "reattach_line",
];
const DISCUSSION_KEYS: &[&str] = &[
    "format",
    "id",
    "page_id",
    "page_path",
    "status",
    "created",
    "started_by_issuer",
    "started_by_id",
    "started_by_label",
    "started_by_kind",
    "status_changed_by_issuer",
    "status_changed_by_id",
    "status_changed_by_label",
    "status_changed_at",
    "anchor_kind",
    "anchor_content_hash",
    "anchor_commit",
    "anchor_quote",
    "anchor_prefix",
    "anchor_suffix",
    "anchor_byte_start",
    "anchor_byte_end",
    "anchor_body_start",
    "anchor_line",
    "anchor_selection",
    "anchor_heading_path",
    "reattached_by_issuer",
    "reattached_by_id",
    "reattached_by_label",
    "reattached_at",
    "reattach_content_hash",
    "reattach_commit",
    "reattach_quote",
    "reattach_prefix",
    "reattach_suffix",
    "reattach_byte_start",
    "reattach_byte_end",
    "reattach_body_start",
    "reattach_line",
    "reattach_selection",
    "reattach_heading_path",
];
const COMMENT_KEYS: &[&str] = &[
    "format",
    "id",
    "discussion_id",
    "author_issuer",
    "author_id",
    "author_label",
    "author_kind",
    "created",
    "edited_at",
    "retracted_by_issuer",
    "retracted_by_id",
    "retracted_by_label",
    "retracted_at",
];
// These lists are ordered: the first missing key names the `missing_key` detail.
const DISCUSSION_BASE_REQUIRED: &[&str] = &[
    "format",
    "id",
    "page_id",
    "page_path",
    "status",
    "created",
    "started_by_issuer",
    "started_by_id",
    "started_by_label",
    "started_by_kind",
    "anchor_kind",
    "anchor_content_hash",
];
const QUOTE_REQUIRED: &[&str] = &[
    "anchor_quote",
    "anchor_prefix",
    "anchor_suffix",
    "anchor_byte_start",
    "anchor_byte_end",
    "anchor_body_start",
    "anchor_line",
    "anchor_selection",
    "anchor_heading_path",
];
const REATTACHMENT_REQUIRED: &[&str] = &[
    "reattached_by_issuer",
    "reattached_by_id",
    "reattached_by_label",
    "reattached_at",
    "reattach_content_hash",
    "reattach_quote",
    "reattach_prefix",
    "reattach_suffix",
    "reattach_byte_start",
    "reattach_byte_end",
    "reattach_body_start",
    "reattach_line",
    "reattach_selection",
    "reattach_heading_path",
];
const STATUS_GROUP: &[&str] = &[
    "status_changed_by_issuer",
    "status_changed_by_id",
    "status_changed_by_label",
    "status_changed_at",
];
const COMMENT_BASE_REQUIRED: &[&str] = &[
    "format",
    "id",
    "discussion_id",
    "author_issuer",
    "author_id",
    "author_label",
    "author_kind",
    "created",
];
const RETRACTION_GROUP: &[&str] = &[
    "retracted_by_issuer",
    "retracted_by_id",
    "retracted_by_label",
    "retracted_at",
];

/// Encodes and decodes the two on-disk record formats: the discussion marker and a comment.
#[derive(Debug)]
pub struct DiscussionCodec;

impl DiscussionCodec {
    // hazard 11: Kotlin throws IllegalArgumentException from the extras `require`s (see `DiscussionCodecError`). The
    // only main-code callers, DiscussionWriter.kt:609-629, do not catch it; `DiscussionWriter.write` lets it out
    // (DiscussionWriterTest expects the throw) and it reaches KtorServer.kt:605's `exception<Throwable>` as a 500.
    // Kotlin's `strictUtf8` would also throw for a lone surrogate in any written string; a Rust `String` cannot hold
    // one, so that refusal cannot happen here.
    pub fn encode_discussion(record: &DiscussionRecord) -> Result<Vec<u8>, DiscussionCodecError> {
        let record = record.fields();
        let mut out = String::new();
        out.push_str("---\n");
        append_leading(&mut out, record.extras.leading())?;
        append_string(&mut out, "format", DISCUSSION_FORMAT);
        append_string(&mut out, "id", &record.id.value());
        append_string(&mut out, "page_id", &record.page.page_id.value());
        append_string(&mut out, "page_path", &record.page.path.value());
        append_string(&mut out, "status", record.status.wire());
        append_string(&mut out, "created", &format_time(record.created)?);
        append_author(&mut out, "started_by", &record.started_by);
        if let Some(change) = &record.status_change {
            append_actor(&mut out, "status_changed_by", &change.by);
            append_string(&mut out, "status_changed_at", &format_time(change.at)?);
        }
        let anchor_kind = match record.anchor {
            Anchor::Page { .. } => "page",
            Anchor::Quote(_) => "quote",
        };
        append_string(&mut out, "anchor_kind", anchor_kind);
        append_string(
            &mut out,
            "anchor_content_hash",
            record.anchor.content_hash(),
        );
        if let Some(commit) = record.anchor.commit() {
            append_string(&mut out, "anchor_commit", commit);
        }
        if let Anchor::Quote(quote) = &record.anchor {
            append_quote(&mut out, "anchor", quote);
        }
        if let Some(reattachment) = &record.reattachment {
            append_actor(&mut out, "reattached_by", &reattachment.by);
            append_string(&mut out, "reattached_at", &format_time(reattachment.at)?);
            append_string(
                &mut out,
                "reattach_content_hash",
                &reattachment.anchor.content_hash,
            );
            if let Some(commit) = &reattachment.anchor.commit {
                append_string(&mut out, "reattach_commit", commit);
            }
            append_quote(&mut out, "reattach", &reattachment.anchor);
        }
        append_trailing(&mut out, record.extras.trailing(), DISCUSSION_KEYS)?;
        out.push_str("---\n");
        Ok(out.into_bytes())
    }

    // hazard 11: as `encode_discussion`.
    pub fn encode_comment(record: &CommentRecord) -> Result<Vec<u8>, DiscussionCodecError> {
        let mut out = String::new();
        out.push_str("---\n");
        append_leading(&mut out, record.extras.leading())?;
        append_string(&mut out, "format", COMMENT_FORMAT);
        append_string(&mut out, "id", &record.id.value());
        append_string(&mut out, "discussion_id", &record.discussion_id.value());
        append_author(&mut out, "author", &record.author);
        append_string(&mut out, "created", &format_time(record.created)?);
        if let Some(edited_at) = record.edited_at {
            append_string(&mut out, "edited_at", &format_time(edited_at)?);
        }
        if let Some(retraction) = &record.retraction {
            append_actor(&mut out, "retracted_by", &retraction.by);
            append_string(&mut out, "retracted_at", &format_time(retraction.at)?);
        }
        append_trailing(&mut out, record.extras.trailing(), COMMENT_KEYS)?;
        out.push_str("---\n");
        out.push_str(&record.body);
        Ok(out.into_bytes())
    }

    pub fn decode_discussion(bytes: &[u8]) -> Decoded<DiscussionRecord> {
        Self::decode_discussion_detected(bytes, FrontmatterBlock::detect(bytes))
    }

    pub(super) fn decode_discussion_detected(
        bytes: &[u8],
        detection: Detection,
    ) -> Decoded<DiscussionRecord> {
        let (values, extras) =
            match parse_document(bytes, detection, MAX_MARKER_BYTES, DISCUSSION_KEYS, false) {
                ParseResult::Error(error) => return unreadable(error).into(),
                ParseResult::Document { values, extras, .. } => (values, extras),
            };
        if let Some(error) = discussion_envelope_error(&values) {
            return error.into();
        }
        // hazard 11: Kotlin wraps the rest in `catch (IllegalArgumentException)` and decodes the throw as bad value
        // with its message (DiscussionCodec.kt:173). The constructors it guards are refused before they could throw:
        // `SubjectKey` by `actor`'s blank check, `DiscussionRecord` by the page-anchor-with-reattachment check in
        // `discussion_anchors`. `DiscussionRecord::new`'s error is still mapped the Kotlin way below.
        let fields = match discussion_fields(&values) {
            Decoded::Ok(fields) => fields,
            Decoded::Unreadable(unreadable) => return unreadable.into(),
        };
        let anchors = match discussion_anchors(&values) {
            Decoded::Ok(anchors) => anchors,
            Decoded::Unreadable(unreadable) => return unreadable.into(),
        };
        let record = DiscussionRecord::new(DiscussionRecordFields {
            id: fields.id,
            page: fields.page,
            status: fields.status,
            created: fields.created,
            started_by: fields.started_by,
            status_change: fields.status_change,
            anchor: anchors.anchor,
            reattachment: anchors.reattachment,
            extras,
        });
        match record {
            Ok(record) => Decoded::Ok(record),
            Err(failure) => bad(failure.to_string()).into(),
        }
    }

    pub fn decode_comment(bytes: &[u8]) -> Decoded<CommentRecord> {
        let (values, extras, body) = match parse_document(
            bytes,
            FrontmatterBlock::detect(bytes),
            MAX_COMMENT_BYTES,
            COMMENT_KEYS,
            true,
        ) {
            ParseResult::Error(error) => return unreadable(error).into(),
            ParseResult::Document {
                values,
                extras,
                body,
            } => (values, extras, body),
        };
        if let Some(key) = first_missing(COMMENT_BASE_REQUIRED, &values) {
            return missing(key).into();
        }
        // hazard 11: Kotlin wraps the rest in `catch (IllegalArgumentException)` (DiscussionCodec.kt:258). Nothing
        // below can throw it: `SubjectKey` is refused first by `actor`'s blank check, and `CommentRecord` has no
        // `require`.
        if string(&values, "format") != COMMENT_FORMAT {
            return bad("unsupported comment format").into();
        }
        let Some(id) = CommentId::of(string(&values, "id")) else {
            return bad("invalid comment id").into();
        };
        let Some(discussion_id) = DiscussionId::of(string(&values, "discussion_id")) else {
            return bad("invalid discussion id").into();
        };
        let Some(author) = author(&values, "author") else {
            return bad("invalid author").into();
        };
        let Some(created) = instant(string(&values, "created")) else {
            return bad("invalid created time").into();
        };
        let edited_at = match str_value(&values, "edited_at") {
            Some(text) => match instant(text) {
                Some(at) => Some(at),
                None => return bad("invalid edit time").into(),
            },
            None => None,
        };
        // hazard 5: `isBlank` is Kotlin's whitespace set.
        if all_present(RETRACTION_GROUP, &values)
            && kt::is_blank(string(&values, "retracted_by_id"))
        {
            return bad("retraction actor id is blank").into();
        }
        let retraction =
            match optional_actor_group(&values, RETRACTION_GROUP, "retracted_by", "retracted_at") {
                Some(change) => Some(Retraction {
                    by: change.by,
                    at: change.at,
                }),
                None if any_present(RETRACTION_GROUP, &values) => {
                    return bad("incomplete retraction group").into();
                }
                None => None,
            };
        Decoded::Ok(CommentRecord {
            id,
            discussion_id,
            author,
            created,
            edited_at,
            retraction,
            body,
            extras,
        })
    }

    /// Reads the page id of a marker that may not decode, from the first line that is exactly
    /// `page_id: "<lowercase canonical uuid>"`.
    pub fn peek_page_id(marker_bytes: &[u8]) -> Option<PageId> {
        Self::peek_page_id_detected(marker_bytes, FrontmatterBlock::detect(marker_bytes))
    }

    pub(super) fn peek_page_id_detected(
        marker_bytes: &[u8],
        detection: Detection,
    ) -> Option<PageId> {
        let Detection::Present(detection) = detection else {
            return None;
        };
        // hazard 6: Kotlin scans bytes and ends a line at either a CR or an LF, then skips the whole run of CR and LF
        // bytes, so CRLF, CR-only and blank lines all split here. Nothing uses `str::lines`.
        // hazard 8: Kotlin compares against `'\n'.code.toByte()` and `'\r'.code.toByte()`; equality on the same bit
        // patterns as these u8 values.
        let is_eol = |byte: u8| byte == b'\n' || byte == b'\r';
        let mut start = detection.inner_start;
        while start < detection.inner_end {
            let mut end = start;
            while end < detection.inner_end && !is_eol(marker_bytes[end]) {
                end += 1;
            }
            if let Some(line) = strict_decode_or_null(&marker_bytes[start..end])
                && let Some(text) = match_page_id_peek(&line)
            {
                return PageId::of(text).filter(|it| it.value() == text);
            }
            while end < detection.inner_end && is_eol(marker_bytes[end]) {
                end += 1;
            }
            start = end;
        }
        None
    }
}

/// Kotlin's `Map<String, Any>` values: a quoted string, an integer or a list of quoted strings.
enum Value {
    Str(String),
    Int(i64),
    List(Vec<String>),
}

// hazard 3: Kotlin uses `linkedMapOf`, but the codec only looks keys up and never iterates the map.
type Values = HashMap<String, Value>;

enum ParseResult {
    Document {
        values: Values,
        extras: FrontmatterExtras,
        body: String,
    },
    Error(DecodeError),
}

enum LineResult {
    Values {
        values: Values,
        extras: FrontmatterExtras,
    },
    Error(DecodeError),
}

enum KnownResult {
    Value(Value),
    WrongKind,
    Error(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    String,
    Integer,
    List,
}

struct DecodeError {
    reason: UnreadableReason,
    detail: String,
}

struct DiscussionFields {
    id: DiscussionId,
    page: PageRef,
    status: DiscussionStatus,
    created: OffsetDateTime,
    started_by: Author,
    status_change: Option<StatusChange>,
}

struct DiscussionAnchors {
    anchor: Anchor,
    reattachment: Option<Reattachment>,
}

fn discussion_envelope_error(values: &Values) -> Option<Unreadable> {
    if let Some(key) = first_missing(DISCUSSION_BASE_REQUIRED, values) {
        return Some(missing(key));
    }
    if string(values, "format") != DISCUSSION_FORMAT {
        return Some(bad("unsupported discussion format"));
    }
    if string(values, "anchor_kind") == "quote" && !all_present(QUOTE_REQUIRED, values) {
        return Some(bad("incomplete quote anchor"));
    }
    None
}

fn discussion_fields(values: &Values) -> Decoded<DiscussionFields> {
    let Some(id) = DiscussionId::of(string(values, "id")) else {
        return bad("invalid discussion id").into();
    };
    let page_id_text = string(values, "page_id");
    let Some(page_id) = PageId::of(page_id_text).filter(|it| it.value() == page_id_text) else {
        return bad("invalid page id").into();
    };
    let page_path_text = string(values, "page_path");
    let Some(page_path) = TreePath::of(page_path_text).filter(|it| it.value() == page_path_text)
    else {
        return bad("invalid page path").into();
    };
    let status_text = string(values, "status");
    let Some(status) = DiscussionStatus::ENTRIES
        .into_iter()
        .find(|it| it.wire() == status_text)
    else {
        return bad("invalid status").into();
    };
    let Some(created) = instant(string(values, "created")) else {
        return bad("invalid created time").into();
    };
    let Some(started_by) = author(values, "started_by") else {
        return bad("invalid starter").into();
    };
    // hazard 5: `isBlank` is Kotlin's whitespace set.
    if all_present(STATUS_GROUP, values) && kt::is_blank(string(values, "status_changed_by_id")) {
        return bad("status actor id is blank").into();
    }
    let status_change = match optional_actor_group(
        values,
        STATUS_GROUP,
        "status_changed_by",
        "status_changed_at",
    ) {
        Some(change) => Some(change),
        None if any_present(STATUS_GROUP, values) => return bad("incomplete status group").into(),
        None => None,
    };
    Decoded::Ok(DiscussionFields {
        id,
        page: PageRef {
            page_id,
            path: page_path,
        },
        status,
        created,
        started_by,
        status_change,
    })
}

fn discussion_anchors(values: &Values) -> Decoded<DiscussionAnchors> {
    let content_hash = string(values, "anchor_content_hash");
    if !is_sha256(content_hash) {
        return bad("invalid content hash").into();
    }
    if values.contains_key("anchor_commit") && optional_commit(values, "anchor_commit").is_none() {
        return bad("invalid anchor commit").into();
    }
    let anchor_commit = optional_commit(values, "anchor_commit");
    let has_reattachment = reattachment_keys().any(|key| values.contains_key(key));
    if has_reattachment && !all_present(REATTACHMENT_REQUIRED, values) {
        return bad("incomplete reattachment group").into();
    }
    let anchor = match string(values, "anchor_kind") {
        "page" => {
            if QUOTE_REQUIRED
                .iter()
                .copied()
                .chain(reattachment_keys())
                .any(|key| values.contains_key(key))
            {
                return bad("page anchor has quote data").into();
            }
            Anchor::Page {
                content_hash: content_hash.to_owned(),
                commit: anchor_commit,
            }
        }
        "quote" => match quote_anchor(values, "anchor") {
            Some(quote) => Anchor::Quote(quote),
            None => return bad("invalid quote").into(),
        },
        _ => return bad("invalid anchor kind").into(),
    };
    let reattachment = build_reattachment(values);
    if has_reattachment && reattachment.is_none() {
        return bad("invalid reattachment group").into();
    }
    if matches!(anchor, Anchor::Page { .. }) && reattachment.is_some() {
        return bad("page anchor has reattachment").into();
    }
    Decoded::Ok(DiscussionAnchors {
        anchor,
        reattachment,
    })
}

fn parse_document(
    bytes: &[u8],
    detection: Detection,
    cap: usize,
    document_keys: &[&str],
    include_body: bool,
) -> ParseResult {
    let error = |detail: &str| {
        ParseResult::Error(DecodeError {
            reason: UnreadableReason::BadValue,
            detail: detail.to_owned(),
        })
    };
    if bytes.len() > cap {
        return error(&format!("entry exceeds {cap} bytes"));
    }
    let Detection::Present(detection) = detection else {
        return error("frontmatter is absent");
    };
    if !valid_eols(bytes, detection.bom_length, detection.body_start) {
        return error("frontmatter has a lone carriage return");
    }
    let Some(inner) = strict_decode_or_null(&bytes[detection.inner_start..detection.inner_end])
    else {
        return error("frontmatter is not strict UTF-8");
    };
    let normalized = inner.replace("\r\n", "\n");
    let lines = split_lines(normalized.strip_suffix('\n').unwrap_or(&normalized));
    let body = if include_body {
        match strict_decode_or_null(&bytes[detection.body_start..]) {
            Some(body) => body,
            None => return error("comment body is not strict UTF-8"),
        }
    } else {
        String::new()
    };
    match parse_lines(&lines, document_keys) {
        LineResult::Error(error) => ParseResult::Error(error),
        LineResult::Values { values, extras } => ParseResult::Document {
            values,
            extras,
            body,
        },
    }
}

fn parse_lines(lines: &[&str], document_keys: &[&str]) -> LineResult {
    let leading_end = lines
        .iter()
        .position(|line| !is_block_continuation(line))
        .unwrap_or(lines.len());
    let leading_lines: Vec<&str> = lines[..leading_end]
        .iter()
        .copied()
        .filter(|line| !line.is_empty())
        .collect();
    let leading = (!leading_lines.is_empty()).then(|| leading_lines.join("\n") + "\n");
    let mut values = Values::new();
    let mut trailing = String::new();
    let mut index = leading_end;
    while index < lines.len() {
        if is_block_continuation(lines[index]) {
            index += 1;
        } else {
            let start = index;
            index += 1;
            while index < lines.len() && is_block_continuation(lines[index]) {
                index += 1;
            }
            let block = &lines[start..index];
            if let Some(error) =
                append_parsed_block(block, &mut values, &mut trailing, document_keys)
            {
                return LineResult::Error(error);
            }
        }
    }
    let leading_text = leading.unwrap_or_default();
    // hazard 1: Kotlin passes `leadingText.length`, UTF-16 units, as `leadingLength`. That offset never leaves memory,
    // and `FrontmatterExtras::new` takes a byte offset, so this passes the byte length.
    let leading_length = leading_text.len();
    let extras = FrontmatterExtras::new(leading_text + &trailing, leading_length)
        .expect("the leading text is a prefix of the extras content");
    LineResult::Values { values, extras }
}

/// A line that continues the block above it: empty, or indented by a space.
fn is_block_continuation(line: &str) -> bool {
    line.is_empty() || line.starts_with(' ')
}

fn append_parsed_block(
    block: &[&str],
    values: &mut Values,
    trailing: &mut String,
    document_keys: &[&str],
) -> Option<DecodeError> {
    let Some(key) = head_key(block[0]).filter(|key| document_keys.contains(key)) else {
        trailing.push_str(&block.join("\n"));
        trailing.push('\n');
        return None;
    };
    if values.contains_key(key) {
        return Some(DecodeError {
            reason: UnreadableReason::DuplicateKey,
            detail: format!("duplicate key '{key}'"),
        });
    }
    // hazard 1: Kotlin passes `head.value.length`, the UTF-16 length of `key:`; the key is ASCII, so it is the byte
    // length too.
    match parse_known_block(key, key.len() + 1, block) {
        KnownResult::WrongKind => Some(DecodeError {
            reason: UnreadableReason::WrongKind,
            detail: format!("wrong kind for '{key}'"),
        }),
        KnownResult::Error(detail) => Some(DecodeError {
            reason: UnreadableReason::BadValue,
            detail,
        }),
        KnownResult::Value(value) => {
            values.insert(key.to_owned(), value);
            None
        }
    }
}

fn parse_known_block(key: &str, colon_end: usize, block: &[&str]) -> KnownResult {
    // hazard 1: `colon_end` and the `substring(1)` below are UTF-16 offsets in Kotlin. Both step over ASCII (`key:`
    // and one space), so the byte offsets are the same and land on character boundaries.
    let rest = &block[0][colon_end..];
    let malformed = || KnownResult::Error(format!("malformed value for '{key}'"));
    let actual_kind = if rest.is_empty() {
        ValueKind::List
    } else if !rest.starts_with(' ') || rest.starts_with("  ") {
        return malformed();
    } else if &rest[1..] == "[]" {
        ValueKind::List
    } else if rest[1..].starts_with('"') {
        ValueKind::String
    // hazard 8: Kotlin's `it in '0'..'9'` takes ASCII digits only, as `is_ascii_digit` does.
    } else if !rest[1..].is_empty() && rest[1..].bytes().all(|byte| byte.is_ascii_digit()) {
        ValueKind::Integer
    } else {
        return malformed();
    };
    let expected_kind = if STRING_KEYS.contains(&key) {
        ValueKind::String
    } else if INTEGER_KEYS.contains(&key) {
        ValueKind::Integer
    } else {
        ValueKind::List
    };
    if actual_kind != expected_kind {
        return KnownResult::WrongKind;
    }
    let continuation: Vec<&str> = block[1..]
        .iter()
        .copied()
        .filter(|line| !line.is_empty())
        .collect();
    match expected_kind {
        ValueKind::String => {
            if !continuation.is_empty() {
                return KnownResult::Error(format!("scalar '{key}' has continuation lines"));
            }
            match parse_quoted(&rest[1..]) {
                Some(value) => KnownResult::Value(Value::Str(value)),
                None => KnownResult::Error(format!("invalid quoted value for '{key}'")),
            }
        }
        ValueKind::Integer => {
            if !continuation.is_empty() {
                return KnownResult::Error(format!("integer '{key}' has continuation lines"));
            }
            let text = &rest[1..];
            if !matches_integer(text) {
                return KnownResult::Error(format!("invalid integer for '{key}'"));
            }
            // hazard 8: Kotlin's `toLong()` would take a sign and non-ASCII digits, but `matches_integer` admits at
            // most ten ASCII digits, so folding them is exact and stays below 10^10.
            let value = text
                .bytes()
                .fold(0_i64, |value, digit| value * 10 + i64::from(digit - b'0'));
            KnownResult::Value(Value::Int(value))
        }
        ValueKind::List => {
            if !rest.is_empty() && &rest[1..] == "[]" {
                if continuation.is_empty() {
                    KnownResult::Value(Value::List(Vec::new()))
                } else {
                    KnownResult::Error(format!("empty list '{key}' has items"))
                }
            } else {
                if continuation.is_empty() {
                    return KnownResult::Error(format!("list '{key}' has no items"));
                }
                let mut items = Vec::new();
                for line in continuation {
                    if !line.starts_with("  - \"") || !line.ends_with('"') {
                        return KnownResult::Error(format!("malformed item for '{key}'"));
                    }
                    // hazard 1: `substring(4)` steps over the ASCII `  - `, so four bytes.
                    match parse_quoted(&line[4..]) {
                        Some(value) => items.push(value),
                        None => return KnownResult::Error(format!("invalid item for '{key}'")),
                    }
                }
                KnownResult::Value(Value::List(items))
            }
        }
    }
}

/// Kotlin's `parseQuoted`. Its `Result.failure` messages are dropped by both callers, which report a fixed detail, so
/// this returns `None` instead.
// hazard 1: Kotlin indexes UTF-16 units; this walks bytes and only ever stops on a character boundary. Every decision
// is on an ASCII byte (`"`, `\`, an escape letter, four hex digits) or on a whole character, so the outcome is the
// same: a unit index and a byte index agree on whether an ASCII character is the last one, and on whether four ASCII
// hex digits and at least one more character follow a `\u`.
fn parse_quoted(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'"' {
        return None;
    }
    let mut out = String::new();
    let mut index = 1;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => return (index == bytes.len() - 1).then_some(out),
            b'\\' => {
                match *bytes.get(index + 1)? {
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'n' => out.push('\n'),
                    // hazard 6: an escape letter that yields a CR inside the value; nothing is split here.
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if index + 6 >= bytes.len() {
                            return None;
                        }
                        let hex = &bytes[index + 2..index + 6];
                        // hazard 8: Kotlin checks each unit against `0-9`, `a-f` and `A-F` before `toInt(16)`, so
                        // only ASCII hex digits reach the conversion and no sign is possible.
                        if !hex.iter().all(u8::is_ascii_hexdigit) {
                            return None;
                        }
                        let code_point = hex.iter().fold(0_u32, |value, &digit| {
                            value * 16 + char::from(digit).to_digit(16).expect("an ASCII hex digit")
                        });
                        // Kotlin refuses 0xD800 to 0xDFFF; `char::from_u32` is `None` for exactly those here.
                        out.push(char::from_u32(code_point)?);
                        index += 4;
                    }
                    _ => return None,
                }
                index += 2;
            }
            _ => {
                let character = text[index..]
                    .chars()
                    .next()
                    .expect("the index is on a character boundary");
                if is_escaped_code_point(character) {
                    return None;
                }
                out.push(character);
                index += character.len_utf8();
            }
        }
    }
    None
}

/// Kotlin's `rawEscapeSet` (refused raw inside a quoted value) and `escapedCodePoints` (written as `\uXXXX`), which
/// hold the same code points: C0, DEL, C1, U+2028, U+2029, U+FEFF, U+FFFE and U+FFFF.
// hazard 3: both are Kotlin `Set`s used only for membership.
fn is_escaped_code_point(character: char) -> bool {
    matches!(
        character,
        '\u{0000}'..='\u{001F}'
            | '\u{007F}'..='\u{009F}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{FEFF}'
            | '\u{FFFE}'
            | '\u{FFFF}'
    )
}

fn append_quote(out: &mut String, prefix: &str, anchor: &Quote) {
    let capture = anchor.capture.fields();
    append_string(out, &format!("{prefix}_quote"), &capture.quote);
    append_string(out, &format!("{prefix}_prefix"), &capture.prefix);
    append_string(out, &format!("{prefix}_suffix"), &capture.suffix);
    append_integer(out, &format!("{prefix}_byte_start"), capture.byte_start);
    append_integer(out, &format!("{prefix}_byte_end"), capture.byte_end);
    append_integer(out, &format!("{prefix}_body_start"), capture.body_start);
    append_integer(out, &format!("{prefix}_line"), capture.line);
    append_string(
        out,
        &format!("{prefix}_selection"),
        capture.selection.wire(),
    );
    out.push_str(prefix);
    out.push_str("_heading_path:");
    if capture.heading_path.entries.is_empty() {
        out.push_str(" []\n");
    } else {
        out.push('\n');
        for entry in &capture.heading_path.entries {
            out.push_str("  - ");
            out.push_str(&quote(&format!("{} {}", entry.level(), entry.text())));
            out.push('\n');
        }
    }
}

/// Kotlin's `quote(values, prefix)`, renamed because Rust has no overloading.
fn quote_anchor(values: &Values, prefix: &str) -> Option<Quote> {
    let hash = str_value(values, &format!("{prefix}_content_hash"))?;
    let commit_key = format!("{prefix}_commit");
    if values.contains_key(&commit_key) && optional_commit(values, &commit_key).is_none() {
        return None;
    }
    let commit = optional_commit(values, &commit_key);
    let quote = str_value(values, &format!("{prefix}_quote"))?;
    let before = str_value(values, &format!("{prefix}_prefix"))?;
    let after = str_value(values, &format!("{prefix}_suffix"))?;
    let start = long_value(values, &format!("{prefix}_byte_start"))?;
    let end = long_value(values, &format!("{prefix}_byte_end"))?;
    let body_start = long_value(values, &format!("{prefix}_body_start"))?;
    let line = long_value(values, &format!("{prefix}_line"))?;
    let selection_text = str_value(values, &format!("{prefix}_selection"));
    let selection = AnchorSelection::ENTRIES
        .into_iter()
        .find(|it| Some(it.wire()) == selection_text)?;
    let raw_headings = list_value(values, &format!("{prefix}_heading_path"))?;
    let headings = raw_headings
        .iter()
        .map(|raw| {
            let (level, text) = match_heading(raw)?;
            // hazard 11: Kotlin's `HeadingPath.Entry` throws for a level outside 1 to 6, outside the `runCatching`
            // below; `match_heading` admits 1 to 6 only, so it cannot.
            Some(Entry::new(level, text).expect("the heading pattern admits levels 1 to 6"))
        })
        .collect::<Option<Vec<Entry>>>()?;
    if !is_sha256(hash) {
        return None;
    }
    // hazard 11: Kotlin's `runCatching { ... }.getOrNull()` turns QuoteCapture's `require` throws into a null anchor.
    let capture = QuoteCapture::new(QuoteCaptureFields {
        quote: quote.to_owned(),
        prefix: before.to_owned(),
        suffix: after.to_owned(),
        byte_start: start,
        byte_end: end,
        body_start,
        line,
        selection,
        heading_path: HeadingPath { entries: headings },
    })
    .ok()?;
    Some(Quote {
        content_hash: hash.to_owned(),
        commit,
        capture,
    })
}

fn build_reattachment(values: &Values) -> Option<Reattachment> {
    if !reattachment_keys().any(|key| values.contains_key(key)) {
        return None;
    }
    if !all_present(REATTACHMENT_REQUIRED, values) {
        return None;
    }
    let actor = actor(values, "reattached_by")?;
    let at = instant(str_value(values, "reattached_at")?)?;
    let anchor = quote_anchor(values, "reattach")?;
    Some(Reattachment {
        by: actor,
        at,
        anchor,
    })
}

fn reattachment_keys() -> impl Iterator<Item = &'static str> {
    REATTACHMENT_REQUIRED
        .iter()
        .copied()
        .chain(["reattach_commit"])
}

fn optional_actor_group(
    values: &Values,
    keys: &[&str],
    actor_prefix: &str,
    time_key: &str,
) -> Option<StatusChange> {
    if !any_present(keys, values) {
        return None;
    }
    if !all_present(keys, values) {
        return None;
    }
    let actor = actor(values, actor_prefix)?;
    let at = instant(str_value(values, time_key)?)?;
    Some(StatusChange { by: actor, at })
}

fn actor(values: &Values, prefix: &str) -> Option<Actor> {
    let issuer = str_value(values, &format!("{prefix}_issuer"))?;
    let id = str_value(values, &format!("{prefix}_id"))?;
    let label = str_value(values, &format!("{prefix}_label"))?;
    // hazard 5: `isBlank` is Kotlin's whitespace set, the same test `SubjectKey::new` makes.
    if kt::is_blank(issuer) || kt::is_blank(id) {
        return None;
    }
    // hazard 11: SubjectKey's `require` throws only for a blank part, refused just above, so Kotlin's catch at
    // DiscussionCodec.kt:173 and :258 never sees it.
    let subject = SubjectKey::new(issuer, id).expect("issuer and id are not blank");
    Some(Actor {
        subject,
        label: label.to_owned(),
    })
}

fn author(values: &Values, prefix: &str) -> Option<Author> {
    let actor = actor(values, prefix)?;
    let kind_text = str_value(values, &format!("{prefix}_kind"));
    let kind = AuthorKind::ENTRIES
        .into_iter()
        .find(|it| Some(it.wire()) == kind_text)?;
    Some(Author { actor, kind })
}

/// Kotlin's `instant`: the exact `yyyy-MM-ddTHH:mm:ss.SSSZ` shape, a real UTC date and time, and a value that
/// formats back to the same text.
// hazard 11: Kotlin's `runCatching` contains `java.time.Instant.parse` failures as null; the `time` constructors
// return errors that `.ok()?` turns into `None` the same way.
// `java.time.Instant.parse` also takes `24:00:00.000` (as the next midnight) and `23:59:60` (as `23:59:59`), but
// neither formats back to its input, so Kotlin refuses both; the `time` constructors refuse them outright.
fn instant(value: &str) -> Option<OffsetDateTime> {
    if !matches_time_pattern(value) {
        return None;
    }
    let number = |range: std::ops::Range<usize>| {
        value.as_bytes()[range]
            .iter()
            .fold(0_u16, |number, digit| number * 10 + u16::from(digit - b'0'))
    };
    let year = i32::from(number(0..4));
    let month = Month::try_from(u8::try_from(number(5..7)).ok()?).ok()?;
    let day = u8::try_from(number(8..10)).ok()?;
    let hour = u8::try_from(number(11..13)).ok()?;
    let minute = u8::try_from(number(14..16)).ok()?;
    let second = u8::try_from(number(17..19)).ok()?;
    let millisecond = number(20..23);
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let time = Time::from_hms_milli(hour, minute, second, millisecond).ok()?;
    let result = PrimitiveDateTime::new(date, time).assume_utc();
    (format_time(result).ok()? == value).then_some(result)
}

/// Kotlin's `formatTime`: the instant truncated to epoch milliseconds, as `uuuu-MM-dd'T'HH:mm:ss.SSS'Z'` in UTC.
fn format_time(value: OffsetDateTime) -> Result<String, DiscussionCodecError> {
    // Kotlin formats `Instant.ofEpochMilli(toEpochMilliseconds())`: floor to the millisecond, then read in UTC, so
    // the offset of `value` does not matter.
    let millis = value.unix_timestamp_nanos().div_euclid(1_000_000);
    let utc = OffsetDateTime::from_unix_timestamp_nanos(millis * 1_000_000)
        .map_err(|_| DiscussionCodecError::TimestampOutOfRange)?;
    // `uuuu` pads to four digits and signs only a negative year or one past four digits (SignStyle.EXCEEDS_PAD).
    let year = match utc.year() {
        year if year < 0 => format!("-{:04}", -year),
        year if year > 9_999 => format!("+{year}"),
        year => format!("{year:04}"),
    };
    Ok(format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        u8::from(utc.month()),
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second(),
        utc.millisecond()
    ))
}

fn optional_commit(values: &Values, key: &str) -> Option<String> {
    let text = str_value(values, key)?;
    is_comment_hash(text).then(|| text.to_owned())
}

fn append_author(out: &mut String, prefix: &str, author: &Author) {
    append_actor(out, prefix, &author.actor);
    append_string(out, &format!("{prefix}_kind"), author.kind.wire());
}

fn append_actor(out: &mut String, prefix: &str, actor: &Actor) {
    append_string(out, &format!("{prefix}_issuer"), actor.subject.issuer());
    append_string(out, &format!("{prefix}_id"), actor.subject.id());
    append_string(out, &format!("{prefix}_label"), &actor.label);
}

/// One `key: "value"` line, as Kotlin's repeated `append(key).append(": ").append(quote(value)).append('\n')`.
fn append_string(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(": ");
    out.push_str(&quote(value));
    out.push('\n');
}

/// One `key: 123` line. `i64`'s decimal text is Kotlin's `Long` text.
fn append_integer(out: &mut String, key: &str, value: i64) {
    out.push_str(key);
    out.push_str(": ");
    out.push_str(&value.to_string());
    out.push('\n');
}

fn append_leading(out: &mut String, leading: Option<&str>) -> Result<(), DiscussionCodecError> {
    let Some(leading) = leading.filter(|it| !it.is_empty()) else {
        return Ok(());
    };
    let normalized = normalize_extras(leading)?;
    let lines = split_lines(normalized.strip_suffix('\n').unwrap_or(&normalized));
    // hazard 11: Kotlin's `require`; see `encode_discussion`.
    if !lines.iter().all(|line| is_block_continuation(line)) {
        return Err(DiscussionCodecError::LeadingLine);
    }
    out.push_str(&normalized);
    if !normalized.ends_with('\n') {
        out.push('\n');
    }
    Ok(())
}

fn append_trailing(
    out: &mut String,
    trailing: &str,
    document_keys: &[&str],
) -> Result<(), DiscussionCodecError> {
    if trailing.is_empty() {
        return Ok(());
    }
    let normalized = normalize_extras(trailing)?;
    let lines = split_lines(normalized.strip_suffix('\n').unwrap_or(&normalized));
    for line in lines.iter().filter(|line| !is_block_continuation(line)) {
        // hazard 11: Kotlin's `require`; see `encode_discussion`.
        if head_key(line).is_some_and(|key| document_keys.contains(&key)) {
            return Err(DiscussionCodecError::TrailingKnownKey);
        }
    }
    out.push_str(&normalized);
    if !normalized.ends_with('\n') {
        out.push('\n');
    }
    Ok(())
}

fn normalize_extras(value: &str) -> Result<String, DiscussionCodecError> {
    // Kotlin first runs `strictUtf8(value)`, which refuses a lone surrogate; a Rust `str` cannot hold one.
    let normalized = value.replace("\r\n", "\n");
    // hazard 6 and 11: a CR left after CRLF folding fails Kotlin's `require`; see `encode_discussion`.
    if normalized.contains('\r') {
        return Err(DiscussionCodecError::CarriageReturn);
    }
    Ok(normalized)
}

/// Kotlin's `quote(value)`: a double-quoted scalar with five short escapes and `\uXXXX`, in uppercase hex, for the
/// rest of `is_escaped_code_point`.
// hazard 1: Kotlin steps by code point with `codePointAt` and `Character.charCount`; `chars` steps by the same code
// points.
fn quote(value: &str) -> String {
    let mut out = String::from("\"");
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            // hazard 6: a CR in a value is written as the `\r` escape, so no raw CR reaches the file.
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // hazard 4: Kotlin's `uppercase()` only sees hex digits here, which are ASCII, so `{:04X}` is the same
            // text. Every escaped code point is at most 0xFFFF, so four digits always suffice.
            character if is_escaped_code_point(character) => {
                out.push_str(&format!("\\u{:04X}", u32::from(character)));
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

/// Kotlin's private `splitLines`: splits on `\n` only, keeping a CR as text, and empty text has no lines.
// hazard 6: this is not `kt::lines`, which would also split on a CR.
// hazard 1: Kotlin slices at the UTF-16 index of each `\n`; splitting the bytes at the same ASCII `\n` gives the same
// pieces.
fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').collect()
    }
}

/// True when every CR in `bytes[start..end]` is followed by an LF inside the range.
// hazard 6: a CR-only line ending, which `FrontmatterBlock` accepts, is refused here.
// hazard 8: Kotlin compares against `'\r'.code.toByte()` and `'\n'.code.toByte()`; equality on the same bit patterns.
fn valid_eols(bytes: &[u8], start: usize, end: usize) -> bool {
    let mut index = start;
    while index < end {
        if bytes[index] == b'\r' {
            if index + 1 >= end || bytes[index + 1] != b'\n' {
                return false;
            }
            index += 1;
        }
        index += 1;
    }
    true
}

/// Kotlin's `strictDecodeOrNull`: the JDK UTF-8 decoder with malformed and unmappable input set to REPORT.
// hazard 9: `kt::decode_to_string_strict` accepts exactly what that decoder accepts. It keeps a leading U+FEFF, as the
// JDK decoder does.
// hazard 11: Kotlin's `catch (Exception)` maps the decoder's throw to null; the `Err` becomes `None`.
fn strict_decode_or_null(bytes: &[u8]) -> Option<String> {
    kt::decode_to_string_strict(bytes).ok()
}

fn first_missing(required: &[&'static str], values: &Values) -> Option<&'static str> {
    required
        .iter()
        .copied()
        .find(|key| !values.contains_key(*key))
}

fn all_present(keys: &[&str], values: &Values) -> bool {
    keys.iter().all(|key| values.contains_key(*key))
}

fn any_present(keys: &[&str], values: &Values) -> bool {
    keys.iter().any(|key| values.contains_key(*key))
}

/// Kotlin's `values.getValue(key) as String`. Every caller has checked the key is present, and a known string key only
/// ever holds a string, so a failure is a bug.
fn string<'a>(values: &'a Values, key: &str) -> &'a str {
    str_value(values, key).unwrap_or_else(|| panic!("Key {key} is missing in the map."))
}

/// Kotlin's `values[key] as? String`.
fn str_value<'a>(values: &'a Values, key: &str) -> Option<&'a str> {
    match values.get(key) {
        Some(Value::Str(text)) => Some(text),
        _ => None,
    }
}

/// Kotlin's `values[key] as? Long`.
fn long_value(values: &Values, key: &str) -> Option<i64> {
    match values.get(key) {
        Some(Value::Int(value)) => Some(*value),
        _ => None,
    }
}

/// Kotlin's `values[key] as? List<*>`.
fn list_value<'a>(values: &'a Values, key: &str) -> Option<&'a [String]> {
    match values.get(key) {
        Some(Value::List(items)) => Some(items),
        _ => None,
    }
}

fn missing(key: &str) -> Unreadable {
    Unreadable {
        reason: UnreadableReason::MissingKey,
        detail: format!("missing key '{key}'"),
    }
}

fn bad(detail: impl Into<String>) -> Unreadable {
    Unreadable {
        reason: UnreadableReason::BadValue,
        detail: detail.into(),
    }
}

fn unreadable(error: DecodeError) -> Unreadable {
    Unreadable {
        reason: error.reason,
        detail: error.detail,
    }
}

// hazard 7: whole-input Kotlin matches use \A and \z, ASCII digits stay [0-9], and
// the heading pattern retains DOT_MATCHES_ALL. Only headPattern is a prefix search.

fn match_page_id_peek(line: &str) -> Option<&str> {
    static PAGE_ID_PEEK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"\Apage_id: "([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})"\z"#,
        )
        .expect("pageIdPeekPattern regex")
    });
    PAGE_ID_PEEK
        .captures(line)?
        .get(1)
        .map(|value| value.as_str())
}

fn matches_time_pattern(value: &str) -> bool {
    static TIME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3}Z\z")
            .expect("timePattern regex")
    });
    TIME.is_match(value)
}

fn matches_integer(text: &str) -> bool {
    static INTEGER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A(?:0|[1-9][0-9]{0,9})\z").expect("integerPattern regex"));
    INTEGER.is_match(text)
}

fn head_key(line: &str) -> Option<&str> {
    static HEAD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A([a-z_]+):").expect("headPattern regex"));
    HEAD.captures(line)?.get(1).map(|value| value.as_str())
}

// hazard 8: Kotlin's groupValues[1].toInt() reads one ASCII digit from 1 to 6.
fn match_heading(raw: &str) -> Option<(i32, &str)> {
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)\A([1-6]) (.*)\z").expect("headingPattern regex"));
    let heading = HEADING.captures(raw)?;
    Some((
        heading
            .get(1)?
            .as_str()
            .parse()
            .expect("heading level digit"),
        heading.get(2)?.as_str(),
    ))
}

fn is_comment_hash(text: &str) -> bool {
    static COMMENT_HASH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A(?:[0-9a-f]{40}|[0-9a-f]{64})\z").expect("commentHashPattern regex")
    });
    COMMENT_HASH.is_match(text)
}

fn is_sha256(text: &str) -> bool {
    static SHA256: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\Asha256:[0-9a-f]{64}\z").expect("sha256Pattern regex"));
    SHA256.is_match(text)
}

#[cfg(test)]
use crate::regex_oracle;

#[cfg(test)]
mod tests {
    #[test]
    fn jvm_regex_page_id_peek() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/discussion-regex.tsv"
            )),
            "pageIdPeekPattern",
            1119,
            |text| match_page_id_peek(text).map(|value| vec![Some(value.to_owned())]),
        );
    }

    #[test]
    fn jvm_regex_time() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/discussion-regex.tsv"
            )),
            "timePattern",
            1543,
            |text| matches_time_pattern(text).then(Vec::new),
        );
    }

    #[test]
    fn jvm_regex_integer() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/discussion-regex.tsv"
            )),
            "integerPattern",
            2919,
            |text| matches_integer(text).then(Vec::new),
        );
    }

    #[test]
    fn jvm_regex_head() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/discussion-regex.tsv"
            )),
            "headPattern",
            2788,
            |text| head_key(text).map(|value| vec![Some(value.to_owned())]),
        );
    }

    #[test]
    fn jvm_regex_heading() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/discussion-regex.tsv"
            )),
            "headingPattern",
            2793,
            |text| {
                match_heading(text)
                    .map(|(level, value)| vec![Some(level.to_string()), Some(value.to_owned())])
            },
        );
    }

    #[test]
    fn jvm_regex_comment_hash() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/discussion-regex.tsv"
            )),
            "commentHashPattern",
            1955,
            |text| is_comment_hash(text).then(Vec::new),
        );
    }

    #[test]
    fn jvm_regex_sha256() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/discussion-regex.tsv"
            )),
            "sha256Pattern",
            1127,
            |text| is_sha256(text).then(Vec::new),
        );
    }

    use std::collections::HashSet;
    use std::fmt::Debug;

    use super::*;
    use crate::discussion::PageBytes;

    const D: &str = "01900000-0000-7000-8000-000000000001";
    const C: &str = "01900000-0000-7000-8000-000000000002";
    const P: &str = "0190aaaa-0000-4000-8000-000000000003";
    const T0: &str = "2026-09-23T10:00:00.000Z";
    const T1: &str = "2026-09-23T11:30:00.250Z";

    fn hash() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    fn commit() -> String {
        "b".repeat(40)
    }

    fn page_text() -> String {
        format!(
            "---\nformat: \"plainbase-discussion/1\"\nid: \"{D}\"\npage_id: \"{P}\"\npage_path: \"guides/setup.md\"\n\
             status: \"open\"\ncreated: \"{T0}\"\nstarted_by_issuer: \"builtin\"\nstarted_by_id: \"u-1\"\n\
             started_by_label: \"Ada\"\nstarted_by_kind: \"human\"\nanchor_kind: \"page\"\n\
             anchor_content_hash: \"{}\"\n---\n",
            hash()
        )
    }

    fn quote_text() -> String {
        format!(
            "---\nformat: \"plainbase-discussion/1\"\nid: \"{D}\"\npage_id: \"{P}\"\npage_path: \"guides/setup.md\"\n\
             status: \"resolved\"\ncreated: \"{T0}\"\nstarted_by_issuer: \"agent\"\nstarted_by_id: \"tok-9\"\n\
             started_by_label: \"ci-bot\"\nstarted_by_kind: \"agent\"\nstatus_changed_by_issuer: \"builtin\"\n\
             status_changed_by_id: \"u-1\"\nstatus_changed_by_label: \"Ada\"\nstatus_changed_at: \"{T1}\"\n\
             anchor_kind: \"quote\"\nanchor_content_hash: \"{}\"\nanchor_commit: \"{}\"\n\
             anchor_quote: \"Run make.\\n\"\nanchor_prefix: \"Build:\\n\\n\"\nanchor_suffix: \"\"\n\
             anchor_byte_start: 8\nanchor_byte_end: 18\nanchor_body_start: 0\nanchor_line: 3\n\
             anchor_selection: \"snapped\"\nanchor_heading_path:\n  - \"1 Setup\"\n  - \"2 Install\"\n---\n",
            hash(),
            commit()
        )
    }

    fn comment_text() -> String {
        format!(
            "---\nformat: \"plainbase-comment/1\"\nid: \"{C}\"\ndiscussion_id: \"{D}\"\n\
             author_issuer: \"builtin\"\nauthor_id: \"u-1\"\nauthor_label: \"Ada\"\nauthor_kind: \"human\"\n\
             created: \"{T0}\"\n---\nLooks good.\n"
        )
    }

    fn retracted_comment_text() -> String {
        format!(
            "---\nformat: \"plainbase-comment/1\"\nid: \"{C}\"\ndiscussion_id: \"{D}\"\n\
             author_issuer: \"anonymous\"\nauthor_id: \"local\"\nauthor_label: \"anonymous\"\n\
             author_kind: \"anonymous\"\ncreated: \"{T0}\"\nedited_at: \"{T1}\"\n\
             retracted_by_issuer: \"anonymous\"\nretracted_by_id: \"local\"\nretracted_by_label: \"anonymous\"\n\
             retracted_at: \"{T1}\"\n---\nretracted by anonymous\n"
        )
    }

    /// Builds an instant from its parts with the `time` API, never through the codec under test.
    fn utc(date: (i32, Month, u8), hour: u8, minute: u8, second: u8, milli: u16) -> OffsetDateTime {
        Date::from_calendar_date(date.0, date.1, date.2)
            .unwrap()
            .with_hms_milli(hour, minute, second, milli)
            .unwrap()
            .assume_utc()
    }

    fn t0() -> OffsetDateTime {
        utc((2026, Month::September, 23), 10, 0, 0, 0)
    }

    fn t1() -> OffsetDateTime {
        utc((2026, Month::September, 23), 11, 30, 0, 250)
    }

    /// Kotlin `actor(id, label, issuer = "builtin")`.
    fn actor(id: &str, label: &str, issuer: &str) -> Actor {
        Actor {
            subject: SubjectKey::new(issuer, id).unwrap(),
            label: label.to_owned(),
        }
    }

    fn entry(level: i32, text: &str) -> Entry {
        Entry::new(level, text).unwrap()
    }

    /// Kotlin `capture(quote, end, start = 0, prefix = "", selection = NARROWED, headings = emptyList())`.
    fn capture(
        quote: &str,
        end: i64,
        start: i64,
        prefix: &str,
        selection: AnchorSelection,
        headings: Vec<Entry>,
    ) -> QuoteCapture {
        QuoteCapture::new(QuoteCaptureFields {
            quote: quote.to_owned(),
            prefix: prefix.to_owned(),
            suffix: String::new(),
            byte_start: start,
            byte_end: end,
            body_start: 0,
            line: 3,
            selection,
            heading_path: HeadingPath { entries: headings },
        })
        .unwrap()
    }

    fn page_ref() -> PageRef {
        PageRef {
            page_id: PageId::require(P).unwrap(),
            path: TreePath::require("guides/setup.md").unwrap(),
        }
    }

    fn page_record() -> DiscussionRecord {
        DiscussionRecord::new(DiscussionRecordFields {
            id: DiscussionId::require(D).unwrap(),
            page: page_ref(),
            status: DiscussionStatus::Open,
            created: t0(),
            started_by: Author {
                actor: actor("u-1", "Ada", "builtin"),
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor: Anchor::Page {
                content_hash: hash(),
                commit: None,
            },
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap()
    }

    fn quote_anchor_of_quote_record() -> Quote {
        Quote {
            content_hash: hash(),
            commit: Some(commit()),
            capture: capture(
                "Run make.\n",
                18,
                8,
                "Build:\n\n",
                AnchorSelection::Snapped,
                vec![entry(1, "Setup"), entry(2, "Install")],
            ),
        }
    }

    fn quote_record() -> DiscussionRecord {
        DiscussionRecord::new(DiscussionRecordFields {
            id: DiscussionId::require(D).unwrap(),
            page: page_ref(),
            status: DiscussionStatus::Resolved,
            created: t0(),
            started_by: Author {
                actor: actor("tok-9", "ci-bot", "agent"),
                kind: AuthorKind::Agent,
            },
            status_change: Some(StatusChange {
                by: actor("u-1", "Ada", "builtin"),
                at: t1(),
            }),
            anchor: Anchor::Quote(quote_anchor_of_quote_record()),
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap()
    }

    fn comment_record() -> CommentRecord {
        CommentRecord {
            id: CommentId::require(C).unwrap(),
            discussion_id: DiscussionId::require(D).unwrap(),
            author: Author {
                actor: actor("u-1", "Ada", "builtin"),
                kind: AuthorKind::Human,
            },
            created: t0(),
            edited_at: None,
            retraction: None,
            body: "Looks good.\n".to_owned(),
            extras: FrontmatterExtras::NONE,
        }
    }

    fn retracted_comment_record() -> CommentRecord {
        CommentRecord {
            author: Author {
                actor: actor("local", "anonymous", "anonymous"),
                kind: AuthorKind::Anonymous,
            },
            edited_at: Some(t1()),
            retraction: Some(Retraction {
                by: actor("local", "anonymous", "anonymous"),
                at: t1(),
            }),
            body: "retracted by anonymous\n".to_owned(),
            ..comment_record()
        }
    }

    /// Kotlin `record.copy(...)`.
    fn with(
        record: &DiscussionRecord,
        change: impl FnOnce(&mut DiscussionRecordFields),
    ) -> DiscussionRecord {
        let mut fields = record.fields().clone();
        change(&mut fields);
        DiscussionRecord::new(fields).unwrap()
    }

    fn encode_discussion(record: &DiscussionRecord) -> Vec<u8> {
        DiscussionCodec::encode_discussion(record).unwrap()
    }

    fn encode_comment(record: &CommentRecord) -> Vec<u8> {
        DiscussionCodec::encode_comment(record).unwrap()
    }

    /// Kotlin `ByteArray.decodeToString()`.
    fn text(bytes: &[u8]) -> String {
        kt::decode_to_string(bytes)
    }

    fn ok<T>(result: Decoded<T>) -> T {
        match result {
            Decoded::Ok(value) => value,
            Decoded::Unreadable(unreadable) => panic!(
                "expected readable entry, got {}: {}",
                unreadable.reason.wire(),
                unreadable.detail
            ),
        }
    }

    fn unreadable<T: Debug>(result: Decoded<T>) -> Unreadable {
        match result {
            Decoded::Unreadable(unreadable) => unreadable,
            Decoded::Ok(value) => panic!("expected Decoded.Unreadable, got {value:?}"),
        }
    }

    fn expect_bad(bytes: &[u8]) {
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(bytes)).reason,
            UnreadableReason::BadValue
        );
    }

    /// Kotlin `substringBeforeLast(delimiter)`: the whole text when the delimiter is absent.
    fn substring_before_last<'a>(text: &'a str, delimiter: &str) -> &'a str {
        text.rfind(delimiter).map_or(text, |at| &text[..at])
    }

    /// Port of the test helper `DiscussionCodecSeedGenerator.Input`.
    struct Input {
        is_comment: bool,
        bytes: Vec<u8>,
    }

    const SEED_LABELS: [&str; 9] = [
        "Ada",
        "NUL\u{0000}",
        "NEL\u{0085}",
        "BOM\u{FEFF}",
        "DEL\u{007F}",
        "CR\rLF\nTAB\t",
        "quote \" and slash \\",
        "non-BMP 😀",
        "decomposed e\u{0301}",
    ];

    fn seed_instant(seed: usize) -> OffsetDateTime {
        if seed.is_multiple_of(2) {
            utc((2026, Month::September, 23), 10, 0, 0, 0)
        } else {
            utc((2026, Month::September, 23), 10, 0, 1, 234)
        }
    }

    /// Kotlin `"sha256:" + seed.toString(16).padStart(64, 'a').takeLast(64)`.
    fn seed_content_hash(seed: usize) -> String {
        let hex = format!("{seed:x}");
        format!("sha256:{}{hex}", "a".repeat(64 - hex.len()))
    }

    fn seed_quote_capture(seed: usize, empty_heading: bool) -> QuoteCapture {
        let quote = format!("needle-{seed} 😀");
        let byte_start = 32 + i64::try_from(seed).unwrap();
        QuoteCapture::new(QuoteCaptureFields {
            byte_end: byte_start + i64::try_from(quote.len()).unwrap(),
            quote,
            prefix: format!("left-{seed}"),
            suffix: format!("right-{seed}"),
            byte_start,
            body_start: 8,
            line: i64::try_from(seed % 1_000 + 1).unwrap(),
            selection: if seed.is_multiple_of(2) {
                AnchorSelection::Narrowed
            } else {
                AnchorSelection::Snapped
            },
            heading_path: if empty_heading {
                HeadingPath::EMPTY
            } else {
                HeadingPath {
                    entries: vec![
                        entry(1, &format!("Setup {seed}")),
                        entry(2, &format!("Details {seed}")),
                    ],
                }
            },
        })
        .unwrap()
    }

    /// Port of the test helper `DiscussionCodecSeedGenerator.generate()`. `generated_seeds_are_the_kotlin_seed_bytes`
    /// pins its 1,000 encodings to the compiled Kotlin generator's bytes.
    fn generate_seeds() -> Vec<Input> {
        (0..1_000)
            .map(|index| {
                let label = format!("{} {index}", SEED_LABELS[index % SEED_LABELS.len()]);
                let actor = Actor {
                    subject: SubjectKey::new("builtin", &format!("seed-{index}")).unwrap(),
                    label,
                };
                let author = Author {
                    actor: actor.clone(),
                    kind: if index % 3 == 0 {
                        AuthorKind::Agent
                    } else {
                        AuthorKind::Human
                    },
                };
                let leading = match index % 5 {
                    0 => format!("  x_lead: {index}\n"),
                    1 => format!("   x_lead: {index}\n"),
                    _ => String::new(),
                };
                let extra_type = if index % 2 == 0 {
                    "author_kind: \"agent\"\n"
                } else {
                    "status: \"open\"\n"
                };
                let extras = FrontmatterExtras::new(
                    format!(
                        "{leading}x_note: |+\n  note with quotes, backslash, emoji 😀, and e\u{0301} ({index})\n\n\
                         {extra_type}"
                    ),
                    // Kotlin's `leading.length`; the leading text is ASCII, so bytes and UTF-16 units agree.
                    leading.len(),
                )
                .unwrap();
                let at = seed_instant(index);
                let id = DiscussionId::require(D).unwrap();
                if index % 2 == 0 {
                    let anchor = if index % 4 == 0 {
                        Anchor::Page {
                            content_hash: seed_content_hash(index),
                            commit: (index % 3 == 0).then(|| "a".repeat(40)),
                        }
                    } else {
                        Anchor::Quote(Quote {
                            content_hash: seed_content_hash(index),
                            commit: (index % 3 == 0).then(|| "b".repeat(40)),
                            capture: seed_quote_capture(index, index % 8 == 2),
                        })
                    };
                    let reattachment = match &anchor {
                        Anchor::Quote(_) if index % 8 == 2 || index % 8 == 6 => Some(Reattachment {
                            by: actor.clone(),
                            at: seed_instant(index + 1_000),
                            anchor: Quote {
                                content_hash: seed_content_hash(index + 1_000),
                                commit: (index % 2 == 0).then(|| "c".repeat(40)),
                                capture: seed_quote_capture(index + 1_000, index % 8 == 6),
                            },
                        }),
                        _ => None,
                    };
                    let status = if index % 6 == 0 {
                        DiscussionStatus::Resolved
                    } else {
                        DiscussionStatus::Open
                    };
                    let record = DiscussionRecord::new(DiscussionRecordFields {
                        id,
                        page: page_ref(),
                        status,
                        created: at,
                        started_by: author,
                        status_change: (status == DiscussionStatus::Resolved).then(|| {
                            StatusChange {
                                by: actor.clone(),
                                at,
                            }
                        }),
                        anchor,
                        reattachment,
                        extras,
                    })
                    .unwrap();
                    Input {
                        is_comment: false,
                        bytes: encode_discussion(&record),
                    }
                } else {
                    let record = CommentRecord {
                        id: CommentId::require(C).unwrap(),
                        discussion_id: id,
                        author,
                        created: at,
                        edited_at: (index % 4 == 1).then(|| seed_instant(index + 2_000)),
                        retraction: (index % 6 == 1).then(|| Retraction {
                            by: actor.clone(),
                            at: seed_instant(index + 3_000),
                        }),
                        body: format!("body {} {index}\n", SEED_LABELS[index % SEED_LABELS.len()]),
                        extras,
                    };
                    Input {
                        is_comment: true,
                        bytes: encode_comment(&record),
                    }
                }
            })
            .collect()
    }

    #[test]
    fn marker_goldens_encode_exactly() {
        assert_eq!(text(&encode_discussion(&page_record())), page_text());
        assert_eq!(text(&encode_discussion(&quote_record())), quote_text());
    }

    #[test]
    fn comment_goldens_encode_exactly() {
        assert_eq!(text(&encode_comment(&comment_record())), comment_text());
        assert_eq!(
            text(&encode_comment(&retracted_comment_record())),
            retracted_comment_text()
        );
    }

    #[test]
    fn reattachment_quote_fields_encode_and_decode_completely() {
        let replacement = Quote {
            content_hash: format!("sha256:{}", "b".repeat(64)),
            commit: None,
            capture: QuoteCapture::new(QuoteCaptureFields {
                quote: "Different.\n".to_owned(),
                prefix: "before".to_owned(),
                suffix: "after".to_owned(),
                byte_start: 22,
                byte_end: 33,
                body_start: 2,
                line: 9,
                selection: AnchorSelection::Narrowed,
                heading_path: HeadingPath {
                    entries: vec![entry(3, "Replacement")],
                },
            })
            .unwrap(),
        };
        let expected = with(&quote_record(), |it| {
            it.reattachment = Some(Reattachment {
                by: actor("u-2", "Bo", "builtin"),
                at: t1(),
                anchor: replacement,
            });
        });
        let bytes = encode_discussion(&expected);
        assert!(text(&bytes).contains(&format!(
            "reattach_content_hash: \"sha256:{}\"",
            "b".repeat(64)
        )));
        assert_eq!(ok(DiscussionCodec::decode_discussion(&bytes)), expected);
    }

    #[test]
    fn canonical_bytes_survive_decode_and_encode_unchanged() {
        for golden in [
            page_text(),
            quote_text(),
            comment_text(),
            retracted_comment_text(),
        ] {
            let bytes = golden.as_bytes();
            let reencoded = if golden.contains("plainbase-comment") {
                encode_comment(&ok(DiscussionCodec::decode_comment(bytes)))
            } else {
                encode_discussion(&ok(DiscussionCodec::decode_discussion(bytes)))
            };
            assert_eq!(text(&reencoded), golden);
        }
    }

    #[test]
    fn decoded_documents_survive_re_encoding() {
        for generated in generate_seeds() {
            if generated.is_comment {
                let first = ok(DiscussionCodec::decode_comment(&generated.bytes));
                let encoded = encode_comment(&first);
                assert_eq!(ok(DiscussionCodec::decode_comment(&encoded)), first);
            } else {
                let first = ok(DiscussionCodec::decode_discussion(&generated.bytes));
                let encoded = encode_discussion(&first);
                assert_eq!(ok(DiscussionCodec::decode_discussion(&encoded)), first);
            }
        }
    }

    #[test]
    fn round_trip_seeds_cover_leading_extras_quote_variants_groups_and_integers() {
        let seeds = generate_seeds();
        let discussions: Vec<DiscussionRecord> = seeds
            .iter()
            .filter(|it| !it.is_comment)
            .map(|it| ok(DiscussionCodec::decode_discussion(&it.bytes)))
            .collect();
        let comments: Vec<CommentRecord> = seeds
            .iter()
            .filter(|it| it.is_comment)
            .map(|it| ok(DiscussionCodec::decode_comment(&it.bytes)))
            .collect();
        let quote_anchors: Vec<&Quote> = discussions
            .iter()
            .filter_map(|it| match &it.fields().anchor {
                Anchor::Quote(quote) => Some(quote),
                Anchor::Page { .. } => None,
            })
            .collect();
        let reattached_anchors: Vec<&Quote> = discussions
            .iter()
            .filter_map(|it| it.fields().reattachment.as_ref().map(|it| &it.anchor))
            .collect();

        let leading_lengths: HashSet<usize> = discussions
            .iter()
            .map(|it| it.fields().extras.leading_length())
            .collect();
        assert!(leading_lengths.len() > 1);
        let statuses: HashSet<DiscussionStatus> =
            discussions.iter().map(|it| it.fields().status).collect();
        assert_eq!(
            statuses,
            HashSet::from([DiscussionStatus::Open, DiscussionStatus::Resolved])
        );
        assert!(
            discussions
                .iter()
                .any(|it| it.fields().status_change.is_some())
        );
        assert!(
            discussions
                .iter()
                .any(|it| matches!(it.fields().anchor, Anchor::Page { .. }))
        );
        assert!(
            quote_anchors
                .iter()
                .any(|it| it.capture.fields().heading_path.entries.is_empty())
        );
        assert!(
            quote_anchors
                .iter()
                .any(|it| !it.capture.fields().heading_path.entries.is_empty())
        );
        let byte_starts: HashSet<i64> = quote_anchors
            .iter()
            .map(|it| it.capture.fields().byte_start)
            .collect();
        assert!(byte_starts.len() > 1);
        assert!(
            discussions
                .iter()
                .any(|it| it.fields().reattachment.is_some())
        );
        assert!(
            reattached_anchors
                .iter()
                .any(|it| it.capture.fields().heading_path.entries.is_empty())
        );
        assert!(
            reattached_anchors.iter().any(|it| !it
                .capture
                .fields()
                .heading_path
                .entries
                .is_empty())
        );
        assert!(comments.iter().any(|it| it.edited_at.is_some()));
        assert!(comments.iter().any(|it| it.retraction.is_some()));
    }

    #[test]
    fn a_leading_continuation_line_is_kept_before_format() {
        let record = with(&page_record(), |it| {
            it.extras = FrontmatterExtras::from_parts(Some("  lead: 1\n"), &[]);
        });
        let encoded = text(&encode_discussion(&record));
        assert_eq!(
            encoded,
            page_text().replace("---\nformat:", "---\n  lead: 1\nformat:")
        );
        assert_eq!(
            ok(DiscussionCodec::decode_discussion(encoded.as_bytes())),
            record
        );
    }

    #[test]
    fn all_unknown_blocks_share_one_extras_string_and_retain_their_blank_lines() {
        let input = page_text()
            .replace("format:", "  lead: 1\nformat:")
            .replace(
                &format!("id: \"{D}\""),
                &format!("id: \"{D}\"\nx_future: \"kept\"\nx_list:\n  - \"a\""),
            )
            .replace(
                "anchor_content_hash:",
                "# note\nx_note: |\n  one\n\n  two\nanchor_content_hash:",
            );
        let decoded = ok(DiscussionCodec::decode_discussion(input.as_bytes()));
        assert_eq!(decoded.fields().extras.leading(), Some("  lead: 1\n"));
        assert_eq!(
            decoded.fields().extras.trailing(),
            "x_future: \"kept\"\nx_list:\n  - \"a\"\n# note\nx_note: |\n  one\n\n  two\n"
        );
    }

    #[test]
    fn a_cap_sized_file_without_a_final_newline_re_encodes_one_byte_over() {
        let page = page_text();
        let through_keys = substring_before_last(&page, "---\n");
        let padding_prefix = "x_pad: \"";
        let close = "---";
        let padding_size =
            MAX_MARKER_BYTES - through_keys.len() - padding_prefix.len() - 2 - close.len();
        let raw = format!(
            "{through_keys}{padding_prefix}{}\"\n{close}",
            "a".repeat(padding_size)
        )
        .into_bytes();
        assert_eq!(raw.len(), MAX_MARKER_BYTES);
        let decoded = ok(DiscussionCodec::decode_discussion(&raw));
        assert_eq!(encode_discussion(&decoded).len(), MAX_MARKER_BYTES + 1);
    }

    #[test]
    fn crlf_frontmatter_decodes_and_rewrites_as_lf() {
        let input = page_text().replace('\n', "\r\n");
        let decoded = ok(DiscussionCodec::decode_discussion(input.as_bytes()));
        assert_eq!(text(&encode_discussion(&decoded)), page_text());
    }

    #[test]
    fn a_closer_at_eof_without_a_newline_decodes() {
        let page = page_text();
        let input = page.strip_suffix('\n').unwrap_or(&page);
        assert_eq!(
            ok(DiscussionCodec::decode_discussion(input.as_bytes())),
            page_record()
        );
    }

    #[test]
    fn a_lone_cr_is_bad_value() {
        expect_bad(
            page_text()
                .replace("status: \"open\"\n", "status: \"open\"\r")
                .as_bytes(),
        );
    }

    #[test]
    fn status_closed_is_bad_value() {
        expect_bad(
            page_text()
                .replace("status: \"open\"", "status: \"closed\"")
                .as_bytes(),
        );
    }

    #[test]
    fn anchor_kind_x_is_bad_value() {
        expect_bad(
            page_text()
                .replace("anchor_kind: \"page\"", "anchor_kind: \"x\"")
                .as_bytes(),
        );
    }

    #[test]
    fn unsupported_discussion_format_is_bad_value() {
        expect_bad(
            page_text()
                .replace("plainbase-discussion/1", "plainbase-discussion/2")
                .as_bytes(),
        );
    }

    #[test]
    fn swapped_format_is_bad_value() {
        expect_bad(
            page_text()
                .replace("plainbase-discussion/1", "plainbase-comment/1")
                .as_bytes(),
        );
    }

    #[test]
    fn uppercase_discussion_id_is_bad_value() {
        let id = "019aaaaa-0000-7000-8000-000000000001";
        expect_bad(
            page_text()
                .replace(D, id)
                .replace(id, &id.to_ascii_uppercase())
                .as_bytes(),
        );
    }

    #[test]
    fn uppercase_page_id_is_bad_value() {
        expect_bad(page_text().replace(P, &P.to_ascii_uppercase()).as_bytes());
    }

    #[test]
    fn decomposed_page_path_is_bad_value() {
        expect_bad(
            page_text()
                .replace("guides/setup.md", "guide\u{0301}s/setup.md")
                .as_bytes(),
        );
    }

    #[test]
    fn created_without_milliseconds_is_bad_value() {
        expect_bad(page_text().replace(T0, "2026-09-23T10:00:00Z").as_bytes());
    }

    #[test]
    fn created_with_numeric_offset_is_bad_value() {
        expect_bad(
            page_text()
                .replace(T0, "2026-09-23T10:00:00.000+00:00")
                .as_bytes(),
        );
    }

    #[test]
    fn created_with_hour_twenty_four_is_bad_value() {
        expect_bad(
            page_text()
                .replace(T0, "2026-09-23T24:00:00.000Z")
                .as_bytes(),
        );
    }

    #[test]
    fn created_with_leap_second_is_bad_value() {
        expect_bad(
            page_text()
                .replace(T0, "2026-09-23T10:00:60.000Z")
                .as_bytes(),
        );
    }

    #[test]
    fn uppercase_hash_is_bad_value() {
        expect_bad(
            page_text()
                .replace(&hash(), &format!("sha256:{}A", "a".repeat(63)))
                .as_bytes(),
        );
    }

    #[test]
    fn heading_level_seven_is_bad_value() {
        expect_bad(quote_text().replace("1 Setup", "7 Setup").as_bytes());
    }

    #[test]
    fn heading_without_a_separating_space_is_bad_value() {
        expect_bad(quote_text().replace("1 Setup", "1Setup").as_bytes());
    }

    #[test]
    fn partial_status_group_is_bad_value() {
        expect_bad(
            page_text()
                .replace(
                    "anchor_kind:",
                    "status_changed_by_id: \"u-2\"\nanchor_kind:",
                )
                .as_bytes(),
        );
    }

    #[test]
    fn complete_status_and_retraction_groups_report_a_blank_actor_id() {
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(
                quote_text()
                    .replace(
                        "status_changed_by_id: \"u-1\"",
                        "status_changed_by_id: \"\""
                    )
                    .as_bytes()
            ))
            .detail,
            "status actor id is blank"
        );
        assert_eq!(
            unreadable(DiscussionCodec::decode_comment(
                retracted_comment_text()
                    .replace("retracted_by_id: \"local\"", "retracted_by_id: \"\"")
                    .as_bytes()
            ))
            .detail,
            "retraction actor id is blank"
        );
    }

    #[test]
    fn reattachment_group_missing_its_time_is_bad_value() {
        let record = with(&quote_record(), |it| {
            it.reattachment = Some(Reattachment {
                by: actor("u-2", "Bo", "builtin"),
                at: t1(),
                anchor: quote_anchor_of_quote_record(),
            });
        });
        let encoded = text(&encode_discussion(&record));
        expect_bad(
            encoded
                .replace(&format!("reattached_at: \"{T1}\"\n"), "")
                .as_bytes(),
        );
    }

    #[test]
    fn page_kind_with_quote_data_is_bad_value() {
        expect_bad(
            page_text()
                .replace(
                    "anchor_content_hash:",
                    "anchor_quote: \"x\"\nanchor_content_hash:",
                )
                .as_bytes(),
        );
    }

    #[test]
    fn quote_kind_missing_anchor_line_is_bad_value() {
        expect_bad(quote_text().replace("anchor_line: 3\n", "").as_bytes());
    }

    #[test]
    fn surrogate_escape_is_bad_value() {
        expect_bad(
            page_text()
                .replace("started_by_label: \"Ada\"", "started_by_label: \"\\uD800\"")
                .as_bytes(),
        );
    }

    #[test]
    fn raw_unicode_line_separator_is_bad_value() {
        expect_bad(
            quote_text()
                .replace("Run make.", "Run\u{2028}make.")
                .replace("anchor_byte_end: 18", "anchor_byte_end: 20")
                .as_bytes(),
        );
    }

    #[test]
    fn raw_tab_is_bad_value() {
        expect_bad(
            page_text()
                .replace("started_by_label: \"Ada\"", "started_by_label: \"A\tda\"")
                .as_bytes(),
        );
    }

    #[test]
    fn integer_with_a_leading_zero_is_bad_value() {
        expect_bad(
            quote_text()
                .replace("anchor_line: 3", "anchor_line: 007")
                .as_bytes(),
        );
    }

    #[test]
    fn integer_over_ten_digits_is_bad_value() {
        expect_bad(
            quote_text()
                .replace("anchor_line: 3", "anchor_line: 12345678901")
                .as_bytes(),
        );
    }

    #[test]
    fn two_spaces_after_a_known_key_are_bad_value() {
        expect_bad(
            page_text()
                .replace("status: \"open\"", "status:  \"open\"")
                .as_bytes(),
        );
    }

    #[test]
    fn empty_scalar_is_bad_value() {
        expect_bad(
            page_text()
                .replace("status: \"open\"", "status: ")
                .as_bytes(),
        );
    }

    #[test]
    fn missing_scalar_separator_is_bad_value() {
        expect_bad(
            page_text()
                .replace(&format!("id: \"{D}\""), &format!("id:\"{D}\""))
                .as_bytes(),
        );
    }

    #[test]
    fn trailing_text_after_a_scalar_is_bad_value() {
        expect_bad(
            page_text()
                .replace("started_by_label: \"Ada\"", "started_by_label: \"a\"b\"")
                .as_bytes(),
        );
    }

    #[test]
    fn oversized_quote_is_bad_value() {
        let input = quote_text()
            .replace(
                "anchor_quote: \"Run make.\\\\n\"",
                &format!("anchor_quote: \"{}\"", "a".repeat(16_385)),
            )
            .replace("anchor_byte_end: 18", "anchor_byte_end: 16393");
        expect_bad(input.as_bytes());
    }

    #[test]
    fn blank_author_identity_is_bad_value() {
        expect_bad(
            page_text()
                .replace("started_by_id: \"u-1\"", "started_by_id: \" \"")
                .as_bytes(),
        );
    }

    #[test]
    fn comment_over_its_cap_is_bad_value() {
        let input = format!("{}{}", comment_text(), "x".repeat(MAX_COMMENT_BYTES));
        assert_eq!(
            unreadable(DiscussionCodec::decode_comment(input.as_bytes())).reason,
            UnreadableReason::BadValue
        );
    }

    #[test]
    fn marker_over_its_cap_is_bad_value() {
        expect_bad(
            format!(
                "{}x_pad: \"{}\"\n",
                page_text(),
                "x".repeat(MAX_MARKER_BYTES)
            )
            .as_bytes(),
        );
    }

    #[test]
    fn wrong_kinds_are_distinguished_from_bad_values() {
        for input in [
            page_text().replace("status: \"open\"", "status: 1"),
            page_text().replace("status: \"open\"", "status: 007"),
            quote_text().replace("anchor_line: 3", "anchor_line: \"3\""),
            quote_text().replace(
                "anchor_heading_path:\n",
                "anchor_heading_path: \"1 Setup\"\n",
            ),
        ] {
            let unreadable = unreadable(DiscussionCodec::decode_discussion(input.as_bytes()));
            assert_eq!(unreadable.reason, UnreadableReason::WrongKind);
        }
    }

    #[test]
    fn the_first_defective_known_line_decides() {
        let input = page_text().replace("status: \"open\"\n", &format!("status: 1\nid: \"{D}\"\n"));
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(input.as_bytes())).reason,
            UnreadableReason::WrongKind
        );
    }

    #[test]
    fn missing_and_duplicate_known_keys_are_distinguished() {
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(
                page_text()
                    .replace("page_path: \"guides/setup.md\"\n", "")
                    .as_bytes()
            ))
            .reason,
            UnreadableReason::MissingKey
        );
        let duplicate =
            page_text().replace("status: \"open\"\n", "status: \"open\"\nstatus: \"open\"\n");
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(duplicate.as_bytes())).reason,
            UnreadableReason::DuplicateKey
        );
    }

    #[test]
    fn unknown_keys_are_ignored_and_kept() {
        let input = page_text().replace(
            "anchor_content_hash:",
            "x_future: \"kept\"\nanchor_content_hash:",
        );
        let decoded = ok(DiscussionCodec::decode_discussion(input.as_bytes()));
        assert_eq!(decoded.fields().extras.trailing(), "x_future: \"kept\"\n");
        assert!(text(&encode_discussion(&decoded)).contains("x_future: \"kept\"\n"));
    }

    #[test]
    fn round_trip_preserves_blank_lines_in_extras_and_keys_from_other_record_types() {
        let marker_input = page_text().replace(
            "anchor_content_hash:",
            "x_note: |+\n  one\n\nx_tail: 'quoted'\nanchor_content_hash:",
        );
        let marker = ok(DiscussionCodec::decode_discussion(marker_input.as_bytes()));
        let rewritten_marker = encode_discussion(&marker);
        assert_eq!(
            ok(DiscussionCodec::decode_discussion(&rewritten_marker)),
            marker
        );

        let comment_input = comment_text().replace("created:", "status: \"resolved\"\ncreated:");
        let comment = ok(DiscussionCodec::decode_comment(comment_input.as_bytes()));
        let rewritten_comment = encode_comment(&comment);
        assert_eq!(
            ok(DiscussionCodec::decode_comment(&rewritten_comment)),
            comment
        );
        assert!(text(&rewritten_comment).contains("status: \"resolved\"\n"));
    }

    #[test]
    fn a_terminal_empty_line_in_an_unknown_block_survives_rewriting() {
        let input = page_text().replace(
            &format!("anchor_content_hash: \"{}\"\n---\n", hash()),
            &format!(
                "anchor_content_hash: \"{}\"\nx_terminal: kept\n\n---\n",
                hash()
            ),
        );
        let decoded = ok(DiscussionCodec::decode_discussion(input.as_bytes()));
        assert_eq!(decoded.fields().extras.trailing(), "x_terminal: kept\n\n");
        let rewritten = encode_discussion(&decoded);
        assert!(text(&rewritten).contains("x_terminal: kept\n\n---\n"));
        assert_eq!(ok(DiscussionCodec::decode_discussion(&rewritten)), decoded);
    }

    #[test]
    fn peek_finds_the_page_id_after_a_malformed_line() {
        let malformed = page_text().replace("format:", "garbage \u{FFFD}\nformat:");
        assert_eq!(
            DiscussionCodec::peek_page_id(malformed.as_bytes()).map(PageId::value),
            Some(P.to_owned())
        );
    }

    #[test]
    fn a_16384_byte_quote_round_trips_and_16385_is_bad_value() {
        let exact = with(&quote_record(), |it| {
            it.anchor = Anchor::Quote(Quote {
                content_hash: hash(),
                commit: None,
                capture: capture(
                    &"a".repeat(16_384),
                    16_384,
                    0,
                    "",
                    AnchorSelection::Narrowed,
                    Vec::new(),
                ),
            });
        });
        let encoded = text(&encode_discussion(&exact));
        assert_eq!(
            ok(DiscussionCodec::decode_discussion(encoded.as_bytes())),
            exact
        );
        expect_bad(
            encoded
                .replace(
                    &format!("anchor_quote: \"{}\"", "a".repeat(16_384)),
                    &format!("anchor_quote: \"{}\"", "a".repeat(16_385)),
                )
                .replace("anchor_byte_end: 16384", "anchor_byte_end: 16385")
                .as_bytes(),
        );
    }

    #[test]
    fn lowercase_unicode_escapes_decode() {
        let input = page_text().replace(
            "started_by_label: \"Ada\"",
            "started_by_label: \"A\\ufeffB\"",
        );
        assert_eq!(
            ok(DiscussionCodec::decode_discussion(input.as_bytes()))
                .fields()
                .started_by
                .actor
                .label,
            "A\u{FEFF}B"
        );
    }

    #[test]
    fn unicode_escapes_accept_noncanonical_nonsurrogate_scalars_and_require_four_hex_digits() {
        let canonical_input = page_text().replace(
            "started_by_label: \"Ada\"",
            "started_by_label: \"\\u0041da\"",
        );
        assert_eq!(
            ok(DiscussionCodec::decode_discussion(
                canonical_input.as_bytes()
            ))
            .fields()
            .started_by
            .actor
            .label,
            "Ada"
        );
        for escape in ["\\u+001", "\\u001", "\\u00G1"] {
            let malformed = page_text().replace(
                "started_by_label: \"Ada\"",
                &format!("started_by_label: \"{escape}\""),
            );
            expect_bad(malformed.as_bytes());
        }
    }

    #[test]
    fn invalid_utf_8_inside_frontmatter_and_a_comment_body_has_a_specific_detail() {
        let page = page_text();
        let marker = page.as_bytes();
        // Kotlin indexes the String and slices the bytes at that index; the goldens are ASCII, so they agree.
        let label_start = page.find("Ada").unwrap();
        let malformed_marker = [
            &marker[..label_start],
            &[0xC3, 0x28],
            &marker[label_start + 3..],
        ]
        .concat();
        let marker_failure = unreadable(DiscussionCodec::decode_discussion(&malformed_marker));
        assert_eq!(marker_failure.reason, UnreadableReason::BadValue);
        assert_eq!(marker_failure.detail, "frontmatter is not strict UTF-8");

        let comment_golden = comment_text();
        let comment = comment_golden.as_bytes();
        let body_start = comment_golden.find("Looks good.").unwrap();
        let malformed_comment = [
            &comment[..body_start],
            &[0xC3, 0x28],
            &comment[body_start + "Looks good.".len()..],
        ]
        .concat();
        let comment_failure = unreadable(DiscussionCodec::decode_comment(&malformed_comment));
        assert_eq!(comment_failure.reason, UnreadableReason::BadValue);
        assert_eq!(comment_failure.detail, "comment body is not strict UTF-8");
    }

    #[test]
    fn invalid_body_utf_8_precedes_a_known_line_kind_error() {
        let comment = comment_text();
        let body_start = comment.find("Looks good.").unwrap();
        let before_body = &comment[..body_start];
        let malformed = [
            before_body
                .replace("author_kind: \"human\"", "author_kind: 1")
                .as_bytes(),
            &[0xC3, 0x28],
        ]
        .concat();
        let failure = unreadable(DiscussionCodec::decode_comment(&malformed));
        assert_eq!(failure.reason, UnreadableReason::BadValue);
        assert_eq!(failure.detail, "comment body is not strict UTF-8");
    }

    #[test]
    fn invalid_body_utf_8_precedes_a_duplicate_known_key() {
        let comment = comment_text();
        let body_start = comment.find("Looks good.").unwrap();
        let before_body = &comment[..body_start];
        let malformed = [
            before_body
                .replace(
                    "author_id: \"u-1\"\n",
                    "author_id: \"u-1\"\nauthor_id: \"u-1\"\n",
                )
                .as_bytes(),
            &[0xC3, 0x28],
        ]
        .concat();
        let failure = unreadable(DiscussionCodec::decode_comment(&malformed));
        assert_eq!(failure.reason, UnreadableReason::BadValue);
        assert_eq!(failure.detail, "comment body is not strict UTF-8");
    }

    #[test]
    fn every_string_golden_encodes_to_its_pinned_scalar_and_round_trips() {
        let long_quote = "q".repeat(16_384);
        let goldens = [
            ("\u{0000}".to_owned(), "\"\\u0000\"".to_owned()),
            ("\u{0085}".to_owned(), "\"\\u0085\"".to_owned()),
            ("\u{FEFF}".to_owned(), "\"\\uFEFF\"".to_owned()),
            ("\u{007F}".to_owned(), "\"\\u007F\"".to_owned()),
            ("\r".to_owned(), "\"\\r\"".to_owned()),
            ("\r\n".to_owned(), "\"\\r\\n\"".to_owned()),
            ("\t".to_owned(), "\"\\t\"".to_owned()),
            ("\"".to_owned(), "\"\\\"\"".to_owned()),
            ("\\".to_owned(), "\"\\\\\"".to_owned()),
            ("😀".to_owned(), "\"😀\"".to_owned()),
            ("e\u{0301}".to_owned(), "\"e\u{0301}\"".to_owned()),
            (long_quote.clone(), format!("\"{long_quote}\"")),
        ];
        for (label, scalar) in goldens {
            let record = CommentRecord {
                author: Author {
                    actor: actor("u-1", &label, "builtin"),
                    kind: AuthorKind::Human,
                },
                ..comment_record()
            };
            let bytes = encode_comment(&record);
            let encoded = text(&bytes);
            // Kotlin `lineSequence().single { ... }`: exactly one line, split as Kotlin splits lines.
            let lines: Vec<&str> = kt::lines(&encoded)
                .filter(|it| it.starts_with("author_label: "))
                .collect();
            assert_eq!(lines, [format!("author_label: {scalar}")]);
            assert_eq!(ok(DiscussionCodec::decode_comment(&bytes)), record);
        }
    }

    // DiscussionCodecOracleTest. Its referee is SnakeYAML 2.7, which has no Rust counterpart here. The constants below
    // are SnakeYAML's own reading of each golden's frontmatter, printed by running it on the JVM over the bytes these
    // tests build (from the first byte after the leading extras, which is 0 for every golden). `assert_discussion_oracle` compares the decoded record
    // with them field by field, as the Kotlin test does.

    const ORACLE_PAGE: &str = r#"format = S"plainbase-discussion/1"
id = S"01900000-0000-7000-8000-000000000001"
page_id = S"0190aaaa-0000-4000-8000-000000000003"
page_path = S"guides/setup.md"
status = S"open"
created = S"2026-09-23T10:00:00.000Z"
started_by_issuer = S"builtin"
started_by_id = S"u-1"
started_by_label = S"Ada"
started_by_kind = S"human"
anchor_kind = S"page"
anchor_content_hash = S"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa""#;

    const ORACLE_QUOTE: &str = r#"format = S"plainbase-discussion/1"
id = S"01900000-0000-7000-8000-000000000001"
page_id = S"0190aaaa-0000-4000-8000-000000000003"
page_path = S"guides/setup.md"
status = S"resolved"
created = S"2026-09-23T10:00:00.000Z"
started_by_issuer = S"builtin"
started_by_id = S"u-1"
started_by_label = S"ci-bot"
started_by_kind = S"human"
anchor_kind = S"quote"
anchor_quote = S"Run make.\u{A}"
anchor_prefix = S""
anchor_suffix = S""
anchor_byte_start = Integer 8
anchor_byte_end = Integer 18
anchor_body_start = Integer 0
anchor_line = Integer 3
anchor_selection = S"snapped"
anchor_heading_path = L[S"1 Setup", ]
anchor_content_hash = S"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa""#;

    const ORACLE_REATTACHED: &str = r#"format = S"plainbase-discussion/1"
id = S"01900000-0000-7000-8000-000000000001"
page_id = S"0190aaaa-0000-4000-8000-000000000003"
page_path = S"guides/setup.md"
status = S"resolved"
created = S"2026-09-23T10:00:00.000Z"
started_by_issuer = S"builtin"
started_by_id = S"u-1"
started_by_label = S"ci-bot"
started_by_kind = S"human"
anchor_kind = S"quote"
anchor_content_hash = S"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
anchor_quote = S"Run make.\u{A}"
anchor_prefix = S""
anchor_suffix = S""
anchor_byte_start = Integer 8
anchor_byte_end = Integer 18
anchor_body_start = Integer 0
anchor_line = Integer 3
anchor_selection = S"snapped"
anchor_heading_path = L[S"1 Setup", ]
reattached_by_issuer = S"builtin"
reattached_by_id = S"u-2"
reattached_by_label = S"Bo"
reattached_at = S"2026-09-23T11:30:00.250Z"
reattach_content_hash = S"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
reattach_commit = S"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
reattach_quote = S"Shifted.\u{A}"
reattach_prefix = S"left"
reattach_suffix = S"right"
reattach_byte_start = Integer 20
reattach_byte_end = Integer 29
reattach_body_start = Integer 5
reattach_line = Integer 12
reattach_selection = S"narrowed"
reattach_heading_path = L[S"3 Replacement", ]"#;

    const ORACLE_COMMENT: &str = r#"format = S"plainbase-comment/1"
id = S"01900000-0000-7000-8000-000000000002"
discussion_id = S"01900000-0000-7000-8000-000000000001"
author_issuer = S"builtin"
author_id = S"u-1"
author_label = S"Ada"
author_kind = S"human"
created = S"2026-09-23T10:00:00.000Z""#;

    const ORACLE_RETRACTED: &str = r#"format = S"plainbase-comment/1"
id = S"01900000-0000-7000-8000-000000000002"
discussion_id = S"01900000-0000-7000-8000-000000000001"
author_issuer = S"anonymous"
author_id = S"local"
author_label = S"anonymous"
author_kind = S"anonymous"
edited_at = S"2026-09-23T11:30:00.250Z"
retracted_by_issuer = S"anonymous"
retracted_by_id = S"local"
retracted_by_label = S"anonymous"
retracted_at = S"2026-09-23T11:30:00.250Z"
created = S"2026-09-23T10:00:00.000Z""#;

    const ORACLE_EXTRAS: &str = r#"format = S"plainbase-discussion/1"
id = S"01900000-0000-7000-8000-000000000001"
page_id = S"0190aaaa-0000-4000-8000-000000000003"
page_path = S"guides/setup.md"
status = S"open"
created = S"2026-09-23T10:00:00.000Z"
started_by_issuer = S"builtin"
started_by_id = S"u-1"
started_by_label = S"Ada"
started_by_kind = S"human"
anchor_kind = S"page"
x_future = S"kept"
x_list = L[S"a", ]
x_note = S"one\u{A}\u{A}two\u{A}"
anchor_content_hash = S"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa""#;

    /// A value as SnakeYAML returned it: a string, an `Integer` or a list of strings.
    #[derive(Debug, Clone, PartialEq)]
    enum Yaml {
        Str(String),
        Int(i64),
        List(Vec<String>),
    }

    /// Reads the printed SnakeYAML mapping. `\u{X}` stands for a code point the printer escaped.
    fn snakeyaml_mapping(printed: &str) -> HashMap<&str, Yaml> {
        let unescape = |quoted: &str| {
            let inner = quoted
                .strip_prefix("S\"")
                .and_then(|it| it.strip_suffix('"'))
                .unwrap();
            let mut out = String::new();
            let mut rest = inner;
            while let Some(at) = rest.find("\\u{") {
                out.push_str(&rest[..at]);
                let close = rest[at..].find('}').unwrap() + at;
                let code_point = u32::from_str_radix(&rest[at + 3..close], 16).unwrap();
                out.push(char::from_u32(code_point).unwrap());
                rest = &rest[close + 1..];
            }
            out.push_str(rest);
            out
        };
        printed
            .split('\n')
            .map(|line| {
                let (key, value) = line.split_once(" = ").unwrap();
                let parsed = if let Some(number) = value.strip_prefix("Integer ") {
                    Yaml::Int(number.parse().unwrap())
                } else if let Some(items) = value
                    .strip_prefix("L[")
                    .and_then(|it| it.strip_suffix(", ]"))
                {
                    Yaml::List(items.split(", ").map(unescape).collect())
                } else {
                    Yaml::Str(unescape(value))
                };
                (key, parsed)
            })
            .collect()
    }

    /// Kotlin `formatOracleTime`, built from the instant's parts rather than the codec's formatter.
    fn format_oracle_time(value: OffsetDateTime) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            value.year(),
            u8::from(value.month()),
            value.day(),
            value.hour(),
            value.minute(),
            value.second(),
            value.millisecond()
        )
    }

    fn quote_fields(expected: &mut Vec<(String, Yaml)>, prefix: &str, quote: &Quote) {
        let capture = quote.capture.fields();
        let string = |value: &str| Yaml::Str(value.to_owned());
        expected.extend([
            (format!("{prefix}_quote"), string(&capture.quote)),
            (format!("{prefix}_prefix"), string(&capture.prefix)),
            (format!("{prefix}_suffix"), string(&capture.suffix)),
            (
                format!("{prefix}_byte_start"),
                Yaml::Int(capture.byte_start),
            ),
            (format!("{prefix}_byte_end"), Yaml::Int(capture.byte_end)),
            (
                format!("{prefix}_body_start"),
                Yaml::Int(capture.body_start),
            ),
            (format!("{prefix}_line"), Yaml::Int(capture.line)),
            (
                format!("{prefix}_selection"),
                string(capture.selection.wire()),
            ),
            (
                format!("{prefix}_heading_path"),
                Yaml::List(
                    capture
                        .heading_path
                        .entries
                        .iter()
                        .map(|it| format!("{} {}", it.level(), it.text()))
                        .collect(),
                ),
            ),
        ]);
    }

    fn oracle_discussion(bytes: &[u8]) -> DiscussionRecord {
        match DiscussionCodec::decode_discussion(bytes) {
            Decoded::Ok(record) => record,
            Decoded::Unreadable(unreadable) => panic!(
                "golden discussion was refused: {}",
                unreadable.reason.wire()
            ),
        }
    }

    fn oracle_comment(bytes: &[u8]) -> CommentRecord {
        match DiscussionCodec::decode_comment(bytes) {
            Decoded::Ok(record) => record,
            Decoded::Unreadable(unreadable) => {
                panic!("golden comment was refused: {}", unreadable.reason.wire())
            }
        }
    }

    fn assert_discussion_oracle(bytes: &[u8], snakeyaml: &str) {
        let record = oracle_discussion(bytes);
        assert_eq!(record.fields().extras.leading_length(), 0);
        let actual = snakeyaml_mapping(snakeyaml);
        for (key, value) in discussion_oracle_expected(record.fields()) {
            assert_eq!(actual.get(key.as_str()), Some(&value), "{key}");
        }
    }

    /// The Kotlin test's `expected` map for a discussion: each known key the record carries, in its insertion order.
    fn discussion_oracle_expected(fields: &DiscussionRecordFields) -> Vec<(String, Yaml)> {
        let string = |value: &str| Yaml::Str(value.to_owned());
        let mut expected = vec![
            ("format".to_owned(), string("plainbase-discussion/1")),
            ("id".to_owned(), string(&fields.id.value())),
            ("page_id".to_owned(), string(&fields.page.page_id.value())),
            ("page_path".to_owned(), string(&fields.page.path.value())),
            ("status".to_owned(), string(fields.status.wire())),
            (
                "created".to_owned(),
                string(&format_oracle_time(fields.created)),
            ),
            (
                "started_by_issuer".to_owned(),
                string(fields.started_by.actor.subject.issuer()),
            ),
            (
                "started_by_id".to_owned(),
                string(fields.started_by.actor.subject.id()),
            ),
            (
                "started_by_label".to_owned(),
                string(&fields.started_by.actor.label),
            ),
            (
                "started_by_kind".to_owned(),
                string(fields.started_by.kind.wire()),
            ),
            (
                "anchor_kind".to_owned(),
                string(match fields.anchor {
                    Anchor::Page { .. } => "page",
                    Anchor::Quote(_) => "quote",
                }),
            ),
            (
                "anchor_content_hash".to_owned(),
                string(fields.anchor.content_hash()),
            ),
        ];
        if let Some(change) = &fields.status_change {
            expected.extend([
                (
                    "status_changed_by_issuer".to_owned(),
                    string(change.by.subject.issuer()),
                ),
                (
                    "status_changed_by_id".to_owned(),
                    string(change.by.subject.id()),
                ),
                (
                    "status_changed_by_label".to_owned(),
                    string(&change.by.label),
                ),
                (
                    "status_changed_at".to_owned(),
                    string(&format_oracle_time(change.at)),
                ),
            ]);
        }
        if let Some(commit) = fields.anchor.commit() {
            expected.push(("anchor_commit".to_owned(), string(commit)));
        }
        if let Anchor::Quote(quote) = &fields.anchor {
            quote_fields(&mut expected, "anchor", quote);
        }
        if let Some(reattachment) = &fields.reattachment {
            expected.extend([
                (
                    "reattached_by_issuer".to_owned(),
                    string(reattachment.by.subject.issuer()),
                ),
                (
                    "reattached_by_id".to_owned(),
                    string(reattachment.by.subject.id()),
                ),
                (
                    "reattached_by_label".to_owned(),
                    string(&reattachment.by.label),
                ),
                (
                    "reattached_at".to_owned(),
                    string(&format_oracle_time(reattachment.at)),
                ),
                (
                    "reattach_content_hash".to_owned(),
                    string(&reattachment.anchor.content_hash),
                ),
            ]);
            if let Some(commit) = &reattachment.anchor.commit {
                expected.push(("reattach_commit".to_owned(), string(commit)));
            }
            quote_fields(&mut expected, "reattach", &reattachment.anchor);
        }
        expected
    }

    fn assert_comment_oracle(bytes: &[u8], snakeyaml: &str) {
        let record = oracle_comment(bytes);
        assert_eq!(record.extras.leading_length(), 0);
        let actual = snakeyaml_mapping(snakeyaml);
        for (key, value) in comment_oracle_expected(&record) {
            assert_eq!(actual.get(key.as_str()), Some(&value), "{key}");
        }
    }

    /// The Kotlin test's `expected` map for a comment: each known key the record carries, in its insertion order.
    fn comment_oracle_expected(record: &CommentRecord) -> Vec<(String, Yaml)> {
        let string = |value: &str| Yaml::Str(value.to_owned());
        let mut expected = vec![
            ("format".to_owned(), string("plainbase-comment/1")),
            ("id".to_owned(), string(&record.id.value())),
            (
                "discussion_id".to_owned(),
                string(&record.discussion_id.value()),
            ),
            (
                "author_issuer".to_owned(),
                string(record.author.actor.subject.issuer()),
            ),
            (
                "author_id".to_owned(),
                string(record.author.actor.subject.id()),
            ),
            (
                "author_label".to_owned(),
                string(&record.author.actor.label),
            ),
            ("author_kind".to_owned(), string(record.author.kind.wire())),
            (
                "created".to_owned(),
                string(&format_oracle_time(record.created)),
            ),
        ];
        if let Some(edited_at) = record.edited_at {
            expected.push((
                "edited_at".to_owned(),
                string(&format_oracle_time(edited_at)),
            ));
        }
        if let Some(retraction) = &record.retraction {
            expected.extend([
                (
                    "retracted_by_issuer".to_owned(),
                    string(retraction.by.subject.issuer()),
                ),
                (
                    "retracted_by_id".to_owned(),
                    string(retraction.by.subject.id()),
                ),
                (
                    "retracted_by_label".to_owned(),
                    string(&retraction.by.label),
                ),
                (
                    "retracted_at".to_owned(),
                    string(&format_oracle_time(retraction.at)),
                ),
            ]);
        }
        expected
    }

    /// One seed's share of the SnakeYAML digest: the seed index, `C` or `D` for its kind, then its known keys sorted,
    /// each with a tagged value (`S` text, `I` integer, `L` list of texts). Every text is its UTF-8 bytes after a
    /// big-endian 4-byte length; integers are big-endian 8 bytes.
    fn oracle_frame(index: usize, is_comment: bool, mut expected: Vec<(String, Yaml)>) -> Vec<u8> {
        fn length(out: &mut Vec<u8>, len: usize) {
            out.extend(u32::try_from(len).unwrap().to_be_bytes());
        }
        fn text(out: &mut Vec<u8>, value: &str) {
            length(out, value.len());
            out.extend(value.as_bytes());
        }
        expected.sort_by(|left, right| left.0.cmp(&right.0));
        let mut out = Vec::new();
        length(&mut out, index);
        out.push(if is_comment { b'C' } else { b'D' });
        length(&mut out, expected.len());
        for (key, value) in &expected {
            text(&mut out, key);
            match value {
                Yaml::Str(value) => {
                    out.push(b'S');
                    text(&mut out, value);
                }
                Yaml::Int(value) => {
                    out.push(b'I');
                    out.extend(value.to_be_bytes());
                }
                Yaml::List(items) => {
                    out.push(b'L');
                    length(&mut out, items.len());
                    for item in items {
                        text(&mut out, item);
                    }
                }
            }
        }
        out
    }

    /// DiscussionCodecOracleTest's `pageBytes(label)`.
    fn oracle_page_bytes(label: &str) -> String {
        format!(
            "---\nformat: \"plainbase-discussion/1\"\nid: \"01900000-0000-7000-8000-000000000001\"\n\
             page_id: \"0190aaaa-0000-4000-8000-000000000003\"\npage_path: \"guides/setup.md\"\nstatus: \"open\"\n\
             created: \"2026-09-23T10:00:00.000Z\"\nstarted_by_issuer: \"builtin\"\nstarted_by_id: \"u-1\"\n\
             started_by_label: \"{label}\"\nstarted_by_kind: \"human\"\nanchor_kind: \"page\"\n\
             anchor_content_hash: \"sha256:{}\"\n---\n",
            "a".repeat(64)
        )
    }

    #[test]
    fn snakeyaml_agrees_on_every_golden_and_seeded_record() {
        let page = oracle_page_bytes("Ada");
        let quote = oracle_page_bytes("ci-bot")
            .replace("status: \"open\"", "status: \"resolved\"")
            .replace(
                "anchor_kind: \"page\"",
                "anchor_kind: \"quote\"\nanchor_quote: \"Run make.\\n\"\nanchor_prefix: \"\"\nanchor_suffix: \"\"\n\
                 anchor_byte_start: 8\nanchor_byte_end: 18\nanchor_body_start: 0\nanchor_line: 3\n\
                 anchor_selection: \"snapped\"\nanchor_heading_path:\n  - \"1 Setup\"\n",
            );
        let decoded_quote = oracle_discussion(quote.as_bytes());
        let reattached_anchor = Quote {
            content_hash: format!("sha256:{}", "b".repeat(64)),
            commit: Some("a".repeat(40)),
            capture: QuoteCapture::new(QuoteCaptureFields {
                quote: "Shifted.\n".to_owned(),
                prefix: "left".to_owned(),
                suffix: "right".to_owned(),
                byte_start: 20,
                byte_end: 29,
                body_start: 5,
                line: 12,
                selection: AnchorSelection::Narrowed,
                heading_path: HeadingPath {
                    entries: vec![entry(3, "Replacement")],
                },
            })
            .unwrap(),
        };
        let reattached = encode_discussion(&with(&decoded_quote, |it| {
            it.reattachment = Some(Reattachment {
                by: actor("u-2", "Bo", "builtin"),
                at: t1(),
                anchor: reattached_anchor,
            });
        }));
        let comment = "---\nformat: \"plainbase-comment/1\"\nid: \"01900000-0000-7000-8000-000000000002\"\n\
                       discussion_id: \"01900000-0000-7000-8000-000000000001\"\nauthor_issuer: \"builtin\"\n\
                       author_id: \"u-1\"\nauthor_label: \"Ada\"\nauthor_kind: \"human\"\n\
                       created: \"2026-09-23T10:00:00.000Z\"\n---\nbody\n";
        let retracted = comment
            .replace("author_issuer: \"builtin\"", "author_issuer: \"anonymous\"")
            .replace("author_id: \"u-1\"", "author_id: \"local\"")
            .replace("author_label: \"Ada\"", "author_label: \"anonymous\"")
            .replace(
                "author_kind: \"human\"",
                "author_kind: \"anonymous\"\nedited_at: \"2026-09-23T11:30:00.250Z\"\n\
                 retracted_by_issuer: \"anonymous\"\nretracted_by_id: \"local\"\nretracted_by_label: \"anonymous\"\n\
                 retracted_at: \"2026-09-23T11:30:00.250Z\"",
            )
            .replace("body", "retracted by anonymous");

        assert_discussion_oracle(page.as_bytes(), ORACLE_PAGE);
        assert_discussion_oracle(quote.as_bytes(), ORACLE_QUOTE);
        assert_discussion_oracle(&reattached, ORACLE_REATTACHED);
        assert_comment_oracle(comment.as_bytes(), ORACLE_COMMENT);
        assert_comment_oracle(retracted.as_bytes(), ORACLE_RETRACTED);
        // The seeded half: every seed decodes, and its known fields hash to the digest of SnakeYAML's own reading of
        // the same keys. That digest was computed on the JVM over the compiled Kotlin seed generator's bytes, with the
        // leading extras dropped as the Kotlin test drops them, after the compiled test's own per-seed comparison had
        // passed on all 1,000 seeds.
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        for (index, generated) in generate_seeds().iter().enumerate() {
            let expected = if generated.is_comment {
                comment_oracle_expected(&oracle_comment(&generated.bytes))
            } else {
                discussion_oracle_expected(oracle_discussion(&generated.bytes).fields())
            };
            digest.update(oracle_frame(index, generated.is_comment, expected));
        }
        let hex = base16ct::lower::encode_string(&digest.finalize());
        assert_eq!(
            hex,
            "5da0d466252f26bfda559d385b4c9cfa82dceb0b11ddacf5f7eee34f96391ed2"
        );
    }

    #[test]
    fn snakeyaml_agrees_on_the_extras_goldens() {
        let extra = "x_future: \"kept\"\nx_list:\n  - \"a\"\n# note\nx_note: |\n  one\n\n  two\n";
        let bytes = oracle_page_bytes("Ada").replace(
            "anchor_content_hash:",
            &format!("{extra}\nanchor_content_hash:"),
        );
        assert_discussion_oracle(bytes.as_bytes(), ORACLE_EXTRAS);
        let record = oracle_discussion(bytes.as_bytes());
        assert_eq!(record.fields().extras.trailing(), format!("{extra}\n"));
    }

    #[test]
    fn snakeyaml_agrees_on_raw_line_breaks_inside_known_values() {
        // The Kotlin test accepts either outcome: a refusal, or a label equal to SnakeYAML's (`Ada Grace` for NEL,
        // `Ada\u2028Grace` for LS). On the JVM the compiled codec refuses both, so the SnakeYAML branch never runs;
        // this pins the refusal the Kotlin codec gives.
        for line_break in ['\u{0085}', '\u{2028}'] {
            let bytes = oracle_page_bytes(&format!("Ada{line_break}Grace"));
            let refused = unreadable(DiscussionCodec::decode_discussion(bytes.as_bytes()));
            assert_eq!(
                (refused.reason, refused.detail.as_str()),
                (
                    UnreadableReason::BadValue,
                    "invalid quoted value for 'started_by_label'"
                )
            );
        }
    }

    // DiscussionCodecNativeTest.

    #[test]
    fn escaped_strings_round_trip_to_pinned_bytes() {
        let record = CommentRecord {
            id: CommentId::require("01900000-0000-7000-8000-000000000002").unwrap(),
            discussion_id: DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap(),
            author: Author {
                actor: actor("u-1", "Ada\u{2028}", "builtin"),
                kind: AuthorKind::Human,
            },
            created: utc((2026, Month::September, 25), 12, 34, 56, 789),
            edited_at: None,
            retraction: None,
            body: "body\n".to_owned(),
            extras: FrontmatterExtras::NONE,
        };
        let expected = "---\nformat: \"plainbase-comment/1\"\nid: \"01900000-0000-7000-8000-000000000002\"\n\
                        discussion_id: \"01900000-0000-7000-8000-000000000001\"\nauthor_issuer: \"builtin\"\n\
                        author_id: \"u-1\"\nauthor_label: \"Ada\\u2028\"\nauthor_kind: \"human\"\n\
                        created: \"2026-09-25T12:34:56.789Z\"\n---\nbody\n"
            .as_bytes();

        let encoded = encode_comment(&record);
        assert_eq!(expected, encoded.as_slice());
        let Decoded::Ok(decoded) = DiscussionCodec::decode_comment(expected) else {
            panic!("expected a decoded comment");
        };
        assert_eq!(record, decoded);
        assert_eq!(expected, encode_comment(&decoded).as_slice());
    }

    #[test]
    fn strict_decoding_refuses_invalid_utf8_and_surrogate_escapes() {
        let marker = encode_discussion(
            &DiscussionRecord::new(DiscussionRecordFields {
                id: DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap(),
                page: PageRef {
                    page_id: PageId::require("01900000-0000-7000-8000-000000000010").unwrap(),
                    path: TreePath::require("guides/setup.md").unwrap(),
                },
                status: DiscussionStatus::Open,
                created: utc((2026, Month::September, 25), 12, 34, 56, 789),
                started_by: Author {
                    actor: actor("u-1", "Ada", "builtin"),
                    kind: AuthorKind::Human,
                },
                status_change: None,
                anchor: Anchor::Page {
                    content_hash: format!("sha256:{}", "a".repeat(64)),
                    commit: None,
                },
                reattachment: None,
                extras: FrontmatterExtras::NONE,
            })
            .unwrap(),
        );
        let marker_text = text(&marker);
        let marker_bytes = marker_text.as_bytes();
        let label_start = marker_text.find("Ada").unwrap();
        let bad_frontmatter = [
            &marker_bytes[..label_start],
            &[0xC3, 0x28],
            &marker_bytes[label_start + 3..],
        ]
        .concat();
        let invalid = unreadable(DiscussionCodec::decode_discussion(&bad_frontmatter));
        assert_eq!(UnreadableReason::BadValue, invalid.reason);
        assert_eq!("frontmatter is not strict UTF-8", invalid.detail);

        let comment = CommentRecord {
            id: CommentId::require("01900000-0000-7000-8000-000000000002").unwrap(),
            discussion_id: DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap(),
            author: Author {
                actor: actor("u-1", "Ada", "builtin"),
                kind: AuthorKind::Human,
            },
            created: utc((2026, Month::September, 25), 12, 34, 56, 789),
            edited_at: None,
            retraction: None,
            body: "body\n".to_owned(),
            extras: FrontmatterExtras::NONE,
        };
        let valid_comment_text = text(&encode_comment(&comment));
        let valid_comment = valid_comment_text.as_bytes();
        let body_start = valid_comment_text.find("body\n").unwrap();
        let bad_body = [
            &valid_comment[..body_start],
            &[0xC3, 0x28],
            &valid_comment[body_start + 5..],
        ]
        .concat();
        let invalid_body = unreadable(DiscussionCodec::decode_comment(&bad_body));
        assert_eq!(UnreadableReason::BadValue, invalid_body.reason);
        assert_eq!("comment body is not strict UTF-8", invalid_body.detail);

        let surrogate =
            text(&marker).replace("started_by_label: \"Ada\"", "started_by_label: \"\\uD800\"");
        let escaped = unreadable(DiscussionCodec::decode_discussion(surrogate.as_bytes()));
        assert_eq!(UnreadableReason::BadValue, escaped.reason);
    }

    // DiscussionWriterTest: only the codec assertion of each test. The writer half needs DiscussionWriter and its
    // fixture, which are not ported; see the ledger.

    /// The writer fixture's `marker(anchor = anchor)`.
    fn writer_marker(anchor: Anchor) -> DiscussionRecord {
        DiscussionRecord::new(DiscussionRecordFields {
            id: DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap(),
            page: PageRef {
                page_id: PageId::require("01900000-0000-7000-8000-000000000010").unwrap(),
                path: TreePath::require("guides/setup.md").unwrap(),
            },
            status: DiscussionStatus::Open,
            created: Date::from_calendar_date(2026, Month::September, 25)
                .unwrap()
                .with_hms_micro(12, 34, 56, 789_123)
                .unwrap()
                .assume_utc(),
            started_by: Author {
                actor: actor("u-1", "Ada", "builtin"),
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor,
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap()
    }

    /// The writer fixture's `hasher(pageBytes)`: `CitationFactory.contentHash`, which is `PageBytes`' hash.
    fn writer_page_hash() -> String {
        PageBytes::of(b"# Setup\n\nRun make.\n".to_vec(), Vec::new())
            .hash()
            .to_owned()
    }

    #[test]
    fn writer_refuses_an_invalid_anchor_commit_before_storing_it() {
        let anchor = Anchor::Quote(Quote {
            content_hash: writer_page_hash(),
            commit: Some("not-a-valid-commit".to_owned()),
            capture: capture_at("x", 0, 1, 0, 1),
        });
        let marker = writer_marker(anchor);
        unreadable(DiscussionCodec::decode_discussion(&encode_discussion(
            &marker,
        )));
    }

    #[test]
    fn writer_refuses_an_11_digit_anchor_offset_before_storing_it() {
        let anchor = Anchor::Quote(Quote {
            content_hash: writer_page_hash(),
            commit: None,
            capture: capture_at("x", 10_000_000_000, 10_000_000_001, 0, 1),
        });
        let marker = writer_marker(anchor);
        unreadable(DiscussionCodec::decode_discussion(&encode_discussion(
            &marker,
        )));
    }

    /// `QuoteCapture(quote, "", "", start, end, bodyStart, line, NARROWED, HeadingPath(emptyList()))`.
    fn capture_at(quote: &str, start: i64, end: i64, body_start: i64, line: i64) -> QuoteCapture {
        QuoteCapture::new(QuoteCaptureFields {
            quote: quote.to_owned(),
            prefix: String::new(),
            suffix: String::new(),
            byte_start: start,
            byte_end: end,
            body_start,
            line,
            selection: AnchorSelection::Narrowed,
            heading_path: HeadingPath::EMPTY,
        })
        .unwrap()
    }

    // Not in the Kotlin suite. The SHA-256 of the 1,000 encodings of the compiled Kotlin
    // `DiscussionCodecSeedGenerator.generate()`, concatenated in order, so the seed-based ports run on Kotlin's inputs.
    #[test]
    fn generated_seeds_are_the_kotlin_seed_bytes() {
        use sha2::{Digest, Sha256};
        let seeds = generate_seeds();
        let mut digest = Sha256::new();
        for seed in &seeds {
            digest.update(&seed.bytes);
        }
        let hex = base16ct::lower::encode_string(&digest.finalize());
        assert_eq!(
            hex,
            "06c6b8bc81caee429e872ab9c5834fbd87b7ebb881525f8c1c8280a049ddad35"
        );
        assert_eq!(seeds.iter().filter(|it| it.is_comment).count(), 500);
    }

    // Not in the Kotlin suite. Each matcher against the outcome of its Java pattern on the same input, as printed by
    // `java.util.regex` on JDK 25.0.2.

    #[test]
    fn head_key_is_a_prefix_match_of_lowercase_ascii_and_underscores() {
        let cases = [
            ("format: x", Some("format")),
            ("Format: x", None),
            ("format :", None),
            ("\tformat: x", None),
            ("\u{FEFF}format: x", None),
            ("_: 1", Some("_")),
            ("a_b_c:", Some("a_b_c")),
            ("x_\u{E9}: 1", None),
            (":", None),
            ("key", None),
            ("id:", Some("id")),
            ("a1: x", None),
            ("ab:c", Some("ab")),
        ];
        for (line, key) in cases {
            assert_eq!(head_key(line), key, "{line:?}");
        }
    }

    #[test]
    fn heading_match_takes_any_text_after_the_level_and_one_space() {
        let cases = [
            ("1 Setup", Some((1, "Setup"))),
            ("1 ", Some((1, ""))),
            ("1 a\nb", Some((1, "a\nb"))),
            ("6 x", Some((6, "x"))),
            ("7 x", None),
            ("0 x", None),
            ("1Setup", None),
            ("1  x", Some((1, " x"))),
            ("1 a\n", Some((1, "a\n"))),
            ("\u{0661} x", None),
            ("", None),
        ];
        for (raw, expected) in cases {
            assert_eq!(match_heading(raw), expected, "{raw:?}");
        }
    }

    #[test]
    fn page_id_peek_match_is_whole_line_and_lowercase_only() {
        let id = "0190aaaa-0000-4000-8000-000000000003";
        let cases = [
            (format!("page_id: \"{id}\""), Some(id)),
            (
                "page_id: \"0190AAAA-0000-4000-8000-000000000003\"".to_owned(),
                None,
            ),
            (format!("page_id: \"{id}\" "), None),
            (format!("page_id:  \"{id}\""), None),
            (format!("page_id: \"{id}\"\n"), None),
            (format!("page_id: \"{id}\"\u{0085}"), None),
            (
                "page_id: \"0190aaaa00000-4000-8000-000000000003\"".to_owned(),
                None,
            ),
            (
                "page_id: \"\\u0030190aaaa-0000-4000-8000-000000000003\"".to_owned(),
                None,
            ),
            ("page_id: \"\"".to_owned(), None),
        ];
        for (line, expected) in cases {
            assert_eq!(match_page_id_peek(&line), expected, "{line:?}");
        }
    }

    #[test]
    fn time_integer_and_hash_patterns_match_the_whole_input() {
        for (value, expected) in [
            ("2026-09-23T10:00:00.000Z", true),
            ("2026-09-23T10:00:00.000Z\n", false),
            ("2026-09-23T10:00:00.000Z\u{2028}", false),
            ("\u{FF12}026-09-23T10:00:00.000Z", false),
            ("2026-09-23T10:00:00Z", false),
            ("2026-09-23t10:00:00.000z", false),
            ("2026-09-23T10:00:00.0000Z", false),
            ("\u{0662}026-09-23T10:00:00.000Z", false),
        ] {
            assert_eq!(matches_time_pattern(value), expected, "{value:?}");
        }
        for (value, expected) in [
            ("0", true),
            ("00", false),
            ("007", false),
            ("1", true),
            ("9999999999", true),
            ("10000000000", false),
            ("+1", false),
            ("-1", false),
            ("1\n", false),
            ("\u{0663}", false),
            ("", false),
        ] {
            assert_eq!(matches_integer(value), expected, "{value:?}");
        }
        let b40 = "b".repeat(40);
        let a64 = "a".repeat(64);
        for (value, expected) in [
            (b40.clone(), true),
            ("b".repeat(41), false),
            ("b".repeat(39), false),
            (a64.clone(), true),
            ("B".repeat(40), false),
            (format!("{b40}\n"), false),
            ("a".repeat(52), false),
        ] {
            assert_eq!(is_comment_hash(&value), expected, "{value:?}");
        }
        for (value, expected) in [
            (format!("sha256:{a64}"), true),
            (format!("sha256:{a64}\n"), false),
            (format!("SHA256:{a64}"), false),
            (format!("sha256:{}A", "a".repeat(63)), false),
            (format!("sha256:{}", "a".repeat(63)), false),
            (a64.clone(), false),
        ] {
            assert_eq!(is_sha256(&value), expected, "{value:?}");
        }
    }

    // Not in the Kotlin suite. Expected outcomes from the compiled Kotlin codec on the same inputs.

    #[test]
    fn an_escaped_trailing_newline_fails_every_whole_input_pattern() {
        // `\n` escapes decode to a real newline; Java's `$` would match before it, but `matches` must consume it.
        let created = page_text().replace(T0, "2026-09-23T10:00:00.000Z\\n");
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(created.as_bytes())).detail,
            "invalid created time"
        );
        let hashed = page_text().replace(&hash(), &format!("{}\\n", hash()));
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(hashed.as_bytes())).detail,
            "invalid content hash"
        );
        let committed = quote_text().replace(&commit(), &format!("{}\\n", commit()));
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(committed.as_bytes())).detail,
            "invalid anchor commit"
        );
        let heading = quote_text().replace("\"1 Setup\"", "\"1 a\\nb\"");
        let decoded = ok(DiscussionCodec::decode_discussion(heading.as_bytes()));
        let Anchor::Quote(quote) = &decoded.fields().anchor else {
            panic!("a quote anchor");
        };
        assert_eq!(
            quote.capture.fields().heading_path.entries[0],
            entry(1, "a\nb")
        );
    }

    #[test]
    fn quoted_values_never_split_a_character_and_refuse_what_kotlin_refuses() {
        let label = |escaped: &str| {
            let input = page_text().replace(
                "started_by_label: \"Ada\"",
                &format!("started_by_label: \"{escaped}\""),
            );
            match DiscussionCodec::decode_discussion(input.as_bytes()) {
                Decoded::Ok(record) => Some(record.fields().started_by.actor.label.clone()),
                Decoded::Unreadable(_) => None,
            }
        };
        assert_eq!(label("\\u00\u{E9}1"), None);
        assert_eq!(label("\\u\u{1F600}12"), None);
        assert_eq!(label("\\\u{E9}"), None);
        assert_eq!(label("\\u0041\u{E9}"), Some("A\u{E9}".to_owned()));
        assert_eq!(label("\\uDFFF"), None);
        assert_eq!(label("\\uE000"), Some("\u{E000}".to_owned()));
        assert_eq!(label("\\u0000"), Some("\u{0000}".to_owned()));
        assert_eq!(label("\u{FFFE}"), None);
        assert_eq!(
            label("\u{00A0}\u{FFFD}"),
            Some("\u{00A0}\u{FFFD}".to_owned())
        );
        assert_eq!(label("\\u"), None);
        assert_eq!(label("\\x"), None);
    }

    #[test]
    fn the_last_escaped_code_point_is_written_as_an_escape_and_refused_raw() {
        // U+FFFF ends the escape set. The compiled Kotlin codec writes it as `\uFFFF`, reads that escape back in
        // either hex case, and refuses it raw inside a quoted value.
        let record = CommentRecord {
            author: Author {
                actor: actor("u-1", "\u{FFFF}", "builtin"),
                kind: AuthorKind::Human,
            },
            ..comment_record()
        };
        let bytes = encode_comment(&record);
        assert_eq!(
            text(&bytes),
            comment_text().replace("\"Ada\"", "\"\\uFFFF\"")
        );
        assert_eq!(ok(DiscussionCodec::decode_comment(&bytes)), record);
        let lowercase = comment_text().replace("\"Ada\"", "\"\\uffff\"");
        assert_eq!(
            ok(DiscussionCodec::decode_comment(lowercase.as_bytes()))
                .author
                .actor
                .label,
            "\u{FFFF}"
        );
        for raw in ["\u{FFFF}", "a\u{FFFF}b"] {
            let input = comment_text().replace("\"Ada\"", &format!("\"{raw}\""));
            let refused = unreadable(DiscussionCodec::decode_comment(input.as_bytes()));
            assert_eq!(
                (refused.reason, refused.detail.as_str()),
                (
                    UnreadableReason::BadValue,
                    "invalid quoted value for 'author_label'"
                )
            );
        }
    }

    #[test]
    fn instants_follow_the_java_time_round_trip() {
        let created = |time: &str| {
            let input = page_text().replace(T0, time);
            match DiscussionCodec::decode_discussion(input.as_bytes()) {
                Decoded::Ok(record) => Some(record.fields().created),
                Decoded::Unreadable(_) => None,
            }
        };
        assert_eq!(
            created("0000-02-29T12:00:00.000Z"),
            Some(utc((0, Month::February, 29), 12, 0, 0, 0))
        );
        assert_eq!(
            created("2024-02-29T00:00:00.000Z"),
            Some(utc((2024, Month::February, 29), 0, 0, 0, 0))
        );
        assert_eq!(
            created("9999-12-31T23:59:59.999Z"),
            Some(utc((9999, Month::December, 31), 23, 59, 59, 999))
        );
        for refused in [
            "2025-02-29T00:00:00.000Z",
            "1900-02-29T00:00:00.000Z",
            "2026-09-23T23:59:60.000Z",
            "2026-12-31T24:00:00.000Z",
            "2026-13-01T00:00:00.000Z",
            "2026-09-23T10:60:00.000Z",
        ] {
            assert_eq!(created(refused), None, "{refused}");
        }
        // Expected text from `uuuu-MM-dd'T'HH:mm:ss.SSS'Z'` on JDK 25.0.2: a negative year is signed and padded, and
        // the instant is floored to the millisecond.
        assert_eq!(
            format_time(utc((-1, Month::January, 1), 0, 0, 0, 0)).unwrap(),
            "-0001-01-01T00:00:00.000Z"
        );
        assert_eq!(
            format_time(utc((0, Month::January, 1), 0, 0, 0, 0)).unwrap(),
            "0000-01-01T00:00:00.000Z"
        );
        assert_eq!(
            format_time(utc((-9999, Month::January, 1), 0, 0, 0, 0)).unwrap(),
            "-9999-01-01T00:00:00.000Z"
        );
        let before_epoch = OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap();
        assert_eq!(
            format_time(before_epoch).unwrap(),
            "1969-12-31T23:59:59.999Z"
        );
        let offset = utc((2026, Month::September, 23), 12, 0, 0, 0)
            .to_offset(time::UtcOffset::from_hms(5, 30, 0).unwrap());
        assert_eq!(format_time(offset).unwrap(), "2026-09-23T12:00:00.000Z");
    }

    #[test]
    fn encoders_return_typed_errors_for_timestamps_outside_the_utc_range() {
        let east = time::UtcOffset::from_hms(1, 0, 0).unwrap();
        let west = time::UtcOffset::from_hms(-1, 0, 0).unwrap();
        for at in [
            PrimitiveDateTime::MIN.assume_offset(east),
            PrimitiveDateTime::MAX.assume_offset(west),
        ] {
            for field in ["created", "status_changed_at", "reattached_at"] {
                let record = with(&quote_record(), |it| match field {
                    "created" => it.created = at,
                    "status_changed_at" => it.status_change.as_mut().unwrap().at = at,
                    _ => {
                        it.reattachment = Some(Reattachment {
                            by: actor("u-1", "Ada", "builtin"),
                            at,
                            anchor: quote_anchor_of_quote_record(),
                        })
                    }
                });
                assert_eq!(
                    DiscussionCodec::encode_discussion(&record),
                    Err(DiscussionCodecError::TimestampOutOfRange),
                    "{field}"
                );
            }
            for field in ["created", "edited_at", "retracted_at"] {
                let mut record = retracted_comment_record();
                match field {
                    "created" => record.created = at,
                    "edited_at" => record.edited_at = Some(at),
                    _ => record.retraction.as_mut().unwrap().at = at,
                }
                assert_eq!(
                    DiscussionCodec::encode_comment(&record),
                    Err(DiscussionCodecError::TimestampOutOfRange),
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn encoding_refuses_the_extras_kotlin_requires() {
        let leading = with(&page_record(), |it| {
            it.extras = FrontmatterExtras::from_parts(Some("lead: 1\n"), &[]);
        });
        assert_eq!(
            DiscussionCodec::encode_discussion(&leading),
            Err(DiscussionCodecError::LeadingLine)
        );
        let known = with(&page_record(), |it| {
            it.extras = FrontmatterExtras::from_parts(None, &["status: \"open\""]);
        });
        assert_eq!(
            DiscussionCodec::encode_discussion(&known),
            Err(DiscussionCodecError::TrailingKnownKey)
        );
        let lone_cr = CommentRecord {
            extras: FrontmatterExtras::from_parts(None, &["x_a: 1\rx_b: 2"]),
            ..comment_record()
        };
        assert_eq!(
            DiscussionCodec::encode_comment(&lone_cr),
            Err(DiscussionCodecError::CarriageReturn)
        );
        assert_eq!(
            DiscussionCodecError::CarriageReturn.to_string(),
            "Failed requirement."
        );
        // A key of the other record type is unknown here and is written, and CRLF folds to LF.
        let other_type = CommentRecord {
            extras: FrontmatterExtras::from_parts(Some("  a\r\n"), &["status: \"open\"\r\n"]),
            ..comment_record()
        };
        assert_eq!(
            text(&encode_comment(&other_type)),
            comment_text()
                .replace("---\nformat:", "---\n  a\nformat:")
                .replace("---\nLooks", "status: \"open\"\n---\nLooks")
        );
    }

    #[test]
    fn leading_length_counts_bytes_where_kotlin_counts_utf16_units() {
        let input = page_text().replace("format:", "  \u{E9}\u{1F600}: 1\nformat:");
        let decoded = ok(DiscussionCodec::decode_discussion(input.as_bytes()));
        let extras = &decoded.fields().extras;
        // Kotlin stores 10 here (UTF-16 units); the leading and trailing text it splits off are the same.
        assert_eq!(extras.leading_length(), "  \u{E9}\u{1F600}: 1\n".len());
        assert_eq!(extras.leading(), Some("  \u{E9}\u{1F600}: 1\n"));
        assert_eq!(extras.trailing(), "");
        assert_eq!(text(&encode_discussion(&decoded)), input);
    }

    #[test]
    fn peek_splits_on_cr_and_lf_and_skips_what_the_decoder_refuses() {
        let cr_only = page_text().replace('\n', "\r");
        assert_eq!(
            unreadable(DiscussionCodec::decode_discussion(cr_only.as_bytes())).detail,
            "frontmatter has a lone carriage return"
        );
        assert_eq!(
            DiscussionCodec::peek_page_id(cr_only.as_bytes()).map(PageId::value),
            Some(P.to_owned())
        );
        let bom = [b"\xEF\xBB\xBF".as_slice(), page_text().as_bytes()].concat();
        assert_eq!(
            DiscussionCodec::peek_page_id(&bom).map(PageId::value),
            Some(P.to_owned())
        );
        let escaped = page_text().replace(P, &format!("\\u0030{}", &P[1..]));
        assert_eq!(DiscussionCodec::peek_page_id(escaped.as_bytes()), None);
        assert_eq!(
            ok(DiscussionCodec::decode_discussion(escaped.as_bytes()))
                .fields()
                .page
                .page_id
                .value(),
            P
        );
        let invalid_line = [
            b"---\nx: \xFF\npage_id: \"".as_slice(),
            P.as_bytes(),
            b"\"\n---\n",
        ]
        .concat();
        assert_eq!(
            DiscussionCodec::peek_page_id(&invalid_line).map(PageId::value),
            Some(P.to_owned())
        );
        assert_eq!(DiscussionCodec::peek_page_id(b"page_id: \"x\"\n"), None);
    }
}
