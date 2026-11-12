//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootBinding.kt`.

use indexmap::IndexSet;

use crate::root::{BindingRef, RootName};

/// **WHERE a root's content actually lives** - the local path, or the `endpoint|bucket|prefix` of its bucket. ONE
/// mechanism, both backends (C3), because the hole it closes is the same hole on both.
///
/// A root's NAME is not its identity: `handbook` can point at `/srv/handbook` today and at `/tmp/decoy` tomorrow, and
/// the durable rows of the first would silently attach to the second. That is the bind-mount attack arriving through
/// the CONFIG FILE rather than the mount table, and its object-mode twin is the one that eats corpora: a wrong bucket
/// name, a wrong prefix, or credentials scoped to a different EMPTY bucket produce a **successful empty LIST** - a
/// readable, complete, entirely authoritative view of the WRONG UNIVERSE.
///
/// So the binding is recorded, and a CHANGE to it is treated as what it is: a claim that this root is now somewhere
/// else, which nothing has yet verified. See [`BindingStatus`] and `BindingLatch`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootBinding(String);

impl RootBinding {
    pub fn new(value: impl Into<String>) -> Self {
        RootBinding(value.into())
    }

    pub fn value(&self) -> &str {
        &self.0
    }
}

/// Do we know that the tree behind a root's [`RootBinding`] is the one its durable rows describe?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingStatus {
    /// **A binding nothing has verified**: first sight, or one that CHANGED. Its rows are not deleted, not displaced,
    /// and not believed - the root serves what it can and proves nothing, across polls AND restarts (which is why this
    /// is a DURABLE status and not a process flag: an earlier draft persisted only the current binding, so poll 1
    /// limboed the rows while recording the binding, and poll 2 saw the binding as "unchanged" and reaped the corpus).
    Unresolved,

    /// The tree behind this binding has been WITNESSED BY IDENTITY to be the one the durable rows describe (or an
    /// operator said so). Only now may a complete LIST of it prove a page gone.
    Trusted,
}

impl BindingStatus {
    /// Kotlin `name`: the constant as declared, which the topology table stores at rest.
    pub fn name(self) -> &'static str {
        match self {
            BindingStatus::Unresolved => "UNRESOLVED",
            BindingStatus::Trusted => "TRUSTED",
        }
    }
}

/// The at-risk snapshot: the bindings that existed **at the moment a root's binding last changed** - the set a new
/// binding must witness before anything it says about absence is worth anything.
///
/// Snapshotting it AT THE CHANGE is what makes it unfakeable. Evaluating "every pre-existing row" LIVE would be
/// vacuously true on an empty root, so a wrong binding could trust itself against an empty universe; and no amount of
/// content CREATED AFTERWARDS can satisfy a snapshot taken before it existed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtRisk {
    /// Exactly these bindings were at risk. An **EMPTY** one is trivially satisfied, and that is SAFE rather than a
    /// loophole: a proof authorizes only RETIREMENTS, and there is nothing to retire. A wrong binding on a root with
    /// no durable rows produces an EMPTY site, not a LOST one - the real corpus sits untouched in the bucket the
    /// config no longer names.
    // hazard 3: Kotlin `Set` keeps insertion order; `BindingLatch.protects` hands this set out and
    // BindingLatch.kt:140 iterates it, so it is an IndexSet. Its equality ignores order, as Kotlin's does.
    Bindings { refs: IndexSet<BindingRef> },

    /// The snapshot did not decode. It is not empty and it is not knowable, so **nothing can satisfy it**: the root
    /// stays [`BindingStatus::Unresolved`] and reaps nothing until an operator reconciles. Corruption fails CLOSED, like
    /// everything else here.
    Unreadable,
}

/// One root's durable latch row: where it points, whether that is believed, and what a rebind put at risk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootTopology {
    pub root: RootName,
    pub binding: RootBinding,
    pub status: BindingStatus,
    pub at_risk: AtRisk,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_status_names_are_the_kotlin_constants_stored_at_rest() {
        assert_eq!(BindingStatus::Unresolved.name(), "UNRESOLVED");
        assert_eq!(BindingStatus::Trusted.name(), "TRUSTED");
    }
}
