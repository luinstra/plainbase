use plainbase_domain::principal::{
    ApproveGrant, CreateGrant, DiscussionGrant, EditGrant, ManageGrant,
};
use plainbase_domain::service::DiscussionAction;

fn main() {
    let _edit = EditGrant { _private: () };
    let _create = CreateGrant { _private: () };
    let _manage = ManageGrant { _private: () };
    let _approve = ApproveGrant { _private: () };
    let _discussion = DiscussionGrant {
        root: None,
        action: DiscussionAction::Start,
        relied_on: Default::default(),
        ownership_required: false,
    };
}
