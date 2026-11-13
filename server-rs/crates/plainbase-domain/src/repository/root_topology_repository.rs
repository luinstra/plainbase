//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/RootTopologyRepository.kt`.

use crate::repository::StoreError;
use crate::root::{AtRisk, BindingStatus, RootBinding, RootName, RootTopology};

/// The DURABLE binding latch (`root_topology`): where each root points, whether that is believed, and what a rebind
/// put at risk.
///
/// **Durable is the whole point.** The wrong-bucket wipe survives a restart, so the thing that stops it has to as
/// well: an in-memory latch would limbo the rows on the first poll, record the binding, and then (one restart or one
/// poll later) see the binding as "unchanged" and reap the corpus. The fix would have rebuilt the bug two polls later,
/// which is exactly what an earlier draft of this design did.
pub trait RootTopologyRepository: Send + Sync {
    /// `root`'s latch row, or `None` only when no row exists. A malformed at-risk snapshot becomes
    /// `AtRisk::Unreadable`, preserving the binding and status. Only stored TRUSTED maps to Trusted; every other status
    /// is Unresolved.
    fn topology(&self, root: &RootName) -> Result<Option<RootTopology>, StoreError>;

    /// Records where `root` now points, and returns the row now in force.
    ///
    /// First sight (none to X) or **ANY change** latches [`BindingStatus::Unresolved`], snapshots [`AtRisk`] from the
    /// root's durable bindings AT THAT MOMENT, and REVOKES the root's observation token (a rebind invalidates every
    /// proof minted against the tree we used to be looking at). An UNCHANGED binding is left exactly as it is, status
    /// included, which is what lets a TRUSTED root stay trusted across restarts.
    /// The snapshot includes all live bindings, including unmaterialized ones; revocation preserves `binding_epoch`.
    /// An unchanged row's stored binding, status and snapshot remain untouched; the return decodes status and snapshot
    /// conservatively as [`topology`](Self::topology) does.
    // The store does all of this in its own transaction (SqlDelightRootTopologyRepository.kt:52). It joins no unit of
    // work: from inside a transaction body it is the store's same-thread `Err`.
    fn observe_binding(
        &self,
        root: &RootName,
        binding: &RootBinding,
    ) -> Result<RootTopology, StoreError>;

    /// Promotes `root` to TRUSTED, preserving binding and at-risk snapshot; an unknown root is a no-op. Called ONLY by
    /// the latch, and only once its at-risk set is witnessed by identity.
    fn trust(&self, root: &RootName) -> Result<(), StoreError>;
}

/// A latch with no durable table behind it: it records nothing, so it can promote nothing, so it grants nothing.
///
/// The default for the constructions that hold no app DB (the `plainbase root` boot gate, the terse test builders).
/// Not a stub: "no durable latch, no absence authority" is the correct answer for a graph that may not open the
/// database, and this value simply cannot be talked out of it.
#[derive(Debug)]
pub struct NoTopology;

impl RootTopologyRepository for NoTopology {
    fn topology(&self, _: &RootName) -> Result<Option<RootTopology>, StoreError> {
        Ok(None)
    }

    fn observe_binding(
        &self,
        root: &RootName,
        binding: &RootBinding,
    ) -> Result<RootTopology, StoreError> {
        Ok(RootTopology {
            root: root.clone(),
            binding: binding.clone(),
            status: BindingStatus::Unresolved,
            at_risk: AtRisk::Unreadable,
        })
    }

    fn trust(&self, _: &RootName) -> Result<(), StoreError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_topology_records_nothing_and_never_trusts() {
        let latch: &dyn RootTopologyRepository = &NoTopology;
        let root = RootName::PRIMARY;
        let binding = RootBinding::new("/srv/handbook");
        let unresolved = RootTopology {
            root: root.clone(),
            binding: binding.clone(),
            status: BindingStatus::Unresolved,
            at_risk: AtRisk::Unreadable,
        };
        assert_eq!(latch.observe_binding(&root, &binding).unwrap(), unresolved);
        latch.trust(&root).unwrap();
        assert_eq!(latch.topology(&root).unwrap(), None);
        assert_eq!(latch.observe_binding(&root, &binding).unwrap(), unresolved);
    }
}
