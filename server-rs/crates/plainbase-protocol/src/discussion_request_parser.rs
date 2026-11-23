//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/DiscussionRequestParser.kt`.

use std::collections::HashMap;

use indexmap::IndexMap;
use plainbase_domain::discussion::{
    Agent, AnchorLimits, CommentId, DiscussionId, SelectionRequest, Spa, strict_utf8,
};
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{DiscussionAnchorRequest, DiscussionReads, Quote};

use crate::{CANONICAL_PAGE_ID, ErrorCodes, JsonText, JsonTree, JsonTreeError};

/// A typed refusal: the HTTP status, the frozen error code and the message.
// HTTP discussion routes answer with the status, code and message;
// the MCP discussion error handler answers with the code and message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct DiscussionRequestInvalid {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl DiscussionRequestInvalid {
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
}

/// Why [`DiscussionRequestParser::mcp_preflight`] refused an argument tree.
#[derive(Debug, thiserror::Error)]
pub enum McpPreflightError {
    #[error(transparent)]
    Invalid(#[from] DiscussionRequestInvalid),
    /// The tree has no compact encoding: a non-finite number literal, or a literal that is not valid UTF-16.
    // The JVM server treats non-finite number encoding and unpaired-surrogate UTF-8 encoding
    // failures as internal errors, not DiscussionRequestInvalid refusals. Preserve the MCP
    // discussion error handler's "internal" failure result for both.
    #[error(transparent)]
    Unencodable(JsonTreeError),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionQuery {
    pub cursor: Option<DiscussionId>,
    pub limit: i32,
    pub state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionDetailQuery {
    pub cursor: Option<CommentId>,
    pub limit: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionStartRequest {
    pub anchor: DiscussionAnchorRequest,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiscussionListArguments {
    Page {
        page_id: PageId,
        root: Option<RootName>,
        query: DiscussionQuery,
    },
    Root {
        root: RootName,
        query: DiscussionQuery,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionGetArguments {
    pub id: DiscussionId,
    pub root: Option<RootName>,
    pub query: DiscussionDetailQuery,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionStartArguments {
    pub page_id: PageId,
    pub root: Option<RootName>,
    pub anchor: DiscussionAnchorRequest,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionCommentArguments {
    pub id: DiscussionId,
    pub root: Option<RootName>,
    pub body: String,
}

pub const DISCUSSION_JSON_ENVELOPE_CAP: i64 = 524_288;

const MAX_JSON_ENVELOPE_DEPTH: usize = 64;
const MAX_COMMENT_PAYLOAD_BYTES: usize = 65_536;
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

/// The shared decoded-value grammar for REST bodies and MCP arguments.
// Query-map checks use lookups or any/all scans, so insertion order is never observable.
pub struct DiscussionRequestParser;

impl DiscussionRequestParser {
    pub fn require_safe_json_nesting(raw: &str) -> Result<(), DiscussionRequestInvalid> {
        let mut depth = 0;
        let mut quoted = false;
        let mut escaped = false;
        // Only ASCII characters affect nesting. Skipping an escaped char matches the JVM's
        // UTF-16 scan: any remaining low surrogate matches none of the structural characters.
        for character in raw.chars() {
            if quoted {
                if escaped {
                    escaped = false;
                } else if character == '\\' {
                    escaped = true;
                } else if character == '"' {
                    quoted = false;
                }
            } else {
                match character {
                    '"' => quoted = true,
                    '{' | '[' => {
                        depth += 1;
                        if depth > MAX_JSON_ENVELOPE_DEPTH {
                            return Err(nesting_limit());
                        }
                    }
                    '}' | ']' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub fn page_id(raw: &str) -> Result<PageId, DiscussionRequestInvalid> {
        // Require the canonical hyphenated shape because PageId's parser also accepts 32 hex digits.
        Some(raw)
            .filter(|raw| CANONICAL_PAGE_ID.matches(raw))
            .and_then(PageId::of)
            .ok_or_else(|| invalid(400, ErrorCodes::INVALID_PAGE_ID, "Invalid page id"))
    }

    pub fn discussion_id(raw: &str) -> Result<DiscussionId, DiscussionRequestInvalid> {
        DiscussionId::of(raw).ok_or_else(|| {
            invalid(
                400,
                ErrorCodes::INVALID_REQUEST_BODY,
                "Invalid discussion id",
            )
        })
    }

    pub fn comment_id(raw: &str) -> Result<CommentId, DiscussionRequestInvalid> {
        CommentId::of(raw)
            .ok_or_else(|| invalid(400, ErrorCodes::INVALID_REQUEST_BODY, "Invalid comment id"))
    }

    pub fn list_query(
        values: &HashMap<String, Vec<String>>,
        root_list: bool,
    ) -> Result<DiscussionQuery, DiscussionRequestInvalid> {
        check_duplicates(values)?;
        if !root_list && values.contains_key("state") {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_QUERY,
                "State is only accepted for root lists",
            ));
        }
        let state = single_or_null(values, "state");
        if state.is_some_and(|it| !STATES.contains(&it)) {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_QUERY,
                "Invalid discussion state",
            ));
        }
        let cursor = single_or_null(values, "cursor")
            .map(|it| {
                DiscussionId::of(it).ok_or_else(|| {
                    invalid(400, ErrorCodes::INVALID_QUERY, "Invalid discussion cursor")
                })
            })
            .transpose()?;
        let maximum = if root_list {
            DiscussionReads::ROOT_LIMIT
        } else {
            DiscussionReads::PAGE_LIMIT
        };
        let limit = match single_or_null(values, "limit") {
            Some(token) => Self::parse_limit(token, maximum)?,
            None => maximum,
        };
        Ok(DiscussionQuery {
            cursor,
            limit,
            state: state.map(str::to_owned),
        })
    }

    pub fn detail_query(
        values: &HashMap<String, Vec<String>>,
    ) -> Result<DiscussionDetailQuery, DiscussionRequestInvalid> {
        check_duplicates(values)?;
        if values.contains_key("state") {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_QUERY,
                "State is only accepted for root lists",
            ));
        }
        let cursor = single_or_null(values, "cursor")
            .map(|it| {
                CommentId::of(it).ok_or_else(|| {
                    invalid(400, ErrorCodes::INVALID_QUERY, "Invalid comment cursor")
                })
            })
            .transpose()?;
        let limit = match single_or_null(values, "limit") {
            Some(token) => Self::parse_limit(token, DiscussionReads::DETAIL_LIMIT)?,
            None => DiscussionReads::DETAIL_LIMIT,
        };
        Ok(DiscussionDetailQuery { cursor, limit })
    }

    pub fn root_only_query(
        values: &HashMap<String, Vec<String>>,
    ) -> Result<(), DiscussionRequestInvalid> {
        check_duplicates(values)?;
        if values
            .keys()
            .any(|it| it == "state" || it == "cursor" || it == "limit")
        {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_QUERY,
                "Unsupported discussion query parameter",
            ));
        }
        Ok(())
    }

    pub fn parse_limit(token: &str, maximum: i32) -> Result<i32, DiscussionRequestInvalid> {
        // Match the JVM boundary's whole-string grammar of one or more ASCII digits.
        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_QUERY,
                "Limit must be an unsigned decimal integer",
            ));
        }
        // The shared parser also accepts signs and non-ASCII digits, already refused above;
        // only its overflow refusal remains.
        let value = kt::to_int_or_null(token)
            .ok_or_else(|| invalid(400, ErrorCodes::INVALID_QUERY, "Limit is out of range"))?;
        if !(1..=maximum).contains(&value) {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_QUERY,
                "Limit is out of range",
            ));
        }
        Ok(value)
    }

    /// Validates a decoded MCP argument tree before its UTF-8 serialization and any field grammar.
    ///
    /// `None` is an absent argument object, measured as `{}`; `Some(JsonTree::Null)` is a JSON `null` and is refused.
    pub fn mcp_preflight(
        element: Option<JsonTree>,
        max_write_body_bytes: i64,
    ) -> Result<JsonTree, McpPreflightError> {
        let value = element.unwrap_or_else(|| JsonTree::Object(IndexMap::new()));
        Self::valid_unicode(&value)?;
        let cap = max_write_body_bytes.min(DISCUSSION_JSON_ENVELOPE_CAP);
        // Match the JVM server's re-encoded size, not the request text: numbers use the tree
        // writer's spelling (`1e2` as `100.0`, `-0` as `0`).
        let encoded = value.compact().map_err(McpPreflightError::Unencodable)?;
        if i64::try_from(strict_utf8(&encoded).len()).unwrap_or(i64::MAX) > cap {
            return Err(invalid(
                413,
                ErrorCodes::BODY_TOO_LARGE,
                format!("Discussion arguments exceed the {cap} byte limit"),
            )
            .into());
        }
        if !matches!(value, JsonTree::Object(_)) {
            return Err(not_an_object().into());
        }
        Ok(value)
    }

    pub fn mcp_list(
        element: &JsonTree,
    ) -> Result<DiscussionListArguments, DiscussionRequestInvalid> {
        let value = fields(
            element,
            &["page_id", "root", "state", "cursor", "limit"],
            &[],
        )?;
        let page = field(value, "page_id")
            .map(|it| Self::page_id(&grammar_text(string(it)?)))
            .transpose()?;
        let root = mcp_root(value)?;
        Ok(match page {
            Some(page_id) => DiscussionListArguments::Page {
                page_id,
                root,
                query: Self::list_query(&mcp_query(value)?, false)?,
            },
            None => DiscussionListArguments::Root {
                root: root.ok_or_else(|| {
                    invalid(400, ErrorCodes::INVALID_ROOT, "A root pin is required")
                })?,
                query: Self::list_query(&mcp_query(value)?, true)?,
            },
        })
    }

    pub fn mcp_get(element: &JsonTree) -> Result<DiscussionGetArguments, DiscussionRequestInvalid> {
        let value = fields(element, &["id", "root", "cursor", "limit"], &["id"])?;
        let id = Self::discussion_id(&grammar_text(string(required(value, "id"))?))?;
        let root = mcp_root(value)?;
        let query = Self::detail_query(&mcp_query(value)?)?;
        Ok(DiscussionGetArguments { id, root, query })
    }

    pub fn mcp_start(
        element: &JsonTree,
    ) -> Result<DiscussionStartArguments, DiscussionRequestInvalid> {
        let value = fields(
            element,
            &["page_id", "root", "anchor", "body"],
            &["page_id", "anchor", "body"],
        )?;
        let page_raw = string(required(value, "page_id"))?;
        // MCP checks the body type before page-id shape; REST parses the path id before the body.
        string(required(value, "body"))?;
        let page_id = Self::page_id(&grammar_text(page_raw))?;
        let root = mcp_root(value)?;
        let parsed = start_fields(required(value, "anchor"), required(value, "body"))?;
        Ok(DiscussionStartArguments {
            page_id,
            root,
            anchor: parsed.anchor,
            body: parsed.body,
        })
    }

    pub fn mcp_comment(
        element: &JsonTree,
    ) -> Result<DiscussionCommentArguments, DiscussionRequestInvalid> {
        let value = fields(element, &["id", "root", "body"], &["id", "body"])?;
        let id = Self::discussion_id(&grammar_text(string(required(value, "id"))?))?;
        let root = mcp_root(value)?;
        let body = comment_body(string(required(value, "body"))?)?;
        Ok(DiscussionCommentArguments { id, root, body })
    }

    pub fn start(element: &JsonTree) -> Result<DiscussionStartRequest, DiscussionRequestInvalid> {
        let fields = fields(element, &["anchor", "body"], &["anchor", "body"])?;
        start_fields(required(fields, "anchor"), required(fields, "body"))
    }

    pub fn body(element: &JsonTree) -> Result<String, DiscussionRequestInvalid> {
        let fields = fields(element, &["body"], &["body"])?;
        comment_body(string(required(fields, "body"))?)
    }

    pub fn reattach(element: &JsonTree) -> Result<Quote, DiscussionRequestInvalid> {
        let fields = fields(element, &["anchor"], &["anchor"])?;
        quote_anchor(required(fields, "anchor"))
    }

    pub fn preview(element: &JsonTree) -> Result<Quote, DiscussionRequestInvalid> {
        quote_anchor(element)
    }

    /// Refuses any body but an absent one or `{}`.
    pub fn empty(element: Option<&JsonTree>) -> Result<(), DiscussionRequestInvalid> {
        if let Some(element) = element {
            fields(element, &[], &[])?;
        }
        Ok(())
    }

    pub fn valid_unicode(element: &JsonTree) -> Result<(), DiscussionRequestInvalid> {
        // The pending stack and its pop order decide which refusal wins when a tree has more than one.
        let mut pending = vec![(element, 0)];
        while let Some((value, ancestor_depth)) = pending.pop() {
            match value {
                JsonTree::Object(fields) => {
                    if ancestor_depth >= MAX_JSON_ENVELOPE_DEPTH {
                        return Err(nesting_limit());
                    }
                    for (key, child) in fields {
                        utf8(key)?;
                        pending.push((child, ancestor_depth + 1));
                    }
                }
                JsonTree::Array(values) => {
                    if ancestor_depth >= MAX_JSON_ENVELOPE_DEPTH {
                        return Err(nesting_limit());
                    }
                    pending.extend(values.iter().map(|it| (it, ancestor_depth + 1)));
                }
                JsonTree::String(text) => {
                    utf8(text)?;
                }
                JsonTree::Null | JsonTree::Literal(_) => {}
            }
        }
        Ok(())
    }
}

/// `start` without its field check. Kotlin's `mcpStart` rebuilds a two-key object for `start`, whose field check then
/// always passes, so this takes the two values directly.
fn start_fields(
    anchor_value: &JsonTree,
    body_value: &JsonTree,
) -> Result<DiscussionStartRequest, DiscussionRequestInvalid> {
    let body = string(body_value)?;
    let anchor = anchor(anchor_value)?;
    let body = comment_body(body)?;
    Ok(DiscussionStartRequest { anchor, body })
}

fn mcp_root(
    fields: &IndexMap<JsonText, JsonTree>,
) -> Result<Option<RootName>, DiscussionRequestInvalid> {
    let Some(raw) = field(fields, "root") else {
        return Ok(None);
    };
    let invalid_root = || invalid(400, ErrorCodes::INVALID_ROOT, "Invalid root name");
    let JsonTree::String(name) = raw else {
        return Err(invalid_root());
    };
    RootName::of(&grammar_text(name))
        .map(Some)
        .ok_or_else(invalid_root)
}

fn mcp_query(
    fields: &IndexMap<JsonText, JsonTree>,
) -> Result<HashMap<String, Vec<String>>, DiscussionRequestInvalid> {
    let mut query = HashMap::new();
    for key in ["state", "cursor", "limit"] {
        let Some(raw) = field(fields, key) else {
            continue;
        };
        let invalid_key = || invalid(400, ErrorCodes::INVALID_QUERY, format!("Invalid {key}"));
        let (is_string, content) = primitive(raw).ok_or_else(invalid_key)?;
        if (key == "limit") == is_string {
            return Err(invalid_key());
        }
        query.insert(key.to_owned(), vec![content]);
    }
    Ok(query)
}

fn anchor(element: &JsonTree) -> Result<DiscussionAnchorRequest, DiscussionRequestInvalid> {
    let (kind, fields) = anchor_shape(element)?;
    match kind {
        AnchorKind::Page => Ok(DiscussionAnchorRequest::Page {
            content_hash: anchor_content_hash(fields)?,
        }),
        AnchorKind::Quote => quote_fields(fields).map(DiscussionAnchorRequest::Quote),
    }
}

fn quote_anchor(element: &JsonTree) -> Result<Quote, DiscussionRequestInvalid> {
    let (kind, fields) = anchor_shape(element)?;
    match kind {
        AnchorKind::Page => Err(invalid(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Quote anchor required",
        )),
        AnchorKind::Quote => quote_fields(fields),
    }
}

enum AnchorKind {
    Page,
    Quote,
}

fn anchor_shape(
    element: &JsonTree,
) -> Result<(AnchorKind, &IndexMap<JsonText, JsonTree>), DiscussionRequestInvalid> {
    const PAGE_FIELDS: &[&str] = &["kind", "content_hash"];

    let JsonTree::Object(object_value) = element else {
        return Err(invalid(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Anchor must be an object",
        ));
    };
    let kind = match field(object_value, "kind") {
        Some(kind) => grammar_text(string(kind)?),
        None => {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_REQUEST_BODY,
                "Missing anchor kind",
            ));
        }
    };
    let (kind, allowed, required_keys): (AnchorKind, &[&str], &[&str]) = match kind.as_str() {
        "page" => (AnchorKind::Page, PAGE_FIELDS, PAGE_FIELDS),
        "quote" => (
            AnchorKind::Quote,
            &[
                "kind",
                "content_hash",
                "selected_text",
                "block_start",
                "block_end",
            ],
            &["kind", "content_hash", "selected_text"],
        ),
        _ => {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_REQUEST_BODY,
                "Invalid anchor kind",
            ));
        }
    };
    Ok((kind, fields(element, allowed, required_keys)?))
}

fn anchor_content_hash(
    object_value: &IndexMap<JsonText, JsonTree>,
) -> Result<String, DiscussionRequestInvalid> {
    let content_hash = grammar_text(string(required(object_value, "content_hash"))?);
    if !is_content_hash(&content_hash) {
        return Err(invalid(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Invalid anchor content hash",
        ));
    }
    Ok(content_hash)
}

fn quote_fields(
    object_value: &IndexMap<JsonText, JsonTree>,
) -> Result<Quote, DiscussionRequestInvalid> {
    let content_hash = anchor_content_hash(object_value)?;
    let selected = string(required(object_value, "selected_text"))?;
    let start = field(object_value, "block_start");
    let end = field(object_value, "block_end");
    let offsets = match (start, end) {
        (None, None) => None,
        (Some(start), Some(end)) => {
            let start_value = offset(start)?;
            let end_value = offset(end)?;
            if start_value >= end_value {
                return Err(invalid(
                    400,
                    ErrorCodes::INVALID_REQUEST_BODY,
                    "Block offsets must increase",
                ));
            }
            Some((start_value, end_value))
        }
        _ => {
            return Err(invalid(
                400,
                ErrorCodes::INVALID_REQUEST_BODY,
                "Both block offsets are required",
            ));
        }
    };
    // Kotlin builds the selection before this byte check, but nothing between the two can fail, so the order in
    // which refusals win is the same.
    let selected = utf8(selected)?;
    if strict_utf8(&selected).len() > AnchorLimits::MAX_QUOTE_BYTES {
        return Err(invalid(
            422,
            ErrorCodes::ANCHOR_TOO_LARGE,
            "Selected text exceeds the quote limit",
        ));
    }
    let selection = match offsets {
        Some((block_start, block_end)) => SelectionRequest::Spa(Spa {
            block_start,
            block_end,
            selected_text: selected,
        }),
        None => SelectionRequest::Agent(Agent {
            selected_text: selected,
        }),
    };
    Ok(Quote {
        content_hash,
        selection,
    })
}

// Match the JVM boundary's whole-string grammar: sha256: followed by 64 lowercase ASCII hex digits.
fn is_content_hash(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn offset(element: &JsonTree) -> Result<i64, DiscussionRequestInvalid> {
    let invalid_offset = || {
        invalid(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Invalid block offset",
        )
    };
    let (is_string, content) = primitive(element).ok_or_else(invalid_offset)?;
    if is_string || !is_offset(&content) {
        return Err(invalid_offset());
    }
    // Ten decimal digits fit in i64.
    Ok(content
        .bytes()
        .fold(0, |value, digit| value * 10 + i64::from(digit - b'0')))
}

// Match the JVM boundary's whole-string grammar: zero or one to ten ASCII digits without leading zeros.
fn is_offset(value: &str) -> bool {
    value == "0"
        || (matches!(value.as_bytes().first(), Some(b'1'..=b'9'))
            && value.len() <= 10
            && value.bytes().all(|byte| byte.is_ascii_digit()))
}

fn comment_body(value: &JsonText) -> Result<String, DiscussionRequestInvalid> {
    let value = utf8(value)?;
    let size = strict_utf8(&value).len();
    // Blank uses the JVM server's whitespace set: U+001C to U+001F count, U+0085 does not.
    if kt::is_blank(&value) {
        return Err(invalid(
            422,
            ErrorCodes::COMMENT_EMPTY,
            "Comment must contain text",
        ));
    }
    if size > MAX_COMMENT_PAYLOAD_BYTES {
        return Err(invalid(
            422,
            ErrorCodes::COMMENT_TOO_LARGE,
            "Comment exceeds the size limit",
        ));
    }
    Ok(value)
}

fn fields<'a>(
    element: &'a JsonTree,
    allowed: &[&str],
    required: &[&str],
) -> Result<&'a IndexMap<JsonText, JsonTree>, DiscussionRequestInvalid> {
    let JsonTree::Object(value) = element else {
        return Err(not_an_object());
    };
    let has_required = required
        .iter()
        .all(|name| value.contains_key(&JsonText::from(*name)));
    let only_allowed = value
        .keys()
        .all(|key| allowed.iter().any(|name| *key == JsonText::from(*name)));
    if !has_required || !only_allowed {
        return Err(invalid(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Invalid request fields",
        ));
    }
    Ok(value)
}

fn field<'a>(fields: &'a IndexMap<JsonText, JsonTree>, name: &str) -> Option<&'a JsonTree> {
    fields.get(&JsonText::from(name))
}

/// Kotlin `getValue` on a key the preceding field check required.
fn required<'a>(fields: &'a IndexMap<JsonText, JsonTree>, name: &str) -> &'a JsonTree {
    field(fields, name).unwrap_or_else(|| panic!("Key {name} is missing in the map."))
}

fn string(element: &JsonTree) -> Result<&JsonText, DiscussionRequestInvalid> {
    match element {
        JsonTree::String(text) => Ok(text),
        _ => Err(invalid(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Expected a JSON string",
        )),
    }
}

/// Kotlin `JsonPrimitive`'s `isString` and `content`, or `None` for a container. JsonNull is a non-string primitive
/// whose content is `null`, and a literal's content is its source lexeme.
fn primitive(element: &JsonTree) -> Option<(bool, String)> {
    match element {
        JsonTree::Null => Some((false, "null".to_owned())),
        JsonTree::String(text) => Some((true, grammar_text(text))),
        JsonTree::Literal(text) => Some((false, grammar_text(text))),
        JsonTree::Array(_) | JsonTree::Object(_) => None,
    }
}

/// The text of a decoded string for the ASCII-only grammars here: ids, root names, kinds, hashes, states and numbers.
// Decoded UTF-16 may still hold an unpaired surrogate, which fails every ASCII-only grammar here.
// U+FFFD fails the same checks, so lossy decoding cannot change a verdict; only accepted text is returned.
// Text returned or measured without an ASCII grammar check goes through `utf8` instead.
fn grammar_text(value: &JsonText) -> String {
    String::from_utf16_lossy(&value.0)
}

/// Kotlin `utf8Bytes`: strict UTF-8, refusing an unpaired surrogate as Kotlin's strictUtf8 does.
// JSON `\uD800` escapes decode to UTF-16 units, so enforce the JVM's strict UTF-8 refusal here;
// the domain `strict_utf8` takes a `&str` and cannot see a lone surrogate.
fn utf8(value: &JsonText) -> Result<String, DiscussionRequestInvalid> {
    value.to_utf8().map_err(|_| {
        invalid(
            400,
            ErrorCodes::INVALID_UTF8,
            "Request contains invalid Unicode",
        )
    })
}

fn check_duplicates(values: &HashMap<String, Vec<String>>) -> Result<(), DiscussionRequestInvalid> {
    if values.values().any(|supplied| supplied.len() != 1) {
        return Err(invalid(
            400,
            ErrorCodes::INVALID_QUERY,
            "Duplicate query parameter",
        ));
    }
    Ok(())
}

/// Kotlin `values[key]?.singleOrNull()`.
fn single_or_null<'a>(values: &'a HashMap<String, Vec<String>>, key: &str) -> Option<&'a str> {
    match values.get(key).map(Vec::as_slice) {
        Some([only]) => Some(only),
        _ => None,
    }
}

fn nesting_limit() -> DiscussionRequestInvalid {
    invalid(
        400,
        ErrorCodes::INVALID_REQUEST_BODY,
        "JSON nesting limit exceeded",
    )
}

fn not_an_object() -> DiscussionRequestInvalid {
    invalid(
        400,
        ErrorCodes::INVALID_REQUEST_BODY,
        "Request must be a JSON object",
    )
}

fn invalid(
    status: u16,
    code: &'static str,
    message: impl Into<String>,
) -> DiscussionRequestInvalid {
    DiscussionRequestInvalid::new(status, code, message)
}

#[cfg(test)]
mod tests {
    use std::fmt::{Debug, Display};

    use super::*;

    const HASH: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ID: &str = "01900000-0000-7000-8000-000000000001";

    fn json(value: &str) -> JsonTree {
        JsonTree::parse(value).unwrap()
    }

    fn refusal<T: Debug>(
        value: &str,
        parse: impl Fn(&JsonTree) -> Result<T, DiscussionRequestInvalid>,
    ) -> DiscussionRequestInvalid {
        parse(&json(value)).unwrap_err()
    }

    fn query(pairs: &[(&str, &[&str])]) -> HashMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(key, values)| {
                (
                    (*key).to_owned(),
                    values.iter().map(|it| (*it).to_owned()).collect(),
                )
            })
            .collect()
    }

    fn preflight_refusal(element: JsonTree, max: i64) -> DiscussionRequestInvalid {
        match DiscussionRequestParser::mcp_preflight(Some(element), max) {
            Err(McpPreflightError::Invalid(invalid)) => invalid,
            other => panic!("expected a typed refusal, got {other:?}"),
        }
    }

    fn nested(depth: usize) -> JsonTree {
        let mut tree = JsonTree::String(JsonText::from("safe"));
        for _ in 0..depth {
            tree = JsonTree::Array(vec![tree]);
        }
        tree
    }

    #[test]
    fn should_reject_structural_fields_before_selection_size() {
        let oversized = "q".repeat(16_385);
        let result = refusal(
            &format!(
                r#"{{"anchor":{{"kind":"quote","content_hash":"{HASH}","selected_text":"{oversized}"}},"body":1}}"#
            ),
            DiscussionRequestParser::start,
        );
        assert_eq!(result.status, 400);
        assert_eq!(result.code, "invalid_request_body");
    }

    #[test]
    fn should_parse_one_effective_json_value_and_preserve_comment_bytes() {
        let request = DiscussionRequestParser::start(&json(&format!(
            r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":"old","body":"  é 😀  "}}"#
        )))
        .unwrap();
        assert_eq!(request.body, "  é 😀  ");
        assert_eq!(
            request.anchor,
            DiscussionAnchorRequest::Page {
                content_hash: HASH.to_owned()
            }
        );
    }

    #[test]
    fn should_reject_an_already_decoded_deeply_nested_tree_with_a_typed_refusal() {
        let boundary = nested(64);
        DiscussionRequestParser::valid_unicode(&boundary).unwrap();
        let boundary_refusal =
            DiscussionRequestParser::valid_unicode(&JsonTree::Array(vec![boundary])).unwrap_err();
        assert_eq!(boundary_refusal.status, 400);
        assert_eq!(boundary_refusal.code, "invalid_request_body");

        let tree = nested(12_000);
        let refusal = DiscussionRequestParser::valid_unicode(&tree).unwrap_err();
        assert_eq!(refusal.status, 400);
        assert_eq!(refusal.code, "invalid_request_body");
    }

    #[test]
    fn should_count_only_json_containers_outside_quoted_strings() {
        DiscussionRequestParser::require_safe_json_nesting(&format!(
            "{}0{}",
            "[".repeat(64),
            "]".repeat(64)
        ))
        .unwrap();
        let refusal = DiscussionRequestParser::require_safe_json_nesting(&format!(
            "{}0{}",
            "[".repeat(65),
            "]".repeat(65)
        ))
        .unwrap_err();
        assert_eq!(refusal.status, 400);
        assert_eq!(refusal.code, "invalid_request_body");
        DiscussionRequestParser::require_safe_json_nesting(&format!(
            r#"{{"body":"{} \" \\ \u005b"}}"#,
            "{}[]".repeat(100)
        ))
        .unwrap();

        let escaped_backslash_prefix = r#"["\\","#;
        json(&format!("{escaped_backslash_prefix}[0]]"));
        let deep_after_quote = format!(
            "{escaped_backslash_prefix}{}0{}",
            "[".repeat(64),
            "]".repeat(65)
        );
        let escaped_refusal =
            DiscussionRequestParser::require_safe_json_nesting(&deep_after_quote).unwrap_err();
        assert_eq!(escaped_refusal.status, 400);
        assert_eq!(escaped_refusal.code, "invalid_request_body");
    }

    #[test]
    fn should_accept_only_exact_anchor_forms_and_bounded_decimal_offsets() {
        let quote = format!(
            r#"{{"kind":"quote","content_hash":"{HASH}","selected_text":"text","block_start":0,"block_end":9999999999}}"#
        );
        let parsed = DiscussionRequestParser::preview(&json(&quote)).unwrap();
        assert_eq!(
            parsed.selection,
            SelectionRequest::Spa(Spa {
                block_start: 0,
                block_end: 9_999_999_999,
                selected_text: "text".to_owned()
            })
        );
        for bad in ["-1", "+1", "1.0", "1e1", "10000000000", "\"1\""] {
            let request = quote.replace("\"block_start\":0", &format!("\"block_start\":{bad}"));
            assert_eq!(
                refusal(&request, DiscussionRequestParser::preview).code,
                "invalid_request_body"
            );
        }
        assert_eq!(
            refusal(
                &quote.replace("\"block_end\":9999999999", "\"block_end\":0"),
                DiscussionRequestParser::preview
            )
            .code,
            "invalid_request_body"
        );
        assert_eq!(
            refusal(
                &quote.replace("\"selected_text\":\"text\",", ""),
                DiscussionRequestParser::preview
            )
            .code,
            "invalid_request_body"
        );
        assert_eq!(
            refusal(
                &format!(r#"{{"kind":"page","content_hash":"{HASH}"}}"#),
                DiscussionRequestParser::preview
            )
            .code,
            "invalid_request_body"
        );
    }

    #[test]
    fn should_reject_client_commit_and_stored_capture_fields() {
        let request = format!(
            r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}","commit":"deadbeef"}},"body":"hello"}}"#
        );
        assert_eq!(
            refusal(&request, DiscussionRequestParser::start).code,
            "invalid_request_body"
        );
        assert_eq!(
            refusal(
                &format!(
                    r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":"hello","commit":"bad"}}"#
                ),
                DiscussionRequestParser::start
            )
            .code,
            "invalid_request_body"
        );
    }

    #[test]
    fn should_enforce_comment_byte_bounds_without_altering_content() {
        let body = DiscussionRequestParser::body(&json(&format!(
            r#"{{"body":"{}"}}"#,
            "😀".repeat(16_384)
        )))
        .unwrap();
        assert_eq!(body.len(), 65_536);
        assert_eq!(
            refusal(
                &format!(r#"{{"body":"{}"}}"#, "😀".repeat(16_385)),
                DiscussionRequestParser::body
            )
            .code,
            "comment_too_large"
        );
        assert_eq!(
            refusal(r#"{"body":"  \n  "}"#, DiscussionRequestParser::body).code,
            "comment_empty"
        );
    }

    #[test]
    fn should_parse_ids_cursors_and_query_limits_with_strict_token_grammar() {
        assert_eq!(
            DiscussionRequestParser::discussion_id(ID).unwrap().value(),
            ID
        );
        assert_eq!(
            DiscussionRequestParser::page_id(&ID.to_uppercase())
                .unwrap()
                .value(),
            ID
        );
        assert_eq!(
            DiscussionRequestParser::list_query(
                &query(&[("limit", &["0002"]), ("cursor", &[ID])]),
                false
            )
            .unwrap()
            .limit,
            2
        );
        for bad in ["", "0", "201", "-1", "+1", "1.0", "1e1", "2147483648"] {
            assert_eq!(
                DiscussionRequestParser::list_query(&query(&[("limit", &[bad])]), false)
                    .unwrap_err()
                    .code,
                "invalid_query"
            );
        }
        assert_eq!(
            DiscussionRequestParser::list_query(&query(&[("state", &["exact"])]), false)
                .unwrap_err()
                .code,
            "invalid_query"
        );
        assert_eq!(
            DiscussionRequestParser::list_query(&query(&[("future", &["a", "b"])]), false)
                .unwrap_err()
                .code,
            "invalid_query"
        );
        assert_eq!(
            DiscussionRequestParser::detail_query(&query(&[("cursor", &[""])]))
                .unwrap_err()
                .code,
            "invalid_query"
        );
        assert_eq!(
            DiscussionRequestParser::detail_query(&query(&[("state", &["exact"])]))
                .unwrap_err()
                .code,
            "invalid_query"
        );
        assert_eq!(
            DiscussionRequestParser::root_only_query(&query(&[("limit", &["1"])]))
                .unwrap_err()
                .code,
            "invalid_query"
        );
    }

    #[test]
    fn should_reject_wrong_field_types_hashes_and_anchor_shapes() {
        let upper_hash = format!("sha256:{}", "A".repeat(64));
        for bad in [
            format!(
                r#"{{"anchor":{{"kind":"page","content_hash":"{upper_hash}"}},"body":"hello"}}"#
            ),
            format!(
                r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}","selected_text":"extra"}},"body":"hello"}}"#
            ),
            format!(
                r#"{{"anchor":{{"kind":"quote","content_hash":"{HASH}","selected_text":7}},"body":"hello"}}"#
            ),
            format!(
                r#"{{"anchor":{{"kind":"quote","content_hash":"{HASH}","selected_text":"x","block_start":0}},"body":"hello"}}"#
            ),
            format!(r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":true}}"#),
            format!(r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":null}}"#),
            format!(
                r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":"hello","root":"docs"}}"#
            ),
        ] {
            assert_eq!(
                refusal(&bad, DiscussionRequestParser::start).code,
                "invalid_request_body"
            );
        }
        assert_eq!(
            refusal(
                &format!(r#"{{"anchor":{{"kind":"page","content_hash":"{HASH}"}}}}"#),
                DiscussionRequestParser::reattach
            )
            .code,
            "invalid_request_body"
        );
        for bad in ["[]", "null", "1", r#"{"reason":"x"}"#] {
            assert_eq!(
                refusal(bad, |it| DiscussionRequestParser::empty(Some(it))).code,
                "invalid_request_body"
            );
        }
        DiscussionRequestParser::empty(Some(&json("{}"))).unwrap();
        DiscussionRequestParser::empty(None).unwrap();
    }

    #[test]
    fn should_enforce_quote_utf_8_bytes_and_preserve_paired_surrogate_text() {
        let selected = "😀".repeat(4_096);
        let parsed = DiscussionRequestParser::preview(&json(&format!(
            r#"{{"kind":"quote","content_hash":"{HASH}","selected_text":"{selected}"}}"#
        )))
        .unwrap();
        assert_eq!(
            parsed.selection,
            SelectionRequest::Agent(Agent {
                selected_text: selected.clone()
            })
        );
        assert_eq!(
            refusal(
                &format!(
                    r#"{{"kind":"quote","content_hash":"{HASH}","selected_text":"{selected}x"}}"#
                ),
                DiscussionRequestParser::preview
            )
            .code,
            "anchor_too_large"
        );
        let pair = json(r#"{"body":"\uD83D\uDE00"}"#);
        DiscussionRequestParser::valid_unicode(&pair).unwrap();
        assert_eq!(DiscussionRequestParser::body(&pair).unwrap(), "😀");
        for bad in [r#"{"body":"\uD800"}"#, r#"{"body":"\uDC00"}"#] {
            assert_eq!(
                DiscussionRequestParser::valid_unicode(&json(bad))
                    .unwrap_err()
                    .code,
                "invalid_utf8"
            );
        }
    }

    #[test]
    fn should_reject_malformed_canonical_ids_and_query_duplicates() {
        for bad in [
            "",
            "01900000-0000-7000-8000-00000000000A",
            "01900000-0000-4000-8000-000000000001",
            "not-an-id",
        ] {
            assert_eq!(
                DiscussionRequestParser::discussion_id(bad)
                    .unwrap_err()
                    .code,
                "invalid_request_body"
            );
        }
        assert_eq!(
            DiscussionRequestParser::page_id("not-an-id")
                .unwrap_err()
                .code,
            "invalid_page_id"
        );
        for bad in [
            query(&[("cursor", &["not-an-id"])]),
            query(&[("state", &["invalid"])]),
            query(&[("limit", &["51"])]),
            query(&[("cursor", &[ID, ID])]),
        ] {
            assert_eq!(
                DiscussionRequestParser::list_query(&bad, true)
                    .unwrap_err()
                    .code,
                "invalid_query"
            );
        }
        assert_eq!(
            DiscussionRequestParser::list_query(
                &query(&[("state", &["incomplete"]), ("future", &["x"])]),
                true
            )
            .unwrap()
            .state
            .as_deref(),
            Some("incomplete")
        );
    }

    #[test]
    fn should_select_mcp_list_mode_and_enforce_required_strings_and_query_types() {
        let page =
            DiscussionRequestParser::mcp_list(&json(&format!(r#"{{"page_id":"{ID}","limit":1}}"#)))
                .unwrap();
        assert_eq!(
            page,
            DiscussionListArguments::Page {
                page_id: DiscussionRequestParser::page_id(ID).unwrap(),
                root: None,
                query: DiscussionQuery {
                    cursor: None,
                    limit: 1,
                    state: None
                },
            }
        );
        let root = DiscussionRequestParser::mcp_list(&json(
            r#"{"root":"docs","state":"exact","limit":1}"#,
        ))
        .unwrap();
        assert_eq!(
            root,
            DiscussionListArguments::Root {
                root: RootName::require("docs").unwrap(),
                query: DiscussionQuery {
                    cursor: None,
                    limit: 1,
                    state: Some("exact".to_owned())
                },
            }
        );
        for bad in [
            "{}",
            r#"{"page_id":null,"root":"docs"}"#,
            r#"{"page_id":12,"root":"docs"}"#,
        ] {
            let expected = if bad == "{}" {
                "invalid_root"
            } else {
                "invalid_request_body"
            };
            assert_eq!(
                refusal(bad, DiscussionRequestParser::mcp_list).code,
                expected
            );
        }
        for bad in [
            format!(r#"{{"page_id":"{ID}","state":"exact"}}"#),
            r#"{"root":"docs","limit":"1"}"#.to_owned(),
            r#"{"root":"docs","limit":1e0}"#.to_owned(),
            r#"{"root":"docs","cursor":null}"#.to_owned(),
        ] {
            assert_eq!(
                refusal(&bad, DiscussionRequestParser::mcp_list).code,
                "invalid_query"
            );
        }
        assert_eq!(
            refusal(
                r#"{"root":"docs","future":1}"#,
                DiscussionRequestParser::mcp_list
            )
            .code,
            "invalid_request_body"
        );
    }

    #[test]
    fn mcp_list_refuses_a_missing_root_before_a_bad_query() {
        let error = refusal(r#"{"limit":"1"}"#, DiscussionRequestParser::mcp_list);
        assert_eq!(
            (error.status, error.code, error.message.as_str()),
            (400, "invalid_root", "A root pin is required")
        );
    }

    #[test]
    fn should_preflight_mcp_unicode_depth_and_serialized_byte_cap_before_field_grammar() {
        let lone = JsonTree::Object(IndexMap::from([(
            JsonText(vec![0xD800]),
            JsonTree::String(JsonText::from("bad")),
        )]));
        assert_eq!(preflight_refusal(lone, 524_288).code, "invalid_utf8");
        let oversized = json(&format!(r#"{{"body":"{}"}}"#, "😀".repeat(50)));
        assert_eq!(preflight_refusal(oversized, 20).code, "body_too_large");
        assert_eq!(
            preflight_refusal(nested(65), 1).code,
            "invalid_request_body"
        );
    }

    #[test]
    fn should_accept_only_four_closed_mcp_argument_forms() {
        let start = DiscussionRequestParser::mcp_start(&json(&format!(
            r#"{{"page_id":"{ID}","root":"docs","anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":"  hi  "}}"#
        )))
        .unwrap();
        assert_eq!(start.body, "  hi  ");
        assert_eq!(
            start.anchor,
            DiscussionAnchorRequest::Page {
                content_hash: HASH.to_owned()
            }
        );
        assert_eq!(
            DiscussionRequestParser::mcp_comment(&json(&format!(
                r#"{{"id":"{ID}","body":"hello"}}"#
            )))
            .unwrap()
            .body,
            "hello"
        );
        for bad in [
            r#"{"id":null,"body":"hello"}"#.to_owned(),
            format!(r#"{{"id":"{ID}","body":null}}"#),
            format!(r#"{{"id":"{ID}","body":3}}"#),
        ] {
            assert_eq!(
                refusal(&bad, DiscussionRequestParser::mcp_comment).code,
                "invalid_request_body"
            );
        }
        assert_eq!(
            refusal(
                &format!(
                    r#"{{"page_id":"{ID}","anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":"x","commit":"x"}}"#
                ),
                DiscussionRequestParser::mcp_start
            )
            .code,
            "invalid_request_body"
        );
        assert_eq!(
            refusal(
                &format!(
                    r#"{{"page_id":"bad","anchor":{{"kind":"page","content_hash":"{HASH}"}},"body":null}}"#
                ),
                DiscussionRequestParser::mcp_start
            )
            .code,
            "invalid_request_body"
        );
    }

    #[test]
    fn escaped_lone_surrogates_are_refused_and_pairs_retain_utf_8_bytes() {
        for text in [
            r#"{"body":"\uD800"}"#,
            r#"{"body":"\uDC00"}"#,
            r#"{"\uD800":"x","body":"valid"}"#,
        ] {
            let invalid = DiscussionRequestParser::valid_unicode(&json(text)).unwrap_err();
            assert_eq!(invalid.code, "invalid_utf8");
        }
        let pair = json(r#"{"body":"\uD83D\uDE00"}"#);
        DiscussionRequestParser::valid_unicode(&pair).unwrap();
        assert_eq!(DiscussionRequestParser::body(&pair).unwrap().len(), 4);
    }

    #[test]
    fn lone_surrogate_selection_is_refused() {
        let anchors = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-request-parser/lone-surrogate-quotes.jsonl"
        ));
        let expected =
            DiscussionRequestInvalid::new(400, "invalid_utf8", "Request contains invalid Unicode");
        type Parser = DiscussionRequestParser;
        assert_eq!(anchors.lines().count(), 2);
        for anchor in anchors.lines() {
            let start = json(&format!(r#"{{"anchor":{anchor},"body":"comment"}}"#));
            let preview = json(anchor);
            let reattach = json(&format!(r#"{{"anchor":{anchor}}}"#));
            let mcp_start = json(&format!(
                r#"{{"page_id":"{ID}","anchor":{anchor},"body":"comment"}}"#
            ));

            for (route, request) in [
                ("start", &start),
                ("anchor-preview", &preview),
                ("reattach", &reattach),
            ] {
                assert_eq!(
                    Parser::valid_unicode(request),
                    Err(expected.clone()),
                    "REST {route}: {anchor}"
                );
            }
            for (route, outcome) in [
                ("start", Parser::start(&start).map(drop)),
                ("anchor-preview", Parser::preview(&preview).map(drop)),
                ("reattach", Parser::reattach(&reattach).map(drop)),
                ("MCP start", Parser::mcp_start(&mcp_start).map(drop)),
            ] {
                assert_eq!(outcome, Err(expected.clone()), "{route}: {anchor}");
            }
            assert_eq!(
                preflight_refusal(mcp_start, DISCUSSION_JSON_ENVELOPE_CAP),
                expected,
                "MCP start preflight: {anchor}"
            );
        }
    }

    #[test]
    fn mcp_preflight_validates_decoded_unicode_and_depth_before_byte_cap() {
        assert_eq!(
            preflight_refusal(json(r#"{"body":"\uD800"}"#), 1).code,
            "invalid_utf8"
        );
        assert_eq!(
            preflight_refusal(nested(65), 1).code,
            "invalid_request_body"
        );
        assert_eq!(
            preflight_refusal(json(r#"{"body":"\uD83D\uDE00"}"#), 10).code,
            "body_too_large"
        );
    }

    // Not in the Kotlin suite: MCP arguments skip the raw-text nesting check, so the decoded tree can be any depth.
    #[test]
    fn mcp_preflight_refuses_a_tree_nested_100_000_levels_without_overflowing_the_stack() {
        let depth = 100_000;
        for source in [
            format!("{}{}", "[".repeat(depth), "]".repeat(depth)),
            format!("{}null{}", r#"{"a":"#.repeat(depth), "}".repeat(depth)),
        ] {
            assert_eq!(
                preflight_refusal(json(&source), i64::MAX),
                DiscussionRequestInvalid::new(
                    400,
                    "invalid_request_body",
                    "JSON nesting limit exceeded"
                )
            );
        }
    }

    // Not in the Kotlin suite: the envelope cap measures RestJson's re-encoding, so `1e2` counts as `100.0`.
    #[test]
    fn a_1e2_request_at_the_413_cap_is_measured_by_its_compact_encoding() {
        let head = r#"{"limit":1e2,"body":""#;
        let tail = r#""}"#;
        let cap = usize::try_from(DISCUSSION_JSON_ENVELOPE_CAP).unwrap();
        let request = |source_bytes: usize| {
            let padding = "a".repeat(source_bytes - head.len() - tail.len());
            let text = format!("{head}{padding}{tail}");
            assert_eq!(text.len(), source_bytes);
            DiscussionRequestParser::mcp_preflight(Some(json(&text)), i64::MAX)
        };
        // Source two bytes under the cap encodes exactly at it.
        request(cap - 2).unwrap();
        for source_bytes in [cap - 1, cap] {
            let Err(McpPreflightError::Invalid(refused)) = request(source_bytes) else {
                panic!("{source_bytes} source bytes encode past the cap");
            };
            assert_eq!(
                refused,
                DiscussionRequestInvalid::new(
                    413,
                    "body_too_large",
                    "Discussion arguments exceed the 524288 byte limit"
                )
            );
        }
    }

    // Not in the Kotlin suite: a non-finite literal has no encoding, which Kotlin's MCP funnel answers as "internal".
    #[test]
    fn a_non_finite_literal_is_an_encoding_failure_not_a_request_refusal() {
        assert!(matches!(
            DiscussionRequestParser::mcp_preflight(Some(json(r#"{"limit":1e9999}"#)), 4096),
            Err(McpPreflightError::Unencodable(
                JsonTreeError::NonFiniteNumber
            ))
        ));
    }

    fn null_or<T: Display>(value: Option<T>) -> String {
        value.map_or_else(|| "null".to_owned(), |it| it.to_string())
    }

    /// Kotlin data-class `toString`, the rendering the JVM oracle records.
    fn anchor_text(anchor: &DiscussionAnchorRequest) -> String {
        match anchor {
            DiscussionAnchorRequest::Page { content_hash } => {
                format!("Page(contentHash={content_hash})")
            }
            DiscussionAnchorRequest::Quote(quote) => quote_text(quote),
        }
    }

    fn quote_text(quote: &Quote) -> String {
        let selection = match &quote.selection {
            SelectionRequest::Spa(spa) => format!(
                "Spa(blockStart={}, blockEnd={}, selectedText={})",
                spa.block_start, spa.block_end, spa.selected_text
            ),
            SelectionRequest::Agent(agent) => {
                format!("Agent(selectedText={})", agent.selected_text)
            }
        };
        format!(
            "Quote(contentHash={}, selection={selection})",
            quote.content_hash
        )
    }

    fn query_text(query: &DiscussionQuery) -> String {
        format!(
            "DiscussionQuery(cursor={}, limit={}, state={})",
            null_or(query.cursor.as_ref()),
            query.limit,
            null_or(query.state.as_deref())
        )
    }

    fn rendered<T>(
        result: Result<T, DiscussionRequestInvalid>,
        render: impl FnOnce(T) -> String,
    ) -> String {
        match result {
            Ok(value) => format!("ok {}", render(value)),
            Err(refused) => refused_text(&refused),
        }
    }

    fn refused_text(refused: &DiscussionRequestInvalid) -> String {
        format!(
            "refused {} {} {}",
            refused.status, refused.code, refused.message
        )
    }

    fn preflight_text(element: Option<JsonTree>, max: i64) -> String {
        match DiscussionRequestParser::mcp_preflight(element, max) {
            Ok(_) => "ok".to_owned(),
            Err(McpPreflightError::Invalid(refused)) => refused_text(&refused),
            Err(McpPreflightError::Unencodable(JsonTreeError::NonFiniteNumber)) => {
                "failed JsonEncodingException".to_owned()
            }
            Err(McpPreflightError::Unencodable(other)) => format!("failed {other:?}"),
        }
    }

    fn oracle_outcome(op: &str, tree: JsonTree, max: i64) -> String {
        match op {
            "preview" => rendered(DiscussionRequestParser::preview(&tree), |it| {
                quote_text(&it)
            }),
            "start" => rendered(DiscussionRequestParser::start(&tree), |it| {
                format!(
                    "DiscussionStartRequest(anchor={}, body={})",
                    anchor_text(&it.anchor),
                    it.body
                )
            }),
            "body" => rendered(DiscussionRequestParser::body(&tree), |it| it),
            "mcpList" => rendered(DiscussionRequestParser::mcp_list(&tree), |it| match it {
                DiscussionListArguments::Page {
                    page_id,
                    root,
                    query,
                } => format!(
                    "Page(pageId={page_id}, root={}, query={})",
                    null_or(root),
                    query_text(&query)
                ),
                DiscussionListArguments::Root { root, query } => {
                    format!("Root(root={root}, query={})", query_text(&query))
                }
            }),
            "mcpGet" => rendered(DiscussionRequestParser::mcp_get(&tree), |it| {
                format!(
                    "DiscussionGetArguments(id={}, root={}, query=DiscussionDetailQuery(cursor={}, limit={}))",
                    it.id,
                    null_or(it.root),
                    null_or(it.query.cursor),
                    it.query.limit
                )
            }),
            "mcpStart" => rendered(DiscussionRequestParser::mcp_start(&tree), |it| {
                format!(
                    "DiscussionStartArguments(pageId={}, root={}, anchor={}, body={})",
                    it.page_id,
                    null_or(it.root),
                    anchor_text(&it.anchor),
                    it.body
                )
            }),
            "mcpComment" => rendered(DiscussionRequestParser::mcp_comment(&tree), |it| {
                format!(
                    "DiscussionCommentArguments(id={}, root={}, body={})",
                    it.id,
                    null_or(it.root),
                    it.body
                )
            }),
            "mcpPreflight" => preflight_text(Some(tree), max),
            "validUnicode" => match DiscussionRequestParser::valid_unicode(&tree) {
                Ok(()) => "ok".to_owned(),
                Err(refused) => refused_text(&refused),
            },
            _ => panic!("unknown oracle operation {op}"),
        }
    }

    // Not in the Kotlin suite: number spellings at every numeric site, the size cap on both sides of each spelling's
    // encoded length and at the real envelope cap, and refusal order around unpaired surrogates, against the JVM.
    #[test]
    fn the_jvm_oracle_corpus_matches_number_spellings_refusal_order_and_the_size_cap() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-request-parser/oracle.tsv"
        ));
        let mut count = 0;
        for row in corpus.lines().filter(|line| !line.starts_with('#')) {
            let columns: Vec<_> = row.split('\t').collect();
            let [op, max, head, pad, repeat, tail, expected] = columns[..] else {
                panic!("malformed oracle row {row:?}");
            };
            let max: i64 = max.parse().unwrap();
            let actual = if op == "mcpPreflightAbsent" {
                preflight_text(None, max)
            } else {
                let text = format!("{head}{}{tail}", pad.repeat(repeat.parse().unwrap()));
                match JsonTree::parse(&text) {
                    Ok(tree) => oracle_outcome(op, tree, max),
                    Err(_) => "unparsed".to_owned(),
                }
            };
            assert_eq!(
                actual, expected,
                "{op} max={max} {head}[{pad} x {repeat}]{tail}"
            );
            count += 1;
        }
        assert_eq!(count, 324);
    }
}
