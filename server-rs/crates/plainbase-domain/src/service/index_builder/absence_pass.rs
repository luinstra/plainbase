//! Part of the port of `server/src/main/kotlin/com/plainbase/domain/service/IndexBuilder.kt`: the absence pass
//! (Kotlin's private nested `AbsencePass`, :320-517, with the steps of `rebuildInternal` it brackets, :174-223, and
//! `confirmEpochs` and `suspectDrafts`, :296-317 and :527-535).
//!
//! The pass is driven through three stages, each consuming the one before: [`Captured`] (freshness stamps, read before
//! any evidence), [`Scanned`] (the evidence, read by the pass itself), and [`Applied`] (proofs minted and applied). Only
//! code holding a [`PassStamps`] can mint an inferred absence proof or widen an observation epoch, and only
//! [`Captured::capture`] builds one. For callers outside this module, the types prevent supplying evidence read before
//! the stamps, replacing a captured stamp with a late read, or binding identities before proofs are applied. Within
//! this module those ordering rules still require review. The one stamp outside that rule is OBJECT_LIST's binding
//! epoch, which comes from the caller's `ObjectManifest` (co-read with the manifest's rows at the LIST boundary by the
//! object store), so it is a value the pass is handed, not one it captures.
//!
//! After the capture, the stages hold narrow views of their collaborators (the inner module `views`), as Kotlin's pass
//! held method references (IndexBuilder.kt:322-330): no stage after the scan can reach an epoch, a repository's token
//! reads or revoke, a bind, or a content store.

use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::mem;

use indexmap::{IndexMap, IndexSet};

use self::views::{Durable, Epochs, GitReads, Latch, Retirements, StableHead};
use super::{IndexBuilderSource, is_local};
use crate::content::TreePath;
use crate::page::PageId;
use crate::repository::{IdMapRepository, RetirementRepository};
use crate::root::{
    AbsenceProof, BindingEpoch, BindingLatch, BindingRef, BreakCause, EpochConfirmation,
    GitCheckpointAdvance, ObjectManifest, ObservationEpoch, ObservationId, RootBackend, RootName,
    RootedPageId, RootedPath, Witness,
};
use crate::service::{FrontmatterPatcher, IndexSourceReader, ServiceError, SourceScan};

/// The freshness stamps one pass captured BEFORE it read any evidence: each source root's observation token and each
/// local root's binding epoch. Holding one is the licence to mint an inferred absence proof
/// ([`AbsenceProof::epoch`], [`AbsenceProof::object_list`], [`AbsenceProof::git`]) and to fold a scan into an
/// observation epoch ([`ObservationEpoch::scanned`]).
///
/// Reading it is public; building it is not. The fields are private, there is no `Clone` and no `Default`, and the only
/// constructor runs inside [`Captured::capture`], so a stamp can never be taken late: re-reading a token after the
/// epoch open could absorb a concurrent break, and a late binding stamp could absorb a rebind that should invalidate the
/// proof. Kotlin kept this by convention, and a stamp taken too late shipped as a wrong reap six times
/// (AbsenceInterleavingHarnessTest.kt:45-48).
// hazard 13: Kotlin's `@OptIn(InferredProofMint::class)` on `AbsencePass` (IndexBuilder.kt:320) names a class as a
// compile-time opt-in, not for reflection; this type takes the opt-in's place.
pub struct PassStamps {
    // hazard 3: Kotlin's `associate` (IndexBuilder.kt:490, :493) builds LinkedHashMaps, which are only looked up
    // (`getValue`, :352, :377, :420-421), so HashMaps lose nothing observable.
    observation: HashMap<RootName, ObservationId>,
    binding: HashMap<RootName, BindingEpoch>,
}

impl PassStamps {
    /// The observation token `root` was stamped with: the one its epoch was established under, else the durable token
    /// read right after, both before any evidence.
    // hazard 11: Kotlin's `getValue` throws NoSuchElementException on a root the pass did not stamp. The pass stamps
    // every source and mints only for sources, so this cannot fire there; a panic marks a broken pass, and the
    // rebuild's callers contain it as they contain Kotlin's throw (RebuildScheduler.kt:84-89 runs the rebuild under
    // `catch_unwind` in rebuild_scheduler.rs; WritePipeline.kt:262-269 and GuardedMutatingFacade.kt:561-567 catch it).
    pub fn observation(&self, root: &RootName) -> ObservationId {
        *self
            .observation
            .get(root)
            .unwrap_or_else(|| panic!("Key {root} is missing in the map."))
    }

    /// The binding epoch `root` was stamped with, read before any evidence. Only local roots carry one: an object
    /// root's OBJECT_LIST proof takes its epoch from the manifest, co-read at the LIST boundary.
    // hazard 11: as `observation`: the pass stamps every local root and asks only for local roots (EPOCH and GIT).
    pub fn binding_epoch(&self, root: &RootName) -> BindingEpoch {
        *self
            .binding
            .get(root)
            .unwrap_or_else(|| panic!("Key {root} is missing in the map."))
    }

    /// Stamps chosen by a test, for the tests that mint inferred proofs directly (store, retirement and harness tests in
    /// other crates enable the `test-mint` feature; no release build may).
    #[cfg(any(test, feature = "test-mint"))]
    pub fn for_tests(
        observation: HashMap<RootName, ObservationId>,
        binding: HashMap<RootName, BindingEpoch>,
    ) -> PassStamps {
        PassStamps {
            observation,
            binding,
        }
    }
}

/// The witness map identity binding and limbo read: this pass's witnesses less the suspect object drafts.
///
/// Proofs and their refutation use the FULL witness of every rooted path read (a suspect draft was still read, so it
/// still refutes); binding and limbo must not see the suspect drafts, or one would displace an incumbent before its
/// binding is trusted. Built only by [`Applied::for_binding`], after the proofs are applied, so binding can neither run
/// before the apply nor be handed the full map.
///
/// `'a` is the pass's lifetime, which ends with the rebuild that ran it: a witness cannot be kept past its rebuild and
/// handed to the binder ahead of a later pass's apply.
pub struct BindingWitness<'a>(IndexMap<RootedPath, Witness>, PhantomData<&'a ()>);

impl BindingWitness<'_> {
    pub fn witnessed(&self) -> &IndexMap<RootedPath, Witness> {
        &self.0
    }
}

impl BindingWitness<'static> {
    /// A witness map chosen by a test, for identity-assignment tests that drive the binder directly.
    #[cfg(any(test, feature = "test-mint"))]
    pub fn for_tests(witnessed: IndexMap<RootedPath, Witness>) -> BindingWitness<'static> {
        BindingWitness(witnessed, PhantomData)
    }
}

/// Freshness captured, no evidence read yet. Holds the pass's stamps and the collaborators the scan uses; its fields are
/// private to this module, so the builder can drive the stages but never read the stamps.
pub(super) struct Captured<'a> {
    sources: &'a [IndexBuilderSource],
    epochs: Epochs<'a>,
    eligible: &'a dyn Fn(&RootedPath) -> bool,
    durable: Durable<'a>,
    latch: Latch<'a>,
    retirements: Retirements<'a>,
    /// Roots eligible for the Git HEAD bracket and oracle, decided once at capture as Kotlin passes `gitOracleRoots`.
    // hazard 3: Kotlin's `histories` (`associate`, IndexBuilder.kt:497) is a LinkedHashMap in source order, iterated
    // by `mintGit` (:396); the sources keep that order, which is the order GIT proofs and advances are applied in.
    git: Vec<GitReads<'a>>,
    stamps: PassStamps,
    // hazard 3: Kotlin's `toMap()` (IndexBuilder.kt:496) is only looked up (:412).
    heads_before: HashMap<RootName, String>,
}

/// The evidence the pass read itself, after its capture. It holds no epoch, no repository and no content store: only
/// the stamps, the evidence, and the narrow views minting and the apply need.
pub(super) struct Scanned<'a> {
    stamps: PassStamps,
    heads_before: HashMap<RootName, String>,
    git: Vec<GitReads<'a>>,
    eligible: &'a dyn Fn(&RootedPath) -> bool,
    durable: Durable<'a>,
    latch: Latch<'a>,
    retirements: Retirements<'a>,
    object_roots: Vec<&'a RootName>,
    observed: Vec<SourceScan>,
    /// Every rooted path read, including pages later excluded as suspect.
    // hazard 3: Kotlin's `toMap()` (IndexBuilder.kt:192) is a LinkedHashMap in read order; a later draft at the same key
    // keeps the first position and takes the last value, as IndexMap collection does. The latch is handed it as is.
    seen: IndexMap<RootedPath, Witness>,
    // hazard 3: Kotlin's `toMap()` (IndexBuilder.kt:316) and (:199) keep source order, which is the order EPOCH and
    // OBJECT_LIST proofs are minted and applied in.
    confirmations: IndexMap<RootName, EpochConfirmation>,
    manifests: IndexMap<RootName, ObjectManifest>,
}

/// Proofs minted and applied; identity binding may now run.
pub(super) struct Applied<'a> {
    object_roots: Vec<&'a RootName>,
    latch: Latch<'a>,
    observed: Vec<SourceScan>,
    seen: IndexMap<RootedPath, Witness>,
    retired: IndexSet<RootedPageId>,
}

/// What binding, publication and the listeners receive from the pass.
pub(super) struct ForBinding<'a> {
    /// The observed scans less the suspect drafts.
    pub(super) scans: Vec<SourceScan>,
    pub(super) witness: BindingWitness<'a>,
    /// The pass-local bindings the proof apply retired.
    pub(super) retired: IndexSet<RootedPageId>,
}

/// GIT proofs and checkpoint advances applied together.
#[derive(Default)]
struct GitMint {
    proofs: Vec<AbsenceProof>,
    advances: Vec<GitCheckpointAdvance>,
}

impl<'a> Captured<'a> {
    /// Before evidence: establish epochs, reuse their returned observation tokens (singular read otherwise), capture
    /// local binding epochs, then capture Git HEADs. Re-reading an established token could absorb a concurrent break;
    /// late binding stamps could absorb a rebind that should invalidate the proof. EPOCH uses its confirmation's
    /// observation token; OBJECT_LIST uses its manifest's binding epoch. Git HEAD must still match after the scan, or
    /// neither proof nor checkpoint advance is allowed.
    // The whole repository and the whole epoch are in hand only here, for the four capture steps; the stages after it
    // get narrow views. A fold or a second capture written inside this function would still compile: a review-only
    // residue inside the module.
    // hazard 11: Kotlin throws the store failures of `establish`, `observation` and `bindingEpoch` out of `rebuild`;
    // RebuildScheduler.kt:84-89 logs a watcher rebuild's, WritePipeline.kt:262-269 (create) and
    // GuardedMutatingFacade.kt:561-567 (asset) contain a write's as WrittenButUnindexed, and the admin rescan
    // (GuardedMutatingFacade.kt:621) lets it out to the edge.
    pub(super) fn capture(
        sources: &'a [IndexBuilderSource],
        epochs: &'a ObservationEpoch,
        retirements: &'a dyn RetirementRepository,
        id_map: &'a dyn IdMapRepository,
        latch: &'a BindingLatch,
        eligible: &'a dyn Fn(&RootedPath) -> bool,
    ) -> Result<Captured<'a>, ServiceError> {
        let git: Vec<GitReads> = sources
            .iter()
            .filter(|source| is_local(source) && source.history.enabled())
            .map(|source| GitReads::new(&source.root.name, &*source.history))
            .collect();
        // Four separate steps in Kotlin's order; the order between them is the rule, so they are not fused.
        // hazard 3: Kotlin's `associate` (IndexBuilder.kt:489) is only looked up (:491).
        let mut established: HashMap<&RootName, Option<ObservationId>> = HashMap::new();
        for source in sources.iter().filter(|source| is_local(source)) {
            established.insert(&source.root.name, epochs.establish(&source.root.name)?);
        }
        let mut observation = HashMap::new();
        for source in sources {
            let root = &source.root.name;
            let token = match established.get(root).copied().flatten() {
                Some(token) => token,
                None => retirements.observation(root)?,
            };
            observation.insert(root.clone(), token);
        }
        let mut binding = HashMap::new();
        for source in sources.iter().filter(|source| is_local(source)) {
            let root = &source.root.name;
            binding.insert(root.clone(), retirements.binding_epoch(root)?);
        }
        let heads_before = git
            .iter()
            .filter_map(|git| {
                let head = git.current_head()?;
                Some((git.root.clone(), head))
            })
            .collect();
        Ok(Captured {
            sources,
            epochs: Epochs::new(epochs),
            eligible,
            durable: Durable::new(id_map),
            latch: Latch::new(latch),
            retirements: Retirements::new(retirements),
            git,
            stamps: PassStamps {
                observation,
                binding,
            },
            heads_before,
        })
    }

    /// Reads every source through the concrete reader, witnesses what was read, folds the local scans into their
    /// observation epochs, and selects the object manifests. The pass reads its evidence itself, so no caller can hand
    /// it scans read before its stamps.
    // hazard 11: Kotlin throws a reader failure the reader does not contain (IndexSourceReader.kt:62) and the store
    // failures of `confirmEpochs`, contained above `rebuild` as listed on `capture`.
    pub(super) fn scan(
        self,
        reader: &IndexSourceReader,
        patcher: &FrontmatterPatcher,
    ) -> Result<Scanned<'a>, ServiceError> {
        let Captured {
            sources,
            epochs,
            eligible,
            durable,
            latch,
            retirements,
            git,
            stamps,
            heads_before,
        } = self;
        let mut observed = Vec::new();
        for source in sources {
            if let Some(scan) = reader.read(&source.root, &*source.store, &*source.history)? {
                observed.push(scan);
            }
        }
        // Witness every rooted path read, including pages later excluded as suspect; the latch uses this full view.
        let seen: IndexMap<RootedPath, Witness> = observed
            .iter()
            .flat_map(|scan| {
                scan.drafts.iter().map(move |draft| {
                    let witness = Witness {
                        observed_id: patcher
                            .read_id_value(&draft.bytes)
                            .and_then(|raw| PageId::of(&raw)),
                    };
                    let path = RootedPath {
                        root: scan.root.clone(),
                        path: draft.file.path.clone(),
                    };
                    (path, witness)
                })
            })
            .collect();

        // The epoch view moves into the fold, so this pass folds once.
        let confirmations = confirm_epochs(epochs, &stamps, durable, eligible, sources, &observed)?;
        let object_sources = sources
            .iter()
            .filter(|source| matches!(source.root.backend, RootBackend::Object { .. }));
        // Manifest selection needs a complete walk; minting also requires selected-page reads for the matching root.
        let mut manifests = IndexMap::new();
        for source in object_sources.clone() {
            if !observed
                .iter()
                .any(|scan| scan.root == source.root.name && scan.complete)
            {
                continue;
            }
            if let Some(manifest) = source
                .manifests
                .as_ref()
                .and_then(|provider| provider.latest_manifest())
            {
                manifests.insert(source.root.name.clone(), manifest);
            }
        }
        Ok(Scanned {
            stamps,
            heads_before,
            git,
            eligible,
            durable,
            latch,
            retirements,
            object_roots: object_sources.map(|source| &source.root.name).collect(),
            observed,
            seen,
            confirmations,
            manifests,
        })
    }
}

/// Confirms complete local scans for the epoch source; skipped or incomplete scans break the epoch. It takes the
/// epoch view by value, so a scan can fold only once.
fn confirm_epochs(
    epochs: Epochs<'_>,
    stamps: &PassStamps,
    durable: Durable<'_>,
    eligible: &dyn Fn(&RootedPath) -> bool,
    sources: &[IndexBuilderSource],
    scans: &[SourceScan],
) -> Result<IndexMap<RootName, EpochConfirmation>, ServiceError> {
    // hazard 3: Kotlin's `groupBy` (IndexBuilder.kt:299) is looked up per root, and `toSet()` (:314) keeps each root's
    // row order, which becomes the confirmation's `gone` order; the IndexSets keep it.
    let mut rows: HashMap<RootName, IndexSet<BindingRef>> = HashMap::new();
    for binding in durable.bindings()? {
        if eligible(&binding.path) {
            rows.entry(binding.path.root)
                .or_default()
                .insert(BindingRef {
                    path: binding.path.path,
                    id: binding.id,
                });
        }
    }
    let none = IndexSet::new();
    let mut confirmations = IndexMap::new();
    for source in sources.iter().filter(|source| is_local(source)) {
        let root = &source.root.name;
        // Skipped and incomplete scans both mean the tree was not fully observed.
        let Some(scan) = scans
            .iter()
            .find(|scan| scan.root == *root)
            .filter(|scan| scan.complete)
        else {
            epochs.broke(root, BreakCause::ScanFailed)?;
            continue;
        };
        // hazard 3: Kotlin's `mapTo(mutableSetOf())` (IndexBuilder.kt:311) is only probed and unioned by the epoch.
        let witnessed: HashSet<TreePath> = scan
            .drafts
            .iter()
            .map(|draft| draft.file.path.clone())
            .collect();
        // An uncertain read is neither witnessed nor absent.
        let unread: HashSet<TreePath> = scan.unread.iter().cloned().collect();
        let durable = rows.get(root).unwrap_or(&none);
        if let Some(confirmation) = epochs.scanned(stamps, root, &witnessed, &unread, durable)? {
            confirmations.insert(root.clone(), confirmation);
        }
    }
    Ok(confirmations)
}

impl<'a> Scanned<'a> {
    /// Mints EPOCH, OBJECT_LIST and GIT proofs from this pass's capture and applies them, with the checkpoint advances,
    /// in the one proof-apply transaction.
    ///
    /// Pass-local witnessed rooted ids refute retirement. Keep availability live inside the apply: stamps use the
    /// captured early value, while root-loss checks must observe the latest mark inside the transaction.
    /// `unavailable_now` is that live read. Apply before identity binding, which advances freshness and must see this
    /// pass's tombstones.
    // hazard 2: Kotlin's `mintEpoch(..) + mintObjectList(..)` then `+ gitMint.proofs` (IndexBuilder.kt:200-202)
    // concatenates in that order, and the apply transaction retires in proof order; `extend` keeps it.
    // hazard 11: Kotlin throws the latch's, the id map's and the apply transaction's store failures out of `rebuild`,
    // contained above it as listed on `Captured::capture`.
    pub(super) fn mint_and_apply(
        mut self,
        unavailable_now: &dyn Fn() -> HashSet<RootName>,
        on_hidden_git_stall: &mut dyn FnMut(&RootName, &IndexSet<RootedPath>),
    ) -> Result<Applied<'a>, ServiceError> {
        let mut proofs = self.mint_epoch();
        proofs.extend(self.mint_object_list()?);
        let git = self.mint_git(on_hidden_git_stall)?;
        proofs.extend(git.proofs);
        // hazard 3: Kotlin's `mapNotNullTo(mutableSetOf())` (IndexBuilder.kt:208) is only probed by the apply.
        let witnessed: HashSet<RootedPageId> = self
            .seen
            .iter()
            .filter_map(|(path, witness)| {
                let id = witness.observed_id?;
                Some(RootedPageId {
                    root: path.root.clone(),
                    id,
                })
            })
            .collect();
        let retired =
            self.retirements
                .apply_proofs(&proofs, &witnessed, unavailable_now, &git.advances)?;
        Ok(Applied {
            object_roots: self.object_roots,
            latch: self.latch,
            observed: self.observed,
            seen: self.seen,
            retired,
        })
    }

    /// An epoch proves an online absence only after continuous coverage of an identity-stable tree. Object roots use
    /// OBJECT_LIST instead; skipped or incomplete scans break the epoch and leave rows in limbo.
    fn mint_epoch(&mut self) -> Vec<AbsenceProof> {
        mem::take(&mut self.confirmations)
            .into_iter()
            .map(|(root, confirmation)| AbsenceProof::epoch(&self.stamps, root, confirmation))
            .collect()
    }

    /// Mints OBJECT_LIST only for a complete matching-root scan whose selected Markdown candidates were all read. The
    /// [`BindingLatch`] decides whether the listed bucket is this corpus; no manifest means no proof. Unread candidates
    /// withhold the proof while readable pages still publish and affected rows remain in limbo.
    fn mint_object_list(&self) -> Result<Vec<AbsenceProof>, ServiceError> {
        let mut proofs = Vec::new();
        for (root, manifest) in &self.manifests {
            if !self
                .observed
                .iter()
                .any(|scan| scan.root == *root && scan.complete && scan.page_reads_complete)
            {
                continue;
            }
            let gone = self.latch.proven(root, manifest, &self.seen)?;
            // Use the manifest's evidence-bound binding epoch, not a later live read. The latch also closes the
            // poll-to-mint rebind window (see ObjectListRebindBetweenPollAndMintTest). An empty `gone` mints nothing:
            // the mint refuses empty covers, which is Kotlin's `if (gone.isEmpty()) null`.
            if let Ok(proof) = AbsenceProof::object_list(&self.stamps, root.clone(), manifest, gone)
            {
                proofs.push(proof);
            }
        }
        Ok(proofs)
    }

    /// Mints offline-delete proofs from a complete, head-stable scan and advances the checkpoint in the same
    /// transaction. A `None` checkpoint establishes a baseline only; equal heads do nothing, rewrites fail closed, and
    /// unread deleted paths withhold the advance. The effective cover is resolution-based, so an empty reap still
    /// advances after the range is safely resolved.
    fn mint_git(
        &self,
        on_hidden_git_stall: &mut dyn FnMut(&RootName, &IndexSet<RootedPath>),
    ) -> Result<GitMint, ServiceError> {
        // hazard 3: Kotlin's two `groupBy`s (IndexBuilder.kt:393, :395) are looked up per root; each root's list keeps
        // row order, which becomes the GIT covers' order and the stalled paths' order.
        let mut durable: HashMap<RootName, Vec<BindingRef>> = HashMap::new();
        let mut hidden: HashMap<RootName, Vec<RootedPath>> = HashMap::new();
        for binding in self.durable.bindings()? {
            if (self.eligible)(&binding.path) {
                durable
                    .entry(binding.path.root.clone())
                    .or_default()
                    .push(BindingRef {
                        path: binding.path.path,
                        id: binding.id,
                    });
            } else {
                hidden
                    .entry(binding.path.root.clone())
                    .or_default()
                    .push(binding.path);
            }
        }
        let mut minted = GitMint::default();
        for git in &self.git {
            let durable = durable.get(git.root).map_or(&[][..], Vec::as_slice);
            let hidden = hidden.get(git.root).map_or(&[][..], Vec::as_slice);
            // The post-head is read after the scan: the HEAD bracket around the evidence.
            let Some(stable) = git.bracket(&self.heads_before, &self.observed) else {
                continue;
            };
            if let Some(mint) =
                self.mint_git_range(git, stable, durable, hidden, on_hidden_git_stall)?
            {
                minted.proofs.extend(mint.proofs);
                minted.advances.extend(mint.advances);
            }
        }
        Ok(minted)
    }

    /// Resolves the range from the checkpoint to the bracketed HEAD. The HEAD comes only from the bracket
    /// ([`GitReads::bracket`]), never from a caller.
    fn mint_git_range(
        &self,
        git: &GitReads<'_>,
        stable: StableHead<'_>,
        durable: &[BindingRef],
        hidden: &[RootedPath],
        on_hidden_git_stall: &mut dyn FnMut(&RootName, &IndexSet<RootedPath>),
    ) -> Result<Option<GitMint>, ServiceError> {
        let root = git.root;
        let stamps = &self.stamps;
        let scan = stable.scan();
        let old_head = self.retirements.git_head(root)?;
        let advance = |head: String| GitCheckpointAdvance {
            root: root.clone(),
            observation_id: stamps.observation(root),
            binding_epoch: stamps.binding_epoch(root),
            head,
        };
        let Some(old_head) = old_head else {
            return Ok(Some(GitMint {
                proofs: Vec::new(),
                advances: vec![advance(stable.into_head())],
            }));
        };
        if old_head == stable.head() || !git.is_ancestor(&old_head, stable.head()) {
            return Ok(None);
        }
        let Some(deleted) = git.deleted_in(&old_head, stable.head()) else {
            return Ok(None);
        };
        // hazard 3: Kotlin's `mapTo(mutableSetOf())` (IndexBuilder.kt:448) is only probed.
        let enumerated: HashSet<&TreePath> =
            scan.drafts.iter().map(|draft| &draft.file.path).collect();
        // hazard 3: Kotlin's `filterTo(mutableSetOf())` (IndexBuilder.kt:449) fills a LinkedHashSet in `durable` order,
        // which becomes the GIT proof's covers; the IndexSet keeps it.
        let covers: IndexSet<BindingRef> = durable
            .iter()
            .filter(|binding| {
                deleted.contains(&binding.path)
                    && !enumerated.contains(&binding.path)
                    && !scan.unread.contains(&binding.path)
            })
            .cloned()
            .collect();
        // Empty covers mint nothing: the mint refuses them, which is Kotlin's `takeIf { it.isNotEmpty() }`.
        let proof = AbsenceProof::git(stamps, root.clone(), covers).ok();
        // hazard 3: Kotlin's `filterTo(mutableSetOf())` (IndexBuilder.kt:461) keeps `hidden` order; the warning reads
        // only its size.
        let hidden_deleted: IndexSet<RootedPath> = hidden
            .iter()
            .filter(|path| deleted.contains(&path.path))
            .cloned()
            .collect();
        if !hidden_deleted.is_empty() {
            on_hidden_git_stall(root, &hidden_deleted);
        }
        let unread_deleted = deleted.iter().any(|path| scan.unread.contains(path));
        let advance =
            (!unread_deleted && hidden_deleted.is_empty()).then(|| advance(stable.into_head()));
        Ok(Some(GitMint {
            proofs: proof.into_iter().collect(),
            advances: advance.into_iter().collect(),
        }))
    }
}

impl<'a> Applied<'a> {
    /// A suspect object draft must not displace an incumbent before the binding is trusted. Drop it from binding,
    /// publication, and witnessing; its incumbent remains in limbo. Proofs used the full witness, already applied.
    ///
    /// The latch is asked what it protects only now, after `proven` had its chance to earn the binding's trust: asked
    /// first, it would protect more and bind less.
    // hazard 11: Kotlin throws the latch's store failure out of `rebuild`, contained above it as listed on
    // `Captured::capture`.
    pub(super) fn for_binding(self) -> Result<ForBinding<'a>, ServiceError> {
        let suspect = self.suspect_drafts()?;
        if suspect.is_empty() {
            return Ok(ForBinding {
                scans: self.observed,
                witness: BindingWitness(self.seen, PhantomData),
                retired: self.retired,
            });
        }
        let scans = self
            .observed
            .into_iter()
            .map(|mut scan| {
                let root = scan.root.clone();
                scan.drafts.retain(|draft| {
                    !suspect.contains(&RootedPath {
                        root: root.clone(),
                        path: draft.file.path.clone(),
                    })
                });
                scan
            })
            .collect();
        // hazard 3: Kotlin's `seen - suspect` keeps the remaining entries' order; `retain` does too.
        let mut witnessed = self.seen;
        witnessed.retain(|path, _| !suspect.contains(path));
        Ok(ForBinding {
            scans,
            witness: BindingWitness(witnessed, PhantomData),
            retired: self.retired,
        })
    }

    /// Drafts that would displace an untrusted object binding with a different id.
    // hazard 3: Kotlin's `flatMapTo(mutableSetOf())` (IndexBuilder.kt:530) is only probed.
    fn suspect_drafts(&self) -> Result<HashSet<RootedPath>, ServiceError> {
        let mut suspect = HashSet::new();
        for root in &self.object_roots {
            for binding in self.latch.protects(root)? {
                let path = RootedPath {
                    root: (*root).clone(),
                    path: binding.path,
                };
                let displaced = self
                    .seen
                    .get(&path)
                    .and_then(|witness| witness.observed_id)
                    .is_some_and(|observed| observed != binding.id);
                if displaced {
                    suspect.insert(path);
                }
            }
        }
        Ok(suspect)
    }
}

/// Narrow views of the pass's collaborators. Each exposes only the calls the pass makes through it, as Kotlin's pass
/// held method references rather than its collaborators (`latch::proven`, `retirements::gitHead`, `idMap::bindings` and
/// the three Git reads, IndexBuilder.kt:322-330, :497-503). The wrapped references are private to this module, so the
/// stages cannot reach an epoch's `establish`, a repository's token reads or `revoke`, a bind, the latch's `observe`, or
/// a history commit. What a view does expose (a second `proven`, an early `protects`, a second apply) stays a review
/// item inside the absence pass.
mod views {
    use std::collections::{HashMap, HashSet};

    use indexmap::{IndexMap, IndexSet};

    use crate::content::TreePath;
    use crate::history::HistoryProvider;
    use crate::repository::{IdBinding, IdMapRepository, RetirementRepository, StoreError};
    use crate::root::{
        AbsenceProof, BindingLatch, BindingRef, BreakCause, EpochConfirmation,
        GitCheckpointAdvance, ObjectManifest, ObservationEpoch, RootName, RootedPageId, RootedPath,
        Witness,
    };
    use crate::service::{PassStamps, SourceScan};

    /// The scan's epoch calls: the break for a root without a complete scan, and the fold. Not `Clone`, so moving it
    /// into the fold leaves none behind.
    pub(super) struct Epochs<'a>(&'a ObservationEpoch);

    impl<'a> Epochs<'a> {
        pub(super) fn new(epochs: &'a ObservationEpoch) -> Self {
            Epochs(epochs)
        }

        pub(super) fn broke(&self, root: &RootName, cause: BreakCause) -> Result<(), StoreError> {
            self.0.broke(root, cause)
        }

        // This shared borrow permits repeated folds with the same stamps; callers must fold once.
        pub(super) fn scanned(
            &self,
            stamps: &PassStamps,
            root: &RootName,
            witnessed: &HashSet<TreePath>,
            unread: &HashSet<TreePath>,
            durable: &IndexSet<BindingRef>,
        ) -> Result<Option<EpochConfirmation>, StoreError> {
            self.0.scanned(stamps, root, witnessed, unread, durable)
        }
    }

    /// Kotlin's `allDurable = idMap::bindings`: the durable rows, read where the pass reads them, and nothing that binds.
    #[derive(Clone, Copy)]
    pub(super) struct Durable<'a>(&'a dyn IdMapRepository);

    impl<'a> Durable<'a> {
        pub(super) fn new(id_map: &'a dyn IdMapRepository) -> Self {
            Durable(id_map)
        }

        pub(super) fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
            self.0.bindings()
        }
    }

    /// Kotlin's `proven = latch::proven`, and the protection the binding stage asks of the same latch. Never `observe`,
    /// which revokes a token.
    pub(super) struct Latch<'a>(&'a BindingLatch);

    impl<'a> Latch<'a> {
        pub(super) fn new(latch: &'a BindingLatch) -> Self {
            Latch(latch)
        }

        pub(super) fn proven(
            &self,
            root: &RootName,
            manifest: &ObjectManifest,
            witnessed: &IndexMap<RootedPath, Witness>,
        ) -> Result<IndexSet<BindingRef>, StoreError> {
            self.0.proven(root, manifest, witnessed)
        }

        pub(super) fn protects(&self, root: &RootName) -> Result<IndexSet<BindingRef>, StoreError> {
            self.0.protects(root)
        }
    }

    /// Kotlin's `gitCheckpoint = retirements::gitHead`, and the proof-apply transaction the rebuild runs. Neither reads
    /// nor moves a freshness stamp.
    pub(super) struct Retirements<'a>(&'a dyn RetirementRepository);

    impl<'a> Retirements<'a> {
        pub(super) fn new(retirements: &'a dyn RetirementRepository) -> Self {
            Retirements(retirements)
        }

        pub(super) fn git_head(&self, root: &RootName) -> Result<Option<String>, StoreError> {
            self.0.git_head(root)
        }

        pub(super) fn apply_proofs(
            &self,
            proofs: &[AbsenceProof],
            witnessed: &HashSet<RootedPageId>,
            unavailable_now: &dyn Fn() -> HashSet<RootName>,
            advances: &[GitCheckpointAdvance],
        ) -> Result<IndexSet<RootedPageId>, StoreError> {
            self.0
                .apply_proofs(proofs, witnessed, unavailable_now, advances)
        }
    }

    /// Kotlin's `GitReads`: one eligible root's read-only history operations.
    pub(super) struct GitReads<'a> {
        pub(super) root: &'a RootName,
        history: &'a dyn HistoryProvider,
    }

    impl<'a> GitReads<'a> {
        pub(super) fn new(root: &'a RootName, history: &'a dyn HistoryProvider) -> Self {
            GitReads { root, history }
        }

        pub(super) fn current_head(&self) -> Option<String> {
            self.history.current_head()
        }

        pub(super) fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
            self.history.is_ancestor(ancestor, descendant)
        }

        pub(super) fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
            self.history.deleted_in(from, to)
        }

        /// The HEAD bracket (IndexBuilder.kt:412-418): the pre-head captured before the scan, the post-head read now,
        /// and this root's complete scan. Both heads must be known and equal, or there is nothing to resolve.
        // The caller supplies the pre-head map; its timing is not enforced by this signature.
        pub(super) fn bracket<'s>(
            &self,
            heads_before: &HashMap<RootName, String>,
            observed: &'s [SourceScan],
        ) -> Option<StableHead<'s>> {
            let pre_head = heads_before.get(self.root);
            let post_head = self.current_head();
            let scan = observed
                .iter()
                .find(|scan| scan.root == *self.root)
                .filter(|scan| scan.complete);
            let head = post_head.filter(|post| Some(post) == pre_head)?;
            Some(StableHead { head, scan: scan? })
        }
    }

    /// A HEAD read before the scan and again after it, equal both times, with the root's complete scan: the only head
    /// a GIT range is resolved against. Built only by [`GitReads::bracket`].
    pub(super) struct StableHead<'s> {
        head: String,
        scan: &'s SourceScan,
    }

    impl<'s> StableHead<'s> {
        pub(super) fn head(&self) -> &str {
            &self.head
        }

        pub(super) fn scan(&self) -> &'s SourceScan {
            self.scan
        }

        pub(super) fn into_head(self) -> String {
            self.head
        }
    }
}
