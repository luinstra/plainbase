//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootLimbo.kt`.

use std::sync::Arc;

use arc_swap::ArcSwap;
use indexmap::{IndexMap, IndexSet};

use crate::page::PageId;
use crate::root::{BindingRef, RootName};

/// The durable rows this pass could NOT account for: `limbo(root) = durableRows(root) - witnessed - retired`.
///
/// A row whose page the pass did not witness, and which no [`AbsenceProof`](crate::root::AbsenceProof) covers, is
/// neither present nor deleted - it is UNKNOWN, and the honest answer to a read for it is "come back later", never
/// "it's gone". Per ROW, never per root: today's tripwire 503s a whole root including the pages it is holding in its hand.
///
/// **Limbo is DERIVED, never stored.** A persisted limbo flag would be another snapshot from T used at T+n -
/// the exact class of fact this redesign exists to abolish - and it would need its own invalidation. Deriving
/// it every pass makes **"limbo self-heals on reappearance"** true BY CONSTRUCTION: the page comes back, it
/// lands in `witnessed`, it drops out of the next derivation, and no code runs.
///
/// Same immutable-snapshot publication as `RootConvergence` / `RootAvailability` (Kotlin: an `AtomicReference`, no
/// `@Volatile`, no j.u.c; here an `ArcSwap`). It is a WHOLE-VALUE swap rather than a CAS loop because limbo
/// is re-derived wholesale by the serialized rebuild - there is one writer and nothing to merge, so a compare-and-set
/// would be ceremony around a fact that is already atomic. Readers stay lock-free and always see a complete,
/// internally consistent set.
#[derive(Debug, Default)]
pub struct RootLimbo {
    // hazard 12: Kotlin publishes through an `AtomicReference` with plain `load` and `store`, so its readers never
    // block. `ArcSwap` publishes the whole map with the same load/store ordering.
    // hazard 13: nothing compares snapshots by identity, in Kotlin or here.
    // hazard 3: Kotlin `Map` and `Set` keep insertion order and `current` hands the map to callers, so both are
    // Index collections. Their equality ignores order, as Kotlin's does.
    holder: ArcSwap<IndexMap<RootName, IndexSet<BindingRef>>>,
}

impl RootLimbo {
    /// The current limbo set per root - a complete, consistent snapshot (empty when every row was accounted for).
    pub fn current(&self) -> Arc<IndexMap<RootName, IndexSet<BindingRef>>> {
        self.holder.load_full()
    }

    /// Whether `root`'s `id` is in limbo: the durable row is there, the page is not, and nothing proved it gone.
    pub fn holds(&self, root: &RootName, id: PageId) -> bool {
        self.current()
            .get(root)
            .is_some_and(|refs| refs.iter().any(|binding| binding.id == id))
    }

    /// How many of `root`'s rows this pass could not account for (the `/healthz` per-root figure).
    pub fn count(&self, root: &RootName) -> usize {
        self.current().get(root).map_or(0, IndexSet::len)
    }

    /// Publishes the freshly DERIVED limbo set. Roots with nothing in limbo are absent from `limbo`, never empty entries.
    pub fn publish(&self, limbo: &IndexMap<RootName, IndexSet<BindingRef>>) {
        // hazard 3: Kotlin `filterValues` keeps the map's order; so does this filter.
        let published = limbo
            .iter()
            .filter(|(_, refs)| !refs.is_empty())
            .map(|(root, refs)| (root.clone(), refs.clone()))
            .collect();
        self.holder.store(Arc::new(published));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::TreePath;

    fn binding(path: &str, id: &str) -> BindingRef {
        BindingRef {
            path: TreePath::require(path).unwrap(),
            id: PageId::require(id).unwrap(),
        }
    }

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197b555-1111-7222-8333-444455556666";

    #[test]
    fn concurrent_publication_reads_only_complete_published_values() {
        let limbo = RootLimbo::default();
        let snapshots: Vec<_> = (0..8)
            .map(|i| {
                IndexMap::from([(
                    RootName::PRIMARY,
                    IndexSet::from([
                        binding(&format!("a{i}.md"), X),
                        binding(&format!("b{i}.md"), Y),
                    ]),
                )])
            })
            .collect();
        limbo.publish(&snapshots[0]);
        let start = std::sync::Barrier::new(snapshots.len());
        std::thread::scope(|scope| {
            for next in &snapshots {
                let (limbo, snapshots, start) = (&limbo, &snapshots, &start);
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..128 {
                        limbo.publish(next);
                        let read = limbo.current();
                        assert!(snapshots.iter().any(|value| value == read.as_ref()));
                        assert_eq!(read.len(), 1);
                        assert_eq!(read[&RootName::PRIMARY].len(), 2);
                    }
                });
            }
        });
        assert!(
            snapshots
                .iter()
                .any(|value| value == limbo.current().as_ref())
        );
    }

    #[test]
    fn publish_drops_empty_roots_and_readers_see_the_published_set() {
        let limbo = RootLimbo::default();
        let extra = RootName::require("extra").unwrap();
        assert!(limbo.current().is_empty());
        assert_eq!(limbo.count(&RootName::PRIMARY), 0);

        limbo.publish(&IndexMap::from([
            (RootName::PRIMARY, IndexSet::from([binding("a.md", X)])),
            (extra.clone(), IndexSet::new()),
        ]));

        let snapshot = limbo.current();
        assert_eq!(snapshot.keys().collect::<Vec<_>>(), [&RootName::PRIMARY]);
        assert!(limbo.holds(&RootName::PRIMARY, PageId::require(X).unwrap()));
        assert!(!limbo.holds(&RootName::PRIMARY, PageId::require(Y).unwrap()));
        assert!(!limbo.holds(&extra, PageId::require(X).unwrap()));
        assert_eq!(limbo.count(&RootName::PRIMARY), 1);
        assert_eq!(limbo.count(&extra), 0);
    }

    #[test]
    fn a_snapshot_taken_before_a_publish_is_not_changed_by_it() {
        let limbo = RootLimbo::default();
        limbo.publish(&IndexMap::from([(
            RootName::PRIMARY,
            IndexSet::from([binding("a.md", X)]),
        )]));
        let before = limbo.current();

        limbo.publish(&IndexMap::new());

        assert_eq!(before.get(&RootName::PRIMARY).map(IndexSet::len), Some(1));
        assert!(limbo.current().is_empty());
        assert!(!limbo.holds(&RootName::PRIMARY, PageId::require(X).unwrap()));
    }
}
