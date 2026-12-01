//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootConvergence.kt`.

use std::sync::Arc;

use arc_swap::ArcSwap;
use indexmap::IndexSet;

use crate::root::RootName;

/// Which roots' watchers cannot see their WHOLE tree right now - the CONVERGENCE holder, and deliberately not a
/// second [`RootAvailability`](crate::root::RootAvailability).
///
/// "I cannot watch all of this tree" is not "this root is gone". The inotify watch limit is a host-wide kernel
/// resource and a `chmod 000` subdirectory is fixed in place; both leave a root that exists, reads correctly and
/// serves every byte it is asked for. Answering them with availability - which is sticky until a restart that
/// would only re-register, re-fail and re-mark - would turn a slow-convergence condition into a permanent,
/// restart-proof 503 for a healthy root. So this holder is the OTHER half of the pair: NOT sticky, NOT a 503, and
/// it flips back the moment a retry re-registers the tree (the watcher retries in place, and schedules a full
/// converging pass meanwhile, so an edit under an unwatched subtree lands late rather than never).
///
/// Same immutable-snapshot publication as `RootAvailability` (a compare-and-set reference: one holder, whole
/// snapshots). Readers stay lock-free through `ArcSwap`, as with Kotlin's `AtomicReference`.
#[derive(Default, Debug)]
pub struct RootConvergence {
    // Kotlin `AtomicReference<Set<RootName>>`. `load` is a volatile read and `compareAndSet` an identity
    // CAS, so a reader sees a whole set and every record that completed before the read. `ArcSwap` preserves this.
    // Kotlin's `Set + root` and `Set - root` build a `LinkedHashSet`, so the set iterates in the order roots
    // were first recorded partial. `IndexSet` keeps that order.
    holder: ArcSwap<IndexSet<RootName>>,
}

impl RootConvergence {
    pub fn new() -> Self {
        RootConvergence::default()
    }

    /// The roots whose watch coverage is currently PARTIAL - a complete, consistent snapshot.
    pub fn degraded(&self) -> Arc<IndexSet<RootName>> {
        self.holder.load_full()
    }

    /// Whether `root`'s tree is fully watched (the health wire's per-root flag).
    pub fn is_whole(&self, root: &RootName) -> bool {
        !self.degraded().contains(root)
    }

    /// Records `root`'s current coverage, in either direction - idempotent, and never sticky.
    pub fn record(&self, root: &RootName, whole: bool) {
        loop {
            let current = self.degraded();
            let mut next = IndexSet::clone(&current);
            if whole {
                // `shift_remove`, because Kotlin's `Set - root` keeps the other roots in order.
                next.shift_remove(root);
            } else {
                next.insert(root.clone());
            }
            // Kotlin `next == current` is set equality, order-free, as `IndexSet`'s `==` is: an unchanged set
            // publishes nothing.
            if next == *current {
                return;
            }
            if self.compare_and_set(&current, Arc::new(next)) {
                return;
            }
        }
    }

    /// Kotlin `holder.compareAndSet(expectedValue, newValue)`: publishes `next` only if `expected` is still the
    /// published set.
    fn compare_and_set(
        &self,
        expected: &Arc<IndexSet<RootName>>,
        next: Arc<IndexSet<RootName>>,
    ) -> bool {
        // Kotlin's `compareAndSet` compares references (`===`), never `equals`.
        Arc::ptr_eq(&self.holder.compare_and_swap(expected, next), expected)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    fn name(raw: &str) -> RootName {
        RootName::require(raw).unwrap()
    }

    fn values(set: &IndexSet<RootName>) -> Vec<String> {
        set.iter().map(|root| root.value().to_owned()).collect()
    }

    #[test]
    fn concurrent_publication_reads_only_complete_published_values() {
        let convergence = RootConvergence::new();
        let snapshots: Vec<_> = (0..8)
            .map(|i| {
                Arc::new(IndexSet::from([
                    name(&format!("root{i}")),
                    name(&format!("peer{i}")),
                ]))
            })
            .collect();
        assert!(convergence.compare_and_set(&convergence.degraded(), snapshots[0].clone()));
        let start = Barrier::new(snapshots.len());
        std::thread::scope(|scope| {
            for next in &snapshots {
                let (convergence, snapshots, start) = (&convergence, &snapshots, &start);
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..128 {
                        while !convergence.compare_and_set(&convergence.degraded(), next.clone()) {}
                        let read = convergence.degraded();
                        assert!(snapshots.iter().any(|value| Arc::ptr_eq(value, &read)));
                        assert_eq!(read.len(), 2);
                    }
                });
            }
        });
        assert!(
            snapshots
                .iter()
                .any(|value| Arc::ptr_eq(value, &convergence.degraded()))
        );
    }

    #[test]
    fn compare_and_set_requires_pointer_identity_even_for_equal_sets() {
        let convergence = RootConvergence::new();
        let current = convergence.degraded();
        let equal = Arc::new(IndexSet::clone(&current));
        assert!(!convergence.compare_and_set(&equal, Arc::new(IndexSet::from([name("extra")]))));
        assert!(Arc::ptr_eq(&current, &convergence.degraded()));
    }

    #[test]
    fn compare_and_set_refuses_a_stale_expected_snapshot() {
        let roots: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root/cas-roots.txt"
        ))
        .lines()
        .map(name)
        .collect();
        assert_eq!(roots.len(), 2);
        let convergence = RootConvergence::new();
        let stale = convergence.degraded();
        convergence.record(&roots[0], false);
        let current = convergence.degraded();
        let replacement = Arc::new(IndexSet::from([roots[1].clone()]));
        assert!(!convergence.compare_and_set(&stale, replacement));
        assert!(Arc::ptr_eq(&current, &convergence.degraded()));
    }

    #[test]
    fn every_root_is_whole_until_recorded_partial() {
        let convergence = RootConvergence::new();
        assert!(convergence.degraded().is_empty());
        assert!(convergence.is_whole(&RootName::PRIMARY));
    }

    #[test]
    fn record_flips_coverage_both_ways_and_is_never_sticky() {
        let convergence = RootConvergence::new();
        let docs = RootName::PRIMARY;

        convergence.record(&docs, false);
        assert!(!convergence.is_whole(&docs));
        assert_eq!(values(&convergence.degraded()), ["docs"]);

        convergence.record(&docs, true);
        assert!(convergence.is_whole(&docs));
        assert!(convergence.degraded().is_empty());

        convergence.record(&docs, false);
        assert!(!convergence.is_whole(&docs));
    }

    #[test]
    fn a_record_that_changes_nothing_publishes_nothing() {
        let convergence = RootConvergence::new();
        let docs = RootName::PRIMARY;
        let empty = convergence.degraded();
        convergence.record(&docs, true);
        assert!(Arc::ptr_eq(&empty, &convergence.degraded()));

        convergence.record(&docs, false);
        let partial = convergence.degraded();
        assert!(!Arc::ptr_eq(&empty, &partial));
        convergence.record(&docs, false);
        assert!(Arc::ptr_eq(&partial, &convergence.degraded()));

        convergence.record(&name("extra"), false);
        assert_eq!(values(&partial), ["docs"], "a published set never changes");
    }

    #[test]
    fn degraded_keeps_first_recorded_order_when_a_middle_root_recovers() {
        let convergence = RootConvergence::new();
        // Four roots, not three: moving the last root into the gap would leave three in the same order.
        for raw in ["alpha", "beta", "gamma", "delta"] {
            convergence.record(&name(raw), false);
        }
        convergence.record(&name("beta"), true);
        assert_eq!(values(&convergence.degraded()), ["alpha", "gamma", "delta"]);

        convergence.record(&name("beta"), false);
        assert_eq!(
            values(&convergence.degraded()),
            ["alpha", "gamma", "delta", "beta"]
        );
    }

    #[test]
    fn concurrent_records_of_distinct_roots_are_never_lost() {
        // A store that skipped the compare would drop records here, but only on some interleavings, so the race is
        // repeated; correct code passes every round.
        const THREADS: usize = 8;
        let roots: Vec<RootName> = (0..THREADS).map(|i| name(&format!("root{i}"))).collect();
        let race = |convergence: &RootConvergence, whole: bool| {
            let start = Barrier::new(THREADS);
            std::thread::scope(|scope| {
                for root in &roots {
                    let start = &start;
                    scope.spawn(move || {
                        start.wait();
                        convergence.record(root, whole);
                    });
                }
            });
        };
        for _ in 0..200 {
            let convergence = RootConvergence::new();
            race(&convergence, false);
            assert_eq!(convergence.degraded().len(), THREADS);
            race(&convergence, true);
            assert!(convergence.degraded().is_empty());
        }
    }

    #[test]
    fn the_holder_is_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RootConvergence>();
    }
}
