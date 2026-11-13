//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/DiscussionTransportFacade.kt`.

use plainbase_domain::discussion::{CommentId, DiscussionId};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{DiscussionFacade, Quote, ServiceError};

use crate::{DiscussionDetailDto, DiscussionListDto, DiscussionPreviewDto};

/// The guarded discussion surface shared by transport adapters.
///
/// A read refusal is `ServiceError::DiscussionRefused`, where Kotlin throws the protocol type `DiscussionReadRefused`;
/// the REST and MCP funnels answer it as Kotlin's catch arms do.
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

    // Not in the Kotlin suite: transport adapters hold the facade as a trait object, so it must stay object-safe and
    // shareable.
    #[test]
    fn the_facade_is_object_safe_and_shareable() {
        fn assert_shareable<T: ?Sized + Send + Sync>() {}
        assert_shareable::<dyn DiscussionTransportFacade>();
        let facade: Option<&dyn DiscussionTransportFacade> = None;
        assert!(facade.is_none());
    }
}
