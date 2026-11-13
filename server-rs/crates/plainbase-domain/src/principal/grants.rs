//! Port of `server/src/main/kotlin/com/plainbase/domain/principal/Grants.kt`.
//!
//! Unforgeable typed authorization grants, the compile-time floor. A mutating domain operation (the write pipeline's
//! `write` and `create`, `ContentStore::write_asset_exclusive`, the gated `IndexBuilder::rebuild_managed`, the proposal
//! status transitions `ProposalService::propose_edit`, `propose_create` and `reject`) takes one of these as a leading
//! parameter, so a bypassed `PolicyService` check is a compile error even if someone injects the raw mutator. Most grants
//! carry no payload; [`DiscussionGrant`] carries the rooted action and the relied-on identity facts.
//!
//! Unforgeability: every grant has a private field, so a struct literal outside this file does not compile, and every
//! constructor takes a [`GrantMint`], which only `service::policy_service` can build. Kotlin's grants are plain classes,
//! never data classes, because `copy()` would reopen forgery; here no grant derives `Clone` (or anything but
//! `Debug`, as `Supersession` in `repository/id_map_repository.rs` derives nothing for the same reason: a plain class
//! compared by identity). The `*_for_tests` factories are the one deliberate test seam, compiled only for this crate's
//! tests and under the `test-mint` feature.

use crate::root::RootName;
use crate::service::{DiscussionAction, GrantMint, ReliedOn};

/// Witness that `PolicyService::check_edit` allowed an edit.
#[derive(Debug)]
pub struct EditGrant {
    _private: (),
}

impl EditGrant {
    pub fn new(_mint: &GrantMint) -> EditGrant {
        EditGrant { _private: () }
    }
}

/// Witness that `PolicyService::check_create` allowed a page create.
#[derive(Debug)]
pub struct CreateGrant {
    _private: (),
}

impl CreateGrant {
    pub fn new(_mint: &GrantMint) -> CreateGrant {
        CreateGrant { _private: () }
    }
}

/// Witness that `PolicyService::check_manage` allowed a rescan or reindex.
#[derive(Debug)]
pub struct ManageGrant {
    _private: (),
}

impl ManageGrant {
    pub fn new(_mint: &GrantMint) -> ManageGrant {
        ManageGrant { _private: () }
    }
}

/// Gates the proposal STATUS TRANSITION (approve/reject), NOT a content-tree write (that is the [`EditGrant`]).
#[derive(Debug)]
pub struct ApproveGrant {
    _private: (),
}

impl ApproveGrant {
    pub fn new(_mint: &GrantMint) -> ApproveGrant {
        ApproveGrant { _private: () }
    }
}

/// Witness that the discussion gate allowed `action` under `root`, with the identity facts its ownership check
/// relied on. The fields are private, with readers, so the facts cannot be rewritten after the gate set them.
#[derive(Debug)]
pub struct DiscussionGrant {
    root: Option<RootName>,
    action: DiscussionAction,
    relied_on: ReliedOn,
    ownership_required: bool,
}

impl DiscussionGrant {
    pub fn new(
        _mint: &GrantMint,
        root: Option<RootName>,
        action: DiscussionAction,
        relied_on: ReliedOn,
        ownership_required: bool,
    ) -> DiscussionGrant {
        DiscussionGrant {
            root,
            action,
            relied_on,
            ownership_required,
        }
    }

    pub fn root(&self) -> Option<&RootName> {
        self.root.as_ref()
    }

    pub fn action(&self) -> DiscussionAction {
        self.action
    }

    pub fn relied_on(&self) -> &ReliedOn {
        &self.relied_on
    }

    pub fn ownership_required(&self) -> bool {
        self.ownership_required
    }
}

/// TEST-ONLY grant mint, compiled only for tests or the `test-mint` feature, which no release build may enable.
#[cfg(any(test, feature = "test-mint"))]
pub fn grant_for_tests() -> EditGrant {
    EditGrant::new(&GrantMint::for_tests())
}

#[cfg(any(test, feature = "test-mint"))]
pub fn create_grant_for_tests() -> CreateGrant {
    CreateGrant::new(&GrantMint::for_tests())
}

#[cfg(any(test, feature = "test-mint"))]
pub fn manage_grant_for_tests() -> ManageGrant {
    ManageGrant::new(&GrantMint::for_tests())
}

#[cfg(any(test, feature = "test-mint"))]
pub fn approve_grant_for_tests() -> ApproveGrant {
    ApproveGrant::new(&GrantMint::for_tests())
}

/// Kotlin defaults `reliedOn` to `ReliedOn()`; pass [`ReliedOn::default`] for that.
#[cfg(any(test, feature = "test-mint"))]
pub fn discussion_grant_for_tests(
    root: RootName,
    action: DiscussionAction,
    relied_on: ReliedOn,
) -> DiscussionGrant {
    DiscussionGrant::new(
        &GrantMint::for_tests(),
        Some(root),
        action,
        relied_on,
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::principal::SubjectKey;

    // Not in the Kotlin suite. Grants.kt:53-54: the test grant is rooted and never requires ownership.
    #[test]
    fn the_discussion_test_factory_roots_the_grant_and_requires_no_ownership() {
        let notes = RootName::require("notes").unwrap();
        let relied_on = ReliedOn {
            author: Some(SubjectKey::new("builtin", "u1").unwrap()),
            starter: None,
        };
        let grant =
            discussion_grant_for_tests(notes.clone(), DiscussionAction::Edit, relied_on.clone());
        assert_eq!(grant.root(), Some(&notes));
        assert_eq!(grant.action(), DiscussionAction::Edit);
        assert_eq!(grant.relied_on(), &relied_on);
        assert!(!grant.ownership_required());
    }

    // Not in the Kotlin suite. The gate passes a null root for an unowned target and may require ownership
    // (PolicyService.kt:123); the readers return exactly what it passed.
    #[test]
    fn a_minted_discussion_grant_keeps_the_facts_the_gate_gave_it() {
        let grant = DiscussionGrant::new(
            &GrantMint::for_tests(),
            None,
            DiscussionAction::Purge,
            ReliedOn::default(),
            true,
        );
        assert_eq!(grant.root(), None);
        assert_eq!(grant.action(), DiscussionAction::Purge);
        assert_eq!(grant.relied_on(), &ReliedOn::default());
        assert!(grant.ownership_required());
    }

    // Not in the Kotlin suite. The four payload-free factories each build their grant through the mint.
    #[test]
    fn the_payload_free_test_factories_build_their_grants() {
        let _: EditGrant = grant_for_tests();
        let _: CreateGrant = create_grant_for_tests();
        let _: ManageGrant = manage_grant_for_tests();
        let _: ApproveGrant = approve_grant_for_tests();
    }
}
