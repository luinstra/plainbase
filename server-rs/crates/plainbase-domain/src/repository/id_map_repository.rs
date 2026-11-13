//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/IdMapRepository.kt`.

use std::collections::HashSet;

use indexmap::IndexSet;

use crate::model::IdentityIssue;
use crate::page::PageId;
use crate::repository::StoreError;
use crate::root::{BindingRef, RetiredBinding, RootName, RootedPageId, RootedPath};

/// Persistence port for the page-identity map, its TOMBSTONES, and the identity issues list, keyed by (root, path)
/// (ADR-0011).
///
/// The id_map binds each rooted content path to its [`PageId`] plus the materialization state: whether the id also
/// lives in the file's frontmatter. Pre-materialization identity is path-keyed by accepted design: durability is only
/// promised for materialized ids. That sentence is exactly why `retired_binding` exists: for an UNMATERIALIZED page the
/// id_map row is the SOLE record that a path ever had that id, so a hard delete takes the permalink with it and every
/// agent citation to it dies.
///
/// **[`bind`](Self::bind) does not supersede on trust.** It is still key-complete (one binding per (root, path) AND per
/// (root, id), so the store enforces PER-ROOT id-uniqueness structurally with `UNIQUE(id, root)`: the same id in two
/// roots is legal), but removing ANOTHER (root, path)'s row is a NEGATIVE CLAIM about that page ("it no longer holds
/// this id"), and a negative claim needs authority like any other. The caller states what it may displace
/// ([`Supersession`]); an incumbent outside that authority is REFUSED ([`BindOutcome::Refused`]) rather than swept, and
/// the claimant mints a fresh id instead. A copied `id:` in an unwitnessed root's file therefore steals nothing.
///
/// The three legal retirements, and only the third is an absence claim:
///  - **DISPLACEMENT** ([`bind`](Self::bind)): the file at (root, path) now carries a DIFFERENT id. The displaced id is
///    tombstoned in the SAME transaction as the new bind: `/p/{root}/{oldId}` stays a 410, never a 404.
///  - **CONTEST** (WITHIN one root; per-root identity dissolved the cross-root transfer, ADR-0012): two paths under the
///    same root claim one id. The previously-bound path keeps the id and the other reassigns, and registry rank plays NO
///    part, because every page in a root shares that root's rank. First-detection order matters only when neither path
///    is bound yet, and it differs by caller: the index pass sorts frontmatter-first then by path, and `AdoptionPass`
///    does the same since it shares the gate. The id moves to the winner and stays LIVE. Nothing is tombstoned, because
///    nothing died: the permalink follows the id.
///  - **ABSENCE**: needs an [`AbsenceProof`](crate::root::AbsenceProof), and is applied nowhere but the one proof-apply
///    transaction ([`RetirementRepository::apply_proofs`](crate::repository::RetirementRepository::apply_proofs)).
///
/// Pure domain port: only domain types appear; the at-rest representation (16-byte BLOBs) is invisible here, and is
/// the store's single concern.
// Kotlin's KDoc links a nonexistent `AbsenceReaper` and adds "no production code mints a proof", which
// RetirementRepository.kt:33-36 contradicts (EPOCH, OBJECT_LIST, GIT and OPERATOR mint). This names the real
// transaction and drops the stale sentence.
//
// Transactions: every read runs alone in autocommit. `bind` and `confirm_unchanged_bindings` each run in the store's own
// `BEGIN IMMEDIATE` transaction (SqlDelightIdMapRepository.kt:112, :146). None joins a unit of work, and no transaction
// body calls one: from inside a body, each is the store's same-thread `Err`. Callers sequence binds and their follow-up
// steps as separate calls on purpose (AdoptionPass.kt:356-366 binds, logs intent, writes, then marks materialized).
pub trait IdMapRepository: Send + Sync {
    /// The binding for `path`, or `None` when the rooted path is unmapped.
    fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError>;

    /// Every root holding a LIVE binding for `id`: the bare-id resolver's durable claimant list. `UNIQUE(id, root)`
    /// legalizes the same id in several roots, so this is 0..N names, one per root holding it live; the
    /// One/Ambiguous/None contract classifies the count.
    // hazard 2: IdMap.sq:120 `selectRootsHoldingId` has no ORDER BY, so the order is SQLite's scan order, not a contract.
    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError>;

    /// Every root holding a TOMBSTONE for `id`: the retired-claimant list behind the permalink 410 arm.
    // hazard 2: IdMap.sq:128 `selectRetiredRootsHoldingId` has no ORDER BY.
    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError>;

    /// The tombstone at the full (`root`, `id`) key, or `None`: the resolved retirement's last-known path.
    fn retired_at(&self, root: &RootName, id: PageId)
    -> Result<Option<RetiredBinding>, StoreError>;

    /// The binding for `id` WITHIN `root`, or `None`: the root-scoped `ownerOf` seam.
    fn binding_in_root(&self, root: &RootName, id: PageId)
    -> Result<Option<IdBinding>, StoreError>;

    /// Every rooted tombstone that has no corresponding live binding.
    // hazard 3: Kotlin `toSet()` builds a LinkedHashSet in row order (SqlDelightIdMapRepository.kt:48). SearchIndexer
    // probes it (SearchIndexer.kt:35, :37) and passes it, joined with its hidden rows, to the search provider's
    // `rebuild` (SearchIndexer.kt:75), whose port takes an `IndexSet`, so this is one too.
    // hazard 2: that row order is IdMap.sq:142 `selectRetiredUnboundIds`, which has no ORDER BY.
    fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError>;

    /// Whether `rooted` is tombstoned without a corresponding live binding.
    fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError>;

    /// Every tombstone, for reporting and tests.
    // hazard 2: IdMap.sq:176 `selectAllRetired` has no ORDER BY.
    fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError>;

    /// One durable snapshot of every claim on `id`: who holds it LIVE, and who holds a TOMBSTONE (with its path).
    // ONE statement (IdMap.sq:259 `selectClaimantsById`) reads both lists off a single consistent SQLite snapshot with
    // NO transaction (SqlDelightIdMapRepository.kt:55-60). `BEGIN IMMEDIATE` takes the write lock at BEGIN, so wrapping
    // this hot bare-id read in a transaction would put that global lock in front of every resolve.
    // hazard 2: the statement has no ORDER BY, so neither list's order is a contract.
    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError>;

    /// Binds `path` to `id` under the stated `supersession` authority, tombstoning whatever id this key held before
    /// (the DISPLACEMENT rule), and un-retiring `id` if this very page has come home to it.
    ///
    /// Refuses, writing NOTHING, when `id` is not this page's to take: another LIVE binding holds it and `supersession`
    /// does not authorize displacing that binding, or a TOMBSTONE reserves it for a different page. Both refusals mean
    /// the same thing: taking an id from a page that is not here to defend it is a negative claim, and we have no
    /// authority for it. The caller mints fresh and records the issue.
    ///
    /// Kotlin defaults `supersession` to `Supersession.NONE`. Rust has no default arguments, so it is an explicit
    /// parameter, and [`Supersession::none`] is that default: a bind that states no authority displaces nobody.
    // The store does all of this in ONE transaction (SqlDelightIdMapRepository.kt:111-138), and consults
    // `supersession` inside it, so `Supersession::eligible` runs under the write lock. A successful upsert stores the
    // supplied `materialized`, including false on a same-key rebind. Displacement refreshes the tombstone's path and
    // materialized on conflict but retains its first `retired_at`, as `apply_proofs` does (IdMap.sq `retire`).
    // A successful bind advances `path.root`'s binding epoch in that same transaction (revoke-before-stamp: a proof
    // stamped before it can no longer reap the binding it re-created), except when no observation row exists: the
    // UPDATE advances nothing, and no proof can exist without that row (RootObservation.sq `incrementBindingEpoch`).
    // Only the `Bound` path advances: a refusal advances nothing, and even an idempotent same-(root, path, id) re-bind
    // advances an existing epoch (SqlDelightIdMapRepository.kt:102-109). The displacement
    // tombstone is safe against a same-pass claimant of the displaced id only because both passes bind in one shared
    // deterministic order, so a winner always binds before the page it beat (SqlDelightIdMapRepository.kt:96-101).
    fn bind(
        &self,
        path: &RootedPath,
        id: PageId,
        materialized: bool,
        supersession: &Supersession,
    ) -> Result<BindOutcome, StoreError>;

    /// Atomically confirms a complete, materialized single-root binding set and advances its freshness epoch. Returns
    /// false without changing anything for empty, non-materialized, multi-root or duplicate-path/id input, a missing
    /// epoch row, any matching tombstone, an inexact durable set, or an unsupported implementation. A malformed SQLite
    /// epoch storage class, negative epoch, overflow by the binding count or lost guarded update is an `Err`, as are
    /// database failures. The default keeps alternate and test implementations on the ordinary bind path.
    // Invalid input is rejected before opening the transaction. Inside it, epoch validation precedes the durable-set
    // and tombstone comparisons, so an invalid epoch errors even if the set mismatches. The store compares and advances
    // in ONE transaction (SqlDelightIdMapRepository.kt:146), by one epoch step per confirmed binding (:157-160, pinned
    // by SqlDelightIdMapRepositoryTest.kt:95-96).
    fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
        let _ = expected;
        Ok(false)
    }

    /// Sets only `path`'s materialized flag to true, without advancing its epoch; missing paths are a no-op.
    fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError>;

    /// Every binding, for reporting and tests.
    // hazard 2: IdMap.sq:162 `selectAllBindings` has no ORDER BY.
    fn bindings(&self) -> Result<Vec<IdBinding>, StoreError>;

    /// Every root name holding at least one binding: the boot detached-root guard and health seam.
    // hazard 3: Kotlin `toSet()` keeps row order (SqlDelightIdMapRepository.kt:198). The boot guard hands this set to
    // `DetachedRoots::evaluate` (Application.kt:297), which takes an IndexSet and keeps its order in the verdict; the
    // guard's messages sort the names (Application.kt:909, :917), so no output depends on that order.
    // hazard 2: that row order is IdMap.sq:166 `selectDistinctRoots`, which has no ORDER BY.
    fn roots(&self) -> Result<IndexSet<RootName>, StoreError>;

    /// Upserts by `(kind, root, path, other_root, other_path, page_id)`. A changed message is refreshed; only a
    /// byte-identical message (including None) is a no-op (`WHERE message IS NOT excluded.message`).
    fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError>;

    /// Every recorded issue. Malformed kinds or required fields fail the whole read rather than skipping a row.
    // hazard 2: IdMap.sq:205 `selectAllIssues` has no ORDER BY.
    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError>;
}

/// One id_map binding: the page at `path` is `id`; `materialized` iff the id also lives in the file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdBinding {
    pub path: RootedPath,
    pub id: PageId,
    pub materialized: bool,
}

/// One durable snapshot of every claim on an id: the roots holding it `live`, and the `retired` tombstones.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClaimantState {
    pub live: Vec<IdBinding>,
    pub retired: Vec<RetiredBinding>,
}

/// What a pass is ALLOWED to displace: the gate on the key-complete bind, consulted BOTH by the identity resolver
/// (`BindingVisibility`) and inside the bind transaction itself, so the two can never disagree about who owns what.
///
/// Taking an id from a binding is a NEGATIVE CLAIM about that page ("it no longer holds this id"), and a negative claim
/// needs authority like any other. There are exactly three grounds, and every one of them is POSITIVE evidence:
///
///  1. **WITNESSED.** We READ the file at the incumbent's (root, path) this pass. Whatever it carries now, we are looking
///     at it: the page is not in doubt, so the contest may be settled against it. This is what lets a WITHIN-root
///     contest resolve at all (root-scoped since the cross-root transfer dissolved, ADR-0012): every page in it is
///     witnessed.
///
///  2. **PROVEN.** An [`AbsenceProof`](crate::root::AbsenceProof) covers the binding: a commit range, an unbroken
///     observation epoch, a complete bucket LIST, an operator. No production caller passes `proven` yet, so it is
///     always empty. It is threaded here anyway because the alternative is a later change bolting authority on from the
///     side, which is how this bug class started.
///
///  3. **MATERIALIZED, and unwitnessed.** The incumbent's root was scanned and its path was NOT found, and its id LIVES
///     IN THE FILE. That id is free to travel: a file turning up elsewhere carrying it may well be this very page,
///     MOVED. A move and a copy are observationally IDENTICAL (the design rules the distinction an identity-RANK problem
///     and puts it firmly out of scope), so the gate does not guess and does not change what already ships: a moved
///     page keeps its permalink.
///
/// **And the case this type exists for: an UNWITNESSED, UNMATERIALIZED incumbent may NEVER be displaced.**
/// `materialized = false` means the id was never in the file: it lives ONLY in that `id_map` row (see the
/// [`IdMapRepository`] header: *"durability is only promised for materialized ids"*). So a file appearing elsewhere WITH
/// that id in its frontmatter **cannot be this page moved**; the id could not have travelled in bytes that never held
/// it. It is a copy, a paste or a restore. And the row it is reaching for is the SOLE record that this path ever had
/// that id: hard-delete it and the page comes back with a fresh id, its permalink dead forever and no trace anywhere of
/// what it used to be. That is the one loss nothing can undo, and it is the one this gate refuses. The claimant mints
/// fresh, an issue names both sides, and the unobservable incumbent keeps its permalink.
// Kotlin `Supersession` is a plain class: identity equality and no useful `toString`, so this derives neither
// `PartialEq` nor `Debug`.
// hazard 3: all four sets are only probed for membership (and `registered_roots` for emptiness), so HashSets lose
// nothing Kotlin could observe. The main-code callers pass `witnessed.keys`, a view of a map they never mutate while the
// gate lives (IndexIdentityAssignments.kt:38-43, AdoptionPass.kt:286-291), so an owned snapshot sees the same members.
pub struct Supersession {
    witnessed: HashSet<RootedPath>,
    scanned_roots: HashSet<RootName>,
    registered_roots: HashSet<RootName>,
    proven: HashSet<BindingRef>,
    eligible: Box<dyn Fn(&RootedPath) -> bool + Send + Sync>,
}

impl std::fmt::Debug for Supersession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supersession").finish_non_exhaustive()
    }
}

impl Supersession {
    /// Kotlin's public constructor. Kotlin defaults `proven` to the empty set and `eligible` to always-true; Rust has no
    /// default arguments, so both are explicit, and `HashSet::new()` and `Box::new(|_| true)` are those defaults.
    ///
    /// **`eligible` runs inside the bind transaction**: the store calls [`may_displace`](Self::may_displace) while
    /// holding the app-DB write lock, so `eligible` must not log, must not block on IO, and must not call a repository
    /// (a same-thread repository call while that transaction is open is an `Err`). The main-code callers pass a
    /// path-policy check that touches no database (IndexBuilder.kt:568 through IndexIdentityAssignments.kt:42, and
    /// AdoptionPass.kt:290, :435). Nothing in its type enforces this.
    pub fn new(
        witnessed: HashSet<RootedPath>,
        scanned_roots: HashSet<RootName>,
        registered_roots: HashSet<RootName>,
        proven: HashSet<BindingRef>,
        eligible: Box<dyn Fn(&RootedPath) -> bool + Send + Sync>,
    ) -> Self {
        Supersession {
            witnessed,
            scanned_roots,
            registered_roots,
            proven,
            eligible,
        }
    }

    /// Displaces nothing: the default, and deliberately so. A bind that has not stated its authority does not get to
    /// make a negative claim about somebody else's page. The create path (a freshly minted id nobody can be holding)
    /// binds under it without ever noticing it is there.
    // Kotlin `Supersession.NONE` is a companion `val`; a HashSet and a boxed closure cannot be a `const`, so this builds
    // an equal gate on each call.
    // hazard 13: Kotlin's singleton is only ever used as a default (IdMapRepository.kt:90, AdoptionPass.kt:223) and
    // nothing compares it by identity, so a fresh value per call changes nothing observable.
    pub fn none() -> Self {
        Supersession::new(
            HashSet::new(),
            HashSet::new(),
            HashSet::new(),
            HashSet::new(),
            Box::new(|_| true),
        )
    }

    /// May this pass take `incumbent`'s id away from it?
    // The arms are a precedence: keep their order.
    pub fn may_displace(&self, incumbent: &IdBinding) -> bool {
        if !(self.eligible)(&incumbent.path) {
            return false;
        }
        if self.witnessed.contains(&incumbent.path) {
            return true;
        }
        // Root-blind, as Kotlin's is: a `BindingRef` carries no root.
        if self.proven.contains(&BindingRef {
            path: incumbent.path.path.clone(),
            id: incumbent.id,
        }) {
            return true;
        }
        // DETACHED (ADR-0011 D2): a binding under a root no longer in `roots {}` is not an OWNER at all, so there is no
        // negative claim here to authorize: the operator already made it, deliberately and backup-first, by removing
        // the root. It stays sweepable, and it must: the resolver does not treat it as an owner either, so refusing here
        // would mean the two disagree and a live claimant would be denied an id nobody holds. (Guarded on a KNOWN
        // registry: a `none()` gate that has never been told what is registered cannot conclude that anything is
        // detached, and "I do not know" is never a licence in this design.)
        if !self.registered_roots.is_empty()
            && !self.registered_roots.contains(&incumbent.path.root)
        {
            return true;
        }
        // A root the pass could not LOOK AT is untouchable however the two sides rank (ADR-0011 D16, D-C4-10): rank
        // cannot settle a contest one side did not turn up to.
        if !self.scanned_roots.contains(&incumbent.path.root) {
            return false;
        }
        incumbent.materialized
    }
}

/// What [`IdMapRepository::bind`] did. A [`BindOutcome::Refused`] is not an error to swallow: the id was NOT this
/// page's to take.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BindOutcome {
    /// The binding landed (and any displaced id was tombstoned, and any tombstone on this id was reclaimed).
    Bound,

    /// Nothing was written. `id` belongs to `held_by`: a LIVE binding this pass has no authority to displace, or a
    /// RETIRED page that is not this one, so the claimant must mint a fresh id and record the contest.
    Refused {
        id: PageId,
        held_by: RootedPath,
        retired: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::TreePath;

    fn main() -> RootName {
        RootName::PRIMARY
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn gone() -> RootName {
        RootName::require("gone").unwrap()
    }

    fn page() -> TreePath {
        TreePath::require("guides/a.md").unwrap()
    }

    fn moved() -> TreePath {
        TreePath::require("moved.md").unwrap()
    }

    fn id() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()
    }

    fn binding(root: RootName, path: TreePath, materialized: bool) -> IdBinding {
        IdBinding {
            path: RootedPath { root, path },
            id: id(),
            materialized,
        }
    }

    /// BindingVisibilityTest's shared gate: `guides/a.md` in the primary root was read, the primary root was
    /// scanned, and the primary and `extra` roots are registered.
    // `scanned_roots` says which roots the pass WALKED and `witnessed` says which PAGES it actually READ; the
    // data-loss bugs this gate exists for live in the gap between the two.
    fn gate_with(
        proven: HashSet<BindingRef>,
        eligible: Box<dyn Fn(&RootedPath) -> bool + Send + Sync>,
    ) -> Supersession {
        Supersession::new(
            HashSet::from([RootedPath {
                root: main(),
                path: page(),
            }]),
            HashSet::from([main()]),
            HashSet::from([main(), extra()]),
            proven,
            eligible,
        )
    }

    fn supersession() -> Supersession {
        gate_with(HashSet::new(), Box::new(|_| true))
    }

    // Being a live owner and being TAKEABLE are different questions: taking an id away is a NEGATIVE claim about the
    // incumbent, and it needs positive evidence.
    #[test]
    fn a_witnessed_incumbent_is_supersedable_we_are_looking_at_the_file_so_rank_may_settle_the_contest()
     {
        assert!(supersession().may_displace(&binding(main(), page(), true)));
    }

    #[test]
    fn an_unscanned_roots_binding_is_non_supersedable_however_the_two_roots_rank_d_c4_10() {
        assert!(!supersession().may_displace(&binding(extra(), page(), true)));
    }

    #[test]
    fn an_unwitnessed_materialized_incumbent_is_supersedable_its_id_lives_in_the_file_and_may_travel_with_it()
     {
        assert!(supersession().may_displace(&binding(main(), moved(), true)));
    }

    // The id was never in the file, so a file elsewhere carrying it CANNOT be this page moved, and this row is the only
    // record the id ever existed. Hard-delete it and the permalink is gone forever.
    #[test]
    fn an_unwitnessed_unmaterialized_incumbent_is_never_supersedable_the_one_loss_nothing_can_undo()
    {
        assert!(!supersession().may_displace(&binding(main(), moved(), false)));
    }

    #[test]
    fn unless_a_proof_covers_it_an_absence_proof_is_authority_and_it_is_the_only_other_thing_that_is()
     {
        let proven = gate_with(
            HashSet::from([BindingRef {
                path: moved(),
                id: id(),
            }]),
            Box::new(|_| true),
        );
        assert!(proven.may_displace(&binding(main(), moved(), false)));
    }

    // A DETACHED row is not an owner, so there is no negative claim here to authorize: the operator made it themselves,
    // deliberately, when they took the root out of `roots {}`. It must stay sweepable or the resolver and this gate
    // would disagree, and a live claimant would be denied an id that nobody is holding.
    #[test]
    fn a_detached_roots_binding_is_sweepable_the_operator_already_made_the_claim_by_removing_the_root_d2()
     {
        assert!(supersession().may_displace(&binding(gone(), page(), true)));
    }

    #[test]
    fn supersession_none_displaces_nothing_at_all_an_unstated_authority_is_no_authority() {
        assert!(!Supersession::none().may_displace(&binding(main(), page(), true)));
        // ...and it cannot call anything detached either
        assert!(!Supersession::none().may_displace(&binding(gone(), page(), true)));
    }

    // Rust-only: a control for BindingVisibilityTest's "an ineligible incumbent remains an identity owner but is not
    // supersedable", which is ported whole in `service/binding_visibility.rs`. The control shows the eligibility arm
    // is what refuses a witnessed incumbent.
    #[test]
    fn an_ineligible_witnessed_incumbent_is_not_supersedable() {
        let hidden = binding(main(), page(), true);
        let hidden_path = hidden.path.clone();
        let gate = Supersession::new(
            HashSet::from([hidden.path.clone()]),
            HashSet::from([main()]),
            HashSet::from([main(), extra()]),
            HashSet::new(),
            Box::new(move |path| *path != hidden_path),
        );
        assert!(!gate.may_displace(&hidden));
        assert!(supersession().may_displace(&hidden));
    }

    // Rust-only: the trait must stay object-safe, since callers hold it as `Arc<dyn IdMapRepository>`.
    #[test]
    fn the_port_is_object_safe() {
        let port: Option<&dyn IdMapRepository> = None;
        assert!(port.is_none());
    }
}
