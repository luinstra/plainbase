use plainbase_domain::principal::{
    ApproveGrant, CreateGrant, DiscussionGrant, EditGrant, ManageGrant,
};
use plainbase_domain::service::{DiscussionAction, GrantMint, ReliedOn};

fn main() {
    EditGrant::new();
    CreateGrant::new();
    ManageGrant::new();
    ApproveGrant::new();
    DiscussionGrant::new(None, DiscussionAction::Start, ReliedOn::default(), false);

    <GrantMint as Default>::default();
    <EditGrant as Default>::default();
    <CreateGrant as Default>::default();
    <ManageGrant as Default>::default();
    <ApproveGrant as Default>::default();
    <DiscussionGrant as Default>::default();
}
