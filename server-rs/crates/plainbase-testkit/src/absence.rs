//! Absence and search retirement fixtures.

use std::cell::Cell;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin};
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult,
    ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::page::{PageId, PageIndex, PageIndexView};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::render::{MarkdownRenderer, RenderedPage};
use plainbase_domain::repository::{
    DirtyPage, DirtyPageRepository, IdBinding, IdMapRepository, NoTopology,
    PageCheckpointRepository, RetirementRepository, StoreError,
};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingEpoch, BindingLatch, BindingRef, BreakCause,
    ObservationEpoch, ObservationId, RetiredBinding, Root, RootAvailability, RootConvergence,
    RootLimbo, RootName, RootRegistry, RootedPageId, UnavailableCause,
};
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
    SearchResults,
};
use plainbase_domain::service::{
    CitationFactory, FrontmatterPatcher, IdProvider, IndexBuilder, IndexBuilderError,
    IndexBuilderPorts, IndexBuilderSource, MissingRootStore, PageIdentityService,
    PublicationListener, RootStoreError, SearchIndexer, SectionSplitter, UrlAliasRegistry,
    UuidV7IdProvider, WriteHistoryHook, WritePipeline, WritePipelinePorts,
};
use plainbase_fs::{LocalContentStore, close_file, root_liveness_probe};
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, SqlDelightDirtyPageRepository, SqlDelightIdMapRepository,
    SqlDelightPageCheckpointRepository, SqlDelightRetirementRepository,
    SqlDelightRootTopologyRepository, SqlDelightUrlAliasRepository,
};
use rusqlite::Connection;
use tempfile::TempDir;

use crate::index::{allow_all_policies, local_root, write_page};

/// Per-builder overrides for tests that interpose on a durable read or proof application.
#[derive(Default)]
pub struct AbsenceBuilderOptions {
    pub id_map: Option<Arc<dyn IdMapRepository>>,
    pub retirements: Option<Arc<dyn RetirementRepository>>,
    pub policies: Option<IndexMap<RootName, Arc<ContentPathPolicy>>>,
    pub search_indexer: Option<Arc<SearchIndexer>>,
    /// Overrides the shared availability holder for fixtures with builder-local availability.
    pub availability: Option<Arc<RootAvailability>>,
    /// Enables the durable object binding latch on the world's app database.
    pub durable_topology: bool,
}

impl fmt::Debug for AbsenceBuilderOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbsenceBuilderOptions")
            .finish_non_exhaustive()
    }
}

/// Builders over the same app state and real search engine.
///
/// Roots start unobserved. Tests must declare watcher coverage before a scan can earn an epoch.
pub struct AbsenceWorld {
    pub availability: Arc<RootAvailability>,
    pub id_map: Arc<SqlDelightIdMapRepository>,
    pub checkpoints: Arc<dyn PageCheckpointRepository>,
    pub dirty_pages: Arc<SqlDelightDirtyPageRepository>,
    pub retirements: Arc<SqlDelightRetirementRepository>,
    pub limbo: Arc<RootLimbo>,
    pub convergence: Arc<RootConvergence>,
    pub engine: Arc<Fts5SearchProvider>,
    pub indexer: Arc<SearchIndexer>,
    registry: RootRegistry,
    all_policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    alias_registry: Arc<UrlAliasRegistry>,
    observation: Arc<Mutex<Observation>>,
    app_db: Arc<AppDb>,
    search_db: Arc<SearchDb>,
    search_dir: TempDir,
}

impl fmt::Debug for AbsenceWorld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbsenceWorld")
            .field("registry", &self.registry)
            .finish_non_exhaustive()
    }
}

struct Observation {
    epochs: Arc<ObservationEpoch>,
    reported_breaks: Vec<BreakCause>,
}

impl Observation {
    fn report(&mut self, root: &RootName, cause: BreakCause) -> Result<(), StoreError> {
        self.reported_breaks.push(cause);
        self.epochs.broke(root, cause)
    }
}

impl AbsenceWorld {
    /// Opens one app database and a separate, disposable search database.
    pub fn new(main_dir: &Path, extra_dir: &Path) -> Result<Self, Box<dyn Error + Send + Sync>> {
        Self::open(RootRegistry::of(vec![
            local_root("docs", main_dir, true)?,
            local_root("extra", extra_dir, true)?,
        ])?)
    }

    /// Opens the same fixture with only the supplied primary root.
    pub fn single_root(root: Root) -> FixtureResult<Self> {
        Self::open(RootRegistry::of(vec![root])?)
    }

    fn open(registry: RootRegistry) -> FixtureResult<Self> {
        let all_policies =
            allow_all_policies(registry.roots().iter().map(|root| root.name.clone()));
        let app_db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
        let id_map = Arc::new(SqlDelightIdMapRepository::new(app_db.clone()));
        let checkpoints = Arc::new(SqlDelightPageCheckpointRepository::new(app_db.clone()));
        let dirty_pages = Arc::new(SqlDelightDirtyPageRepository::new(app_db.clone()));
        let retirements = Arc::new(SqlDelightRetirementRepository::new(app_db.clone()));
        let convergence = Arc::new(RootConvergence::new());
        // The epoch reads the same durable token the proof-apply transaction re-reads, so it
        // uses the world's real retirement repository even when a builder overrides `retirements`.
        let observation = Arc::new(Mutex::new(Observation {
            epochs: Arc::new(ObservationEpoch::new(
                retirements.clone(),
                convergence.clone(),
            )),
            reported_breaks: Vec::new(),
        }));
        let alias_registry = Arc::new(UrlAliasRegistry::new(Arc::new(
            SqlDelightUrlAliasRepository::new(app_db.clone()),
        ))?);

        let search_dir = tempfile::Builder::new()
            .prefix("plainbase-absence-search")
            .tempdir()?;
        let search_db = Arc::new(SearchDb::new(&search_dir.path().join("search.db"))?);
        // Use a real search engine because a fake provider would agree with whatever it was told.
        let engine = Arc::new(Fts5SearchProvider::new(search_db.clone()));
        let retired_ids = id_map.clone();
        let is_retired = id_map.clone();
        let indexer = Arc::new(SearchIndexer::new(
            engine.clone(),
            SectionSplitter,
            move || retired_ids.retired_unbound_ids(),
            move |id| is_retired.is_retired_unbound(id),
            all_policies.clone(),
        ));
        Ok(Self {
            availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
            id_map,
            checkpoints,
            dirty_pages,
            retirements,
            limbo: Arc::new(RootLimbo::default()),
            convergence,
            engine,
            indexer,
            registry,
            all_policies,
            alias_registry,
            observation,
            app_db,
            search_db,
            search_dir,
        })
    }

    pub(crate) fn primary(&self) -> &Root {
        self.registry.primary()
    }

    /// A root topology repository over the app database that bindings, checkpoints and proof application use.
    pub fn topology(&self) -> Arc<SqlDelightRootTopologyRepository> {
        Arc::new(SqlDelightRootTopologyRepository::new(self.app_db.clone()))
    }

    fn extra(&self) -> io::Result<&Root> {
        self.registry
            .extras()
            .next()
            .ok_or_else(|| io::Error::other("absence world has no extra root"))
    }

    /// The epoch held by builders created since the most recent restart.
    pub fn epochs(&self) -> Arc<ObservationEpoch> {
        lock(&self.observation).epochs.clone()
    }

    /// Breaks supplied by the fixture wiring, excluding breaks raised inside the builder.
    pub fn reported_breaks(&self) -> Vec<BreakCause> {
        lock(&self.observation).reported_breaks.clone()
    }

    /// Declares watcher coverage. The next complete scan can open an epoch.
    pub fn observe(&self, roots: &[RootName]) -> Result<(), StoreError> {
        let observation = lock(&self.observation);
        for root in roots {
            observation.epochs.observing(root)?;
        }
        Ok(())
    }

    /// Delivers a simulated watcher break to the current epoch.
    pub fn broke(&self, root: &RootName, cause: BreakCause) -> Result<(), StoreError> {
        lock(&self.observation).report(root, cause)
    }

    /// Discards in-memory observation authority. New builders use the fresh epoch and the existing database.
    /// Drop pre-restart builders before simulating the new process.
    pub fn restart(&mut self) {
        lock(&self.observation).epochs = Arc::new(ObservationEpoch::new(
            self.retirements.clone(),
            self.convergence.clone(),
        ));
    }

    /// Hold this store across scans to detect a replacement of the tree it originally bound to.
    pub fn extra_store(&self, dir: &Path) -> io::Result<LocalContentStore> {
        thread_local! {
            static REVOKE_FAILURE: Cell<Option<StoreError>> = const { Cell::new(None) };
        }

        let root = self.extra()?.name.clone();
        let availability = self.availability.clone();
        let observation = self.observation.clone();
        let rebound_root = root.clone();
        let probe = root_liveness_probe(dir, move || {
            if let Err(error) = lock(&observation).report(&rebound_root, BreakCause::IdentityRebind)
            {
                REVOKE_FAILURE.set(Some(error));
            }
        });
        Ok(LocalContentStore::new(dir.to_owned())?
            .with_root_name(root.clone())
            .with_on_root_unavailable(move || {
                availability.mark_unavailable(&root, UnavailableCause::Vanished);
                Ok(())
            })
            .with_probe_root(move |path| {
                // Return a failed revoke from the probe that triggered it. Later probes see the
                // rebound tree as live.
                let live = probe(path);
                match REVOKE_FAILURE.take() {
                    Some(error) => Err(RootStoreError::Other(Box::new(error))),
                    None => Ok(live),
                }
            }))
    }

    /// Creates the usual local sources. Callers can change each source's history or store before building.
    pub fn local_sources(
        &self,
        extra_store: Arc<dyn ContentStore>,
    ) -> io::Result<Vec<IndexBuilderSource>> {
        let main_path = self
            .primary()
            .local_path()
            .ok_or_else(|| io::Error::other("absence world's primary root is not local"))?;
        let extra = self.extra()?;
        let main_store = LocalContentStore::new(main_path.to_owned())?;
        // The default no-op history fails closed. It mints nothing and advances nothing.
        Ok(vec![
            IndexBuilderSource::new(
                self.primary().clone(),
                Arc::new(main_store),
                Arc::new(NoOpHistoryProvider),
            ),
            IndexBuilderSource::new(extra.clone(), extra_store, Arc::new(NoOpHistoryProvider)),
        ])
    }

    /// Builds against the current epoch and publishes the checkpoint before any optional search sync.
    pub fn builder(
        &self,
        sources: Vec<IndexBuilderSource>,
        options: AbsenceBuilderOptions,
    ) -> Result<IndexBuilder, IndexBuilderError> {
        let mut listeners: Vec<Arc<dyn PublicationListener>> =
            vec![Arc::new(CheckpointPublication(self.checkpoints.clone()))];
        if let Some(indexer) = &options.search_indexer {
            listeners.push(Arc::new(SearchPublication(indexer.clone())));
        }
        let bindings = if options.durable_topology {
            BindingLatch::new(self.topology())
        } else {
            BindingLatch::new(Arc::new(NoTopology))
        };
        IndexBuilder::new(
            sources,
            &|root| root_rank(&self.registry, root),
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(FrontmatterReader),
                renderer_factory: Arc::new(render),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: options.id_map.unwrap_or_else(|| self.id_map.clone()),
                alias_registry: self.alias_registry.clone(),
                checkpoint: self.checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: self
                    .registry
                    .roots()
                    .iter()
                    .map(|root| root.name.clone())
                    .collect(),
                listeners,
                page_listeners: Vec::new(),
                search_indexer: options.search_indexer,
                availability: options
                    .availability
                    .unwrap_or_else(|| self.availability.clone()),
                retirements: options
                    .retirements
                    .unwrap_or_else(|| self.retirements.clone()),
                limbo: self.limbo.clone(),
                epochs: self.epochs(),
                bindings: Arc::new(bindings),
                policies: options
                    .policies
                    .unwrap_or_else(|| self.all_policies.clone()),
            },
        )
    }

    /// Closes the search database before removing its directory, and closes the app database.
    pub fn close(self) -> Result<(), Box<dyn Error + Send + Sync>> {
        let search = self.search_db.close();
        let removal = self.search_dir.close();
        let app = self.app_db.close();
        search?;
        removal?;
        app?;
        Ok(())
    }
}

fn root_rank(registry: &RootRegistry, root: &RootName) -> i32 {
    registry
        .rank(root)
        .map_or(-1, |rank| i32::try_from(rank).unwrap_or(i32::MAX))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn render(view: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
    Box::new(PulldownRenderer::new(view))
}

struct CheckpointPublication(Arc<dyn PageCheckpointRepository>);

impl PublicationListener for CheckpointPublication {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(self.0.replace_from(snapshot, retired)?)
    }
}

struct SearchPublication(Arc<SearchIndexer>);

impl PublicationListener for SearchPublication {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        _retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(self.0.sync(snapshot)?)
    }
}

type FixtureResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// File-backed two-root graph for retirement recovery, restart, carry, and builder ordering.
///
/// Both databases keep their paths across reopen so a fresh graph exercises the same on-disk
/// recovery state. The checkpoint listener precedes search as in the server, and the retirement
/// recorder is separate so a failed search delivery cannot hide what the builder retired.
pub struct SearchRetirementWorld {
    state: Option<SearchRetirementState>,
    dirs: Option<[TempDir; 3]>,
    closed: bool,
    data_dir: PathBuf,
    main_dir: PathBuf,
    handbook_dir: PathBuf,
    app_database_path: PathBuf,
    search_database_path: PathBuf,
    handbook: RootName,
    /// Seeded docs identity used in retirement scenarios.
    pub victim_id: PageId,
    /// Seeded docs identity used for surviving-page updates.
    pub main_anchor_id: PageId,
    /// Seeded handbook identity used as a surviving anchor.
    pub handbook_anchor_id: PageId,
    /// Seeded handbook identity used in retirement scenarios.
    pub handbook_victim_id: PageId,
    /// Seeded handbook identity used to check that unrelated state is preserved.
    pub handbook_control_id: PageId,
    selected_root_names: IndexSet<RootName>,
    scanned_roots: Arc<Mutex<Vec<RootName>>>,
    publications: Arc<Mutex<Vec<SearchRetirementPublication>>>,
    search_publication_fault: Arc<Mutex<SearchPublicationFault>>,
    renderer_fault: Arc<Mutex<RendererFault>>,
    provider_observations: Arc<Mutex<SearchProviderObservations>>,
    whole_retirement_reads: Arc<AtomicI32>,
    point_retirement_reads: Arc<AtomicI32>,
    point_query_failure: Arc<AtomicBool>,
    next_retirement_query_gate: Arc<Mutex<Option<Arc<RetirementQueryGate>>>>,
}

impl fmt::Debug for SearchRetirementWorld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchRetirementWorld")
            .field("data_dir", &self.data_dir)
            .field("selected_root_names", &self.selected_root_names)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

/// A fixture lifecycle or root-selection refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchRetirementWorldError {
    Closed,
    StoresClosed,
    ConfigMissingDocs,
    ReopenMissingDocs,
    /// A fault count must be nonnegative.
    NegativeFaultCount(i32),
}

impl fmt::Display for SearchRetirementWorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "world is closed",
            Self::StoresClosed => "world stores are already closed",
            Self::ConfigMissingDocs => "the explicit fixture config must retain the docs root",
            Self::ReopenMissingDocs => "the selected fixture graph must retain the docs root",
            Self::NegativeFaultCount(count) => {
                return write!(f, "fault count must be nonnegative (got {count})");
            }
        })
    }
}

impl Error for SearchRetirementWorldError {}

/// A failed precondition or release wait in a search retirement race fixture.
#[derive(Debug)]
pub enum SearchRetirementRaceError {
    MissingBinding,
    UnexpectedRetirementSet(IndexSet<RootedPageId>),
    VictimStillPublished,
    MissingStaleSearchRow,
    QueryGateReleaseTimeout,
}

impl fmt::Display for SearchRetirementRaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingBinding => "page binding is missing for retirement",
            Self::UnexpectedRetirementSet(applied) => {
                return write!(
                    f,
                    "unexpected retirement set (expected only the victim, got {applied:?})"
                );
            }
            Self::VictimStillPublished => "retired victim is still published",
            Self::MissingStaleSearchRow => "retired victim's search row is missing",
            Self::QueryGateReleaseTimeout => "timed out waiting for retirement query gate release",
        })
    }
}

impl Error for SearchRetirementRaceError {}

/// A completed publication-listener operation, recorded in delivery order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchRetirementPublication {
    Checkpoint,
    Search,
    Retirements(IndexSet<RootedPageId>),
}

/// Durable application state kept independently of derived search rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRetirementApplicationMetadata {
    pub retired: IndexSet<RootedPageId>,
    pub retired_bindings: Vec<RetiredBinding>,
    pub bindings: Vec<IdBinding>,
    pub checkpoints: IndexMap<RootedPageId, Option<TreePath>>,
    pub dirty_pages: Vec<DirtyPage>,
    pub observations: IndexMap<RootName, ObservationId>,
    pub binding_epochs: IndexMap<RootName, BindingEpoch>,
}

impl SearchRetirementWorld {
    /// Seeds the disposable content trees and opens empty app and search databases.
    pub fn new() -> FixtureResult<Self> {
        let mut temp = tempfile::Builder::new();
        // The JVM temp-directory API requests owner-only permissions on POSIX filesystems.
        #[cfg(unix)]
        temp.permissions(std::fs::Permissions::from_mode(0o700));
        let data = temp.prefix("plainbase-search-retirement-data").tempdir()?;
        let main = temp.prefix("plainbase-search-retirement-main").tempdir()?;
        let handbook_dir = temp
            .prefix("plainbase-search-retirement-handbook")
            .tempdir()?;
        let handbook = RootName::require("handbook")?;
        let mut world = Self {
            state: None,
            closed: false,
            data_dir: data.path().to_owned(),
            main_dir: main.path().to_owned(),
            handbook_dir: handbook_dir.path().to_owned(),
            app_database_path: data.path().join("plainbase.db"),
            search_database_path: data.path().join("search.db"),
            dirs: Some([main, handbook_dir, data]),
            selected_root_names: IndexSet::from([RootName::PRIMARY, handbook.clone()]),
            handbook,
            victim_id: PageId::require("01900000-0000-7000-8000-000000000101")?,
            main_anchor_id: PageId::require("01900000-0000-7000-8000-000000000102")?,
            handbook_anchor_id: PageId::require("01900000-0000-7000-8000-000000000103")?,
            handbook_victim_id: PageId::require("01900000-0000-7000-8000-000000000104")?,
            handbook_control_id: PageId::require("01900000-0000-7000-8000-000000000105")?,
            scanned_roots: Arc::default(),
            publications: Arc::default(),
            search_publication_fault: Arc::default(),
            renderer_fault: Arc::default(),
            provider_observations: Arc::default(),
            whole_retirement_reads: Arc::default(),
            point_retirement_reads: Arc::default(),
            point_query_failure: Arc::default(),
            next_retirement_query_gate: Arc::default(),
        };
        world.seed_corpus()?;
        world.state = Some(world.open_state()?);
        Ok(world)
    }

    /// The isolated directory holding both SQLite databases.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The docs content tree.
    pub fn main_dir(&self) -> &Path {
        &self.main_dir
    }

    /// The handbook content tree, even if it is excluded from the open graph.
    pub fn handbook_dir(&self) -> &Path {
        &self.handbook_dir
    }

    /// The fixed name of the second root.
    pub fn handbook(&self) -> &RootName {
        &self.handbook
    }

    /// The stable path of the application database.
    pub fn app_database_path(&self) -> &Path {
        &self.app_database_path
    }

    /// The stable path of the FTS5 database.
    pub fn search_database_path(&self) -> &Path {
        &self.search_database_path
    }

    /// File that an absence scenario can remove from docs.
    pub fn victim_path(&self) -> PathBuf {
        self.main_dir.join("victim.md")
    }

    /// Docs anchor that survives a victim retirement.
    pub fn main_anchor_path(&self) -> PathBuf {
        self.main_dir.join("docs-anchor.md")
    }

    /// Docs anchor used to exercise rendering during a rebuild.
    pub fn docs_render_trigger_path(&self) -> PathBuf {
        self.main_anchor_path()
    }

    /// File that an absence scenario can remove from handbook.
    pub fn handbook_victim_path(&self) -> PathBuf {
        self.handbook_dir.join("victim.md")
    }

    /// Handbook control page that survives a victim retirement.
    pub fn handbook_control_path(&self) -> PathBuf {
        self.handbook_dir.join("control.md")
    }

    /// The current graph's builder, with an empty snapshot immediately after reopen.
    pub fn builder(&self) -> Result<&Arc<IndexBuilder>, SearchRetirementWorldError> {
        Ok(&self.state()?.builder)
    }

    /// The current graph's durable identity repository.
    pub fn id_map(&self) -> Result<&Arc<SqlDelightIdMapRepository>, SearchRetirementWorldError> {
        Ok(&self.state()?.id_map)
    }

    /// The current graph's FTS5 provider with its fault injection controls.
    pub fn provider(&self) -> Result<&Arc<FaultingSearchProvider>, SearchRetirementWorldError> {
        Ok(&self.state()?.provider)
    }

    /// Completed checkpoint, search and retirement deliveries in order.
    pub fn publication_events(&self) -> Vec<SearchRetirementPublication> {
        lock(&self.publications).clone()
    }

    /// Arms failures before the search publication listener reaches the search indexer.
    pub fn fail_next_search_publications(
        &self,
        count: i32,
    ) -> Result<(), SearchRetirementWorldError> {
        if count < 0 {
            return Err(SearchRetirementWorldError::NegativeFaultCount(count));
        }
        lock(&self.search_publication_fault).remaining = count;
        Ok(())
    }

    /// The number of deliveries attempted by the search publication listener.
    pub fn search_publication_invocation_count(&self) -> i32 {
        lock(&self.search_publication_fault).calls
    }

    /// The number of failures injected before the search indexer ran.
    pub fn search_publication_failure_count(&self) -> i32 {
        lock(&self.search_publication_fault).failures
    }

    /// The number of search publication failures still armed.
    pub fn search_publication_failures_remaining(&self) -> i32 {
        lock(&self.search_publication_fault).remaining
    }

    /// Arms a failure before the next delete through the current provider.
    pub fn fail_next_delete(&self) -> Result<(), SearchRetirementWorldError> {
        self.provider()?.fail_next_delete();
        Ok(())
    }

    /// The number of delete failures injected before FTS5 ran.
    pub fn delete_failure_count(&self) -> i32 {
        lock(&self.provider_observations).delete_failures
    }

    /// The SQLite failures that escaped delegated FTS5 deletes, in delivery order.
    pub fn delegated_delete_exceptions(&self) -> Vec<DelegatedDeleteFailure> {
        lock(&self.provider_observations)
            .delegated_delete_failures
            .clone()
    }

    /// Arms one renderer panic for a docs file path. `None` selects the docs render trigger.
    /// Refuses paths outside the docs root. A refused call leaves any earlier arming in place.
    pub fn fail_next_render(&self, path: Option<&Path>) -> FixtureResult<()> {
        let trigger = self.docs_render_trigger_path();
        let relative = path.unwrap_or(&trigger).strip_prefix(&self.main_dir)?;
        let relative = relative.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "renderer fault path must be UTF-8",
            )
        })?;
        let path = TreePath::require(&relative.replace(std::path::MAIN_SEPARATOR, "/"))?;
        lock(&self.renderer_fault).path = Some(path);
        Ok(())
    }

    /// The number of panics injected by the renderer.
    pub fn renderer_failure_count(&self) -> i32 {
        lock(&self.renderer_fault).failures
    }

    /// Arms a failure before the next point retirement lookup reaches the identity repository.
    pub fn fail_next_point_query(&self) {
        self.point_query_failure.store(true, Ordering::Relaxed);
    }

    /// Applies an operator proof with the same stamp-before-binding order as admin force-retire.
    pub fn retire(&self, root: &RootName, id: PageId) -> FixtureResult<IndexSet<RootedPageId>> {
        let state = self.state()?;
        // Capture stamps first so a stale binding read cannot be paired with a newer epoch.
        let observation = state.retirements.observation(root)?;
        let binding_epoch = state.retirements.binding_epoch(root)?;
        let binding = state
            .id_map
            .binding_in_root(root, id)?
            .ok_or(SearchRetirementRaceError::MissingBinding)?;
        let proof = AbsenceProof::accepted(
            root.clone(),
            AcceptedSource::Operator,
            observation,
            binding_epoch,
            IndexSet::from([BindingRef {
                path: binding.path.path,
                id,
            }]),
        )?;
        Ok(state
            .retirements
            .apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?)
    }

    /// Leaves the victim retired and out of the published holder, with its old FTS row intact.
    pub fn establish_retired_victim_with_stale_search(
        &self,
    ) -> FixtureResult<IndexSet<RootedPageId>> {
        std::fs::remove_file(self.victim_path())?;
        let victim = RootedPageId {
            root: RootName::PRIMARY,
            id: self.victim_id,
        };
        let applied = self.retire(&victim.root, victim.id)?;
        if applied.len() != 1 || !applied.contains(&victim) {
            return Err(SearchRetirementRaceError::UnexpectedRetirementSet(applied).into());
        }
        self.fail_next_delete()?;
        let builder = self.builder()?;
        builder.rebuild()?;
        if builder.current().page_at(&victim).is_some() {
            return Err(SearchRetirementRaceError::VictimStillPublished.into());
        }
        if !self.provider()?.indexed_state()?.contains_key(&victim) {
            return Err(SearchRetirementRaceError::MissingStaleSearchRow.into());
        }
        Ok(applied)
    }

    /// Pauses the next whole retirement query after it has read and released the app database.
    pub fn arm_retirement_query_gate(&self) -> Arc<RetirementQueryGate> {
        let gate = Arc::new(RetirementQueryGate::default());
        *lock(&self.next_retirement_query_gate) = Some(gate.clone());
        gate
    }

    /// Clears race event logs, retirement read counts, and provider index observations and faults.
    pub fn reset_race_observability(&self) -> Result<(), SearchRetirementWorldError> {
        let provider = self.provider()?;
        lock(&self.provider_observations).events.clear();
        self.whole_retirement_reads.store(0, Ordering::Relaxed);
        self.point_retirement_reads.store(0, Ordering::Relaxed);
        provider.reset_observability();
        lock(&self.provider_observations)
            .delegated_delete_failures
            .clear();
        Ok(())
    }

    /// A snapshot of provider events in the order they were recorded.
    pub fn provider_events_snapshot(&self) -> Vec<&'static str> {
        lock(&self.provider_observations).events.clone()
    }

    /// Enables or disables recording of monitor events on the current provider.
    pub fn set_record_monitor_events(
        &self,
        enabled: bool,
    ) -> Result<(), SearchRetirementWorldError> {
        lock(&self.provider()?.fault).record_monitor_events = enabled;
        Ok(())
    }

    /// Pauses the next provider rebuild at entry and starts recording provider ordering events.
    pub fn arm_next_rebuild_gate(&self) -> Result<Arc<RebuildGate>, SearchRetirementWorldError> {
        let gate = Arc::new(RebuildGate::default());
        let mut fault = lock(&self.provider()?.fault);
        fault.next_rebuild_gate = Some(gate.clone());
        fault.record_monitor_events = true;
        Ok(gate)
    }

    /// A snapshot of retirements reported by each publication, including empty sets.
    pub fn publication_retirements(&self) -> Vec<IndexSet<RootedPageId>> {
        lock(&self.publications)
            .iter()
            .filter_map(|event| match event {
                SearchRetirementPublication::Retirements(retired) => Some(retired.clone()),
                _ => None,
            })
            .collect()
    }

    /// The current graph's root availability holder.
    pub fn availability(&self) -> Result<&RootAvailability, SearchRetirementWorldError> {
        Ok(&self.state()?.availability)
    }

    /// The current graph's durable page checkpoint repository.
    pub fn checkpoints(
        &self,
    ) -> Result<&SqlDelightPageCheckpointRepository, SearchRetirementWorldError> {
        Ok(&self.state()?.checkpoints)
    }

    /// The current graph's durable write-ahead journal.
    pub fn dirty_pages(
        &self,
    ) -> Result<&SqlDelightDirtyPageRepository, SearchRetirementWorldError> {
        Ok(&self.state()?.dirty_pages)
    }

    /// The number of whole-set retirement reads made on behalf of search.
    pub fn whole_retirement_read_count(&self) -> i32 {
        self.whole_retirement_reads.load(Ordering::Relaxed)
    }

    /// The number of point retirement reads made on behalf of search.
    pub fn point_retirement_read_count(&self) -> i32 {
        self.point_retirement_reads.load(Ordering::Relaxed)
    }

    /// A snapshot of attempted scans in invocation order.
    pub fn scanned_roots_snapshot(&self) -> Vec<RootName> {
        lock(&self.scanned_roots).clone()
    }

    /// The roots for which the current graph has sources.
    pub fn source_roots(&self) -> Result<&IndexSet<RootName>, SearchRetirementWorldError> {
        Ok(&self.state()?.source_roots)
    }

    /// Declares the selected local roots observed so a scan can establish retirement authority.
    pub fn observe_roots(&self) -> FixtureResult<()> {
        let state = self.state()?;
        for root in &self.selected_root_names {
            state.epochs.observing(root)?;
        }
        Ok(())
    }

    /// Clears the scan log before observing another pass.
    pub fn reset_scan_observability(&self) {
        lock(&self.scanned_roots).clear();
    }

    /// Borrows the current search database's serialized writer.
    pub fn with_search_writer<T>(
        &self,
        block: impl FnOnce(&Connection) -> FixtureResult<T>,
    ) -> FixtureResult<T> {
        self.state()?.search_db.write(block)
    }

    /// Reads durable app metadata independently of the in-memory index or the derived search database.
    pub fn application_metadata(&self) -> FixtureResult<SearchRetirementApplicationMetadata> {
        let state = self.state()?;
        Ok(SearchRetirementApplicationMetadata {
            retired: state.id_map.retired_unbound_ids()?,
            retired_bindings: state.id_map.retired_bindings()?,
            bindings: state.id_map.bindings()?,
            checkpoints: state.checkpoints.load(),
            dirty_pages: state.dirty_pages.all()?,
            observations: state.retirements.observations()?,
            // Keep both fixture roots in registry order even when the current graph omits handbook.
            binding_epochs: IndexMap::from([
                (
                    RootName::PRIMARY,
                    state.retirements.binding_epoch(&RootName::PRIMARY)?,
                ),
                (
                    self.handbook.clone(),
                    state.retirements.binding_epoch(&self.handbook)?,
                ),
            ]),
        })
    }

    /// Builds the production write path over the same stores and repositories as the current builder.
    pub fn pipeline(
        &self,
        history_hook: Option<Arc<dyn WriteHistoryHook>>,
    ) -> Result<WritePipeline, SearchRetirementWorldError> {
        let state = self.state()?;
        let stores = state.stores.clone();
        Ok(WritePipeline::new(WritePipelinePorts {
            stores: Arc::new(move |root| {
                stores
                    .get(root)
                    .cloned()
                    .ok_or_else(|| MissingRootStore(root.clone()))
            }),
            index_builder: state.builder.clone(),
            citations: CitationFactory,
            frontmatter_parser: state.frontmatter_parser.clone(),
            dirty_pages: state.dirty_pages.clone(),
            id_map: state.id_map.clone(),
            alias_registry: state.aliases.clone(),
            availability: state.availability.clone(),
            history_hook: history_hook.unwrap_or_else(|| Arc::new(NoRetirementWriteHistory)),
            policies: state.policies.clone(),
            monitor: Arc::default(),
        }))
    }

    /// Builds the exact frontmatter and body bytes used by the fixture.
    pub fn page_bytes(&self, id: PageId, title: &str, body: &str) -> Vec<u8> {
        Self::page(id, title, body).into_bytes()
    }

    /// Explicit command configuration matching the selected graph in deterministic registry order.
    /// With no override, reuse the root selection of the most recent open.
    pub fn command_config(
        &self,
        roots: Option<&IndexSet<RootName>>,
    ) -> FixtureResult<PlainbaseConfig> {
        let roots = roots.unwrap_or(&self.selected_root_names);
        if !roots.contains(&RootName::PRIMARY) {
            return Err(SearchRetirementWorldError::ConfigMissingDocs.into());
        }
        let mut config = PlainbaseConfig::new(
            self.main_dir.clone(),
            self.data_dir.clone(),
            "127.0.0.1".to_owned(),
            0,
        );
        let list = [
            local_root(RootName::PRIMARY.value(), &self.main_dir, true)?,
            local_root(self.handbook.value(), &self.handbook_dir, true)?,
        ]
        .into_iter()
        .filter(|root| roots.contains(&root.name))
        .collect();
        config.roots = Arc::new(RootsConfig::of(
            list,
            RootsOrigin::Explicit,
            true,
            IndexSet::new(),
        )?);
        Ok(config)
    }

    /// Stops the stores for an offline command, runs the callback with the world, and
    /// reconstructs the graph only on callback success.
    pub fn with_stores_closed<T>(
        &mut self,
        block: impl FnOnce(&Self) -> FixtureResult<T>,
    ) -> FixtureResult<T> {
        self.state()?;
        self.close_state()?;
        let result = block(self)?;
        self.state = Some(self.open_state()?);
        Ok(result)
    }

    /// Hashes the supplied bytes with the same citation factory as the builder and write pipeline.
    pub fn content_hash(&self, bytes: &[u8]) -> String {
        CitationFactory.content_hash(bytes)
    }

    /// Changes the surviving docs page after a missed search update.
    pub fn update_main_anchor(&self) -> io::Result<()> {
        let bytes = self.page_bytes(
            self.main_anchor_id,
            "Docs anchor",
            "anchor term changed after the lost retirement delivery.",
        );
        // An anchor edit must fail if the content root has disappeared.
        let mut file = File::create(self.main_anchor_path())?;
        let written = file.write_all(&bytes);
        written.and(close_file(file))
    }

    /// Closes both stores and opens a fresh graph on the same files, optionally changing the root selection.
    pub fn reopen(&mut self, roots: Option<&IndexSet<RootName>>) -> FixtureResult<()> {
        if self.closed {
            return Err(SearchRetirementWorldError::Closed.into());
        }
        if let Some(roots) = roots {
            if !roots.contains(&RootName::PRIMARY) {
                return Err(SearchRetirementWorldError::ReopenMissingDocs.into());
            }
            self.selected_root_names.clone_from(roots);
        }
        self.close_state()?;
        self.state = Some(self.open_state()?);
        Ok(())
    }

    /// Closes search before app state and removes the disposable trees. Repeated calls are harmless.
    pub fn close(&mut self) -> FixtureResult<()> {
        if !self.closed {
            self.closed = true;
            self.close_state()?;
            // The JVM fixture attempts each tree removal and ignores a false deletion result.
            if let Some(dirs) = self.dirs.take() {
                for dir in dirs {
                    let _ = dir.close();
                }
            }
        }
        Ok(())
    }

    fn state(&self) -> Result<&SearchRetirementState, SearchRetirementWorldError> {
        if self.closed {
            return Err(SearchRetirementWorldError::Closed);
        }
        self.state
            .as_ref()
            .ok_or(SearchRetirementWorldError::StoresClosed)
    }

    fn close_state(&mut self) -> FixtureResult<()> {
        if let Some(state) = self.state.take() {
            close_resources(Ok(()), [state.search_db.close(), state.app_db.close()])?;
        }
        Ok(())
    }

    fn seed_corpus(&self) -> io::Result<()> {
        write_page(
            &self.main_dir,
            "victim.md",
            &Self::page(self.victim_id, "Victim", "lost-delivery-victim-term"),
        )?;
        write_page(
            &self.main_dir,
            "docs-anchor.md",
            &Self::page(self.main_anchor_id, "Docs anchor", "main-anchor-term"),
        )?;
        write_page(
            &self.handbook_dir,
            "anchor.md",
            &Self::page(
                self.handbook_anchor_id,
                "Handbook anchor",
                "handbook-anchor-term",
            ),
        )?;
        write_page(
            &self.handbook_dir,
            "victim.md",
            &Self::page(
                self.handbook_victim_id,
                "Handbook victim",
                "handbook-victim-term",
            ),
        )?;
        write_page(
            &self.handbook_dir,
            "control.md",
            &Self::page(
                self.handbook_control_id,
                "Handbook control",
                "handbook-control-term",
            ),
        )
    }

    fn open_state(&self) -> FixtureResult<SearchRetirementState> {
        let app_db = Arc::new(DatabaseFactory::create_driver(&self.app_database_path)?);
        let mut search_db = None;
        let result = (|| {
            let search = Arc::new(SearchDb::new(&self.search_database_path)?);
            search_db = Some(search.clone());
            self.build_state(app_db.clone(), search)
        })();
        match result {
            Ok(state) => Ok(state),
            Err(primary) => close_resources(
                Err(primary),
                [
                    search_db.as_deref().map_or(Ok(()), SearchDb::close),
                    app_db.close(),
                ],
            ),
        }
    }

    fn build_state(
        &self,
        app_db: Arc<AppDb>,
        search_db: Arc<SearchDb>,
    ) -> FixtureResult<SearchRetirementState> {
        let config = self.command_config(None)?;
        let registry = RootRegistry::of(config.roots.list().to_vec())?;
        let id_map = Arc::new(SqlDelightIdMapRepository::new(app_db.clone()));
        let checkpoints = Arc::new(SqlDelightPageCheckpointRepository::new(app_db.clone()));
        let dirty_pages = Arc::new(SqlDelightDirtyPageRepository::new(app_db.clone()));
        let retirements = Arc::new(SqlDelightRetirementRepository::new(app_db.clone()));
        let aliases = Arc::new(UrlAliasRegistry::new(Arc::new(
            SqlDelightUrlAliasRepository::new(app_db.clone()),
        ))?);
        let epochs = Arc::new(ObservationEpoch::new(
            retirements.clone(),
            Arc::new(RootConvergence::new()),
        ));
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let mut stores: IndexMap<RootName, Arc<dyn ContentStore>> = IndexMap::new();
        let mut sources = Vec::new();
        for root in registry.roots() {
            let path = root
                .local_path()
                .ok_or_else(|| io::Error::other("Required value was null."))?;
            let store = Arc::new(ScanRecordingStore {
                delegate: LocalContentStore::new(path.to_owned())?
                    .with_root_name(root.name.clone()),
                root: root.name.clone(),
                scanned_roots: self.scanned_roots.clone(),
            });
            stores.insert(root.name.clone(), store.clone());
            sources.push(IndexBuilderSource::new(
                root.clone(),
                store,
                Arc::new(NoOpHistoryProvider),
            ));
        }
        let source_roots: IndexSet<_> = stores.keys().cloned().collect();
        let policies = allow_all_policies(source_roots.iter().cloned());

        let provider = Arc::new(FaultingSearchProvider {
            delegate: Fts5SearchProvider::new(search_db.clone()),
            fault: Mutex::default(),
            observations: self.provider_observations.clone(),
        });
        let whole_id_map = id_map.clone();
        let next_retirement_query_gate = self.next_retirement_query_gate.clone();
        let point_id_map = id_map.clone();
        let whole_reads = self.whole_retirement_reads.clone();
        let point_reads = self.point_retirement_reads.clone();
        let point_failure = self.point_query_failure.clone();
        let indexer = Arc::new(SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            move || {
                whole_reads.fetch_add(1, Ordering::Relaxed);
                // Finish the read before parking so a concurrent writer can change the binding.
                let retired = whole_id_map.retired_unbound_ids()?;
                let gate = lock(&next_retirement_query_gate).take();
                if let Some(gate) = gate {
                    gate.captured.get_or_init(|| retired.clone());
                    gate.entered.signal();
                    gate.await_release()?;
                    gate.completed.signal();
                }
                Ok(retired)
            },
            move |rooted| {
                point_reads.fetch_add(1, Ordering::Relaxed);
                if point_failure.swap(false, Ordering::Relaxed) {
                    return Err(StoreError::new(
                        "point retirement query unavailable for targeted RED oracle",
                    ));
                }
                point_id_map.is_retired_unbound(rooted)
            },
            policies.clone(),
        ));

        let frontmatter_parser = Arc::new(FrontmatterReader);
        let listeners: Vec<Arc<dyn PublicationListener>> = vec![
            Arc::new(ObservedPublication {
                delegate: CheckpointPublication(checkpoints.clone()),
                event: SearchRetirementPublication::Checkpoint,
                events: self.publications.clone(),
            }),
            Arc::new(ObservedPublication {
                delegate: FaultingSearchPublication {
                    delegate: SearchPublication(indexer.clone()),
                    fault: self.search_publication_fault.clone(),
                },
                event: SearchRetirementPublication::Search,
                events: self.publications.clone(),
            }),
            Arc::new(RetirementPublication(self.publications.clone())),
        ];
        let renderer_fault = self.renderer_fault.clone();
        let builder = Arc::new(IndexBuilder::new(
            sources,
            &|root| root_rank(&registry, root),
            IndexBuilderPorts {
                frontmatter_parser: frontmatter_parser.clone(),
                renderer_factory: Arc::new(move |view| {
                    Box::new(FaultingRenderer {
                        delegate: PulldownRenderer::new(view),
                        fault: renderer_fault.clone(),
                    })
                }),
                identity: Arc::new(PageIdentityService::new(Arc::new(SearchRetirementIds(
                    AtomicU32::new(1),
                )))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: id_map.clone(),
                alias_registry: aliases.clone(),
                checkpoint: checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: source_roots.iter().cloned().collect(),
                listeners,
                page_listeners: Vec::new(),
                search_indexer: Some(indexer),
                availability: availability.clone(),
                retirements: retirements.clone(),
                limbo: Arc::new(RootLimbo::default()),
                epochs: epochs.clone(),
                bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
                policies: policies.clone(),
            },
        )?);
        Ok(SearchRetirementState {
            app_db,
            search_db,
            id_map,
            checkpoints,
            dirty_pages,
            retirements,
            aliases,
            frontmatter_parser,
            epochs,
            availability,
            stores,
            source_roots,
            policies,
            provider,
            builder,
        })
    }

    fn page(id: PageId, title: &str, body: &str) -> String {
        format!("---\nid: {id}\ntitle: {title}\n---\n\n# {title}\n\n{body}\n")
    }
}

impl Drop for SearchRetirementWorld {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[derive(Default)]
struct RendererFault {
    path: Option<TreePath>,
    failures: i32,
}

// Rendering cannot return an error, so this fixture simulates an unexpected renderer failure with a panic.
struct FaultingRenderer<'view> {
    delegate: PulldownRenderer<'view>,
    fault: Arc<Mutex<RendererFault>>,
}

impl MarkdownRenderer for FaultingRenderer<'_> {
    fn render(&self, source_path: &TreePath, source: &[u8]) -> RenderedPage {
        let mut fault = lock(&self.fault);
        if fault.path.as_ref() == Some(source_path) {
            fault.path = None;
            fault.failures += 1;
            // Release the fault lock before unwinding to the rebuild's callers, which contain the panic.
            drop(fault);
            panic!("renderer unavailable for RED oracle at {source_path}");
        }
        drop(fault);
        self.delegate.render(source_path, source)
    }

    fn render_fragment(&self, source_path: &TreePath, markdown: &str) -> String {
        self.delegate.render_fragment(source_path, markdown)
    }
}

struct SearchRetirementState {
    app_db: Arc<AppDb>,
    search_db: Arc<SearchDb>,
    id_map: Arc<SqlDelightIdMapRepository>,
    checkpoints: Arc<SqlDelightPageCheckpointRepository>,
    dirty_pages: Arc<SqlDelightDirtyPageRepository>,
    retirements: Arc<SqlDelightRetirementRepository>,
    aliases: Arc<UrlAliasRegistry>,
    frontmatter_parser: Arc<FrontmatterReader>,
    epochs: Arc<ObservationEpoch>,
    availability: Arc<RootAvailability>,
    stores: IndexMap<RootName, Arc<dyn ContentStore>>,
    source_roots: IndexSet<RootName>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    provider: Arc<FaultingSearchProvider>,
    builder: Arc<IndexBuilder>,
}

/// A one-shot gate at provider entry for observing the builder's serialized ordering.
#[derive(Debug, Default)]
pub struct RebuildGate {
    entered: GateSignal,
    release: GateSignal,
    completed: GateSignal,
}

impl RebuildGate {
    /// Waits for the builder to reach the provider before starting its FTS5 swap.
    #[must_use]
    pub fn wait_until_entered(&self, timeout: Duration) -> bool {
        self.entered.wait(timeout)
    }

    /// Lets the provider start the FTS5 swap.
    pub fn release(&self) {
        self.release.signal();
    }

    /// Waits for a successful FTS5 swap and its completion event.
    #[must_use]
    pub fn wait_until_completed(&self, timeout: Duration) -> bool {
        self.completed.wait(timeout)
    }

    /// Waits up to ten seconds for the controller to release the provider.
    pub fn await_release(&self) -> Result<(), StoreError> {
        if !self.release.wait(Duration::from_secs(10)) {
            return Err(StoreError::new(
                "timed out waiting for rebuild gate release",
            ));
        }
        Ok(())
    }
}

/// A one-shot gate for a fully materialized retirement set after the database read has ended.
#[derive(Debug, Default)]
pub struct RetirementQueryGate {
    entered: GateSignal,
    release: GateSignal,
    completed: GateSignal,
    captured: OnceLock<IndexSet<RootedPageId>>,
}

impl RetirementQueryGate {
    /// Waits for the whole retirement read to park with its captured set.
    #[must_use]
    pub fn wait_until_entered(&self, timeout: Duration) -> bool {
        self.entered.wait(timeout)
    }

    /// The ordered retirement set, once the query has captured it.
    pub fn captured(&self) -> Option<&IndexSet<RootedPageId>> {
        self.captured.get()
    }

    /// Lets the query return its captured set to the indexer.
    pub fn release(&self) {
        self.release.signal();
    }

    /// Waits until the query has passed the gate.
    #[must_use]
    pub fn wait_until_completed(&self, timeout: Duration) -> bool {
        self.completed.wait(timeout)
    }

    /// Waits up to ten seconds for the controller to release the query.
    pub fn await_release(&self) -> Result<(), StoreError> {
        if !self.release.wait(Duration::from_secs(10)) {
            let timeout = SearchRetirementRaceError::QueryGateReleaseTimeout;
            return Err(StoreError::caused_by(timeout.to_string(), timeout));
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct GateSignal {
    open: Mutex<bool>,
    changed: Condvar,
}

impl GateSignal {
    fn signal(&self) {
        *lock(&self.open) = true;
        self.changed.notify_all();
    }

    fn wait(&self, timeout: Duration) -> bool {
        // Wait on the predicate through spurious wakes. Nothing in the Rust server interrupts threads.
        let (open, _) = self
            .changed
            .wait_timeout_while(lock(&self.open), timeout, |open| !*open)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *open
    }
}

/// A recorded SQLite delete failure. The original error and its sources still go back to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegatedDeleteFailure {
    /// The delegated error's message.
    pub message: String,
    /// SQLite's extended result code, when the driver returned one.
    pub extended_code: Option<i32>,
}

#[derive(Default)]
struct SearchProviderObservations {
    delete_failures: i32,
    delegated_delete_failures: Vec<DelegatedDeleteFailure>,
    events: Vec<&'static str>,
}

#[derive(Default)]
struct SearchProviderFaults {
    fail_next_delete: bool,
    index_failures_remaining: i32,
    index_calls: i32,
    next_rebuild_gate: Option<Arc<RebuildGate>>,
    record_monitor_events: bool,
}

/// Decorates the real FTS5 provider so recovery tests can observe delivery failures and builder ordering.
pub struct FaultingSearchProvider {
    delegate: Fts5SearchProvider,
    fault: Mutex<SearchProviderFaults>,
    observations: Arc<Mutex<SearchProviderObservations>>,
}

impl fmt::Debug for FaultingSearchProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FaultingSearchProvider")
            .finish_non_exhaustive()
    }
}

impl FaultingSearchProvider {
    /// Arms the next delete to fail before the engine runs.
    pub fn fail_next_delete(&self) {
        lock(&self.fault).fail_next_delete = true;
    }

    /// Arms the requested number of index failures before the engine runs.
    pub fn fail_next_indexes(&self, count: i32) -> Result<(), SearchRetirementWorldError> {
        if count < 0 {
            return Err(SearchRetirementWorldError::NegativeFaultCount(count));
        }
        lock(&self.fault).index_failures_remaining = count;
        Ok(())
    }

    /// The number of index calls, including injected failures.
    pub fn index_calls(&self) -> i32 {
        lock(&self.fault).index_calls
    }

    /// The number of index failures still armed.
    pub fn index_failures_remaining(&self) -> i32 {
        lock(&self.fault).index_failures_remaining
    }

    /// Resets index counts and pending index failures for another ordering observation.
    pub fn reset_observability(&self) {
        let mut fault = lock(&self.fault);
        fault.index_calls = 0;
        fault.index_failures_remaining = 0;
    }

    fn record_event(&self, event: &'static str) {
        if lock(&self.fault).record_monitor_events {
            lock(&self.observations).events.push(event);
        }
    }
}

impl SearchProvider for FaultingSearchProvider {
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        {
            let mut fault = lock(&self.fault);
            fault.index_calls += 1;
            let mut observations = lock(&self.observations);
            if fault.record_monitor_events {
                observations.events.push("index-attempt");
            }
            if fault.index_failures_remaining > 0 {
                fault.index_failures_remaining -= 1;
                if fault.record_monitor_events {
                    observations.events.push("index-failure");
                }
                return Err(StoreError::new(
                    "search index unavailable for race recovery oracle",
                ));
            }
        }
        self.delegate.index(pages)?;
        self.record_event("creator-index");
        Ok(())
    }

    fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError> {
        if std::mem::take(&mut lock(&self.fault).fail_next_delete) {
            let mut observations = lock(&self.observations);
            observations.delete_failures += 1;
            return Err(StoreError::new("search delete unavailable for RED oracle"));
        }
        self.delegate.delete(ids).inspect_err(|failure| {
            // Only database-driver errors count as delegated delete failures, as with the JVM's SQL catch.
            let sqlite = std::iter::successors(failure.source(), |&source| source.source())
                .find_map(|source| source.downcast_ref::<rusqlite::Error>());
            if let Some(sqlite) = sqlite {
                lock(&self.observations)
                    .delegated_delete_failures
                    .push(DelegatedDeleteFailure {
                        message: failure.to_string(),
                        extended_code: sqlite.sqlite_error().map(|error| error.extended_code),
                    });
            }
        })
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchResults, StoreError> {
        self.delegate.search(query)
    }

    fn rebuild(
        &self,
        pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        retired: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        // Release the fault lock before waiting so concurrent provider index and delete calls,
        // fault arming, and reads of the index fault counters can proceed.
        let gate = lock(&self.fault).next_rebuild_gate.take();
        if let Some(gate) = &gate {
            gate.entered.signal();
            gate.await_release()?;
        }
        self.delegate.rebuild(pages, retired)?;
        self.record_event("old-swap-complete");
        if let Some(gate) = gate {
            gate.completed.signal();
        }
        Ok(())
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        self.delegate.indexed_state()
    }
}

struct SearchRetirementIds(AtomicU32);

impl IdProvider for SearchRetirementIds {
    fn next(&self) -> PageId {
        let counter = self.0.fetch_add(1, Ordering::Relaxed);
        // The fixture uses decimal counter digits as the UUID suffix. A u32 always fits in twelve digits.
        PageId::require(&format!("01900000-0000-7000-8000-{counter:012}"))
            .expect("the fixed prefix and twelve decimal digits form a UUID")
    }
}

struct NoRetirementWriteHistory;

impl WriteHistoryHook for NoRetirementWriteHistory {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Ok(None)
    }
}

struct ObservedPublication<P> {
    delegate: P,
    event: SearchRetirementPublication,
    events: Arc<Mutex<Vec<SearchRetirementPublication>>>,
}

#[derive(Default)]
struct SearchPublicationFault {
    calls: i32,
    failures: i32,
    remaining: i32,
}

struct FaultingSearchPublication {
    delegate: SearchPublication,
    fault: Arc<Mutex<SearchPublicationFault>>,
}

impl PublicationListener for FaultingSearchPublication {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> FixtureResult<()> {
        {
            let mut fault = lock(&self.fault);
            fault.calls += 1;
            if fault.remaining > 0 {
                fault.remaining -= 1;
                fault.failures += 1;
                return Err("search publication unavailable for RED oracle".into());
            }
        }
        self.delegate.published(snapshot, retired)
    }
}

impl<P: PublicationListener> PublicationListener for ObservedPublication<P> {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> FixtureResult<()> {
        self.delegate.published(snapshot, retired)?;
        lock(&self.events).push(self.event.clone());
        Ok(())
    }
}

struct RetirementPublication(Arc<Mutex<Vec<SearchRetirementPublication>>>);

impl PublicationListener for RetirementPublication {
    fn published(
        &self,
        _snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> FixtureResult<()> {
        lock(&self.0).push(SearchRetirementPublication::Retirements(retired.clone()));
        Ok(())
    }
}

struct ScanRecordingStore {
    delegate: LocalContentStore,
    root: RootName,
    scanned_roots: Arc<Mutex<Vec<RootName>>>,
}

impl ContentStore for ScanRecordingStore {
    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        lock(&self.scanned_roots).push(self.root.clone());
        self.delegate.scan()
    }

    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.delegate.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.delegate
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

/// A store open or close failure with additional failures from closing the remaining stores.
#[derive(Debug)]
pub struct SearchRetirementCleanupFailure {
    /// The original failure or the first failed close.
    pub primary: Box<dyn Error + Send + Sync>,
    /// Close failures in the order they occurred after the primary failure.
    pub suppressed: Vec<StoreError>,
}

impl fmt::Display for SearchRetirementCleanupFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.primary, f)
    }
}

impl Error for SearchRetirementCleanupFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.primary.as_ref())
    }
}

fn close_resources<T>(
    result: FixtureResult<T>,
    closes: [Result<(), StoreError>; 2],
) -> FixtureResult<T> {
    // Both closes have run in order. Keep the original failure, or the first close failure,
    // as the primary cause and retain any later failures alongside it.
    let mut failures = closes.into_iter().filter_map(Result::err);
    let primary = match result {
        Err(primary) => primary,
        Ok(value) => match failures.next() {
            Some(failure) => Box::new(failure),
            None => return Ok(value),
        },
    };
    let suppressed: Vec<_> = failures.collect();
    if suppressed.is_empty() {
        Err(primary)
    } else {
        Err(Box::new(SearchRetirementCleanupFailure {
            primary,
            suppressed,
        }))
    }
}
