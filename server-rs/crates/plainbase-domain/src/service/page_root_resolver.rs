//! Port of `server/src/main/kotlin/com/plainbase/domain/service/PageRootResolver.kt`.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};

use crate::content::{ContentPathPolicy, allows_rooted_file};
use crate::kt;
use crate::page::PageId;
use crate::repository::{IdMapRepository, ProposalOperation};
use crate::root::{RetiredBinding, RootName, RootRegistry, RootedPath, Snapshot};
use crate::service::{IdResolution, ProposalGuard, ServiceError};

/// The ONE owner of the two root questions every gated surface asks: *who owns this page id?* and *is that root
/// serving?* They are the same trust boundary seen from two sides, and both need the registry, so they live together -
/// a second implementation behind a raw `IdMapRepository` or `RootRegistry` in some facade is exactly the drift this
/// service exists to prevent.
///
/// Injected into all three guarded facades (the write gates, the propose gates, the id-addressed reads and the
/// permalink) and reached by `ProposalService` through a narrow `(RootName) -> RootStatus` closure.
///
/// **[`PageRootResolver::resolve`] is id_map-FIRST, and that is the durable-authority choice.** The bare `/p/{id}` and
/// bare REST id read resolve the owning root from the DURABLE `id_map`, never from a snapshot - so an
/// [`IdResolution::One`] always names a durable claimant (the property `resolve(One).root in roots_holding_id(id)` holds
/// unconditionally), and a cross-root move in flight fails CLOSED (503, 404 or 410) rather than serving the displaced
/// root. This retires the old "the hot path never touches the DB" promise for the BARE path: every bare resolution pays
/// ONE indexed point-SELECT. The CANONICAL `/p/{root}/{id}` and `?root=`-present read paths stay snapshot-first-hot - a
/// pinned READ is coherent-stale on a hit, no durable check - so the canonical-hot property is preserved there. A
/// rooted-miss 410 also pays a `roots_holding_id` point-SELECT to find live alternate holders. That cost is limited to
/// the cold retired path because a present read returns before the tombstone arm.
/// [`PageRootResolver::status_of`] takes an availability `Snapshot` PARAMETER rather than reading the holder itself: a
/// caller threads ONE availability read through ONE decision, and a service that reached for the holder mid-decision
/// would silently mint a second read that could disagree with the first. [`PageRootResolver::resolve_pinned`] takes no
/// snapshot at all - the only status it needs is DETACHED, which is registry-derived.
///
/// **A recorded known, flagged for measurement before the bare-id fan-out widens (not a task, and deliberately not a
/// gate):** every BARE id read now pays that durable point-SELECT; outside a transaction the app database checks out a
/// connection for each statement, so the per-read cost is connection acquisition plus the indexed lookup.
// hazard 11: Kotlin lets the id map's exception escape every method, and no caller catches it by type:
// GuardedReadFacade.kt:160, :170, :301, :337, :344, GuardedMutatingFacade.kt:156, :158, :486-487,
// GuardedProposalFacade.kt:113-114, :338 and `ProposalService`'s eligibility (RestModule.kt:179) pass it on, and
// KtorServer.kt:605-614 answers the 500 and PlainbaseMcpServer.kt:346-356 `internal`. So every public method returns
// `ServiceError`, the id map's `StoreError` as `Internal`.
pub struct PageRootResolver {
    id_map: Arc<dyn IdMapRepository>,
    registry: Arc<RootRegistry>,
    // hazard 3: Kotlin's `Map` is only looked up (`allowsFile`), never iterated, so its order is unobservable.
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for PageRootResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageRootResolver").finish_non_exhaustive()
    }
}

impl PageRootResolver {
    pub fn new(
        id_map: Arc<dyn IdMapRepository>,
        registry: Arc<RootRegistry>,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    ) -> PageRootResolver {
        PageRootResolver {
            id_map,
            registry,
            policies,
        }
    }

    /// The FAIL-CLOSED resolution of `id` to its durable owning root, over the ONE [`PageRootResolver::claimants`]
    /// snapshot. [`IdResolution::One`] ONLY when exactly one REGISTERED root holds it live AND no registered root holds a
    /// tombstone for it; [`IdResolution::Ambiguous`] when 2+ registered roots hold it live, OR a live root holds it
    /// ALONGSIDE a registered tombstone (the fail-closed MIXED case); [`IdResolution::None`] when NO registered root holds
    /// it live - an unknown id, a binding under a detached root, OR a PURELY-retired id (0 live, 1+ tombstones). On
    /// `None`, only the permalink surface reads the claimants' `retired` to split 404, 410 and 300; a purely-retired id is
    /// NEVER `Ambiguous`. The property `resolve(One).root in roots_holding_id(id)` still holds unconditionally.
    pub fn resolve(&self, id: PageId) -> Result<IdResolution, ServiceError> {
        Ok(self.claimants(id)?.resolution())
    }

    /// [`IdMapRepository::claimant_state`] with BOTH lists registered-filtered and D7-ranked: the one snapshot every bare
    /// surface reads.
    pub fn claimants(&self, id: PageId) -> Result<ResolvedClaimants, ServiceError> {
        let state = self.id_map.claimant_state(id)?;
        // The registered-ranked comparator.
        // hazard 2: Kotlin `compareBy({ registry.rank(it) }, { it.value })` compares the rank as a number, then the name
        // with `String.compareTo`, which orders by UTF-16 unit. `rank` is `None` only for an unregistered name, and `None`
        // sorts first as Kotlin's `-1` did; both lists below are registered-filtered first, so it never decides. A root
        // name is an ASCII slug, so UTF-16 and byte order agree; `kt::cmp_utf16` is used anyway.
        let registry = Arc::clone(&self.registry);
        let rank: RootRank = Box::new(move |a, b| {
            registry
                .rank(a)
                .cmp(&registry.rank(b))
                .then_with(|| kt::cmp_utf16(a.value(), b.value()))
        });
        // hazard 3: Kotlin `distinct()` keeps each root's first occurrence in claimant order; `IndexSet` keeps the same.
        let mut live: Vec<RootName> = state
            .live
            .iter()
            .filter(|binding| {
                self.registry.by_name(&binding.path.root).is_some()
                    && self.allows_file(&binding.path)
            })
            .map(|binding| binding.path.root.clone())
            .collect::<IndexSet<_>>()
            .into_iter()
            .collect();
        // hazard 2: Kotlin `sortedWith` is a stable sort, as `sort_by` is.
        live.sort_by(|a, b| rank(a, b));
        // registered-filter and D7-rank the TOMBSTONES too, so the mixed union and the pure-tombstone 300 emit in rank
        // order
        let mut retired: Vec<RetiredBinding> = state
            .retired
            .into_iter()
            .filter(|binding| {
                self.registry.by_name(&binding.path.root).is_some()
                    && self.allows_file(&binding.path)
            })
            .collect();
        // hazard 2: `sortedWith(compareBy(rank) { it.path.root })`, a stable sort by each tombstone's root.
        retired.sort_by(|a, b| rank(&a.path.root, &b.path.root));
        Ok(ResolvedClaimants {
            live,
            retired,
            rank,
        })
    }

    /// True iff `root` holds a LIVE durable binding for `id`: the pinned WRITE and pinned-read-miss fresh validation.
    #[must_use = "the live-binding decision must be checked before proceeding"]
    pub fn binds_live(&self, root: &RootName, id: PageId) -> Result<bool, ServiceError> {
        Ok(self
            .id_map
            .binding_in_root(root, id)?
            .is_some_and(|binding| self.allows_file(&binding.path)))
    }

    /// The current eligible durable binding for one rooted id, or `None` when it is absent or hidden.
    #[must_use = "the eligible binding must be checked before proceeding"]
    pub fn binding_path(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RootedPath>, ServiceError> {
        Ok(self
            .id_map
            .binding_in_root(root, id)?
            .map(|binding| binding.path)
            .filter(|path| self.allows_file(path)))
    }

    /// Whether `proposal`'s stored target and current or retired edit claims are eligible for disclosure or recovery.
    /// A registered root with no claim is allowed so genuine deletion reaches the existing lifecycle outcomes; hidden
    /// live or tombstoned paths and a missing root policy fail closed. This predicate never mutates the durable row, so a
    /// detached proposal becomes visible and actionable again when its root and policy return.
    #[must_use = "proposal eligibility must be checked before disclosure or recovery"]
    pub fn proposal_eligible(&self, proposal: &ProposalGuard) -> Result<bool, ServiceError> {
        if self.registry.by_name(&proposal.root).is_none() {
            return Ok(false);
        }
        let target = RootedPath {
            root: proposal.root.clone(),
            path: proposal.target_path.clone(),
        };
        if !self.allows_file(&target) {
            return Ok(false);
        }
        if proposal.operation != ProposalOperation::Edit {
            return Ok(true);
        }
        let Some(page_id) = proposal.page_id else {
            return Ok(false);
        };
        let state = self.id_map.claimant_state(page_id)?;
        Ok(state
            .live
            .iter()
            .filter(|binding| binding.path.root == proposal.root)
            .all(|binding| self.allows_file(&binding.path))
            && state
                .retired
                .iter()
                .filter(|binding| binding.path.root == proposal.root)
                .all(|binding| self.allows_file(&binding.path)))
    }

    /// **The pinned-WRITE validation, in the SIGNATURE rather than in four call sites.** A caller-supplied `pin` is never
    /// trusted blind: it is [`IdResolution::One`] only when the registry still knows the root (not DETACHED) AND the root
    /// still holds a LIVE binding for `id`; anything else is [`IdResolution::None`], which each entry maps to its own
    /// not-found vocabulary. Fail-CLOSED is the whole point - a pin that stopped binding the id reads as gone from the
    /// pinned root rather than walking the write into whichever root now holds it (ADR-0012: several roots may hold the
    /// same id at once, so an id alone does not name a file).
    ///
    /// This exact triple used to be copy-pasted into `save`, `direct_save`, `write_asset` and `propose_edit`. It is a
    /// security-relevant rule, and a security-relevant rule in four places is a security-relevant rule that drifts.
    ///
    /// DETACHED is asked of the REGISTRY directly, and that is the whole question here: `status_of`'s DETACHED arm IS
    /// `registry.by_name(root)` missing, so an availability snapshot could never change this answer - it only obliged all
    /// four call sites to mint a holder read the pin never consulted. UNAVAILABLE is deliberately NOT the pin's business:
    /// each entry runs its own availability gate afterwards and answers the 503 there.
    pub fn resolve_pinned(&self, pin: &RootName, id: PageId) -> Result<IdResolution, ServiceError> {
        Ok(
            if self.registry.by_name(pin).is_some() && self.binds_live(pin, id)? {
                IdResolution::One { root: pin.clone() }
            } else {
                IdResolution::None
            },
        )
    }

    /// The last-known rooted path of (`root`, `id`)'s tombstone, or `None` when it was never retired there.
    #[must_use = "the retirement lookup determines whether the page is gone"]
    pub fn retirement_at(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RootedPath>, ServiceError> {
        Ok(self
            .id_map
            .retired_at(root, id)?
            .map(|binding| binding.path)
            .filter(|path| self.allows_file(path)))
    }

    #[must_use]
    fn allows_file(&self, path: &RootedPath) -> bool {
        allows_rooted_file(&self.policies, path)
    }

    /// `root`'s serving status. DETACHED is checked FIRST: the availability holder only ever tracks REGISTERED roots,
    /// so it answers a vacuous "available" for a name the registry does not know (ADR-0011 D15) - and a name read back
    /// off a durable row is exactly such a name.
    pub fn status_of(&self, root: &RootName, availability: &Snapshot) -> RootStatus {
        if self.registry.by_name(root).is_none() {
            RootStatus::Detached
        } else if !availability.is_available(root) {
            RootStatus::Unavailable
        } else {
            RootStatus::Available
        }
    }
}

/// A root's serving status. DETACHED is treated as permanently UNAVAILABLE everywhere it is consulted: the row stays as
/// it is, is never applied, never rewritten, never deleted, and re-adding the root's name revives it (ADR-0011 D2/D15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootStatus {
    Available,
    Unavailable,
    Detached,
}

/// Kotlin `toString`, which for an enum is its name; the APPLYING-row recovery logs it.
impl fmt::Display for RootStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RootStatus::Available => "AVAILABLE",
            RootStatus::Unavailable => "UNAVAILABLE",
            RootStatus::Detached => "DETACHED",
        })
    }
}

/// The registered-ranked order on root names that [`PageRootResolver::claimants`] builds.
type RootRank = Box<dyn Fn(&RootName, &RootName) -> Ordering + Send + Sync>;

/// One resolved snapshot of every claim on an id, `live` and `retired` both already registered-filtered and D7-ranked by
/// [`PageRootResolver::claimants`]. `rank` is that same comparator, threaded in so the type needs no registry of its own
/// and the two lists cannot drift out of order. [`ResolvedClaimants::resolution`] folds the two lists into an
/// [`IdResolution`]: the ONE fail-closed rule every bare surface shares.
// A plain class in Kotlin, so nothing is derived.
pub struct ResolvedClaimants {
    pub live: Vec<RootName>,
    pub retired: Vec<RetiredBinding>,
    // hazard 2: the comparator Kotlin keeps here is the one `claimants` sorted both lists with (rank, then UTF-16 name).
    rank: RootRank,
}

impl fmt::Debug for ResolvedClaimants {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedClaimants")
            .field("live", &self.live)
            .field("retired", &self.retired)
            .finish_non_exhaustive()
    }
}

impl ResolvedClaimants {
    /// The tombstoned roots in the retired list's own D7-ranked order (de-duped).
    pub fn retired_roots(&self) -> Vec<RootName> {
        // hazard 3: Kotlin `distinct()` keeps first occurrences, in the retired list's ranked order.
        self.retired
            .iter()
            .map(|binding| binding.path.root.clone())
            .collect::<IndexSet<_>>()
            .into_iter()
            .collect()
    }

    /// The last-known rooted path of `root`'s tombstone in this snapshot, or `None` when it holds none.
    #[must_use = "the retirement lookup determines whether the page is gone"]
    pub fn retirement_at(&self, root: &RootName) -> Option<&RootedPath> {
        self.retired
            .iter()
            .find(|binding| binding.path.root == *root)
            .map(|binding| &binding.path)
    }

    /// The rank-ordered de-duped union of two claimant lists: the `Ambiguous` candidate order.
    fn ranked_union(&self, roots: Vec<RootName>) -> Vec<RootName> {
        // hazard 3: `distinct()` keeps first occurrences. hazard 2: then the stable `sortedWith(rank)`.
        let mut union: Vec<RootName> = roots
            .into_iter()
            .collect::<IndexSet<_>>()
            .into_iter()
            .collect();
        union.sort_by(|a, b| (self.rank)(a, b));
        union
    }

    /// The fail-closed classification, over these two ALREADY-registered-ranked lists. The live check is FIRST, so a
    /// PURELY-retired id (0 live, 1+ tombstones) returns [`IdResolution::None`] and the surfaces split 404, 410 and 300
    /// off `retired` - it is NEVER [`IdResolution::Ambiguous`].
    pub fn resolution(&self) -> IdResolution {
        if self.live.is_empty() {
            // 0 live: unknown OR purely-retired
            IdResolution::None
        } else if !self.retired.is_empty() {
            // fail-closed MIXED
            let mut roots = self.live.clone();
            roots.extend(self.retired_roots());
            IdResolution::Ambiguous {
                candidates: self.ranked_union(roots),
                has_retired_candidate: true,
            }
        } else if self.live.len() == 1 {
            // exactly 1 live, 0 tombstones
            IdResolution::One {
                root: self.live[0].clone(),
            }
        } else {
            // 2+ live only
            IdResolution::Ambiguous {
                candidates: self.live.clone(),
                has_retired_candidate: false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! PageRootResolverResolveTest.kt: `resolve` selects id_map-FIRST, so an `IdResolution::One` ALWAYS names a durable
    //! claimant (`resolve(One).root in roots_holding_id(id)`), and the claimant COUNT is unconditional (a
    //! snapshot-present id with two durable claimants is still Ambiguous - the resolver never consults a snapshot). The
    //! fake supplies claimants allowed by the real `UNIQUE(id, root)` schema. None of these hold if `resolve`
    //! reverted to snapshot-first.

    use std::path::PathBuf;

    use time::OffsetDateTime;

    use super::*;
    use crate::content::TreePath;
    use crate::model::IdentityIssue;
    use crate::repository::{
        BindOutcome, ClaimantState, IdBinding, ProposalStatus, StoreError, Supersession,
    };
    use crate::root::{
        HistoryMode, Root, RootBackend, RootedPageId, Unavailable, UnavailableCause,
    };
    use crate::service::absence_classifier::tests::MemIdMap;

    fn root_name(name: &str) -> RootName {
        RootName::require(name).unwrap()
    }

    fn id() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()
    }

    /// AmbiguousIdMap.kt:55: the fakes hold no real path, so each live claim sits at `live/<id>.md`, materialized.
    fn live_binding(root: &RootName, id: PageId) -> IdBinding {
        IdBinding {
            path: RootedPath {
                root: root.clone(),
                path: TreePath::require(&format!("live/{}.md", id.value())).unwrap(),
            },
            id,
            materialized: true,
        }
    }

    /// AmbiguousIdMap.kt:51-52: a synthetic tombstone at a stable placeholder path.
    fn tombstone(root: &RootName, id: PageId) -> RetiredBinding {
        RetiredBinding {
            id,
            path: RootedPath {
                root: root.clone(),
                path: TreePath::require("retired/gone.md").unwrap(),
            },
            materialized: false,
            retired_at: 0,
        }
    }

    /// AmbiguousIdMap.kt (`frameworks/ktor`): an id map that, for ONE `ambiguous_id`, reports a chosen set of live and
    /// retired roots and delegates EVERYTHING else to `real`. The real adapter also permits the same id in different
    /// roots (`UNIQUE(id, root)` and root-scoped bind). `real` here is the in-memory id map; the Kotlin test wraps an
    /// empty in-memory SQLite one.
    struct AmbiguousIdMap {
        real: MemIdMap,
        ambiguous_id: PageId,
        live_roots: Vec<RootName>,
        retired_roots: Vec<RootName>,
    }

    impl AmbiguousIdMap {
        fn new(live_roots: Vec<RootName>, retired_roots: Vec<RootName>) -> AmbiguousIdMap {
            AmbiguousIdMap {
                real: MemIdMap::default(),
                ambiguous_id: id(),
                live_roots,
                retired_roots,
            }
        }
    }

    impl IdMapRepository for AmbiguousIdMap {
        fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
            self.real.find(path)
        }

        fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
            if id == self.ambiguous_id {
                Ok(self.live_roots.clone())
            } else {
                self.real.roots_holding_id(id)
            }
        }

        fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
            if id == self.ambiguous_id {
                Ok(self.retired_roots.clone())
            } else {
                self.real.retired_roots_holding_id(id)
            }
        }

        fn retired_at(
            &self,
            root: &RootName,
            id: PageId,
        ) -> Result<Option<RetiredBinding>, StoreError> {
            self.real.retired_at(root, id)
        }

        /// Kotlin `liveRoots.singleOrNull { it == root }`: a root listed twice binds nothing.
        fn binding_in_root(
            &self,
            root: &RootName,
            id: PageId,
        ) -> Result<Option<IdBinding>, StoreError> {
            if id != self.ambiguous_id {
                return self.real.binding_in_root(root, id);
            }
            let holders = self.live_roots.iter().filter(|live| *live == root).count();
            Ok((holders == 1).then(|| live_binding(root, id)))
        }

        fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
            self.real.retired_unbound_ids()
        }

        fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
            self.real.is_retired_unbound(rooted)
        }

        fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
            self.real.retired_bindings()
        }

        // The resolver reads ONE atomic claimant snapshot, so the fake poses it too: live from `live_roots`, one
        // synthetic tombstone per `retired_roots` entry.
        fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
            if id != self.ambiguous_id {
                return self.real.claimant_state(id);
            }
            Ok(ClaimantState {
                live: self
                    .live_roots
                    .iter()
                    .map(|root| live_binding(root, id))
                    .collect(),
                retired: self
                    .retired_roots
                    .iter()
                    .map(|root| tombstone(root, id))
                    .collect(),
            })
        }

        fn bind(
            &self,
            path: &RootedPath,
            id: PageId,
            materialized: bool,
            supersession: &Supersession,
        ) -> Result<BindOutcome, StoreError> {
            self.real.bind(path, id, materialized, supersession)
        }

        fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
            self.real.mark_materialized(path)
        }

        fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
            self.real.bindings()
        }

        fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
            self.real.roots()
        }

        fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
            self.real.record(issue)
        }

        fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
            self.real.issues()
        }
    }

    /// IndexHarness.kt:222 `localRoot`: an editable local root with history off. The registry never touches the path.
    fn local_root(name: &str) -> Root {
        Root {
            name: root_name(name),
            backend: RootBackend::Local {
                path: PathBuf::from(format!("/roots/{name}")),
            },
            editable: true,
            history: HistoryMode::Off,
            display_name: None,
            includes: None,
            excludes: Vec::new(),
            folder_labels: IndexMap::new(),
            discussions_enabled: true,
        }
    }

    fn registry(names: &[&str]) -> Arc<RootRegistry> {
        Arc::new(RootRegistry::of(names.iter().map(|name| local_root(name)).collect()).unwrap())
    }

    /// ContentPolicyTestConstructors.kt:12-13: the allow-all policy for every registered root.
    fn allow_all(registry: &RootRegistry) -> IndexMap<RootName, Arc<ContentPathPolicy>> {
        registry
            .roots()
            .iter()
            .map(|root| (root.name.clone(), ContentPathPolicy::all()))
            .collect()
    }

    /// PageRootResolverResolveTest's `withResolver`: `docs`, `notes` and `extra` registered in that order, over the
    /// decorator posing `live_roots` for the test id.
    fn with_resolver(live_roots: Vec<RootName>) -> PageRootResolver {
        let registry = registry(&["docs", "notes", "extra"]);
        let policies = allow_all(&registry);
        PageRootResolver::new(
            Arc::new(AmbiguousIdMap::new(live_roots, Vec::new())),
            registry,
            policies,
        )
    }

    #[test]
    fn one_always_names_a_durable_claimant_resolve_one_root_in_roots_holding_id_id() {
        for live in [
            vec![RootName::PRIMARY],
            vec![root_name("notes")],
            vec![root_name("extra")],
        ] {
            let resolver = with_resolver(live.clone());
            let IdResolution::One { root } = resolver.resolve(id()).unwrap() else {
                panic!("expected One for {live:?}");
            };
            // == root in roots_holding_id(id)
            assert!(resolver.binds_live(&root, id()).unwrap());
            assert_eq!(root, live[0]);
        }
    }

    #[test]
    fn no_claimant_none() {
        assert_eq!(
            with_resolver(Vec::new()).resolve(id()).unwrap(),
            IdResolution::None
        );
    }

    #[test]
    fn count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot()
     {
        // docs and notes both hold it, as UNIQUE(id, root) permits. Snapshot presence is irrelevant: the resolver
        // reads only the durable claimants.
        let resolution = with_resolver(vec![root_name("notes"), RootName::PRIMARY])
            .resolve(id())
            .unwrap();
        let IdResolution::Ambiguous { candidates, .. } = resolution else {
            panic!("expected Ambiguous, got {resolution:?}");
        };
        // docs outranks notes (D7)
        assert_eq!(candidates, vec![RootName::PRIMARY, root_name("notes")]);
    }

    #[test]
    fn an_unregistered_claimant_is_filtered_out_detached_root() {
        // the claimant list names a root not in the registry, so None (a binding under a detached root).
        assert_eq!(
            with_resolver(vec![root_name("ghost")])
                .resolve(id())
                .unwrap(),
            IdResolution::None
        );
    }

    // ---- resolve_pinned: the pinned-WRITE validation the four mutating entries share ----

    #[test]
    fn resolve_pinned_a_detached_pin_is_none_even_when_it_durably_binds_the_id() {
        // holds the binding, but the registry has never heard of it
        let ghost = root_name("ghost");
        assert_eq!(
            with_resolver(vec![ghost.clone()])
                .resolve_pinned(&ghost, id())
                .unwrap(),
            IdResolution::None
        );
    }

    #[test]
    fn resolve_pinned_a_registered_pin_that_holds_no_live_binding_is_none_fail_closed_never_a_re_resolve()
     {
        // `notes` is the durable claimant; pinning docs must NOT walk the write into notes - it reads as gone.
        assert_eq!(
            with_resolver(vec![root_name("notes")])
                .resolve_pinned(&RootName::PRIMARY, id())
                .unwrap(),
            IdResolution::None
        );
    }

    #[test]
    fn resolve_pinned_a_registered_pin_holding_a_live_binding_is_one_pin() {
        let extra = root_name("extra");
        assert_eq!(
            with_resolver(vec![extra.clone()])
                .resolve_pinned(&extra, id())
                .unwrap(),
            IdResolution::One { root: extra }
        );
    }

    // There used to be a Kotlin test posing an UNAVAILABLE snapshot and asserting the pin still resolved One. It is
    // gone because `resolve_pinned` no longer TAKES a snapshot: "UNAVAILABLE is not the pin's business" is a fact about
    // the signature rather than a behavior a test has to defend, and the caller's own gate still owns the 503.

    // ---- Rust-only ----

    // Not in the Kotlin suite. PageRootResolver.kt:62: the order is registry rank, not name order. The Kotlin
    // Ambiguous test cannot tell the two apart (`docs` sorts before `notes` both ways); here the registry declares
    // `zeta, docs, alpha`, and a duplicated live claim collapses to its first occurrence.
    #[test]
    fn claimants_rank_by_registry_order_not_by_name() {
        let registry = registry(&["zeta", "docs", "alpha"]);
        let policies = allow_all(&registry);
        let resolver = PageRootResolver::new(
            Arc::new(AmbiguousIdMap::new(
                vec![
                    root_name("alpha"),
                    RootName::PRIMARY,
                    root_name("alpha"),
                    root_name("zeta"),
                ],
                Vec::new(),
            )),
            registry,
            policies,
        );
        let claims = resolver.claimants(id()).unwrap();
        assert_eq!(
            claims.live,
            vec![root_name("zeta"), RootName::PRIMARY, root_name("alpha")]
        );
        assert_eq!(
            claims.resolution(),
            IdResolution::Ambiguous {
                candidates: vec![root_name("zeta"), RootName::PRIMARY, root_name("alpha")],
                has_retired_candidate: false,
            }
        );
    }

    // Not in the Kotlin suite. PageRootResolver.kt:166-171: a live claim beside a registered tombstone is the
    // fail-closed MIXED case, whose candidates are the ranked, de-duplicated union; a purely retired id is None, and its
    // tombstones stay readable in rank order.
    #[test]
    fn a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none() {
        let registry = registry(&["docs", "notes", "extra"]);
        let policies = allow_all(&registry);
        let mixed = PageRootResolver::new(
            Arc::new(AmbiguousIdMap::new(
                vec![root_name("notes")],
                vec![
                    root_name("extra"),
                    root_name("ghost"),
                    RootName::PRIMARY,
                    root_name("extra"),
                ],
            )),
            registry.clone(),
            policies.clone(),
        );
        let claims = mixed.claimants(id()).unwrap();
        assert_eq!(
            claims
                .retired
                .iter()
                .map(|binding| binding.path.root.clone())
                .collect::<Vec<_>>(),
            vec![RootName::PRIMARY, root_name("extra"), root_name("extra")]
        );
        assert_eq!(
            claims.retired_roots(),
            vec![RootName::PRIMARY, root_name("extra")]
        );
        assert_eq!(
            claims.resolution(),
            IdResolution::Ambiguous {
                candidates: vec![RootName::PRIMARY, root_name("notes"), root_name("extra")],
                has_retired_candidate: true,
            }
        );

        let retired_only = PageRootResolver::new(
            Arc::new(AmbiguousIdMap::new(Vec::new(), vec![root_name("notes")])),
            registry,
            policies,
        );
        let claims = retired_only.claimants(id()).unwrap();
        assert_eq!(claims.resolution(), IdResolution::None);
        assert_eq!(
            claims
                .retirement_at(&root_name("notes"))
                .map(|path| path.path.value()),
            Some("retired/gone.md".to_owned())
        );
        assert_eq!(claims.retirement_at(&RootName::PRIMARY), None);
    }

    // Not in the Kotlin suite. PageRootResolver.kt:88-96: every fail-closed arm of the proposal eligibility boundary,
    // and the id map's failure passed on.
    #[test]
    fn proposal_eligible_fails_closed_on_an_unknown_root_a_hidden_target_a_missing_page_id_and_a_hidden_claim()
     {
        let registry = registry(&["docs", "notes", "extra"]);
        let first_segment_is =
            |segment: &'static str| move |path: &TreePath| path.segments()[0] != segment;
        // `extra` is registered but has no policy, so its lookups fail closed.
        let policies = IndexMap::from([
            (
                RootName::PRIMARY,
                Arc::new(ContentPathPolicy::create(
                    first_segment_is("hidden"),
                    |_| true,
                    |_| true,
                )),
            ),
            (
                root_name("notes"),
                Arc::new(ContentPathPolicy::create(
                    first_segment_is("retired"),
                    |_| true,
                    |_| true,
                )),
            ),
        ]);
        let resolver = PageRootResolver::new(
            Arc::new(AmbiguousIdMap::new(
                vec![RootName::PRIMARY],
                vec![root_name("notes")],
            )),
            registry,
            policies,
        );
        let guard = |root: &str,
                     target: &str,
                     operation: ProposalOperation,
                     page_id: Option<PageId>| ProposalGuard {
            root: root_name(root),
            status: ProposalStatus::Pending,
            target_path: TreePath::require(target).unwrap(),
            operation,
            page_id,
        };
        let eligible = |guard: ProposalGuard| resolver.proposal_eligible(&guard).unwrap();

        assert!(!eligible(guard(
            "ghost",
            "a.md",
            ProposalOperation::Create,
            None
        )));
        assert!(!eligible(guard(
            "docs",
            "hidden/a.md",
            ProposalOperation::Create,
            None
        )));
        assert!(!eligible(guard(
            "extra",
            "a.md",
            ProposalOperation::Create,
            None
        )));
        assert!(eligible(guard(
            "docs",
            "a.md",
            ProposalOperation::Create,
            None
        )));
        assert!(!eligible(guard(
            "docs",
            "a.md",
            ProposalOperation::Edit,
            None
        )));
        // docs's live claim is visible, and the hidden tombstone sits in another root.
        assert!(eligible(guard(
            "docs",
            "a.md",
            ProposalOperation::Edit,
            Some(id())
        )));
        // notes holds the tombstone, under a path its policy hides.
        assert!(!eligible(guard(
            "notes",
            "a.md",
            ProposalOperation::Edit,
            Some(id())
        )));

        let other = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b").unwrap();
        match resolver.proposal_eligible(&guard(
            "docs",
            "a.md",
            ProposalOperation::Edit,
            Some(other),
        )) {
            Err(ServiceError::Internal(cause)) => {
                assert_eq!(cause.to_string(), "MemIdMap does not model claimant_state")
            }
            other => panic!("expected Internal, got {other:?}"),
        }
    }

    // Not in the Kotlin suite. PageRootResolver.kt:127-131: DETACHED is asked of the registry first, so a name the
    // registry lacks is DETACHED even when the snapshot marks it unavailable.
    #[test]
    fn status_of_answers_detached_before_availability() {
        let resolver = with_resolver(Vec::new());
        let marked = |name: &str| {
            (
                root_name(name),
                Unavailable {
                    cause: UnavailableCause::Vanished,
                    since: OffsetDateTime::UNIX_EPOCH,
                },
            )
        };
        let snapshot = Snapshot::new(IndexMap::from([marked("notes"), marked("ghost")]));
        assert_eq!(
            resolver.status_of(&root_name("ghost"), &snapshot),
            RootStatus::Detached
        );
        assert_eq!(
            resolver.status_of(&root_name("notes"), &snapshot),
            RootStatus::Unavailable
        );
        assert_eq!(
            resolver.status_of(&RootName::PRIMARY, &snapshot),
            RootStatus::Available
        );
        assert_eq!(RootStatus::Unavailable.to_string(), "UNAVAILABLE");
    }
}
