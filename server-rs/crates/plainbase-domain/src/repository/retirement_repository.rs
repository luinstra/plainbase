//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/RetirementRepository.kt`.

use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};

use crate::repository::StoreError;
use crate::root::{
    AbsenceProof, BindingEpoch, GitCheckpointAdvance, ObservationId, RootName, RootedPageId,
};

/// The **proof-apply transaction**: the ONE place in the system where an ABSENCE retires a binding, and the two
/// durable freshness stamps that make it safe to.
///
/// **The app DB is the authoritative linearization boundary.** [`apply_proofs`](Self::apply_proofs) re-reads each
/// root's stamps (BOTH the [`ObservationId`], epoch continuity: a restart, break or unmount mints a new one; and the
/// [`BindingEpoch`], binding freshness: every successful bind or unchanged confirmation advances it), compares them to
/// the proof's, and, only if BOTH still match, applies the `id_map` to `retired_binding` moves, the `page_checkpoint`
/// deletes and the `dirty_page` clears, ALL IN ONE TRANSACTION. The two are orthogonal on purpose: either advance alone
/// invalidates a proof, and a bind must be able to revoke one WITHOUT collapsing the epoch. Both revocations
/// ([`revoke`](Self::revoke), and the increment inside a bind) are writes to the same table in the same database, so
/// one landing between publish and apply serializes AGAINST the reap and the reap becomes a NO-OP. There is no window,
/// which is also why there is no test for a revocation landing "between the compare and the deletes": the compare and
/// the deletes are one transaction, so that interleaving cannot occur and a test for it would pass vacuously.
///
/// `search.db` cannot join that transaction and does not need to. Per ADR-0004 it is a SEPARATE database precisely
/// because it is DERIVED state: the app-DB commit is the point of truth, the `SearchIndexer` sync brings search into
/// line afterwards, and a crash between the two leaves a STALE SEARCH ROW until later reconciliation using durable
/// authority: a wrong hit, not a lost page, and exactly the failure ADR-0004 already accepts. Do not invent an outbox
/// for a derived store.
///
/// **This shipped idle**: nothing minted an [`AbsenceProof`], so the reaper was real, tested, and unusable. Since then
/// EPOCH, OBJECT_LIST, GIT (which also rides checkpoint advances through here) and OPERATOR (`plainbase admin
/// force-retire`) mint against it; API_DELETE arrives later. The safety floor stands: a reaper that cannot be handed a
/// licence cannot reap, and a source that cannot answer *"what did we SEE?"* cannot call this at all.
// `apply_proofs`, `observation` and `revoke` each run in the store's own transaction
// (SqlDelightRetirementRepository.kt:51, :185, :203). None joins a unit of work, and no transaction body calls one:
// from inside a body, each is the store's same-thread `Err`.
pub trait RetirementRepository: Send + Sync {
    /// Retires every binding an [`AbsenceProof`] covers, and returns the rooted ids actually retired.
    /// A retirement upsert refreshes path and materialized on conflict but retains the original `retired_at`.
    /// Newly inserted tombstones share one current epoch-millisecond timestamp read inside each apply transaction.
    /// Checkpoint and other non-search publication sinks consume this pass-local result; the derived search projection
    /// reads current durable retirement authority so a missed publication can be repaired later.
    ///
    /// A proof is applied only when ALL of these hold, re-checked INSIDE the transaction:
    ///  - it **SURVIVES `witnessed`** ([`AbsenceProof::survives`]): an INFERRED absence is a conclusion drawn from a gap
    ///    in what we observed, and SEEING the page refutes it. This is first because it is the one that ships bugs;
    ///  - its [`AbsenceProof::observation_id`] still equals the root's CURRENT token (epoch CONTINUITY: a restart, an
    ///    unmount or a watcher break has not revoked it since it was minted);
    ///  - its [`AbsenceProof::binding_epoch`] still equals the root's CURRENT binding epoch (binding FRESHNESS: no bind
    ///    or unchanged confirmation has landed since the proof was stamped, so it cannot reap a binding a restore just
    ///    re-created, nor that binding's `dirty_page` recovery row). Both operations advance the binding epoch and
    ///    leave the observation token alone: a restore must revoke the proof without collapsing the epoch;
    ///  - `proof.root == the binding's root` (no cross-root proof replay: a `BindingRef` carries no root, so without
    ///    this a proof minted for root A could retire a same-named, same-id binding in root B);
    ///  - the live binding at that (root, path) still carries exactly the id the proof names (the page was not replaced
    ///    underneath us between the observation and the apply).
    ///
    /// **`witnessed` is a REQUIRED argument, and that is the entire point of it being here.** The refutation used to be
    /// a filter the CALLER applied on its way in: one expression, at one call site, enforcing a rule the type system
    /// knew nothing about. That is a convention, and a convention is exactly what a new proof source walks around: a
    /// `GIT` oracle minting at boot, an `OPERATOR` path minting from a CLI, anything that does not happen to route
    /// through the pass that remembered. Demanding the witness set at the DOOR OF THE ONLY DELETER means a source that
    /// has not answered *"what did we actually SEE?"* cannot retire anything, because it cannot call this at all.
    ///
    /// Pass every [`RootedPageId`] this observation READ: the id qualified by the root it was read in, since with
    /// per-root identity an id read in root B refutes only an absence claimed in root B. A caller with no observation
    /// behind it (a boot replay of an `API_DELETE` intent, an operator's accepted digest) passes the empty set
    /// truthfully: those sources are not [`ProofSource::inferred`](crate::root::ProofSource::inferred), so nothing can
    /// refute them anyway, and the empty set says the honest thing rather than a convenient one.
    ///
    /// There is deliberately NO DEFAULT. An empty witness set means *"we saw nothing"*, which is the OPTIMISTIC value
    /// (it refutes no proof and reaps the most), and a safety input that silently defaults to the optimistic value is
    /// precisely how all three of these bugs came to exist.
    ///
    /// `advances` are the GIT-checkpoint moves that ride THIS transaction, each behind its own freshness compare, so an
    /// advance and the retirements it accounts for commit or roll back together. Kotlin gives it a default (the empty
    /// list) and gives `witnessed` none, and the asymmetry is the point: omitting `witnessed` would default to the
    /// optimistic value (reap the most), while omitting `advances` defaults to the PESSIMISTIC one (the checkpoint does
    /// not move, the next boot re-derives); a safety input gets no default, a fail-closed convenience may. Rust has no
    /// default arguments, so here it is an explicit parameter, and `&[]` is that fail-closed default. A baseline or
    /// empty-reap advance arrives with NO proofs, which is why the empty-input early return must guard on BOTH: the
    /// store may skip its transaction only when `proofs` and `advances` are both empty.
    ///
    /// **`unavailable_now` is the second required safety input, and it is here for the same reason `witnessed` is.** A
    /// root that has been marked unavailable has a HOLE in what we know about it (it vanished, its watcher died, or a
    /// probe could not traverse it), and evidence gathered before that hole cannot be cashed after it. The dangerous
    /// shape is vanish-and-RESTORE inside one pass: the tree comes back with the page on it, a bindless restore moves no
    /// [`BindingEpoch`], and a mark moves no [`ObservationId`]. `RootAvailability::mark_unavailable` publishes only the
    /// mark, deliberately: a revoke transaction on this loss path would take the BEGIN IMMEDIATE write lock in front of
    /// request and write threads and burn the busy budget, so safety stays in the late `unavailable_now` read inside the
    /// apply transaction. A mark can land after evidence is gathered, and that read must refuse the inferred proof even
    /// though neither durable stamp moved, which is exactly why the read exists. Asked here, at the door of the only
    /// deleter, for the same reason as the witness: a caller that cannot say which roots it still has standing on must
    /// not be able to retire anything.
    ///
    /// **It is a FUNCTION, not a set, and that is the whole point of its name.** A set would be evaluated wherever the
    /// caller wrote the argument (OUTSIDE the apply transaction), and a mark landing between that evaluation and the
    /// transaction's snapshot would be missed. That is the same bug as capturing a freshness stamp too late, mirrored: a
    /// stamp must be read as EARLY as possible (before the evidence), and this must be read as LATE as possible (inside
    /// the boundary it is checked against). The implementation therefore calls this INSIDE its transaction, once, and
    /// that one read judges every proof and advance of the call. It holds only if the caller hands over a LIVE read: a
    /// closure returning a set read before the call relocates the convention rather than removing it.
    /// This safety argument also depends on unavailability remaining sticky across the pass; any future recovery path
    /// that clears a mark must first replace that dated guarantee with a durable transition the apply can validate.
    ///
    /// **Because it runs there, it must not LOG and must not block on IO**: an app-DB transaction holds the write lock
    /// for its whole body, and a stalled log consumer or a network read inside one holds it for as long as it stalls.
    /// The rule reaches everything this call hands over that the transaction touches: `unavailable_now` itself, the set
    /// it returns, and `witnessed`, `proofs`, `advances` and each proof's `covers`. In Kotlin, custom collection
    /// implementations were the sharp edge here, since `contains`, `isEmpty` and iteration all ran under the lock. These
    /// parameters are concrete std and `indexmap` collections, so reading them runs no caller code; `unavailable_now` is
    /// the one caller-supplied code that still runs under the lock, and nothing in its type stops it logging or
    /// blocking. Nor may it call a repository: a same-thread repository call while this transaction is open is an
    /// `Err`.
    ///
    /// It gates the INFERRED sources only, exactly as the witness refutation does. An `OPERATOR` proof is an accepted
    /// human decision rather than a conclusion drawn from an observation, so an operator retiring a page in a root they
    /// have already been told is unavailable is doing precisely what they asked to do. An advance is not a proof: one
    /// for an unavailable root is withheld whatever produced it, because it consumes its git range permanently.
    // A `&dyn Fn` rather than a generic parameter keeps the trait object-safe.
    // hazard 3: `proofs` and `advances` are Kotlin `List`s applied in order, and slices keep the order. `witnessed` and
    // the set `unavailable_now` returns are only probed for membership (`AbsenceProof::survives`;
    // SqlDelightRetirementRepository.kt:83, :159), so they are HashSets. Kotlin returns a LinkedHashSet filled in proof
    // order, then `covers` order (SqlDelightRetirementRepository.kt:61, :111), and callers iterate it
    // (AnchorPrecompute.kt:60), so the result is an IndexSet.
    fn apply_proofs(
        &self,
        proofs: &[AbsenceProof],
        witnessed: &HashSet<RootedPageId>,
        unavailable_now: &dyn Fn() -> HashSet<RootName>,
        advances: &[GitCheckpointAdvance],
    ) -> Result<IndexSet<RootedPageId>, StoreError>;

    /// `root`'s recorded GIT checkpoint HEAD, or `None` when no baseline has been written for it yet.
    fn git_head(&self, root: &RootName) -> Result<Option<String>, StoreError>;

    /// `root`'s CURRENT freshness token, inserting observation id 1 on first sight with binding epoch 0.
    fn observation(&self, root: &RootName) -> Result<ObservationId, StoreError>;

    /// `root`'s CURRENT binding epoch (`root_observation.binding_epoch`). Local inferred-proof producers capture it
    /// PRE-EVIDENCE in the absence pass's `capture`; OBJECT_LIST receives its epoch co-read with the manifest at the
    /// poll boundary. [`apply_proofs`](Self::apply_proofs) re-checks it. Orthogonal to
    /// [`observation`](Self::observation): this advances on a bind or unchanged confirmation, that revokes on a break.
    /// Zero when the root has no observation row yet (no proof outstanding).
    fn binding_epoch(&self, root: &RootName) -> Result<BindingEpoch, StoreError>;

    /// Snapshot of currently stored observation tokens for reporting and health; unlike
    /// [`observation`](Self::observation), it does not establish missing rows.
    // hazard 3: Kotlin `associate` builds a LinkedHashMap in row order (SqlDelightRetirementRepository.kt:200), so this
    // is an IndexMap. No main-code caller iterates it today.
    // hazard 2: that row order is the scan order of RootObservation.sq `selectAllObservations`, which has no ORDER BY,
    // so the store must not treat it as a contract.
    fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError>;

    /// Mints `root` a NEW token, which invalidates every outstanding proof against it. A restart is itself a revocation
    /// (the token is durable, so it is the only thing that could prove that after a crash); so is a watcher break, a
    /// coverage loss, and an epoch OPEN (which is why the open is hoisted above a pass's evidence rather than happening
    /// at mint; see `ObservationEpoch::establish`). Missing rows and id 0 advance to id 1; an existing binding epoch
    /// is preserved.
    ///
    /// Two things deliberately do NOT come through here:
    ///  - a BINDING change, which advances [`binding_epoch`](Self::binding_epoch) instead. A restore's re-bind must
    ///    revoke the proof that would have reaped the page it just re-created WITHOUT collapsing the root's epoch; that
    ///    is the whole point of the second stamp being orthogonal.
    ///  - an AVAILABILITY mark. `RootAvailability::mark_unavailable` publishes the mark and nothing else. For the
    ///    watcher-driven losses the watcher reports the break FIRST (`WATCHER_DIED` before `onFailure`, `ROOT_LOST`)
    ///    and the break revokes. A probe-discovered loss may move neither token, but its sticky unavailable mark is
    ///    read by `apply_proofs`'s live `unavailable_now` closure (index_builder.rs), even if the filesystem returns.
    ///    A mark visible at that in-transaction read rejects the inferred proof; an unseen loss or a later mark is not
    ///    covered by that read. Availability marks do not themselves revoke tokens. Kotlin's KDoc still calls the
    ///    probe-marked case a known gap, but its adapter rejects inferred proofs when this live read observes the mark.
    fn revoke(&self, root: &RootName) -> Result<ObservationId, StoreError>;
}

/// A [`RetirementRepository`] with no proofs to apply and no tokens to mint: the default for the many single-root
/// constructions (tests, the CLI's shadow passes) that never reap anything. It is not a stub: "hold no proof, grant no
/// authority" is the behavior the reaper first shipped with, everywhere, and this value simply cannot be talked out
/// of it.
#[derive(Debug)]
pub struct NoRetirements;

impl RetirementRepository for NoRetirements {
    fn apply_proofs(
        &self,
        _: &[AbsenceProof],
        _: &HashSet<RootedPageId>,
        _: &dyn Fn() -> HashSet<RootName>,
        _: &[GitCheckpointAdvance],
    ) -> Result<IndexSet<RootedPageId>, StoreError> {
        Ok(IndexSet::new())
    }

    fn git_head(&self, _: &RootName) -> Result<Option<String>, StoreError> {
        Ok(None)
    }

    fn observation(&self, _: &RootName) -> Result<ObservationId, StoreError> {
        Ok(ObservationId::new(0))
    }

    fn binding_epoch(&self, _: &RootName) -> Result<BindingEpoch, StoreError> {
        Ok(BindingEpoch::new(0))
    }

    fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError> {
        Ok(IndexMap::new())
    }

    fn revoke(&self, _: &RootName) -> Result<ObservationId, StoreError> {
        Ok(ObservationId::new(0))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::content::TreePath;
    use crate::page::PageId;
    use crate::root::{AcceptedSource, BindingRef};

    #[test]
    fn no_retirements_retires_nothing_and_mints_nothing() {
        let retirements: &dyn RetirementRepository = &NoRetirements;
        let root = RootName::PRIMARY;
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap();
        let covers = IndexSet::from([BindingRef {
            path: TreePath::require("guides/deploy.md").unwrap(),
            id,
        }]);
        let proof = AbsenceProof::accepted(
            root.clone(),
            AcceptedSource::Operator,
            ObservationId::new(0),
            BindingEpoch::new(0),
            covers,
        )
        .unwrap();
        let advance = GitCheckpointAdvance {
            root: root.clone(),
            observation_id: ObservationId::new(0),
            binding_epoch: BindingEpoch::new(0),
            head: "deadbeef".into(),
        };
        let asked = Cell::new(false);
        let unavailable_now = || {
            asked.set(true);
            HashSet::new()
        };

        let retired = retirements
            .apply_proofs(&[proof], &HashSet::new(), &unavailable_now, &[advance])
            .unwrap();

        assert!(retired.is_empty());
        assert!(
            !asked.get(),
            "Kotlin's NoRetirements never reads availability"
        );
        assert_eq!(retirements.git_head(&root).unwrap(), None);
        assert_eq!(
            retirements.observation(&root).unwrap(),
            ObservationId::new(0)
        );
        assert_eq!(
            retirements.binding_epoch(&root).unwrap(),
            BindingEpoch::new(0)
        );
        assert_eq!(retirements.revoke(&root).unwrap(), ObservationId::new(0));
        assert!(retirements.observations().unwrap().is_empty());
    }
}
