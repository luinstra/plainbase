//! Port of `server/src/main/kotlin/com/plainbase/domain/service/WriteClass.kt`.

use crate::root::RootName;
use crate::service::Action;

/// WHICH kind of write a gate is being asked to authorize (ADR-0011 D6). The [`Action`] mapping is not one-to-one -
/// [`WriteClass::PageEdit`] and [`WriteClass::AssetWrite`] are both EDIT-action writes - so the CLASS is what a per-root
/// policy can discriminate on, and the facade passes the class it means. The discussion gate selects
/// [`WriteClass::Discussion`] or [`WriteClass::DiscussionPurge`] and uses [`WriteClass::gated_by_editable`] before
/// checking the local-only backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriteClass {
    /// A save into an existing page (`PUT /pages/{id}`, an apply's edit write, an edit proposal).
    PageEdit,
    /// A new page (`POST /pages`, an apply's create write, a create proposal).
    PageCreate,
    /// An asset upload into a page's folder - an EDIT of the page it belongs to.
    AssetWrite,
    /// Non-purge discussion mutation.
    Discussion,
    /// Raw comment purge, with the same editable-root requirement.
    DiscussionPurge,
}

impl WriteClass {
    pub const fn action(self) -> Action {
        match self {
            WriteClass::PageEdit | WriteClass::AssetWrite => Action::Edit,
            WriteClass::PageCreate => Action::Create,
            WriteClass::Discussion => Action::Discuss,
            WriteClass::DiscussionPurge => Action::Purge,
        }
    }

    pub const fn gated_by_editable(self) -> bool {
        match self {
            WriteClass::PageEdit
            | WriteClass::PageCreate
            | WriteClass::AssetWrite
            | WriteClass::Discussion
            | WriteClass::DiscussionPurge => true,
        }
    }
}

/// The target of an authorization decision, qualified by the root that owns it - and the ONE formatting rule for a
/// rooted audit/`check_read` resource string ([`RootedResource::audit`]: `{root}:{resource}`).
///
/// `root` is `None` exactly when NO REGISTERED root owns the target: an unknown page id, or an id bound only under a
/// DETACHED root (ADR-0011 D15). Those still gate-and-audit BEFORE their 404 - a pre-gate 404 would turn the write
/// surface into an existence oracle for anonymous callers - so the `None` arm's audit string is deliberately the BARE
/// resource, byte-identical to the unknown-id audit row written before roots qualified it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootedResource {
    pub root: Option<RootName>,
    pub resource: String,
}

impl RootedResource {
    /// The audit row's `resource` column: `{root}:{resource}`, or the bare resource when no root owns the target.
    pub fn audit(&self) -> String {
        match &self.root {
            Some(root) => format!("{}:{}", root.value(), self.resource),
            None => self.resource.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite. Expected values from WriteClass.kt:18-45.
    #[test]
    fn each_write_class_names_its_action_and_every_one_is_gated_by_editable() {
        let classes = [
            (WriteClass::PageEdit, Action::Edit),
            (WriteClass::PageCreate, Action::Create),
            (WriteClass::AssetWrite, Action::Edit),
            (WriteClass::Discussion, Action::Discuss),
            (WriteClass::DiscussionPurge, Action::Purge),
        ];
        for (class, action) in classes {
            assert_eq!(class.action(), action, "{class:?}");
            assert!(class.gated_by_editable(), "{class:?}");
        }
    }

    // Not in the Kotlin suite. Expected strings from the WriteClass.kt:59 template; RootPolicyAuthzMatrixTest's "10/15"
    // pins both arms end to end through the REST harness.
    #[test]
    fn a_rooted_resource_audits_as_root_colon_resource_and_an_unrooted_one_as_the_bare_resource() {
        let rooted = RootedResource {
            root: Some(RootName::require("notes").unwrap()),
            resource: "discussion/d/comment".to_owned(),
        };
        assert_eq!(rooted.audit(), "notes:discussion/d/comment");
        let bare = RootedResource {
            root: None,
            resource: "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a".to_owned(),
        };
        assert_eq!(bare.audit(), "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a");
    }
}
