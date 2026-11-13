//! Port of `server/src/main/kotlin/com/plainbase/domain/service/AdoptionPass.kt`.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;

use crate::content::{
    CasResult, ContentPathPolicy, ContentRead, ContentStore, TreePath, allows_rooted_file,
};
use crate::kt;
use crate::model::{IdentityIssue, PatchRefused};
use crate::page::PageId;
use crate::repository::{BindOutcome, IdMapRepository, StoreError, Supersession};
use crate::root::{RootName, RootedPageId, RootedPath, UnavailableCause, Witness};
use crate::service::{
    AbsenceClassifier, AbsenceUnverified, Assignment, BindingVisibility, CitationFactory,
    DuplicateIdsInRoot, FrontmatterPatcher, PageIdentityService, PatchResult, RootLossCandidate,
    RootLossClassifier, RootStoreError, RootUnavailable, Source, require_distinct_ids,
};

/// The adoption pass (§5.2, chunk 4b): scan the content trees, resolve every page's identity through the 4a
/// precedence/duplicate logic ([`PageIdentityService`]), persist the resulting id_map bindings and issues, and, in
/// [`Mode::Materialize`] only, write `id:` lines into accepted pages through the surgical patcher and the
/// ContentStore's atomic write.
///
/// **TWO PHASES, and the split is the whole design (D19).** [`plan`](Self::plan) resolves the WHOLE corpus - every
/// configured root - and writes NOTHING: no file, no row. [`apply`](Self::apply) then materializes exactly that plan.
/// Both of the bugs the split closes were faces of one sequential per-root loop:
///  - **Identity.** The split's ORIGINAL motivation was a cross-root rank contest, which per-root identity
///    (ADR-0012) dissolved. A within-root one replaced it the moment this pass adopted the shared
///    [`BindingVisibility::is_owner`] gate: a witnessed MATERIALIZED binding whose file carries NO parseable `id:`
///    at all stops being an owner (it broke the promise materialization made), so the winner's key-complete
///    bind SWEEPS its row. A file carrying a DIFFERENT id keeps owning the old one - that is re-identification,
///    which tombstones rather than frees, and saying otherwise here is what would reintroduce the swap crash.
///    Bind inline and that loser's own draft then reads `mapped_id` back as `None` with no frontmatter id of its
///    own - a VIRGIN page - silently minted a fresh id, moving a durable permalink with no `DuplicateId` recorded.
///    Resolving the whole corpus first is what keeps the beaten owner visible AS beaten, so the issue lands.
///    (Before the gate this was genuinely unreachable here, because every on-disk binding was a live owner.
///    It is reachable now. Do not weaken the split on the strength of the older note.)
///  - **Atomicity.** A root vanishing mid-loop escaped AFTER earlier roots had already been mutated,
///    leaving a half-adopted corpus. The plan is read-only, so an abort in phase 1 costs nothing, and
///    [`apply`](Self::apply) RE-PROBES every root before its first write, so a root lost between the phases aborts
///    with nothing written rather than half-applied.
///
/// The plan is also what the DRY RUN prints. [`Mode::Preview`] renders the very same [`Plan`] object - down
/// to the patched BYTES - that a [`Mode::Materialize`] run would put on disk, so a preview that disagrees
/// with the write it previews is not merely unlikely, it is unconstructible.
///
/// **Rooted keys, per-root identity (D16, ADR-0012):** adopt covers every configured root or refuses to
/// run at all (the caller's precondition), so its scanned set IS the registry and the D16 middle arm -
/// configured-but-unscanned, hence non-supersedable - is structurally empty. What remains is the rule's
/// other two arms: a scanned root's binding is live iff its path is on disk, and a DETACHED root's
/// binding (a root absent from the registry) is not an owner for any OTHER root's resolution. It is not
/// swept either: the bind is root-scoped, so the detached row SURVIVES untouched and its `/p/{root}/{id}`
/// keeps its meaning if that root is ever re-added. Every contest adopt settles is within ONE root.
///
/// **Read-only first index (frozen policy):** [`Mode::Record`] performs ZERO ContentStore writes:
/// unidentified pages get id_map rows only. [`Mode::Preview`] writes nothing at all, file or row: it
/// reports exactly what a MATERIALIZE run would do, including every would-refuse page with its
/// rule-naming reason, the §A3 asymmetric-freeze measurement input.
///
/// **Materialization (frozen order):** patcher output is written via the ContentStore's atomic
/// compare-and-swap, THEN the binding is marked materialized: an interruption between the two
/// re-resolves cleanly on the next run (the file's own frontmatter id wins by precedence). `Refused`
/// records an [`IdentityIssue::PatchRefused`] with the patcher's rule-naming message; the page keeps its
/// map identity. A file already carrying a column-0 `id` key that is NOT this page's assigned id (a
/// copied duplicate, or a shape-invalid value) comes back `AlreadyPresent` and is never overwritten:
/// reconciling frontmatter-vs-map is exactly this pass's policy, and the policy is "keep the map
/// identity, surface the issue".
///
/// **It CANNOT create, and that is a safety property, not an optimization.** The write is
/// [`ContentStore::compare_and_swap_write`], never [`ContentStore::write`]: `write` is a create-or-replace that
/// MAKES MISSING PARENTS, so a root deleted or unmounted between the plan and the write would be
/// RECREATED on disk holding only the pages this run patched - a partial skeleton of the operator's
/// tree, laid down wherever that path now resolves (possibly a different mount entirely), by the run
/// that then reported SUCCESS. CAS cannot do that: it replaces a file it already resolved and creates
/// nothing, so a vanished root aborts as a classified [`RootUnavailable`] and a vanished PAGE aborts as
/// [`PlanStale`] instead of being conjured back into existence.
///
/// The same CAS also refuses to IMPROVISE. Its precondition is the hash of the very bytes the patch was
/// computed from ([`PlannedWrite::base_hash`]), so a page edited under a plan that was already resolved
/// comes back `Mismatch` rather than being overwritten with bytes derived from a stale read. The plan
/// is executed or it is abandoned; it is never partially reinterpreted against a corpus that moved.
///
/// **What an abort leaves behind (and why that is enough).** A filesystem cannot be transacted against
/// SQLite, so this pass does not pretend to two-phase commit. It guarantees the properties that
/// actually matter: it never resurrects a root, never writes into a path whose root is gone, and always
/// aborts LOUDLY. What survives an abort is a page whose `id_map` row exists while its file has no `id:`
/// line yet - which is precisely the state adopt EXISTS to repair, and re-running converges on it
/// (adopt deletes nothing and is idempotent). So: if a root disappears mid-run, adopt aborts; restore
/// the root and re-run.
///
/// **Write durability (debate item 9):** every ContentStore write is announced through the
/// `log_intent` callback (path + id) BEFORE it is performed, so an interrupted run leaves a log from
/// which the completed/pending split is reconstructable; idempotence (a second MATERIALIZE run
/// performs zero writes) makes re-running safe. On NFS/SMB the underlying atomic rename falls back
/// to copy+delete (not crash-atomic): the caveat the `adopt` output documents.
///
/// **Root loss** takes the shared exit boundary ([`RootLossClassifier`]) on both phases, so a vanished
/// disk aborts the run as a classified [`RootUnavailable`] the CLI can report, while a genuine fault (a
/// corrupt file, a bug) still propagates as itself instead of being laundered into "the disk is gone".
///
/// Git-mode single batched commit for `adopt --write-ids` is Phase 3 (no Git layer exists yet): a
/// deferred hook, not a dropped requirement.
///
/// Pure domain orchestration over ports; roots are resolved in registry (D7) rank order and, within each
/// root, frontmatter-carrying pages before the rest and then by path, so duplicate resolution and the
/// intent log are deterministic.
pub struct AdoptionPass {
    // Sorted by the shared D7 rank, never trusted from the caller: the plan must be DETERMINISTIC, and the same corpus
    // must produce the same report and the same patched bytes on every run.
    sources: Vec<AdoptionPassSource>,
    id_map: Arc<dyn IdMapRepository>,
    identity: Arc<PageIdentityService>,
    patcher: Arc<FrontmatterPatcher>,
    root_loss: Arc<RootLossClassifier>,
    citations: CitationFactory,
    registered_roots: HashSet<RootName>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    // hazard 3: Kotlin's `associate` (AdoptionPass.kt:145) builds a LinkedHashMap that is only looked up
    // (`getValue`, :389), so a HashMap loses nothing Kotlin could observe.
    store_of: HashMap<RootName, Arc<dyn ContentStore>>,
    /// The roots this pass can see. Adopt covers every configured root or refuses, so this IS the registry.
    // hazard 3: Kotlin's `mutableSetOf()` (:148) is only probed, here and by the visibility rule and the gate, which take
    // a HashSet.
    scanned_roots: HashSet<RootName>,
    /// The ONE 404-vs-503 rule (C1), over the SAME durable index this pass binds into. Never re-derived here.
    absence: AbsenceClassifier,
}

impl std::fmt::Debug for AdoptionPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdoptionPass").finish_non_exhaustive()
    }
}

/// One root's tree. Kotlin's nested `AdoptionPass.Source`, renamed: `service::Source` is already the identity
/// assignment's source.
// Kotlin's data class compares and prints its fields; a trait object allows neither, so only `Clone` is derived.
#[derive(Clone)]
pub struct AdoptionPassSource {
    pub root: RootName,
    pub store: Arc<dyn ContentStore>,
}

impl std::fmt::Debug for AdoptionPassSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdoptionPassSource")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// What [`AdoptionPass::new`] wires together besides its sources and rank. Kotlin's constructor parameters become
/// fields, because that many positional parameters fail the `too_many_arguments` lint.
pub struct AdoptionPassPorts {
    pub id_map: Arc<dyn IdMapRepository>,
    pub identity: Arc<PageIdentityService>,
    pub patcher: Arc<FrontmatterPatcher>,
    pub root_loss: Arc<RootLossClassifier>,
    // The frozen content hash, passed as the domain object every other pass holds: it is the CAS PRECONDITION here,
    // so the value adopt compares against must be bit-for-bit the one the write pipeline and the citations use, never
    // a second definition that could drift from it.
    pub citations: CitationFactory,
    // hazard 3: Kotlin's `Set` is only probed, and handed to the visibility rule and the gate as a set.
    pub registered_roots: HashSet<RootName>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl std::fmt::Debug for AdoptionPassPorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdoptionPassPorts").finish_non_exhaustive()
    }
}

/// Why [`AdoptionPass::new`] refused its sources. The messages are the Kotlin `require` messages.
// hazard 11: Kotlin's `init` throws IllegalArgumentException (AdoptionPass.kt:131, :137). AdoptCommand.kt:191 builds the
// pass outside any catch, so it would escape `run` to the process's uncaught handler; it cannot fire there, because the
// sources are the registry's own roots, each named once and ranked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdoptionSourceError {
    /// The duplicated names, in first-occurrence order, joined by ", ".
    #[error("duplicate source root(s): {0}")]
    DuplicateRoots(String),
    #[error("source root '{0}' is unknown to the registry rank")]
    UnknownRoot(RootName),
}

/// Why a [`AdoptionPass::plan`], [`AdoptionPass::apply`] or [`AdoptionPass::run`] stopped. Each condition the CLI
/// answers differently is its own variant, and an `Io` stays apart from every other store failure, because the
/// root-loss boundary re-probes only an IO failure.
// hazard 11: Kotlin throws each of these. AdoptCommand.kt:255-283 catches by type: `RootUnavailable` (:259) prints the
// "became unavailable mid-run" abort, `PlanStale` (:260) and `AdoptWriteFailed` (:261-275) the stale-page abort, the
// intent callback's own `CommandEventPublicationFailed` (:276-280) the unpublished-intent error, each with exit 1; every
// other failure is rethrown (:281) and escapes `run` to the process's uncaught handler (Application.kt:117).
#[derive(Debug, thiserror::Error)]
pub enum AdoptionPassError {
    #[error("PREVIEW's contract is zero writes; it is rendered from the plan, never applied")]
    PreviewPlan,
    /// A root is gone: the store classified itself, a page read answered `RootDown`, the boundary's re-probe failed,
    /// or a root was lost between the phases.
    #[error(transparent)]
    RootUnavailable(#[from] RootUnavailable),
    /// A page the walk listed could not be read while the durable index still binds it.
    #[error(transparent)]
    AbsenceUnverified(AbsenceUnverified),
    /// A store's IO failure on a root the re-probe found live: a genuine fault, never laundered into root loss.
    #[error(transparent)]
    Io(std::io::Error),
    /// Any other store failure, and an id map failure under a classified read. A failing probe lands by its own class:
    /// `Io` to `Io`, `Unavailable` to `RootUnavailable`, anything else here.
    #[error(transparent)]
    Other(Box<dyn Error + Send + Sync>),
    /// The id map failed (a lookup, a bind, a mark or an issue write).
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The plan names one id for several pages in one root; nothing was bound.
    #[error(transparent)]
    DuplicateIds(#[from] DuplicateIdsInRoot),
    /// The bind gate refused an id resolution awarded: the Kotlin `check` message, as rendered when it fired.
    #[error("{0}")]
    BindRefused(String),
    #[error(transparent)]
    PlanStale(PlanStale),
    #[error(transparent)]
    AdoptWriteFailed(AdoptWriteFailed),
    /// The intent callback's own failure: nothing was written for that intent.
    #[error(transparent)]
    IntentFailed(Box<dyn Error + Send + Sync>),
}

impl From<RootStoreError> for AdoptionPassError {
    fn from(failure: RootStoreError) -> Self {
        match failure {
            RootStoreError::Unavailable(unavailable) => Self::RootUnavailable(unavailable),
            RootStoreError::Io(cause) => Self::Io(cause),
            RootStoreError::Other(cause) => Self::Other(cause),
        }
    }
}

/// The scan runs under `guarding` with this enum as both the call's failure and the answer (AdoptionPass.kt:405), so
/// it says which of its failures the boundary re-probes: an IO failure, as Kotlin's `catch (e: IOException)` does.
impl RootLossCandidate for AdoptionPassError {
    fn is_root_loss_candidate(&self) -> bool {
        matches!(self, Self::Io(_))
    }
}

/// What the intent callback of [`AdoptionPass::run`] and [`AdoptionPass::apply`] returns. Kotlin's callback throws to
/// fail; here the failure is the `Err`, which the pass returns as [`AdoptionPassError::IntentFailed`].
pub type IntentResult = Result<(), Box<dyn Error + Send + Sync>>;

/// The three `adopt` modes; see the [`AdoptionPass`] doc for the frozen write policy of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Default `adopt`: id_map rows (and issues) only; zero ContentStore writes.
    Record,

    /// `adopt --write-ids`: RECORD plus materialization of every accepted page.
    Materialize,

    /// `adopt --write-ids --dry-run`: report only; no file writes, no db writes.
    Preview,
}

impl Mode {
    /// The Kotlin constant name, which the pass's log lines print.
    // hazard 13: Kotlin interpolates the enum (AdoptionPass.kt:324, :371), whose `toString` is its generated `name`.
    pub const fn name(self) -> &'static str {
        match self {
            Mode::Record => "RECORD",
            Mode::Materialize => "MATERIALIZE",
            Mode::Preview => "PREVIEW",
        }
    }
}

/// What happened (or would happen) to one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Disposition {
    /// Identity lives in id_map only: the file was not (and would not be) touched.
    Mapped,

    /// The file already carries its assigned id; nothing to write.
    AlreadyMaterialized,

    /// MATERIALIZE: the id line was written into the file.
    Materialized,

    /// PREVIEW: a MATERIALIZE run would patch this page.
    WouldMaterialize,

    /// The patcher refused (rule-naming message in [`PageReport::issues`]); map identity kept.
    Refused,
}

/// One page's resolved identity and outcome, plus any issues raised on the way.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageReport {
    pub root: RootName,
    pub path: TreePath,
    pub id: PageId,
    pub source: Source,
    pub disposition: Disposition,
    pub issues: Vec<IdentityIssue>,
}

/// One root's section of a [`Plan`]: the `adopt` output contract's unit, per-tree by construction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Report {
    pub mode: Mode,
    pub pages: Vec<PageReport>,
}

impl Report {
    pub fn issues(&self) -> Vec<IdentityIssue> {
        self.pages
            .iter()
            .flat_map(|page| page.issues.iter().cloned())
            .collect()
    }

    pub fn pages(&self, disposition: Disposition) -> Vec<&PageReport> {
        self.pages
            .iter()
            .filter(|page| page.disposition == disposition)
            .collect()
    }
}

/// One page's planned file write: the patched `bytes`, and `base_hash` over the bytes they were computed FROM. The
/// base hash is what makes the write a CAS rather than a hopeful overwrite - the plan's authority to replace a file
/// expires the moment that file stops being the one it read.
// Kotlin's plain class has identity equality and no useful `toString`, so this derives neither.
pub struct PlannedWrite {
    pub base_hash: String,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for PlannedWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlannedWrite").finish_non_exhaustive()
    }
}

/// The whole corpus, resolved but not yet applied: what every page's identity WILL be, and, for the pages that get
/// patched, the exact bytes that will land. [`AdoptionPass::apply`] is a pure execution of this, and the dry run is a
/// pure rendering of it, which is what makes the two impossible to disagree.
// Kotlin's plain class has identity equality and no useful `toString`, so this derives neither.
pub struct Plan {
    pub mode: Mode,
    /// Every page, in rank-then-frontmatter-then-path order (the bind order [`AdoptionPass::apply`] must keep).
    pub pages: Vec<PageReport>,
    // hazard 3: Kotlin's HashMap (AdoptionPass.kt:283), unordered on both sides and only looked up.
    patched: HashMap<RootedPath, PlannedWrite>,
    /// The authority the plan was RESOLVED under, carried so [`AdoptionPass::apply`] binds under exactly the same
    /// rule (C0). Re-deriving it here would let the two drift, and the drift would be silent: the resolve would refuse
    /// to take an id and the bind would take it anyway.
    pub supersession: Supersession,
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plan")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl Plan {
    /// Kotlin defaults `supersession` to `Supersession.NONE`. Rust has no default arguments, so it is an explicit
    /// parameter, and [`Supersession::none`] is that default.
    pub fn new(
        mode: Mode,
        pages: Vec<PageReport>,
        patched: HashMap<RootedPath, PlannedWrite>,
        supersession: Supersession,
    ) -> Plan {
        Plan {
            mode,
            pages,
            patched,
            supersession,
        }
    }

    /// `root`'s section of the report: the per-tree unit the `adopt` output prints.
    pub fn report(&self, root: &RootName) -> Report {
        Report {
            mode: self.mode,
            pages: self
                .pages
                .iter()
                .filter(|page| page.root == *root)
                .cloned()
                .collect(),
        }
    }

    /// The write [`AdoptionPass::apply`] will perform for `page`, or `None` when the page needs none.
    pub fn write_for(&self, page: &RootedPath) -> Option<&PlannedWrite> {
        self.patched.get(page)
    }

    /// The bytes [`AdoptionPass::apply`] will write for `page`, or `None` when the page needs no write (what a PREVIEW
    /// renders).
    pub fn bytes_for(&self, page: &RootedPath) -> Option<&[u8]> {
        self.patched
            .get(page)
            .map(|planned| planned.bytes.as_slice())
    }
}

/// One page in hand: its rooted identity-to-be and the bytes both the resolve and the patch read.
struct Draft {
    page: RootedPath,
    bytes: Vec<u8>,
}

impl AdoptionPass {
    /// Validates and orders `sources` by `root_rank`, then wires the collaborators.
    pub fn new(
        sources: Vec<AdoptionPassSource>,
        root_rank: &dyn Fn(&RootName) -> i32,
        ports: AdoptionPassPorts,
    ) -> Result<AdoptionPass, AdoptionSourceError> {
        // hazard 3: Kotlin compares `names.size` with `names.toSet().size` (AdoptionPass.kt:131) and lists the
        // duplicates from `groupingBy { it }.eachCount()`, a LinkedHashMap in first-occurrence order; the IndexMap
        // counts in the same order.
        let mut counts: IndexMap<&RootName, usize> = IndexMap::new();
        for source in &sources {
            *counts.entry(&source.root).or_default() += 1;
        }
        if counts.len() != sources.len() {
            let duplicated: Vec<String> = counts
                .iter()
                .filter(|(_, count)| **count > 1)
                .map(|(name, _)| name.to_string())
                .collect();
            // hazard 11: Kotlin's `require` throws (:131); see AdoptionSourceError.
            return Err(AdoptionSourceError::DuplicateRoots(duplicated.join(", ")));
        }
        // A root the rank source does not know comes back -1, which would otherwise silently sort it FIRST - i.e.
        // silently seat an unknown root as the top-rank winner (the `IndexBuilder` guard).
        if let Some(unknown) = sources.iter().find(|source| root_rank(&source.root) < 0) {
            // hazard 11: Kotlin's `require` throws (:137); see AdoptionSourceError.
            return Err(AdoptionSourceError::UnknownRoot(unknown.root.clone()));
        }
        let mut sources = sources;
        // Sorted by the shared D7 rank, never trusted from the caller: the plan must be DETERMINISTIC, and the same
        // corpus must produce the same report and the same patched bytes on every run.
        // hazard 2: Kotlin's `sortedBy` (:143) is a stable sort on the `Int` rank; so is `sort_by_key`.
        sources.sort_by_key(|source| root_rank(&source.root));
        let store_of = sources
            .iter()
            .map(|source| (source.root.clone(), Arc::clone(&source.store)))
            .collect();
        let scanned_roots = sources.iter().map(|source| source.root.clone()).collect();

        let AdoptionPassPorts {
            id_map,
            identity,
            patcher,
            root_loss,
            citations,
            registered_roots,
            policies,
        } = ports;
        let absence = AbsenceClassifier::new(Arc::clone(&id_map), policies.clone());
        Ok(AdoptionPass {
            sources,
            id_map,
            identity,
            patcher,
            root_loss,
            citations,
            registered_roots,
            policies,
            store_of,
            scanned_roots,
            absence,
        })
    }

    /// The whole pass: [`plan`](Self::plan), then (unless the mode is [`Mode::Preview`], whose contract is zero
    /// writes) [`apply`](Self::apply) of THAT plan. Returns it, because the plan is also the report: the dry run
    /// renders the very same object the write phase executes, so a preview cannot disagree with the write it previews.
    ///
    /// Kotlin defaults `log_intent` to a callback that does nothing. Rust has no default arguments, so it is an
    /// explicit parameter, and `&mut |_, _| Ok(())` is that default.
    pub fn run(
        &self,
        mode: Mode,
        log_intent: &mut dyn FnMut(&RootedPath, PageId) -> IntentResult,
    ) -> Result<Plan, AdoptionPassError> {
        let plan = self.plan(mode)?;
        if mode != Mode::Preview {
            self.apply(&plan, log_intent)?;
        }
        Ok(plan)
    }

    /// PHASE 1, READ-ONLY: scans every configured root, resolves the whole corpus's identity in ONE pass (every
    /// duplicate contest within its own root), and computes each accepted page's patched bytes. Writes nothing - not a
    /// file, not a row - so an abort here (a root that vanishes mid-scan) costs nothing.
    ///
    /// ALL roots are scanned before the FIRST resolve. The original reason - a not-yet-scanned root's binding
    /// reading as DETACHED - cannot arise here: the scanned roots are fixed to every source root up front. What
    /// genuinely depends on scanning first is WITHIN-root witness completeness, and note the strictly required
    /// rule is weaker than the one enforced: a root must be scanned FULLY before any of ITS OWN pages resolve
    /// (`owner_of` is root-scoped, so other roots cannot matter). Scanning everything up front is simply the
    /// cheapest way to guarantee that. Break it and, for an owner whose binding is MATERIALIZED, the unwitnessed
    /// owner sits under a root that IS scanned, the visibility gate falls through to `materialized`,
    /// it stops counting as an owner, and a claimant resolved first takes its id - inverting §5.2. The damage is
    /// the BINDING: `/p/{root}/{id}` moves to the claimant, the beaten owner is minted a fresh id, and the
    /// `DuplicateId` is recorded the wrong way round. Its FILE survives, and not by luck - a materialized owner's
    /// `id:` is already in the file, so the patcher answers `AlreadyPresent` and the page plans as MAPPED. An
    /// UNMATERIALIZED owner is undisplaceable and never inverts at all.
    pub fn plan(&self, mode: Mode) -> Result<Plan, AdoptionPassError> {
        let mut scanned = Vec::new();
        for source in &self.sources {
            scanned.extend(self.scan(source)?);
        }
        // Parse once per draft for resolution, ordering and the complete scan-order witness.
        let observed_raw: IndexMap<RootedPath, Option<String>> = scanned
            .iter()
            .map(|draft| (draft.page.clone(), self.patcher.read_id_value(&draft.bytes)))
            .collect();
        let observed: IndexMap<&RootedPath, Option<PageId>> = observed_raw
            .iter()
            .map(|(page, raw)| (page, raw.as_deref().and_then(PageId::of)))
            .collect();
        // The witness records the id each walked path was observed to carry, not merely that it was walked:
        // [`BindingVisibility::is_owner`] needs it to tell a reused path apart from an unmaterialized page
        // witnessing itself.
        let witnessed: IndexMap<RootedPath, Witness> = observed
            .iter()
            .map(|(page, id)| ((*page).clone(), Witness { observed_id: *id }))
            .collect();
        // Within each root, frontmatter-carrying drafts resolve FIRST, then by path - `IndexBuilder`'s
        // `precedenceOrdered`, ported here because it is load-bearing for the SAME reason: with the path-reuse
        // gate below, an id-less newcomer at a VACATED path can otherwise resolve first, claim the id off the
        // stale binding at its own path, and leave the page whose file still carries that id reassigned. The
        // primary key keeps roots in rank order; the sort is stable, so path order survives inside each tier.
        // hazard 3: Kotlin's `associate` (:274) is only looked up.
        let root_order: HashMap<&RootName, usize> = self
            .sources
            .iter()
            .enumerate()
            .map(|(index, source)| (&source.root, index))
            .collect();
        let mut drafts = scanned;
        drafts.sort_by_key(|draft| {
            (
                root_order[&draft.page.root],
                observed[&draft.page].is_none(),
            )
        });
        // hazard 3: Kotlin's HashMaps (:282, :283), only looked up (and counted, for `patched`).
        let mut claimed: HashMap<RootedPageId, RootedPath> = HashMap::new();
        let mut patched: HashMap<RootedPath, PlannedWrite> = HashMap::new();
        // The SAME supersession rule `IndexBuilder` resolves and binds under (C0) - one object, so the two passes
        // cannot drift into disagreeing about whose id is whose. This pass mints no proofs either.
        let eligible_policies = self.policies.clone();
        let supersession = Supersession::new(
            witnessed.keys().cloned().collect(),
            self.scanned_roots.clone(),
            self.registered_roots.clone(),
            HashSet::new(),
            Box::new(move |path| allows_rooted_file(&eligible_policies, path)),
        );

        let mut pages = Vec::with_capacity(drafts.len());
        // Consuming each draft releases its input bytes as soon as its planned output is ready.
        for draft in drafts {
            let root = &draft.page.root;
            // hazard 7: not a regex match; `find` is the id map lookup (:297).
            let mapped_id = self.id_map.find(&draft.page)?.map(|binding| binding.id);
            let assignment = self.identity.resolve(
                &draft.page,
                observed_raw[&draft.page].as_deref(),
                mapped_id,
                // Duplicate-detection seam, ROOT-SCOPED to this draft's own root (per-root identity, C5): within-run
                // claims first, then id_map bindings classified by the shared D16 rule, then the TOMBSTONES - a
                // retired id is reserved forever WITHIN its root. A cross-root duplicate is legal, so `owner_of` never
                // returns an owner in another root.
                |id| {
                    let rooted = RootedPageId {
                        root: root.clone(),
                        id,
                    };
                    if let Some(owner) = claimed.get(&rooted) {
                        return Ok(Some(owner.clone()));
                    }
                    if let Some(binding) = self.id_map.binding_in_root(root, id)?
                        && BindingVisibility::is_owner(
                            &binding,
                            &witnessed,
                            &self.scanned_roots,
                            &self.registered_roots,
                            &supersession,
                            &|path: &RootedPath| self.allows_file(path),
                        )
                    {
                        return Ok(Some(binding.path));
                    }
                    Ok::<_, StoreError>(
                        self.id_map
                            .retired_at(root, id)?
                            .map(|retired| retired.path),
                    )
                },
            )?;
            claimed.insert(
                RootedPageId {
                    root: root.clone(),
                    id: assignment.id,
                },
                draft.page.clone(),
            );
            pages.push(self.plan_page(mode, &draft, assignment, &mut patched));
        }

        tracing::info!(
            "adoption plan ({}) over {} root(s): {} page(s), {} to materialize, {} with issues",
            mode.name(),
            self.sources.len(),
            pages.len(),
            patched.len(),
            pages.iter().filter(|page| !page.issues.is_empty()).count()
        );
        Ok(Plan::new(mode, pages, patched, supersession))
    }

    /// PHASE 2: materializes `plan`: id_map bindings for every page, and the planned bytes for the pages that carry a
    /// patch. Never called for [`Mode::Preview`], whose contract is zero writes.
    ///
    /// **RE-PROBES every root before the first write.** The plan was resolved against all of them, so a root that has
    /// gone away since must abort the whole run rather than half-apply it: a corpus whose identity is partly adopted is
    /// the state an operator would never think to re-check. Adopt deletes nothing and is idempotent, so aborting costs
    /// only a re-run.
    ///
    /// `log_intent` is invoked (page + id) immediately BEFORE each ContentStore write: the pre-write intent log the
    /// durability policy requires. FAILS with [`RootUnavailable`] if a root is gone, [`PlanStale`] if a PAGE moved under
    /// the plan, and [`AdoptWriteFailed`] if a write faulted. All three ABORT the run rather than improvise, and all
    /// three leave only state a re-run converges on.
    ///
    /// Kotlin defaults `log_intent` to a callback that does nothing; it is explicit here, as on [`run`](Self::run).
    pub fn apply(
        &self,
        plan: &Plan,
        log_intent: &mut dyn FnMut(&RootedPath, PageId) -> IntentResult,
    ) -> Result<(), AdoptionPassError> {
        if plan.mode == Mode::Preview {
            return Err(AdoptionPassError::PreviewPlan);
        }
        // One id, one page - checked before the first bind, never after the last (see [`require_distinct_ids`]).
        // PREVIEW renders the same plan and writes nothing, so the check belongs on the arm that makes it durable.
        // hazard 3: Kotlin's `associate` (:348) is a LinkedHashMap in plan order, and the refusal lists its groups in that
        // order; the IndexMap keeps it.
        // hazard 11: `require_distinct_ids` returns the Kotlin `check` failure as `DuplicateIds`; AdoptCommand.kt:281
        // rethrows it.
        require_distinct_ids(
            &plan
                .pages
                .iter()
                .map(|page| {
                    let target = RootedPath {
                        root: page.root.clone(),
                        path: page.path.clone(),
                    };
                    (target, page.id)
                })
                .collect(),
        )?;
        for source in &self.sources {
            // hazard 11: Kotlin throws RootUnavailable (:350), and a failing probe from inside `markIfGone`; AdoptCommand.kt:259
            // prints the first as the mid-run abort and dispatches the second by its own type (here by `From<RootStoreError>`).
            if self.root_loss.mark_if_gone(&source.root, &*source.store)? {
                return Err(RootUnavailable {
                    root: source.root.clone(),
                    reason: UnavailableCause::Vanished,
                }
                .into());
            }
        }

        for page in &plan.pages {
            let target = RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            };
            let id_in_file = page.source == Source::Frontmatter;
            let outcome = self
                .id_map
                .bind(&target, page.id, id_in_file, &plan.supersession)?;
            if let BindOutcome::Refused { held_by, .. } = outcome {
                // hazard 11: Kotlin's `check` (:357) throws IllegalStateException inside the try body of the CLI's
                // catch (AdoptCommand.kt:243-284), so it is an `Err` with the same message; :281 rethrows it.
                // hazard 13: Kotlin prints `heldBy`, a data class, with its generated `toString`.
                return Err(AdoptionPassError::BindRefused(format!(
                    "adoption resolved {} for {} in '{}', and the bind REFUSED it (RootedPath(root={}, path={}) still \
                     holds it). The resolver and the bind gate disagree about who owns that id; adopt aborts rather \
                     than improvise a supersession neither of them authorized.",
                    page.id.value(),
                    page.path.value(),
                    page.root,
                    held_by.root,
                    held_by.path,
                )));
            }
            if let Some(planned) = plan.write_for(&target) {
                // Intent BEFORE write (durability policy), write, THEN mark materialized.
                // hazard 11: a throwing Kotlin callback escapes here (:364); AdoptCommand.kt:276-280 contains its own
                // `CommandEventPublicationFailed`.
                log_intent(&target, page.id).map_err(AdoptionPassError::IntentFailed)?;
                self.materialize(&target, planned)?;
                self.id_map.mark_materialized(&target)?;
            }
            for issue in &page.issues {
                self.id_map.record(issue)?;
            }
        }
        let materialized = plan
            .pages
            .iter()
            .filter(|page| page.disposition == Disposition::Materialized)
            .count();
        tracing::info!(
            "adoption pass ({}): {} page(s) bound, {materialized} materialized",
            plan.mode.name(),
            plan.pages.len()
        );
        Ok(())
    }

    /// ONE page's file write: the non-resurrecting, non-clobbering CAS (see the [`AdoptionPass`] doc). Every arm but
    /// `Written` ABORTS the run - there is no arm on which improvising is the safe move:
    ///  - `Deleted`: the page is gone. [`ContentStore::write`] would have RECREATED it (parents and all), which
    ///    is how a lost root came back as a partial skeleton tree. Refuse, and say which page.
    ///  - `Mismatch`: the file is no longer the one the patch was computed from. The planned bytes are stale;
    ///    writing them would silently revert whoever edited it.
    ///  - `Unreadable`: the write faulted. Its `target_mutated` is carried out verbatim rather than flattened,
    ///    because "nothing landed" and "the AUTHORITY holds the bytes but the local mirror does not" are different
    ///    things to tell an operator - and the second one SELF-HEALS, since every non-PREVIEW run hydrates the mirror
    ///    before it plans.
    ///
    /// A root that went away raises [`RootUnavailable`] from inside the store (already marked); the root-loss boundary
    /// carries it out unchanged, and re-classifies a raw IO fault that turns out to BE a lost root.
    fn materialize(
        &self,
        target: &RootedPath,
        planned: &PlannedWrite,
    ) -> Result<(), AdoptionPassError> {
        let store = &self.store_of[&target.root];
        let result = self
            .root_loss
            .guarding::<_, RootStoreError, AdoptionPassError>(&target.root, &**store, || {
                store.compare_and_swap_write(
                    &target.path,
                    &planned.base_hash,
                    &planned.bytes,
                    &|bytes: &[u8]| self.citations.content_hash(bytes),
                )
            })?;
        // hazard 11: Kotlin throws PlanStale (:395, :396) and AdoptWriteFailed (:397); AdoptCommand.kt:260 and
        // :261-275 print each as the stale-page abort.
        match result {
            CasResult::Written { .. } => Ok(()),
            CasResult::Deleted => Err(AdoptionPassError::PlanStale(PlanStale {
                page: target.clone(),
                reason: "the page was deleted after the plan read it".to_owned(),
            })),
            CasResult::Mismatch { .. } => Err(AdoptionPassError::PlanStale(PlanStale {
                page: target.clone(),
                reason: "the page changed on disk after the plan read it".to_owned(),
            })),
            CasResult::Unreadable {
                cause,
                target_mutated,
            } => Err(AdoptionPassError::AdoptWriteFailed(AdoptWriteFailed {
                page: target.clone(),
                reason: cause,
                target_mutated,
            })),
        }
    }

    /// ONE root's tree, in path order, under the shared root-loss exit boundary.
    fn scan(&self, source: &AdoptionPassSource) -> Result<Vec<Draft>, AdoptionPassError> {
        self.root_loss
            .guarding::<_, AdoptionPassError, AdoptionPassError>(
                &source.root,
                &*source.store,
                || {
                    let mut pages: Vec<(String, TreePath)> = source
                        .store
                        .scan()?
                        .files
                        .into_iter()
                        .map(|file| file.path)
                        .filter(|path| path.name().ends_with(".md"))
                        .map(|path| (path.value(), path))
                        .collect();
                    // hazard 2: Kotlin's `sortedBy { it.value }` (:409) is a stable sort by `String.compareTo`, UTF-16 code
                    // units.
                    pages.sort_by(|(a, _), (b, _)| kt::cmp_utf16(a, b));
                    let mut drafts = Vec::with_capacity(pages.len());
                    for (_, path) in pages {
                        // CLASSIFIED, not `checkNotNull` (the indexing reader's classified-read rule, which this had
                        // escaped): a bare null read cannot tell a page deleted mid-scan from a root that went away UNDER
                        // the scan, and the resulting failure would walk straight past the `guarding` boundary above -
                        // bypassing the classifier, leaving the root unmarked, and handing the CLI a stack trace where it
                        // had an actionable "restore the path and re-run" to print.
                        //
                        // **Adopt ABORTS on an unverified absence (C1), where the indexer merely carries on.** It is the
                        // asymmetry between reading and WRITING: this pass materializes ids into the operator's own files
                        // and binds permalinks off a resolve that ran over every root at once, so a page it could not read
                        // - whose row the index still holds - means the corpus it is resolving against is not the corpus.
                        // Adopt never runs against a view it cannot verify; it says so, and the operator re-runs.
                        let target = RootedPath {
                            root: source.root.clone(),
                            path,
                        };
                        let bytes = match self.absence.read(&*source.store, &target)? {
                            ContentRead::Bytes(bytes) => bytes,
                            // hazard 11: Kotlin throws RootUnavailable (:425) inside `guarding`, whose rethrow arm passes it
                            // out unprobed and unmarked (RootLossClassifier.kt:63-64); AdoptCommand.kt:259 prints it.
                            ContentRead::RootDown => {
                                return Err(RootUnavailable {
                                    root: source.root.clone(),
                                    reason: UnavailableCause::Vanished,
                                }
                                .into());
                            }
                            // hazard 11: Kotlin throws AbsenceUnverified (:426); `guarding` does not catch it, and
                            // AdoptCommand.kt:281 rethrows it.
                            ContentRead::AbsenceUnknown => {
                                return Err(AdoptionPassError::AbsenceUnverified(
                                    AbsenceUnverified::at(&target),
                                ));
                            }
                            // Never indexed and no longer on disk: it lost a race with an ordinary `rm`, it has no binding
                            // to protect, and there is nothing here to adopt. Skipping it costs the pass nothing.
                            ContentRead::ConfirmedAbsent => continue,
                        };
                        drafts.push(Draft {
                            page: target,
                            bytes,
                        });
                    }
                    Ok(drafts)
                },
            )
    }

    fn allows_file(&self, path: &RootedPath) -> bool {
        allows_rooted_file(&self.policies, path)
    }

    /// One page's planned outcome. The patch is computed HERE, in the read-only phase, and its bytes are handed to the
    /// plan: the preview and the write are then the same bytes by construction, and the write phase never re-derives
    /// anything it could get wrong.
    fn plan_page(
        &self,
        mode: Mode,
        draft: &Draft,
        assignment: Assignment,
        patched: &mut HashMap<RootedPath, PlannedWrite>,
    ) -> PageReport {
        let mut issues: Vec<IdentityIssue> = assignment.issue.into_iter().collect();
        let page = &draft.page;

        let disposition = if assignment.source == Source::Frontmatter {
            Disposition::AlreadyMaterialized
        } else if mode == Mode::Record {
            Disposition::Mapped
        } else {
            match self.patcher.patch(&draft.bytes, assignment.id) {
                PatchResult::Patched { bytes } => {
                    // The base hash is captured HERE, off the very bytes the patch was derived from, so the CAS in
                    // [`AdoptionPass::apply`] is asserting exactly the read this plan was built on - not a re-read.
                    let planned = PlannedWrite {
                        base_hash: self.citations.content_hash(&draft.bytes),
                        bytes,
                    };
                    patched.insert(page.clone(), planned);
                    if mode == Mode::Preview {
                        Disposition::WouldMaterialize
                    } else {
                        Disposition::Materialized
                    }
                }
                // A column-0 `id` key whose value is not this page's assigned id: never overwritten.
                PatchResult::AlreadyPresent => Disposition::Mapped,
                PatchResult::Refused { message, .. } => {
                    issues.push(IdentityIssue::PatchRefused(PatchRefused {
                        root: page.root.clone(),
                        path: page.path.clone(),
                        message,
                    }));
                    Disposition::Refused
                }
            }
        };
        PageReport {
            root: page.root.clone(),
            path: page.path.clone(),
            id: assignment.id,
            source: assignment.source,
            disposition,
            issues,
        }
    }
}

/// The corpus moved under a plan that had already been resolved: `page` was deleted, changed, or could not be
/// written. Distinct from [`RootUnavailable`] on purpose - the DISK is fine, one PAGE is not what it was - and the
/// two want different words from the operator ("restore the root" vs "something is writing to your tree").
///
/// It aborts rather than skipping because the plan IS the report: a page reported MATERIALIZED that was quietly
/// stepped over would make the printed run a lie, and the two things adopt could do instead - recreate a deleted
/// page, or overwrite an edited one with bytes derived from a stale read - are both worse than stopping. Adopt
/// deletes nothing and is idempotent, so the cost of aborting is one re-run against whatever is there now.
#[derive(Debug, Clone)]
pub struct PlanStale {
    pub page: RootedPath,
    pub reason: String,
}

impl fmt::Display for PlanStale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "adoption plan is stale at {}:{}: {}",
            self.page.root,
            self.page.path.value(),
            self.reason
        )
    }
}

impl Error for PlanStale {}

/// A planned write FAULTED at `page` (permission, locked file, transport, a failed mirror apply) - as distinct from
/// [`PlanStale`], where the write was refused because the target was no longer the page the plan had read.
///
/// `target_mutated` is the one thing an operator has to know here, and it is the port's own
/// [`CasResult::Unreadable`] `target_mutated`: false means NOTHING landed; true means the bytes may already be DURABLE
/// at the authority even though the operation failed (an object backend whose conditional PUT succeeded and whose local
/// mirror apply then did not). Neither is a corruption, and neither needs a hand-repair: the binding was made, the
/// file either has its id or does not, and a re-run - which hydrates the mirror first - re-plans against whichever
/// of those is true and converges. Adopt is idempotent; this is why that matters.
#[derive(Debug, Clone)]
pub struct AdoptWriteFailed {
    pub page: RootedPath,
    pub reason: String,
    pub target_mutated: bool,
}

impl fmt::Display for AdoptWriteFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "adoption write failed at {}:{}: {}",
            self.page.root,
            self.page.path.value(),
            self.reason
        )?;
        if self.target_mutated {
            f.write_str(" (the bytes may already be durable at the authority)")?;
        }
        Ok(())
    }
}

impl Error for AdoptWriteFailed {}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use indexmap::IndexSet;

    use super::*;
    use crate::content::{
        ContentEntry, ContentFile, ContentStat, CreateResult, ScanResult, StoreRead,
        WatchCallbacks, WatchHandle,
    };
    use crate::model::DuplicateId;
    use crate::principal::EditGrant;
    use crate::repository::{ClaimantState, IdBinding};
    use crate::root::{RetiredBinding, RootAvailability};
    use crate::service::IdProvider;
    use crate::service::absence_classifier::tests::{FakeContentStore, FakeRead, MemIdMap};

    /// One event stream shared by the stores, the id map and the intent callback, so a test sees their relative order.
    type Log = Arc<Mutex<Vec<String>>>;

    fn push(log: &Log, event: String) {
        log.lock().unwrap().push(event);
    }

    /// [`FakeContentStore`] for the walk and the classified reads, plus paths the walk lists without bytes, scripted
    /// probes, a scripted walk failure and scripted CAS answers. Every probe and CAS call is logged.
    struct Store {
        root: RootName,
        inner: FakeContentStore,
        log: Log,
        listed: Vec<TreePath>,
        /// Each `available()` takes the next answer; once empty it asks the inner store.
        probes: Mutex<VecDeque<Result<bool, RootStoreError>>>,
        scan_failure: Mutex<Option<RootStoreError>>,
        /// Each CAS takes the next answer; once empty it answers `Written` with the written bytes' hash.
        cas: Mutex<VecDeque<Result<CasResult, RootStoreError>>>,
        /// (path, base hash, bytes) of every CAS call.
        writes: Mutex<Vec<(TreePath, String, Vec<u8>)>>,
    }

    impl Store {
        fn listing(mut self, path: &str) -> Store {
            self.listed.push(TreePath::require(path).unwrap());
            self
        }

        fn probes(self, answers: Vec<Result<bool, RootStoreError>>) -> Store {
            *self.probes.lock().unwrap() = answers.into();
            self
        }

        fn failing_scan(self, failure: RootStoreError) -> Store {
            *self.scan_failure.lock().unwrap() = Some(failure);
            self
        }

        fn cas(self, answers: Vec<Result<CasResult, RootStoreError>>) -> Store {
            *self.cas.lock().unwrap() = answers.into();
            self
        }

        fn writes(&self) -> Vec<(TreePath, String, Vec<u8>)> {
            self.writes.lock().unwrap().clone()
        }
    }

    impl ContentStore for Store {
        fn available(&self) -> Result<bool, RootStoreError> {
            push(&self.log, format!("probe:{}", self.root));
            match self.probes.lock().unwrap().pop_front() {
                Some(answer) => answer,
                None => self.inner.available(),
            }
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            if let Some(failure) = self.scan_failure.lock().unwrap().take() {
                return Err(failure);
            }
            let mut scan = self.inner.scan()?;
            scan.files
                .extend(self.listed.iter().map(|path| ContentFile {
                    path: path.clone(),
                    raw_name: path.name().to_owned(),
                }));
            Ok(scan)
        }

        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            self.inner.read(path)
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.inner.read_classified(path)
        }

        fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
            self.inner.list(dir)
        }

        fn stat(&self, path: &TreePath) -> Option<ContentStat> {
            self.inner.stat(path)
        }

        fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
            self.inner.write(path, bytes)
        }

        fn compare_and_swap_write(
            &self,
            path: &TreePath,
            base_hash: &str,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            push(&self.log, format!("write:{}:{path}", self.root));
            self.writes
                .lock()
                .unwrap()
                .push((path.clone(), base_hash.to_owned(), bytes.to_vec()));
            match self.cas.lock().unwrap().pop_front() {
                Some(answer) => answer,
                None => Ok(CasResult::Written {
                    new_hash: hasher(bytes),
                }),
            }
        }

        fn create_exclusive(
            &self,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.inner.create_exclusive(path, bytes, hasher)
        }

        fn write_asset_exclusive(
            &self,
            grant: &EditGrant,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.inner.write_asset_exclusive(grant, path, bytes, hasher)
        }

        fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            self.inner.watch(callbacks)
        }
    }

    /// [`MemIdMap`] behind a decorator in place of the SQLDelight id map: it logs each landed bind, mark and issue
    /// write, answers tombstones from a script, keeps the issues, marks a binding by re-binding it materialized, and can
    /// refuse one path's bind or fail one operation.
    struct IdMap {
        inner: MemIdMap,
        log: Log,
        retired: Vec<RetiredBinding>,
        issues: Mutex<Vec<IdentityIssue>>,
        /// (path, holder)
        refuse: Option<(RootedPath, RootedPath)>,
        /// The one operation that fails, with "<operation> failed".
        fail: Option<&'static str>,
    }

    impl IdMap {
        fn new(log: &Log) -> IdMap {
            IdMap {
                inner: MemIdMap::default(),
                log: log.clone(),
                retired: Vec::new(),
                issues: Mutex::default(),
                refuse: None,
                fail: None,
            }
        }

        fn check(&self, operation: &str) -> Result<(), StoreError> {
            match self.fail {
                Some(failing) if failing == operation => {
                    Err(StoreError::new(format!("{operation} failed")))
                }
                _ => Ok(()),
            }
        }
    }

    impl IdMapRepository for IdMap {
        fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
            self.check("find")?;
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
            self.check("retired_at")?;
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
            self.check("binding_in_root")?;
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
            self.check("bind")?;
            if let Some((refused, held_by)) = &self.refuse
                && refused == path
            {
                return Ok(BindOutcome::Refused {
                    id,
                    held_by: held_by.clone(),
                    retired: false,
                });
            }
            let outcome = self.inner.bind(path, id, materialized, supersession)?;
            push(
                &self.log,
                format!("bind:{}:{}:{materialized}", path.root, path.path),
            );
            Ok(outcome)
        }
        fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
            self.check("mark_materialized")?;
            let binding = self.inner.find(path)?.expect("only a bound page is marked");
            self.inner
                .bind(path, binding.id, true, &Supersession::none())?;
            push(&self.log, format!("mark:{}:{}", path.root, path.path));
            Ok(())
        }
        fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
            self.inner.bindings()
        }
        fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
            self.inner.roots()
        }
        fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
            self.check("record")?;
            push(&self.log, format!("record:{}", issue.kind().name()));
            self.issues.lock().unwrap().push(issue.clone());
            Ok(())
        }
        fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
            Ok(self.issues.lock().unwrap().clone())
        }
    }

    /// Kotlin `TestIdProvider`: a deterministic sequence from 1.
    struct Counter(AtomicU64);

    impl IdProvider for Counter {
        fn next(&self) -> PageId {
            minted(self.0.fetch_add(1, Ordering::Relaxed) + 1)
        }
    }

    /// RequireDistinctIdsTest's broken provider: the same id for every page.
    struct Colliding;

    impl IdProvider for Colliding {
        fn next(&self) -> PageId {
            pid("01890a5d-ac96-774b-bcce-b302099a8057")
        }
    }

    /// The pass's collaborators, shared across the passes a test makes.
    struct World {
        log: Log,
        roots: Vec<RootName>,
        availability: Arc<RootAvailability>,
        id_map: Arc<IdMap>,
    }

    impl World {
        /// Collaborators for `roots`, in rank order.
        fn new(roots: &[RootName]) -> World {
            World::with(roots, |id_map| id_map)
        }

        fn with(roots: &[RootName], configure: impl FnOnce(IdMap) -> IdMap) -> World {
            let log = Log::default();
            World {
                id_map: Arc::new(configure(IdMap::new(&log))),
                log,
                roots: roots.to_vec(),
                availability: Arc::new(RootAvailability::new(Arc::new(kt::SystemClock))),
            }
        }

        fn store(&self, root: RootName, inner: FakeContentStore) -> Store {
            Store {
                root,
                inner,
                log: self.log.clone(),
                listed: Vec::new(),
                probes: Mutex::default(),
                scan_failure: Mutex::default(),
                cas: Mutex::default(),
                writes: Mutex::default(),
            }
        }

        fn rank(&self) -> impl Fn(&RootName) -> i32 + '_ {
            |name| {
                self.roots
                    .iter()
                    .position(|root| root == name)
                    .map_or(-1, |at| at as i32)
            }
        }

        fn ports(&self, ids: Arc<dyn IdProvider>) -> AdoptionPassPorts {
            AdoptionPassPorts {
                id_map: self.id_map.clone(),
                identity: Arc::new(PageIdentityService::new(ids)),
                patcher: Arc::new(FrontmatterPatcher::default()),
                root_loss: Arc::new(RootLossClassifier::new(self.availability.clone())),
                citations: CitationFactory,
                registered_roots: self.roots.iter().cloned().collect(),
                policies: self
                    .roots
                    .iter()
                    .map(|root| (root.clone(), ContentPathPolicy::all()))
                    .collect(),
            }
        }

        fn pass(&self, stores: &[Arc<Store>]) -> AdoptionPass {
            self.pass_with(stores, Arc::new(Counter(AtomicU64::new(0))))
        }

        fn pass_with(&self, stores: &[Arc<Store>], ids: Arc<dyn IdProvider>) -> AdoptionPass {
            AdoptionPass::new(sources(stores), &self.rank(), self.ports(ids)).unwrap()
        }

        fn events(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }

        fn marked(&self, root: &RootName) -> Option<UnavailableCause> {
            self.availability
                .current()
                .unavailable()
                .get(root)
                .map(|down| down.cause)
        }
    }

    fn sources(stores: &[Arc<Store>]) -> Vec<AdoptionPassSource> {
        stores
            .iter()
            .map(|store| AdoptionPassSource {
                root: store.root.clone(),
                store: store.clone(),
            })
            .collect()
    }

    fn no_intent(_: &RootedPath, _: PageId) -> IntentResult {
        Ok(())
    }

    /// An intent callback that logs each announced write.
    fn logging(log: &Log) -> impl FnMut(&RootedPath, PageId) -> IntentResult + '_ {
        move |target, _| {
            push(log, format!("intent:{}:{}", target.root, target.path));
            Ok(())
        }
    }

    fn failure<T>(result: Result<T, AdoptionPassError>) -> AdoptionPassError {
        match result {
            Ok(_) => panic!("expected the pass to fail"),
            Err(failure) => failure,
        }
    }

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197b555-1111-7222-8333-444455556666";
    const PLAIN: &str = "# Plain\n";
    const TITLED: &str = "---\ntitle: T\n---\nbody\n";
    /// AdoptionPassTest's crafted would-refuse page: a quoted key (the case-9 class).
    const REFUSED: &str = "---\n'quoted': key\n---\nbody\n";
    const NOT_A_MAPPING: &str = "frontmatter keys and values must be plain unquoted scalars \u{2014} quoted, flow, \
                                 anchor/alias, tag, and block-scalar syntax is not supported for in-place id insertion";

    fn carried(id: &str) -> String {
        format!("---\nid: {id}\n---\nbody\n")
    }

    fn pid(raw: &str) -> PageId {
        PageId::require(raw).unwrap()
    }

    /// The `n`th id [`Counter`] hands out.
    fn minted(n: u64) -> PageId {
        pid(&format!("01900000-0000-7000-8000-{n:012}"))
    }

    fn docs() -> RootName {
        RootName::PRIMARY
    }

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    fn rooted(root: RootName, raw: &str) -> RootedPath {
        RootedPath {
            root,
            path: TreePath::require(raw).unwrap(),
        }
    }

    fn page(text: &str) -> FakeRead {
        FakeRead::Bytes(text.as_bytes().to_vec())
    }

    fn io(message: &str) -> RootStoreError {
        RootStoreError::Io(std::io::Error::other(message.to_owned()))
    }

    fn paths(pages: &[PageReport]) -> Vec<String> {
        pages
            .iter()
            .map(|page| format!("{}:{}", page.root, page.path))
            .collect()
    }

    fn report_page<'p>(plan: &'p Plan, root: RootName, raw: &str) -> &'p PageReport {
        let target = rooted(root, raw);
        plan.pages
            .iter()
            .find(|page| page.root == target.root && page.path == target.path)
            .unwrap_or_else(|| panic!("{raw} is not in the plan"))
    }

    // ---- ported ----

    // AdoptionPassTest. Kotlin builds the source over a LocalContentStore it never reads; the assertion is on the
    // constructor alone, so the Rust source is a fake store.
    #[test]
    fn duplicate_source_roots_are_refused_before_rank_can_silently_choose_a_winner() {
        let world = World::new(&[docs()]);
        let store = Arc::new(world.store(docs(), FakeContentStore::new()));
        let failure = AdoptionPass::new(
            sources(&[store.clone(), store]),
            &world.rank(),
            world.ports(Arc::new(Counter(AtomicU64::new(0)))),
        )
        .expect_err("a duplicate source root is refused");
        assert!(
            failure
                .to_string()
                .contains("duplicate source root(s): docs")
        );
        assert_eq!(
            failure,
            AdoptionSourceError::DuplicateRoots("docs".to_owned())
        );
    }

    // ---- Rust-only: mirrors over fakes of Kotlin tests whose ports need the real store and id map ----

    // Mirrors RequireDistinctIdsTest's case, which runs over a LocalContentStore on a temp tree and the SQLDelight id
    // map: fakes serve the same two virgin pages, and the id map is an empty in-memory one. "No file rewritten" is
    // asserted as no CAS call at all.
    #[test]
    fn adoption_pass_the_same_plan_throws_on_the_arm_that_makes_it_durable_no_bind_no_file_rewritten()
     {
        let world = World::new(&[docs()]);
        let store = Arc::new(
            world.store(
                docs(),
                FakeContentStore::new()
                    .with("alpha.md", page("# Alpha\n\nbody\n"))
                    .with("beta.md", page("# Beta\n\nbody\n")),
            ),
        );
        let adopt = world.pass_with(std::slice::from_ref(&store), Arc::new(Colliding));
        // PREVIEW renders the same plan and writes nothing, so the check belongs on `apply`, not on `plan`.
        let plan = adopt.plan(Mode::Materialize).unwrap();

        let refusal = failure(adopt.apply(&plan, &mut no_intent));

        assert!(matches!(refusal, AdoptionPassError::DuplicateIds(_)));
        assert!(refusal.to_string().contains("ONE id for SEVERAL pages"));
        // Refused before the re-probe and before the first bind: nothing is bound and nothing is written.
        assert!(world.events().is_empty());
        assert!(store.writes().is_empty());
    }

    // Mirrors AbsenceClassifierTest's case, whose store delegates the walk to a real tree and answers NoBytes to every
    // read, over IndexHarness's SQLDelight id map: here a fake store's walk lists `doc.md` with no bytes for it, and the
    // id map is the in-memory one.
    #[test]
    fn adopt_aborts_on_an_unverified_absence_it_writes_ids_into_the_operators_own_files_and_it_will_not_guess()
     {
        let id = pid(X);
        let bound = rooted(docs(), "doc.md");
        let world = World::new(&[docs()]);
        world
            .id_map
            .inner
            .bind(&bound, id, false, &Supersession::none())
            .unwrap();
        let vanishing = Arc::new(
            world
                .store(docs(), FakeContentStore::new())
                .listing("doc.md"),
        );
        let pass = AdoptionPass::new(
            sources(&[vanishing]),
            &|_| 0,
            world.ports(Arc::new(Counter(AtomicU64::new(0)))),
        )
        .unwrap();

        match failure(pass.run(Mode::Record, &mut no_intent)) {
            AdoptionPassError::AbsenceUnverified(abort) => {
                assert_eq!(abort.root, RootName::PRIMARY);
                assert_eq!(abort.subject, "doc.md");
            }
            other => panic!("expected AbsenceUnverified, got {other:?}"),
        }
        // and it destroyed nothing on the way out - the binding it could not read is exactly as it was
        assert_eq!(
            world.id_map.binding_in_root(&docs(), id).unwrap().unwrap(),
            IdBinding {
                path: bound,
                id,
                materialized: false
            }
        );
        assert!(world.events().is_empty());
    }

    // ---- Rust-only: the constructor ----

    // Not in the Kotlin suite. AdoptionPass.kt:131-138: each duplicated name is listed once, in first-occurrence order,
    // and a source the rank does not know is refused rather than sorted first.
    #[test]
    fn the_constructor_lists_each_duplicate_once_in_first_occurrence_order_and_refuses_an_unranked_root()
     {
        let world = World::new(&[docs(), notes()]);
        let docs_store = Arc::new(world.store(docs(), FakeContentStore::new()));
        let notes_store = Arc::new(world.store(notes(), FakeContentStore::new()));
        let duplicated = AdoptionPass::new(
            sources(&[
                notes_store.clone(),
                docs_store.clone(),
                notes_store,
                docs_store.clone(),
                docs_store,
            ]),
            &world.rank(),
            world.ports(Arc::new(Colliding)),
        )
        .err()
        .unwrap();
        assert_eq!(
            duplicated,
            AdoptionSourceError::DuplicateRoots("notes, docs".to_owned())
        );

        let ghost = RootName::require("ghost").unwrap();
        let unranked = AdoptionPass::new(
            sources(&[Arc::new(world.store(ghost, FakeContentStore::new()))]),
            &world.rank(),
            world.ports(Arc::new(Colliding)),
        )
        .err()
        .unwrap();
        assert_eq!(
            unranked.to_string(),
            "source root 'ghost' is unknown to the registry rank"
        );
    }

    // ---- Rust-only: the plan ----

    // Not in the Kotlin suite. AdoptionPass.kt:143 (roots by rank, whatever order the caller passes), :409 (pages by
    // UTF-16 path order, assets never read) and :275-276 (frontmatter-carrying pages first within each root). U+FF41
    // sorts before U+10400 by UTF-8 bytes and after it by UTF-16 units.
    #[test]
    fn record_binds_in_rank_then_frontmatter_then_utf16_path_order_and_writes_no_file() {
        let world = World::new(&[docs(), notes()]);
        let docs_store = Arc::new(
            world.store(
                docs(),
                FakeContentStore::new()
                    .with("\u{FF41}.md", page(PLAIN))
                    .with("\u{10400}.md", page(PLAIN))
                    .with("img.png", page("png"))
                    .with("b.md", page(&carried(X)))
                    .with("a.md", page(TITLED)),
            ),
        );
        let notes_store = Arc::new(
            world.store(
                notes(),
                FakeContentStore::new()
                    .with("c.md", page(PLAIN))
                    .with("z.md", page(&carried(Y))),
            ),
        );

        let plan = world
            .pass(&[notes_store.clone(), docs_store.clone()])
            .run(Mode::Record, &mut no_intent)
            .unwrap();

        assert_eq!(
            paths(&plan.pages),
            [
                "docs:b.md",
                "docs:a.md",
                "docs:\u{10400}.md",
                "docs:\u{FF41}.md",
                "notes:z.md",
                "notes:c.md"
            ]
        );
        assert_eq!(
            plan.pages.iter().map(|page| page.id).collect::<Vec<_>>(),
            [pid(X), minted(1), minted(2), minted(3), pid(Y), minted(4)]
        );
        assert_eq!(
            plan.pages
                .iter()
                .map(|page| page.disposition)
                .collect::<Vec<_>>(),
            [
                Disposition::AlreadyMaterialized,
                Disposition::Mapped,
                Disposition::Mapped,
                Disposition::Mapped,
                Disposition::AlreadyMaterialized,
                Disposition::Mapped
            ]
        );
        assert_eq!(
            world.events(),
            [
                "probe:docs",
                "probe:notes",
                "bind:docs:b.md:true",
                "bind:docs:a.md:false",
                "bind:docs:\u{10400}.md:false",
                "bind:docs:\u{FF41}.md:false",
                "bind:notes:z.md:true",
                "bind:notes:c.md:false",
            ]
        );
        assert_eq!(docs_store.inner.reads(), 4);
        assert!(docs_store.writes().is_empty() && notes_store.writes().is_empty());
        assert_eq!(Mode::Record.name(), "RECORD");
        assert_eq!(Mode::Materialize.name(), "MATERIALIZE");
        assert_eq!(Mode::Preview.name(), "PREVIEW");
    }

    // Not in the Kotlin suite. AdoptionPass.kt:241-242 and :442-470: PREVIEW resolves and patches in memory and binds,
    // marks, records, probes and writes nothing; its planned bytes are the patcher's own output over the bytes the plan
    // read, and its base hash is taken from those same bytes.
    #[test]
    fn preview_persists_nothing_and_plans_the_patchers_exact_bytes() {
        let world = World::new(&[docs()]);
        let store = Arc::new(
            world.store(
                docs(),
                FakeContentStore::new()
                    .with("plain.md", page(PLAIN))
                    .with("titled.md", page(TITLED))
                    .with("refused.md", page(REFUSED))
                    .with("carried.md", page(&carried(X))),
            ),
        );

        let plan = world
            .pass(std::slice::from_ref(&store))
            .run(Mode::Preview, &mut no_intent)
            .unwrap();

        assert!(world.events().is_empty());
        assert!(store.writes().is_empty());
        assert!(world.id_map.issues().unwrap().is_empty());
        assert!(
            world
                .id_map
                .find(&rooted(docs(), "plain.md"))
                .unwrap()
                .is_none()
        );

        let report = plan.report(&docs());
        assert_eq!(report.mode, Mode::Preview);
        let named = |disposition| {
            report
                .pages(disposition)
                .iter()
                .map(|page| page.path.value())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            named(Disposition::WouldMaterialize),
            ["plain.md", "titled.md"]
        );
        assert_eq!(named(Disposition::Refused), ["refused.md"]);
        assert_eq!(named(Disposition::AlreadyMaterialized), ["carried.md"]);
        assert!(plan.report(&notes()).pages.is_empty());

        // carried.md resolves first (frontmatter), then plain.md, refused.md and titled.md take minted ids 1 to 3.
        let plain = rooted(docs(), "plain.md");
        let titled = rooted(docs(), "titled.md");
        assert_eq!(
            plan.bytes_for(&plain).unwrap(),
            format!("---\nid: {}\n---\n# Plain\n", minted(1).value()).as_bytes()
        );
        assert_eq!(
            plan.bytes_for(&titled).unwrap(),
            format!("---\nid: {}\ntitle: T\n---\nbody\n", minted(3).value()).as_bytes()
        );
        match FrontmatterPatcher::default().patch(TITLED.as_bytes(), minted(3)) {
            PatchResult::Patched { bytes } => assert_eq!(plan.bytes_for(&titled).unwrap(), bytes),
            other => panic!("expected the patcher to patch, got {other:?}"),
        }
        assert_eq!(
            plan.write_for(&titled).unwrap().base_hash,
            CitationFactory.content_hash(TITLED.as_bytes())
        );
        assert!(plan.bytes_for(&rooted(docs(), "refused.md")).is_none());
        assert!(plan.bytes_for(&rooted(docs(), "carried.md")).is_none());
        assert_eq!(
            report.issues(),
            [IdentityIssue::PatchRefused(PatchRefused {
                root: docs(),
                path: TreePath::require("refused.md").unwrap(),
                message: NOT_A_MAPPING.to_owned(),
            })]
        );
    }

    // Not in the Kotlin suite (AdoptionPassTest's duplicate-id case runs over the demo-docs fixture tree). AdoptionPass.kt
    // :302-319 and :462-463: two pages in one root carry one frontmatter id; the first in path order keeps it, the copy
    // is minted fresh with the duplicate recorded, and because its file still carries the other page's `id:` the patcher
    // answers AlreadyPresent: it plans as MAPPED and is never written.
    #[test]
    fn a_copied_frontmatter_id_is_reassigned_mapped_and_never_overwritten() {
        let world = World::new(&[docs()]);
        let store = Arc::new(
            world.store(
                docs(),
                FakeContentStore::new()
                    .with("b.md", page(&carried(X)))
                    .with("a.md", page(&carried(X))),
            ),
        );

        let plan = world
            .pass(std::slice::from_ref(&store))
            .run(Mode::Materialize, &mut no_intent)
            .unwrap();

        let kept = report_page(&plan, docs(), "a.md");
        assert_eq!((kept.id, kept.source), (pid(X), Source::Frontmatter));
        assert_eq!(kept.disposition, Disposition::AlreadyMaterialized);
        let copy = report_page(&plan, docs(), "b.md");
        assert_eq!((copy.id, copy.source), (minted(1), Source::Minted));
        assert_eq!(copy.disposition, Disposition::Mapped);
        let duplicate = IdentityIssue::DuplicateId(DuplicateId {
            id: pid(X),
            root: docs(),
            kept_path: TreePath::require("a.md").unwrap(),
            reassigned_path: TreePath::require("b.md").unwrap(),
        });
        assert_eq!(copy.issues, std::slice::from_ref(&duplicate));
        assert_eq!(world.id_map.issues().unwrap(), [duplicate]);
        assert_eq!(
            world.events(),
            [
                "probe:docs",
                "bind:docs:a.md:true",
                "bind:docs:b.md:false",
                "record:DUPLICATE_ID"
            ]
        );
        assert!(store.writes().is_empty());
    }

    // Not in the Kotlin suite (AdoptionPassTest's moved-page case runs over the demo-docs fixture tree). AdoptionPass.kt
    // :275-277 and :302-317: the page carrying X resolves first although its path sorts after the vacated one, and the
    // stale MATERIALIZED binding at the vacated path, whose file now carries no id, is not an owner, so the carrier keeps
    // X; the id-less newcomer at the vacated path, whose own row names X, loses it and is minted. Path order alone
    // would invert both.
    #[test]
    fn a_materialized_page_moved_out_keeps_its_id_and_the_newcomer_at_the_vacated_path_is_minted() {
        let world = World::new(&[docs()]);
        let from = rooted(docs(), "archive/start.md");
        world
            .id_map
            .inner
            .bind(&from, pid(X), true, &Supersession::none())
            .unwrap();
        let store = Arc::new(
            world.store(
                docs(),
                FakeContentStore::new()
                    .with(
                        "archive/start.md",
                        page("---\ntitle: New Start\n---\nbody\n"),
                    )
                    .with(
                        "docs/start.md",
                        page(&format!("---\nid: {X}\ntitle: Start\n---\nbody\n")),
                    ),
            ),
        );

        let plan = world.pass(&[store]).plan(Mode::Record).unwrap();

        assert_eq!(
            paths(&plan.pages),
            ["docs:docs/start.md", "docs:archive/start.md"]
        );
        let carrier = report_page(&plan, docs(), "docs/start.md");
        assert_eq!((carrier.id, carrier.source), (pid(X), Source::Frontmatter));
        let newcomer = report_page(&plan, docs(), "archive/start.md");
        assert_eq!((newcomer.id, newcomer.source), (minted(1), Source::Minted));
        assert_eq!(
            newcomer.issues,
            [IdentityIssue::DuplicateId(DuplicateId {
                id: pid(X),
                root: docs(),
                kept_path: TreePath::require("docs/start.md").unwrap(),
                reassigned_path: TreePath::require("archive/start.md").unwrap(),
            })]
        );
    }

    // Not in the Kotlin suite. AdoptionPass.kt:316: a tombstone reserves its id within its own root, so a page there
    // carrying it is minted fresh with the duplicate naming the tombstone's last path; the same id in another root is
    // legal and keeps it.
    #[test]
    fn a_tombstoned_id_is_reserved_within_its_own_root_only() {
        let world = World::with(&[docs(), notes()], |id_map| IdMap {
            retired: vec![RetiredBinding {
                id: pid(X),
                path: rooted(docs(), "old.md"),
                materialized: true,
                retired_at: 0,
            }],
            ..id_map
        });
        let docs_store = Arc::new(world.store(
            docs(),
            FakeContentStore::new().with("new.md", page(&carried(X))),
        ));
        let notes_store = Arc::new(world.store(
            notes(),
            FakeContentStore::new().with("n.md", page(&carried(X))),
        ));

        let plan = world
            .pass(&[docs_store, notes_store])
            .plan(Mode::Record)
            .unwrap();

        let claimant = report_page(&plan, docs(), "new.md");
        assert_eq!((claimant.id, claimant.source), (minted(1), Source::Minted));
        assert_eq!(
            claimant.issues,
            [IdentityIssue::DuplicateId(DuplicateId {
                id: pid(X),
                root: docs(),
                kept_path: TreePath::require("old.md").unwrap(),
                reassigned_path: TreePath::require("new.md").unwrap(),
            })]
        );
        let elsewhere = report_page(&plan, notes(), "n.md");
        assert_eq!(
            (elsewhere.id, elsewhere.source),
            (pid(X), Source::Frontmatter)
        );
        assert!(elsewhere.issues.is_empty());
    }

    // Not in the Kotlin suite (AdoptionPassTest's cross-root cases run over two real trees and the SQLDelight id map).
    // AdoptionPass.kt:302-317: `owner_of` is root-scoped, so the same id in two roots is no contest in either rank
    // order: a frontmatter claim in one root and the other root's frontmatter or id_map-only claim both keep it, and
    // no issue is raised.
    #[test]
    fn a_cross_root_duplicate_is_no_contest_in_either_rank_order() {
        for (ranks, id_map_only) in [
            ([docs(), notes()], false),
            ([notes(), docs()], false),
            ([docs(), notes()], true),
        ] {
            let world = World::new(&ranks);
            let shared = rooted(notes(), "shared.md");
            world
                .id_map
                .inner
                .bind(&shared, pid(X), !id_map_only, &Supersession::none())
                .unwrap();
            let shared_text = if id_map_only {
                "---\ntitle: Shared\n---\nbody\n".to_owned()
            } else {
                carried(X)
            };
            let docs_store = Arc::new(world.store(
                docs(),
                FakeContentStore::new().with("claimant.md", page(&carried(X))),
            ));
            let notes_store = Arc::new(world.store(
                notes(),
                FakeContentStore::new().with("shared.md", page(&shared_text)),
            ));

            let plan = world
                .pass(&[docs_store, notes_store])
                .run(Mode::Record, &mut no_intent)
                .unwrap();

            let claimant = report_page(&plan, docs(), "claimant.md");
            assert_eq!(
                (claimant.id, claimant.source),
                (pid(X), Source::Frontmatter)
            );
            let other = report_page(&plan, notes(), "shared.md");
            let source = if id_map_only {
                Source::IdMap
            } else {
                Source::Frontmatter
            };
            assert_eq!((other.id, other.source), (pid(X), source));
            assert!(plan.pages.iter().all(|page| page.issues.is_empty()));
            assert!(world.id_map.issues().unwrap().is_empty());
            let holder = |root: RootName| {
                world
                    .id_map
                    .binding_in_root(&root, pid(X))
                    .unwrap()
                    .unwrap()
                    .path
            };
            assert_eq!(holder(docs()), rooted(docs(), "claimant.md"));
            assert_eq!(holder(notes()), shared);
        }
    }

    // Not in the Kotlin suite. AdoptionPass.kt:423-430 under RootLossClassifier.kt:63-64: a page read answering RootDown
    // aborts as RootUnavailable without a probe or a mark; a listed page without bytes that the index never bound is
    // skipped, minting and binding nothing.
    #[test]
    fn a_downed_page_read_aborts_unprobed_and_a_never_indexed_vanished_page_is_skipped() {
        let world = World::new(&[docs()]);
        let downed = Arc::new(
            world.store(
                docs(),
                FakeContentStore::new()
                    .with("a.md", page(PLAIN))
                    .with("b.md", FakeRead::RootDown),
            ),
        );
        match failure(world.pass(&[downed]).plan(Mode::Record)) {
            AdoptionPassError::RootUnavailable(unavailable) => {
                assert_eq!(unavailable.root, docs());
                assert_eq!(unavailable.reason, UnavailableCause::Vanished);
            }
            other => panic!("expected RootUnavailable, got {other:?}"),
        }
        assert!(world.events().is_empty());
        assert_eq!(world.marked(&docs()), None);

        let world = World::new(&[docs()]);
        let racing = Arc::new(
            world
                .store(docs(), FakeContentStore::new().with("kept.md", page(PLAIN)))
                .listing("vanished.md"),
        );
        let plan = world
            .pass(&[racing])
            .run(Mode::Record, &mut no_intent)
            .unwrap();
        assert_eq!(paths(&plan.pages), ["docs:kept.md"]);
        assert_eq!(world.events(), ["probe:docs", "bind:docs:kept.md:false"]);
    }

    // Not in the Kotlin suite. AdoptionPass.kt:405-433 under RootLossClassifier.kt:65-73: an IO failure from the walk or
    // from a page read is re-probed (gone: RootUnavailable, marked; live: the IO failure, unmarked); a failing re-probe
    // replaces the failure with its own; a store's other failure and an id map failure under the classified read are
    // `Other`, returned without a probe.
    #[test]
    fn a_scan_io_failure_is_reprobed_and_every_other_scan_failure_is_returned_unprobed() {
        for live in [false, true] {
            let stores = |world: &World| {
                [
                    world
                        .store(docs(), FakeContentStore::new().with("a.md", page(PLAIN)))
                        .failing_scan(io("EIO")),
                    world.store(
                        docs(),
                        FakeContentStore::new().with("a.md", FakeRead::Io("EIO".to_owned())),
                    ),
                ]
            };
            for at in 0..2 {
                let world = World::new(&[docs()]);
                let [walk, read] = stores(&world);
                let store = if at == 0 { walk } else { read }.probes(vec![Ok(live)]);
                let failed = failure(world.pass(&[Arc::new(store)]).plan(Mode::Record));
                if live {
                    assert!(
                        matches!(&failed, AdoptionPassError::Io(cause) if cause.to_string() == "EIO"),
                        "{failed:?}"
                    );
                    assert_eq!(world.marked(&docs()), None);
                } else {
                    assert!(
                        matches!(&failed, AdoptionPassError::RootUnavailable(down) if down.root == docs()),
                        "{failed:?}"
                    );
                    assert_eq!(world.marked(&docs()), Some(UnavailableCause::Vanished));
                }
                assert_eq!(world.events(), ["probe:docs"]);
            }
        }

        let world = World::new(&[docs()]);
        let unprobeable = world
            .store(docs(), FakeContentStore::new())
            .failing_scan(io("EIO"))
            .probes(vec![Err(RootStoreError::Other(
                "epoch revoke failed".into(),
            ))]);
        match failure(world.pass(&[Arc::new(unprobeable)]).plan(Mode::Record)) {
            AdoptionPassError::Other(cause) => assert_eq!(cause.to_string(), "epoch revoke failed"),
            other => panic!("expected the probe's failure, got {other:?}"),
        }
        assert_eq!(world.marked(&docs()), None);

        let world = World::new(&[docs()]);
        let refusing = world
            .store(docs(), FakeContentStore::new())
            .failing_scan(RootStoreError::Other("walk refused".into()));
        match failure(world.pass(&[Arc::new(refusing)]).plan(Mode::Record)) {
            AdoptionPassError::Other(cause) => assert_eq!(cause.to_string(), "walk refused"),
            other => panic!("expected the store's Other, got {other:?}"),
        }
        assert!(world.events().is_empty());

        let world = World::with(&[docs()], |id_map| IdMap {
            fail: Some("find"),
            ..id_map
        });
        let unbound = world
            .store(docs(), FakeContentStore::new())
            .listing("gone.md");
        match failure(world.pass(&[Arc::new(unbound)]).plan(Mode::Record)) {
            AdoptionPassError::Other(cause) => assert_eq!(cause.to_string(), "find failed"),
            other => panic!("expected the id map's failure as Other, got {other:?}"),
        }
        assert!(world.events().is_empty());
    }

    // ---- Rust-only: the apply ----

    // Not in the Kotlin suite. AdoptionPass.kt:344-372: the re-probe of every root, then per page the bind, then for a
    // patched page the intent, the CAS of the planned bytes over the planned base hash, and the mark, then the page's
    // issues. A refused page is bound unmaterialized and its issue recorded, and nothing else is written.
    #[test]
    fn materialize_announces_each_write_then_writes_the_planned_bytes_then_marks_the_binding() {
        let world = World::new(&[docs()]);
        let store = Arc::new(
            world.store(
                docs(),
                FakeContentStore::new()
                    .with("titled.md", page(TITLED))
                    .with("refused.md", page(REFUSED))
                    .with("plain.md", page(PLAIN)),
            ),
        );

        let plan = world
            .pass(std::slice::from_ref(&store))
            .run(Mode::Materialize, &mut logging(&world.log))
            .unwrap();

        assert_eq!(
            world.events(),
            [
                "probe:docs",
                "bind:docs:plain.md:false",
                "intent:docs:plain.md",
                "write:docs:plain.md",
                "mark:docs:plain.md",
                "bind:docs:refused.md:false",
                "record:PATCH_REFUSED",
                "bind:docs:titled.md:false",
                "intent:docs:titled.md",
                "write:docs:titled.md",
                "mark:docs:titled.md",
            ]
        );
        let writes = store.writes();
        assert_eq!(writes.len(), 2);
        for (path, base_hash, bytes) in &writes {
            let planned = plan.write_for(&rooted(docs(), &path.value())).unwrap();
            assert_eq!(*bytes, planned.bytes);
            assert_eq!(*base_hash, planned.base_hash);
        }
        assert_eq!(writes[0].1, CitationFactory.content_hash(PLAIN.as_bytes()));
        assert_eq!(
            writes[0].2,
            format!("---\nid: {}\n---\n# Plain\n", minted(1).value()).as_bytes()
        );
        assert_eq!(
            plan.pages
                .iter()
                .map(|page| page.disposition)
                .collect::<Vec<_>>(),
            [
                Disposition::Materialized,
                Disposition::Refused,
                Disposition::Materialized
            ]
        );
        let find = |raw| world.id_map.find(&rooted(docs(), raw)).unwrap().unwrap();
        assert!(find("plain.md").materialized);
        assert!(!find("refused.md").materialized);
        assert_eq!(world.id_map.issues().unwrap().len(), 1);
    }

    #[test]
    fn apply_refuses_a_preview_plan() {
        let world = World::new(&[docs()]);
        let pass = world.pass(&[Arc::new(world.store(docs(), FakeContentStore::new()))]);
        let plan = pass.plan(Mode::Preview).unwrap();
        let error = pass.apply(&plan, &mut no_intent).unwrap_err();
        assert!(matches!(error, AdoptionPassError::PreviewPlan));
        assert_eq!(
            error.to_string(),
            "PREVIEW's contract is zero writes; it is rendered from the plan, never applied"
        );
        assert!(world.events().is_empty());
    }

    // Not in the Kotlin suite. AdoptionPass.kt:349-351: apply re-probes every root before the first bind; a root gone
    // since the plan aborts the run with nothing bound (and is marked), and a failing probe aborts with its own failure.
    #[test]
    fn a_root_gone_or_unprobeable_at_apply_aborts_before_the_first_bind() {
        let world = World::new(&[docs(), notes()]);
        let docs_store =
            Arc::new(world.store(docs(), FakeContentStore::new().with("a.md", page(PLAIN))));
        let notes_store = Arc::new(
            world
                .store(notes(), FakeContentStore::new().with("b.md", page(PLAIN)))
                .probes(vec![Ok(false)]),
        );
        let pass = world.pass(&[docs_store.clone(), notes_store]);
        let plan = pass.plan(Mode::Materialize).unwrap();
        match failure(pass.apply(&plan, &mut no_intent)) {
            AdoptionPassError::RootUnavailable(unavailable) => {
                assert_eq!(unavailable.root, notes());
                assert_eq!(unavailable.reason, UnavailableCause::Vanished);
            }
            other => panic!("expected RootUnavailable, got {other:?}"),
        }
        assert_eq!(world.events(), ["probe:docs", "probe:notes"]);
        assert_eq!(world.marked(&notes()), Some(UnavailableCause::Vanished));
        assert!(docs_store.writes().is_empty());

        let world = World::new(&[docs()]);
        let unprobeable = Arc::new(
            world
                .store(docs(), FakeContentStore::new().with("a.md", page(PLAIN)))
                .probes(vec![Err(RootStoreError::Other(
                    "epoch revoke failed".into(),
                ))]),
        );
        match failure(world.pass(&[unprobeable]).run(Mode::Record, &mut no_intent)) {
            AdoptionPassError::Other(cause) => assert_eq!(cause.to_string(), "epoch revoke failed"),
            other => panic!("expected the probe's failure, got {other:?}"),
        }
        assert_eq!(world.events(), ["probe:docs"]);
        assert_eq!(world.marked(&docs()), None);
    }

    // Not in the Kotlin suite (AdoptionPassTest's refusal case runs over the demo-docs fixture tree). AdoptionPass.kt
    // :357-361: a refused bind aborts with the Kotlin `check` text, naming the holder as its data-class `toString` does,
    // before anything for that page is announced or written.
    #[test]
    fn a_refused_bind_aborts_with_the_check_text_before_the_page_is_written() {
        let held_by = rooted(RootName::require("other").unwrap(), "held.md");
        let world = World::with(&[docs()], |id_map| IdMap {
            refuse: Some((rooted(docs(), "plain.md"), held_by)),
            ..id_map
        });
        let store = Arc::new(world.store(
            docs(),
            FakeContentStore::new().with("plain.md", page(PLAIN)),
        ));

        let refusal = failure(
            world
                .pass(std::slice::from_ref(&store))
                .run(Mode::Materialize, &mut logging(&world.log)),
        );

        assert!(matches!(refusal, AdoptionPassError::BindRefused(_)));
        assert_eq!(
            refusal.to_string(),
            format!(
                "adoption resolved {} for plain.md in 'docs', and the bind REFUSED it (RootedPath(root=other, \
                 path=held.md) still holds it). The resolver and the bind gate disagree about who owns that id; adopt \
                 aborts rather than improvise a supersession neither of them authorized.",
                minted(1).value()
            )
        );
        assert_eq!(world.events(), ["probe:docs"]);
        assert!(store.writes().is_empty());
    }

    // Not in the Kotlin suite (AdoptCommandTest's "a failed intent publication prevents the following page write"
    // drives the CLI). AdoptionPass.kt:362-366: the intent callback's failure ends the run after that page's bind and
    // before its write.
    #[test]
    fn a_failed_intent_ends_the_run_after_the_bind_and_before_the_write() {
        let world = World::new(&[docs()]);
        let store = Arc::new(world.store(
            docs(),
            FakeContentStore::new().with("plain.md", page(PLAIN)),
        ));

        let failed = failure(
            world
                .pass(std::slice::from_ref(&store))
                .run(Mode::Materialize, &mut |_, _| {
                    Err("journal unavailable".into())
                }),
        );

        match failed {
            AdoptionPassError::IntentFailed(cause) => {
                assert_eq!(cause.to_string(), "journal unavailable")
            }
            other => panic!("expected the intent's failure, got {other:?}"),
        }
        assert_eq!(world.events(), ["probe:docs", "bind:docs:plain.md:false"]);
        assert!(store.writes().is_empty());
    }

    // Not in the Kotlin suite. AdoptionPass.kt:393-398 and the two exception texts (:488-489, :502-505): every CAS arm
    // but `Written` aborts after the intent and the write attempt and before the mark.
    #[test]
    fn each_cas_arm_but_written_aborts_before_the_mark_with_the_kotlin_text() {
        let cases = [
            (
                CasResult::Deleted,
                "adoption plan is stale at docs:plain.md: the page was deleted after the plan read it",
            ),
            (
                CasResult::Mismatch {
                    current_bytes: None,
                    current_hash: None,
                },
                "adoption plan is stale at docs:plain.md: the page changed on disk after the plan read it",
            ),
            (
                CasResult::unreadable("EACCES"),
                "adoption write failed at docs:plain.md: EACCES",
            ),
            (
                CasResult::Unreadable {
                    cause: "mirror apply failed".to_owned(),
                    target_mutated: true,
                },
                "adoption write failed at docs:plain.md: mirror apply failed (the bytes may already be durable at \
                 the authority)",
            ),
        ];
        for (answer, text) in cases {
            let world = World::new(&[docs()]);
            let store = Arc::new(
                world
                    .store(
                        docs(),
                        FakeContentStore::new().with("plain.md", page(PLAIN)),
                    )
                    .cas(vec![Ok(answer.clone())]),
            );

            let failed = failure(
                world
                    .pass(&[store])
                    .run(Mode::Materialize, &mut logging(&world.log)),
            );

            assert_eq!(failed.to_string(), text);
            let target = rooted(docs(), "plain.md");
            match (&answer, &failed) {
                (
                    CasResult::Unreadable { target_mutated, .. },
                    AdoptionPassError::AdoptWriteFailed(write),
                ) => {
                    assert_eq!(write.page, target);
                    assert_eq!(write.target_mutated, *target_mutated);
                }
                (
                    CasResult::Deleted | CasResult::Mismatch { .. },
                    AdoptionPassError::PlanStale(stale),
                ) => assert_eq!(stale.page, target),
                other => panic!("unexpected routing {other:?}"),
            }
            assert_eq!(
                world.events(),
                [
                    "probe:docs",
                    "bind:docs:plain.md:false",
                    "intent:docs:plain.md",
                    "write:docs:plain.md"
                ]
            );
            assert!(!world.id_map.find(&target).unwrap().unwrap().materialized);
        }
    }

    // Not in the Kotlin suite (AdoptionPassTest's mid-batch abort runs over the demo-docs fixture tree).
    // AdoptionPass.kt:390-392 under RootLossClassifier.kt:65-73: an IO failure from the CAS is re-probed; a gone root
    // becomes RootUnavailable and is marked, a live one keeps the IO failure and stays unmarked.
    #[test]
    fn a_cas_io_failure_is_root_unavailable_only_when_the_reprobe_finds_the_root_gone() {
        for live in [false, true] {
            let world = World::new(&[docs()]);
            let store = Arc::new(
                world
                    .store(
                        docs(),
                        FakeContentStore::new().with("plain.md", page(PLAIN)),
                    )
                    .probes(vec![Ok(true), Ok(live)])
                    .cas(vec![Err(io("EIO"))]),
            );

            let failed = failure(world.pass(&[store]).run(Mode::Materialize, &mut no_intent));

            if live {
                assert!(
                    matches!(&failed, AdoptionPassError::Io(cause) if cause.to_string() == "EIO"),
                    "{failed:?}"
                );
                assert_eq!(world.marked(&docs()), None);
            } else {
                assert!(
                    matches!(&failed, AdoptionPassError::RootUnavailable(down) if down.reason == UnavailableCause::Vanished),
                    "{failed:?}"
                );
                assert_eq!(world.marked(&docs()), Some(UnavailableCause::Vanished));
            }
            assert_eq!(
                world.events(),
                [
                    "probe:docs",
                    "bind:docs:plain.md:false",
                    "write:docs:plain.md",
                    "probe:docs"
                ]
            );
        }
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:63-64: a CAS failure the store already classified, and any other
    // non-IO store failure, pass through the boundary without a re-probe.
    #[test]
    fn a_classified_or_other_cas_failure_passes_through_without_a_reprobe() {
        let answers = [
            RootStoreError::Unavailable(RootUnavailable {
                root: docs(),
                reason: UnavailableCause::WatcherFailed,
            }),
            RootStoreError::Other("rename refused".into()),
        ];
        for answer in answers {
            let world = World::new(&[docs()]);
            let store = Arc::new(
                world
                    .store(
                        docs(),
                        FakeContentStore::new().with("plain.md", page(PLAIN)),
                    )
                    .cas(vec![Err(answer)]),
            );
            let failed = failure(world.pass(&[store]).run(Mode::Materialize, &mut no_intent));
            assert!(
                matches!(&failed, AdoptionPassError::RootUnavailable(down) if down.reason == UnavailableCause::WatcherFailed)
                    || matches!(&failed, AdoptionPassError::Other(cause) if cause.to_string() == "rename refused"),
                "{failed:?}"
            );
            assert_eq!(
                world.events(),
                [
                    "probe:docs",
                    "bind:docs:plain.md:false",
                    "write:docs:plain.md"
                ]
            );
            assert_eq!(world.marked(&docs()), None);
        }
    }

    // Not in the Kotlin suite. AdoptionPass.kt:297, :304, :316, :356, :366 and :368: each id map call's failure ends the
    // pass as `Store`, at the first call that makes it.
    #[test]
    fn each_id_map_failure_ends_the_pass_as_the_stores_failure() {
        let cases: [(&'static str, &[&str]); 6] = [
            ("find", &[]),
            ("binding_in_root", &[]),
            ("retired_at", &[]),
            ("bind", &["probe:docs"]),
            (
                "mark_materialized",
                &[
                    "probe:docs",
                    "bind:docs:carried.md:true",
                    "bind:docs:plain.md:false",
                    "write:docs:plain.md",
                ],
            ),
            (
                "record",
                &[
                    "probe:docs",
                    "bind:docs:carried.md:true",
                    "bind:docs:plain.md:false",
                    "write:docs:plain.md",
                    "mark:docs:plain.md",
                    "bind:docs:refused.md:false",
                ],
            ),
        ];
        for (operation, events) in cases {
            let world = World::with(&[docs()], |id_map| IdMap {
                fail: Some(operation),
                ..id_map
            });
            let store = Arc::new(
                world.store(
                    docs(),
                    FakeContentStore::new()
                        .with("refused.md", page(REFUSED))
                        .with("plain.md", page(PLAIN))
                        .with("carried.md", page(&carried(X))),
                ),
            );
            match failure(world.pass(&[store]).run(Mode::Materialize, &mut no_intent)) {
                AdoptionPassError::Store(cause) => {
                    assert_eq!(cause.to_string(), format!("{operation} failed"))
                }
                other => panic!("{operation}: expected the store's failure, got {other:?}"),
            }
            assert_eq!(world.events(), events, "{operation}");
        }
    }

    // ---- Rust-only: the failure enum ----

    // Not in the Kotlin suite. D3 rule 4: each `From` lifts its condition into that condition's own variant.
    #[test]
    fn each_from_lifts_its_condition_into_its_own_variant() {
        let watcher = RootUnavailable {
            root: notes(),
            reason: UnavailableCause::WatcherFailed,
        };
        assert!(matches!(
            AdoptionPassError::from(RootStoreError::Unavailable(watcher.clone())),
            AdoptionPassError::RootUnavailable(down) if down.reason == UnavailableCause::WatcherFailed
        ));
        assert!(matches!(
            AdoptionPassError::from(io("EIO")),
            AdoptionPassError::Io(cause) if cause.to_string() == "EIO"
        ));
        assert!(matches!(
            AdoptionPassError::from(RootStoreError::Other("parser bug".into())),
            AdoptionPassError::Other(cause) if cause.to_string() == "parser bug"
        ));
        assert!(matches!(
            AdoptionPassError::from(watcher),
            AdoptionPassError::RootUnavailable(down) if down.root == notes()
        ));
        assert!(matches!(
            AdoptionPassError::from(StoreError::new("database is locked")),
            AdoptionPassError::Store(cause) if cause.to_string() == "database is locked"
        ));
        let duplicate = require_distinct_ids(&IndexMap::from([
            (rooted(docs(), "a.md"), pid(X)),
            (rooted(docs(), "b.md"), pid(X)),
        ]))
        .unwrap_err();
        assert!(matches!(
            AdoptionPassError::from(duplicate),
            AdoptionPassError::DuplicateIds(_)
        ));
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:65: only an IO failure is re-probed.
    #[test]
    fn only_an_io_failure_is_a_root_loss_candidate() {
        let target = rooted(docs(), "a.md");
        let failures = [
            AdoptionPassError::RootUnavailable(RootUnavailable {
                root: docs(),
                reason: UnavailableCause::Vanished,
            }),
            AdoptionPassError::AbsenceUnverified(AbsenceUnverified::at(&target)),
            AdoptionPassError::Other("x".into()),
            AdoptionPassError::Store(StoreError::new("x")),
            AdoptionPassError::BindRefused("x".to_owned()),
            AdoptionPassError::PlanStale(PlanStale {
                page: target.clone(),
                reason: "x".to_owned(),
            }),
            AdoptionPassError::AdoptWriteFailed(AdoptWriteFailed {
                page: target,
                reason: "x".to_owned(),
                target_mutated: false,
            }),
            AdoptionPassError::IntentFailed("x".into()),
            AdoptionPassError::DuplicateIds(
                require_distinct_ids(&IndexMap::from([
                    (rooted(docs(), "a.md"), pid(X)),
                    (rooted(docs(), "b.md"), pid(X)),
                ]))
                .unwrap_err(),
            ),
        ];
        for failure in &failures {
            assert!(!failure.is_root_loss_candidate(), "{failure:?}");
        }
        assert!(AdoptionPassError::Io(std::io::Error::other("EIO")).is_root_loss_candidate());
    }
}
