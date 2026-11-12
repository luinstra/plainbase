//! Port of `server/src/main/kotlin/com/plainbase/domain/service/AbsenceClassifier.kt`.
//!
//! Only `AbsenceUnverified` so far; `AbsenceClassifier` itself is a later unit.

use std::error::Error;
use std::fmt;

use crate::root::{RootName, RootedPath};

/// **The bytes are not there, and we cannot prove they are gone** - the `ContentRead::AbsenceUnknown` carrier, and
/// the twin of [`RootUnavailable`](crate::service::RootUnavailable) for the case where the ROOT is perfectly healthy
/// and one PAGE is in doubt.
///
/// Mapped in the same two places `RootUnavailable` is (the `guarded {}` funnel and the MCP catch funnels) to **503
/// `absence_unverified` + `Retry-After`** - and it is a DISTINCT code, deliberately. Reporting a limbo page as
/// `root_unavailable` would be a second lie on top of the first: the disk is fine, the other pages of that root are
/// serving normally, and an operator sent to remount a healthy volume is an operator sent to fix nothing.
///
/// It also self-heals on its own, which `root_unavailable` never does: the page is witnessed again, it drops out of
/// limbo, and no code runs. Hence the SHORT retry window.
///
/// `subject` is the page id or the rooted path the caller was asking about - a message, never a decision.
// hazard 11: Kotlin throws this from AbsenceClassifier.kt:100, WritePipeline.kt:129, ProposalService.kt:104 and :306,
// AdoptionPass.kt:426, GuardedDiscussionFacade.kt:147, :185 and :250, and GuardedMutatingFacade.kt:538.
// RouteSupport.kt:411 answers 503 `absence_unverified`, PlainbaseMcpServer.kt:350 maps it to `unverifiedResult`, and
// DiscussionReads.kt:507 rethrows it.
#[derive(Debug, Clone)]
pub struct AbsenceUnverified {
    pub root: RootName,
    pub subject: String,
}

impl AbsenceUnverified {
    /// Kotlin's secondary constructor: the subject is the rooted path's tree path.
    pub fn at(target: &RootedPath) -> Self {
        Self {
            root: target.root.clone(),
            subject: target.path.value(),
        }
    }
}

impl fmt::Display for AbsenceUnverified {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the absence of '{}' in root '{}' is UNVERIFIED: the durable index still binds it, and the store cannot \
             produce its bytes. It is neither present nor proven deleted - do not treat it as gone.",
            self.subject,
            self.root.value()
        )
    }
}

impl Error for AbsenceUnverified {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::TreePath;

    // Not in the Kotlin suite. Expected text from the AbsenceClassifier.kt:121-122 template.
    #[test]
    fn the_message_names_the_subject_and_the_root() {
        let by_id = AbsenceUnverified {
            root: RootName::PRIMARY,
            subject: "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01".to_owned(),
        };
        assert_eq!(
            by_id.to_string(),
            "the absence of '0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01' in root 'docs' is UNVERIFIED: the durable index \
             still binds it, and the store cannot produce its bytes. It is neither present nor proven deleted - do \
             not treat it as gone."
        );
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_rooted_path_gives_its_root_and_its_tree_path() {
        let target = RootedPath {
            root: RootName::require("notes").unwrap(),
            path: TreePath::require("guide/intro.md").unwrap(),
        };
        let absence = AbsenceUnverified::at(&target);
        assert_eq!(absence.root, target.root);
        assert_eq!(absence.subject, "guide/intro.md");
    }
}
