//! Guarded discussion operations shared by REST and MCP adapters.

use plainbase_domain::discussion::{CommentId, DiscussionId};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{DiscussionFacade, Quote, ServiceError};

use crate::{DiscussionDetailDto, DiscussionListDto, DiscussionPreviewDto};

/// The guarded discussion surface shared by transport adapters.
///
/// A read refusal is `ServiceError::DiscussionRefused`. REST and MCP translate it into their public discussion error responses.
pub trait DiscussionTransportFacade: DiscussionFacade {
    fn page_list(
        &self,
        principal: &Principal,
        page_id: PageId,
        pin: Option<&RootName>,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<DiscussionListDto, ServiceError>;

    fn root_list(
        &self,
        principal: &Principal,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
        state: Option<&str>,
    ) -> Result<DiscussionListDto, ServiceError>;

    fn detail(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        pin: Option<&RootName>,
        after: Option<&CommentId>,
        limit: i32,
    ) -> Result<DiscussionDetailDto, ServiceError>;

    fn preview(
        &self,
        principal: &Principal,
        page_id: PageId,
        pin: Option<&RootName>,
        request: &Quote,
    ) -> Result<DiscussionPreviewDto, ServiceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Transport adapters share the facade as a trait object.
    #[test]
    fn the_facade_is_object_safe_and_shareable() {
        fn assert_shareable<T: ?Sized + Send + Sync>() {}
        assert_shareable::<dyn DiscussionTransportFacade>();
        let facade: Option<&dyn DiscussionTransportFacade> = None;
        assert!(facade.is_none());
    }
}
