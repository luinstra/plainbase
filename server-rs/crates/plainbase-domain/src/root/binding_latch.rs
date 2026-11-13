//! Port of `server/src/main/kotlin/com/plainbase/domain/root/BindingLatch.kt`.

use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};

use crate::repository::{RootTopologyRepository, StoreError};
use crate::root::{
    AtRisk, BindingRef, BindingStatus, ObjectManifest, RootBinding, RootName, RootTopology,
    RootedPath, Witness,
};

/// **A successful complete bucket LIST is positive proof of absence - but only about the bucket it LISTED.** (C3)
///
/// That sentence is the whole of this class. A wrong bucket name, a wrong prefix, or credentials scoped to a different
/// EMPTY bucket produce a **successful empty LIST**, which reads as an authoritative "the corpus is gone" and deletes
/// everything, with no ceremony and no error, BY DESIGN. It is the bind-mount bug one level up: a readable, complete,
/// entirely valid view of the WRONG UNIVERSE, accepted as proof about the right one.
///
/// So a LIST is not authority. A LIST **under a binding we have verified is the same universe our rows describe** is:
///
/// ```text
/// UNRESOLVED --[every at-risk binding WITNESSED BY IDENTITY]--> TRUSTED   (or an operator accepts - C5)
///     mints NOTHING while it waits, across polls AND restarts.
///
/// TRUSTED --[a complete, generation-bound LIST]--> an OBJECT_LIST absence proof over rowsAtStart - listed
///     a DRAINED bucket under a TRUSTED binding reaps normally: that is an ordinary delete, and it converges.
///
/// any binding CHANGE --> UNRESOLVED, at_risk re-snapshotted, observation token revoked.
/// ```
///
/// **Witnessing by IDENTITY, not by name, and the difference is the corpus.** A bucket LIST returns keys and etags; it
/// does NOT return frontmatter ids. So "the LIST saw every at-risk path" proves nothing at all: a wrong bucket holding
/// IDENTICAL PATHS (a stale copy, a clone, a restore from somewhere else) satisfies it and promotes ITSELF to TRUSTED.
/// The witness must therefore carry the id the file actually holds ([`Witness::observed_id`]), which the rebuild already
/// reads for every page it scans. It costs nothing extra here, once, on the rarest event in the system - and it is the
/// event where being wrong costs the corpus.
///
/// **The honest residue, said out loud rather than papered over:** an UNMATERIALIZED page carries no id in its bytes,
/// so it cannot be witnessed this way at all. A root holding any of them can never earn TRUSTED by witness, and needs
/// the operator path (`plainbase root reconcile --accept`, C5). It still SERVES every page it can read; what it does
/// not get is the right to delete anything. That is the correct trade, and it is not a bug to be optimized away.
// hazard 12: no state of its own. Every fact lives behind the topology port, so the latch adds no lock.
pub struct BindingLatch {
    topology: Arc<dyn RootTopologyRepository>,
}

impl std::fmt::Debug for BindingLatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BindingLatch").finish_non_exhaustive()
    }
}

impl BindingLatch {
    pub fn new(topology: Arc<dyn RootTopologyRepository>) -> Self {
        BindingLatch { topology }
    }

    /// **BOOT: where this root now points.** Called once per root, BEFORE the first LIST, from the one place that knows
    /// the configured binding. First sight or ANY change latches [`BindingStatus::Unresolved`] with a fresh at-risk
    /// snapshot; an unchanged binding keeps whatever trust it had earned.
    ///
    /// The status comes back because the caller owes an UNRESOLVED binding one more thing: it must re-derive whatever
    /// DERIVED VIEW it serves that root from (the object backend's mirror), so that what the latch later witnesses is
    /// the tree we are now bound to rather than a cached copy of the one we used to be.
    // hazard 11: Kotlin throws from `observeBinding`. Its one production caller, `hydrateObjectMode`
    // (Application.kt:668), runs inside `runOwnedServer`'s try, and Application.kt:527-532 contains it as a
    // CONSTRUCTION failure: resources close and the server does not start.
    pub fn observe(
        &self,
        root: &RootName,
        binding: &RootBinding,
    ) -> Result<BindingStatus, StoreError> {
        let latched = self.topology.observe_binding(root, binding)?;
        match latched.status {
            BindingStatus::Trusted => {
                tracing::info!("root '{root}' is bound to a TRUSTED {}", binding.value())
            }
            BindingStatus::Unresolved => tracing::warn!(
                "root '{root}' is bound to an UNRESOLVED {} ({}): it will SERVE what it can read there, and it will \
                 PROVE NOTHING - no page of this root is deleted until every at-risk binding is witnessed by identity \
                 in that tree, or an operator accepts the difference",
                binding.value(),
                describe(&latched.at_risk)
            ),
        }
        Ok(latched.status)
    }

    /// **What a complete LIST under `manifest` proves gone for `root`** - and nothing else. Empty unless the binding is
    /// TRUSTED, which this attempts to earn first (`trusted`).
    ///
    /// `witnessed` is the pass's own witness map, carrying the id each page's bytes actually held. A page this pass
    /// READ is never covered: a witness is positive evidence of PRESENCE, and proving a page we are looking at to be
    /// absent is not a proof, it is a contradiction.
    // hazard 3: `witnessed` is only looked up here. It is an IndexMap because the pass hands over its own witness map
    // as is, and that map keeps the order it was read in (IndexBuilder.kt:188-192).
    // hazard 11: Kotlin throws from `topology` or `trust`. The rebuild calls this (IndexBuilder.kt:368) and lets it
    // escape `rebuild`, which RebuildScheduler.kt:84-90 contains as `scheduled rebuild failed`, WritePipeline.kt:262-269
    // as a create that is written but unindexed, and GuardedMutatingFacade.kt:561-567 as an asset that is written but
    // unindexed.
    pub fn proven(
        &self,
        root: &RootName,
        manifest: &ObjectManifest,
        witnessed: &IndexMap<RootedPath, Witness>,
    ) -> Result<IndexSet<BindingRef>, StoreError> {
        // no durable latch: no authority, ever
        let Some(latched) = self.topology.topology(root)? else {
            return Ok(IndexSet::new());
        };
        if manifest.binding != latched.binding {
            // A generation listed under a binding we are no longer latched to. It described a different universe, and
            // whatever it failed to see there says nothing about this one.
            tracing::warn!(
                "discarding root '{root}''s bucket listing: it was taken against {}, and the root is now bound to {}",
                manifest.binding.value(),
                latched.binding.value()
            );
            return Ok(IndexSet::new());
        }
        if !self.trusted(root, &latched, witnessed)? {
            return Ok(IndexSet::new());
        }
        // hazard 3: Kotlin `filterTo(mutableSetOf())` fills a LinkedHashSet in `rowsAtStart` order, and that order
        // becomes the OBJECT_LIST proof's covers; the IndexSet keeps it.
        let gone: IndexSet<BindingRef> = manifest
            .rows_at_start
            .iter()
            .filter(|binding| {
                !manifest.listed.contains(&binding.path)
                    && !witnessed.contains_key(&RootedPath {
                        root: root.clone(),
                        path: binding.path.clone(),
                    })
            })
            .cloned()
            .collect();
        if !gone.is_empty() {
            tracing::info!(
                "a complete LIST of root '{root}''s TRUSTED {} does not hold {} binding(s) it held when the listing \
                 began: they are DELETED - {}",
                latched.binding.value(),
                gone.len(),
                joined_paths(&gone)
            );
        }
        Ok(gone)
    }

    /// **The at-risk incumbents an UNRESOLVED `root` will not let a suspect tree DISPLACE**, keyed by the id each row
    /// still holds. Asked AFTER [`proven`](Self::proven), so a root that just earned its trust protects nothing.
    ///
    /// The latch was built to guard the ABSENCE half and this door sat open beside it: a DECOY tree whose files carry
    /// DIFFERENT ids at the same paths does not need an absence proof to destroy anything. Displacement is POSITIVE
    /// evidence ("we read the file, and it no longer holds that id"), so it retires the incumbent with no proof at all
    /// - turning every protected page into a 410 before the binding is trusted at all.
    ///
    /// "We saw it" only means something once we know WHAT WE ARE LOOKING AT.
    // hazard 11: Kotlin throws from `topology`. The rebuild calls this (IndexBuilder.kt:531) and lets it escape
    // `rebuild`, contained at the sites listed on `proven`.
    pub fn protects(&self, root: &RootName) -> Result<IndexSet<BindingRef>, StoreError> {
        let Some(latched) = self.topology.topology(root)? else {
            return Ok(IndexSet::new());
        };
        if latched.status == BindingStatus::Trusted {
            return Ok(IndexSet::new());
        }
        Ok(match latched.at_risk {
            AtRisk::Bindings { refs } => refs,
            // unknowable: it can satisfy nothing, and it can name nothing to protect
            AtRisk::Unreadable => IndexSet::new(),
        })
    }

    /// TRUSTED already, or earning it now: every at-risk binding witnessed BY IDENTITY in the tree we are now bound to.
    ///
    /// **"By identity" means "the recorded id, AT ITS RECORDED PATH"** - and that is a deliberate key choice, not an
    /// oversight, so it is worth naming. Its cost: a page RENAMED inside an otherwise legitimate tree can never satisfy
    /// the at-risk set by witness, so a rebind plus a rename needs the operator path (`plainbase root reconcile`). Its
    /// benefit is the reason we pay that: an id-ANYWHERE test would let a RESTRUCTURED CLONE - the same corpus, reorganised,
    /// restored from somewhere else - witness every at-risk id and promote ITSELF to TRUSTED, which is the wrong-universe
    /// bug wearing the fix's clothes. Trust is the one place we can afford to be strict, because it costs LIVENESS
    /// (a 503 and a ceremony) and never the corpus.
    ///
    /// That is the opposite trade from `IndexBuilder.refuted`, which asks "did we read that id ANYWHERE?" - and the two
    /// are consistent, because they answer opposite questions: REFUTING an absence is a claim that a page is PRESENT
    /// (weaker evidence is safe - it only ever declines to delete), while EARNING TRUST is a claim that we are looking at
    /// the right universe (weaker evidence is a corpus).
    fn trusted(
        &self,
        root: &RootName,
        latched: &RootTopology,
        witnessed: &IndexMap<RootedPath, Witness>,
    ) -> Result<bool, StoreError> {
        if latched.status == BindingStatus::Trusted {
            return Ok(true);
        }
        let AtRisk::Bindings { refs } = &latched.at_risk else {
            tracing::warn!(
                "root '{root}''s at-risk snapshot is UNREADABLE, so nothing can satisfy it: the binding stays UNRESOLVED \
                 and proves nothing. Run `plainbase root reconcile` to accept what is actually there."
            );
            return Ok(false);
        };
        // A missing witness and a witness with no id both fail, as Kotlin's `witnessed[..]?.observedId == it.id` does.
        let unwitnessed = refs
            .iter()
            .filter(|binding| {
                let key = RootedPath {
                    root: root.clone(),
                    path: binding.path.clone(),
                };
                witnessed.get(&key).and_then(|witness| witness.observed_id) != Some(binding.id)
            })
            .count();
        if unwitnessed > 0 {
            tracing::warn!(
                "root '{root}''s binding {} stays UNRESOLVED: {unwitnessed} of {} at-risk binding(s) are not witnessed \
                 BY IDENTITY there (the path is absent, or the file at it carries a different id - or none, which an \
                 UNMATERIALIZED page never can). It deletes NOTHING; the pages it cannot account for read 503 until \
                 they are seen again or an operator reconciles",
                latched.binding.value(),
                refs.len()
            );
            return Ok(false);
        }
        self.topology.trust(root)?;
        tracing::info!(
            "root '{root}' has WITNESSED all {} of its at-risk binding(s) BY IDENTITY in {}: the binding is TRUSTED, \
             and a complete LIST of it may now prove a page gone",
            refs.len(),
            latched.binding.value()
        );
        Ok(true)
    }
}

fn describe(at_risk: &AtRisk) -> String {
    match at_risk {
        AtRisk::Bindings { refs } if refs.is_empty() => "nothing was at risk - it holds no durable rows, so a wrong \
                                                         binding here costs an EMPTY site, never a lost one"
            .to_owned(),
        AtRisk::Bindings { refs } => format!("{} binding(s) at risk", refs.len()),
        AtRisk::Unreadable => {
            "its at-risk snapshot is UNREADABLE, and an unreadable snapshot can never be satisfied".to_owned()
        }
    }
}

/// Kotlin `joinToString { it.path.value }`: the default `", "` separator.
fn joined_paths(bindings: &IndexSet<BindingRef>) -> String {
    bindings
        .iter()
        .map(|binding| binding.path.value())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use super::*;
    use crate::content::TreePath;
    use crate::page::PageId;
    use crate::root::BindingEpoch;

    /// A topology row held in memory that counts `trust` calls and promotes the row, as the Kotlin test's
    /// `RecordingTopologyRepository` does.
    struct RecordingTopologyRepository {
        row: Mutex<RootTopology>,
        trust_calls: Mutex<usize>,
    }

    impl RecordingTopologyRepository {
        fn new(row: RootTopology) -> Arc<Self> {
            Arc::new(RecordingTopologyRepository {
                row: Mutex::new(row),
                trust_calls: Mutex::new(0),
            })
        }

        fn trust_calls(&self) -> usize {
            *self.trust_calls.lock().unwrap()
        }
    }

    impl RootTopologyRepository for RecordingTopologyRepository {
        fn topology(&self, root: &RootName) -> Result<Option<RootTopology>, StoreError> {
            let row = self.row.lock().unwrap();
            Ok((row.root == *root).then(|| row.clone()))
        }

        fn observe_binding(
            &self,
            _: &RootName,
            _: &RootBinding,
        ) -> Result<RootTopology, StoreError> {
            Ok(self.row.lock().unwrap().clone())
        }

        fn trust(&self, _: &RootName) -> Result<(), StoreError> {
            *self.trust_calls.lock().unwrap() += 1;
            self.row.lock().unwrap().status = BindingStatus::Trusted;
            Ok(())
        }
    }

    fn binding_ref(path: &str, id: &str) -> BindingRef {
        BindingRef {
            path: TreePath::require(path).unwrap(),
            id: PageId::require(id).unwrap(),
        }
    }

    fn manifest(
        binding: &RootBinding,
        listed: &[&str],
        rows_at_start: &[BindingRef],
    ) -> ObjectManifest {
        ObjectManifest {
            binding: binding.clone(),
            listed: listed
                .iter()
                .map(|path| TreePath::require(path).unwrap())
                .collect::<HashSet<_>>(),
            rows_at_start: rows_at_start.iter().cloned().collect(),
            binding_epoch: BindingEpoch::new(0),
        }
    }

    fn witness(root: &RootName, path: &str, observed: Option<&str>) -> (RootedPath, Witness) {
        (
            RootedPath {
                root: root.clone(),
                path: TreePath::require(path).unwrap(),
            },
            Witness {
                observed_id: observed.map(|id| PageId::require(id).unwrap()),
            },
        )
    }

    const D1: &str = "01900000-0000-7000-9000-0000000000d1";
    const D2: &str = "01900000-0000-7000-9000-0000000000d2";
    const D3: &str = "01900000-0000-7000-9000-0000000000d3";
    const C1: &str = "01900000-0000-7000-9000-0000000000c1";

    #[test]
    fn a_manifest_from_the_previous_binding_cannot_promote_the_currently_configured_binding() {
        let root = RootName::PRIMARY;
        let reference = binding_ref("guides/deploy.md", D1);
        let current = RootBinding::new("https://objects.example|current|");
        let stale = RootBinding::new("https://objects.example|previous|");
        let repository = RecordingTopologyRepository::new(RootTopology {
            root: root.clone(),
            binding: current,
            status: BindingStatus::Unresolved,
            at_risk: AtRisk::Bindings {
                refs: IndexSet::new(),
            },
        });

        let proven = BindingLatch::new(repository.clone())
            .proven(
                &root,
                &manifest(&stale, &[], &[reference]),
                &IndexMap::new(),
            )
            .unwrap();
        assert!(proven.is_empty());

        assert_eq!(repository.trust_calls(), 0);
        assert_eq!(
            repository.topology(&root).unwrap().unwrap().status,
            BindingStatus::Unresolved
        );
    }

    #[test]
    fn an_unreadable_at_risk_snapshot_proves_nothing_and_never_earns_trust() {
        let root = RootName::PRIMARY;
        let binding = RootBinding::new("https://objects.example|handbook|");
        let reference = binding_ref("guides/deploy.md", D1);
        let repository = RecordingTopologyRepository::new(RootTopology {
            root: root.clone(),
            binding: binding.clone(),
            status: BindingStatus::Unresolved,
            at_risk: AtRisk::Unreadable,
        });
        let latch = BindingLatch::new(repository.clone());

        let proven = latch
            .proven(
                &root,
                &manifest(&binding, &[], &[reference]),
                &IndexMap::new(),
            )
            .unwrap();

        assert!(proven.is_empty());
        assert_eq!(repository.trust_calls(), 0);
        assert_eq!(
            repository.topology(&root).unwrap().unwrap().status,
            BindingStatus::Unresolved
        );
        assert!(latch.protects(&root).unwrap().is_empty());
    }

    #[test]
    fn trust_needs_every_at_risk_id_at_its_recorded_path_and_then_the_list_covers_rows_in_their_order()
     {
        let root = RootName::PRIMARY;
        let binding = RootBinding::new("https://r2.example|handbook|");
        let (deploy, runbook, onboarding) = (
            binding_ref("guides/deploy.md", D1),
            binding_ref("guides/runbook.md", D2),
            binding_ref("onboarding.md", D3),
        );
        let at_risk: IndexSet<BindingRef> = [deploy.clone(), runbook.clone()].into_iter().collect();
        let repository = RecordingTopologyRepository::new(RootTopology {
            root: root.clone(),
            binding: binding.clone(),
            status: BindingStatus::Unresolved,
            at_risk: AtRisk::Bindings {
                refs: at_risk.clone(),
            },
        });
        let latch = BindingLatch::new(repository.clone());
        // Rows listed out of path order, so the covers' order can only come from `rows_at_start`.
        let rows = [onboarding.clone(), runbook.clone(), deploy.clone()];
        let drained = manifest(&binding, &["guides/runbook.md"], &rows);

        // The same paths carrying another page's id, or no id at all, are not the corpus.
        for decoy in [
            IndexMap::from([
                witness(&root, "guides/deploy.md", Some(C1)),
                witness(&root, "guides/runbook.md", Some(D2)),
            ]),
            IndexMap::from([
                witness(&root, "guides/deploy.md", None),
                witness(&root, "guides/runbook.md", Some(D2)),
            ]),
            IndexMap::from([witness(&root, "guides/runbook.md", Some(D2))]),
        ] {
            assert!(latch.proven(&root, &drained, &decoy).unwrap().is_empty());
            assert_eq!(latch.protects(&root).unwrap(), at_risk);
        }
        assert_eq!(repository.trust_calls(), 0);

        // Every at-risk id at its own path: the binding is trusted, once, and only the rows neither listed nor
        // witnessed are gone, in `rows_at_start` order.
        let identity = IndexMap::from([
            witness(&root, "guides/deploy.md", Some(D1)),
            witness(&root, "guides/runbook.md", Some(D2)),
        ]);
        let gone = latch.proven(&root, &drained, &identity).unwrap();
        assert_eq!(gone.iter().collect::<Vec<_>>(), [&onboarding]);
        assert_eq!(repository.trust_calls(), 1);
        assert!(latch.protects(&root).unwrap().is_empty());

        // Once trusted, it stays trusted without asking again, and with no witness both unlisted rows go, in order.
        let gone = latch.proven(&root, &drained, &IndexMap::new()).unwrap();
        assert_eq!(gone.into_iter().collect::<Vec<_>>(), [onboarding, deploy]);
        assert_eq!(repository.trust_calls(), 1);
    }

    #[test]
    fn a_root_with_no_durable_latch_proves_nothing_and_protects_nothing() {
        let binding = RootBinding::new("https://r2.example|handbook|");
        let repository = RecordingTopologyRepository::new(RootTopology {
            root: RootName::require("extra").unwrap(),
            binding: binding.clone(),
            status: BindingStatus::Trusted,
            at_risk: AtRisk::Bindings {
                refs: IndexSet::new(),
            },
        });
        let latch = BindingLatch::new(repository.clone());
        let rows = [binding_ref("guides/deploy.md", D1)];

        let proven = latch
            .proven(
                &RootName::PRIMARY,
                &manifest(&binding, &[], &rows),
                &IndexMap::new(),
            )
            .unwrap();

        assert!(proven.is_empty());
        assert!(latch.protects(&RootName::PRIMARY).unwrap().is_empty());
        assert_eq!(repository.trust_calls(), 0);
    }

    #[test]
    fn observe_returns_the_status_the_topology_latched() {
        let root = RootName::PRIMARY;
        let binding = RootBinding::new("/srv/handbook");
        for status in [BindingStatus::Unresolved, BindingStatus::Trusted] {
            let repository = RecordingTopologyRepository::new(RootTopology {
                root: root.clone(),
                binding: binding.clone(),
                status,
                at_risk: AtRisk::Bindings {
                    refs: IndexSet::new(),
                },
            });
            assert_eq!(
                BindingLatch::new(repository)
                    .observe(&root, &binding)
                    .unwrap(),
                status
            );
        }
    }
}
