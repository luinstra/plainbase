//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionWriter.kt`.
//!
//! Only `DiscussionRefusal` so far; `DiscussionWriter` and the rest of the file are a later unit.

use crate::root::RootName;

/// A refused discussion request: the HTTP `status`, the wire `code`, and the authorized roots a client may retry
/// under. Kotlin defaults `candidateRoots` to empty; callers here pass it explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionRefusal {
    pub status: i32,
    pub code: String,
    pub candidate_roots: Vec<RootName>,
}
