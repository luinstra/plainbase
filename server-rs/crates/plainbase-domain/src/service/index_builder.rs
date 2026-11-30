//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IndexBuilder.kt`.
//!
//! The absence pass (Kotlin's nested `AbsencePass`) lives in the child module `absence_pass`, so its capability type
//! can keep a constructor no other module reaches.

use std::collections::HashSet;
use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard};

use arc_swap::ArcSwap;
use indexmap::{IndexMap, IndexSet};

use super::rebuild_scheduler::panic_message;
use crate::content::{ContentPathPolicy, ContentRead, ContentStore, TreePath, allows_rooted_file};
use crate::history::{HistoryError, HistoryProvider};
use crate::kt::{self, error_chain};
use crate::model::{IdentityIssue, RedirectConflict};
use crate::page::{FrontmatterParser, IndexedPage, IndexedRender, PageIndex, RootSection};
use crate::principal::ManageGrant;
use crate::render::RenderedPage;
use crate::repository::{IdMapRepository, PageCheckpointRepository, RetirementRepository};
use crate::root::{
    BindingLatch, BindingRef, ObjectManifestProvider, ObservationEpoch, Root, RootAvailability,
    RootBackend, RootLimbo, RootName, RootedPageId, RootedPath, UnavailableCause,
};
use crate::service::{
    AbsenceClassifier, CanonicalUrlBuilder, CitationFactory, FrontmatterPatcher,
    IndexIdentityAssignments, IndexSnapshotAssembler, IndexSourceReader, PageIdentityService,
    PageReindexListener, RendererFactory, RootLossClassifier, RootUnavailable, SearchIndexer,
    ServiceError, SourceScan, UrlAliasRegistry,
};

mod absence_pass;

pub use absence_pass::{BindingWitness, PassStamps};
use absence_pass::{Captured, ForBinding};

/// Bound warning detail while retaining the exact total count.
const MAX_LOGGED_ISSUES: usize = 5;

/// One root's topology entry, content store, history, and optional object manifest source.
// Kotlin's nested `IndexBuilder.Source`, renamed: `service::Source` is already the identity assignment's source.
// Kotlin's data class compares and prints its fields; trait objects allow neither, so only `Clone` is derived.
#[derive(Clone)]
pub struct IndexBuilderSource {
    pub root: Root,
    pub store: Arc<dyn ContentStore>,
    pub history: Arc<dyn HistoryProvider>,
    /// Latest complete bucket LIST source for an object root; `None` means no OBJECT_LIST proof source.
    pub manifests: Option<Arc<dyn ObjectManifestProvider>>,
}

impl std::fmt::Debug for IndexBuilderSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexBuilderSource")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl IndexBuilderSource {
    /// Kotlin's constructor with its default argument: no manifest source.
    pub fn new(
        root: Root,
        store: Arc<dyn ContentStore>,
        history: Arc<dyn HistoryProvider>,
    ) -> Self {
        IndexBuilderSource {
            root,
            store,
            history,
            manifests: None,
        }
    }
}

/// Called synchronously after publication with the pass-local bindings retired by proof application.
///
/// A listener runs inside the serialized rebuild with the builder's monitor held, so it must not call back into
/// [`IndexBuilder::rebuild`], [`IndexBuilder::rebuild_after_create`], [`IndexBuilder::rebuild_search_index`] or
/// [`IndexBuilder::reindex`]: Kotlin's monitor is reentrant and this one is not. Reading [`IndexBuilder::current`] is
/// fine, and sees the snapshot it was handed.
pub trait PublicationListener: Send + Sync {
    // The listener returns its failure so the builder can log the source chain.
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
}

/// Why [`IndexBuilder::new`] refused its sources. The messages are the Kotlin `require` messages.
// Invalid sources fail during server construction and prevent startup.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IndexBuilderError {
    /// The duplicated names, in first-occurrence order, joined by ", ".
    #[error("duplicate source root(s): {0}")]
    DuplicateRoots(String),
    #[error("source root '{0}' is unknown to the registry rank")]
    UnknownRoot(RootName),
}

/// What [`IndexBuilder::new`] wires together besides its sources and rank. Kotlin's constructor parameters become
/// fields, because that many positional parameters fail the `too_many_arguments` lint. Kotlin's defaults, for the
/// fields that have one: no listeners, no page listeners, no search indexer, a `RootAvailability` on the system clock,
/// `NoRetirements`, an empty `RootLimbo`, an `ObservationEpoch` over `NoRetirements` (which cannot mint an honored
/// token), and a `BindingLatch` over `NoTopology`.
pub struct IndexBuilderPorts {
    pub frontmatter_parser: Arc<dyn FrontmatterParser>,
    /// Builds the renderer for one root's view. The renderer may borrow the view, so a closure needs a pinned
    /// higher-ranked signature (a named fn or a helper) to become one.
    pub renderer_factory: RendererFactory,
    pub identity: Arc<PageIdentityService>,
    pub patcher: Arc<FrontmatterPatcher>,
    pub id_map: Arc<dyn IdMapRepository>,
    pub alias_registry: Arc<UrlAliasRegistry>,
    pub checkpoint: Arc<dyn PageCheckpointRepository>,
    pub citations: CitationFactory,
    pub registered_roots: HashSet<RootName>,
    pub listeners: Vec<Arc<dyn PublicationListener>>,
    pub page_listeners: Vec<Arc<dyn PageReindexListener>>,
    pub search_indexer: Option<Arc<SearchIndexer>>,
    /// Shared availability state used for both skip checks and root-loss marking.
    pub availability: Arc<RootAvailability>,
    /// Proof-apply transaction and durable freshness checks; the runtime supplies the real repository.
    pub retirements: Arc<dyn RetirementRepository>,
    /// Derived limbo state, republished each pass rather than stored as snapshot data.
    pub limbo: Arc<RootLimbo>,
    /// Observation-epoch proof source; the default cannot mint an honored token.
    pub epochs: Arc<ObservationEpoch>,
    /// Binding-latch proof source for deciding whether an object LIST describes this corpus.
    pub bindings: Arc<BindingLatch>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl std::fmt::Debug for IndexBuilderPorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexBuilderPorts").finish_non_exhaustive()
    }
}

/// Coordinates source materialization, absence proofs, identity assignment, and snapshot assembly across registered
/// roots (ADR-0011), then atomically publishes one immutable [`PageIndex`].
///
/// [`IndexSourceReader`] probes for root loss. An unavailable or failed root is skipped and its last-good section
/// carried; an incomplete scan still participates, while a never-scanned root contributes no section. Missing pages
/// grant no deletion authority: only an `AbsenceProof` (EPOCH, OBJECT_LIST, or GIT) and accepted OPERATOR decisions can
/// retire a binding. Other absences remain in [`RootLimbo`], and search reads current durable retired-unbound
/// authority itself.
///
/// Witnesses are pass-local rooted read evidence. All sources resolve before binding, with roots ordered by rank and
/// duplicates resolved within a root by frontmatter and path order. Identity is root-scoped (ADR-0012), and
/// `Supersession` prevents changes under roots this pass did not scan.
///
/// Assembly reads bytes and frontmatter once and renders metadata against a URL-complete skeleton. The published
/// snapshot supplies the source and root view for later HTML rendering. Search section extraction
/// reads snapshot bytes without producing HTML or resolving links.
/// [`current`](Self::current) is published atomically; serialized rebuilds prevent stale publication. The persisted
/// checkpoint seeds the first rebuild for aliases after downtime. Listeners run after publication: a failure or a panic
/// is contained and logged, and no rollback is promised for earlier durable effects.
///
/// The monitor serializes the full pass, the search generation swap and the targeted reindex, as Kotlin's
/// `@Synchronized` does, and guards the pass's own mutable sets. The `ArcSwap` holder lets a listener or any other
/// reader read [`current`](Self::current) without the monitor while a pass holds it. Nothing that runs under the
/// monitor takes it again.
pub struct IndexBuilder {
    // Enforce one deterministic source and section order. Rank does not choose an id across roots (ADR-0012).
    sources: Vec<IndexBuilderSource>,
    frontmatter_parser: Arc<dyn FrontmatterParser>,
    renderer_factory: RendererFactory,
    patcher: Arc<FrontmatterPatcher>,
    id_map: Arc<dyn IdMapRepository>,
    alias_registry: Arc<UrlAliasRegistry>,
    checkpoint: Arc<dyn PageCheckpointRepository>,
    citations: CitationFactory,
    registered_roots: HashSet<RootName>,
    listeners: Vec<Arc<dyn PublicationListener>>,
    page_listeners: Vec<Arc<dyn PageReindexListener>>,
    search_indexer: Option<Arc<SearchIndexer>>,
    availability: Arc<RootAvailability>,
    retirements: Arc<dyn RetirementRepository>,
    limbo: Arc<RootLimbo>,
    epochs: Arc<ObservationEpoch>,
    bindings: Arc<BindingLatch>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    /// Shared root-loss rule over the availability holder.
    root_loss: Arc<RootLossClassifier>,
    /// Shared 404-vs-503 rule over the durable index.
    absence: Arc<AbsenceClassifier>,
    /// Eager source materializer using the shared classifiers.
    source_reader: IndexSourceReader,
    /// Identity resolver and binder using the builder's repositories and patcher.
    identity_assignments: IndexIdentityAssignments,
    /// Snapshot assembly; source reads, authority, and publication remain in this coordinator.
    snapshot_assembler: IndexSnapshotAssembler,
    // This mutex is not reentrant. It serializes the full pass (including listeners), the search generation swap,
    // and targeted reindexing. None calls another while holding it. Production discussion listeners only schedule
    // work; search sync and checkpoint replacement write their own stores, so no listener takes the lock twice.
    // After a panic, `into_inner` recovers the poisoned lock; the guarded sets retain the state the pass left,
    // as they do after an exception in the JVM server.
    monitor: Mutex<PassState>,
    /// The atomically published snapshot; authority evidence remains pass-local.
    // `ArcSwap` keeps reads independent of the pass monitor; publication completes before listeners run.
    holder: ArcSwap<PageIndex>,
}

impl std::fmt::Debug for IndexBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexBuilder").finish_non_exhaustive()
    }
}

/// The mutable sets Kotlin keeps as fields and touches only inside its `@Synchronized` methods.
struct PassState {
    /// Serving-only hint: a previously seen corpus may treat an empty scan as 404, never as delete authority.
    corpus_seen: HashSet<RootName>,
    hidden_git_warnings: HashSet<RootName>,
}

/// Local roots: eligible for epoch and binding stamps.
fn is_local(source: &IndexBuilderSource) -> bool {
    matches!(source.root.backend, RootBackend::Local { .. })
}

/// Any other failure as `ServiceError::Internal`, kept whole so its text and source chain reach the caller unchanged.
fn internal(failure: impl Error + Send + Sync + 'static) -> ServiceError {
    ServiceError::Internal(Box::new(failure))
}

impl IndexBuilder {
    #[doc(hidden)]
    pub fn publication_listener_count_for_tests(&self) -> usize {
        self.listeners.len()
    }

    /// Validates and orders `sources` by `root_rank`, then wires the collaborators.
    pub fn new(
        sources: Vec<IndexBuilderSource>,
        root_rank: &dyn Fn(&RootName) -> i32,
        ports: IndexBuilderPorts,
    ) -> Result<IndexBuilder, IndexBuilderError> {
        // Report duplicate names in first-occurrence order, matching the JVM server's construction error.
        let mut counts: IndexMap<&RootName, usize> = IndexMap::new();
        for source in &sources {
            *counts.entry(&source.root.name).or_default() += 1;
        }
        if counts.len() != sources.len() {
            let duplicated: Vec<String> = counts
                .iter()
                .filter(|(_, count)| **count > 1)
                .map(|(name, _)| name.to_string())
                .collect();
            return Err(IndexBuilderError::DuplicateRoots(duplicated.join(", ")));
        }
        // Unknown roots would sort before ranked roots when the rank function returns -1.
        if let Some(unknown) = sources
            .iter()
            .find(|source| root_rank(&source.root.name) < 0)
        {
            return Err(IndexBuilderError::UnknownRoot(unknown.root.name.clone()));
        }
        let mut sources = sources;
        // Keep equal-ranked sources in their original order, as the JVM server does.
        sources.sort_by_key(|source| root_rank(&source.root.name));

        let IndexBuilderPorts {
            frontmatter_parser,
            renderer_factory,
            identity,
            patcher,
            id_map,
            alias_registry,
            checkpoint,
            citations,
            registered_roots,
            listeners,
            page_listeners,
            search_indexer,
            availability,
            retirements,
            limbo,
            epochs,
            bindings,
            policies,
        } = ports;
        let root_loss = Arc::new(RootLossClassifier::new(Arc::clone(&availability)));
        let absence = Arc::new(AbsenceClassifier::new(
            Arc::clone(&id_map),
            policies.clone(),
        ));
        let source_reader = IndexSourceReader::new(
            Arc::clone(&frontmatter_parser),
            Arc::clone(&absence),
            Arc::clone(&availability),
            Arc::clone(&root_loss),
        );
        let eligible_policies = policies.clone();
        let identity_assignments = IndexIdentityAssignments::new(
            Arc::clone(&id_map),
            identity,
            Arc::clone(&patcher),
            Arc::new(move |path: &RootedPath| allows_rooted_file(&eligible_policies, path)),
        );
        let snapshot_assembler =
            IndexSnapshotAssembler::new(Arc::clone(&renderer_factory), citations);
        Ok(IndexBuilder {
            sources,
            frontmatter_parser,
            renderer_factory,
            patcher,
            id_map,
            alias_registry,
            checkpoint,
            citations,
            registered_roots,
            listeners,
            page_listeners,
            search_indexer,
            availability,
            retirements,
            limbo,
            epochs,
            bindings,
            policies,
            root_loss,
            absence,
            source_reader,
            identity_assignments,
            snapshot_assembler,
            monitor: Mutex::new(PassState {
                corpus_seen: HashSet::new(),
                hidden_git_warnings: HashSet::new(),
            }),
            holder: ArcSwap::from(PageIndex::empty()),
        })
    }

    /// The published snapshot, initially `PageIndex::empty()`. Never waits on a pass.
    pub fn current(&self) -> Arc<PageIndex> {
        self.holder.load_full()
    }

    /// Runs the serialized full pass and atomically publishes the new snapshot.
    // Pass failures propagate to the caller. The watcher scheduler logs them and keeps serving, containing panics
    // with `catch_unwind`. Asset writes report WrittenButUnindexed; asset delete and move callers discard the
    // failure. The reindex command logs it and exits 1. Startup also invokes this pass.
    pub fn rebuild(&self) -> Result<Arc<PageIndex>, ServiceError> {
        let mut state = self.monitor();
        self.rebuild_internal(&mut state, None)
    }

    /// Runs the same serialized full pass, allowing confirmation only for this eligible CREATE target.
    // The write pipeline reports a failed rebuild as a create that was written but remains unindexed.
    pub fn rebuild_after_create(
        &self,
        target: &RootedPath,
    ) -> Result<Arc<PageIndex>, ServiceError> {
        let mut state = self.monitor();
        self.rebuild_internal(&mut state, Some(target))
    }

    /// Manage-gated rescan entry; internal callers use the no-arg [`rebuild`](Self::rebuild).
    // Kotlin's `rebuild(grant)` overload, renamed: Rust has no overloading.
    pub fn rebuild_managed(&self, _grant: &ManageGrant) -> Result<Arc<PageIndex>, ServiceError> {
        self.rebuild()
    }

    /// Rebuilds search from the current published snapshot under the rebuild monitor. This is a generation swap, not a
    /// page rescan or publication-listener replay. Durable retirement authority is read during the operation so stale
    /// snapshot pages are filtered; missing authority is a read failure, not mass-deletion permission.
    // A missing indexer and an indexer failure both propagate after the facade releases its reindex flag.
    // The HTTP layer answers 500; the reindex command logs the failure and exits 1. A missing indexer returns
    // an `Err` with the JVM server's message so both callers can handle it.
    pub fn rebuild_search_index(&self) -> Result<usize, ServiceError> {
        let _monitor = self.monitor();
        let Some(indexer) = &self.search_indexer else {
            return Err(ServiceError::Internal(
                "rebuildSearchIndex() needs a SearchIndexer; none was wired into this IndexBuilder"
                    .into(),
            ));
        };
        indexer.rebuild(&self.current()).map_err(internal)
    }

    /// Manage-gated entry for the search generation swap.
    // Kotlin's `rebuildSearchIndex(grant)` overload, renamed.
    pub fn rebuild_search_index_managed(
        &self,
        _grant: &ManageGrant,
    ) -> Result<usize, ServiceError> {
        self.rebuild_search_index()
    }

    /// Re-reads and re-renders only `target`, a fixed [`RootedPath`] chosen by the write (ADR-0012), then stores the
    /// updated snapshot and calls [`SearchIndexer::sync_page`]. It does not run a whole-listener/search diff, replace
    /// checkpoints, or update aliases; renames use [`rebuild`](Self::rebuild). The current root view supplies complete
    /// URLs.
    ///
    /// Rendering must depend only on the page's own content and that URL view; folder landing pages remain
    /// client-rendered (ADR-0003). The bounded history lookup preserves the save path's cost; the page is stored before
    /// targeted search, whose failure is recovered as dirty state.
    // Return every failure, including missing targets and unavailable roots, as an `Err`: create and save
    // report WrittenButUnindexed with the message, and boot reconciliation contains failures per page.
    // A panic would bypass that recovery.
    pub fn reindex(&self, target: &RootedPath) -> Result<Arc<PageIndex>, ServiceError> {
        let _monitor = self.monitor();
        let previous = self.current();
        let Some(page) = previous.by_path().get(target) else {
            // Keep the JVM server's RootedPath diagnostic format.
            return Err(ServiceError::Internal(
                format!(
                    "reindex(RootedPath(root={}, path={})): page not in the published snapshot \u{2014} a save-path \
                     invariant violation",
                    target.root, target.path
                )
                .into(),
            ));
        };
        let Some(source) = self.source(&target.root) else {
            return Err(ServiceError::Internal(
                format!(
                    "reindex(RootedPath(root={}, path={})): no source for root '{}' - the snapshot outran this \
                     builder's wiring",
                    target.root, target.path, target.root
                )
                .into(),
            ));
        };
        // Check the live mark before reading; the classified read handles an unmarked root that vanishes mid-save.
        if !self.availability.current().is_available(&target.root) {
            return Err(vanished(&target.root));
        }
        let bytes = match self.absence.read(&*source.store, target)? {
            ContentRead::Bytes(bytes) => bytes,
            // Carry the store's root-loss mark through the write pipeline.
            ContentRead::RootDown => return Err(vanished(&target.root)),
            // A CAS just wrote this path, so either absence is a save-path invariant failure, not a normal read result.
            ContentRead::ConfirmedAbsent | ContentRead::AbsenceUnknown => {
                return Err(ServiceError::Internal(
                    format!(
                        "reindex(RootedPath(root={}, path={})): {} unreadable just after a CAS write",
                        target.root, target.path, target.path
                    )
                    .into(),
                ));
            }
        };
        let parsed = self.frontmatter_parser.parse(&bytes);
        let view = previous.view(&target.root);
        let (supports_replay, rendered) = {
            let renderer = (self.renderer_factory)(&*view);
            (
                renderer.supports_replay(),
                renderer.render(&target.path, &bytes),
            )
        };
        // Use the bounded one-page history lookup and the same root-loss boundary as full rebuild.
        let commit: Option<String> = self.root_loss.guarding::<_, HistoryError, ServiceError>(
            &target.root,
            &*source.store,
            || {
                let log = source.history.log(&target.path, Some(1))?;
                Ok(log.into_iter().next().map(|commit| commit.sha))
            },
        )?;
        let title = parsed
            .scalar("title")
            .map(str::to_owned)
            .or_else(|| {
                rendered
                    .headings
                    .iter()
                    .find(|heading| heading.level == 1)
                    .map(|heading| heading.text.clone())
            })
            .unwrap_or_else(|| stem(&target.path).to_owned());
        let (render, search_sections) =
            IndexedRender::capture(supports_replay, &bytes, rendered.html, rendered.sections);
        let reindexed = Arc::new(IndexedPage {
            frontmatter: parsed,
            // Kotlin `String(bytes, Charsets.UTF_8)`: the JDK's replacing decoder, as `decodeToString`.
            markdown: kt::decode_to_string(&bytes),
            content_hash: self.citations.content_hash(&bytes),
            commit,
            title,
            headings: rendered.headings,
            links: rendered.links,
            render,
            id: page.id,
            root: page.root.clone(),
            path: page.path.clone(),
            slug: page.slug.clone(),
            url_path: page.url_path.clone(),
            materialized: page.materialized,
        });
        // Replace by path, preserving the write target's root and location.
        let sections = previous
            .sections()
            .iter()
            .map(|section| {
                if section.root != target.root {
                    return section.clone();
                }
                let pages = section
                    .pages
                    .iter()
                    .map(|page| {
                        if page.path == target.path {
                            Arc::clone(&reindexed)
                        } else {
                            Arc::clone(page)
                        }
                    })
                    .collect();
                RootSection {
                    pages,
                    ..section.clone()
                }
            })
            .collect();
        // A broken snapshot returns an `Err` so the write pipeline can recover it as WrittenButUnindexed.
        let snapshot = Arc::new(
            PageIndex::new_with_renderer(sections, Arc::clone(&self.renderer_factory))
                .map_err(internal)?,
        );
        // Store before targeted search; search checks current durable retirement authority independently.
        self.publish(Arc::clone(&snapshot));
        self.notify_reindexed(&target.root, &reindexed);
        tracing::info!(
            "reindexed page {} ({} in '{}'); {} page(s) published",
            reindexed.id.value(),
            target.path.value(),
            target.root,
            snapshot.pages().len()
        );
        // One-page upsert; no full search diff or publication listeners.
        if let Some(indexer) = &self.search_indexer {
            let sections = match &reindexed.render {
                IndexedRender::Prepared { sections, .. } => sections,
                IndexedRender::Deferred { .. } => &search_sections,
            };
            indexer.sync_page(&reindexed, sections).map_err(internal)?;
        }
        Ok(snapshot)
    }

    /// Renders a submitted Markdown buffer against the current root view without source I/O or publication.
    pub fn render_preview(
        &self,
        root: &RootName,
        source_path: &TreePath,
        bytes: &[u8],
    ) -> RenderedPage {
        let view = self.current().view(root);
        (self.renderer_factory)(&*view).render(source_path, bytes)
    }

    fn rebuild_internal(
        &self,
        state: &mut PassState,
        create_target: Option<&RootedPath>,
    ) -> Result<Arc<PageIndex>, ServiceError> {
        let previous = self.current();
        // The EMPTY holder is the startup sentinel: use the persisted checkpoint for the first alias comparison, then
        // use the previous published snapshot.
        // The holder starts on the shared `PageIndex::empty()` `Arc`, so identity distinguishes the startup
        // sentinel from a published snapshot that happens to be empty.
        let previous_url_paths: IndexMap<RootedPageId, Option<TreePath>> =
            if Arc::ptr_eq(&previous, &PageIndex::empty()) {
                self.checkpoint.load()
            } else {
                previous
                    .pages()
                    .iter()
                    .map(|page| (page.rooted(), page.url_path.clone()))
                    .collect()
            };

        // Capture freshness once, before scanning or other evidence reads.
        // A second capture could pair its stamps with the first pass's witness in resolve_identities.
        let eligible = |path: &RootedPath| self.allows_file(path);
        let pass = Captured::capture(
            &self.sources,
            &self.epochs,
            &*self.retirements,
            &*self.id_map,
            &self.bindings,
            &eligible,
        )?;
        let scanned = pass.scan(&self.source_reader, &self.patcher)?;
        let unavailable_now = || -> HashSet<RootName> {
            self.availability
                .current()
                .unavailable()
                .keys()
                .cloned()
                .collect()
        };
        let hidden_git_warnings = &mut state.hidden_git_warnings;
        let applied = scanned.mint_and_apply(&unavailable_now, &mut |root, paths| {
            warn_hidden_git_stall(hidden_git_warnings, root, paths)
        })?;
        let ForBinding {
            scans,
            witness,
            retired,
        } = applied.for_binding()?;

        let scanned_roots: HashSet<RootName> = scans
            .iter()
            .filter(|scan| scan.complete)
            .map(|scan| scan.root.clone())
            .collect();
        // A complete non-empty scan updates the serving-only 503-vs-404 hint; it grants no proof authority.
        for scan in scans
            .iter()
            .filter(|scan| scan.complete && !scan.drafts.is_empty())
        {
            state.corpus_seen.insert(scan.root.clone());
        }

        // Incomplete materialized scans participate. Record buffered issues only after every source returns.
        let mut raised = Vec::new();
        for scan in &scans {
            for issue in &scan.issues {
                self.record(&mut raised, issue.clone())?;
            }
        }

        let allow_unchanged_confirmation = create_target
            .is_some_and(|target| self.is_eligible_create_confirmation(target, &scans));
        let identities = self
            .identity_assignments
            .resolve_identities(
                &scans,
                &witness,
                &scanned_roots,
                &self.registered_roots,
                &mut raised,
                allow_unchanged_confirmation,
            )
            .map_err(internal)?;

        let roots: Vec<RootName> = self
            .sources
            .iter()
            .map(|source| source.root.name.clone())
            .collect();
        let snapshot = Arc::new(
            self.snapshot_assembler
                .assemble(&scans, &identities, &roots, &previous)
                .map_err(internal)?,
        );
        self.record_aliases(&previous_url_paths, &snapshot, &mut raised)?;
        self.publish(Arc::clone(&snapshot));
        self.finish_rebuild(
            state,
            &snapshot,
            &retired,
            &witness,
            &scanned_roots,
            &raised,
        )?;
        Ok(snapshot)
    }

    fn is_eligible_create_confirmation(&self, target: &RootedPath, scans: &[SourceScan]) -> bool {
        if self.sources.len() != 1
            || self.registered_roots.len() != 1
            || !self.registered_roots.contains(&target.root)
        {
            return false;
        }
        let source = &self.sources[0];
        if source.root.name != target.root || !is_local(source) {
            return false;
        }
        // Kotlin's `singleOrNull`: exactly one scan for the root, or none to judge.
        let mut matching = scans.iter().filter(|scan| scan.root == target.root);
        let (Some(scan), None) = (matching.next(), matching.next()) else {
            return false;
        };
        self.availability.current().is_available(&target.root)
            && scan.complete
            && scan.page_reads_complete
            && scan.issues.is_empty()
            && scan.urls.issues.is_empty()
            && scan
                .drafts
                .iter()
                .any(|draft| draft.file.path == target.path)
    }

    fn finish_rebuild(
        &self,
        state: &PassState,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
        witness: &BindingWitness<'_>,
        scanned_roots: &HashSet<RootName>,
        raised: &[IdentityIssue],
    ) -> Result<(), ServiceError> {
        self.publish_limbo(state, witness, scanned_roots)?;
        let breakdown = if snapshot.sections().len() > 1 {
            let per_root: Vec<String> = snapshot
                .sections()
                .iter()
                .map(|section| format!("{}: {} page(s)", section.root, section.pages.len()))
                .collect();
            format!(" [{}]", per_root.join(", "))
        } else {
            String::new()
        };
        tracing::info!(
            "indexed {} page(s), {} asset(s), {} folder(s); {} excluded from path space{breakdown}",
            snapshot.pages().len(),
            snapshot
                .sections()
                .iter()
                .map(|section| section.assets.len())
                .sum::<usize>(),
            snapshot
                .sections()
                .iter()
                .map(|section| section.folders.len())
                .sum::<usize>(),
            snapshot
                .pages()
                .iter()
                .filter(|page| page.url_path.is_none())
                .count()
        );
        // Surface this pass's issues once at WARN so operators can find the affected paths.
        if !raised.is_empty() {
            let shown: Vec<String> = raised.iter().take(MAX_LOGGED_ISSUES).map(summary).collect();
            let more = match raised.len().checked_sub(MAX_LOGGED_ISSUES) {
                Some(more) if more > 0 => format!(" (+{more} more)"),
                _ => String::new(),
            };
            tracing::warn!(
                "{} identity issue(s) this pass, unresolved until the tree changes: {}{more}",
                raised.len(),
                shown.join("; ")
            );
        }
        self.notify_published(snapshot, retired);
        Ok(())
    }

    /// Publishes `durableRows - witnessed - retired` as limbo and derives the root-level serving hint.
    // An id-map failure propagates from `rebuild` after snapshot publication but before listeners run;
    // the rebuild caller handles it.
    fn publish_limbo(
        &self,
        state: &PassState,
        witness: &BindingWitness<'_>,
        scanned_roots: &HashSet<RootName>,
    ) -> Result<(), ServiceError> {
        let witnessed = witness.witnessed();
        // Preserve first-seen root order and each root's row order: the map is published through `RootLimbo::current`
        // and iterated for log lines, so it uses an IndexMap of IndexSets.
        let mut stranded: IndexMap<RootName, IndexSet<BindingRef>> = IndexMap::new();
        for binding in self.id_map.bindings()? {
            if self.allows_file(&binding.path) && !witnessed.contains_key(&binding.path) {
                stranded
                    .entry(binding.path.root)
                    .or_default()
                    .insert(BindingRef {
                        path: binding.path.path,
                        id: binding.id,
                    });
            }
        }
        self.limbo.publish(&stranded);
        if stranded.is_empty() {
            return Ok(());
        }

        let rows: Vec<String> = stranded
            .iter()
            .map(|(root, refs)| format!("'{root}': {} row(s)", refs.len()))
            .collect();
        tracing::warn!(
            "LIMBO: {} - durable rows whose pages this pass did not witness and no proof covers. NOTHING is deleted \
             for them; they self-heal the moment the pages are read again.",
            rows.join(", ")
        );
        let witnessed_roots: HashSet<&RootName> = witnessed.keys().map(|path| &path.root).collect();
        for (root, refs) in &stranded {
            // A previously witnessed root may serve an empty scan as 404; this hint never authorizes deletion.
            if !scanned_roots.contains(root)
                || witnessed_roots.contains(root)
                || state.corpus_seen.contains(root)
            {
                continue;
            }
            self.availability
                .mark_unavailable(root, UnavailableCause::CorpusMissing);
            // Kotlin prints the `java.nio.file.Path`; `display` gives the same text for a UTF-8 path.
            let place = self
                .source(root)
                .and_then(|source| source.root.local_path())
                .map_or_else(
                    || "its backing store".to_owned(),
                    |path| path.display().to_string(),
                );
            tracing::error!(
                "root '{root}' scanned to ZERO pages while holding {} durable binding(s): treating it as a BROKEN VIEW, \
                 not deletion evidence: these live bindings are retained, while previously retired-unbound search rows \
                 may still be cleaned. Its last-good pages are carried forward, and it serves 503 rather than the 404 \
                 that would tell an agent its citations were never real. Check the mount at {place}.",
                refs.len()
            );
        }
        Ok(())
    }

    fn allows_file(&self, path: &RootedPath) -> bool {
        allows_rooted_file(&self.policies, path)
    }

    /// Kotlin's `sourcesByRoot[root]`.
    fn source(&self, root: &RootName) -> Option<&IndexBuilderSource> {
        self.sources.iter().find(|source| source.root.name == *root)
    }

    /// Listener exception policy: contain and log - the publish stands, the remaining listeners still run.
    fn notify_published(&self, snapshot: &Arc<PageIndex>, retired: &IndexSet<RootedPageId>) {
        for listener in &self.listeners {
            // Contain returned failures and panics, logging returned failures with their source chains, so the
            // published snapshot stands and later listeners run. Out-of-memory and stack-overflow failures abort
            // the process instead; the JVM server rethrows its corresponding fatal errors.
            match panic::catch_unwind(AssertUnwindSafe(|| listener.published(snapshot, retired))) {
                Ok(Ok(())) => {}
                Ok(Err(failure)) => tracing::error!(
                    error = %error_chain(&*failure),
                    "publication listener failed; the published snapshot stands"
                ),
                Err(payload) => tracing::error!(
                    error = %panic_message(payload),
                    "publication listener failed; the published snapshot stands"
                ),
            }
        }
    }

    /// Contains listener failures after the page snapshot has been published.
    fn notify_reindexed(&self, root: &RootName, page: &Arc<IndexedPage>) {
        for listener in &self.page_listeners {
            // A page listener returns nothing, so its only recoverable failure is a panic. Contain it so later
            // listeners run and the published page stands. Fatal allocation or stack failures abort the process.
            if let Err(payload) =
                panic::catch_unwind(AssertUnwindSafe(|| listener.reindexed(root, page)))
            {
                tracing::error!(
                    error = %panic_message(payload),
                    "page reindex listener failed; the published page stands"
                );
            }
        }
    }

    /// Records a scan or alias issue for durable storage and the rebuild warning.
    fn record(
        &self,
        into: &mut Vec<IdentityIssue>,
        issue: IdentityIssue,
    ) -> Result<(), ServiceError> {
        self.id_map.record(&issue)?;
        into.push(issue);
        Ok(())
    }

    /// Records move aliases, `redirect_from`, and shadow conflicts for one rebuild.
    // Alias-registry and id-map store failures propagate from `rebuild` before snapshot publication;
    // the rebuild caller handles them.
    fn record_aliases(
        &self,
        previous_url_paths: &IndexMap<RootedPageId, Option<TreePath>>,
        snapshot: &PageIndex,
        // Keep alias conflicts in the same raised-issue accumulator as other identity issues.
        raised: &mut Vec<IdentityIssue>,
    ) -> Result<(), ServiceError> {
        // Keep canonical paths in insertion order because shadow conflicts are recorded in that order.
        let live_canonicals = snapshot.by_url_path();

        // Register a changed rooted canonical path as an alias unless a live canonical shadows it. The first rebuild
        // uses the persisted checkpoint, so materialized moves during downtime are included.
        for page in snapshot.pages() {
            self.record_move_alias(page, previous_url_paths, live_canonicals, raised)?;
        }

        // Register redirect_from values in the declaring page's root namespace.
        for page in snapshot.pages() {
            for raw in page.frontmatter.strings("redirect_from") {
                let Some(target) = CanonicalUrlBuilder::redirect_url_path(raw) else {
                    tracing::warn!(
                        "ignoring unusable redirect_from '{raw}' on {}",
                        page.path.value()
                    );
                    continue;
                };
                let target = RootedPath {
                    root: page.root.clone(),
                    path: target,
                };
                self.register_redirect(&target, page, live_canonicals, raised)?;
            }
        }

        // Drop aliases shadowed by live canonical paths.
        for canonical in live_canonicals.keys() {
            if let Some(dropped) = self.alias_registry.drop_shadowed(canonical)? {
                let conflict = RedirectConflict {
                    root: canonical.root.clone(),
                    path: canonical.path.clone(),
                    message: format!(
                        "alias to page {} dropped: shadowed by a live canonical path",
                        dropped.target.id
                    ),
                };
                self.record(raised, IdentityIssue::RedirectConflict(conflict))?;
            }
        }
        Ok(())
    }

    fn record_move_alias(
        &self,
        page: &IndexedPage,
        previous_url_paths: &IndexMap<RootedPageId, Option<TreePath>>,
        live_canonicals: &IndexMap<RootedPath, Arc<IndexedPage>>,
        raised: &mut Vec<IdentityIssue>,
    ) -> Result<(), ServiceError> {
        // Match the exact rooted identity; cross-root movement is not inferred.
        let prior_key = page.rooted();
        let Some(Some(old_url_path)) = previous_url_paths.get(&prior_key) else {
            return Ok(());
        };
        let old = RootedPath {
            root: prior_key.root.clone(),
            path: old_url_path.clone(),
        };
        let current = page.url_path.as_ref().map(|url_path| RootedPath {
            root: page.root.clone(),
            path: url_path.clone(),
        });
        if current.as_ref() == Some(&old) {
            return Ok(());
        }
        if live_canonicals.contains_key(&old) {
            let conflict = RedirectConflict {
                root: old.root,
                path: old.path,
                message: format!(
                    "move alias for page {} dropped: shadowed by a live canonical path",
                    page.id
                ),
            };
            return self.record(raised, IdentityIssue::RedirectConflict(conflict));
        }
        self.alias_registry.register(&old, &prior_key)?;
        Ok(())
    }

    /// Registers one `redirect_from` alias unless a live canonical or another page's alias claims it.
    fn register_redirect(
        &self,
        target: &RootedPath,
        page: &IndexedPage,
        live_canonicals: &IndexMap<RootedPath, Arc<IndexedPage>>,
        raised: &mut Vec<IdentityIssue>,
    ) -> Result<(), ServiceError> {
        let existing = self.alias_registry.find(target);
        let rooted = page.rooted();
        if live_canonicals.contains_key(target) {
            let conflict = RedirectConflict {
                root: target.root.clone(),
                path: target.path.clone(),
                message: format!(
                    "redirect_from of {} ignored: a live canonical path claims it",
                    page.path.value()
                ),
            };
            return self.record(raised, IdentityIssue::RedirectConflict(conflict));
        }
        match existing {
            Some(existing) if existing != rooted => {
                let conflict = RedirectConflict {
                    root: target.root.clone(),
                    path: target.path.clone(),
                    message: format!(
                        "redirect_from of {} ignored: already an alias of page {}",
                        page.path.value(),
                        existing.id
                    ),
                };
                self.record(raised, IdentityIssue::RedirectConflict(conflict))
            }
            None => Ok(self.alias_registry.register(target, &rooted)?),
            // existing == page.rooted: already registered - nothing to do.
            Some(_) => Ok(()),
        }
    }

    /// Kotlin's `holder.store(snapshot)`: publication completes before the caller notifies a listener.
    fn publish(&self, snapshot: Arc<PageIndex>) {
        self.holder.store(snapshot);
    }

    fn monitor(&self) -> MutexGuard<'_, PassState> {
        super::support::lock_unpoisoned(&self.monitor)
    }
}

/// `root` marked gone mid-save: Kotlin's `RootUnavailable(root, UnavailableCause.VANISHED)`.
fn vanished(root: &RootName) -> ServiceError {
    ServiceError::RootUnavailable(RootUnavailable {
        root: root.clone(),
        reason: UnavailableCause::Vanished,
    })
}

fn warn_hidden_git_stall(
    hidden_git_warnings: &mut HashSet<RootName>,
    root: &RootName,
    paths: &IndexSet<RootedPath>,
) {
    let message = format!(
        "root '{root}' retained its git checkpoint because {} durable path(s) are hidden by root policy; restore or \
         reinclude those paths, or deliberately force-retire their ids; the deletedIn range will be reconsidered on the \
         next pass",
        paths.len()
    );
    if hidden_git_warnings.insert(root.clone()) {
        tracing::warn!("{message}");
    } else {
        tracing::debug!("{message}");
    }
}

/// Kotlin `name.removeSuffix(".md")`.
fn stem(path: &TreePath) -> &str {
    let name = path.name();
    name.strip_suffix(".md").unwrap_or(name)
}

/// Formats one issue for the rebuild warning without coupling it to CLI output.
fn summary(issue: &IdentityIssue) -> String {
    match issue {
        // Say "resolved first" because the winner may later re-identify and no longer hold the id.
        IdentityIssue::DuplicateId(issue) => format!(
            "duplicate_id {}: {}:{} resolved first, {} reassigned",
            issue.id,
            issue.root,
            issue.kept_path.value(),
            issue.reassigned_path.value()
        ),
        // The message contains the actionable reason.
        IdentityIssue::PatchRefused(issue) => format!(
            "patch_refused {}:{}: {}",
            issue.root,
            issue.path.value(),
            issue.message
        ),
        IdentityIssue::RedirectConflict(issue) => format!(
            "redirect_conflict {}:{}: {}",
            issue.root,
            issue.path.value(),
            issue.message
        ),
        IdentityIssue::PathCollision(issue) => format!(
            "path_collision {}:{} (excluded sibling '{}')",
            issue.root,
            issue.kept_path.value(),
            issue.loser_raw_name
        ),
        IdentityIssue::PathSlugCollision(issue) => format!(
            "path_slug_collision {}:{} owns the URL, {} is id-only",
            issue.root,
            issue.kept_path.value(),
            issue.loser_path.value()
        ),
    }
}

#[cfg(test)]
mod tests {
    //! The builder over in-crate fakes. Kotlin's builder tests run on IndexHarness or AbsenceWorld (the local content
    //! store, Flexmark and the SQLDelight repositories), which wait for the testkit; these tests drive the same code
    //! paths through fakes that record what the pass asked of them, in order.

    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{OnceLock, Weak};
    use std::time::Duration;

    use super::*;
    use crate::content::{
        CasResult, ContentEntry, ContentStat, CreateResult, ScanResult, StoreRead, WatchCallbacks,
        WatchHandle,
    };
    use crate::history::{Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange};
    use crate::page::{Frontmatter, Heading, PageId, PageIndexView};
    use crate::principal::EditGrant;
    use crate::render::MarkdownRenderer;
    use crate::repository::{
        BindOutcome, ClaimantState, IdBinding, RootTopologyRepository, StoreError, Supersession,
        UrlAlias, UrlAliasRepository,
    };
    use crate::root::{
        AbsenceProof, AtRisk, BindingEpoch, BindingStatus, GitCheckpointAdvance, HistoryMode,
        ObjectManifest, ObservationId, ProofSource, RetiredBinding, RootBinding, RootConvergence,
        RootTopology,
    };
    use crate::service::absence_classifier::tests::{FakeContentStore, FakeRead, MemIdMap};
    use crate::service::{RootStoreError, UuidV7IdProvider};

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197b555-1111-7222-8333-444455556666";
    const Z: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b";
    const G: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c";

    /// Everything the fakes were asked, in order, shared across them.
    type Events = Arc<Mutex<Vec<String>>>;

    fn log(events: &Events, event: String) {
        events.lock().unwrap().push(event);
    }

    fn docs() -> RootName {
        RootName::PRIMARY
    }

    fn obj() -> RootName {
        RootName::require("obj").unwrap()
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn pid(raw: &str) -> PageId {
        PageId::require(raw).unwrap()
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn rooted(root: RootName, raw: &str) -> RootedPath {
        RootedPath {
            root,
            path: path(raw),
        }
    }

    /// A page whose frontmatter carries `id`, with one H1.
    fn page(id: &str) -> FakeRead {
        FakeRead::Bytes(format!("---\nid: {id}\n---\n# Page {id}\n").into_bytes())
    }

    fn local(name: RootName) -> Root {
        let dir = PathBuf::from(format!("/roots/{name}"));
        Root::new(
            name,
            RootBackend::Local { path: dir },
            true,
            HistoryMode::Off,
        )
    }

    fn object(name: RootName) -> Root {
        let backend = RootBackend::Object {
            bucket: "bucket".to_owned(),
            prefix: String::new(),
        };
        Root::new(name, backend, true, HistoryMode::Off)
    }

    /// [`FakeContentStore`] that logs each scan and classified read, and can run a hook as its scan starts (an event
    /// landing mid-pass).
    struct LoggingStore {
        root: RootName,
        inner: Mutex<FakeContentStore>,
        events: Events,
        on_scan: Option<Box<dyn Fn() + Send + Sync>>,
    }

    impl LoggingStore {
        /// The tree changes between passes.
        fn replace(&self, inner: FakeContentStore) {
            *self.inner.lock().unwrap() = inner;
        }

        fn inner(&self) -> std::sync::MutexGuard<'_, FakeContentStore> {
            self.inner.lock().unwrap()
        }
    }

    impl ContentStore for LoggingStore {
        fn available(&self) -> Result<bool, RootStoreError> {
            self.inner().available()
        }
        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            log(&self.events, format!("scan {}", self.root));
            if let Some(hook) = &self.on_scan {
                hook();
            }
            self.inner().scan()
        }
        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            self.inner().read(path)
        }
        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            log(&self.events, format!("read {}:{path}", self.root));
            self.inner().read_classified(path)
        }
        fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
            self.inner().list(dir)
        }
        fn stat(&self, path: &TreePath) -> Option<ContentStat> {
            self.inner().stat(path)
        }
        fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
            self.inner().write(path, bytes)
        }
        fn compare_and_swap_write(
            &self,
            path: &TreePath,
            base_hash: &str,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            self.inner()
                .compare_and_swap_write(path, base_hash, bytes, hasher)
        }
        fn create_exclusive(
            &self,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.inner().create_exclusive(path, bytes, hasher)
        }
        fn write_asset_exclusive(
            &self,
            grant: &EditGrant,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.inner()
                .write_asset_exclusive(grant, path, bytes, hasher)
        }
        fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            self.inner().watch(callbacks)
        }
    }

    /// A history port with a settable HEAD, a scripted range, and counted `last_commits` and `log` calls (Kotlin's
    /// IndexBuilderHistoryBatchTest `CountingHistoryProvider`). It logs every HEAD read.
    struct FakeHistory {
        root: RootName,
        events: Events,
        enabled: bool,
        head: Mutex<Option<String>>,
        ancestor: bool,
        deleted: Option<IndexSet<TreePath>>,
        last_commits_calls: AtomicUsize,
        logs: Mutex<Vec<(TreePath, Option<i32>)>>,
    }

    impl FakeHistory {
        fn off(root: RootName, events: &Events) -> FakeHistory {
            FakeHistory {
                root,
                events: events.clone(),
                enabled: false,
                head: Mutex::new(None),
                ancestor: false,
                deleted: None,
                last_commits_calls: AtomicUsize::new(0),
                logs: Mutex::new(Vec::new()),
            }
        }

        fn at(root: RootName, events: &Events, head: &str) -> FakeHistory {
            FakeHistory {
                enabled: true,
                head: Mutex::new(Some(head.to_owned())),
                ..FakeHistory::off(root, events)
            }
        }

        fn move_head(&self, head: &str) {
            *self.head.lock().unwrap() = Some(head.to_owned());
        }
    }

    fn stub_commit() -> Commit {
        let who = CommitIdentity {
            name: "T".to_owned(),
            email: "t@localhost".to_owned(),
        };
        Commit {
            sha: "a".repeat(40),
            author: who.clone(),
            committer: who,
            author_time: time::OffsetDateTime::UNIX_EPOCH,
            committer_time: time::OffsetDateTime::UNIX_EPOCH,
            message: "stub".to_owned(),
        }
    }

    impl HistoryProvider for FakeHistory {
        fn enabled(&self) -> bool {
            self.enabled
        }
        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            unreachable!("rebuild/reindex must never commit")
        }
        fn commit_changes(
            &self,
            _: &[HistoryChange],
            _: &str,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            unreachable!("unused in these tests")
        }
        fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            self.last_commits_calls.fetch_add(1, Ordering::SeqCst);
            Ok(IndexMap::new())
        }
        fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            self.logs.lock().unwrap().push((path.clone(), limit));
            Ok(vec![stub_commit()])
        }
        fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
            unreachable!("unused in these tests")
        }
        fn prepare(&self) -> Result<(), HistoryError> {
            Ok(())
        }
        fn gate_check(&self) -> Result<(), HistoryError> {
            Ok(())
        }
        fn current_head(&self) -> Option<String> {
            log(&self.events, format!("head {}", self.root));
            self.head.lock().unwrap().clone()
        }
        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            self.ancestor
        }
        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            self.deleted.clone()
        }
    }

    /// One `apply_proofs` call, as the transaction saw it.
    struct ApplyCall {
        proofs: Vec<AbsenceProof>,
        witnessed: HashSet<RootedPageId>,
        unavailable: HashSet<RootName>,
        advances: Vec<GitCheckpointAdvance>,
    }

    /// The retirement repository in memory: tokens that `revoke` moves, scripted binding epochs and checkpoint heads,
    /// and every apply recorded. It retires what survives the witness, as the store's transaction does.
    struct Retirements {
        events: Events,
        tokens: Mutex<HashMap<RootName, ObservationId>>,
        epochs: Mutex<HashMap<RootName, BindingEpoch>>,
        heads: Mutex<HashMap<RootName, String>>,
        applied: Mutex<Vec<ApplyCall>>,
        /// A root to mark unavailable as the transaction opens, before it reads availability: a mark landing between
        /// the pass's evidence and its apply.
        mark_in_apply: Mutex<Option<(Arc<RootAvailability>, RootName)>>,
    }

    impl Retirements {
        fn new(events: &Events) -> Retirements {
            Retirements {
                events: events.clone(),
                tokens: Mutex::default(),
                epochs: Mutex::default(),
                heads: Mutex::default(),
                applied: Mutex::default(),
                mark_in_apply: Mutex::default(),
            }
        }

        fn set_epoch(&self, root: &RootName, epoch: i64) {
            self.epochs
                .lock()
                .unwrap()
                .insert(root.clone(), BindingEpoch::new(epoch));
        }
    }

    impl RetirementRepository for Retirements {
        fn apply_proofs(
            &self,
            proofs: &[AbsenceProof],
            witnessed: &HashSet<RootedPageId>,
            unavailable_now: &dyn Fn() -> HashSet<RootName>,
            advances: &[GitCheckpointAdvance],
        ) -> Result<IndexSet<RootedPageId>, StoreError> {
            log(&self.events, "apply".to_owned());
            if let Some((availability, root)) = self.mark_in_apply.lock().unwrap().as_ref() {
                availability.mark_unavailable(root, UnavailableCause::Vanished);
            }
            let retired = proofs
                .iter()
                .filter_map(|proof| proof.survives(witnessed))
                .flat_map(|proof| {
                    let root = proof.root().clone();
                    proof
                        .covers()
                        .iter()
                        .map(move |binding| RootedPageId {
                            root: root.clone(),
                            id: binding.id,
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            self.applied.lock().unwrap().push(ApplyCall {
                proofs: proofs.to_vec(),
                witnessed: witnessed.clone(),
                unavailable: unavailable_now(),
                advances: advances.to_vec(),
            });
            Ok(retired)
        }
        fn git_head(&self, root: &RootName) -> Result<Option<String>, StoreError> {
            Ok(self.heads.lock().unwrap().get(root).cloned())
        }
        fn observation(&self, root: &RootName) -> Result<ObservationId, StoreError> {
            log(&self.events, format!("observation {root}"));
            let mut tokens = self.tokens.lock().unwrap();
            Ok(*tokens.entry(root.clone()).or_insert(ObservationId::new(1)))
        }
        fn binding_epoch(&self, root: &RootName) -> Result<BindingEpoch, StoreError> {
            log(&self.events, format!("binding_epoch {root}"));
            Ok(self
                .epochs
                .lock()
                .unwrap()
                .get(root)
                .copied()
                .unwrap_or(BindingEpoch::new(0)))
        }
        fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError> {
            Ok(self
                .tokens
                .lock()
                .unwrap()
                .iter()
                .map(|(root, id)| (root.clone(), *id))
                .collect())
        }
        fn revoke(&self, root: &RootName) -> Result<ObservationId, StoreError> {
            log(&self.events, format!("revoke {root}"));
            let mut tokens = self.tokens.lock().unwrap();
            let next = tokens
                .get(root)
                .copied()
                .unwrap_or(ObservationId::new(1))
                .next();
            tokens.insert(root.clone(), next);
            Ok(next)
        }
    }

    /// [`MemIdMap`] plus what the builder needs of a real id map: every binding, the recorded issues, no tombstones, and
    /// the binds logged. Rows seeded with `seed` are the durable state before the pass.
    struct IdMap {
        inner: MemIdMap,
        rows: Mutex<Vec<IdBinding>>,
        issues: Mutex<Vec<IdentityIssue>>,
        confirmations: AtomicUsize,
        events: Events,
    }

    impl IdMap {
        fn new(events: &Events) -> IdMap {
            IdMap {
                inner: MemIdMap::default(),
                rows: Mutex::default(),
                issues: Mutex::default(),
                confirmations: AtomicUsize::new(0),
                events: events.clone(),
            }
        }

        fn seed(&self, path: RootedPath, id: &str) {
            self.inner
                .bind(&path, pid(id), true, &Supersession::none())
                .unwrap();
            self.rows.lock().unwrap().push(IdBinding {
                path,
                id: pid(id),
                materialized: true,
            });
        }
    }

    impl IdMapRepository for IdMap {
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
            _: &RootName,
            _: PageId,
        ) -> Result<Option<RetiredBinding>, StoreError> {
            Ok(None)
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
            let outcome = self.inner.bind(path, id, materialized, supersession)?;
            if outcome == BindOutcome::Bound {
                log(&self.events, format!("bind {}:{}", path.root, path.path));
                let mut rows = self.rows.lock().unwrap();
                rows.retain(|row| row.path != *path);
                rows.push(IdBinding {
                    path: path.clone(),
                    id,
                    materialized,
                });
            }
            Ok(outcome)
        }
        fn confirm_unchanged_bindings(&self, _: &[IdBinding]) -> Result<bool, StoreError> {
            self.confirmations.fetch_add(1, Ordering::SeqCst);
            Ok(false)
        }
        fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
            self.inner.mark_materialized(path)
        }
        fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
            Ok(self.rows.lock().unwrap().clone())
        }
        fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
            self.inner.roots()
        }
        fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
            self.issues.lock().unwrap().push(issue.clone());
            Ok(())
        }
        fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
            Ok(self.issues.lock().unwrap().clone())
        }
    }

    /// One root's durable latch row; `trust` promotes it. Both reads and the promotion are logged.
    struct Topology {
        events: Events,
        row: Mutex<Option<RootTopology>>,
    }

    impl RootTopologyRepository for Topology {
        fn topology(&self, root: &RootName) -> Result<Option<RootTopology>, StoreError> {
            log(&self.events, format!("topology {root}"));
            Ok(self
                .row
                .lock()
                .unwrap()
                .clone()
                .filter(|row| row.root == *root))
        }
        fn observe_binding(
            &self,
            _: &RootName,
            _: &RootBinding,
        ) -> Result<RootTopology, StoreError> {
            unreachable!("only the boot path observes a binding")
        }
        fn trust(&self, root: &RootName) -> Result<(), StoreError> {
            log(&self.events, format!("trust {root}"));
            if let Some(row) = self.row.lock().unwrap().as_mut() {
                row.status = BindingStatus::Trusted;
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Checkpoints {
        rows: Mutex<IndexMap<RootedPageId, Option<TreePath>>>,
        loads: AtomicUsize,
    }

    impl PageCheckpointRepository for Checkpoints {
        fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            self.rows.lock().unwrap().clone()
        }
        fn replace(
            &self,
            url_paths: &IndexMap<RootedPageId, Option<TreePath>>,
        ) -> Result<(), StoreError> {
            *self.rows.lock().unwrap() = url_paths.clone();
            Ok(())
        }
    }

    #[derive(Default)]
    struct Aliases(Mutex<Vec<UrlAlias>>);

    impl UrlAliasRepository for Aliases {
        fn register(&self, path: &RootedPath, target: &RootedPageId) -> Result<(), StoreError> {
            let mut aliases = self.0.lock().unwrap();
            aliases.retain(|alias| alias.path != *path);
            aliases.push(UrlAlias {
                path: path.clone(),
                target: target.clone(),
            });
            Ok(())
        }
        fn find(&self, path: &RootedPath) -> Result<Option<RootedPageId>, StoreError> {
            let aliases = self.0.lock().unwrap();
            Ok(aliases
                .iter()
                .find(|alias| alias.path == *path)
                .map(|alias| alias.target.clone()))
        }
        fn aliases(&self) -> Result<Vec<UrlAlias>, StoreError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn drop_shadowed(
            &self,
            canonical_path: &RootedPath,
        ) -> Result<Option<UrlAlias>, StoreError> {
            let mut aliases = self.0.lock().unwrap();
            let dropped = aliases
                .iter()
                .position(|alias| alias.path == *canonical_path);
            Ok(dropped.map(|at| aliases.remove(at)))
        }
    }

    struct Manifests(ObjectManifest);

    impl ObjectManifestProvider for Manifests {
        fn latest_manifest(&self) -> Option<ObjectManifest> {
            Some(self.0.clone())
        }
    }

    /// A renderer that turns each `# ` line into an H1 and resolves nothing.
    struct PlainRenderer;

    impl MarkdownRenderer for PlainRenderer {
        fn render(&self, source_path: &TreePath, source: &[u8]) -> RenderedPage {
            let text = kt::decode_to_string(source);
            let headings = kt::lines(&text)
                .filter_map(|line| line.strip_prefix("# "))
                .map(|heading| Heading {
                    id: heading.to_owned(),
                    level: 1,
                    text: heading.to_owned(),
                    byte_start: None,
                    byte_end: None,
                })
                .collect();
            RenderedPage {
                html: format!("<p>{}</p>", source_path.value()),
                headings,
                links: Vec::new(),
                sections: Vec::new(),
                blocks: Vec::new(),
            }
        }

        fn render_fragment(&self, _: &TreePath, markdown: &str) -> String {
            markdown.to_owned()
        }
    }

    /// The renderer factory, as a named fn: a closure does not infer the factory's higher-ranked signature.
    fn plain_renderer<'v>(_view: &'v dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'v> {
        Box::new(PlainRenderer)
    }

    struct EmptyFrontmatter;

    impl FrontmatterParser for EmptyFrontmatter {
        fn parse(&self, _: &[u8]) -> Frontmatter {
            Frontmatter::empty()
        }
    }

    /// The builder's collaborators, shared across the builders a test makes, as Kotlin's harness worlds are.
    struct World {
        events: Events,
        roots: Vec<RootName>,
        retirements: Arc<Retirements>,
        id_map: Arc<IdMap>,
        topology: Arc<Topology>,
        checkpoints: Arc<Checkpoints>,
        aliases: Arc<Aliases>,
        availability: Arc<RootAvailability>,
        limbo: Arc<RootLimbo>,
        epochs: Arc<ObservationEpoch>,
    }

    impl World {
        /// Collaborators for `roots`, in rank order.
        fn new(roots: &[RootName]) -> World {
            let events = Events::default();
            let retirements = Arc::new(Retirements::new(&events));
            let epochs = Arc::new(ObservationEpoch::new(
                retirements.clone(),
                Arc::new(RootConvergence::new()),
            ));
            World {
                roots: roots.to_vec(),
                retirements,
                id_map: Arc::new(IdMap::new(&events)),
                topology: Arc::new(Topology {
                    events: events.clone(),
                    row: Mutex::new(None),
                }),
                checkpoints: Arc::default(),
                aliases: Arc::default(),
                availability: Arc::new(RootAvailability::new(Arc::new(kt::SystemClock))),
                limbo: Arc::default(),
                epochs,
                events,
            }
        }

        fn ports(
            &self,
            listeners: Vec<Arc<dyn PublicationListener>>,
            page_listeners: Vec<Arc<dyn PageReindexListener>>,
        ) -> IndexBuilderPorts {
            let policies: IndexMap<RootName, Arc<ContentPathPolicy>> = self
                .roots
                .iter()
                .map(|root| (root.clone(), ContentPathPolicy::all()))
                .collect();
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(EmptyFrontmatter),
                renderer_factory: Arc::new(plain_renderer),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: self.id_map.clone(),
                alias_registry: Arc::new(UrlAliasRegistry::new(self.aliases.clone()).unwrap()),
                checkpoint: self.checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: self.roots.iter().cloned().collect(),
                listeners,
                page_listeners,
                search_indexer: None,
                availability: self.availability.clone(),
                retirements: self.retirements.clone(),
                limbo: self.limbo.clone(),
                epochs: self.epochs.clone(),
                bindings: Arc::new(BindingLatch::new(self.topology.clone())),
                policies,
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

        fn builder(&self, sources: Vec<IndexBuilderSource>) -> IndexBuilder {
            IndexBuilder::new(sources, &self.rank(), self.ports(Vec::new(), Vec::new())).unwrap()
        }

        fn store(&self, root: RootName, inner: FakeContentStore) -> LoggingStore {
            LoggingStore {
                root,
                inner: Mutex::new(inner),
                events: self.events.clone(),
                on_scan: None,
            }
        }

        /// A local root's source over `inner`, with history off.
        fn local(&self, root: RootName, inner: FakeContentStore) -> IndexBuilderSource {
            let history = FakeHistory::off(root.clone(), &self.events);
            IndexBuilderSource::new(
                local(root.clone()),
                Arc::new(self.store(root, inner)),
                Arc::new(history),
            )
        }

        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }

        fn clear(&self) {
            self.events.lock().unwrap().clear();
        }

        fn applied(&self) -> std::sync::MutexGuard<'_, Vec<ApplyCall>> {
            self.retirements.applied.lock().unwrap()
        }
    }

    fn position(events: &[String], event: &str) -> usize {
        events
            .iter()
            .position(|seen| seen == event)
            .unwrap_or_else(|| panic!("{event} never happened: {events:?}"))
    }

    // ---- ported: the constructor's two checks (IndexBuilderMultiRootTest) ----

    // Kotlin builds the source over a LocalContentStore it never reads; the assertion is on the constructor alone.
    #[test]
    fn duplicate_source_roots_are_rejected_before_scan_order_can_choose_an_accidental_winner() {
        let world = World::new(&[docs(), extra()]);
        let source = world.local(docs(), FakeContentStore::new());
        let failure = IndexBuilder::new(
            vec![source.clone(), source],
            &world.rank(),
            world.ports(Vec::new(), Vec::new()),
        )
        .expect_err("a duplicate source root is refused");
        assert!(failure.to_string().contains("duplicate source root"));
        assert_eq!(failure.to_string(), "duplicate source root(s): docs");
    }

    #[test]
    fn a_source_unknown_to_the_registry_rank_is_rejected_instead_of_silently_becoming_highest_priority()
     {
        let world = World::new(&[docs(), extra()]);
        let ghost = RootName::require("ghost").unwrap();
        let failure = IndexBuilder::new(
            vec![world.local(ghost, FakeContentStore::new())],
            &world.rank(),
            world.ports(Vec::new(), Vec::new()),
        )
        .expect_err("an unranked root is refused");
        assert!(failure.to_string().contains("unknown to the registry rank"));
        assert_eq!(
            failure.to_string(),
            "source root 'ghost' is unknown to the registry rank"
        );
    }

    // List each duplicate root name once, in first-occurrence order.
    #[test]
    fn the_duplicate_message_lists_each_duplicated_root_once_in_first_occurrence_order() {
        let world = World::new(&[docs(), extra(), obj()]);
        let failure = IndexBuilder::new(
            vec![
                world.local(extra(), FakeContentStore::new()),
                world.local(docs(), FakeContentStore::new()),
                world.local(obj(), FakeContentStore::new()),
                world.local(docs(), FakeContentStore::new()),
                world.local(extra(), FakeContentStore::new()),
                world.local(docs(), FakeContentStore::new()),
            ],
            &world.rank(),
            world.ports(Vec::new(), Vec::new()),
        )
        .err()
        .unwrap();
        assert_eq!(
            failure,
            IndexBuilderError::DuplicateRoots("extra, docs".to_owned())
        );
    }

    // Scan sources and publish sections in registry rank order regardless of wiring order.
    #[test]
    fn sources_scan_and_publish_in_registry_rank_order() {
        let world = World::new(&[docs(), extra()]);
        let builder = world.builder(vec![
            world.local(extra(), FakeContentStore::new().with("e.md", page(Y))),
            world.local(docs(), FakeContentStore::new().with("d.md", page(X))),
        ]);
        let snapshot = builder.rebuild().unwrap();
        let roots: Vec<RootName> = snapshot.sections().iter().map(|s| s.root.clone()).collect();
        assert_eq!(roots, [docs(), extra()]);
        let events = world.events();
        assert!(position(&events, "scan docs") < position(&events, "scan extra"));
    }

    // ---- the absence pass's order, over fakes ----

    // Read every freshness stamp before any evidence, in capture order: the epoch's opening revoke,
    // other sources' tokens, local binding epochs, then Git HEADs; only then begin scanning.
    #[test]
    fn freshness_is_captured_before_any_evidence_is_read() {
        let world = World::new(&[docs(), obj()]);
        world.epochs.observing(&docs()).unwrap();
        let history = FakeHistory::at(docs(), &world.events, "A");
        let docs_source = IndexBuilderSource::new(
            local(docs()),
            Arc::new(world.store(docs(), FakeContentStore::new().with("a.md", page(X)))),
            Arc::new(history),
        );
        let obj_source = IndexBuilderSource::new(
            object(obj()),
            Arc::new(world.store(obj(), FakeContentStore::new().with("b.md", page(Y)))),
            Arc::new(FakeHistory::off(obj(), &world.events)),
        );
        let builder = world.builder(vec![docs_source, obj_source]);
        world.clear();

        builder.rebuild().unwrap();

        let events = world.events();
        let first_scan = position(&events, "scan docs");
        assert_eq!(
            events[..first_scan],
            [
                "revoke docs",
                "observation obj",
                "binding_epoch docs",
                "head docs"
            ]
        );
    }

    // A revoke or advanced binding epoch arriving during evidence reads must not enter the GIT proof.
    // The proof keeps pre-scan stamps so the apply transaction's comparison discards stale evidence.
    #[test]
    fn a_git_proof_carries_the_stamps_captured_before_the_scan_not_the_ones_landing_during_it() {
        let world = World::new(&[docs()]);
        world.retirements.set_epoch(&docs(), 4);
        world
            .retirements
            .heads
            .lock()
            .unwrap()
            .insert(docs(), "A".to_owned());
        world.id_map.seed(rooted(docs(), "kept.md"), X);
        world.id_map.seed(rooted(docs(), "gone.md"), G);
        let history = FakeHistory {
            ancestor: true,
            deleted: Some(IndexSet::from([path("gone.md")])),
            ..FakeHistory::at(docs(), &world.events, "B")
        };
        let retirements = world.retirements.clone();
        let store = LoggingStore {
            on_scan: Some(Box::new(move || {
                retirements.revoke(&docs()).unwrap();
                retirements.set_epoch(&docs(), 5);
            })),
            ..world.store(docs(), FakeContentStore::new().with("kept.md", page(X)))
        };
        let builder = world.builder(vec![IndexBuilderSource::new(
            local(docs()),
            Arc::new(store),
            Arc::new(history),
        )]);

        builder.rebuild().unwrap();

        let applied = world.applied();
        let git: Vec<&AbsenceProof> = applied[0]
            .proofs
            .iter()
            .filter(|proof| proof.source() == ProofSource::Git)
            .collect();
        assert_eq!(git.len(), 1);
        assert_eq!(
            (git[0].observation_id(), git[0].binding_epoch()),
            (ObservationId::new(1), BindingEpoch::new(4))
        );
        assert_eq!(
            git[0]
                .covers()
                .iter()
                .map(|b| b.path.value())
                .collect::<Vec<_>>(),
            ["gone.md"]
        );
        assert_eq!(
            applied[0].advances,
            [GitCheckpointAdvance {
                root: docs(),
                observation_id: ObservationId::new(1),
                binding_epoch: BindingEpoch::new(4),
                head: "B".to_owned(),
            }]
        );
        assert_eq!(
            world.retirements.observation(&docs()).unwrap(),
            ObservationId::new(2),
            "the break did land"
        );
    }

    // Apply proofs before binding identities.
    #[test]
    fn proofs_are_applied_before_identity_binding() {
        let world = World::new(&[docs()]);
        let builder = world.builder(vec![
            world.local(
                docs(),
                FakeContentStore::new()
                    .with("a.md", page(X))
                    .with("b.md", page(Y)),
            ),
        ]);
        builder.rebuild().unwrap();
        let events = world.events();
        assert!(position(&events, "apply") < position(&events, "bind docs:a.md"));
        assert_eq!(world.applied().len(), 1);
    }

    /// An object root bound to an UNRESOLVED binding whose at-risk row is `a.md` holding X.
    fn unresolved(world: &World) {
        *world.topology.row.lock().unwrap() = Some(RootTopology {
            root: obj(),
            binding: RootBinding::new("s3://bucket/"),
            status: BindingStatus::Unresolved,
            at_risk: AtRisk::Bindings {
                refs: IndexSet::from([BindingRef {
                    path: path("a.md"),
                    id: pid(X),
                }]),
            },
        });
    }

    // A suspect draft carrying Y where an untrusted incumbent holds X still refutes during apply, which
    // gets the full witness. Binding, publication and limbo get the filtered witness: the draft is neither
    // bound nor published, and its incumbent enters limbo.
    #[test]
    fn the_full_witness_feeds_the_apply_and_the_filtered_witness_feeds_binding_and_limbo() {
        let world = World::new(&[obj()]);
        unresolved(&world);
        world.id_map.seed(rooted(obj(), "a.md"), X);
        let source = IndexBuilderSource::new(
            object(obj()),
            Arc::new(
                world.store(
                    obj(),
                    FakeContentStore::new()
                        .with("a.md", page(Y))
                        .with("b.md", page(Z)),
                ),
            ),
            Arc::new(FakeHistory::off(obj(), &world.events)),
        );
        let builder = world.builder(vec![source]);
        world.clear();

        let snapshot = builder.rebuild().unwrap();

        let witnessed = world.applied()[0].witnessed.clone();
        let rooted_id = |id: &str| RootedPageId {
            root: obj(),
            id: pid(id),
        };
        assert_eq!(witnessed, HashSet::from([rooted_id(Y), rooted_id(Z)]));
        let binds: Vec<String> = world
            .events()
            .into_iter()
            .filter(|event| event.starts_with("bind "))
            .collect();
        assert_eq!(binds, ["bind obj:b.md"]);
        let published: Vec<String> = snapshot.pages().iter().map(|p| p.path.value()).collect();
        assert_eq!(published, ["b.md"]);
        assert!(world.limbo.holds(&obj(), pid(X)));
        assert_eq!(world.limbo.count(&obj()), 1);
    }

    // Fold each local root's epoch once per pass. This is the second token read in a confirmation pass
    // (after `establish`), and the confirmed deletion is the pass's one EPOCH proof.
    #[test]
    fn one_epoch_fold_per_root_per_pass() {
        let world = World::new(&[docs()]);
        world.epochs.observing(&docs()).unwrap();
        world
            .builder(vec![
                world.local(
                    docs(),
                    FakeContentStore::new()
                        .with("a.md", page(X))
                        .with("b.md", page(Y)),
                ),
            ])
            .rebuild()
            .unwrap();
        world.clear();

        world
            .builder(vec![
                world.local(docs(), FakeContentStore::new().with("a.md", page(X))),
            ])
            .rebuild()
            .unwrap();

        let events = world.events();
        let reads: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, event)| *event == "observation docs")
            .map(|(at, _)| at)
            .collect();
        assert_eq!(reads.len(), 2, "{events:?}");
        assert!(reads[0] < position(&events, "scan docs"));
        assert!(reads[1] > position(&events, "scan docs"));
        let applied = world.applied();
        let epoch: Vec<&AbsenceProof> = applied[1]
            .proofs
            .iter()
            .filter(|proof| proof.source() == ProofSource::Epoch)
            .collect();
        assert_eq!(epoch.len(), 1);
        assert_eq!(
            epoch[0]
                .covers()
                .iter()
                .map(|b| b.path.value())
                .collect::<Vec<_>>(),
            ["b.md"]
        );
    }

    // The OBJECT_LIST proof keeps the observation token captured before evidence reads, so a concurrent
    // revoke or rebind is not absorbed and the apply comparison can discard it. Its binding epoch comes
    // from the manifest.
    #[test]
    fn an_object_list_proof_carries_the_token_captured_before_the_scan_not_one_revoked_during_it() {
        let world = World::new(&[obj()]);
        unresolved(&world);
        world.id_map.seed(rooted(obj(), "a.md"), X);
        let manifest = ObjectManifest {
            binding: RootBinding::new("s3://bucket/"),
            listed: HashSet::from([path("a.md")]),
            rows_at_start: IndexSet::from([
                BindingRef {
                    path: path("a.md"),
                    id: pid(X),
                },
                BindingRef {
                    path: path("gone.md"),
                    id: pid(G),
                },
            ]),
            binding_epoch: BindingEpoch::new(8),
        };
        let retirements = world.retirements.clone();
        let store = LoggingStore {
            on_scan: Some(Box::new(move || {
                retirements.revoke(&obj()).unwrap();
            })),
            ..world.store(obj(), FakeContentStore::new().with("a.md", page(X)))
        };
        let source = IndexBuilderSource {
            manifests: Some(Arc::new(Manifests(manifest))),
            ..IndexBuilderSource::new(
                object(obj()),
                Arc::new(store),
                Arc::new(FakeHistory::off(obj(), &world.events)),
            )
        };

        world.builder(vec![source]).rebuild().unwrap();

        let applied = world.applied();
        assert_eq!(applied[0].proofs.len(), 1);
        let listed = &applied[0].proofs[0];
        assert_eq!(
            (
                listed.source(),
                listed.observation_id(),
                listed.binding_epoch()
            ),
            (
                ProofSource::ObjectList,
                ObservationId::new(1),
                BindingEpoch::new(8)
            )
        );
        assert_eq!(
            world.retirements.observation(&obj()).unwrap(),
            ObservationId::new(2),
            "the revoke did land"
        );
    }

    // The EPOCH proof keeps the binding epoch captured before evidence reads, so a concurrent rebind
    // cannot be absorbed even though it leaves the observation token and epoch confirmation unchanged.
    #[test]
    fn an_epoch_proof_carries_the_binding_epoch_captured_before_the_scan_not_one_advanced_during_it()
     {
        let world = World::new(&[docs()]);
        world.epochs.observing(&docs()).unwrap();
        world
            .builder(vec![
                world.local(
                    docs(),
                    FakeContentStore::new()
                        .with("a.md", page(X))
                        .with("b.md", page(Y)),
                ),
            ])
            .rebuild()
            .unwrap();
        world.retirements.set_epoch(&docs(), 4);
        let retirements = world.retirements.clone();
        let store = LoggingStore {
            on_scan: Some(Box::new(move || retirements.set_epoch(&docs(), 5))),
            ..world.store(docs(), FakeContentStore::new().with("a.md", page(X)))
        };

        world
            .builder(vec![IndexBuilderSource::new(
                local(docs()),
                Arc::new(store),
                Arc::new(FakeHistory::off(docs(), &world.events)),
            )])
            .rebuild()
            .unwrap();

        let applied = world.applied();
        let epoch: Vec<&AbsenceProof> = applied[1]
            .proofs
            .iter()
            .filter(|proof| proof.source() == ProofSource::Epoch)
            .collect();
        assert_eq!(epoch.len(), 1);
        assert_eq!(epoch[0].binding_epoch(), BindingEpoch::new(4));
        assert_eq!(
            epoch[0]
                .covers()
                .iter()
                .map(|b| b.path.value())
                .collect::<Vec<_>>(),
            ["b.md"]
        );
        assert_eq!(
            world.retirements.binding_epoch(&docs()).unwrap(),
            BindingEpoch::new(5),
            "the rebind did land"
        );
    }

    // Ask `protects` after `proven` earns trust and after apply. A consistent latch returns the same
    // suspects either way: trust requires every at-risk path to be witnessed with its own id.
    #[test]
    fn the_latch_is_asked_what_it_protects_only_after_proven() {
        let world = World::new(&[obj()]);
        unresolved(&world);
        world.id_map.seed(rooted(obj(), "a.md"), X);
        let manifest = ObjectManifest {
            binding: RootBinding::new("s3://bucket/"),
            listed: HashSet::from([path("a.md")]),
            rows_at_start: IndexSet::from([
                BindingRef {
                    path: path("a.md"),
                    id: pid(X),
                },
                BindingRef {
                    path: path("gone.md"),
                    id: pid(G),
                },
            ]),
            binding_epoch: BindingEpoch::new(8),
        };
        let source = IndexBuilderSource {
            manifests: Some(Arc::new(Manifests(manifest))),
            ..IndexBuilderSource::new(
                object(obj()),
                Arc::new(world.store(obj(), FakeContentStore::new().with("a.md", page(X)))),
                Arc::new(FakeHistory::off(obj(), &world.events)),
            )
        };
        let builder = world.builder(vec![source]);
        world.clear();

        builder.rebuild().unwrap();

        let order: Vec<String> = world
            .events()
            .into_iter()
            .filter(|event| {
                event.starts_with("topology") || event.starts_with("trust") || event == "apply"
            })
            .collect();
        assert_eq!(
            order,
            ["topology obj", "trust obj", "apply", "topology obj"]
        );
        let applied = world.applied();
        assert_eq!(applied[0].proofs.len(), 1);
        let listed = &applied[0].proofs[0];
        assert_eq!(
            (
                listed.source(),
                listed.observation_id(),
                listed.binding_epoch()
            ),
            (
                ProofSource::ObjectList,
                ObservationId::new(1),
                BindingEpoch::new(8)
            )
        );
        assert_eq!(
            listed
                .covers()
                .iter()
                .map(|b| b.path.value())
                .collect::<Vec<_>>(),
            ["gone.md"]
        );
    }

    // Read the pre-head at capture before scanning, and the post-head afterward. A stable head earns
    // a baseline advance; a head moving during reads earns neither a proof nor an advance.
    #[test]
    fn the_git_bracket_reads_the_pre_head_at_capture_and_the_post_head_after_the_scan() {
        for moved in [false, true] {
            let world = World::new(&[docs()]);
            let history = Arc::new(FakeHistory::at(docs(), &world.events, "A"));
            let mover = history.clone();
            let store = LoggingStore {
                on_scan: moved
                    .then(|| Box::new(move || mover.move_head("B")) as Box<dyn Fn() + Send + Sync>),
                ..world.store(docs(), FakeContentStore::new().with("a.md", page(X)))
            };
            let builder = world.builder(vec![IndexBuilderSource::new(
                local(docs()),
                Arc::new(store),
                history,
            )]);
            world.clear();

            builder.rebuild().unwrap();

            let events = world.events();
            let heads: Vec<usize> = events
                .iter()
                .enumerate()
                .filter(|(_, event)| *event == "head docs")
                .map(|(at, _)| at)
                .collect();
            assert_eq!(heads.len(), 2);
            assert!(heads[0] < position(&events, "scan docs"));
            assert!(heads[1] > position(&events, "read docs:a.md"));
            let applied = world.applied();
            assert!(applied[0].proofs.is_empty());
            let expected: Vec<GitCheckpointAdvance> = if moved {
                Vec::new()
            } else {
                vec![GitCheckpointAdvance {
                    root: docs(),
                    observation_id: ObservationId::new(1),
                    binding_epoch: BindingEpoch::new(0),
                    head: "A".to_owned(),
                }]
            };
            assert_eq!(applied[0].advances, expected, "moved: {moved}");
        }
    }

    // Apply reads availability inside its transaction, so it sees a mark arriving after evidence reads.
    // A set computed by the builder before the call would miss it.
    #[test]
    fn the_apply_reads_availability_live() {
        let world = World::new(&[docs(), extra()]);
        *world.retirements.mark_in_apply.lock().unwrap() =
            Some((world.availability.clone(), extra()));
        world
            .builder(vec![
                world.local(docs(), FakeContentStore::new().with("a.md", page(X))),
            ])
            .rebuild()
            .unwrap();
        assert_eq!(world.applied()[0].unavailable, HashSet::from([extra()]));
    }

    // A deleted durable path hidden by root policy stalls the checkpoint and suppresses later warnings
    // to DEBUG; the GIT proof still covers visible deletion. Log levels are not observed here. The fake
    // apply keeps retired rows, so the second pass mints the proof again where a real store would not.
    #[test]
    fn a_hidden_deleted_path_withholds_the_git_advance() {
        let world = World::new(&[docs()]);
        world
            .retirements
            .heads
            .lock()
            .unwrap()
            .insert(docs(), "A".to_owned());
        world.id_map.seed(rooted(docs(), "kept.md"), X);
        world.id_map.seed(rooted(docs(), "gone.md"), G);
        world.id_map.seed(rooted(docs(), ".hidden/x.md"), Z);
        let history = FakeHistory {
            ancestor: true,
            deleted: Some(IndexSet::from([path("gone.md"), path(".hidden/x.md")])),
            ..FakeHistory::at(docs(), &world.events, "B")
        };
        let mut ports = world.ports(Vec::new(), Vec::new());
        ports.policies = IndexMap::from([(docs(), Arc::new(ContentPathPolicy::legacy()))]);
        let builder = IndexBuilder::new(
            vec![IndexBuilderSource::new(
                local(docs()),
                Arc::new(world.store(docs(), FakeContentStore::new().with("kept.md", page(X)))),
                Arc::new(history),
            )],
            &world.rank(),
            ports,
        )
        .unwrap();
        builder.rebuild().unwrap();
        builder.rebuild().unwrap();
        let applied = world.applied();
        for call in applied.iter() {
            assert!(call.advances.is_empty());
            assert_eq!(call.proofs.len(), 1);
            assert_eq!(
                call.proofs[0]
                    .covers()
                    .iter()
                    .map(|b| b.path.value())
                    .collect::<Vec<_>>(),
                ["gone.md"]
            );
        }
        assert_eq!(
            builder.monitor().hidden_git_warnings,
            HashSet::from([docs()])
        );
    }

    // ---- publication, listeners and locks ----

    /// A publication listener that records what it was handed and what `current` answered meanwhile.
    #[derive(Default)]
    struct Recording {
        builder: OnceLock<Weak<IndexBuilder>>,
        seen: Mutex<Vec<(Arc<PageIndex>, Arc<PageIndex>)>>,
    }

    impl PublicationListener for Recording {
        fn published(
            &self,
            snapshot: &Arc<PageIndex>,
            _: &IndexSet<RootedPageId>,
        ) -> Result<(), Box<dyn Error + Send + Sync>> {
            let current = self.builder.get().unwrap().upgrade().unwrap().current();
            self.seen.lock().unwrap().push((snapshot.clone(), current));
            Ok(())
        }
    }

    struct Failing;

    impl PublicationListener for Failing {
        fn published(
            &self,
            _: &Arc<PageIndex>,
            _: &IndexSet<RootedPageId>,
        ) -> Result<(), Box<dyn Error + Send + Sync>> {
            Err("listener blew up (deliberately)".into())
        }
    }

    struct Panicking;

    impl PublicationListener for Panicking {
        fn published(
            &self,
            _: &Arc<PageIndex>,
            _: &IndexSet<RootedPageId>,
        ) -> Result<(), Box<dyn Error + Send + Sync>> {
            panic!("listener blew up (deliberately)")
        }
    }

    fn two_pages(world: &World) -> IndexBuilderSource {
        world.local(
            docs(),
            FakeContentStore::new()
                .with("a.md", FakeRead::Bytes(b"# Alpha\n\nbody\n".to_vec()))
                .with("b.md", FakeRead::Bytes(b"# Beta\n\nbody\n".to_vec())),
        )
    }

    #[test]
    fn concurrent_publication_reads_only_complete_published_values() {
        let world = World::new(&[docs()]);
        let builder = world.builder(vec![two_pages(&world)]);
        let base = builder.rebuild().unwrap();
        let snapshots: Vec<_> = (0..8)
            .map(|i| {
                let mut sections = base.sections().to_vec();
                sections[0].assets.insert(path(&format!("asset{i}.png")));
                Arc::new(PageIndex::new(sections).unwrap())
            })
            .collect();
        builder.publish(snapshots[0].clone());
        let start = std::sync::Barrier::new(snapshots.len());
        std::thread::scope(|scope| {
            for next in &snapshots {
                let (builder, snapshots, start) = (&builder, &snapshots, &start);
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..128 {
                        builder.publish(next.clone());
                        let read = builder.current();
                        assert!(snapshots.iter().any(|value| Arc::ptr_eq(value, &read)));
                        assert_eq!(read.sections().len(), 1);
                        assert_eq!(read.sections()[0].assets.len(), 1);
                        assert_eq!(read.pages().len(), 2);
                        for page in read.pages() {
                            assert!(Arc::ptr_eq(&read.by_rooted_id()[&page.rooted()], page));
                            assert!(Arc::ptr_eq(
                                &read.by_path()[&RootedPath {
                                    root: page.root.clone(),
                                    path: page.path.clone()
                                }],
                                page
                            ));
                        }
                    }
                });
            }
        });
        assert!(
            snapshots
                .iter()
                .any(|value| Arc::ptr_eq(value, &builder.current()))
        );
    }

    /// Runs `body` on its own thread and fails, rather than hangs, when it does not finish.
    fn within_a_second<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(body());
        });
        finished
            .recv_timeout(Duration::from_secs(1))
            .expect("the pass deadlocked or panicked")
    }

    // Run listeners after publication, so `current` returns the snapshot passed to each listener.
    // Each pass supplies its own snapshot.
    #[test]
    fn a_listener_reads_current_while_it_runs_and_sees_the_snapshot_it_was_handed() {
        let world = World::new(&[docs()]);
        let recording = Arc::new(Recording::default());
        let builder = Arc::new(
            IndexBuilder::new(
                vec![two_pages(&world)],
                &world.rank(),
                world.ports(vec![recording.clone()], Vec::new()),
            )
            .unwrap(),
        );
        recording.builder.set(Arc::downgrade(&builder)).unwrap();

        let rebuilt = builder.clone();
        let (first, second) =
            within_a_second(move || (rebuilt.rebuild().unwrap(), rebuilt.rebuild().unwrap()));

        let seen = recording.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(Arc::ptr_eq(&seen[0].0, &first));
        assert!(Arc::ptr_eq(&seen[0].1, &first));
        assert!(Arc::ptr_eq(&seen[1].0, &second));
        assert!(!Arc::ptr_eq(&seen[0].0, &seen[1].0));
    }

    // Contain both listener errors and panics: rebuild returns, publication stands, and later listeners run.
    #[test]
    fn a_failing_or_panicking_listener_is_contained_and_the_later_listeners_run() {
        let world = World::new(&[docs()]);
        let recording = Arc::new(Recording::default());
        let builder = Arc::new(
            IndexBuilder::new(
                vec![two_pages(&world)],
                &world.rank(),
                world.ports(
                    vec![Arc::new(Failing), Arc::new(Panicking), recording.clone()],
                    Vec::new(),
                ),
            )
            .unwrap(),
        );
        recording.builder.set(Arc::downgrade(&builder)).unwrap();

        let snapshot = builder.rebuild().unwrap();

        assert!(Arc::ptr_eq(&builder.current(), &snapshot));
        assert_eq!(snapshot.pages().len(), 2);
        assert!(Arc::ptr_eq(&recording.seen.lock().unwrap()[0].0, &snapshot));
        assert!(!Arc::ptr_eq(&snapshot, &PageIndex::empty()));
        // A second pass still runs.
        builder.rebuild().unwrap();
    }

    // The first pass compares URLs against the persisted checkpoint using the shared empty sentinel.
    // Later passes use the previous snapshot without rereading the checkpoint. A page moved during
    // downtime gets its alias from the checkpoint.
    #[test]
    fn the_first_pass_reads_the_checkpoint_and_later_passes_the_previous_snapshot() {
        let world = World::new(&[docs()]);
        world.checkpoints.rows.lock().unwrap().insert(
            RootedPageId {
                root: docs(),
                id: pid(X),
            },
            Some(path("old")),
        );
        let builder = world.builder(vec![
            world.local(docs(), FakeContentStore::new().with("new.md", page(X))),
        ]);
        builder.rebuild().unwrap();
        builder.rebuild().unwrap();
        assert_eq!(world.checkpoints.loads.load(Ordering::SeqCst), 1);
        assert_eq!(
            world.aliases.aliases().unwrap(),
            [UrlAlias {
                path: rooted(docs(), "old"),
                target: RootedPageId {
                    root: docs(),
                    id: pid(X),
                },
            }]
        );

        // A published snapshot that happens to be empty is not the startup sentinel.
        let empty = World::new(&[docs()]);
        let nothing = empty.builder(Vec::new());
        let first = nothing.rebuild().unwrap();
        nothing.rebuild().unwrap();
        assert!(first.pages().is_empty());
        assert_eq!(empty.checkpoints.loads.load(Ordering::SeqCst), 1);
    }

    // A complete scan of a never-seen root with zero pages but durable bindings is a broken view: rows
    // enter limbo and the root becomes CORPUS_MISSING. A previously seen corpus enters limbo unmarked.
    #[test]
    fn a_root_that_scans_to_zero_pages_with_durable_rows_is_a_broken_view_unless_its_corpus_was_seen()
     {
        let world = World::new(&[docs()]);
        world.id_map.seed(rooted(docs(), "a.md"), X);
        world
            .builder(vec![world.local(docs(), FakeContentStore::new())])
            .rebuild()
            .unwrap();
        assert_eq!(
            world
                .availability
                .current()
                .unavailable()
                .get(&docs())
                .map(|down| down.cause),
            Some(UnavailableCause::CorpusMissing)
        );
        assert!(world.limbo.holds(&docs(), pid(X)));

        let seen = World::new(&[docs()]);
        let store = Arc::new(seen.store(docs(), FakeContentStore::new().with("a.md", page(X))));
        let builder = seen.builder(vec![IndexBuilderSource::new(
            local(docs()),
            store.clone(),
            Arc::new(FakeHistory::off(docs(), &seen.events)),
        )]);
        builder.rebuild().unwrap();
        store.replace(FakeContentStore::new());
        builder.rebuild().unwrap();
        assert!(seen.limbo.holds(&docs(), pid(X)));
        assert!(seen.availability.current().is_available(&docs()));
    }

    // ---- reindex ----

    /// One page reindex notification: the root, the page, and what `current` answered meanwhile.
    type PageSeen = (RootName, Arc<IndexedPage>, Arc<PageIndex>);

    /// A page reindex listener that records each notification.
    #[derive(Default)]
    struct PageRecording {
        builder: OnceLock<Weak<IndexBuilder>>,
        seen: Mutex<Vec<PageSeen>>,
    }

    impl PageReindexListener for PageRecording {
        fn reindexed(&self, root: &RootName, page: &Arc<IndexedPage>) {
            let current = self.builder.get().unwrap().upgrade().unwrap().current();
            self.seen
                .lock()
                .unwrap()
                .push((root.clone(), page.clone(), current));
        }
    }

    struct PagePanicking;

    impl PageReindexListener for PagePanicking {
        fn reindexed(&self, _: &RootName, _: &Arc<IndexedPage>) {
            panic!("page listener blew up (deliberately)")
        }
    }

    // Reread, render and replace only the target path, sharing every other page instance. One bounded
    // `log(path, 1)` supplies the commit. Notify page listeners after publication so they can read `current`,
    // and contain listener panics.
    #[test]
    fn reindex_replaces_one_page_shares_the_rest_and_notifies_after_the_store() {
        let world = World::new(&[docs()]);
        let history = Arc::new(FakeHistory::off(docs(), &world.events));
        let source = IndexBuilderSource::new(
            local(docs()),
            Arc::new(
                world.store(
                    docs(),
                    FakeContentStore::new()
                        .with(
                            "a.md",
                            FakeRead::Bytes(b"---\ntitle: T\n---\n# Alpha\n".to_vec()),
                        )
                        .with("b.md", page(Y)),
                ),
            ),
            history.clone(),
        );
        let recording = Arc::new(PageRecording::default());
        let builder = Arc::new(
            IndexBuilder::new(
                vec![source],
                &world.rank(),
                world.ports(Vec::new(), vec![Arc::new(PagePanicking), recording.clone()]),
            )
            .unwrap(),
        );
        recording.builder.set(Arc::downgrade(&builder)).unwrap();
        let before = builder.rebuild().unwrap();

        let reindexer = builder.clone();
        let after = within_a_second(move || reindexer.reindex(&rooted(docs(), "a.md")).unwrap());

        assert!(Arc::ptr_eq(&builder.current(), &after));
        let old_b = &before.by_path()[&rooted(docs(), "b.md")];
        let new_b = &after.by_path()[&rooted(docs(), "b.md")];
        assert!(Arc::ptr_eq(old_b, new_b));
        let a = &after.by_path()[&rooted(docs(), "a.md")];
        assert_eq!(a.commit.as_deref(), Some("a".repeat(40).as_str()));
        assert_eq!(a.title, "Alpha");
        assert_eq!(a.markdown, "---\ntitle: T\n---\n# Alpha\n");
        assert_eq!(a.id, before.by_path()[&rooted(docs(), "a.md")].id);
        assert_eq!(*history.logs.lock().unwrap(), [(path("a.md"), Some(1))]);
        let seen = recording.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, docs());
        assert!(Arc::ptr_eq(&seen[0].1, a));
        assert!(Arc::ptr_eq(&seen[0].2, &after));
    }

    fn internal_message(result: Result<Arc<PageIndex>, ServiceError>) -> String {
        match result {
            Err(ServiceError::Internal(cause)) => cause.to_string(),
            other => panic!("expected Internal, got {other:?}"),
        }
    }

    // Return each refusal with the JVM server's message so the write pipeline can absorb it: a target
    // outside the snapshot, a root with no source, an unavailable root, RootDown, or missing bytes.
    #[test]
    fn reindex_refuses_with_the_kotlin_messages() {
        let world = World::new(&[docs(), extra()]);
        let builder = world.builder(vec![
            world.local(docs(), FakeContentStore::new().with("a.md", page(X))),
        ]);
        builder.rebuild().unwrap();
        assert_eq!(
            internal_message(builder.reindex(&rooted(docs(), "gone.md"))),
            "reindex(RootedPath(root=docs, path=gone.md)): page not in the published snapshot \u{2014} a save-path \
             invariant violation"
        );

        world
            .availability
            .mark_unavailable(&docs(), UnavailableCause::WatcherFailed);
        match builder.reindex(&rooted(docs(), "a.md")) {
            Err(ServiceError::RootUnavailable(down)) => {
                assert_eq!(
                    (down.root, down.reason),
                    (docs(), UnavailableCause::Vanished)
                )
            }
            other => panic!("expected RootUnavailable, got {other:?}"),
        }

        // The published page whose bytes are gone, and a root whose read answers RootDown.
        let vanished_world = World::new(&[docs()]);
        let published = vanished_world.builder(vec![
            vanished_world.local(docs(), FakeContentStore::new().with("a.md", page(X))),
        ]);
        let snapshot = published.rebuild().unwrap();
        let unread = IndexBuilder::new(
            vec![vanished_world.local(docs(), FakeContentStore::new())],
            &vanished_world.rank(),
            vanished_world.ports(Vec::new(), Vec::new()),
        )
        .unwrap();
        unread.publish(snapshot.clone());
        assert_eq!(
            internal_message(unread.reindex(&rooted(docs(), "a.md"))),
            "reindex(RootedPath(root=docs, path=a.md)): a.md unreadable just after a CAS write"
        );
        let down = IndexBuilder::new(
            vec![vanished_world.local(
                docs(),
                FakeContentStore::new().with("a.md", FakeRead::RootDown),
            )],
            &vanished_world.rank(),
            vanished_world.ports(Vec::new(), Vec::new()),
        )
        .unwrap();
        down.publish(snapshot.clone());
        assert!(matches!(
            down.reindex(&rooted(docs(), "a.md")),
            Err(ServiceError::RootUnavailable(_))
        ));
        let unwired = IndexBuilder::new(
            vec![vanished_world.local(extra(), FakeContentStore::new())],
            &World::new(&[docs(), extra()]).rank(),
            vanished_world.ports(Vec::new(), Vec::new()),
        )
        .unwrap();
        unwired.publish(snapshot);
        assert_eq!(
            internal_message(unwired.reindex(&rooted(docs(), "a.md"))),
            "reindex(RootedPath(root=docs, path=a.md)): no source for root 'docs' - the snapshot outran this \
             builder's wiring"
        );
    }

    // Without a search indexer, refuse the generation swap with the JVM server's message.
    #[test]
    fn a_search_rebuild_without_an_indexer_is_refused() {
        let world = World::new(&[docs()]);
        let builder = world.builder(Vec::new());
        match builder.rebuild_search_index() {
            Err(ServiceError::Internal(cause)) => assert_eq!(
                cause.to_string(),
                "rebuildSearchIndex() needs a SearchIndexer; none was wired into this IndexBuilder"
            ),
            other => panic!("expected Internal, got {other:?}"),
        }
    }

    // ---- history batching (IndexBuilderHistoryBatchTest's assertions, over fakes) ----

    fn corpus(n: usize) -> FakeContentStore {
        (0..n).fold(FakeContentStore::new(), |store, i| {
            store.with(
                &format!("p{i:03}.md"),
                FakeRead::Bytes(
                    format!("---\ntitle: Page {i}\n---\n\n# Page {i}\n\nbody {i}.\n").into_bytes(),
                ),
            )
        })
    }

    fn counted(world: &World, n: usize) -> (IndexBuilder, Arc<FakeHistory>) {
        let history = Arc::new(FakeHistory {
            enabled: true,
            ..FakeHistory::off(docs(), &world.events)
        });
        let builder = world.builder(vec![IndexBuilderSource::new(
            local(docs()),
            Arc::new(world.store(docs(), corpus(n))),
            history.clone(),
        )]);
        (builder, history)
    }

    // Use one `last_commits` call per pass, never a per-page `log`.
    #[test]
    fn a_rebuild_calls_last_commits_exactly_once_regardless_of_page_count_never_log_per_page() {
        for n in [3, 30] {
            let world = World::new(&[docs()]);
            let (builder, history) = counted(&world, n);
            builder.rebuild().unwrap();
            assert_eq!(history.last_commits_calls.load(Ordering::SeqCst), 1);
            assert!(history.logs.lock().unwrap().is_empty());
        }
    }

    // A reindex uses one bounded `log(path, 1)` call and no `last_commits` scan.
    #[test]
    fn a_reindex_does_one_bounded_log_lookup_never_an_unbounded_last_commits_scan() {
        for n in [3, 30] {
            let world = World::new(&[docs()]);
            let (builder, history) = counted(&world, n);
            builder.rebuild().unwrap();
            let target = builder.current().pages()[0].clone();
            history.last_commits_calls.store(0, Ordering::SeqCst);
            builder
                .reindex(&RootedPath {
                    root: target.root.clone(),
                    path: target.path.clone(),
                })
                .unwrap();
            assert_eq!(
                *history.logs.lock().unwrap(),
                [(target.path.clone(), Some(1))]
            );
            assert_eq!(history.last_commits_calls.load(Ordering::SeqCst), 0);
        }
    }

    // ---- create confirmation ----

    // Only a create into the single registered local root, with a complete clean scan containing the
    // target, may request unchanged-binding confirmation from the id map.
    #[test]
    fn only_an_eligible_create_target_asks_for_the_unchanged_binding_confirmation() {
        let world = World::new(&[docs()]);
        let builder = world.builder(vec![
            world.local(docs(), FakeContentStore::new().with("a.md", page(X))),
        ]);
        builder
            .rebuild_after_create(&rooted(docs(), "missing.md"))
            .unwrap();
        builder.rebuild().unwrap();
        assert_eq!(world.id_map.confirmations.load(Ordering::SeqCst), 0);
        builder
            .rebuild_after_create(&rooted(docs(), "a.md"))
            .unwrap();
        assert_eq!(world.id_map.confirmations.load(Ordering::SeqCst), 1);
    }

    // Keep the JVM server's rebuild-warning summary text for each issue kind.
    #[test]
    fn issue_summaries_carry_the_kotlin_text() {
        use crate::model::{DuplicateId, PatchRefused, PathCollision, PathSlugCollision};
        let issues = [
            IdentityIssue::DuplicateId(DuplicateId {
                id: pid(X),
                root: docs(),
                kept_path: path("a.md"),
                reassigned_path: path("b.md"),
            }),
            IdentityIssue::PatchRefused(PatchRefused {
                root: docs(),
                path: path("a.md"),
                message: "why".to_owned(),
            }),
            IdentityIssue::RedirectConflict(RedirectConflict {
                root: docs(),
                path: path("old"),
                message: "taken".to_owned(),
            }),
            IdentityIssue::PathCollision(PathCollision {
                root: docs(),
                kept_path: path("r\u{e9}.md"),
                loser_raw_name: "re\u{301}.md".to_owned(),
            }),
            IdentityIssue::PathSlugCollision(PathSlugCollision {
                root: docs(),
                kept_path: path("a b.md"),
                loser_path: path("a-b.md"),
            }),
        ];
        let summaries: Vec<String> = issues.iter().map(summary).collect();
        assert_eq!(
            summaries,
            [
                format!("duplicate_id {X}: docs:a.md resolved first, b.md reassigned"),
                "patch_refused docs:a.md: why".to_owned(),
                "redirect_conflict docs:old: taken".to_owned(),
                "path_collision docs:r\u{e9}.md (excluded sibling 're\u{301}.md')".to_owned(),
                "path_slug_collision docs:a b.md owns the URL, a-b.md is id-only".to_owned(),
            ]
        );
    }

    #[test]
    fn the_builder_is_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<IndexBuilder>();
        assert_send_sync::<PassStamps>();
        assert_send_sync::<BindingWitness>();
    }
}
