//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/DiscussionDtos.kt`.
//!
//! The discussion read and write wire shapes. Each struct's declaration order is its wire key order, and `None`
//! encodes as a present `null` (the `RestJson` convention).

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionPageDto {
    pub id: Option<String>,
    pub path: Option<String>,
    pub resolution: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionActorDto {
    pub key: String,
    pub kind: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionRangeDto {
    pub byte_start: i32,
    pub byte_end: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionCandidatesDto {
    pub count: i32,
    pub items: Vec<DiscussionRangeDto>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionPlacementDto {
    pub kind: String,
    pub id: Option<String>,
    pub line: Option<i64>,
}

/// One discussion in a list. Kotlin defaults `range_content_hash` to null; every construction states it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionItemDto {
    pub id: String,
    pub page: DiscussionPageDto,
    pub status: Option<String>,
    pub state: String,
    pub reason: Option<String>,
    pub range: Option<DiscussionRangeDto>,
    pub candidates: Option<DiscussionCandidatesDto>,
    pub placement: Option<DiscussionPlacementDto>,
    pub quote: Option<String>,
    pub comment_count: i32,
    pub starter: Option<DiscussionActorDto>,
    pub created: Option<String>,
    pub updated: Option<String>,
    pub range_content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionListDto {
    pub discussions: Vec<DiscussionItemDto>,
    pub next: Option<String>,
    pub discussions_available: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionCommentDto {
    pub id: String,
    pub author: DiscussionActorDto,
    pub created: String,
    pub edited_at: Option<String>,
    pub retracted: bool,
    pub html: String,
    pub markdown: String,
}

/// One discussion's detail. `discussion` is Kotlin's free-form `JsonObject`: the encoded list item plus the anchor and
/// other detail-only keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscussionDetailDto {
    // Order matters: clients see the keys in insertion order, which the `preserve_order` feature keeps.
    // The projection holds only strings, integers, booleans and nulls; a double would need `kotlin_double_text`.
    pub discussion: Option<Map<String, Value>>,
    pub comments: Vec<DiscussionCommentDto>,
    pub next: Option<String>,
    pub discussions_available: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionPreviewDto {
    pub content_hash: String,
    pub byte_start: i64,
    pub byte_end: i64,
    pub selection: String,
    pub quote_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscussionMutationDto {
    pub id: String,
    pub comment_id: Option<String>,
    pub commit: Option<String>,
}
