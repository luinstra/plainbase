//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootAvailability.kt`.

use std::fmt;
use std::sync::Arc;

use arc_swap::ArcSwap;
use indexmap::IndexMap;
use time::OffsetDateTime;

use crate::compat;
use crate::root::RootName;

/// WHY a root is not serving - a FIXED, enumerable vocabulary, because it reaches the
/// UNAUTHENTICATED health wire. Free-text detail (paths, exception messages) belongs in the LOG at the
/// mark site, never here.
///
/// Four causes are HOLDER-recorded ([`UnavailableCause::MissingAtBoot`], [`UnavailableCause::Vanished`],
/// [`UnavailableCause::WatcherFailed`], [`UnavailableCause::CorpusMissing`]); [`UnavailableCause::Detached`] is
/// REGISTRY-derived and is never stored in [`RootAvailability`], whose invariant is that only REGISTERED roots ever get
/// an entry. A detached root has no store to probe and no availability status to consult - it is recognized by its
/// absence from the registry (`PageRootResolver::status_of`) and carried on the wire through this same vocabulary,
/// because the operator action differs: a vanished root wants its disk back; a detached root wants its name back in
/// `roots {}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnavailableCause {
    /// The root's path was already missing/unreadable when serve() probed it - it was never scanned this process.
    MissingAtBoot,

    /// The root's path disappeared (or became unreadable) mid-run - a rebuild probe, or a write's probe, caught it.
    Vanished,

    /// The root's file watcher died unexpectedly, so its changes would silently stop converging.
    WatcherFailed,

    /// The root's tree is THERE and reads as EMPTY, while durable rows say it holds pages - and nothing this
    /// process has seen says the corpus was ever there to be deleted (the corpus-loss tripwire,
    /// `IndexBuilder`). A volume that is not mounted, a bind mount the container runtime created as an empty
    /// directory, a tree not yet restored: the root is not a corpus, so it is refused delete authority and
    /// serves 503 rather than 404-ing a corpus that still exists everywhere but here.
    CorpusMissing,

    /// WIRE-ONLY: the root's name is gone from `roots {}` but durable rows still name it.
    Detached,
}

impl UnavailableCause {
    /// Declaration order, as Kotlin `UnavailableCause.entries`.
    pub const ENTRIES: [UnavailableCause; 5] = [
        UnavailableCause::MissingAtBoot,
        UnavailableCause::Vanished,
        UnavailableCause::WatcherFailed,
        UnavailableCause::CorpusMissing,
        UnavailableCause::Detached,
    ];

    /// The Kotlin enum name. The health wire and the 503 messages send it lowercased, so it is a wire spelling.
    pub const fn name(self) -> &'static str {
        match self {
            UnavailableCause::MissingAtBoot => "MISSING_AT_BOOT",
            UnavailableCause::Vanished => "VANISHED",
            UnavailableCause::WatcherFailed => "WATCHER_FAILED",
            UnavailableCause::CorpusMissing => "CORPUS_MISSING",
            UnavailableCause::Detached => "DETACHED",
        }
    }
}

/// Kotlin `toString`, which for an enum is its name.
impl fmt::Display for UnavailableCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One root's unavailability: WHY, and SINCE when (the health wire's `reason`; `since` is for the operator).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Unavailable {
    pub cause: UnavailableCause,
    pub since: OffsetDateTime,
}

/// An immutable availability snapshot. Identity is the memo key, so this type has neither `PartialEq` nor
/// `Clone`: two equal-valued snapshots are still two publications. Compare two of them with `Arc::ptr_eq`.
///
/// [`Snapshot::is_available`] is meaningful ONLY for a REGISTERED root: the holder tracks only roots that were
/// MARKED, and a root the registry never heard of (a DETACHED name read back off a durable row) was
/// never probed, so it has no entry and this answers a vacuous `true`. Every row-sourced root name
/// must therefore go through `PageRootResolver::status_of`, which checks DETACHED first - never through
/// here.
// Kotlin `Snapshot` is a plain class, so its `==` is identity. Deriving `PartialEq` here would make
// `==` compare values, which no Kotlin caller does; identity callers use `Arc::ptr_eq` on `RootAvailability::current`.
#[derive(Debug)]
pub struct Snapshot {
    // Kotlin `Map + pair` keeps insertion order (a singleton map, then a `LinkedHashMap`), so entries
    // iterate in the order the marks landed.
    // `IndexMap` keeps that order; its keys reach `RetirementRepository.applyProofs` through `unavailableNow`.
    unavailable: IndexMap<RootName, Unavailable>,
}

impl Snapshot {
    pub fn new(unavailable: IndexMap<RootName, Unavailable>) -> Self {
        Snapshot { unavailable }
    }

    /// Kotlin `Snapshot.unavailable`: every marked root, in the order the marks landed.
    pub fn unavailable(&self) -> &IndexMap<RootName, Unavailable> {
        &self.unavailable
    }

    pub fn is_available(&self, root: &RootName) -> bool {
        !self.unavailable.contains_key(root)
    }
}

/// Runtime AVAILABILITY of the configured roots - the mutable companion the immutable
/// [`RootRegistry`](crate::root::RootRegistry) deliberately excludes (`RootRegistry` KDoc). One holder, one
/// immutable published [`Snapshot`] behind a compare-and-set reference (the `IndexBuilder` house pattern), so every
/// reader observes a complete, consistent map, old or new, never torn.
///
/// Kotlin publishes through an `AtomicReference` (never `@Volatile`, never j.u.c); `ArcSwap` keeps readers lock-free.
///
/// **Monotonic and sticky-until-restart**: a root is marked at most ONCE - the first
/// writer's [`UnavailableCause`] wins - and NEVER flips back. A root whose path REAPPEARS mid-run stays
/// Unavailable and is never rescanned until a restart, because a vanished root's scan and identity state
/// cannot be trusted afterwards. Recovery is an operator restart, and the health/503 surfaces say so.
///
/// Publishing immutable snapshot OBJECTS (rather than mutating a concurrent set) is load-bearing: the
/// tree JSON memo keys on `(pageIndex, availabilitySnapshot)` identity, so a watcher-failure flip that
/// publishes no page snapshot still invalidates the cached `available: true`.
pub struct RootAvailability {
    clock: Arc<dyn compat::Clock>,
    // Kotlin `AtomicReference<Snapshot>`. `load` is a volatile read and `compareAndSet` an identity CAS,
    // so a reader sees a whole snapshot and every mark that completed before the read. `ArcSwap` preserves this.
    holder: ArcSwap<Snapshot>,
}

impl std::fmt::Debug for RootAvailability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootAvailability").finish_non_exhaustive()
    }
}

impl RootAvailability {
    pub fn new(clock: Arc<dyn compat::Clock>) -> Self {
        RootAvailability {
            clock,
            holder: ArcSwap::from_pointee(Snapshot::new(IndexMap::new())),
        }
    }

    /// The published snapshot - always complete and consistent.
    ///
    /// Two calls with no mark between them return the same `Arc` (the memo key); a mark always publishes a new one.
    pub fn current(&self) -> Arc<Snapshot> {
        self.holder.load_full()
    }

    /// Marks `root` unavailable with `cause`, idempotently: an already-marked root keeps its FIRST cause
    /// (monotonic - a VANISHED root whose watcher then dies is still, and only, VANISHED). Called from
    /// the serve() gate loop, the rebuild probe, the watcher failure callback, and the store's
    /// mark-then-throw guard.
    ///
    /// **A MARK IS FOREVER, AND SOMETHING ELSE'S SAFETY LEANS ON THAT. Read this before adding a way to CLEAR one.**
    ///
    /// A mark does not revoke any freshness token. A revoke transaction on this loss path would take the BEGIN IMMEDIATE
    /// write lock in front of request and write threads and burn the busy budget, so safety stays in the late read of
    /// `RetirementRepository::apply_proofs`'s `unavailableNow` inside its transaction.
    /// That late read catches a mark that lands after evidence is gathered even though neither freshness stamp moves. It
    /// works only because marks are MONOTONIC and STICKY-until-restart: a late read is guaranteed to see every mark that
    /// landed since the pass began gathering evidence.
    ///
    /// If marks could be cleared during recovery, a root that is lost and recovers WITHIN one
    /// pass becomes invisible again: the late read sees no mark, a bindless on-disk restore moves no `binding_epoch`, and
    /// the mark moved no `observation_id`. That is the exact durable-loss shape the `unavailableNow` gate exists to close,
    /// reborn, and it reaps a page whose file is back on disk plus its `dirty_page` recovery row - real user content.
    ///
    /// So whoever builds recovery must FIRST make availability transitions DURABLE (a per-root event/generation counter
    /// the apply compares), not merely re-publishable in this in-memory snapshot. Removing stickiness without that is a
    /// silent regression no existing gate can see.
    pub fn mark_unavailable(&self, root: &RootName, cause: UnavailableCause) {
        loop {
            let current = self.current();
            if current.unavailable.contains_key(root) {
                return; // first writer's cause wins; no flip-back
            }
            let mut unavailable = current.unavailable.clone();
            // The clock is read on every attempt, as Kotlin reads it inside its CAS loop, and before
            // `compare_and_set`, so `since` is the instant of the attempt that published.
            unavailable.insert(
                root.clone(),
                Unavailable {
                    cause,
                    since: self.clock.now(),
                },
            );
            if self.compare_and_set(&current, Arc::new(Snapshot::new(unavailable))) {
                return;
            }
        }
    }

    /// Kotlin `holder.compareAndSet(expectedValue, newValue)`: publishes `next` only if `expected` is still the
    /// published snapshot.
    fn compare_and_set(&self, expected: &Arc<Snapshot>, next: Arc<Snapshot>) -> bool {
        // Kotlin's `compareAndSet` compares references (`===`), never `equals`.
        Arc::ptr_eq(&self.holder.compare_and_swap(expected, next), expected)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Barrier, OnceLock, Weak};

    use super::*;

    /// A clock that answers one second later on every call, so a test can tell which call stamped a mark and
    /// how many calls were made.
    struct SteppingClock {
        calls: AtomicI64,
    }

    impl SteppingClock {
        fn new() -> Arc<Self> {
            Arc::new(SteppingClock {
                calls: AtomicI64::new(0),
            })
        }

        fn instant(call: i64) -> OffsetDateTime {
            OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(call)
        }

        fn calls(&self) -> i64 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl compat::Clock for SteppingClock {
        fn now(&self) -> OffsetDateTime {
            Self::instant(self.calls.fetch_add(1, Ordering::SeqCst) + 1)
        }
    }

    /// A stepping clock whose first reading marks `other` through the same holder, so the mark that read it
    /// loses its compare-and-set once, on one thread, and must retry.
    struct InterleavingClock {
        steps: Arc<SteppingClock>,
        holder: OnceLock<Weak<RootAvailability>>,
        other: RootName,
    }

    impl compat::Clock for InterleavingClock {
        fn now(&self) -> OffsetDateTime {
            let now = self.steps.now();
            if now == SteppingClock::instant(1) {
                let availability = self.holder.get().and_then(Weak::upgrade).unwrap();
                availability.mark_unavailable(&self.other, UnavailableCause::Vanished);
            }
            now
        }
    }

    fn name(raw: &str) -> RootName {
        RootName::require(raw).unwrap()
    }

    #[test]
    fn concurrent_publication_reads_only_complete_published_values() {
        let availability = RootAvailability::new(SteppingClock::new());
        let snapshots: Vec<_> = (0..8)
            .map(|i| {
                Arc::new(Snapshot::new(IndexMap::from([
                    (
                        name("alpha"),
                        Unavailable {
                            cause: UnavailableCause::Vanished,
                            since: SteppingClock::instant(i),
                        },
                    ),
                    (
                        name("beta"),
                        Unavailable {
                            cause: UnavailableCause::WatcherFailed,
                            since: SteppingClock::instant(i),
                        },
                    ),
                ])))
            })
            .collect();
        assert!(availability.compare_and_set(&availability.current(), snapshots[0].clone()));
        let start = Barrier::new(snapshots.len());
        std::thread::scope(|scope| {
            for next in &snapshots {
                let (availability, snapshots, start) = (&availability, &snapshots, &start);
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..128 {
                        while !availability.compare_and_set(&availability.current(), next.clone()) {
                        }
                        let read = availability.current();
                        assert!(snapshots.iter().any(|value| Arc::ptr_eq(value, &read)));
                        assert_eq!(read.unavailable().len(), 2);
                        assert_eq!(
                            read.unavailable()[&name("alpha")].since,
                            read.unavailable()[&name("beta")].since
                        );
                    }
                });
            }
        });
        assert!(
            snapshots
                .iter()
                .any(|value| Arc::ptr_eq(value, &availability.current()))
        );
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
        let availability = RootAvailability::new(SteppingClock::new());
        let stale = availability.current();
        availability.mark_unavailable(&roots[0], UnavailableCause::Vanished);
        let current = availability.current();
        let replacement = Arc::new(Snapshot::new(IndexMap::from([(
            roots[1].clone(),
            Unavailable {
                cause: UnavailableCause::WatcherFailed,
                since: SteppingClock::instant(2),
            },
        )])));
        assert!(!availability.compare_and_set(&stale, replacement));
        assert!(Arc::ptr_eq(&current, &availability.current()));
    }

    #[test]
    fn a_mark_that_loses_the_compare_and_set_retries_and_reads_the_clock_again() {
        let (other, extra) = (name("other"), name("extra"));
        let clock = Arc::new(InterleavingClock {
            steps: SteppingClock::new(),
            holder: OnceLock::new(),
            other: other.clone(),
        });
        let availability = Arc::new(RootAvailability::new(clock.clone()));
        clock.holder.set(Arc::downgrade(&availability)).unwrap();

        // Clock call 1 is this mark's first attempt and publishes `other` (call 2) before this attempt can; the
        // compare-and-set then fails, and the retry reads call 3. The nested mark must remain reentrant.
        availability.mark_unavailable(&extra, UnavailableCause::WatcherFailed);

        let snapshot = availability.current();
        let entries: Vec<(&str, &Unavailable)> = snapshot
            .unavailable()
            .iter()
            .map(|(root, down)| (root.value(), down))
            .collect();
        assert_eq!(
            entries,
            [
                (
                    "other",
                    &Unavailable {
                        cause: UnavailableCause::Vanished,
                        since: SteppingClock::instant(2),
                    }
                ),
                (
                    "extra",
                    &Unavailable {
                        cause: UnavailableCause::WatcherFailed,
                        since: SteppingClock::instant(3),
                    }
                ),
            ]
        );
        assert_eq!(clock.steps.calls(), 3);
    }

    #[test]
    fn a_root_is_available_until_marked_even_one_the_registry_never_heard_of() {
        let availability = RootAvailability::new(SteppingClock::new());
        let snapshot = availability.current();
        assert!(snapshot.unavailable().is_empty());
        assert!(snapshot.is_available(&RootName::PRIMARY));
        assert!(snapshot.is_available(&name("never-registered")));
    }

    #[test]
    fn a_mark_records_its_cause_and_the_clock_instant() {
        let clock = SteppingClock::new();
        let availability = RootAvailability::new(clock.clone());
        availability.mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);

        let snapshot = availability.current();
        assert!(!snapshot.is_available(&RootName::PRIMARY));
        assert_eq!(
            snapshot.unavailable().get(&RootName::PRIMARY),
            Some(&Unavailable {
                cause: UnavailableCause::Vanished,
                since: SteppingClock::instant(1),
            })
        );
        assert_eq!(clock.calls(), 1);
    }

    #[test]
    fn the_first_cause_wins_and_a_mark_never_flips_back() {
        let clock = SteppingClock::new();
        let availability = RootAvailability::new(clock.clone());
        let extra = name("extra");
        availability.mark_unavailable(&extra, UnavailableCause::Vanished);
        let marked = availability.current();

        availability.mark_unavailable(&extra, UnavailableCause::WatcherFailed);
        availability.mark_unavailable(&extra, UnavailableCause::CorpusMissing);

        let after = availability.current();
        assert_eq!(
            after.unavailable().get(&extra),
            Some(&Unavailable {
                cause: UnavailableCause::Vanished,
                since: SteppingClock::instant(1),
            })
        );
        assert!(
            Arc::ptr_eq(&marked, &after),
            "a repeat mark publishes nothing"
        );
        assert_eq!(clock.calls(), 1, "a repeat mark never reads the clock");
    }

    #[test]
    fn each_mark_publishes_a_new_snapshot_and_leaves_earlier_ones_unchanged() {
        let availability = RootAvailability::new(SteppingClock::new());
        let before = availability.current();
        assert!(
            Arc::ptr_eq(&before, &availability.current()),
            "no mark, same snapshot"
        );

        availability.mark_unavailable(&RootName::PRIMARY, UnavailableCause::MissingAtBoot);

        let after = availability.current();
        assert!(!Arc::ptr_eq(&before, &after));
        assert!(before.is_available(&RootName::PRIMARY));
        assert!(!after.is_available(&RootName::PRIMARY));
        assert!(Arc::ptr_eq(&after, &availability.current()));
    }

    #[test]
    fn marks_iterate_in_the_order_they_landed() {
        let availability = RootAvailability::new(SteppingClock::new());
        for raw in ["zeta", "alpha", "docs", "mid"] {
            availability.mark_unavailable(&name(raw), UnavailableCause::Vanished);
        }
        let order: Vec<String> = availability
            .current()
            .unavailable()
            .keys()
            .map(|root| root.value().to_owned())
            .collect();
        assert_eq!(order, ["zeta", "alpha", "docs", "mid"]);
    }

    #[test]
    fn concurrent_marks_of_distinct_roots_are_never_lost() {
        // A store that skipped the compare would drop marks here, but only on some interleavings, so the race is
        // repeated; correct code passes every round.
        const THREADS: usize = 8;
        let roots: Vec<RootName> = (0..THREADS).map(|i| name(&format!("root{i}"))).collect();
        for _ in 0..200 {
            let availability = RootAvailability::new(SteppingClock::new());
            let start = Barrier::new(THREADS);
            std::thread::scope(|scope| {
                for root in &roots {
                    let (availability, start) = (&availability, &start);
                    scope.spawn(move || {
                        start.wait();
                        availability.mark_unavailable(root, UnavailableCause::Vanished);
                    });
                }
            });
            let snapshot = availability.current();
            assert_eq!(snapshot.unavailable().len(), THREADS);
            assert!(roots.iter().all(|root| !snapshot.is_available(root)));
        }
    }

    #[test]
    fn concurrent_marks_of_one_root_keep_exactly_one_cause() {
        const CAUSES: [UnavailableCause; 4] = [
            UnavailableCause::MissingAtBoot,
            UnavailableCause::Vanished,
            UnavailableCause::WatcherFailed,
            UnavailableCause::CorpusMissing,
        ];
        let extra = name("extra");
        for _ in 0..200 {
            let availability = RootAvailability::new(SteppingClock::new());
            let start = Barrier::new(CAUSES.len());
            let observed: Vec<Unavailable> = std::thread::scope(|scope| {
                let workers: Vec<_> = CAUSES
                    .iter()
                    .map(|&cause| {
                        let (availability, start, extra) = (&availability, &start, &extra);
                        scope.spawn(move || {
                            start.wait();
                            availability.mark_unavailable(extra, cause);
                            availability.current().unavailable()[extra].clone()
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| worker.join().unwrap())
                    .collect()
            });
            let snapshot = availability.current();
            assert_eq!(snapshot.unavailable().len(), 1);
            let settled = &snapshot.unavailable()[&extra];
            assert!(
                observed.iter().all(|seen| seen == settled),
                "every thread that returned from its mark saw the one first cause: {observed:?} vs {settled:?}"
            );
        }
    }

    #[test]
    fn cause_names_are_the_kotlin_constants() {
        assert_eq!(UnavailableCause::MissingAtBoot.name(), "MISSING_AT_BOOT");
        assert_eq!(UnavailableCause::Vanished.name(), "VANISHED");
        assert_eq!(UnavailableCause::WatcherFailed.name(), "WATCHER_FAILED");
        assert_eq!(UnavailableCause::CorpusMissing.name(), "CORPUS_MISSING");
        assert_eq!(UnavailableCause::Detached.name(), "DETACHED");
    }

    // Names and order are the compiled Kotlin `UnavailableCause.entries`, with each constant's `toString()`.
    #[test]
    fn cause_entries_and_display_are_the_kotlin_constants_in_declaration_order() {
        let shown: Vec<String> = UnavailableCause::ENTRIES
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            shown,
            [
                "MISSING_AT_BOOT",
                "VANISHED",
                "WATCHER_FAILED",
                "CORPUS_MISSING",
                "DETACHED",
            ]
        );
    }

    #[test]
    fn the_holder_is_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RootAvailability>();
        assert_send_sync::<Arc<Snapshot>>();
    }
}
