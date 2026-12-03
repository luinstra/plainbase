//! The source of fresh discussion and comment ids.

use crate::discussion::{CommentId, DiscussionId};

pub trait DiscussionIdProvider: Send + Sync {
    fn next_discussion(&self) -> DiscussionId;
    fn next_comment(&self) -> CommentId;
}
