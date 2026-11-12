//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionWriter.kt`.
//!
//! Only `ReliedOn` and `DiscussionRefusal` so far; `DiscussionWriter` and the rest of the file are a later unit.

use crate::principal::SubjectKey;
use crate::root::RootName;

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
