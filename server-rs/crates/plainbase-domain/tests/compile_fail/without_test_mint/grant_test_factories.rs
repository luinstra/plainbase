use plainbase_domain::principal;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{DiscussionAction, GrantMint};

fn main() {
    let _edit = principal::grant_for_tests();
    let _create = principal::create_grant_for_tests();
    let _manage = principal::manage_grant_for_tests();
    let _approve = principal::approve_grant_for_tests();
    let _discussion = principal::discussion_grant_for_tests(
        RootName::PRIMARY,
        DiscussionAction::Start,
        Default::default(),
    );
    let _mint = GrantMint::for_tests();
}
