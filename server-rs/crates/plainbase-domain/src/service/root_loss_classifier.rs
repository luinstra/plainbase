//! Port of `server/src/main/kotlin/com/plainbase/domain/service/RootLossClassifier.kt`.
//!
//! Only `RootLossCandidate` and its impls so far; `RootLossClassifier` (`mark_if_gone`, `guarding`) is a later unit.

use crate::history::HistoryError;
use crate::service::RootStoreError;

/// Whether a failed call against a root's backend may mean the root went away, so the classifier re-probes the root
/// before answering (RootLossClassifier.kt:63-69).
///
/// **Which failures are even candidates** is derived from what a ROOTED call can collaborate with, never from a blanket
/// catch (which is exactly what would launder a bug into "the disk is gone"):
///  - the content store's filesystem surface raises an IO error;
///  - every history call is `git -C <workTree>`, so a work tree that vanished exits non-zero and raises a
///    `HistoryCommandException` (the port's own type, which is WHY it lives in the domain).
///
/// A store call that has ALREADY classified itself (the store's own mark-then-fail) arrives as `RootUnavailable` and
/// is not a candidate: it is marked, and there is nothing left to decide.
pub trait RootLossCandidate {
    fn is_root_loss_candidate(&self) -> bool;
}

impl RootLossCandidate for RootStoreError {
    fn is_root_loss_candidate(&self) -> bool {
        matches!(self, Self::Io(_))
    }
}

impl RootLossCandidate for HistoryError {
    fn is_root_loss_candidate(&self) -> bool {
        matches!(self, Self::Command(_) | Self::Io(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::HistoryCommandException;
    use crate::root::{RootName, UnavailableCause};
    use crate::service::RootUnavailable;

    // Not in the Kotlin suite.
    #[test]
    fn a_root_store_failure_is_a_candidate_only_when_it_is_io() {
        let unavailable = RootStoreError::Unavailable(RootUnavailable {
            root: RootName::PRIMARY,
            reason: UnavailableCause::Vanished,
        });
        assert!(!unavailable.is_root_loss_candidate());
        assert!(RootStoreError::Io(std::io::Error::other("EIO")).is_root_loss_candidate());
        assert!(!RootStoreError::Other("parser bug".into()).is_root_loss_candidate());
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_history_failure_is_a_candidate_when_it_is_a_command_failure_or_io() {
        let command = HistoryError::Command(HistoryCommandException::new("git exited 128"));
        assert!(command.is_root_loss_candidate());
        assert!(HistoryError::Io(std::io::Error::other("EIO")).is_root_loss_candidate());
        assert!(!HistoryError::Other("startup gate refused".into()).is_root_loss_candidate());
    }
}
