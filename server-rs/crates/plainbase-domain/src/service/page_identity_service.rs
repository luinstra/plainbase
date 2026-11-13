//! Port of `server/src/main/kotlin/com/plainbase/domain/service/PageIdentityService.kt`.

use std::sync::Arc;

use indexmap::IndexMap;

use crate::model::{DuplicateId, IdentityIssue};
use crate::page::PageId;
use crate::root::{RootedPageId, RootedPath};
use crate::service::IdProvider;

/// How a page's resolved identity was chosen: provenance the caller persists and surfaces in `adopt`.
/// Nested under `PageIdentityService` in Kotlin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// A valid (canonical-shape, any version) frontmatter `id` was honored.
    Frontmatter,
    /// No valid frontmatter id; the existing `id_map` entry for this path was kept.
    IdMap,
    /// Neither source applied (or a duplicate was reassigned); a fresh UUIDv7 was minted.
    Minted,
}

/// A page's resolved identity plus any `issue` raised while resolving it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Assignment {
    pub id: PageId,
    pub source: Source,
    pub issue: Option<IdentityIssue>,
}

/// Pure precedence and duplicate-policy logic for assigning a page its identity.
/// No I/O and no persistence: the caller (`AdoptionPass`, `IndexBuilder`) supplies the inputs and persists the
/// resulting assignments and issues.
///
/// **Precedence (frozen):** a valid frontmatter `id` > an existing `id_map` entry > a freshly minted UUIDv7.
/// "Valid frontmatter `id`" means it matches the canonical 8-4-4-4-12 shape, any version. Anything else (for example
/// `1-1-1-1-1`, which `UUID.fromString` would leniently accept) is treated as **absent** and routed to the issues
/// list, never silently honored.
///
/// **Within-root duplicate policy (frozen):** when two paths under ONE root carry the same frontmatter `id` (a copied
/// file), the path already bound to that id keeps it; the other path gets a fresh UUIDv7 (not materialized) plus an
/// `IdentityIssue::DuplicateId` recording both paths. "Older path keeps the id" is operationalized as "previously-bound
/// path keeps it", which is deterministic without Git or mtime guesses.
/// **Rescan stability:** first detection mints fresh, but a subsequent rescan of the same conflict reuses this path's
/// existing `id_map` binding rather than minting anew, so the copy's `/p/{root}/{id}` permalink stays stable across
/// rescans (the still-conflicting file keeps raising the issue).
///
/// **Cross-root duplicates are legal (per-root identity):** the same frontmatter `id:` in two DIFFERENT
/// roots is not a contest, and both pages keep it, each answering its own `/p/{root}/{id}`. The `owner_of` seam is
/// root-scoped, so a returned owner always lives in the page's OWN root, and rank decides SOURCE precedence only.
///
/// A reassigning loser keeps its own `mapped_id` only when `owner_of` says that binding is still ITS to keep (nobody
/// else holds the id), else it MINTS FRESH. The gate closes two cases, and the second is why it is a gate and not an
/// id comparison:
///  - the prior-owner case, where the loser's own binding IS the contested id because it held that id under this
///    root before a same-root claimant won it this pass: reusing it would either key-complete the winner's fresh
///    row away (a silent within-root steal) or trip the snapshot's `(root, id)` uniqueness check (a rebuild crash);
///  - and the case a `mapped_id != contested id` check cannot see at all: the loser's binding names a DIFFERENT
///    id, which another claimant of this same pass has already won. Reusing it hands one id to two live pages -
///    the same crash, reached by a page that never contested that id.
///
/// Either way the mint is rescan-stable from the next pass on, since the fresh id becomes this path's binding.
///
/// **A mapped id is contestable too, and for the same reason.** The within-root duplicate loser above needed
/// a frontmatter id to lose the contest with; a page that carries NONE, but whose `id_map` row holds the
/// id an earlier claimant just won, loses it exactly as hard - so `owner_of` gates EVERY reuse of a
/// `mapped_id`, the no-frontmatter arm and both duplicate arms alike, and a taken id is reassigned (fresh
/// mint) with the issue recorded.
///
/// **This arm is why BOTH passes now resolve the whole corpus before they bind ANY of it.** A pass that
/// bound INLINE could never reach the check: the winner's key-complete bind had already swept the loser's
/// row, so `mapped_id` arrived null and the loser looked like a page that had never been seen before - a
/// silent fresh MINT, no duplicate detected, no issue recorded, and a durable permalink quietly moved off the
/// page that owned it. Reading the id_map as it stood BEFORE the pass touched it is what makes the beaten owner
/// visible as a beaten owner. Resolution therefore never depends on a side effect of the previous page's
/// bind - which is also what lets `AdoptionPass`'s read-only plan abort without a trace.
///
/// Pure domain code: no framework types appear here.
pub struct PageIdentityService {
    id_provider: Arc<dyn IdProvider>,
}

impl std::fmt::Debug for PageIdentityService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageIdentityService")
            .finish_non_exhaustive()
    }
}

impl PageIdentityService {
    pub fn new(id_provider: Arc<dyn IdProvider>) -> Self {
        Self { id_provider }
    }

    /// Resolves `path`'s identity under the frozen precedence.
    ///
    /// `raw_frontmatter_id` is the literal frontmatter `id` text as written, or `None` if absent. It is parsed through
    /// the canonical-shape gate (`PageId::of`). A present but shape-invalid value is treated as absent, and no issue is
    /// raised here: the invalid-id warning is the reader's per-page concern.
    ///
    /// `mapped_id` is the page's existing `id_map` entry, or `None` if unmapped.
    ///
    /// `owner_of` is the previously bound owner of a given id WITHIN this page's root, or `None` if that id is not yet
    /// bound to another live path under this root. This is the duplicate-detection seam. The caller threads its already
    /// assigned ids through this lookup, so a within-run duplicate is caught deterministically, and it applies the
    /// shared `BindingVisibility::is_owner` rule to id_map rows (liveness PLUS the path-reuse gate), so neither a
    /// detached binding nor a row whose file broke its materialized promise is treated as an owner. Because it is
    /// root-scoped, a returned owner is always in `path`'s own root: a cross-root duplicate is no longer a contest
    /// (per-root identity), so both roots keep the id. The lookup may fail (its store read can), and that failure is
    /// returned as `Err`, which is how Kotlin lets the exception escape this function.
    pub fn resolve<E, F>(
        &self,
        path: &RootedPath,
        raw_frontmatter_id: Option<&str>,
        mapped_id: Option<PageId>,
        mut owner_of: F,
    ) -> Result<Assignment, E>
    where
        F: FnMut(PageId) -> Result<Option<RootedPath>, E>,
    {
        match raw_frontmatter_id.and_then(PageId::of) {
            Some(frontmatter_id) => match owner_of(frontmatter_id)? {
                Some(owner) if owner != *path => {
                    self.duplicate(path, frontmatter_id, mapped_id, owner, &mut owner_of)
                }
                _ => Ok(Assignment {
                    id: frontmatter_id,
                    source: Source::Frontmatter,
                    issue: None,
                }),
            },
            None => match mapped_id {
                None => Ok(Assignment {
                    id: self.id_provider.next(),
                    source: Source::Minted,
                    issue: None,
                }),
                Some(mapped_id) => match owner_of(mapped_id)? {
                    Some(owner) if owner != *path => Ok(Assignment {
                        id: self.id_provider.next(),
                        source: Source::Minted,
                        issue: Some(IdentityIssue::DuplicateId(DuplicateId {
                            id: mapped_id,
                            root: path.root.clone(),
                            kept_path: owner.path,
                            reassigned_path: path.path.clone(),
                        })),
                    }),
                    _ => Ok(Assignment {
                        id: mapped_id,
                        source: Source::IdMap,
                        issue: None,
                    }),
                },
            },
        }
    }

    /// The duplicate branch: a valid frontmatter id already bound to ANOTHER path of the SAME root is a copied-file
    /// duplicate. Since `owner_of` is root-scoped, a returned owner is always in `path`'s own root. A cross-root
    /// duplicate is no longer a contest, both roots keep the id, so this is the ONLY arm. The previously-bound path
    /// keeps the id; this path reassigns. First detection mints fresh, but a rescan reuses this path's own id_map
    /// binding so `/p/{root}/{id}` stays stable.
    fn duplicate<E, F>(
        &self,
        path: &RootedPath,
        frontmatter_id: PageId,
        mapped_id: Option<PageId>,
        owner: RootedPath,
        owner_of: &mut F,
    ) -> Result<Assignment, E>
    where
        F: FnMut(PageId) -> Result<Option<RootedPath>, E>,
    {
        self.reassign(
            path,
            mapped_id,
            owner_of,
            IdentityIssue::DuplicateId(DuplicateId {
                id: frontmatter_id,
                root: path.root.clone(),
                kept_path: owner.path,
                reassigned_path: path.path.clone(),
            }),
        )
    }

    /// The ONE way a duplicate loser gets an identity: its own `id_map` binding when `owner_of` says that binding
    /// is still its to keep, else a fresh mint. This is the SAME gate `resolve`'s id_map arm applies, for the same
    /// reason (see the struct doc). A `mapped_id` some other claimant of this pass has already won is not a fallback.
    /// It is one id on two live pages IN ONE ROOT: a duplicate in the plan, and a `PageIndex` `by_rooted_id` crash the
    /// moment it is indexed.
    fn reassign<E, F>(
        &self,
        path: &RootedPath,
        mapped_id: Option<PageId>,
        owner_of: &mut F,
        issue: IdentityIssue,
    ) -> Result<Assignment, E>
    where
        F: FnMut(PageId) -> Result<Option<RootedPath>, E>,
    {
        // The gate is `owner == null || owner == path`: a binding this path already owns is kept, as is a free one.
        let kept = match mapped_id {
            Some(id) => match owner_of(id)? {
                Some(owner) if owner != *path => None,
                _ => Some(id),
            },
            None => None,
        };
        let (id, source) = match kept {
            Some(id) => (id, Source::IdMap),
            None => (self.id_provider.next(), Source::Minted),
        };
        Ok(Assignment {
            id,
            source,
            issue: Some(issue),
        })
    }
}

/// The refusal [`require_distinct_ids`] returns: one id names several pages in one root. The message is the Kotlin
/// `check` message, with the offending groups appended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "identity resolution produced ONE id for SEVERAL pages IN ONE ROOT, which no bind may make durable: {0}"
)]
pub struct DuplicateIdsInRoot(String);

/// The precondition BOTH resolve-then-bind passes (`IndexIdentityAssignments::resolve_identities` and `AdoptionPass`)
/// check immediately before they make a plan DURABLE: one id, one page. Every rule above is meant to guarantee it, and
/// the point of checking is that a rule can be wrong. `duplicate` reused a `mapped_id` blind for a whole release, and
/// nothing between there and the disk would have noticed.
///
/// It has to run BEFORE the binds, because a durable duplicate cannot be walked back. `id_map.bind` is key-complete
/// within a root, so a second bind of the same id in ONE root DELETES the first page's row. The only existing check
/// (`PageIndex`'s `by_rooted_id`) runs AFTER the whole loop: it throws on a snapshot whose rows are already rewritten,
/// and it throws again on every boot that follows. Failing HERE aborts this helper before its binds: the last-good
/// snapshot stands, while earlier durable coordinator effects, if any, remain, and the fault is loud, named, and
/// fixable.
///
/// The rule is PER ROOT (per-root identity): the same id in two DIFFERENT roots is legal, so the check groups by
/// `RootedPageId` (one id per page WITHIN a root), and a cross-root duplicate passes.
///
/// Returns [`DuplicateIdsInRoot`] where Kotlin's `check` throws: the bug is still reported loudly, but as an error
/// value, so the callers can contain it the way they contain the Kotlin exception.
// hazard 11: Kotlin throws IllegalStateException, and the callers contain it as an ordinary exception:
// RebuildScheduler.kt:84-90 logs it and keeps the alarm thread serving, WritePipeline.kt:262-268 answers
// WrittenButUnindexed and keeps the dirty mark, GuardedMutatingFacade.kt:561-567 answers WrittenButUnindexed, :590 and
// :607 swallow it, and the admin rescan (:621) reaches KtorServer.kt:605 as a 500. IndexBuilder's `@Synchronized`
// releases its monitor on the throw. The boot rebuild (Application.kt:501) and AdoptCommand.kt:281 let it out. This
// returns `Err`, so those ports contain it as they contain the Kotlin exception; a caller port must not `.expect()` it.
// Not traced: ReindexCommand.kt:210.
pub fn require_distinct_ids(plan: &IndexMap<RootedPath, PageId>) -> Result<(), DuplicateIdsInRoot> {
    // hazard 3: Kotlin's `groupBy` and `filterValues` keep first-seen order, and the message lists groups and paths in
    // that order, so the plan is an `IndexMap` and its iteration order is observable.
    let mut groups: IndexMap<RootedPageId, Vec<&RootedPath>> = IndexMap::new();
    for (path, id) in plan {
        groups
            .entry(RootedPageId {
                root: path.root.clone(),
                id: *id,
            })
            .or_default()
            .push(path);
    }
    let duplicates: Vec<String> = groups
        .iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(rooted, paths)| {
            let names: Vec<String> = paths.iter().map(|path| path.path.value()).collect();
            format!(
                "{} in '{}' -> {}",
                rooted.id.value(),
                rooted.root,
                names.join(", ")
            )
        })
        .collect();
    if duplicates.is_empty() {
        Ok(())
    } else {
        Err(DuplicateIdsInRoot(duplicates.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::content::TreePath;
    use crate::root::RootName;

    /// Kotlin `TestIdProvider`: the same deterministic sequence, starting at 1. `IdProvider::next` takes `&self`, so
    /// the counter sits behind an atomic.
    struct TestIdProvider {
        counter: AtomicU64,
    }

    impl IdProvider for TestIdProvider {
        fn next(&self) -> PageId {
            let n = self.counter.fetch_add(1, Ordering::Relaxed);
            PageId::require(&format!("01900000-0000-7000-8000-{n:012}")).unwrap()
        }
    }

    const CANONICAL: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    type Owner = Result<Option<RootedPath>, Infallible>;

    fn service() -> PageIdentityService {
        PageIdentityService::new(Arc::new(TestIdProvider {
            counter: AtomicU64::new(1),
        }))
    }

    fn valid_id() -> PageId {
        PageId::require(CANONICAL).unwrap()
    }

    fn stale_id() -> PageId {
        PageId::require("0197b111-2222-7333-8444-555566667777").unwrap()
    }

    fn rooted(root: RootName, raw: &str) -> RootedPath {
        RootedPath {
            root,
            path: TreePath::require(raw).unwrap(),
        }
    }

    fn path_a() -> RootedPath {
        rooted(RootName::PRIMARY, "guides/a.md")
    }

    fn path_b() -> RootedPath {
        rooted(RootName::PRIMARY, "guides/b.md")
    }

    fn path_x() -> RootedPath {
        rooted(RootName::require("extra").unwrap(), "guides/x.md")
    }

    fn no_owner(_: PageId) -> Owner {
        Ok(None)
    }

    /// `pathA` already owns `validId`.
    fn owned_by_a(id: PageId) -> Owner {
        Ok(if id == valid_id() {
            Some(path_a())
        } else {
            None
        })
    }

    fn duplicate_issue(assignment: &Assignment) -> &DuplicateId {
        match &assignment.issue {
            Some(IdentityIssue::DuplicateId(issue)) => issue,
            other => panic!("expected a DuplicateId, got {other:?}"),
        }
    }

    #[test]
    fn valid_frontmatter_id_wins_over_id_map_and_minting() {
        let a = service()
            .resolve(&path_a(), Some(CANONICAL), None, no_owner)
            .unwrap();
        assert_eq!(a.id, valid_id());
        assert_eq!(a.source, Source::Frontmatter);
        assert_eq!(a.issue, None);
    }

    #[test]
    fn a_shape_invalid_frontmatter_id_is_treated_as_absent_a4_spec_owned_validity_not_jdk_leniency()
    {
        // `1-1-1-1-1` is JDK-lenient-valid but not canonical-shape -> absent -> id_map entry kept.
        let mapped = PageId::require("f47ac10b-58cc-4372-a567-0e02b2c3d479").unwrap();
        let r = service()
            .resolve(&path_a(), Some("1-1-1-1-1"), Some(mapped), no_owner)
            .unwrap();
        assert_eq!(r.id, mapped);
        assert_eq!(r.source, Source::IdMap);
    }

    #[test]
    fn a_well_formed_v4_frontmatter_id_is_accepted_as_valid_identity_version_agnostic_owner_ruling()
    {
        let v4 = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
        let r = service()
            .resolve(&path_a(), Some(v4), None, no_owner)
            .unwrap();
        assert_eq!(r.source, Source::Frontmatter);
        assert_eq!(r.id, PageId::require(v4).unwrap());
    }

    #[test]
    fn no_valid_frontmatter_id_no_map_entry_a_fresh_uuidv7_is_minted() {
        let r = service().resolve(&path_a(), None, None, no_owner).unwrap();
        assert_eq!(r.source, Source::Minted);
    }

    #[test]
    fn no_valid_frontmatter_id_map_entry_present_the_map_entry_is_kept() {
        let r = service()
            .resolve(&path_a(), None, Some(valid_id()), no_owner)
            .unwrap();
        assert_eq!(r.id, valid_id());
        assert_eq!(r.source, Source::IdMap);
    }

    #[test]
    fn duplicate_frontmatter_id_copied_file_previously_bound_path_keeps_it_copy_gets_a_fresh_id_issue()
     {
        // pathA already owns validId; pathB carries the same frontmatter id.
        let r = service()
            .resolve(&path_b(), Some(CANONICAL), None, owned_by_a)
            .unwrap();
        assert_eq!(r.source, Source::Minted);
        assert_ne!(r.id, valid_id()); // freshly minted, not the duplicated id
        let issue = duplicate_issue(&r);
        assert_eq!(issue.id, valid_id());
        assert_eq!(issue.root, RootName::PRIMARY);
        assert_eq!(issue.kept_path, path_a().path);
        assert_eq!(issue.reassigned_path, path_b().path);
    }

    #[test]
    fn the_within_root_policy_ignores_supersedability_entirely_the_previously_bound_path_keeps_the_id_either_way()
     {
        // Same root, so no rank contest exists to gate - the copied-file rule is frozen and unconditional.
        let r = service()
            .resolve(&path_b(), Some(CANONICAL), None, owned_by_a)
            .unwrap();
        assert_eq!(r.source, Source::Minted);
        duplicate_issue(&r);
    }

    #[test]
    fn duplicate_rescan_is_stable_a_copy_with_an_existing_id_map_binding_keeps_it_source_id_map_no_fresh_mint()
     {
        // Run 2 of the copied-file scenario: pathB already carries an id_map binding from run 1's
        // reassignment, and still sees the conflicting frontmatter id owned by pathA. It must reuse
        // that binding (stable /p/{root}/{id}), not mint a new id - while still raising the duplicate issue.
        let reassigned = PageId::require("0197b111-2222-7333-8444-555566667777").unwrap();
        let r = service()
            .resolve(&path_b(), Some(CANONICAL), Some(reassigned), owned_by_a)
            .unwrap();
        assert_eq!(r.id, reassigned);
        assert_eq!(r.source, Source::IdMap);
        let issue = duplicate_issue(&r);
        assert_eq!(issue.id, valid_id());
        assert_eq!(issue.kept_path, path_a().path);
        assert_eq!(issue.reassigned_path, path_b().path);
    }

    #[test]
    fn frontmatter_id_already_bound_to_this_path_is_honored_re_adoption_not_a_duplicate() {
        let r = service()
            .resolve(&path_a(), Some(CANONICAL), None, owned_by_a)
            .unwrap();
        assert_eq!(r.source, Source::Frontmatter);
        assert_eq!(r.id, valid_id());
        assert_eq!(r.issue, None);
    }

    #[test]
    fn a_cross_root_duplicate_is_not_a_contest_per_root_identity_c5_both_roots_keep_the_same_id_no_issue()
     {
        // validId lives in main (pathA) AND extra (pathX). `owner_of` is ROOT-SCOPED in production, so resolving one
        // root's page never sees the other root's owner: main re-adopts its own id, extra keeps the SAME id, neither
        // reassigns and NO IdentityIssue is raised. This ONE case stands in for the cross-root rank-contest cases that
        // per-root identity removed (a single-root pin would go vacuously green - both roots are asserted here).
        let in_main = service()
            .resolve(&path_a(), Some(CANONICAL), None, owned_by_a)
            .unwrap();
        assert_eq!(in_main.id, valid_id());
        assert_eq!(in_main.source, Source::Frontmatter);
        assert_eq!(in_main.issue, None);

        let in_extra = service()
            .resolve(&path_x(), Some(CANONICAL), None, no_owner)
            .unwrap();
        assert_eq!(in_extra.id, valid_id()); // extra keeps validId too - both roots hold their own page under it
        assert_eq!(in_extra.source, Source::Frontmatter);
        assert_eq!(in_extra.issue, None);
    }

    #[test]
    fn within_root_loser_a_mapped_id_another_claimant_has_already_won_is_never_reused_it_mints_fresh()
     {
        // The reassign gate reads owner_of(mapped_id), not `mapped_id != contested`. Here pathA (same root) owns BOTH
        // the contested frontmatter id AND the stale id pathB's own id_map row still names, so pathB's stale mapped
        // id has been won by another live page: reusing it would hand one id to two live pages in one root. Mint fresh.
        let owners = |id: PageId| -> Owner {
            Ok(if id == valid_id() || id == stale_id() {
                Some(path_a())
            } else {
                None
            })
        };
        let r = service()
            .resolve(&path_b(), Some(CANONICAL), Some(stale_id()), owners)
            .unwrap();
        assert_eq!(r.source, Source::Minted);
        assert_ne!(r.id, stale_id());
        duplicate_issue(&r); // still the copied-file duplicate it is
    }

    // Rust-only. Reassign's own-binding arm: Kotlin PageIdentityService.kt:168 keeps a mapped id that this same path
    // owns (`owner == path`), and the duplicate is still recorded. The validator confirmed both sides give ID_MAP plus
    // a DuplicateId for this input. The Kotlin suite has no test for this arm.
    #[test]
    fn reassign_keeps_a_mapped_id_this_path_already_owns_and_still_records_the_duplicate() {
        // The frontmatter id is owned by pathA, so pathB is a duplicate loser. pathB's own stale binding is owned by
        // pathB itself, so the gate keeps it.
        let owners = |id: PageId| -> Owner {
            Ok(if id == valid_id() {
                Some(path_a())
            } else if id == stale_id() {
                Some(path_b())
            } else {
                None
            })
        };
        let r = service()
            .resolve(&path_b(), Some(CANONICAL), Some(stale_id()), owners)
            .unwrap();
        assert_eq!(r.id, stale_id());
        assert_eq!(r.source, Source::IdMap);
        let issue = duplicate_issue(&r);
        assert_eq!(issue.id, valid_id());
        assert_eq!(issue.kept_path, path_a().path);
        assert_eq!(issue.reassigned_path, path_b().path);
    }

    // Kotlin RequireDistinctIdsTest. The IndexBuilder and AdoptionPass cases are deferred, see the ledger.
    // The check is per root: it groups by (root, id), so the same id in two different roots is legal and a within-root
    // duplicate still fails. Driven at the function directly, the level at which per-root identity changed it.

    #[test]
    fn r14_the_same_id_in_two_different_roots_passes_a_cross_root_duplicate_is_legal_per_root() {
        let dup = PageId::require("01890a5d-ac96-774b-bcce-b302099a8057").unwrap();
        assert_eq!(
            require_distinct_ids(&IndexMap::from([
                (rooted(RootName::PRIMARY, "a.md"), dup),
                (rooted(RootName::require("extra").unwrap(), "b.md"), dup),
            ])),
            Ok(())
        );
    }

    #[test]
    fn r14_the_same_id_twice_in_one_root_still_throws_naming_one_id_for_several_pages() {
        let dup = PageId::require("01890a5d-ac96-774b-bcce-b302099a8057").unwrap();
        let refusal = require_distinct_ids(&IndexMap::from([
            (rooted(RootName::PRIMARY, "a.md"), dup),
            (rooted(RootName::PRIMARY, "b.md"), dup),
        ]))
        .expect_err("one id for two pages in one root must be refused");
        assert!(
            refusal
                .to_string()
                .contains("ONE id for SEVERAL pages IN ONE ROOT"),
            "{refusal}"
        );
    }

    // Not in the Kotlin suite. Pins the hazard 3 claim: the message lists duplicate groups, and the paths in each,
    // in plan insertion order, so a hash map would fail this.
    #[test]
    fn require_distinct_ids_names_duplicate_groups_in_plan_order() {
        let x = PageId::require("01890a5d-ac96-774b-bcce-b302099a8057").unwrap();
        let y = PageId::require(CANONICAL).unwrap();
        let plan = IndexMap::from([
            (rooted(RootName::PRIMARY, "z.md"), x),
            (rooted(RootName::PRIMARY, "a.md"), y),
            (rooted(RootName::PRIMARY, "m.md"), x),
            (rooted(RootName::PRIMARY, "n.md"), y),
        ]);
        let refusal =
            require_distinct_ids(&plan).expect_err("two groups of duplicates must be refused");
        assert_eq!(
            refusal.to_string(),
            format!(
                "identity resolution produced ONE id for SEVERAL pages IN ONE ROOT, which no bind may make durable: \
                 {} in 'docs' -> z.md, m.md; {} in 'docs' -> a.md, n.md",
                x.value(),
                y.value()
            )
        );
    }
}
