//! Port of `server/src/main/kotlin/com/plainbase/domain/service/BindingVisibility.kt`.

use std::collections::HashSet;

use indexmap::IndexMap;

use crate::repository::{IdBinding, Supersession};
use crate::root::{RootName, RootedPath, Witness};

/// The ADR-0011 D16 ownership rule for a partial-visibility pass, shared by `IndexBuilder` and `AdoptionPass` so
/// the two cannot drift apart. Since C0 it is **WITNESS-granular, not root-granular**: "the root was scanned" is
/// not "this page was read", and the gap between those two sentences is where a corpus goes missing.
///
/// [`is_live`](BindingVisibility::is_live) - may the pass treat this binding as a live claim at all (does it enter the duplicate contest)?
///  - an ineligible binding remains a live identity owner. Configuration hides content; it does not free the page's
///    durable id for an included copy to take;
///  - a binding whose path this pass **WITNESSED** is live, whatever the file turned out to carry;
///  - a binding under a root ABSENT from a KNOWN registry is detached (D2; the boot detached-root WARN is
///    its visibility) and is not an owner at all. An EMPTY registry knows nothing and detaches nothing,
///    the same guard [`Supersession`](crate::repository::Supersession)'s detached arm carries;
///  - a binding under a root the pass could NOT LOOK AT is ALWAYS a live owner. The pass knows precisely
///    nothing about it, so treating its rows as detached would be an absence claim it has no evidence for.
///    The cross-root steal this arm was originally written against is unreachable now (`ownerOf` and `bind`
///    are both root-scoped, ADR-0012), and the arm is behaviourally REDUNDANT with [`Supersession`](crate::repository::Supersession), which
///    refuses an unscanned root's incumbent on an arm of its own - deleting this line changes no answer for
///    any input either pass can construct today (with a non-empty `proven` it would, since the gate's proven
///    arm precedes its unscanned one, but nothing passes `proven` yet). It
///    stays because the resolver must STATE the rule rather than inherit it from the gate's arm ORDER, the
///    same no-drift discipline the [`Supersession`](crate::repository::Supersession) paragraph below describes. Whether it is REACHED at all is
///    caller-specific: `IndexBuilder` counts only COMPLETE scans, so a page's own root can be missing from
///    the set, while `AdoptionPass` fixes that set to every source root at construction;
///  - and the case C0 exists for: a binding under a SCANNED root whose path the scan **did not find**. See
///    [`Supersession`](crate::repository::Supersession) - the answer turns on whether that id was ever IN THE FILE, and it is the only place left
///    in this codebase where "a scan did not see it" is allowed to mean anything at all.
///
/// [`Supersession`](crate::repository::Supersession) - may the pass TAKE that id away from the owner (the WITHIN-root contest; per-root identity
/// dissolved the cross-root one, ADR-0012), knowing the winner's key-complete bind DELETES the owner's
/// row? That is a NEGATIVE CLAIM about a page ("it no longer holds this
/// id"), so it needs authority like any other. The rule lives in ONE object that both this resolver and the bind
/// transaction consult: the repository cannot be talked into a supersession the domain would refuse, and the
/// domain cannot resolve one the repository would.
///
/// The outcomes compose: witnessed owner -> contestable within its OWN root, where §5.2 decides it (the
/// previously-bound path keeps the id; see [`IdMapRepository`](crate::repository::IdMapRepository)); unscanned-root
/// owner -> untouchable, the claimant always reassigns; unwitnessed MATERIALIZED owner -> the accepted move
/// residue, the id travels with the file;
/// unwitnessed UNMATERIALIZED owner -> untouchable, because that row is the ONLY record its id ever existed;
/// detached owner -> not an owner at all.
#[derive(Debug)]
pub struct BindingVisibility;

impl BindingVisibility {
    // hazard 3: the sets and the map are only probed (`contains`, `contains_key`, `get`, `is_empty`), never iterated,
    // so HashSet loses nothing Kotlin could observe. The witness map is an IndexMap only so the pass can hand
    // `BindingLatch::proven` and `is_owner` the same map without a conversion; neither iterates it. Kotlin's `witnessed.keys` view is the same membership.
    /// Kotlin defaults `eligible` to always-true. Rust has no default arguments, so callers pass `&|_| true` for that
    /// default.
    pub fn is_live(
        owner: &IdBinding,
        witnessed: &HashSet<RootedPath>,
        scanned_roots: &HashSet<RootName>,
        registered: &HashSet<RootName>,
        supersession: &Supersession,
        eligible: &dyn Fn(&RootedPath) -> bool,
    ) -> bool {
        Self::live(
            owner,
            |path| witnessed.contains(path),
            scanned_roots,
            registered,
            supersession,
            eligible,
        )
    }

    /// Does [`owner`](IdBinding) still own the id it is bound to, for a claimant resolving in the same root? The full question both passes ask:
    /// [`is_live`](Self::is_live) plus the path-reuse gate below. It lives here, taking the witness MAP, so the two passes cannot
    /// answer it differently - they did, and the divergence moved a permalink (see the note on `materialized`).
    ///
    /// **The path-reuse gate is ONE rule: a witnessed file can only disqualify an owner by BREAKING A PROMISE.**
    /// A MATERIALIZED binding asserts the id is in the file. If the file carries none, that assertion is false and
    /// the only explanation is that the path was REUSED - a different page sits there now. Nothing else a witness
    /// can show proves anything about ownership:
    ///  - UNMATERIALIZED and no `id:` - the page witnessing itself. Pre-materialized identity is path-keyed (§5.2),
    ///    so the id_map row IS its identity and the file was never expected to carry the id. A pasted copy
    ///    claiming it in frontmatter reassigns instead (master plan line 194).
    ///  - a DIFFERENT id in the file - the page is re-identifying itself. That TOMBSTONES the old id at this path
    ///    (`bind`'s displacement arm); it does not free it for a new claimant, and the tombstone reservation
    ///    refuses one. Treating it as freeing the id made the resolver promise an id the bind then refused, which
    ///    surfaced as a rebuild CRASH on a corpus where two files swap ids.
    ///
    /// Widen this to "the file does not carry the id" and the swap crash returns; narrow it to "the file carries a
    /// different id" and a newcomer at a vacated path keeps a moved page's id. Three rows in
    /// `IndexBuilderRescanTest` and `AdoptionPassTest` pin all three; back out any one clause and exactly one of
    /// them goes red.
    ///
    /// An UNWITNESSED owner is unchanged and fail-closed: absence is not evidence, so it stays an owner and
    /// [`is_live`](Self::is_live)/[`Supersession`](crate::repository::Supersession) decide it on the D16 rule alone.
    pub fn is_owner(
        owner: &IdBinding,
        witnessed: &IndexMap<RootedPath, Witness>,
        scanned_roots: &HashSet<RootName>,
        registered: &HashSet<RootName>,
        supersession: &Supersession,
        eligible: &dyn Fn(&RootedPath) -> bool,
    ) -> bool {
        if !Self::live(
            owner,
            |path| witnessed.contains_key(path),
            scanned_roots,
            registered,
            supersession,
            eligible,
        ) {
            return false;
        }
        let Some(seen) = witnessed.get(&owner.path) else {
            return true;
        };
        let broke_promise = seen.observed_id.is_none() && owner.materialized;
        !broke_promise
    }

    // The witnessed membership is a closure so that `is_owner` answers it from the map's keys without building a set
    // per call: Kotlin passes `witnessed.keys`, a free view, and a copy here would make each pass quadratic.
    fn live(
        owner: &IdBinding,
        is_witnessed: impl Fn(&RootedPath) -> bool,
        scanned_roots: &HashSet<RootName>,
        registered: &HashSet<RootName>,
        supersession: &Supersession,
        eligible: &dyn Fn(&RootedPath) -> bool,
    ) -> bool {
        if !eligible(&owner.path) {
            return true;
        }
        if is_witnessed(&owner.path) {
            return true;
        }
        // Guarded on a KNOWN registry, exactly as [`Supersession`](crate::repository::Supersession)'s detached arm is: an EMPTY `registered` means
        // nobody told us what is configured, and "I do not know" is not a licence to call every root detached.
        // Without the guard the two sides disagree on that input - this one calls the binding detached (not an
        // owner) while the gate refuses to displace an unmaterialized one - and a disagreement between them is
        // the `check(outcome is Bound)` crash. Unreachable while every caller passes `registry.roots`, which is
        // never empty; pinned anyway, because "unreachable today" is how the last two traps here were described.
        if !registered.is_empty() && !registered.contains(&owner.path.root) {
            return false;
        }
        if !scanned_roots.contains(&owner.path.root) {
            return true;
        }
        // A SCANNED root that did not turn this page up. It is NOT an owner exactly when its id is free to
        // travel with the file - which is the question [`Supersession`](crate::repository::Supersession) already answers, asked from the other
        // side. Keeping it as ONE question is what stops a page from being an untouchable owner here and a
        // supersedable one three lines later.
        !supersession.may_displace(owner)
    }
}

// The D16 classification table and the C0 supersession gate, tested DIRECTLY: this is where the truth table lives;
// the pass-level cases in IndexBuilderMultiRootTest and AdoptionPassTest prove each pass actually routes through it.
// `scanned_roots` says which roots the pass WALKED and `witnessed` says which PAGES it actually READ; every bug in the
// data-loss class lives in the gap between those two sentences.
#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use indexmap::IndexMap;

    use super::BindingVisibility;
    use crate::content::TreePath;
    use crate::page::PageId;
    use crate::repository::{IdBinding, Supersession};
    use crate::root::{RootName, RootedPath, Witness};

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

    fn here() -> RootedPath {
        RootedPath {
            root: main(),
            path: page(),
        }
    }

    fn witnessed() -> HashSet<RootedPath> {
        HashSet::from([here()])
    }

    fn scanned() -> HashSet<RootName> {
        HashSet::from([main()])
    }

    fn registered() -> HashSet<RootName> {
        HashSet::from([main(), extra()])
    }

    fn supersession() -> Supersession {
        Supersession::new(
            witnessed(),
            scanned(),
            registered(),
            HashSet::new(),
            Box::new(|_| true),
        )
    }

    fn is_live(owner: &IdBinding, gate: &Supersession) -> bool {
        BindingVisibility::is_live(
            owner,
            &witnessed(),
            &scanned(),
            &registered(),
            gate,
            &|_| true,
        )
    }

    fn is_owner(owner: &IdBinding, seen: &IndexMap<RootedPath, Witness>) -> bool {
        let gate = Supersession::new(
            seen.keys().cloned().collect(),
            scanned(),
            registered(),
            HashSet::new(),
            Box::new(|_| true),
        );
        BindingVisibility::is_owner(owner, seen, &scanned(), &registered(), &gate, &|_| true)
    }

    #[test]
    fn witnessed_page_a_live_owner() {
        assert!(is_live(&binding(main(), page(), true), &supersession()));
    }

    #[test]
    fn scanned_root_materialized_page_not_found_the_accepted_move_residue_not_an_owner_the_id_travels()
     {
        assert!(!is_live(&binding(main(), moved(), true), &supersession()));
    }

    #[test]
    fn scanned_root_unmaterialized_page_not_found_an_untouchable_owner_that_row_is_the_only_record_of_its_id()
     {
        assert!(is_live(&binding(main(), moved(), false), &supersession()));
    }

    #[test]
    fn unscanned_but_registered_root_always_an_untouchable_live_owner() {
        assert!(is_live(&binding(extra(), page(), true), &supersession()));
    }

    #[test]
    fn unregistered_root_detached_not_an_owner_at_all_d2_the_boot_warn_is_its_visibility() {
        assert!(!is_live(&binding(gone(), page(), true), &supersession()));
    }

    // ...but only against a KNOWN registry. With an empty one nothing is detached, because nothing is known -
    // the same guard `Supersession`'s detached arm carries. Without it the two sides answer differently on this
    // input (resolver: detached, so not an owner; gate: refuses to displace an unmaterialized incumbent), and a
    // resolver/bind disagreement is a `check(outcome is Bound)` crash rather than a wrong answer.
    #[test]
    fn an_empty_registry_detaches_nothing_i_do_not_know_is_never_a_licence_on_either_side() {
        let unknown = Supersession::new(
            HashSet::new(),
            HashSet::new(),
            HashSet::new(),
            HashSet::new(),
            Box::new(|_| true),
        );
        assert!(BindingVisibility::is_live(
            &binding(gone(), page(), true),
            &HashSet::new(),
            &HashSet::new(),
            &HashSet::new(),
            &unknown,
            &|_| true,
        ));
        assert!(!unknown.may_displace(&binding(gone(), page(), true)));
    }

    #[test]
    fn an_ineligible_incumbent_remains_an_identity_owner_but_is_not_supersedable() {
        let hidden = binding(main(), page(), true);
        let hidden_path = hidden.path.clone();
        let gate = Supersession::new(
            HashSet::from([hidden.path.clone()]),
            scanned(),
            registered(),
            HashSet::new(),
            Box::new(move |path| *path != hidden_path),
        );

        assert!(BindingVisibility::is_live(
            &hidden,
            &HashSet::from([hidden.path.clone()]),
            &scanned(),
            &registered(),
            &gate,
            &|path| *path != hidden.path,
        ));
        assert!(!gate.may_displace(&hidden));
    }

    // `is_owner` = `is_live` plus the path-reuse gate. The two passes each pin ONE row of this at the
    // pass level (a pasted copy, a moved page); the whole table belongs here, because the gate's entire job is
    // telling two different meanings of "the witnessed file carries no id" apart.
    //
    // NOT observable here, deliberately: a SHAPE-INVALID `id:` is collapsed to null by `PageId.of` when the
    // callers build the `Witness`, so by the time it reaches this predicate it is indistinguishable from a file
    // with no `id:` line at all - which is the correct bucket (an unparseable value does not keep the promise
    // materialization made) but cannot be asserted from here. Pin that at the pass level if it ever needs pinning.
    #[test]
    fn is_owner_a_witnessed_file_carrying_the_same_id_is_the_page_witnessing_itself_still_the_owner()
     {
        let seen = IndexMap::from([(
            here(),
            Witness {
                observed_id: Some(id()),
            },
        )]);
        assert!(is_owner(&binding(main(), page(), true), &seen));
    }

    // Re-identification, NOT path reuse: the page is still there, it is changing its own id. That TOMBSTONES the
    // old id rather than freeing it, so a claimant must lose the contest and reassign. Calling this "not an owner"
    // is what made the resolver promise an id the bind then refused, crashing the pass on an id swap.
    #[test]
    fn is_owner_a_witnessed_file_carrying_a_different_id_is_re_identification_the_incumbent_still_owns_the_old_id()
     {
        let other_id = PageId::require("0197b555-1111-7222-8333-444455556666").unwrap();
        let seen = IndexMap::from([(
            here(),
            Witness {
                observed_id: Some(other_id),
            },
        )]);
        assert!(is_owner(&binding(main(), page(), true), &seen));
        assert!(is_owner(&binding(main(), page(), false), &seen));
    }

    // The row the whole gate exists for: NO id in the file means path reuse ONLY if the binding promised one.
    #[test]
    fn is_owner_a_witnessed_file_carrying_no_id_is_reuse_only_when_the_binding_was_materialized() {
        let seen = IndexMap::from([(here(), Witness { observed_id: None })]);
        assert!(!is_owner(&binding(main(), page(), true), &seen));
        assert!(is_owner(&binding(main(), page(), false), &seen));
    }

    // Absence is not evidence: an unwitnessed owner never reaches the gate, so the D16/Supersession answer stands
    // exactly as it did before `is_owner` existed.
    #[test]
    fn is_owner_an_unwitnessed_owner_short_circuits_to_the_d16_rule_unchanged_by_the_gate() {
        let seen = IndexMap::new();
        // the accepted move residue
        assert!(!is_owner(&binding(main(), page(), true), &seen));
        // the row is the ONLY record of its id
        assert!(is_owner(&binding(main(), page(), false), &seen));
    }
}
