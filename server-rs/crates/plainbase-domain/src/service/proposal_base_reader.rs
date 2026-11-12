//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ProposalBaseReader.kt`.

use crate::content::ContentRead;
use crate::page::PageId;
use crate::root::{RootName, RootedPath};
use crate::service::RootStoreError;

/// The LIVE read seam `ProposalService` needs - all derivable from the published `PageIndex` snapshot + the per-root
/// `ContentStore`s the read facade already holds. The implementation lives with the facades (Kotlin's
/// `IndexProposalBaseReader`). Reads only: propose-time base-hash validation + drift + the create-collision flag; it
/// performs NO content-tree write.
///
/// The flags it derives ([`ProposalBaseReader::occupied`], and the hash compare the service runs over
/// [`ProposalBaseReader::current_bytes`]) read the PUBLISHED snapshot, NOT on-disk truth under the apply monitor - so
/// `base_drifted` is a NON-AUTHORITATIVE pre-apply triage datum. The apply over on-disk truth is the real gate; a benign
/// TOCTOU disagreement is acceptable.
///
/// Every target is a [`RootedPath`] - a rooted PAIR, never a loose `(root, path)` - so an untrusted root can never be
/// smuggled in beside a path that does not belong to it. Every call is reached from a SNAPSHOT-derived target with
/// exactly ONE exception (`recover_applying_row`'s CREATE arm, whose path comes from a durable ROW rather than the
/// snapshot), and that one consults the row's root status and shared proposal eligibility before it reads.
pub trait ProposalBaseReader: Send + Sync {
    /// The published content-file path of `page_id` **within `root`** - an edit proposal's live target - or `None` when
    /// that root publishes no page with that id.
    ///
    /// Scoped to the proposal's OWN root, deliberately (per-root identity). A page id is a durable identity but NOT a
    /// durable location, and it does not even name ONE root: the SAME frontmatter `id:` may live in several roots at
    /// once (a legal cross-root duplicate), each root holding its OWN page under it. So an unscoped bare-id resolve is
    /// AMBIGUOUS and could silently walk a proposal off the root it was filed, gated and reviewed against and onto a
    /// stranger's file: the approve writes there, the rebase re-pins `base_hash` there, `base_drifted` reports on it.
    /// With two checkouts of one repo (the case that makes duplicate ids ROUTINE) the bytes are identical, so the CAS
    /// does not even catch it.
    ///
    /// Root-scoping keeps the one resolution that IS wanted - an in-root move (the file was renamed on disk; the id
    /// travels with its frontmatter) still applies - and turns the cross-root case into an honest `None`, which every
    /// consumer already handles as "the target is gone".
    fn path_of(&self, root: &RootName, page_id: PageId) -> Option<RootedPath>;

    /// The target's CURRENT source bytes, CLASSIFIED - the base-hash / drift source.
    ///
    /// A [`ContentRead`] and not an optional byte vector, because THREE of this port's four consumers turn a bare `None`
    /// into a durable rewrite or a wire lie: `recover_applying_row` would stamp an APPLYING row back to PENDING,
    /// `rebase` would stamp its row terminally FAILED (`rebase_target_gone` - foreclosing the recovery that restoring
    /// the root would give), and `propose_edit` would tell an agent its base moved when the truth is that the disk is
    /// unmounted. A downed root and a deleted page are byte-identical as a `None`; they are not the same answer, and
    /// here the difference is durable.
    // hazard 11: Kotlin's implementation throws whatever `AbsenceClassifier.read` throws (IndexProposalBaseReader.kt:48).
    // No ProposalService caller catches it: ProposalService.kt:96 (proposeEdit), :296 (rebase) and :538 (baseDrifted,
    // under list/get) let it reach the guarded facade's catch-all 500, and :421 runs inside `recoverApplyingRow`, whose
    // throw replaces the apply failure at :260-261 or aborts the boot reconcile (Application.kt:508, :527).
    fn current_bytes(&self, target: &RootedPath) -> Result<ContentRead, RootStoreError>;

    /// True iff a content FILE (page OR asset) currently occupies `target` in the published snapshot - the
    /// create-collision flag.
    fn occupied(&self, target: &RootedPath) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite. `ProposalService` holds the port as a trait object.
    #[test]
    fn the_port_is_object_safe() {
        let port: Option<&dyn ProposalBaseReader> = None;
        assert!(port.is_none());
    }
}
