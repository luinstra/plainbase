//! Composition of service profiles and their resources.

use std::error::Error;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use indexmap::{IndexMap, IndexSet};
use plainbase_config::{AuthMode, ConfigValuePolicy, PlainbaseConfig, StorageBackend};
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::{ContentPathPolicy, ContentRead, TreePath};
use plainbase_domain::discussion::{DiscussionIndex, PageRef};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
    HistoryProviders, MissingHistoryProvider,
};
use plainbase_domain::page::{FrontmatterParser, PageIndex};
use plainbase_domain::principal::{
    PasswordHasher, SessionTokenMinter, SetupTokenMinter, TokenMinter, TokenSecretHasher,
};
use plainbase_domain::repository::{
    ApiTokenRepository, AuditRepository, DirtyPageRepository, IdMapRepository,
    PageCheckpointRepository, ProposalRepository, RoleRepository, SessionRepository,
    SetupTokenRepository, StoreError, TransactionRunner, UserRepository,
};
use plainbase_domain::root::{
    BindingLatch, BindingRef, ObservationEpoch, RootAvailability, RootBackend, RootConvergence,
    RootLimbo, RootName, RootRegistry, RootStores, RootedPageId, RootedPath, RowsAtStart,
    UnavailableCause,
};
use plainbase_domain::search::SearchProvider;
use plainbase_domain::service::{
    AbsenceClassifier, Alarm, AlarmAction, AnchorMatches, AnchorPrecompute, AnchorPrecomputePorts,
    ApiTokenService, CitationFactory, ContentWriteMonitor, DiscussionFacade, DiscussionFullReads,
    DiscussionPageResolver, DiscussionPublicationSignal, DiscussionReads,
    DiscussionReparseExecutor, DiscussionReparseExecutorPorts, DiscussionReparser,
    DiscussionSyncState, DiscussionWriter, DiscussionWriterPorts, IdProvider, LoginService,
    MissingRootStore, PageReindexListener, PageRootResolver, PageService, PolicyService,
    ProposalAuthorLabeler, ProposalIdProvider, ProposalService, PublicationListener, SearchIndexer,
    SearchService, SectionSplitter, ServiceError, SessionService, SetupService, SetupServicePorts,
    SyncedDiscussionIndex, UuidV7DiscussionIdProvider, UuidV7ProposalIdProvider, WriteHistoryHook,
    WritePipeline, WritePipelinePorts,
};
use plainbase_fs::{
    LocalContentStore, LocalDiscussionStore, LocalThemeStylesheets, absolute_normalized,
    root_liveness_probe,
};
use plainbase_git::{GitBundleDr, GitBundleDrPorts, GitExecutor, GitRepoLocks};
use plainbase_guard::{
    DiscussionReadProjection, GuardedAdminFacade, GuardedAdminFacadePorts, GuardedDiscussionFacade,
    GuardedDiscussionFacadePorts, IndexProposalBaseReader, ObservedIndexRuntime, ServingRuntime,
};
use plainbase_http::routes::{EmbeddedFrontend, embedded_theme_builtins};
use plainbase_http::{
    AuthServices, LoginRateLimiter, RouteParts, build_guarded_application, security_assembly,
    transport_settings,
};
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_lifecycle::{Closer, Phase, ServerResources};
use plainbase_objectstore::{ObjectContentStore, ObjectStoreBuildError, ObjectStoreClient};
use plainbase_protocol::DiscussionTransportFacade;
use plainbase_security::{
    ApiTokenMinter, Argon2PasswordHasher, ProxyCsrf, TokenHasher, dummy_password_hash,
};
use plainbase_store::app_db::{
    AppDb, DatabaseFactory, SqliteApiTokenRepository, SqliteAuditRepository,
    SqliteProposalRepository, SqliteRoleRepository, SqliteSessionRepository,
    SqliteSetupTokenRepository, SqliteUserRepository,
};
use plainbase_store::discussion::{
    DiscussionBoot, DiscussionBootError, DiscussionBootInputs, DiscussionDb, SqliteDiscussionRows,
};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_store::security::load_or_create_proxy_csrf_key;

use crate::runtime::{
    BootRootSignalsError, ContentRepositories, IndexRuntimeError, IndexRuntimeFactory,
    IndexRuntimeInputs, IndexSupport, ObservedIndexInputs, OpenObject, RootBootInputs,
    RootBootPreparationError, RootHistorySelection, RootStoreFactory, SourceObserver,
    deferred_repo_path,
};

type BoxError = Box<dyn Error + Send + Sync>;

/// The serving repositories and transaction runner over one run-owned app database.
pub struct RepositoryModule {
    database: Arc<AppDb>,
    content: OnceLock<ContentRepositories>,
    pub api_tokens: Arc<dyn ApiTokenRepository>,
    pub proposals: Arc<dyn ProposalRepository>,
    pub roles: Arc<dyn RoleRepository + Send + Sync>,
    pub audit: Arc<dyn AuditRepository>,
    pub users: Arc<dyn UserRepository + Send + Sync>,
    pub sessions: Arc<dyn SessionRepository + Send + Sync>,
    pub setup_tokens: Arc<dyn SetupTokenRepository + Send + Sync>,
    pub transactions: Arc<dyn TransactionRunner>,
}

impl fmt::Debug for RepositoryModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryModule").finish_non_exhaustive()
    }
}

impl RepositoryModule {
    pub fn database(&self) -> &Arc<AppDb> {
        &self.database
    }

    pub fn content_repositories(&self) -> &ContentRepositories {
        // Proofs, aliases, checkpoints, dirty marks and root bindings share the app database.
        // Opening it for credentials and other non-content work leaves this group untouched.
        self.content
            .get_or_init(|| ContentRepositories::new(Arc::clone(&self.database)))
    }
}

/// Opens app state with the run's opener and closer. Serving calls this after acquiring the DATA_DIR lock.
pub fn create_repository_module(
    config: &PlainbaseConfig,
    resources: &mut ServerResources,
    open_driver: impl FnOnce(&Path) -> Result<AppDb, StoreError>,
    close_driver: impl FnOnce(&AppDb) -> Result<(), StoreError> + Send + 'static,
) -> Result<RepositoryModule, StoreError> {
    let database = Arc::new(open_driver(&config.app_database_path())?);
    let owned = Arc::clone(&database);
    resources.own(
        Phase::AppDatabase,
        "app database",
        Closer::new(move || close_driver(&owned).map_err(Into::into)),
    );
    Ok(RepositoryModule {
        api_tokens: Arc::new(SqliteApiTokenRepository::new(Arc::clone(&database))),
        proposals: Arc::new(SqliteProposalRepository::new(Arc::clone(&database))),
        roles: Arc::new(SqliteRoleRepository::new(Arc::clone(&database))),
        audit: Arc::new(SqliteAuditRepository::new(Arc::clone(&database))),
        users: Arc::new(SqliteUserRepository::new(Arc::clone(&database))),
        sessions: Arc::new(SqliteSessionRepository::new(Arc::clone(&database))),
        setup_tokens: Arc::new(SqliteSetupTokenRepository::new(Arc::clone(&database))),
        transactions: database.clone(),
        database,
        content: OnceLock::new(),
    })
}

/// Opens and owns app state using the default SQLite driver.
pub fn repository_module(
    config: &PlainbaseConfig,
    resources: &mut ServerResources,
) -> Result<RepositoryModule, StoreError> {
    create_repository_module(
        config,
        resources,
        DatabaseFactory::create_driver,
        AppDb::close,
    )
}

/// The credential ports shared by the serving services.
pub struct SecurityModule {
    pub password_hasher: Arc<dyn PasswordHasher>,
    pub token_hasher: Arc<dyn TokenSecretHasher>,
    pub token_minter: Arc<dyn TokenMinter>,
    pub session_token_minter: Arc<dyn SessionTokenMinter>,
    pub setup_token_minter: Arc<dyn SetupTokenMinter>,
    pub api_token_service: Arc<ApiTokenService>,
}

impl fmt::Debug for SecurityModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecurityModule").finish_non_exhaustive()
    }
}

pub fn security_module(tokens: Arc<dyn ApiTokenRepository>) -> SecurityModule {
    let token_hasher: Arc<dyn TokenSecretHasher> = Arc::new(TokenHasher);
    let token_minter: Arc<dyn TokenMinter> = Arc::new(ApiTokenMinter::with_hasher(TokenHasher));
    SecurityModule {
        password_hasher: Arc::new(Argon2PasswordHasher::new()),
        session_token_minter: Arc::new(plainbase_security::SessionTokenMinter::with_hasher(
            TokenHasher,
        )),
        setup_token_minter: Arc::new(plainbase_security::SetupTokenMinter::with_hasher(
            TokenHasher,
        )),
        api_token_service: Arc::new(ApiTokenService::new(
            Arc::clone(&token_minter),
            Arc::clone(&token_hasher),
            tokens,
            Arc::new(SystemClock),
        )),
        token_hasher,
        token_minter,
    }
}

pub type ServingObjectStore = ObjectContentStore<dyn ObjectStoreClient>;
pub type ServingGitBundleDr = GitBundleDr<dyn ObjectStoreClient>;

/// Serving content over the registry, policies and stores prepared by boot.
#[derive(Debug)]
pub struct ContentModule {
    pub availability: Arc<RootAvailability>,
    pub convergence: Arc<RootConvergence>,
    pub limbo: Arc<RootLimbo>,
    pub epoch: Arc<ObservationEpoch>,
    pub binding_latch: Arc<BindingLatch>,
    pub stores: RootStores,
    pub object: Option<ObjectContent>,
}

/// The acquired store and its live hydrate input.
pub struct ObjectContent {
    pub store: Arc<ServingObjectStore>,
    dirty_pages: Arc<dyn DirtyPageRepository>,
}

impl fmt::Debug for ObjectContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectContent").finish_non_exhaustive()
    }
}

impl ObjectContent {
    pub fn dirty_paths(&self) -> Result<IndexSet<TreePath>, StoreError> {
        // OBJECT uses one synthesized primary, so every dirty row names a path in its mirror.
        Ok(self
            .dirty_pages
            .all()?
            .into_iter()
            .map(|row| row.path.path)
            .collect())
    }
}

/// Failures from selecting, arming or opening the serving content wiring.
#[derive(Debug)]
pub enum ContentModuleError {
    PreparedStore(RootBootPreparationError),
    Signals(BootRootSignalsError),
    Object(ObjectStoreBuildError),
}

impl fmt::Display for ContentModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PreparedStore(error) => error.fmt(f),
            Self::Signals(error) => error.fmt(f),
            Self::Object(error) => error.fmt(f),
        }
    }
}

impl Error for ContentModuleError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::PreparedStore(error) => error.source(),
            Self::Signals(error) => error.source(),
            Self::Object(error) => error.source(),
        }
    }
}

fn prepared_local_store(
    inputs: &RootBootInputs,
    root: &RootName,
) -> Result<Arc<LocalContentStore>, ContentModuleError> {
    inputs.local_stores.get(root).cloned().ok_or_else(|| {
        ContentModuleError::PreparedStore(RootBootPreparationError::MissingLocalStore(root.clone()))
    })
}

/// Aliases the selected concrete primary and the prepared LOCAL extras.
pub fn content_stores(
    inputs: &RootBootInputs,
    backend: StorageBackend,
    open_object: impl FnOnce() -> Result<Arc<ServingObjectStore>, ObjectStoreBuildError>,
) -> Result<RootStores, ContentModuleError> {
    let primary = RootStoreFactory::primary(
        backend,
        || prepared_local_store(inputs, &inputs.registry.primary().name),
        || open_object().map_err(ContentModuleError::Object),
    )?;
    RootStoreFactory::roots(&inputs.registry, primary, |root| {
        prepared_local_store(inputs, &root.name).map(|store| store as _)
    })
}

/// Arms the serving epoch and opens the selected store after the caller acquires the data-directory lock and opens
/// the app database. The boot gate uses its separately prepared probes and has no database or transport opener.
pub fn create_content_module(
    config: &PlainbaseConfig,
    inputs: &RootBootInputs,
    repositories: &ContentRepositories,
    open_object: &OpenObject,
    close_object: impl FnOnce(&ServingObjectStore) -> Result<(), BoxError> + Send + 'static,
    resources: &mut ServerResources,
) -> Result<ContentModule, ContentModuleError> {
    // Watchers, health and the epoch must share the same coverage. Proofs recheck against the same durable authority.
    let convergence = Arc::new(RootConvergence::new());
    let epoch = Arc::new(ObservationEpoch::new(
        Arc::clone(&repositories.retirements),
        Arc::clone(&convergence),
    ));
    let armed = Arc::clone(&epoch);
    inputs
        .signals
        .arm(move |root, cause| armed.broke(root, cause))
        .map_err(ContentModuleError::Signals)?;
    let mut object = None;
    let stores = content_stores(inputs, config.storage.backend, || {
        let dirty = Arc::clone(&repositories.dirty_pages);
        let primary = inputs.registry.primary().name.clone();
        let retirements = Arc::clone(&repositories.retirements);
        let id_map = Arc::clone(&repositories.id_map);
        let store = open_object(
            config,
            inputs.ignore_rules.clone(),
            // Polling needs only one indexed dirty lookup per path.
            Arc::new(move |path| {
                dirty.is_dirty(&RootedPath {
                    root: RootName::PRIMARY,
                    path: path.clone(),
                })
            }),
            Arc::new(move || {
                // Read again before every LIST, with the epoch first. An intervening bind then invalidates this proof.
                let binding_epoch = retirements.binding_epoch(&primary)?;
                let rows = id_map
                    .bindings()?
                    .into_iter()
                    .filter(|binding| binding.path.root == primary)
                    .map(|binding| BindingRef {
                        path: binding.path.path,
                        id: binding.id,
                    })
                    .collect();
                Ok(RowsAtStart {
                    rows,
                    binding_epoch,
                })
            }),
        )?;
        let owned = Arc::clone(&store);
        let transport = Arc::clone(&store);
        resources.own(
            Phase::ObjectTransport,
            Phase::ObjectTransport.label(),
            Closer::new(move || close_object(&owned)).with_join(move || {
                // The bundle flush needs this transport. Join even if client close failed or aliases still exist.
                transport.shutdown_io();
                Ok(())
            }),
        );
        object = Some(ObjectContent {
            store: Arc::clone(&store),
            dirty_pages: Arc::clone(&repositories.dirty_pages),
        });
        Ok(store)
    })?;
    Ok(ContentModule {
        availability: Arc::clone(&inputs.availability),
        convergence,
        // Rebuild republishes limbo from the durable rows and its witnesses for each pass.
        limbo: Arc::new(RootLimbo::default()),
        epoch,
        binding_latch: Arc::new(BindingLatch::new(Arc::clone(&repositories.topology))),
        stores,
        object,
    })
}

/// Uses the object's default close operation.
pub fn content_module(
    config: &PlainbaseConfig,
    inputs: &RootBootInputs,
    repositories: &ContentRepositories,
    open_object: &OpenObject,
    resources: &mut ServerResources,
) -> Result<ContentModule, ContentModuleError> {
    create_content_module(
        config,
        inputs,
        repositories,
        open_object,
        |store| {
            store.close();
            Ok(())
        },
        resources,
    )
}

/// Per-root history and its write adapter. Resolving either leaves the object transport and DR unopened.
pub struct HistoryModule {
    pub providers: Arc<HistoryProviders>,
    pub write_hook: Arc<dyn WriteHistoryHook>,
    object_locks: Arc<OnceLock<GitRepoLocks>>,
}

impl HistoryModule {
    /// Resolves the registered object-mode locks on demand.
    pub fn object_locks(&self) -> &GitRepoLocks {
        self.object_locks.get_or_init(GitRepoLocks::default)
    }
}

impl fmt::Debug for HistoryModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryModule").finish_non_exhaustive()
    }
}

pub fn history_module(selection: &RootHistorySelection) -> HistoryModule {
    let providers = Arc::new(HistoryProviders::new(
        selection
            .by_root
            .iter()
            .map(|(root, selected)| (root.clone(), selected.provider()))
            .collect(),
    ));
    let write_hook = Arc::new(RootWriteHistory(Arc::clone(&providers)));
    HistoryModule {
        providers,
        write_hook,
        object_locks: Arc::clone(&selection.object_locks),
    }
}

struct RootWriteHistory(Arc<HistoryProviders>);

impl WriteHistoryHook for RootWriteHistory {
    fn commit(
        &self,
        root: &RootName,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        // A root's own history mode decides whether a save records a commit.
        let history = self
            .0
            .get(root)
            .map_err(|error| HistoryError::Other(Box::new(error)))?;
        Ok(history
            .commit(path, bytes, author, committer)?
            .map(|commit| commit.sha))
    }
}

/// Acquires the bundle worker and gives its exact instance to the run's owner before calling the observer.
/// Serve calls this only in OBJECT mode with Git explicitly enabled, at the restore/hydrate boundary.
pub fn create_git_bundle_dr(
    config: &PlainbaseConfig,
    selection: &RootHistorySelection,
    store: Arc<ServingObjectStore>,
    resources: &mut ServerResources,
    on_acquired: impl FnOnce(&Arc<ServingGitBundleDr>) -> Result<(), BoxError>,
    close_dr: impl FnOnce(&ServingGitBundleDr) -> Result<(), BoxError> + Send + 'static,
) -> Result<Arc<ServingGitBundleDr>, BoxError> {
    let mirror_root = config.data_dir.join("mirror");
    let git_home = config.data_dir.join("git-home");
    let dr = Arc::new(GitBundleDr::new(GitBundleDrPorts {
        exec: GitExecutor::new(&mirror_root, &git_home),
        object_store: store,
        mirror_root,
        tmp_dir: config.data_dir.join("tmp"),
        sentinel_path: config.data_dir.join("restore-pending"),
        identity: CommitIdentity {
            name: config.git.author_name.clone(),
            email: config.git.author_email.clone(),
        },
        clock: Arc::new(SystemClock),
        repo_path: deferred_repo_path(&selection.object_history),
        git_home,
        locks: selection
            .object_locks
            .get_or_init(GitRepoLocks::default)
            .clone(),
    })?);
    let owned = Arc::clone(&dr);
    resources.own(
        Phase::DisasterRecovery,
        Phase::DisasterRecovery.label(),
        Closer::new(move || close_dr(&owned)),
    );
    on_acquired(&dr)?;
    Ok(dr)
}

/// Shares the page ID mint between identity assignment and the create route.
pub fn index_support(repositories: &ContentRepositories) -> Result<IndexSupport, StoreError> {
    let id_provider = IndexRuntimeFactory::id_provider();
    Ok(IndexSupport {
        identity: IndexRuntimeFactory::identity(Arc::clone(&id_provider)),
        id_provider,
        frontmatter_parser: IndexRuntimeFactory::frontmatter_parser(),
        patcher: IndexRuntimeFactory::patcher(),
        id_map: Arc::clone(&repositories.id_map),
        alias_registry: IndexRuntimeFactory::alias_registry(Arc::clone(&repositories.aliases))?,
        checkpoint: Arc::clone(&repositories.checkpoints),
        citations: IndexRuntimeFactory::citations(),
    })
}

/// Proposal IDs have their own mint because the page ID port only produces page IDs.
pub fn proposal_id_provider() -> Arc<dyn ProposalIdProvider> {
    Arc::new(UuidV7ProposalIdProvider)
}

/// Builds the serving index once. The runtime's builder is the one shared by its consumers.
pub fn index_module(
    inputs: IndexRuntimeInputs,
    mut observed: ObservedIndexInputs,
    checkpoint: Option<Arc<dyn PublicationListener>>,
    source_observer: Option<&mut SourceObserver<'_>>,
) -> Result<ObservedIndexRuntime, IndexRuntimeError> {
    let search = inputs.search_indexer.as_ref().map(|indexer| {
        Arc::new(SearchPublication(Arc::clone(indexer))) as Arc<dyn PublicationListener>
    });
    // Durable URL history is recorded first, then search syncs before the remaining listeners run.
    observed
        .listeners
        .splice(..0, checkpoint.into_iter().chain(search));
    IndexRuntimeFactory::observed(inputs, observed, source_observer)
}

/// Opts into saving each published URL map so startup can detect moves made while stopped.
pub fn checkpoint_module(
    checkpoint: Arc<dyn PageCheckpointRepository>,
) -> Arc<dyn PublicationListener> {
    Arc::new(CheckpointPublication(checkpoint))
}

struct CheckpointPublication(Arc<dyn PageCheckpointRepository>);

impl PublicationListener for CheckpointPublication {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.0.replace_from(snapshot, retired).map_err(Into::into)
    }
}

/// The search port and indexer over one run-owned derived database.
pub struct SearchModule {
    pub database: Arc<SearchDb>,
    pub provider: Arc<dyn SearchProvider>,
    pub indexer: Arc<SearchIndexer>,
}

impl fmt::Debug for SearchModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchModule").finish_non_exhaustive()
    }
}

/// Opens the derived search database with the run's opener and closer.
pub fn create_search_module(
    config: &PlainbaseConfig,
    resources: &mut ServerResources,
    id_map: Arc<dyn IdMapRepository>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    open_search: impl FnOnce(&Path) -> Result<SearchDb, StoreError>,
    close_search: impl FnOnce(&SearchDb) -> Result<(), StoreError> + Send + 'static,
) -> Result<SearchModule, StoreError> {
    let database = Arc::new(open_search(&config.search_database_path())?);
    let owned = Arc::clone(&database);
    resources.own(
        Phase::SearchDatabase,
        "search database",
        Closer::new(move || close_search(&owned).map_err(Into::into)),
    );
    let provider: Arc<dyn SearchProvider> =
        Arc::new(Fts5SearchProvider::new(Arc::clone(&database)));
    let retired_ids = Arc::clone(&id_map);
    // Full and targeted sync consult the same durable retirement authority used by the builder.
    let indexer = Arc::new(SearchIndexer::new(
        Arc::clone(&provider),
        SectionSplitter,
        move || retired_ids.retired_unbound_ids(),
        move |id| id_map.is_retired_unbound(id),
        policies,
    ));
    Ok(SearchModule {
        database,
        provider,
        indexer,
    })
}

/// Opens and owns embedded search using the default SQLite engine.
pub fn search_module(
    config: &PlainbaseConfig,
    resources: &mut ServerResources,
    id_map: Arc<dyn IdMapRepository>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
) -> Result<SearchModule, StoreError> {
    create_search_module(
        config,
        resources,
        id_map,
        policies,
        SearchDb::new,
        SearchDb::close,
    )
}

struct SearchPublication(Arc<SearchIndexer>);

impl PublicationListener for SearchPublication {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        _retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.0.sync(snapshot).map_err(Into::into)
    }
}

/// Registers one signal with the index before its precompute can be built.
#[derive(Debug, Default)]
pub struct DiscussionListeners {
    signal: Arc<DiscussionPublicationSignal>,
}

impl DiscussionListeners {
    pub fn publication_listener(&self) -> Arc<dyn PublicationListener> {
        self.signal.clone()
    }

    pub fn page_reindex_listener(&self) -> Arc<dyn PageReindexListener> {
        self.signal.clone()
    }

    /// Build after the index and reparse executor. Consuming the registration lets it fill the
    /// signal's attachment slot only once, while the index keeps both listener aliases alive.
    pub fn start_precompute(
        self,
        module: &DiscussionModule,
        runtime: &ObservedIndexRuntime,
        absence: Arc<AbsenceClassifier>,
        resources: &mut ServerResources,
    ) -> Result<Arc<AnchorPrecompute>, BoxError> {
        let stores = module
            .registry
            .roots()
            .iter()
            .map(|root| {
                runtime
                    .stores
                    .get(&root.name)
                    .map(|store| (root.name.clone(), Arc::clone(store)))
            })
            .collect::<Result<IndexMap<_, _>, _>>()?;
        let builder = Arc::downgrade(&runtime.builder);
        let precompute = AnchorPrecompute::new(AnchorPrecomputePorts {
            rows: module.rows.clone(),
            discussions: module.store.clone(),
            contents: Arc::new(move |root| {
                stores
                    .get(root)
                    .cloned()
                    .ok_or_else(|| MissingRootStore(root.clone()))
            }),
            full_reads: Arc::clone(module.full_reads()),
            absence,
            sync: Arc::clone(&module.sync),
            availability: Arc::clone(&module.availability),
            // The builder owns the listeners. Once it is gone there are no current pages to precompute.
            current: Box::new(move || {
                builder
                    .upgrade()
                    .map_or_else(PageIndex::empty, |b| b.current())
            }),
            alarm: Arc::new(DiscussionAlarm::new("plainbase-anchor-precompute")?),
        });
        let owned = Arc::clone(&precompute);
        resources.own(
            Phase::Scheduler,
            "discussion anchor pre-compute",
            Closer::new(move || owned.close()),
        );
        self.signal.attach(Arc::clone(&precompute));
        Ok(precompute)
    }
}

/// One serving discussion graph, opened when startup reaches discussion boot.
#[derive(Debug)]
pub struct DiscussionModule {
    pub database: Arc<DiscussionDb>,
    pub rows: Arc<SqliteDiscussionRows>,
    pub store: Arc<LocalDiscussionStore>,
    pub sync: Arc<DiscussionSyncState>,
    pub synced_index: Arc<SyncedDiscussionIndex>,
    pub reparser: Arc<DiscussionReparser>,
    pub boot: DiscussionBoot,
    full_reads: Arc<DiscussionFullReads>,
    dependencies: ServingDependencies,
    guarded_facade: OnceLock<Arc<GuardedDiscussionFacade>>,
    registry: Arc<RootRegistry>,
    availability: Arc<RootAvailability>,
    histories: Arc<HistoryProviders>,
    monitor: Arc<ContentWriteMonitor>,
}

/// Opens the run's derived discussion database and gives the store, sync state and reparser the
/// same allowed roots in registry order. Ordinary content and history keep their own scopes.
pub fn discussion_module(
    config: &PlainbaseConfig,
    registry: Arc<RootRegistry>,
    availability: Arc<RootAvailability>,
    histories: Arc<HistoryProviders>,
    monitor: Arc<ContentWriteMonitor>,
    dependencies: ServingDependencies,
    resources: &mut ServerResources,
) -> Result<DiscussionModule, BoxError> {
    let database = Arc::new(DiscussionDb::new(&config.discussion_database_path())?);
    let owned = Arc::clone(&database);
    resources.own(
        Phase::DiscussionDatabase,
        "discussion database",
        Closer::new(move || owned.close().map_err(Into::into)),
    );
    let roots: IndexMap<_, _> = registry
        .roots()
        .iter()
        .filter(|root| root.supports_discussions())
        .filter_map(|root| {
            root.local_path()
                .map(|path| (root.name.clone(), path.to_owned()))
        })
        .collect();
    let scope: IndexSet<_> = roots.keys().cloned().collect();
    type RootProbe = Box<dyn Fn(&Path) -> bool + Send + Sync>;
    let probes = roots
        .values()
        .map(|path| {
            let base = absolute_normalized(path)?;
            let probe: RootProbe = Box::new(root_liveness_probe(&base, || {}));
            Ok((base, probe))
        })
        .collect::<io::Result<IndexMap<_, _>>>()?;
    let store_availability = Arc::clone(&availability);
    let store = Arc::new(
        LocalDiscussionStore::new(roots)?
            .with_probe_root(move |base| probes.get(base).is_some_and(|probe| probe(base)))
            .with_on_root_unavailable(move |root| {
                store_availability.mark_unavailable(root, UnavailableCause::Vanished);
            }),
    );
    let rows = Arc::new(SqliteDiscussionRows::new(Arc::clone(&database)));
    let sync = Arc::new(DiscussionSyncState::new(scope.iter().cloned()));
    let full_reads = Arc::new(DiscussionFullReads::new(store.clone()));
    let synced_index = Arc::new(SyncedDiscussionIndex::new(
        rows.clone(),
        store.clone(),
        Arc::clone(&full_reads),
        Arc::clone(&sync),
    ));
    let reparser = Arc::new(DiscussionReparser::new(
        scope,
        rows.clone(),
        store.clone(),
        Arc::clone(&full_reads),
    ));
    let boot = DiscussionBoot::with_identity(
        store.clone(),
        Arc::clone(&full_reads),
        Arc::clone(&monitor),
        CommitIdentity {
            name: config.git.author_name.clone(),
            email: config.git.author_email.clone(),
        },
    );
    Ok(DiscussionModule {
        database,
        rows,
        store,
        sync,
        synced_index,
        reparser,
        boot,
        full_reads,
        dependencies,
        guarded_facade: OnceLock::new(),
        registry,
        availability,
        histories,
        monitor,
    })
}

impl DiscussionModule {
    pub fn index(&self) -> Arc<dyn DiscussionIndex> {
        self.synced_index.clone()
    }

    pub fn full_reads(&self) -> &Arc<DiscussionFullReads> {
        &self.full_reads
    }

    pub fn run_boot(&self) -> Result<(), DiscussionBootError> {
        self.boot.run(&DiscussionBootInputs {
            rows: self.rows.as_ref(),
            reparser: &self.reparser,
            sync: &self.sync,
            availability: &self.availability,
            registry: &self.registry,
            clock: &SystemClock,
            histories: &self.histories,
        })
    }

    /// Recovery starts after boot has recorded any unsynced roots; shutdown joins it before closing the rows.
    pub fn start_reparse_executor(
        &self,
        listeners: &DiscussionListeners,
        resources: &mut ServerResources,
    ) -> io::Result<Arc<DiscussionReparseExecutor>> {
        let signal = Arc::clone(&listeners.signal);
        let mut ports = DiscussionReparseExecutorPorts::new(
            Arc::clone(&self.reparser),
            Arc::clone(&self.sync),
            Arc::clone(&self.availability),
            Arc::new(DiscussionAlarm::new("plainbase-discussion-reparse")?),
        );
        ports.after_clear = Box::new(move |root| signal.root_synced(root));
        let executor = DiscussionReparseExecutor::new(ports);
        let owned = Arc::clone(&executor);
        resources.own(
            Phase::Scheduler,
            "discussion re-parse executor",
            Closer::new(move || {
                owned.close();
                Ok(())
            }),
        );
        executor.start();
        Ok(executor)
    }

    /// Resolves both aliases for the run's guarded discussion facade.
    pub fn facades(
        &self,
        runtime: &ObservedIndexRuntime,
        absence: Arc<AbsenceClassifier>,
    ) -> DiscussionFacades {
        let guarded = self
            .guarded_facade
            .get_or_init(|| self.build_guarded_facade(runtime, absence));
        DiscussionFacades::new(guarded)
    }

    fn build_guarded_facade(
        &self,
        runtime: &ObservedIndexRuntime,
        absence: Arc<AbsenceClassifier>,
    ) -> Arc<GuardedDiscussionFacade> {
        let stores = Arc::new(runtime.stores.clone());
        let builder = Arc::clone(&runtime.builder);
        let page_absence = Arc::clone(&absence);
        let page_stores = Arc::clone(&stores);
        let pages = Arc::new(
            move |root: &RootName, page: &PageRef| -> Result<ContentRead, ServiceError> {
                let snapshot = builder.current();
                page_absence.require_verified_absence(root, page.page_id, &snapshot)?;
                let Some(indexed) = snapshot.page_at(&RootedPageId {
                    root: root.clone(),
                    id: page.page_id,
                }) else {
                    return Ok(ContentRead::ConfirmedAbsent);
                };
                // A marker retains the old path after a move; the current rooted ID selects the bytes.
                let target = RootedPath {
                    root: root.clone(),
                    path: indexed.path.clone(),
                };
                Ok(page_absence.read(page_stores.get(root)?.as_ref(), &target)?)
            },
        );
        let histories = Arc::clone(&self.histories);
        let writer = Arc::new(DiscussionWriter::new(DiscussionWriterPorts {
            monitor: Arc::clone(&self.monitor),
            store: self.store.clone(),
            pages,
            histories: Arc::new(move |root| match histories.get(root) {
                Ok(history) => Arc::clone(history),
                Err(error) => Arc::new(UnregisteredDiscussionHistory(Arc::new(error))),
            }),
            index: self.index(),
            ids: Arc::new(UuidV7DiscussionIdProvider),
            clock: Arc::new(SystemClock),
        }));
        let full_reads = self.full_reads();
        let reads = Arc::new(DiscussionReads::new(
            self.rows.clone(),
            self.store.clone(),
            Arc::clone(full_reads),
            Arc::clone(&self.sync),
            Arc::clone(&self.availability),
        ));
        let page_resolver = Arc::new(DiscussionPageResolver::new(
            Arc::clone(&self.sync),
            Arc::clone(&self.availability),
            Arc::clone(&absence),
        ));
        let matches = Arc::new(AnchorMatches::new(
            self.rows.clone(),
            self.store.clone(),
            Arc::clone(full_reads),
            Arc::clone(&self.sync),
        ));
        let projection = Arc::new(DiscussionReadProjection::new(
            Arc::clone(&reads),
            page_resolver,
            matches,
            Arc::clone(&absence),
            Arc::clone(&stores),
        ));
        Arc::new(GuardedDiscussionFacade::new(GuardedDiscussionFacadePorts {
            policy: Arc::clone(&self.dependencies.policy),
            writer,
            reads,
            registry: Arc::clone(&self.registry),
            availability: Arc::clone(&self.availability),
            resolver: Arc::clone(&self.dependencies.resolver),
            absence,
            index_builder: Arc::clone(&runtime.builder),
            stores,
            labeler: Arc::clone(&self.dependencies.proposal_labeler),
            projection,
        }))
    }
}

/// Access to the same guarded allocation through both facade contracts.
pub struct DiscussionFacades {
    pub guarded: Arc<GuardedDiscussionFacade>,
    pub domain: Arc<dyn DiscussionFacade>,
    pub transport: Arc<dyn DiscussionTransportFacade>,
}

impl DiscussionFacades {
    fn new(guarded: &Arc<GuardedDiscussionFacade>) -> Self {
        Self {
            domain: guarded.clone(),
            transport: guarded.clone(),
            guarded: Arc::clone(guarded),
        }
    }
}

impl fmt::Debug for DiscussionFacades {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionFacades").finish_non_exhaustive()
    }
}

/// A missing history lookup has made no commit. Let the writer undo the files through its
/// existing known-failure outcome even though its provider lookup port is infallible.
struct UnregisteredDiscussionHistory(Arc<MissingHistoryProvider>);

impl UnregisteredDiscussionHistory {
    fn failure<T>(&self) -> Result<T, HistoryError> {
        Err(HistoryError::Other(Box::new(Arc::clone(&self.0))))
    }
}

impl HistoryProvider for UnregisteredDiscussionHistory {
    fn enabled(&self) -> bool {
        false
    }

    fn commit(
        &self,
        _: &TreePath,
        _: &[u8],
        _: Option<&CommitIdentity>,
        _: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        self.failure()
    }

    fn commit_changes(
        &self,
        _: &[HistoryChange],
        _: &str,
        _: &CommitIdentity,
        _: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        Ok(CommitOutcome::NotCommitted {
            cause: Box::new(Arc::clone(&self.0)),
        })
    }

    fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        self.failure()
    }
    fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        self.failure()
    }
    fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
        self.failure()
    }
    fn prepare(&self) -> Result<(), HistoryError> {
        self.failure()
    }
    fn gate_check(&self) -> Result<(), HistoryError> {
        self.failure()
    }
    fn current_head(&self) -> Option<String> {
        None
    }
    fn is_ancestor(&self, _: &str, _: &str) -> bool {
        false
    }
    fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
        None
    }
}

struct DiscussionAlarm(ExecutorAlarm);

impl DiscussionAlarm {
    fn new(name: &str) -> io::Result<Self> {
        ExecutorAlarm::with_thread_name(name).map(Self)
    }
}

impl Alarm for DiscussionAlarm {
    fn after(&self, delay_millis: i64, action: AlarmAction) -> Result<(), BoxError> {
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        self.0.after(
            delay_millis,
            Box::new(move || tracing::dispatcher::with_default(&dispatch, action)),
        )
    }

    fn close(&self) -> Result<(), BoxError> {
        self.0.close()
    }
}

/// Loads the restart-stable proxy CSRF key during boot, even if proxy auth is off.
/// Call inside the data-directory lock, before late route assembly, to prevent double generation.
pub fn proxy_csrf_for_serving(repositories: &RepositoryModule) -> Result<ProxyCsrf, BoxError> {
    Ok(ProxyCsrf::new(load_or_create_proxy_csrf_key(
        repositories.database(),
    )?)?)
}

/// Shares durable absence decisions across the discussion precompute and the later route graph.
pub fn serving_absence(
    repositories: &RepositoryModule,
    index: &ObservedIndexRuntime,
) -> Arc<AbsenceClassifier> {
    Arc::new(AbsenceClassifier::new(
        Arc::clone(&repositories.content_repositories().id_map),
        index.policies.clone(),
    ))
}

/// The configuration-built policy, resolver and proposal author labeler shared by a serving run.
#[derive(Debug)]
pub struct ServingDependencies {
    policy: Arc<PolicyService>,
    resolver: Arc<PageRootResolver>,
    proposal_labeler: Arc<ProposalAuthorLabeler>,
}

impl ServingDependencies {
    pub fn new(
        config: &PlainbaseConfig,
        repositories: &RepositoryModule,
        registry: &Arc<RootRegistry>,
        policies: &IndexMap<RootName, Arc<ContentPathPolicy>>,
        id_provider: &Arc<dyn IdProvider>,
    ) -> Self {
        Self {
            policy: serving_policy(config, repositories, registry, id_provider),
            resolver: Arc::new(PageRootResolver::new(
                Arc::clone(&repositories.content_repositories().id_map),
                Arc::clone(registry),
                policies.clone(),
            )),
            proposal_labeler: Arc::new(ProposalAuthorLabeler::new(
                Arc::clone(&repositories.api_tokens),
                Arc::clone(&repositories.users),
            )),
        }
    }
}

/// The run's already constructed dependencies for the final serving graph.
pub struct RestModuleInputs<'a> {
    pub config: &'a PlainbaseConfig,
    pub repositories: &'a RepositoryModule,
    pub credentials: &'a SecurityModule,
    pub index: ObservedIndexRuntime,
    pub search: &'a SearchModule,
    pub frontmatter_parser: Arc<dyn FrontmatterParser>,
    pub citations: CitationFactory,
    pub write_history: Arc<dyn WriteHistoryHook>,
    pub absence: Arc<AbsenceClassifier>,
    pub discussion: &'a DiscussionModule,
    pub proxy_csrf: ProxyCsrf,
}

impl fmt::Debug for RestModuleInputs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RestModuleInputs").finish_non_exhaustive()
    }
}

/// Final route inputs with the run's guarded discussion facade resolved.
#[derive(Debug)]
pub struct ServingGraph<'a> {
    inputs: RestModuleInputs<'a>,
    guarded_discussion: Arc<GuardedDiscussionFacade>,
}

impl<'a> From<RestModuleInputs<'a>> for ServingGraph<'a> {
    fn from(inputs: RestModuleInputs<'a>) -> Self {
        let guarded_discussion = inputs
            .discussion
            .facades(&inputs.index, Arc::clone(&inputs.absence))
            .guarded;
        Self {
            inputs,
            guarded_discussion,
        }
    }
}

impl ServingGraph<'_> {
    /// Resolves both facade aliases from this run's serving graph.
    pub fn discussion_facades(&self) -> DiscussionFacades {
        DiscussionFacades::new(&self.guarded_discussion)
    }
}

/// The construction hook can surround one evaluation of the real route graph.
pub type RoutePartsBuilder<'a> = Box<dyn FnOnce() -> Result<RouteParts, BoxError> + 'a>;

/// Assemble the routes after the index, discussion workers and watchers are set up.
/// The run owner seals the returned parts before passing them to the HTTP server.
pub fn rest_module<'a>(inputs: impl Into<ServingGraph<'a>>) -> Result<RouteParts, BoxError> {
    create_rest_module(
        inputs,
        EmbeddedFrontend::embedded(),
        |build| build(),
        |_, _| {},
        |_| Ok(()),
    )
}

/// Assembles the same serving graph with the run's construction and observation hooks.
pub fn create_rest_module<'a>(
    inputs: impl Into<ServingGraph<'a>>,
    frontend: EmbeddedFrontend,
    build_route_parts: impl FnOnce(RoutePartsBuilder<'_>) -> Result<RouteParts, BoxError>,
    on_serving_runtime_collected: impl FnOnce(&ServingRuntime, &Arc<PolicyService>),
    after_route_parts_built: impl FnOnce(&RouteParts) -> Result<(), BoxError>,
) -> Result<RouteParts, BoxError> {
    let parts = build_route_parts(Box::new(|| {
        let ServingGraph {
            inputs,
            guarded_discussion,
        } = inputs.into();
        let RestModuleInputs {
            config,
            repositories,
            credentials,
            index,
            search,
            frontmatter_parser,
            citations,
            write_history,
            absence,
            discussion,
            proxy_csrf,
        } = inputs;
        let content = repositories.content_repositories();
        let page_service = Arc::new(PageService::new(
            Arc::clone(&index.builder),
            Arc::clone(&index.alias_registry),
            citations,
        ));
        let search_service = Arc::new(SearchService::with_availability(
            Arc::clone(&search.provider),
            Arc::clone(&index.builder),
            Arc::clone(&index.availability),
            index.policies.clone(),
        ));
        let write_stores = index.stores.clone();
        let write_pipeline = Arc::new(WritePipeline::new(WritePipelinePorts {
            stores: Arc::new(move |root| {
                write_stores
                    .find(root)
                    .cloned()
                    .ok_or_else(|| MissingRootStore(root.clone()))
            }),
            index_builder: Arc::clone(&index.builder),
            citations,
            frontmatter_parser,
            dirty_pages: Arc::clone(&content.dirty_pages),
            id_map: Arc::clone(&content.id_map),
            alias_registry: Arc::clone(&index.alias_registry),
            availability: Arc::clone(&index.availability),
            history_hook: write_history,
            policies: index.policies.clone(),
            monitor: Arc::clone(&discussion.monitor),
        }));
        let policy = Arc::clone(&discussion.dependencies.policy);
        let resolver = Arc::clone(&discussion.dependencies.resolver);
        let proposal_labeler = Arc::clone(&discussion.dependencies.proposal_labeler);
        let builder = Arc::clone(&index.builder);
        let proposal_base = Arc::new(IndexProposalBaseReader::new(
            Box::new(move || builder.current()),
            Arc::new(index.stores.clone()),
            Arc::clone(&absence),
            index.policies.clone(),
        ));
        let availability = Arc::clone(&index.availability);
        let status_resolver = Arc::clone(&resolver);
        let eligibility_resolver = Arc::clone(&resolver);
        let proposal_service = Arc::new(ProposalService::new(
            Arc::clone(&repositories.proposals),
            citations,
            proposal_base,
            proposal_id_provider(),
            Arc::new(SystemClock),
            // Watchers can mark a root down during recovery, so read status for each row.
            Box::new(move |root| status_resolver.status_of(root, &availability.current())),
            Box::new(move |target| eligibility_resolver.proposal_eligible(target)),
        ));
        let serving = ServingRuntime {
            index,
            page_service,
            search_service,
            write_pipeline,
            resolver,
            absence,
            proposal_service,
            proposal_labeler,
            discussion_facade: Some(guarded_discussion),
            agent_direct_commit_globs: ConfigValuePolicy::agent_direct_commit_globs(config)?,
        };
        on_serving_runtime_collected(&serving, &policy);
        let auth = serving_auth(
            repositories,
            credentials,
            &serving.index,
            Arc::clone(&policy),
        )?;
        let security = security_assembly(
            config,
            policy,
            Arc::clone(&credentials.api_token_service),
            auth,
            proxy_csrf,
        );
        let transport = transport_settings(config);
        let builtins = embedded_theme_builtins(&frontend)?;
        let themes = Arc::new(
            LocalThemeStylesheets::new(
                config.data_dir.clone(),
                config.theme.selection.clone(),
                builtins,
            )
            .with_named(config.theme.named.clone(), config.theme.roots.clone()),
        );
        Ok(build_guarded_application(
            &serving, security, transport, themes,
        ))
    }))?;
    after_route_parts_built(&parts)?;
    Ok(parts)
}

fn serving_policy(
    config: &PlainbaseConfig,
    repositories: &RepositoryModule,
    registry: &Arc<RootRegistry>,
    id_provider: &Arc<dyn IdProvider>,
) -> Arc<PolicyService> {
    let discussions = Arc::clone(registry);
    let editable = Arc::clone(registry);
    let backend = Arc::clone(registry);
    let policy = PolicyService::new(
        Arc::clone(&repositories.roles),
        Arc::clone(&repositories.api_tokens),
        Arc::clone(&repositories.audit),
        Arc::clone(id_provider),
        Arc::new(SystemClock),
        config.auth.mode != AuthMode::Off,
        move |root| {
            discussions
                .by_name(root)
                .is_some_and(|root| root.discussions_enabled)
        },
    )
    // An unknown root supplies neither write authority nor discussion support.
    .with_editable_of(move |root| editable.by_name(root).is_some_and(|root| root.editable))
    .with_object_backend_of(move |root| {
        backend
            .by_name(root)
            .is_some_and(|root| matches!(root.backend, RootBackend::Object { .. }))
    });
    Arc::new(if config.public {
        policy.with_read_only()
    } else {
        policy
    })
}

fn serving_auth(
    repositories: &RepositoryModule,
    credentials: &SecurityModule,
    index: &ObservedIndexRuntime,
    policy: Arc<PolicyService>,
) -> Result<AuthServices, plainbase_domain::principal::CredentialError> {
    // Use the session service's idle and absolute TTL defaults, including for login and setup.
    let session = Arc::new(SessionService::new(
        Arc::clone(&credentials.session_token_minter),
        Arc::clone(&credentials.token_hasher),
        Arc::clone(&repositories.sessions),
        Arc::new(SystemClock),
    ));
    let login = Arc::new(LoginService::new(
        Arc::clone(&repositories.users),
        Arc::clone(&credentials.password_hasher),
        Arc::clone(&session),
        Arc::clone(&repositories.transactions),
        // Precompute the dummy hash once so unknown and disabled users pay the same verify cost.
        dummy_password_hash(credentials.password_hasher.as_ref())?,
    ));
    let setup = Arc::new(SetupService::new(SetupServicePorts {
        minter: Arc::clone(&credentials.setup_token_minter),
        hasher: Arc::clone(&credentials.token_hasher),
        setup_tokens: Arc::clone(&repositories.setup_tokens),
        users: Arc::clone(&repositories.users),
        sessions: Arc::clone(&session),
        password_hasher: Arc::clone(&credentials.password_hasher),
        id_provider: Arc::clone(&index.id_provider),
        transactions: Arc::clone(&repositories.transactions),
        clock: Arc::new(SystemClock),
    }));
    let admin = Arc::new(GuardedAdminFacade::new(GuardedAdminFacadePorts {
        policy,
        users: Arc::clone(&repositories.users),
        roles: Arc::clone(&repositories.roles),
        setup: Arc::clone(&setup),
        sessions: Arc::clone(&session),
        password_hasher: Arc::clone(&credentials.password_hasher),
        id_provider: Arc::clone(&index.id_provider),
        transactions: Arc::clone(&repositories.transactions),
        clock: Arc::new(SystemClock),
        tokens: Arc::clone(&credentials.api_token_service),
        audit: Arc::clone(&repositories.audit),
    }));
    Ok(AuthServices {
        session,
        login,
        setup,
        admin,
        rate_limiter: Arc::new(LoginRateLimiter::new()),
    })
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::cell::RefCell;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use plainbase_config::ConfigLoader;
    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::PageId;
    use plainbase_domain::principal::Principal;
    use plainbase_domain::repository::{DirtyPage, Stage};
    use plainbase_domain::root::{HistoryMode, Root, RootStoreEntry, RootedPath};
    use plainbase_domain::service::{AccessDenied, Action, DenyReason};
    use plainbase_domain::theming::ThemeMode;
    use plainbase_fs::{DataDirLock, Marker};
    use plainbase_git::NoOpHistoryProvider;
    use plainbase_http::HttpAdmission;
    use plainbase_http::routes::{MissingEmbeddedThemeStylesheet, bundle_resource_bytes};
    use serde::Deserialize;

    use super::*;

    fn with_repository_module(test: impl FnOnce(&RepositoryModule, &AtomicUsize, &AtomicUsize)) {
        let env = IndexMap::from([(
            "DATA_DIR".to_owned(),
            "/plainbase-config-test-unused".to_owned(),
        )]);
        let config = ConfigLoader::from_env(&env, &std::env::current_dir().unwrap()).unwrap();
        let mut resources = ServerResources::new();
        let opened = AtomicUsize::new(0);
        let closed = Arc::new(AtomicUsize::new(0));
        let close_count = Arc::clone(&closed);
        let module = create_repository_module(
            &config,
            &mut resources,
            |_| {
                opened.fetch_add(1, Ordering::SeqCst);
                DatabaseFactory::create_in_memory_driver()
            },
            move |database| {
                close_count.fetch_add(1, Ordering::SeqCst);
                database.close()
            },
        )
        .unwrap();

        // Even a failed assertion must exercise the owner's close path while the graph is live.
        let result = catch_unwind(AssertUnwindSafe(|| test(&module, &opened, &closed)));
        let report = resources.shutdown();
        if let Err(failure) = result {
            resume_unwind(failure);
        }
        assert!(report.is_clean(), "{:?}", report.failures());
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn content_repository_aliases_share_one_lazy_group_and_real_database() {
        #[derive(Deserialize)]
        struct DirtyFixture {
            page_id: String,
            path: String,
            expected_hash: String,
        }

        with_repository_module(|module, opened, closed| {
            let repositories = module.content_repositories();
            for _ in 0..3 {
                let resolved = module.content_repositories();
                // All six repository fields belong to this same group.
                assert!(std::ptr::eq(resolved, repositories));

                let alias_owners = Arc::strong_count(&repositories.aliases);
                let support = index_support(resolved).unwrap();
                assert!(Arc::ptr_eq(&support.id_map, &repositories.id_map));
                assert!(Arc::ptr_eq(&support.checkpoint, &repositories.checkpoints));
                // The registry keeps its clone of the group's alias repository private.
                assert_eq!(Arc::strong_count(&repositories.aliases), alias_owners + 1);
            }
            assert_eq!(opened.load(Ordering::SeqCst), 1);
            assert_eq!(closed.load(Ordering::SeqCst), 0);

            let fixture: DirtyFixture = serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/content-repositories/dirty-page.json"
            )))
            .unwrap();
            let page_id = PageId::require(&fixture.page_id).unwrap();
            let rooted_id = RootedPageId {
                root: RootName::PRIMARY,
                id: page_id,
            };
            let row = DirtyPage {
                page_id,
                path: RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require(&fixture.path).unwrap(),
                },
                expected_hash: fixture.expected_hash,
                stage: Stage::Writing,
            };
            repositories
                .dirty_pages
                .mark(page_id, &row.path, &row.expected_hash, row.stage)
                .unwrap();
            let expected = Some(row);
            assert_eq!(repositories.dirty_pages.get(&rooted_id).unwrap(), expected);
            let dirty = &module.content_repositories().dirty_pages;
            assert_eq!(dirty.get(&rooted_id).unwrap(), expected);

            assert_eq!(opened.load(Ordering::SeqCst), 1);
            assert_eq!(closed.load(Ordering::SeqCst), 0);
        });
    }

    #[test]
    fn non_content_repositories_do_not_create_the_content_group() {
        with_repository_module(|module, opened, closed| {
            assert!(module.content.get().is_none());
            let resolvers: [fn(&RepositoryModule) -> &dyn Any; 8] = [
                |module| &module.api_tokens,
                |module| &module.proposals,
                |module| &module.roles,
                |module| &module.audit,
                |module| &module.users,
                |module| &module.sessions,
                |module| &module.setup_tokens,
                |module| &module.transactions,
            ];
            for resolve in resolvers {
                resolve(module);
                assert!(module.content.get().is_none());
                assert_eq!(opened.load(Ordering::SeqCst), 1);
            }
            assert_eq!(closed.load(Ordering::SeqCst), 0);

            let dirty = &module.content_repositories().dirty_pages;
            let repositories = module.content.get().expect("content group was constructed");
            assert!(Arc::ptr_eq(dirty, &repositories.dirty_pages));
            assert_eq!(opened.load(Ordering::SeqCst), 1);
            assert_eq!(closed.load(Ordering::SeqCst), 0);
        });
    }

    const LIGHT_BUILTIN: &str = "_plainbase/plainbase-theme-light.css";
    const DARK_BUILTIN: &str = "_plainbase/plainbase-theme-dark.css";

    fn with_rest_inputs(
        auth_mode: AuthMode,
        check: impl FnOnce(RestModuleInputs<'_>, &RefCell<Vec<&'static str>>),
    ) {
        let temp = tempfile::tempdir().unwrap();
        let docs = temp.path().join("docs");
        std::fs::create_dir(&docs).unwrap();
        let data = temp.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let mut config = PlainbaseConfig::new(docs.clone(), data, "127.0.0.1".into(), 8080);
        config.auth.mode = auth_mode;
        let lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)
            .unwrap()
            .unwrap();
        let mut resources = ServerResources::new();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let repositories = repository_module(&config, &mut resources).unwrap();
            let proxy_csrf = proxy_csrf_for_serving(&repositories).unwrap();
            let credentials = security_module(Arc::clone(&repositories.api_tokens));
            let content = repositories.content_repositories();
            let support = index_support(content).unwrap();
            let frontmatter_parser = Arc::clone(&support.frontmatter_parser);
            let citations = support.citations;
            let name = RootName::PRIMARY;
            let root = Root::new(
                name.clone(),
                RootBackend::Local { path: docs.clone() },
                true,
                HistoryMode::Off,
            );
            let registry = Arc::new(RootRegistry::of(vec![root]).unwrap());
            let policies = IndexMap::from([(name.clone(), ContentPathPolicy::all())]);
            let dependencies = ServingDependencies::new(
                &config,
                &repositories,
                &registry,
                &policies,
                &support.id_provider,
            );
            let search = search_module(
                &config,
                &mut resources,
                Arc::clone(&content.id_map),
                policies.clone(),
            )
            .unwrap();
            let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
            let convergence = Arc::new(RootConvergence::new());
            let histories = IndexMap::from([(
                name.clone(),
                Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
            )]);
            let history_providers = Arc::new(HistoryProviders::new(histories.clone()));
            let discussion = discussion_module(
                &config,
                Arc::clone(&registry),
                Arc::clone(&availability),
                Arc::clone(&history_providers),
                Arc::new(ContentWriteMonitor::default()),
                dependencies,
                &mut resources,
            )
            .unwrap();
            let listeners = DiscussionListeners::default();
            let index = index_module(
                IndexRuntimeInputs {
                    registry,
                    policies,
                    support,
                    stores: RootStores::new(IndexMap::from([(
                        name,
                        RootStoreEntry {
                            store: Arc::new(LocalContentStore::new(docs).unwrap()),
                            manifests: None,
                        },
                    )])),
                    retirements: Arc::clone(&content.retirements),
                    search_indexer: Some(Arc::clone(&search.indexer)),
                },
                ObservedIndexInputs {
                    histories,
                    availability,
                    convergence: Arc::clone(&convergence),
                    limbo: Arc::default(),
                    epochs: Arc::new(ObservationEpoch::new(
                        Arc::clone(&content.retirements),
                        convergence,
                    )),
                    bindings: Arc::new(BindingLatch::new(Arc::clone(&content.topology))),
                    listeners: vec![listeners.publication_listener()],
                    page_listeners: vec![listeners.page_reindex_listener()],
                },
                Some(checkpoint_module(Arc::clone(&content.checkpoints))),
                None,
            )
            .unwrap();
            let absence = serving_absence(&repositories, &index);
            let order = RefCell::new(Vec::new());
            discussion
                .run_boot()
                .inspect(|()| order.borrow_mut().push("discussion boot completed"))
                .unwrap();
            discussion
                .start_reparse_executor(&listeners, &mut resources)
                .inspect(|_| order.borrow_mut().push("reparse executor started"))
                .unwrap();
            listeners
                .start_precompute(&discussion, &index, Arc::clone(&absence), &mut resources)
                .inspect(|_| order.borrow_mut().push("anchor precompute started"))
                .unwrap();
            let write_history = Arc::new(RootWriteHistory(history_providers));
            check(
                RestModuleInputs {
                    config: &config,
                    repositories: &repositories,
                    credentials: &credentials,
                    index,
                    search: &search,
                    frontmatter_parser,
                    citations,
                    write_history,
                    absence,
                    discussion: &discussion,
                    proxy_csrf,
                },
                &order,
            );
        }));
        let report = resources.shutdown();
        let lock_release = lock.release();
        if let Err(failure) = result {
            resume_unwind(failure);
        }
        lock_release.unwrap();
        assert!(report.is_clean(), "{:?}", report.failures());
    }

    #[test]
    fn serving_policy_for_public_config_denies_manage_without_audit() {
        with_rest_inputs(AuthMode::Off, |inputs, _| {
            let mut config = inputs.config.clone();
            config.public = true;
            let policy = serving_policy(
                &config,
                inputs.repositories,
                &inputs.index.registry,
                &inputs.index.id_provider,
            );
            let result = policy.check_manage(&Principal::Anonymous).map(|_| ());
            let rows = inputs.repositories.audit.recent(-1).unwrap();
            assert!(
                matches!(
                    result,
                    Err(ServiceError::Denied(AccessDenied {
                        reason: DenyReason::Policy,
                        ..
                    }))
                ) && rows.is_empty(),
                "check_manage returned {result:?}, audit rows: {rows:?}"
            );
        });
    }

    #[test]
    fn rest_route_parts_are_built_once_and_last() {
        with_rest_inputs(AuthMode::Off, |inputs, order| {
            let builder = Arc::clone(&inputs.index.builder);
            let availability = Arc::clone(&inputs.index.availability);
            let absence = Arc::clone(&inputs.absence);
            let parts = create_rest_module(
                inputs,
                EmbeddedFrontend::embedded(),
                |build| {
                    order.borrow_mut().push("enter route construction");
                    let parts = build()?;
                    order.borrow_mut().push("return route parts");
                    Ok(parts)
                },
                |serving, _| {
                    assert!(Arc::ptr_eq(&serving.index.builder, &builder));
                    assert!(Arc::ptr_eq(&serving.absence, &absence));
                    order.borrow_mut().push("collect serving runtime");
                },
                |_| {
                    order.borrow_mut().push("observe built route parts");
                    Ok(())
                },
            )
            .unwrap();
            let state = parts.seal();
            assert!(Arc::ptr_eq(&state.inputs().availability, &availability));
            assert!(state.discussions_enabled());
            assert_eq!(
                *order.borrow(),
                [
                    "discussion boot completed",
                    "reparse executor started",
                    "anchor precompute started",
                    "enter route construction",
                    "collect serving runtime",
                    "return route parts",
                    "observe built route parts",
                ]
            );
        });
    }

    #[test]
    fn rest_reuses_dependencies_when_discussion_facade_is_resolved_first() {
        with_rest_inputs(AuthMode::Builtin, |inputs, _| {
            let dependencies = &inputs.discussion.dependencies;
            let early = inputs
                .discussion
                .facades(&inputs.index, Arc::clone(&inputs.absence));
            let parts = create_rest_module(
                inputs,
                EmbeddedFrontend::embedded(),
                |build| build(),
                |serving, rest_policy| {
                    assert!(Arc::ptr_eq(
                        serving.discussion_facade.as_ref().unwrap(),
                        &early.transport,
                    ));
                    assert!(Arc::ptr_eq(rest_policy, &dependencies.policy));
                    assert!(Arc::ptr_eq(&serving.resolver, &dependencies.resolver));
                    assert!(Arc::ptr_eq(
                        &serving.proposal_labeler,
                        &dependencies.proposal_labeler,
                    ));
                },
                |_| Ok(()),
            )
            .unwrap();
            assert_builtin_read_refuses_anonymous_principal(parts);
        });
    }

    #[test]
    fn rest_missing_builtin_refuses_composition() {
        const LIGHT: &[u8] = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../plainbase-testkit/fixtures/frontend/_plainbase/plainbase-theme-light.css"
        ))
        .as_bytes();
        const DARK: &[u8] = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../plainbase-testkit/fixtures/frontend/_plainbase/plainbase-theme-dark.css"
        ))
        .as_bytes();
        const CASES: [(&str, EmbeddedFrontend); 2] = [
            (
                LIGHT_BUILTIN,
                EmbeddedFrontend::from_entries(&[(DARK_BUILTIN, DARK)]),
            ),
            (
                DARK_BUILTIN,
                EmbeddedFrontend::from_entries(&[(LIGHT_BUILTIN, LIGHT)]),
            ),
        ];
        for (missing, frontend) in CASES {
            with_rest_inputs(AuthMode::Off, |inputs, _| {
                let failure = create_rest_module(
                    inputs,
                    frontend,
                    |build| build(),
                    |_, _| {},
                    |_| panic!("a missing builtin must prevent publishing route parts"),
                )
                .unwrap_err();
                assert_eq!(
                    failure
                        .downcast_ref::<MissingEmbeddedThemeStylesheet>()
                        .unwrap()
                        .path,
                    missing
                );
                assert_eq!(
                    failure.to_string(),
                    format!("Missing embedded theme stylesheet: {missing}")
                );
            });
        }
    }

    #[test]
    fn rest_composed_builtin_read_refuses_anonymous_principal() {
        with_rest_inputs(AuthMode::Builtin, |inputs, _| {
            assert_builtin_read_refuses_anonymous_principal(rest_module(inputs).unwrap());
        });
    }

    fn assert_builtin_read_refuses_anonymous_principal(parts: RouteParts) {
        let id = PageId::require("018d0000-0000-7000-8000-000000000001").unwrap();
        let state = parts.seal();
        assert!(state.inputs().builtin_auth_enabled());
        let admission = Arc::new(HttpAdmission::new());
        assert!(admission.arm().unwrap());
        let ticket = admission.try_admit().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let result = runtime
            .block_on(state.blocking().run(&ticket, move |services| {
                services
                    .read()
                    .page_by_id(&Principal::Anonymous, id, Some(&RootName::PRIMARY))
            }))
            .unwrap();
        let Err(ServiceError::Denied(AccessDenied {
            action,
            resource,
            principal,
            reason,
        })) = result
        else {
            panic!("expected a typed authentication refusal, got {result:?}");
        };
        assert_eq!(action, Action::Read);
        assert_eq!(resource, id.value());
        assert!(matches!(principal, Principal::Anonymous));
        assert_eq!(reason, DenyReason::Policy);
    }

    #[test]
    fn rest_composed_theme_stylesheets_serve_light_builtin_bytes() {
        with_rest_inputs(AuthMode::Off, |inputs, _| {
            let frontend = EmbeddedFrontend::embedded();
            let light = bundle_resource_bytes(&frontend, LIGHT_BUILTIN).unwrap();
            let dark = bundle_resource_bytes(&frontend, DARK_BUILTIN).unwrap();
            assert!(!light.is_empty());
            assert!(!dark.is_empty());
            assert_ne!(light, dark);
            let state = rest_module(inputs).unwrap().seal();
            let admission = Arc::new(HttpAdmission::new());
            assert!(admission.arm().unwrap());
            let ticket = admission.try_admit().unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let observed = runtime
                .block_on(state.blocking().run(&ticket, |services| {
                    services.themes().definition(ThemeMode::Light)
                }))
                .unwrap();
            assert!(
                observed == light,
                "the composed light stylesheet must serve the embedded light bytes"
            );
        });
    }
}
