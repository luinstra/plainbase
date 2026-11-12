//! Port of `server/src/main/kotlin/com/plainbase/domain/root/AbsenceProof.kt`.

use std::collections::HashSet;

use indexmap::IndexSet;

use crate::content::TreePath;
use crate::page::PageId;
use crate::root::{EpochConfirmation, ObjectManifest, RootName, RootedPageId, RootedPath};
use crate::service::PassStamps;

/// The absence-authority machinery: the ONE licence to assert that a binding is gone.
///
/// > **A scan proves the pages it READ. It does not prove the pages it did not read are DELETED.**
///
/// An empty mount point, a deliberately emptied root, a partially-restored tree and a decoy tree produce
/// IDENTICAL filesystem observations. A corpus mass-deleted while the server was down is permanently
/// indistinguishable from an outage, by any oracle - that is a theorem, not a bug. So nothing deletes on an
/// INFERENCE from what a scan failed to see; it deletes on a PROOF, and a proof is a value, not a mood.
///
/// There are exactly three ways a binding may leave `id_map`, and only ONE of them is an absence claim:
///
///  - **DISPLACEMENT** - we READ the file at (root, path) and it carries a DIFFERENT id (or none). Positive
///    evidence: the page is right in front of us. No proof needed; the displaced id is TOMBSTONED
///    ([`RetiredBinding`]) in the same transaction as the new bind, so `/p/{root}/{oldId}` stays a 410 rather than
///    becoming a 404.
///  - **CONTEST** - WITHIN one root, two pages resolve to the same id and BOTH are witnessed (the same id in two
///    DIFFERENT roots is legal post-flip and contests nothing, C5). The PREVIOUSLY-BOUND path keeps the id (on first
///    detection, whichever the pass resolves first); the loser reassigns to a fresh id and records a `DuplicateId`
///    (`PageIdentityService`). Registry rank compares ROOTS, so it decides nothing here - within one root the
///    order is the caller's: `IndexBuilder` takes frontmatter-carrying pages first and then path, while
///    `AdoptionPass` does the same, sharing the gate. Nothing is tombstoned, because nothing DIED: the contested
///    id is still live, at its keeper, and the permalink follows the id.
///  - **ABSENCE** - we did NOT see it. *This is the only one that needs a proof, and it is the only one that
///    has ever destroyed a corpus.*
///
/// **C0 shipped with ZERO proof sources** - `proofs` was always empty and nothing could be reaped by inference at all,
/// which was the safety floor and a property of the TYPE rather than of a policy anyone could forget. `EPOCH` (C2),
/// `OBJECT_LIST` (C3) and `GIT` (C4) have since bought delete convergence back with EVIDENCE rather than with a guess;
/// `OPERATOR` (C5) ships as the `admin force-retire` un-wedge hatch, and `API_DELETE` is still to come. A page no
/// source can account for sits in limbo ([`RootLimbo`](crate::root::RootLimbo)) and
/// reads 503 - never a 404, and never a reap.
///
/// ---
///
/// [`ProofSource`] carries, in [`ProofSource::inferred`], the ONE thing the apply transaction needs to know about a
/// claim: **was it concluded from NOT SEEING something?** That is the fault line the five sources actually fall along,
/// and three corpus bugs came from not drawing it:
///
///  - An **INFERRED** absence is a conclusion drawn from a gap in what we observed - *"the epoch witnessed it and this
///    scan does not see it"*, *"the LIST does not hold it"*. Such a conclusion is **REFUTED BY SEEING**: if this pass
///    READ that id anywhere at all, the page is not gone and the inference was simply wrong. A RENAME is the everyday
///    case (the page is right there under a new name); a copy and a restore are the others.
///  - A **CAUSED or ACCEPTED** absence is not a conclusion at all. `API_DELETE` says *"we deleted it ourselves"* and
///    `OPERATOR` says *"a human read the exact reap set and signed it"*. No observation can refute either, because
///    neither is an observation - and refuting them would itself be the bug: a page an operator DELIBERATELY deleted,
///    whose bytes some stale copy still carries, must still converge, or `reconcile` would be vetoed by the very copy
///    it was run to resolve.
///
/// So [`ProofSource::inferred`] lives on the TYPE rather than in a `when` somebody must remember to extend, and the
/// refutation is demanded by `RetirementRepository::apply_proofs`'s SIGNATURE rather than applied by a caller who must
/// remember to call it. **A new proof source cannot reach the database without answering the question** - which is the
/// difference between a rule and a convention, and the convention is what shipped the bugs.
// Declared in the Kotlin constant order, so a later `Ord` derive would match Kotlin's ordinal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProofSource {
    /// A delete through Plainbase's own API. We did not INFER this absence, we CAUSED it - so nothing can refute it.
    ApiDelete,

    /// A CONFIRMATION scan under an unbroken observation epoch: it witnessed the page, and now it does not.
    Epoch,

    /// A commit range that DELETED the path, on a HEAD that descends from the recorded one. Recorded human intent.
    Git,

    /// A complete, generation-bound bucket LIST under a TRUSTED binding.
    ObjectList,

    /// An operator accepting an exact observation digest (`plainbase root reconcile --accept`) - ACCEPTED, not inferred.
    Operator,
}

impl ProofSource {
    /// Kotlin `ProofSource.inferred`: whether the absence was concluded from NOT SEEING something.
    pub fn inferred(self) -> bool {
        match self {
            ProofSource::ApiDelete | ProofSource::Operator => false,
            ProofSource::Epoch | ProofSource::Git | ProofSource::ObjectList => true,
        }
    }

    /// Kotlin `name` (and `toString`): the constant as declared, which the retirement log lines print.
    pub fn name(self) -> &'static str {
        match self {
            ProofSource::ApiDelete => "API_DELETE",
            ProofSource::Epoch => "EPOCH",
            ProofSource::Git => "GIT",
            ProofSource::ObjectList => "OBJECT_LIST",
            ProofSource::Operator => "OPERATOR",
        }
    }
}

/// The two [`ProofSource`]s [`AbsenceProof::accepted`] may mint: the ones that are not [`ProofSource::inferred`].
/// Kotlin's `accepted` took any `ProofSource` and refused an inferred one at run time; this type makes that refusal
/// a compile error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AcceptedSource {
    ApiDelete,
    Operator,
}

impl From<AcceptedSource> for ProofSource {
    fn from(source: AcceptedSource) -> Self {
        match source {
            AcceptedSource::ApiDelete => ProofSource::ApiDelete,
            AcceptedSource::Operator => ProofSource::Operator,
        }
    }
}

/// A per-root CONTINUITY token, DURABLE (`root_observation`) because **a restart is itself a revocation** and an
/// in-memory token could not prove that after a crash. Any break, unmount or restart mints a new one, which invalidates
/// every outstanding proof by the freshness rule (see [`AbsenceProof::observation_id`]).
///
/// A binding change does NOT move this one - that is [`BindingEpoch`]'s job, and the split is deliberate: a restore's
/// re-bind must revoke the proof that would have reaped the page it just re-created WITHOUT collapsing the root's epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObservationId(i64);

impl ObservationId {
    pub fn new(value: i64) -> Self {
        ObservationId(value)
    }

    pub fn value(self) -> i64 {
        self.0
    }

    /// The next token. Monotonic per root; minting one IS the revocation of the last.
    pub fn next(self) -> ObservationId {
        // hazard 14: Kotlin `Long` addition wraps at `Long.MAX_VALUE`; `wrapping_add` does the same where `+` would
        // panic in a debug build.
        ObservationId(self.0.wrapping_add(1))
    }
}

/// The SECOND freshness stamp, ORTHOGONAL to [`ObservationId`] (`root_observation.binding_epoch`, C5 revoke-before-stamp).
///
/// A per-root, monotonic, never-reset counter that a successful `bind` or unchanged binding confirmation advances.
/// Where [`ObservationId`] gates epoch CONTINUITY - a break/restart/unmount mints a new one and kills every live epoch -
/// this gates BINDING freshness. A restore's re-bind of a covered key advances it, so an inferred proof minted under
/// the old value loses `apply_proofs`'
/// two-token compare and cannot reap the binding (and its `dirty_page` USER-CONTENT recovery row) the restore just
/// re-created - WITHOUT touching the observation token, so the epoch that shares that token is not collapsed. Because it
/// is monotonic and durable (never reset by observation churn), there is no ABA hazard: a value never recurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingEpoch(i64);

impl BindingEpoch {
    pub fn new(value: i64) -> Self {
        BindingEpoch(value)
    }

    pub fn value(self) -> i64 {
        self.0
    }
}

/// The thing an absence proof is ABOUT: a (path, id) PAIR, never a bare path.
///
/// A path is not a page. A proof minted for `guides/deploy.md` would otherwise survive a delete-and-recreate at
/// that path and retire the BRAND-NEW page living there. The id is what the proof is actually about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BindingRef {
    pub path: TreePath,
    pub id: PageId,
}

// Kotlin's `@InferredProofMint` (a `@RequiresOptIn` marker at error level on the `inferred` factory) has no Rust
// counterpart. Its message was the reason: "Constructing an INFERRED absence proof outside the pass boundary
// re-opens the revoke-before-stamp bug class. Production code opts in exactly once: AbsencePass." The mint
// signatures carry that rule instead: `epoch`, `object_list` and `git` each require the absence pass's `PassStamps`,
// which only the pass can construct (crates/plainbase-domain/tests/compile_fail holds the probes that watch the
// compiler refuse a forgery).

/// Why an [`AbsenceProof`] was not minted. The message is the Kotlin `require` message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AbsenceProofError {
    #[error("a proof that covers nothing licenses nothing")]
    EmptyCovers,
}

/// A positive licence to assert that a SPECIFIC BINDING is gone.
///
/// [`root`](AbsenceProof::root) is load-bearing and is checked at apply time: [`BindingRef`] carries no root, so
/// without it a proof minted for root A could authorize retiring a binding in root B whose path and id happened to
/// match - cross-root proof replay, in a MULTI-ROOT feature. Authority is per-root, always.
///
/// [`observation_id`](AbsenceProof::observation_id) and [`binding_epoch`](AbsenceProof::binding_epoch) are BOTH
/// re-read from `root_observation` INSIDE the apply transaction and must still match, exact-equality, fail-closed. A
/// revocation (new observation) or a bind/confirmation (advanced binding epoch) that commits before the apply opens
/// therefore serializes AGAINST it and the reap becomes a no-op - there is no window, because the compare and the
/// deletes are ONE transaction. The two tokens are orthogonal: `observation_id` dies on an epoch break,
/// `binding_epoch` advances on a bind or unchanged confirmation, and either mismatch discards the proof.
// Kotlin keeps the constructor and `copy` private (`@ConsistentCopyVisibility`). Here the fields are private and the
// general constructor is module-private. The public mints are `accepted`, which takes only an accepted source, and the
// three inferred mints, which take their stamps from the absence pass's `PassStamps`; so no code outside this module
// can choose an inferred proof's source or stamps, or change any proof's stamps. One stamp is the exception:
// OBJECT_LIST's binding epoch comes from the caller's `ObjectManifest`, a value the object store builds when it reads
// the manifest's rows at the LIST boundary, so that one is passed in, not captured by the pass. `Clone` copies the same
// stamps, so it forges nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbsenceProof {
    root: RootName,
    source: ProofSource,
    observation_id: ObservationId,
    binding_epoch: BindingEpoch,
    // hazard 3: Kotlin `Set` keeps insertion order, and the apply transaction retires `covers` in that order and
    // returns the retired ids in it (SqlDelightRetirementRepository.kt:111), so this is an IndexSet. Its equality
    // ignores order, as Kotlin's does, which is why the proof is not `Hash`.
    covers: IndexSet<BindingRef>,
}

impl AbsenceProof {
    /// The checks every mint shares: Kotlin's private constructor plus the `require(covers.isNotEmpty())` that both
    /// of its factories repeated.
    fn new(
        root: RootName,
        source: ProofSource,
        observation_id: ObservationId,
        binding_epoch: BindingEpoch,
        covers: IndexSet<BindingRef>,
    ) -> Result<Self, AbsenceProofError> {
        if covers.is_empty() {
            return Err(AbsenceProofError::EmptyCovers);
        }
        Ok(AbsenceProof {
            root,
            source,
            observation_id,
            binding_epoch,
            covers,
        })
    }

    pub fn root(&self) -> &RootName {
        &self.root
    }

    pub fn source(&self) -> ProofSource {
        self.source
    }

    pub fn observation_id(&self) -> ObservationId {
        self.observation_id
    }

    pub fn binding_epoch(&self) -> BindingEpoch {
        self.binding_epoch
    }

    pub fn covers(&self) -> &IndexSet<BindingRef> {
        &self.covers
    }

    /// **What survives being looked at** - this proof with every binding whose id `witnessed` holds removed, or `None`
    /// when that empties it. A [`ProofSource::inferred`]` = false` proof survives whole: nothing observed can refute
    /// *"we caused this"* or *"a human signed this"*.
    ///
    /// > **A page we are LOOKING AT is not a page that is absent.** Proving otherwise is not a proof, it is a contradiction.
    ///
    /// A proof covers a `(path, id)` whose PATH a complete pass did not see, and a RENAMED page's old path is exactly
    /// that - so without this, every inferred source mints a proof over a page sitting in front of it under a different
    /// name, the apply transaction tombstones the id its frontmatter still plainly carries, and one `git mv` turns
    /// `/p/{root}/{id}` into a permanent 410. That shipped. So did its two siblings, and all three were the same mistake:
    /// concluding from what we had FAILED TO LOOK AT.
    ///
    /// `witnessed` is keyed by **IDENTITY**, and that is the whole point: every enforcement of this rule that came before
    /// was keyed by PATH, and a rename is precisely the event that changes the path. An id is the only key that survives one.
    ///
    /// It is PER-ROOT (per-root identity, C5): the witness is `RootedPageId(self.root, it.id)`, so an id read in root B
    /// refutes only an absence claimed in root B. A stale copy of one root's corpus mounted under ANOTHER root no longer
    /// holds up this root's legitimate deletes - the copy witnesses its OWN root's id, not this one's.
    ///
    /// Two residues, both correct rather than merely tolerated. An **UNMATERIALIZED** page carries no id in its bytes, so
    /// it cannot be witnessed this way at all and still splits on a move - its bytes cannot testify to which page they
    /// are, and a move really is indistinguishable from a delete-and-recreate (it SOFT-retires, so the old id answers 410,
    /// never 404). And a **COPY** carrying a live id refutes just as well as a move does - the two produce IDENTICAL
    /// observations, so telling them apart belongs to the rank policy and never to the admission oracle.
    // hazard 3: `witnessed` is only probed for membership, so a HashSet loses nothing Kotlin could observe.
    pub fn survives(&self, witnessed: &HashSet<RootedPageId>) -> Option<AbsenceProof> {
        if !self.source.inferred() || witnessed.is_empty() {
            // hazard 13: Kotlin returns `this`. This returns an equal clone; no caller compares the result by identity
            // (SqlDelightRetirementRepository.kt:99-111 compares cover counts).
            return Some(self.clone());
        }
        // hazard 3: Kotlin `filterNotTo(mutableSetOf())` fills a LinkedHashSet in `covers` order; the IndexSet keeps it.
        let gone: IndexSet<BindingRef> = self
            .covers
            .iter()
            .filter(|binding| {
                !witnessed.contains(&RootedPageId {
                    root: self.root.clone(),
                    id: binding.id,
                })
            })
            .cloned()
            .collect();
        // Kotlin's private `copy(covers = gone)`: the root, source and both stamps carry over unchanged.
        (!gone.is_empty()).then(|| AbsenceProof {
            root: self.root.clone(),
            source: self.source,
            observation_id: self.observation_id,
            binding_epoch: self.binding_epoch,
            covers: gone,
        })
    }

    /// Kotlin `AbsenceProof.accepted`: a proof whose absence was CAUSED or ACCEPTED rather than inferred.
    ///
    /// Kotlin's `require(!source.inferred)` is the type of `source`: [`AcceptedSource`] has no inferred variant.
    // hazard 11: Kotlin throws IllegalArgumentException on empty covers. AdminCommand.kt:86-97 (`run`'s `runCatching`)
    // contains it as `admin: unexpected failure` with exit code 1. Its one production caller, AdminCommand.kt:290,
    // passes a one-element set, so it cannot fire there.
    pub fn accepted(
        root: RootName,
        source: AcceptedSource,
        observation_id: ObservationId,
        binding_epoch: BindingEpoch,
        covers: IndexSet<BindingRef>,
    ) -> Result<AbsenceProof, AbsenceProofError> {
        AbsenceProof::new(root, source.into(), observation_id, binding_epoch, covers)
    }

    // Kotlin's one `inferred` factory took any `ProofSource` and both stamps, and refused an accepted source at run time
    // (AbsenceProof.kt:197). Here each inferred source has its own mint, which fixes the source by its name and takes
    // the absence pass's captured `PassStamps` in place of the stamps it captured, so neither an accepted source nor a
    // stamp read late can be passed. Only the absence pass holds a `PassStamps`. The exception is OBJECT_LIST's binding
    // epoch, which `object_list` takes from the caller's `ObjectManifest` (co-read with the manifest's rows at the LIST
    // boundary), so a manifest built with a later epoch would carry it.

    /// An EPOCH proof: the absence an unbroken observation epoch confirmed. The observation token is the one the epoch
    /// was opened under (the confirmation carries it); the binding epoch is the pass's capture.
    // A confirmation is never empty (`EpochConfirmation`'s constructor), so this mint has no `EmptyCovers` case.
    pub fn epoch(
        stamps: &PassStamps,
        root: RootName,
        confirmation: EpochConfirmation,
    ) -> AbsenceProof {
        let binding_epoch = stamps.binding_epoch(&root);
        AbsenceProof {
            root,
            source: ProofSource::Epoch,
            observation_id: confirmation.observation_id(),
            binding_epoch,
            covers: confirmation.gone().clone(),
        }
    }

    /// An OBJECT_LIST proof: the absence a complete bucket LIST under a trusted binding proved. The observation token is
    /// the pass's capture; the binding epoch is the manifest's, co-read with its rows at the LIST boundary (a later live
    /// read would absorb a rebind landing between the poll and the mint).
    // hazard 11: Kotlin's `require(covers.isNotEmpty())` throws IllegalArgumentException; here it is `Err(EmptyCovers)`.
    // The pass reads that as "mint nothing", which is Kotlin's `if (gone.isEmpty()) null` before the mint
    // (IndexBuilder.kt:369), so nothing above the pass sees it.
    pub fn object_list(
        stamps: &PassStamps,
        root: RootName,
        manifest: &ObjectManifest,
        covers: IndexSet<BindingRef>,
    ) -> Result<AbsenceProof, AbsenceProofError> {
        let observation_id = stamps.observation(&root);
        AbsenceProof::new(
            root,
            ProofSource::ObjectList,
            observation_id,
            manifest.binding_epoch,
            covers,
        )
    }

    /// A GIT proof: the absence a commit range on a head-stable pass proved. Both stamps are the pass's capture.
    // hazard 11: as `object_list`; the pass treats `EmptyCovers` as "mint nothing", Kotlin's `takeIf { it.isNotEmpty() }`
    // (IndexBuilder.kt:452).
    pub fn git(
        stamps: &PassStamps,
        root: RootName,
        covers: IndexSet<BindingRef>,
    ) -> Result<AbsenceProof, AbsenceProofError> {
        let observation_id = stamps.observation(&root);
        let binding_epoch = stamps.binding_epoch(&root);
        AbsenceProof::new(
            root,
            ProofSource::Git,
            observation_id,
            binding_epoch,
            covers,
        )
    }
}

/// A GIT-checkpoint advance (C4): move `root`'s recorded HEAD to `head` - but ONLY if `observation_id` AND
/// `binding_epoch` BOTH still equal the root's current tokens INSIDE the proof-apply transaction, the SAME two-token
/// freshness gate a proof rides, so a view revoked (or a binding re-created) between the mint and the apply advances
/// nothing.
///
/// It carries no bindings because it is not a reap. It is the record that says *"every committed deletion up to
/// `head` has been ACCOUNTED FOR"* - retired, refuted by a witness, or already gone - and it rides the same
/// transaction as the retirements it travels with, so the advance and the deletes it authorized share ONE
/// linearization point. That is what makes the crash semantics fall out: die before the commit and the next boot
/// re-diffs the identical range from the unmoved checkpoint; die after and the range is consumed with its deletions.
///
/// The advance is RESOLUTION-based, not reap-based: an EMPTY effective reap set still advances (a restored file
/// that pinned the checkpoint would otherwise re-diff an ever-growing range forever), while an UNREAD path in the
/// range withholds it (a page the walk saw and the read failed on is not accounted for). See the C4 mint.
///
/// **One stated residue, fail-closed:**
///  - **`head` is compared by STRING EQUALITY, so the G2 bracket has an ABA residue.** A mid-pass `A -> B -> A`
///    (a commit and a `reset --hard` back, inside one walk) reads A at both ends and the bracket sees nothing move.
///    The window is one pass wide and needs a history rewrite landing inside it; the alternative - a reflog walk
///    per pass - buys a narrower race at a cost the oracle is not worth. Named, not fixed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GitCheckpointAdvance {
    pub root: RootName,
    pub observation_id: ObservationId,
    pub binding_epoch: BindingEpoch,
    pub head: String,
}

/// What a pass actually SAW at one rooted path: the page was READ, and `observed_id` is the id its frontmatter
/// carried, or `None` when the file carries no PARSEABLE `id:`.
///
/// **`None` does NOT mean "unmaterialized".** It means the file has no usable id right now, and that covers three
/// different situations: a page that never had one (pre-materialized identity is path-keyed), a MATERIALIZED page
/// whose `id:` line was stripped or corrupted externally, and a value too malformed for `PageId::of`. Telling the
/// first apart from the second is precisely what `BindingVisibility::is_owner` needs the binding's `materialized`
/// flag for - conflate them in either direction and a durable permalink moves to the wrong page.
///
/// **The witness must carry IDENTITY, not just presence.** A bare path-witness cannot decide anything: the
/// supersession gate needs to know that the incumbent NO LONGER CARRIES the id, and reading a *path* does not
/// tell you the *id the file now holds*.
///
/// Absence from the witness map is NOT a licence. It means "we did not read this", which is exactly as
/// consistent with an unmounted disk as with a delete.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Witness {
    pub observed_id: Option<PageId>,
}

/// A tombstoned binding: the id is RESERVED within its root, and `/p/{root}/{id}` answers **410 Gone** naming
/// `path` rather than the 404 that tells an agent to drop its citation.
///
/// Tombstones live OUTSIDE the live `(root, path)` key space (their own table, keyed by `(root, id)` post-flip so
/// two roots may each tombstone the same id, C5), so ordinary path reuse - delete a page, later create a different
/// page at the same path - cannot collide with one. `path` is the LAST-KNOWN path, and it is deliberately NOT a
/// key: reuse is legal.
///
/// **Reclaim only at the page's OWN (root, path).** A retired id turning up at a different path is exactly as
/// likely to be a paste as a return, and a page that moved and a file that was COPIED are observationally
/// identical - so we must not guess. Returning to your own path is the one case that carries its own evidence.
/// Anyone else claiming the id WITHIN that root mints a fresh one and raises a `DuplicateId` (the same id in
/// another root is legal post-flip and claims nothing here, C5).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RetiredBinding {
    pub id: PageId,
    pub path: RootedPath,
    pub materialized: bool,
    pub retired_at: i64,
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::root::RootBinding;

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197b555-1111-7222-8333-444455556666";

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn id(text: &str) -> PageId {
        PageId::require(text).unwrap()
    }

    fn witness(root: &RootName, id: PageId) -> HashSet<RootedPageId> {
        HashSet::from([RootedPageId {
            root: root.clone(),
            id,
        }])
    }

    fn proof(source: ProofSource, root: &RootName, ids: &[PageId]) -> AbsenceProof {
        let covers: IndexSet<BindingRef> = ids
            .iter()
            .map(|&id| BindingRef {
                path: TreePath::require("guides/gone.md").unwrap(),
                id,
            })
            .collect();
        let (observation, epoch) = (ObservationId::new(1), BindingEpoch::new(0));
        let minted = match source {
            ProofSource::ApiDelete => AbsenceProof::accepted(
                root.clone(),
                AcceptedSource::ApiDelete,
                observation,
                epoch,
                covers,
            ),
            ProofSource::Operator => AbsenceProof::accepted(
                root.clone(),
                AcceptedSource::Operator,
                observation,
                epoch,
                covers,
            ),
            // Kotlin's tests mint these with `AbsenceProof.inferred` and any source. The EPOCH mint needs an
            // `EpochConfirmation`, which only `ObservationEpoch` builds, so the module-private constructor builds the
            // inferred proofs here; the mints themselves are tested below.
            ProofSource::Epoch | ProofSource::Git | ProofSource::ObjectList => {
                AbsenceProof::new(root.clone(), source, observation, epoch, covers)
            }
        };
        minted.unwrap()
    }

    #[test]
    fn accepted_rejects_empty_covers() {
        let refused = AbsenceProof::accepted(
            RootName::PRIMARY,
            AcceptedSource::Operator,
            ObservationId::new(1),
            BindingEpoch::new(0),
            IndexSet::new(),
        );
        assert_eq!(refused, Err(AbsenceProofError::EmptyCovers));
        assert_eq!(
            AbsenceProofError::EmptyCovers.to_string(),
            "a proof that covers nothing licenses nothing"
        );
    }

    #[test]
    fn an_inferred_proof_for_root_a_is_refuted_by_as_own_witness_of_the_id_survives_is_null() {
        let main = RootName::PRIMARY;
        let x = id(X);
        assert_eq!(
            proof(ProofSource::Epoch, &main, &[x]).survives(&witness(&main, x)),
            None
        );
    }

    #[test]
    fn per_root_the_same_id_witnessed_under_root_b_does_not_refute_an_inferred_absence_claimed_in_root_a()
     {
        let x = id(X);
        let p = proof(ProofSource::Epoch, &RootName::PRIMARY, &[x]);
        // Bare-id membership would refute this (the pre-C5 bug); the per-root witness keeps it alive.
        assert_eq!(p.survives(&witness(&extra(), x)), Some(p.clone()));
    }

    #[test]
    fn partial_only_the_witnessed_id_is_removed_the_rest_of_the_proof_survives() {
        let main = RootName::PRIMARY;
        let (x, y) = (id(X), id(Y));
        let survivor = proof(ProofSource::Epoch, &main, &[x, y])
            .survives(&witness(&main, x))
            .expect("the unwitnessed id survives");
        assert_eq!(
            survivor
                .covers()
                .iter()
                .map(|binding| binding.id)
                .collect::<Vec<_>>(),
            [y]
        );
    }

    #[test]
    fn a_non_inferred_proof_operator_survives_whole_even_when_its_own_root_witnesses_the_id_caused_not_inferred()
     {
        let main = RootName::PRIMARY;
        let x = id(X);
        let p = proof(ProofSource::Operator, &main, &[x]);
        assert_eq!(p.survives(&witness(&main, x)), Some(p.clone()));
    }

    #[test]
    fn an_empty_witness_never_refutes_anything_whatever_the_source() {
        let p = proof(ProofSource::Epoch, &RootName::PRIMARY, &[id(X)]);
        assert_eq!(p.survives(&HashSet::new()), Some(p.clone()));
    }

    #[test]
    fn survives_keeps_the_stamps_and_the_cover_order_of_what_is_left() {
        let main = RootName::PRIMARY;
        let ids = [id(Y), id(X), id("0197c4d5-1a2b-7c3d-8e4f-5a6b7c8d9e01")];
        let minted = AbsenceProof::new(
            main.clone(),
            ProofSource::Git,
            ObservationId::new(7),
            BindingEpoch::new(3),
            ids.iter()
                .map(|&id| BindingRef {
                    path: TreePath::require(&format!("{}.md", id.value())).unwrap(),
                    id,
                })
                .collect(),
        )
        .unwrap();
        let survivor = minted.survives(&witness(&main, ids[1])).unwrap();
        assert_eq!(
            survivor
                .covers()
                .iter()
                .map(|binding| binding.id)
                .collect::<Vec<_>>(),
            [ids[0], ids[2]]
        );
        assert_eq!(
            (
                survivor.root(),
                survivor.source(),
                survivor.observation_id(),
                survivor.binding_epoch()
            ),
            (
                &main,
                ProofSource::Git,
                ObservationId::new(7),
                BindingEpoch::new(3)
            )
        );
    }

    #[test]
    fn proof_sources_carry_the_kotlin_names_and_inferred_flags() {
        let all = [
            (ProofSource::ApiDelete, "API_DELETE", false),
            (ProofSource::Epoch, "EPOCH", true),
            (ProofSource::Git, "GIT", true),
            (ProofSource::ObjectList, "OBJECT_LIST", true),
            (ProofSource::Operator, "OPERATOR", false),
        ];
        for (source, name, inferred) in all {
            assert_eq!((source.name(), source.inferred()), (name, inferred));
        }
        assert_eq!(
            ProofSource::from(AcceptedSource::ApiDelete),
            ProofSource::ApiDelete
        );
        assert_eq!(
            ProofSource::from(AcceptedSource::Operator),
            ProofSource::Operator
        );
    }

    /// The pass's capture for the primary root: observation 1, binding epoch 0, as the Kotlin tests stamp.
    fn stamps() -> PassStamps {
        PassStamps::for_tests(
            HashMap::from([(RootName::PRIMARY, ObservationId::new(1))]),
            HashMap::from([(RootName::PRIMARY, BindingEpoch::new(0))]),
        )
    }

    fn manifest(epoch: i64) -> ObjectManifest {
        ObjectManifest {
            binding: RootBinding::new("s3://bucket/prefix"),
            listed: HashSet::new(),
            rows_at_start: IndexSet::new(),
            binding_epoch: BindingEpoch::new(epoch),
        }
    }

    fn gone(ids: &[PageId]) -> IndexSet<BindingRef> {
        ids.iter()
            .map(|&id| BindingRef {
                path: TreePath::require(&format!("{}.md", id.value())).unwrap(),
                id,
            })
            .collect()
    }

    // Kotlin passes EPOCH; the EPOCH mint takes an `EpochConfirmation`, which is never empty, so the empty-covers
    // refusal is asked of the two mints that take covers.
    #[test]
    fn inferred_rejects_empty_covers() {
        assert_eq!(
            AbsenceProof::object_list(&stamps(), RootName::PRIMARY, &manifest(0), IndexSet::new()),
            Err(AbsenceProofError::EmptyCovers)
        );
        assert_eq!(
            AbsenceProof::git(&stamps(), RootName::PRIMARY, IndexSet::new()),
            Err(AbsenceProofError::EmptyCovers)
        );
    }

    // Not in the Kotlin suite. Each inferred mint fixes its own source, and takes its stamps where the absence pass
    // takes them (IndexBuilder.kt:374-379, :453-459): OBJECT_LIST the pass's observation token and the manifest's
    // binding epoch, GIT both of the pass's stamps. The covers keep their order.
    #[test]
    fn each_inferred_mint_fixes_its_source_and_takes_its_stamps_from_the_pass() {
        let stamps = PassStamps::for_tests(
            HashMap::from([(RootName::PRIMARY, ObservationId::new(7))]),
            HashMap::from([(RootName::PRIMARY, BindingEpoch::new(3))]),
        );
        let covers = gone(&[id(Y), id(X)]);
        let listed =
            AbsenceProof::object_list(&stamps, RootName::PRIMARY, &manifest(11), covers.clone())
                .unwrap();
        assert_eq!(
            (
                listed.source(),
                listed.observation_id(),
                listed.binding_epoch()
            ),
            (
                ProofSource::ObjectList,
                ObservationId::new(7),
                BindingEpoch::new(11)
            )
        );
        let git = AbsenceProof::git(&stamps, RootName::PRIMARY, covers.clone()).unwrap();
        assert_eq!(
            (git.source(), git.observation_id(), git.binding_epoch()),
            (
                ProofSource::Git,
                ObservationId::new(7),
                BindingEpoch::new(3)
            )
        );
        for proof in [&listed, &git] {
            assert!(proof.source().inferred());
            assert_eq!(proof.root(), &RootName::PRIMARY);
            assert_eq!(
                proof.covers().iter().collect::<Vec<_>>(),
                covers.iter().collect::<Vec<_>>()
            );
        }
    }

    // Not in the Kotlin suite. Kotlin's `getValue` on a root the pass did not stamp throws NoSuchElementException with
    // this message; the pass never asks for one.
    #[test]
    #[should_panic(expected = "Key extra is missing in the map.")]
    fn a_mint_for_a_root_the_pass_did_not_stamp_is_a_broken_pass() {
        let _ = AbsenceProof::git(&stamps(), extra(), gone(&[id(X)]));
    }

    #[test]
    fn observation_id_next_adds_one_and_wraps_like_a_kotlin_long() {
        assert_eq!(ObservationId::new(41).next(), ObservationId::new(42));
        assert_eq!(ObservationId::new(i64::MAX).next().value(), i64::MIN);
    }
}
