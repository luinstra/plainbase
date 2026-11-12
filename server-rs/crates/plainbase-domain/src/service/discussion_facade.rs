//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionFacade.kt`.

use crate::discussion::{CommentId, DiscussionId, SelectionRequest};
use crate::page::PageId;
use crate::principal::Principal;
use crate::root::RootName;
use crate::service::{DiscussionWriteOutcome, ServiceError};

/// The anchor a discussion starts on, or a comment is reattached to. Kotlin's sealed interface: `Page` anchors the whole
/// page, `Quote` a selection on it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiscussionAnchorRequest {
    Page { content_hash: String },
    Quote(Quote),
}

impl DiscussionAnchorRequest {
    /// Kotlin's `contentHash`, which both variants carry.
    pub fn content_hash(&self) -> &str {
        match self {
            Self::Page { content_hash } => content_hash,
            Self::Quote(quote) => &quote.content_hash,
        }
    }
}

/// Kotlin's `DiscussionAnchorRequest.Quote`. The reattach and preview signatures name it as a type, so it is a struct of
/// its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Quote {
    pub content_hash: String,
    pub selection: SelectionRequest,
}

/// The guarded discussion write surface. Every method runs the matching discussion policy check; an answer that is a
/// refusal travels inside [`DiscussionWriteOutcome::Refused`], and a condition the edge answers differently is an `Err`.
/// The implementation (Kotlin's `GuardedDiscussionFacade`) lives with the frameworks side and is not ported yet.
pub trait DiscussionFacade: Send + Sync {
    fn start(
        &self,
        principal: &Principal,
        page_id: PageId,
        root: Option<&RootName>,
        anchor: &DiscussionAnchorRequest,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;

    fn comment(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;

    fn edit(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment_id: &CommentId,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;

    fn retract(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment_id: &CommentId,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;

    fn resolve(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;

    fn reopen(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;

    fn reattach(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        anchor: &Quote,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;

    fn purge(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment_id: &CommentId,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite: the facades are held as trait objects, so each must stay object-safe and shareable.
    #[test]
    fn the_facade_is_object_safe_and_shareable() {
        fn assert_shareable<T: ?Sized + Send + Sync>() {}
        assert_shareable::<dyn DiscussionFacade>();
        let facade: Option<&dyn DiscussionFacade> = None;
        assert!(facade.is_none());
    }
}
