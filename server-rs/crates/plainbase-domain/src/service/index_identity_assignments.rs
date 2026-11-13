//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IndexIdentityAssignments.kt`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::model::IdentityIssue;
use crate::page::PageId;
use crate::repository::{BindOutcome, IdBinding, IdMapRepository, StoreError, Supersession};
use crate::root::{RootName, RootedPageId, RootedPath};
use crate::service::{
    Assignment, BindingVisibility, BindingWitness, Draft, DuplicateIdsInRoot, FrontmatterPatcher,
    Identity, PageIdentityService, Source, SourceScan, require_distinct_ids,
};

/// Why [`IndexIdentityAssignments::resolve_identities`] stopped. Binds and issues made before the failure stay durable.
#[derive(Debug, thiserror::Error)]
pub enum IdentityAssignmentError {
    /// The id map failed (a lookup, a bind or an issue write).
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The resolved plan names one id for several pages in one root; nothing was bound.
    #[error(transparent)]
    DuplicateIds(#[from] DuplicateIdsInRoot),
    /// The bind gate refused an id resolution awarded: the Kotlin `check` message, as rendered when it fired.
    #[error("{0}")]
    BindRefused(String),
}

/// Resolves one pass's identities before making the assignments durable.
pub struct IndexIdentityAssignments {
    id_map: Arc<dyn IdMapRepository>,
    identity: Arc<PageIdentityService>,
    patcher: Arc<FrontmatterPatcher>,
    eligible: Arc<dyn Fn(&RootedPath) -> bool + Send + Sync>,
}

impl std::fmt::Debug for IndexIdentityAssignments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexIdentityAssignments")
            .finish_non_exhaustive()
    }
}

impl IndexIdentityAssignments {
    pub fn new(
        id_map: Arc<dyn IdMapRepository>,
        identity: Arc<PageIdentityService>,
        patcher: Arc<FrontmatterPatcher>,
        eligible: Arc<dyn Fn(&RootedPath) -> bool + Send + Sync>,
    ) -> Self {
        IndexIdentityAssignments {
            id_map,
            identity,
            patcher,
            eligible,
        }
    }

    /// Resolves all drafts before binding, using the `AdoptionPass` RECORD order: roots by rank, then within each root
    /// frontmatter-carrying drafts first, then by path. Reading `mapped_id` before any binds preserves the beaten
    /// owner's identity evidence, so resolution computes its duplicate issue before the winner's bind removes the
    /// mapping. Identity is root-scoped (ADR-0012); rank orders roots but never transfers an id between them.
    ///
    /// `raised` accumulates this pass's issues for the index builder's rebuild; do not decode the legacy
    /// `id_map.issues()` rows here.
    ///
    /// `witness` is the absence pass's filtered witness map, which exists only once the pass has applied its proofs:
    /// binding can neither run before the apply nor be handed the full map the proofs were checked against.
    // hazard 11: Kotlin throws every failure out of here (the id map's, `requireDistinctIds`'s and the bind check's).
    // IndexBuilder.kt:233 does not catch them; RebuildScheduler.kt:84-89 logs a watcher rebuild's failure and keeps
    // serving, WritePipeline.kt:234-269 (create) and GuardedMutatingFacade.kt:561-567 (asset) contain a write's rebuild
    // as WrittenButUnindexed, and the admin rescan (GuardedMutatingFacade.kt:621) lets them out to the edge.
    pub fn resolve_identities(
        &self,
        scans: &[SourceScan],
        witness: &BindingWitness<'_>,
        scanned_roots: &HashSet<RootName>,
        registered_roots: &HashSet<RootName>,
        raised: &mut Vec<IdentityIssue>,
        allow_unchanged_confirmation: bool,
    ) -> Result<IndexMap<RootedPath, Identity>, IdentityAssignmentError> {
        // Share one [`Supersession`] between resolution and binding. Proofs are applied before this call, so their
        // bindings are gone; that ordering also lets the tombstone arm see this pass's retirements.
        let witnessed = witness.witnessed();
        let eligible = Arc::clone(&self.eligible);
        let supersession = Supersession::new(
            witnessed.keys().cloned().collect(),
            scanned_roots.clone(),
            registered_roots.clone(),
            HashSet::new(),
            Box::new(move |path| eligible(path)),
        );
        // hazard 3: Kotlin's HashMap; only looked up.
        let mut claimed: HashMap<RootedPageId, RootedPath> = HashMap::new();
        // hazard 3: Kotlin's LinkedHashMap; its order, rank-then-frontmatter-then-path, is the bind order.
        let mut resolved: IndexMap<RootedPath, Assignment> = IndexMap::new();
        for scan in scans {
            // Stable order keeps a valid frontmatter id with its page before an unmaterialized path reuse; the outer
            // loop preserves root rank.
            let mut precedence_ordered: Vec<&Draft> = scan.drafts.iter().collect();
            // hazard 2: Kotlin's `sortedBy` over a Boolean is a stable sort with false first; `bool`'s order and the
            // stable `sort_by_cached_key` give the same order.
            precedence_ordered.sort_by_cached_key(|draft| {
                self.patcher
                    .read_id_value(&draft.bytes)
                    .and_then(|raw| PageId::of(&raw))
                    .is_none()
            });
            for draft in precedence_ordered {
                let path = RootedPath {
                    root: scan.root.clone(),
                    path: draft.file.path.clone(),
                };
                let raw_frontmatter_id = self.patcher.read_id_value(&draft.bytes);
                // hazard 7: not a regex match; `find` is the id map lookup.
                let mapped_id = self.id_map.find(&path)?.map(|binding| binding.id);
                let assignment = self.identity.resolve(
                    &path,
                    raw_frontmatter_id.as_deref(),
                    mapped_id,
                    // Claims, live bindings, and tombstones are all root-scoped: cross-root duplicates are legal and
                    // retired ids remain reserved within their own root.
                    |id| {
                        let rooted = RootedPageId {
                            root: path.root.clone(),
                            id,
                        };
                        if let Some(owner) = claimed.get(&rooted) {
                            return Ok(Some(owner.clone()));
                        }
                        if let Some(binding) = self.id_map.binding_in_root(&path.root, id)?
                            && BindingVisibility::is_owner(
                                &binding,
                                witnessed,
                                scanned_roots,
                                registered_roots,
                                &supersession,
                                &*self.eligible,
                            )
                        {
                            return Ok(Some(binding.path));
                        }
                        Ok::<_, StoreError>(
                            self.id_map
                                .retired_at(&path.root, id)?
                                .map(|retired| retired.path),
                        )
                    },
                )?;
                claimed.insert(
                    RootedPageId {
                        root: path.root.clone(),
                        id: assignment.id,
                    },
                    path.clone(),
                );
                resolved.insert(path, assignment);
            }
        }

        // Check uniqueness before binding. Earlier coordinator effects may remain; no rollback is promised.
        require_distinct_ids(
            &resolved
                .iter()
                .map(|(path, assignment)| (path.clone(), assignment.id))
                .collect(),
        )?;

        let confirmed = allow_unchanged_confirmation
            && resolved.values().all(|assignment| {
                assignment.source == Source::Frontmatter && assignment.issue.is_none()
            })
            && self.id_map.confirm_unchanged_bindings(
                &resolved
                    .iter()
                    .map(|(path, assignment)| IdBinding {
                        path: path.clone(),
                        id: assignment.id,
                        materialized: true,
                    })
                    .collect::<Vec<_>>(),
            )?;
        if confirmed {
            return Ok(resolved
                .into_iter()
                .map(|(path, assignment)| {
                    let identity = Identity {
                        id: assignment.id,
                        materialized: true,
                    };
                    (path, identity)
                })
                .collect());
        }

        // hazard 3: Kotlin's HashMap, whose order nothing observes: its one caller looks pages up by path
        // (IndexSnapshotAssembler.kt:30). The bind order kept here is one order it could have.
        let mut identities = IndexMap::new();
        for (path, assignment) in resolved {
            let materialized = assignment.source == Source::Frontmatter;
            // Replay the resolved order so a winner's bind removes a stale row before the loser is rebound. A refusal
            // means resolution and binding disagree. Earlier binds may remain durable while the old snapshot stays
            // current.
            let outcome = self
                .id_map
                .bind(&path, assignment.id, materialized, &supersession)?;
            // hazard 11: Kotlin's `check` throws IllegalStateException; it is reached from a rebuild, so it is an `Err`
            // here, with the same message, which the callers named on this function contain.
            if let BindOutcome::Refused {
                held_by, retired, ..
            } = outcome
            {
                // hazard 13: Kotlin prints `heldBy`, a data class, with its generated `toString`.
                return Err(IdentityAssignmentError::BindRefused(format!(
                    "identity resolution awarded {} to {} in '{}', and the bind REFUSED it: held by \
                     RootedPath(root={}, path={}){}. The resolver and the bind gate disagree about who owns that id \
                     - no supersession is safe under that.",
                    assignment.id.value(),
                    path.path.value(),
                    path.root,
                    held_by.root,
                    held_by.path,
                    if retired { " (retired)" } else { "" },
                )));
            }
            if let Some(issue) = assignment.issue {
                self.record(raised, issue)?;
            }
            identities.insert(
                path,
                Identity {
                    id: assignment.id,
                    materialized,
                },
            );
        }
        Ok(identities)
    }

    /// Persists one identity issue, then appends it to the caller's accumulator immediately.
    fn record(
        &self,
        into: &mut Vec<IdentityIssue>,
        issue: IdentityIssue,
    ) -> Result<(), StoreError> {
        self.id_map.record(&issue)?;
        into.push(issue);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use indexmap::IndexSet;

    use super::*;
    use crate::content::{ContentFile, TreePath};
    use crate::model::{DuplicateId, PathSlugCollision};
    use crate::page::Frontmatter;
    use crate::repository::ClaimantState;
    use crate::root::{RetiredBinding, Witness};
    use crate::service::absence_classifier::tests::MemIdMap;
    use crate::service::{CanonicalUrlResult, IdProvider};

    /// Kotlin's `IdentityAssignmentsRecordingIdMap` over [`MemIdMap`] in place of the SQLDelight id map: it logs each
    /// successful bind and each issue write, keeps the issues, answers tombstones from a script, and can refuse one
    /// path's bind, fail every issue write, or answer the unchanged-bindings confirmation.
    #[derive(Default)]
    struct RecordingIdMap {
        inner: MemIdMap,
        events: Mutex<Vec<String>>,
        recorded: Mutex<Vec<IdentityIssue>>,
        retired: Vec<RetiredBinding>,
        /// (path, holder, retired)
        refusal: Option<(RootedPath, RootedPath, bool)>,
        record_failure: Option<String>,
        confirmation: Option<bool>,
        confirmations: Mutex<Vec<Vec<IdBinding>>>,
    }

    impl RecordingIdMap {
        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }
    }

    impl IdMapRepository for RecordingIdMap {
        fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
            self.inner.find(path)
        }
        fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
            self.inner.roots_holding_id(id)
        }
        fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
            self.inner.retired_roots_holding_id(id)
        }
        fn retired_at(
            &self,
            root: &RootName,
            id: PageId,
        ) -> Result<Option<RetiredBinding>, StoreError> {
            Ok(self
                .retired
                .iter()
                .find(|retired| retired.path.root == *root && retired.id == id)
                .cloned())
        }
        fn binding_in_root(
            &self,
            root: &RootName,
            id: PageId,
        ) -> Result<Option<IdBinding>, StoreError> {
            self.inner.binding_in_root(root, id)
        }
        fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
            self.inner.retired_unbound_ids()
        }
        fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
            self.inner.is_retired_unbound(rooted)
        }
        fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
            self.inner.retired_bindings()
        }
        fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
            self.inner.claimant_state(id)
        }
        fn bind(
            &self,
            path: &RootedPath,
            id: PageId,
            materialized: bool,
            supersession: &Supersession,
        ) -> Result<BindOutcome, StoreError> {
            let outcome = match &self.refusal {
                Some((refused, held_by, retired)) if refused == path => BindOutcome::Refused {
                    id,
                    held_by: held_by.clone(),
                    retired: *retired,
                },
                _ => self.inner.bind(path, id, materialized, supersession)?,
            };
            if outcome == BindOutcome::Bound {
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("bound:{}:{}", path.root, path.path));
            }
            Ok(outcome)
        }
        fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
            self.confirmations.lock().unwrap().push(expected.to_vec());
            Ok(self.confirmation.unwrap_or(false))
        }
        fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
            self.inner.mark_materialized(path)
        }
        fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
            self.inner.bindings()
        }
        fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
            self.inner.roots()
        }
        fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
            if let Some(message) = &self.record_failure {
                return Err(StoreError::new(message.clone()));
            }
            self.recorded.lock().unwrap().push(issue.clone());
            self.events
                .lock()
                .unwrap()
                .push(format!("record:{issue:?}"));
            Ok(())
        }
        fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
            Ok(self.recorded.lock().unwrap().clone())
        }
    }

    /// Kotlin `TestIdProvider`: a deterministic sequence from 1.
    struct Counter(AtomicU64);

    impl IdProvider for Counter {
        fn next(&self) -> PageId {
            let n = self.0.fetch_add(1, Ordering::Relaxed) + 1;
            PageId::require(&format!("01900000-0000-7000-8000-{n:012}")).unwrap()
        }
    }

    /// RequireDistinctIdsTest's broken provider: the same id for every page.
    struct Colliding;

    impl IdProvider for Colliding {
        fn next(&self) -> PageId {
            PageId::require("01890a5d-ac96-774b-bcce-b302099a8057").unwrap()
        }
    }

    const ID_MIXED_ANCHOR: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b58";
    const ID_OTHER: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b59";

    fn pid(raw: &str) -> PageId {
        PageId::require(raw).unwrap()
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn rooted(root: RootName, raw: &str) -> RootedPath {
        RootedPath {
            root,
            path: TreePath::require(raw).unwrap(),
        }
    }

    fn docs(raw: &str) -> RootedPath {
        rooted(RootName::PRIMARY, raw)
    }

    /// IndexIdentityAssignmentsTest.kt:462-465 `identityDraft`, with or without a frontmatter id line.
    fn draft(raw: &str, id: Option<&str>) -> Draft {
        let path = TreePath::require(raw).unwrap();
        let bytes = match id {
            Some(id) => format!("---\nid: {id}\n---\n"),
            None => "---\ntitle: none\n---\n".to_owned(),
        };
        Draft {
            file: ContentFile {
                raw_name: path.value(),
                path,
            },
            bytes: bytes.into_bytes(),
            frontmatter: Frontmatter::empty(),
        }
    }

    fn scan(root: RootName, drafts: Vec<Draft>) -> SourceScan {
        SourceScan {
            root,
            drafts,
            folders: Vec::new(),
            assets: IndexSet::new(),
            urls: CanonicalUrlResult {
                by_page: IndexMap::new(),
                issues: Vec::new(),
            },
            commits: IndexMap::new(),
            issues: Vec::new(),
            complete: true,
            page_reads_complete: true,
            unread: IndexSet::new(),
        }
    }

    /// Every draft witnessed with the id its bytes carry.
    fn witnessed(scans: &[SourceScan]) -> IndexMap<RootedPath, Witness> {
        let patcher = FrontmatterPatcher::default();
        scans
            .iter()
            .flat_map(|scan| {
                let patcher = &patcher;
                scan.drafts.iter().map(move |draft| {
                    let witness = Witness {
                        observed_id: patcher
                            .read_id_value(&draft.bytes)
                            .and_then(|raw| PageId::of(&raw)),
                    };
                    (rooted(scan.root.clone(), &draft.file.path.value()), witness)
                })
            })
            .collect()
    }

    fn roots(names: &[RootName]) -> HashSet<RootName> {
        names.iter().cloned().collect()
    }

    fn assignments(
        id_map: &Arc<RecordingIdMap>,
        ids: Arc<dyn IdProvider>,
    ) -> IndexIdentityAssignments {
        IndexIdentityAssignments::new(
            id_map.clone(),
            Arc::new(PageIdentityService::new(ids)),
            Arc::new(FrontmatterPatcher::default()),
            Arc::new(|_| true),
        )
    }

    fn counter() -> Arc<dyn IdProvider> {
        Arc::new(Counter(AtomicU64::new(0)))
    }

    /// Resolves `scans` with every draft witnessed and the primary root scanned and registered.
    fn resolve(
        helper: &IndexIdentityAssignments,
        scans: &[SourceScan],
        raised: &mut Vec<IdentityIssue>,
        allow_unchanged_confirmation: bool,
    ) -> Result<IndexMap<RootedPath, Identity>, IdentityAssignmentError> {
        let scanned = roots(&scans.iter().map(|s| s.root.clone()).collect::<Vec<_>>());
        helper.resolve_identities(
            scans,
            &BindingWitness::for_tests(witnessed(scans)),
            &scanned,
            &scanned,
            raised,
            allow_unchanged_confirmation,
        )
    }

    fn duplicate(id: &str, kept: &str, reassigned: &str) -> IdentityIssue {
        IdentityIssue::DuplicateId(DuplicateId {
            id: pid(id),
            root: RootName::PRIMARY,
            kept_path: TreePath::require(kept).unwrap(),
            reassigned_path: TreePath::require(reassigned).unwrap(),
        })
    }

    // Kotlin IndexIdentityAssignmentsTest. The id map is `MemIdMap` behind the recording decorator instead of the
    // SQLDelight repository; the test reads only the id map, as the Kotlin one does. A `Vec` cannot log its own appends,
    // so the Kotlin `record-start`/`record-complete`/`append` events become one `record:` event per issue write, and
    // persist-before-append is pinned by `a_failed_issue_write_stops_the_pass_before_the_issue_is_appended`.
    #[test]
    fn direct_helper_identity_issues_are_persisted_before_immediate_ordered_append() {
        let id_map = Arc::new(RecordingIdMap::default());
        let scan_issue = IdentityIssue::PathSlugCollision(PathSlugCollision {
            root: RootName::PRIMARY,
            kept_path: TreePath::require("anchor.md").unwrap(),
            loser_path: TreePath::require("copy-a.md").unwrap(),
        });
        let first_duplicate = duplicate(ID_MIXED_ANCHOR, "anchor.md", "copy-a.md");
        let second_duplicate = duplicate(ID_MIXED_ANCHOR, "anchor.md", "copy-b.md");
        let mut raised = vec![scan_issue.clone()];
        let paths = ["anchor.md", "copy-a.md", "copy-b.md"];
        let scans = vec![scan(
            RootName::PRIMARY,
            paths
                .iter()
                .map(|path| draft(path, Some(ID_MIXED_ANCHOR)))
                .collect(),
        )];
        let witnessed: IndexMap<RootedPath, Witness> = paths
            .iter()
            .map(|path| {
                let witness = Witness {
                    observed_id: Some(pid(ID_MIXED_ANCHOR)),
                };
                (docs(path), witness)
            })
            .collect();

        let assignments = assignments(&id_map, counter())
            .resolve_identities(
                &scans,
                &BindingWitness::for_tests(witnessed),
                &roots(&[RootName::PRIMARY]),
                &roots(&[RootName::PRIMARY]),
                &mut raised,
                false,
            )
            .unwrap();

        assert_eq!(
            raised,
            [
                scan_issue,
                first_duplicate.clone(),
                second_duplicate.clone()
            ]
        );
        assert_eq!(
            id_map.issues().unwrap(),
            [first_duplicate.clone(), second_duplicate.clone()]
        );
        let mut keys: Vec<String> = assignments.keys().map(|p| p.path.value()).collect();
        keys.sort();
        assert_eq!(keys, paths);
        assert_eq!(assignments[&docs("anchor.md")].id, pid(ID_MIXED_ANCHOR));
        let loser_ids: Vec<PageId> = ["copy-a.md", "copy-b.md"]
            .iter()
            .map(|path| assignments[&docs(path)].id)
            .collect();
        assert!(!loser_ids.contains(&pid(ID_MIXED_ANCHOR)));
        assert_ne!(loser_ids[0], loser_ids[1]);
        assert_eq!(
            id_map.events(),
            [
                "bound:docs:anchor.md".to_owned(),
                "bound:docs:copy-a.md".to_owned(),
                format!("record:{first_duplicate:?}"),
                "bound:docs:copy-b.md".to_owned(),
                format!("record:{second_duplicate:?}"),
            ]
        );
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:108-112: the issue is persisted, then appended; a failed write
    // ends the pass with the store's failure and nothing appended, while the bind before it stays.
    #[test]
    fn a_failed_issue_write_stops_the_pass_before_the_issue_is_appended() {
        let id_map = Arc::new(RecordingIdMap {
            record_failure: Some("database is locked".to_owned()),
            ..RecordingIdMap::default()
        });
        let scans = vec![scan(
            RootName::PRIMARY,
            vec![
                draft("anchor.md", Some(ID_MIXED_ANCHOR)),
                draft("copy-a.md", Some(ID_MIXED_ANCHOR)),
                draft("copy-b.md", Some(ID_MIXED_ANCHOR)),
            ],
        )];
        let mut raised = Vec::new();
        match resolve(&assignments(&id_map, counter()), &scans, &mut raised, false) {
            Err(IdentityAssignmentError::Store(failure)) => {
                assert_eq!(failure.to_string(), "database is locked")
            }
            other => panic!("expected the store's failure, got {other:?}"),
        }
        assert!(raised.is_empty());
        assert_eq!(
            id_map.events(),
            ["bound:docs:anchor.md", "bound:docs:copy-a.md"]
        );
        assert!(id_map.find(&docs("copy-b.md")).unwrap().is_none());
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:102 and :108-112: an issue is appended as soon as it is
    // persisted, before the next page binds (the Kotlin direct-helper events put `append:` for the first duplicate before
    // `bound:copy-b.md`, IndexIdentityAssignmentsTest.kt:425-435). A refusal at the next bind therefore leaves it in the
    // caller's accumulator.
    #[test]
    fn a_refused_bind_after_a_recorded_issue_leaves_that_issue_appended() {
        let id_map = Arc::new(RecordingIdMap {
            refusal: Some((docs("copy-b.md"), docs("anchor.md"), false)),
            ..RecordingIdMap::default()
        });
        let scan_issue = IdentityIssue::PathSlugCollision(PathSlugCollision {
            root: RootName::PRIMARY,
            kept_path: TreePath::require("anchor.md").unwrap(),
            loser_path: TreePath::require("copy-a.md").unwrap(),
        });
        let first_duplicate = duplicate(ID_MIXED_ANCHOR, "anchor.md", "copy-a.md");
        let mut raised = vec![scan_issue.clone()];
        let paths = ["anchor.md", "copy-a.md", "copy-b.md"];
        let scans = vec![scan(
            RootName::PRIMARY,
            paths
                .iter()
                .map(|path| draft(path, Some(ID_MIXED_ANCHOR)))
                .collect(),
        )];
        let witnessed: IndexMap<RootedPath, Witness> = paths
            .iter()
            .map(|path| {
                let witness = Witness {
                    observed_id: Some(pid(ID_MIXED_ANCHOR)),
                };
                (docs(path), witness)
            })
            .collect();

        let failure = assignments(&id_map, counter())
            .resolve_identities(
                &scans,
                &BindingWitness::for_tests(witnessed),
                &roots(&[RootName::PRIMARY]),
                &roots(&[RootName::PRIMARY]),
                &mut raised,
                false,
            )
            .unwrap_err();

        assert!(matches!(failure, IdentityAssignmentError::BindRefused(_)));
        assert_eq!(raised, [scan_issue, first_duplicate.clone()]);
        assert_eq!(
            id_map.issues().unwrap(),
            std::slice::from_ref(&first_duplicate)
        );
        assert_eq!(
            id_map.events(),
            [
                "bound:docs:anchor.md".to_owned(),
                "bound:docs:copy-a.md".to_owned(),
                format!("record:{first_duplicate:?}"),
            ]
        );
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:95-101: a refused bind is an `Err` carrying the Kotlin
    // `check` message (IndexIdentityAssignmentsTest.kt:478-480 builds the same text), with " (retired)" for a
    // tombstone holder; the binds before it stay and nothing after it binds.
    #[test]
    fn a_refused_bind_is_the_check_message_and_leaves_the_earlier_binds() {
        for (retired, suffix) in [(false, ""), (true, " (retired)")] {
            let id_map = Arc::new(RecordingIdMap {
                refusal: Some((docs("b.md"), docs("z-anchor.md"), retired)),
                ..RecordingIdMap::default()
            });
            let scans = vec![scan(
                RootName::PRIMARY,
                vec![
                    draft("a.md", Some(ID_MIXED_ANCHOR)),
                    draft("b.md", Some(ID_OTHER)),
                    draft("c.md", None),
                ],
            )];
            let failure = resolve(
                &assignments(&id_map, counter()),
                &scans,
                &mut Vec::new(),
                false,
            )
            .unwrap_err();
            assert!(matches!(failure, IdentityAssignmentError::BindRefused(_)));
            assert_eq!(
                failure.to_string(),
                format!(
                    "identity resolution awarded {ID_OTHER} to b.md in 'docs', and the bind REFUSED it: held by \
                     RootedPath(root=docs, path=z-anchor.md){suffix}. The resolver and the bind gate disagree about \
                     who owns that id - no supersession is safe under that."
                )
            );
            assert_eq!(id_map.events(), ["bound:docs:a.md"]);
            assert!(id_map.find(&docs("c.md")).unwrap().is_none());
        }
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:75-76: a plan with one id for two pages in one root is refused
    // before any bind, with RequireDistinctIdsTest's broken provider.
    #[test]
    fn a_plan_with_one_id_for_two_pages_is_refused_before_any_bind() {
        let id_map = Arc::new(RecordingIdMap::default());
        let scans = vec![scan(
            RootName::PRIMARY,
            vec![draft("alpha.md", None), draft("beta.md", None)],
        )];
        let failure = resolve(
            &assignments(&id_map, Arc::new(Colliding)),
            &scans,
            &mut Vec::new(),
            false,
        )
        .unwrap_err();
        assert!(matches!(failure, IdentityAssignmentError::DuplicateIds(_)));
        assert!(
            failure
                .to_string()
                .contains("ONE id for SEVERAL pages IN ONE ROOT")
        );
        assert!(id_map.events().is_empty());
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:78-87: the confirmation is asked only when allowed and every
    // assignment is a clean frontmatter one; a confirmed pass binds nothing and answers every page materialized, and a
    // refused one falls back to the ordered binds.
    #[test]
    fn the_unchanged_confirmation_is_asked_only_for_an_allowed_clean_frontmatter_plan() {
        let clean = vec![scan(
            RootName::PRIMARY,
            vec![
                draft("b.md", Some(ID_OTHER)),
                draft("a.md", Some(ID_MIXED_ANCHOR)),
            ],
        )];
        let confirming = Arc::new(RecordingIdMap {
            confirmation: Some(true),
            ..RecordingIdMap::default()
        });
        let identities = resolve(
            &assignments(&confirming, counter()),
            &clean,
            &mut Vec::new(),
            true,
        )
        .unwrap();
        assert!(confirming.events().is_empty());
        assert_eq!(
            *confirming.confirmations.lock().unwrap(),
            vec![vec![
                IdBinding {
                    path: docs("b.md"),
                    id: pid(ID_OTHER),
                    materialized: true
                },
                IdBinding {
                    path: docs("a.md"),
                    id: pid(ID_MIXED_ANCHOR),
                    materialized: true
                },
            ]]
        );
        assert!(identities.values().all(|identity| identity.materialized));
        assert_eq!(identities[&docs("a.md")].id, pid(ID_MIXED_ANCHOR));

        let refusing = Arc::new(RecordingIdMap {
            confirmation: Some(false),
            ..RecordingIdMap::default()
        });
        resolve(
            &assignments(&refusing, counter()),
            &clean,
            &mut Vec::new(),
            true,
        )
        .unwrap();
        assert_eq!(refusing.confirmations.lock().unwrap().len(), 1);
        assert_eq!(refusing.events(), ["bound:docs:b.md", "bound:docs:a.md"]);

        let not_allowed = Arc::new(RecordingIdMap {
            confirmation: Some(true),
            ..RecordingIdMap::default()
        });
        resolve(
            &assignments(&not_allowed, counter()),
            &clean,
            &mut Vec::new(),
            false,
        )
        .unwrap();
        assert!(not_allowed.confirmations.lock().unwrap().is_empty());
        assert_eq!(not_allowed.events().len(), 2);

        let minted = vec![scan(
            RootName::PRIMARY,
            vec![draft("a.md", Some(ID_MIXED_ANCHOR)), draft("n.md", None)],
        )];
        let unclean = Arc::new(RecordingIdMap {
            confirmation: Some(true),
            ..RecordingIdMap::default()
        });
        let identities = resolve(
            &assignments(&unclean, counter()),
            &minted,
            &mut Vec::new(),
            true,
        )
        .unwrap();
        assert!(unclean.confirmations.lock().unwrap().is_empty());
        assert!(identities[&docs("a.md")].materialized);
        assert!(!identities[&docs("n.md")].materialized);
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:46-52: roots keep scan (rank) order, and within a root the
    // drafts with a valid frontmatter id resolve and bind first, each group in its scan order; a shape-invalid id
    // counts as none.
    #[test]
    fn drafts_with_a_valid_frontmatter_id_resolve_and_bind_first_within_each_root() {
        let id_map = Arc::new(RecordingIdMap::default());
        let scans = vec![
            scan(
                RootName::PRIMARY,
                vec![
                    draft("a.md", None),
                    draft("b.md", Some(ID_MIXED_ANCHOR)),
                    draft("c.md", Some("1-1-1-1-1")),
                    draft("d.md", Some(ID_OTHER)),
                ],
            ),
            scan(
                extra(),
                vec![draft("e.md", None), draft("f.md", Some(ID_MIXED_ANCHOR))],
            ),
        ];
        let identities = resolve(
            &assignments(&id_map, counter()),
            &scans,
            &mut Vec::new(),
            false,
        )
        .unwrap();
        let order = [
            "bound:docs:b.md",
            "bound:docs:d.md",
            "bound:docs:a.md",
            "bound:docs:c.md",
            "bound:extra:f.md",
            "bound:extra:e.md",
        ];
        assert_eq!(id_map.events(), order);
        assert_eq!(
            identities
                .keys()
                .map(|p| format!("bound:{}:{}", p.root, p.path))
                .collect::<Vec<_>>(),
            order
        );
        // A cross-root duplicate is legal: both roots keep the id.
        assert_eq!(identities[&docs("b.md")].id, pid(ID_MIXED_ANCHOR));
        assert_eq!(
            identities[&rooted(extra(), "f.md")].id,
            pid(ID_MIXED_ANCHOR)
        );
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:60-67: the owner lookup asks this pass's claims, then a live
    // binding that is still its owner, then the root's tombstone. A live binding that broke its materialized promise
    // (witnessed without the id) is not an owner, so the lookup falls through to the tombstone; one that kept it wins.
    #[test]
    fn the_owner_lookup_falls_through_a_disqualified_live_binding_to_the_tombstone() {
        for (materialized, kept) in [(true, "tomb.md"), (false, "live.md")] {
            let id_map = Arc::new(RecordingIdMap {
                retired: vec![RetiredBinding {
                    id: pid(ID_MIXED_ANCHOR),
                    path: docs("tomb.md"),
                    materialized: true,
                    retired_at: 0,
                }],
                ..RecordingIdMap::default()
            });
            id_map
                .inner
                .bind(
                    &docs("live.md"),
                    pid(ID_MIXED_ANCHOR),
                    materialized,
                    &Supersession::none(),
                )
                .unwrap();
            let scans = vec![scan(
                RootName::PRIMARY,
                vec![draft("new.md", Some(ID_MIXED_ANCHOR))],
            )];
            let mut witnessed = witnessed(&scans);
            witnessed.insert(docs("live.md"), Witness { observed_id: None });
            let mut raised = Vec::new();
            let identities = assignments(&id_map, counter())
                .resolve_identities(
                    &scans,
                    &BindingWitness::for_tests(witnessed),
                    &roots(&[RootName::PRIMARY]),
                    &roots(&[RootName::PRIMARY]),
                    &mut raised,
                    false,
                )
                .unwrap();
            assert_eq!(raised, [duplicate(ID_MIXED_ANCHOR, kept, "new.md")]);
            assert_ne!(identities[&docs("new.md")].id, pid(ID_MIXED_ANCHOR));
            assert!(!identities[&docs("new.md")].materialized);
        }
    }

    // Not in the Kotlin suite. IndexIdentityAssignments.kt:57: an id map failure on the pre-bind lookup ends the pass as
    // the store's failure, before anything is bound.
    #[test]
    fn an_id_map_failure_while_resolving_is_the_stores_failure() {
        let id_map = Arc::new(RecordingIdMap {
            inner: MemIdMap::failing("disk I/O error"),
            ..RecordingIdMap::default()
        });
        let scans = vec![scan(RootName::PRIMARY, vec![draft("a.md", None)])];
        match resolve(
            &assignments(&id_map, counter()),
            &scans,
            &mut Vec::new(),
            false,
        ) {
            Err(IdentityAssignmentError::Store(failure)) => {
                assert_eq!(failure.to_string(), "disk I/O error")
            }
            other => panic!("expected the store's failure, got {other:?}"),
        }
        assert!(id_map.events().is_empty());
    }
}
