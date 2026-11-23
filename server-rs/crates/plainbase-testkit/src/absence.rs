//! Absence and search retirement fixtures.

use std::cell::Cell;
use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{ContentPathPolicy, ContentStore};
use plainbase_domain::kt::SystemClock;
use plainbase_domain::page::{PageIndex, PageIndexView};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::repository::{
    IdMapRepository, NoTopology, PageCheckpointRepository, RetirementRepository, StoreError,
};
use plainbase_domain::root::{
    BindingLatch, BreakCause, ObservationEpoch, Root, RootAvailability, RootConvergence, RootLimbo,
    RootName, RootRegistry, RootedPageId, UnavailableCause,
};
use plainbase_domain::service::{
    CitationFactory, FrontmatterPatcher, IndexBuilder, IndexBuilderError, IndexBuilderPorts,
    IndexBuilderSource, PageIdentityService, PublicationListener, RootStoreError, SearchIndexer,
    SectionSplitter, UrlAliasRegistry, UuidV7IdProvider,
};
use plainbase_fs::{LocalContentStore, root_liveness_probe};
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, SqlDelightDirtyPageRepository, SqlDelightIdMapRepository,
    SqlDelightPageCheckpointRepository, SqlDelightRetirementRepository,
    SqlDelightUrlAliasRepository,
};
use tempfile::TempDir;

use crate::index::{allow_all_policies, local_root};

/// Per-builder overrides for tests that interpose on a durable read or proof application.
#[derive(Default)]
pub struct AbsenceBuilderOptions {
    pub id_map: Option<Arc<dyn IdMapRepository>>,
    pub retirements: Option<Arc<dyn RetirementRepository>>,
    pub policies: Option<IndexMap<RootName, Arc<ContentPathPolicy>>>,
    pub search_indexer: Option<Arc<SearchIndexer>>,
}

impl fmt::Debug for AbsenceBuilderOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbsenceBuilderOptions")
            .finish_non_exhaustive()
    }
}

/// Builders over the same app state and real search engine, with docs ranked before extra.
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
    main_dir: PathBuf,
    extra: Root,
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
        let extra = local_root("extra", extra_dir, true)?;
        let registry = RootRegistry::of(vec![local_root("docs", main_dir, true)?, extra.clone()])?;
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
            main_dir: main_dir.to_owned(),
            extra,
            registry,
            all_policies,
            alias_registry,
            observation,
            app_db,
            search_db,
            search_dir,
        })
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

        let root = self.extra.name.clone();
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
            .with_root_name(self.extra.name.clone())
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
        let main_store = LocalContentStore::new(self.main_dir.clone())?;
        // The default no-op history fails closed. It mints nothing and advances nothing.
        Ok(vec![
            IndexBuilderSource::new(
                self.registry.primary().clone(),
                Arc::new(main_store),
                Arc::new(NoOpHistoryProvider),
            ),
            IndexBuilderSource::new(
                self.extra.clone(),
                extra_store,
                Arc::new(NoOpHistoryProvider),
            ),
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
        IndexBuilder::new(
            sources,
            &|root| {
                self.registry
                    .rank(root)
                    .map_or(-1, |rank| i32::try_from(rank).unwrap_or(i32::MAX))
            },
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
                availability: self.availability.clone(),
                retirements: options
                    .retirements
                    .unwrap_or_else(|| self.retirements.clone()),
                limbo: self.limbo.clone(),
                epochs: self.epochs(),
                bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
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
