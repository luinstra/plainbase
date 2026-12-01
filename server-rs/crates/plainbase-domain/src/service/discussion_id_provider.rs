//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionIdProvider.kt`.

use crate::discussion::{CommentId, DiscussionId};

pub trait DiscussionIdProvider: Send + Sync {
    fn next_discussion(&self) -> DiscussionId;
    fn next_comment(&self) -> CommentId;
}
