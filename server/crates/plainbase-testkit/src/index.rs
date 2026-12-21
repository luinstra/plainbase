//! Local indexing and write fixtures.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_domain::content::{ContentPathPolicy, ContentStore, TreePath};
use plainbase_domain::history::{CommitIdentity, HistoryError, HistoryProvider};
use plainbase_domain::page::{FrontmatterParser, PageIndex, PageIndexView};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::repository::{
    IdMapRepository, NoTopology, PageCheckpointRepository, StoreError, TransactionRunner,
};
use plainbase_domain::root::{
    BindingLatch, HistoryMode, ObservationEpoch, Root, RootAvailability, RootBackend,
    RootConvergence, RootLimbo, RootName, RootNameError, RootRegistry, RootedPageId,
};
use plainbase_domain::service::{
    AbsenceClassifier, ApiTokenService, CitationFactory, ContentWriteMonitor, FrontmatterPatcher,
    IndexBuilder, IndexBuilderPorts, IndexBuilderSource, MissingRootStore, PageIdentityService,
    PageRootResolver, PublicationListener, RendererFactory, SearchIndexer, SearchService,
    SectionSplitter, SessionService, UrlAliasRegistry, UuidV7IdProvider, WriteHistoryHook,
    WritePipeline, WritePipelinePorts,
};
use plainbase_fs::{IgnoreRules, LocalContentStore, close_file};
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_security::{ApiTokenMinter, SessionTokenMinter, TokenHasher};
use plainbase_store::app_db::{
    AppDb, DatabaseFactory, SqliteApiTokenRepository, SqliteAuditRepository,
    SqliteDirtyPageRepository, SqliteIdMapRepository, SqlitePageCheckpointRepository,
    SqliteProposalRepository, SqliteRetirementRepository, SqliteRoleRepository,
    SqliteSessionRepository, SqliteSetupTokenRepository, SqliteUrlAliasRepository,
    SqliteUserRepository,
};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use tempfile::TempDir;

use crate::FakeWatches;

/// Adds instrumentation to the one real identity repository shared by the harness's consumers.
pub type IdMapDecorator = Box<dyn FnOnce(Arc<dyn IdMapRepository>) -> Arc<dyn IdMapRepository>>;

/// Overrides the single-root fixture wiring for multi-root and fault-injection tests.
#[derive(Default)]
pub struct IndexHarnessOptions {
    /// Replaces or wraps the primary content store when `sources` is left at its default.
    pub content_store: Option<Arc<dyn ContentStore>>,
    /// Replaces or wraps the frontmatter reader used by both indexing and writes.
    pub frontmatter_parser: Option<Arc<dyn FrontmatterParser>>,
    /// Builds the renderer over the current root's view so links resolve in the right scope.
    pub renderer_factory: Option<RendererFactory>,
    /// History of the default primary source. An explicit source supplies its own history.
    pub history: Option<Arc<dyn HistoryProvider>>,
    /// Additional listeners, in caller order after the checkpoint and search listeners.
    pub listeners: Vec<Arc<dyn PublicationListener>>,
    /// Overrides targeted search updates and explicit search rebuilds, including for fault injection.
    pub search_indexer: Option<Arc<SearchIndexer>>,
    /// Configured roots in rank order, including roots the builder does not scan.
    pub root_registry: Option<Arc<RootRegistry>>,
    /// The source subset to scan, retained in the caller's order for fixture access.
    pub sources: Option<Vec<IndexBuilderSource>>,
    /// Shared availability holder. By default every root starts available on the system clock.
    pub availability: Option<Arc<RootAvailability>>,
    /// Decorates the identity repository before the builder, resolver, search and writes share it.
    pub decorate_id_map: Option<IdMapDecorator>,
    /// Exercises eligibility independently of registry rank and actual source membership.
    pub registered_roots_override: Option<HashSet<RootName>>,
    /// Durable identity and recovery eligibility. Defaults to allowing every registered root.
    pub policies: Option<IndexMap<RootName, Arc<ContentPathPolicy>>>,
    /// Clock for bearer tokens. Sessions continue to use the system clock.
    pub token_clock: Option<Arc<dyn Clock>>,
}

impl fmt::Debug for IndexHarnessOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexHarnessOptions")
            .finish_non_exhaustive()
    }
}

/// A real index and write fixture over a content tree and one app database for its entire lifetime.
/// Rebuilds reuse that database so they see existing bindings, aliases, and identity issues.
pub struct IndexHarness {
    /// Configured topology and its root rank.
    pub root_registry: Arc<RootRegistry>,
    /// Liveness shared by the builder, write pipeline and search service.
    pub availability: Arc<RootAvailability>,
    /// The root membership used by durable identity and recovery.
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    /// The shared identity repository, including any caller decoration.
    pub id_map: Arc<dyn IdMapRepository>,
    /// The durable URL alias repository behind `registry`.
    pub aliases: Arc<SqliteUrlAliasRepository>,
    /// The shared URL alias registry used when publishing or writing pages.
    pub registry: Arc<UrlAliasRegistry>,
    /// The last published URL paths used for alias recovery after downtime.
    pub checkpoints: Arc<dyn PageCheckpointRepository>,
    /// The write-ahead recovery journal used by the pipeline.
    pub dirty_pages: Arc<SqliteDirtyPageRepository>,
    /// The same proof-apply transaction the builder uses. Tests with valid proofs can drive it directly.
    pub retirements: Arc<SqliteRetirementRepository>,
    /// Role rows for policy tests that need to seed a subject's permissions.
    pub role_repository: Arc<SqliteRoleRepository>,
    /// The real audit destination for policy tests.
    pub audit_repository: Arc<SqliteAuditRepository>,
    /// The token rows shared by bearer authentication and policy.
    pub api_token_repository: Arc<SqliteApiTokenRepository>,
    /// Proposal rows in the fixture's app database.
    pub proposal_repository: Arc<SqliteProposalRepository>,
    /// Mints and authenticates bearers for tests using the real token service.
    pub api_tokens: ApiTokenService,
    /// The clock used by the bearer-token service.
    pub token_clock: Arc<dyn Clock>,
    /// The user repository on the same app database as identity and roles.
    pub user_repository: Arc<SqliteUserRepository>,
    /// The durable human-session rows used by `session_service`.
    pub session_repository: Arc<SqliteSessionRepository>,
    /// The setup token rows used by bootstrap tests.
    pub setup_token_repository: Arc<SqliteSetupTokenRepository>,
    /// The app database's real transaction runner for multi-repository operations.
    pub transaction_runner: Arc<dyn TransactionRunner>,
    /// The real session service for human-auth fixtures.
    pub session_service: SessionService,
    /// The shared id-to-root and root-to-status resolver over the builder's durable bindings.
    pub resolver: Arc<PageRootResolver>,
    /// The shared missing-versus-unverified rule over the builder's durable bindings.
    pub absence: Arc<AbsenceClassifier>,
    /// The derived limbo set republished each pass and read by health checks.
    pub limbo: Arc<RootLimbo>,
    /// Watch coverage read by health checks and the observation epoch.
    pub convergence: Arc<RootConvergence>,
    /// Borrowed by the same builder that can apply its proofs through `retirements`.
    /// Roots start unobserved because two scans alone cannot prove a deletion.
    pub epochs: Arc<ObservationEpoch>,
    /// The real UUIDv7 provider used by `identity` and available to other fixture services.
    pub identity_provider: Arc<UuidV7IdProvider>,
    /// The shared page identity service used when indexing the content tree.
    pub identity: Arc<PageIdentityService>,
    /// The fixture's binding latch with no persisted topology.
    pub bindings: Arc<BindingLatch>,
    /// The real index builder used for both full passes and write-triggered updates.
    pub builder: Arc<IndexBuilder>,
    /// The published search reader over the fixture's real FTS5 engine.
    /// When `search_indexer` is overridden, this still reads the fixture's own engine.
    /// The listener syncs that engine on full passes. Targeted writes go to the override.
    pub search: SearchService,
    /// The engine shared by full publication sync and the search reader.
    pub search_provider: Arc<Fts5SearchProvider>,
    /// Durable state for the fixture's app repositories.
    pub app_db: Arc<AppDb>,
    /// Disposable search state, separate from durable app state as in production.
    pub search_db: Arc<SearchDb>,
    /// Watches of the default primary store. Tests report their own disk writes here.
    pub watches: FakeWatches,
    frontmatter: Arc<dyn FrontmatterParser>,
    source_list: Arc<[IndexBuilderSource]>,
    data_dir: TempDir,
}

impl fmt::Debug for IndexHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexHarness")
            .field("root_registry", &self.root_registry)
            .field("data_dir", &self.data_dir.path())
            .finish_non_exhaustive()
    }
}

impl IndexHarness {
    /// Opens a fresh fixture with `docs` as its only source.
    pub fn new(root: &Path) -> Result<Self, Box<dyn Error + Send + Sync>> {
        Self::with_options(root, IndexHarnessOptions::default())
    }

    /// Opens the fixture with selected overrides, using the real adapters for the remaining ports.
    pub fn with_options(
        root: &Path,
        options: IndexHarnessOptions,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let root_registry = match options.root_registry {
            Some(registry) => registry,
            None => Arc::new(RootRegistry::of(vec![local_root("docs", root, true)?])?),
        };
        let data_dir = tempfile::Builder::new()
            .prefix("plainbase-index-state")
            .tempdir()?;
        let watches = FakeWatches::default();
        let source_list: Arc<[IndexBuilderSource]> = match options.sources {
            Some(sources) => sources,
            None => {
                let primary = root_registry.primary();
                let store = match options.content_store {
                    Some(store) => store,
                    None => Arc::new(
                        // The watcher needs private sentinel space. If state sits under the tree,
                        // exclude it from both scans and watches so database writes stay out of the index.
                        LocalContentStore::with_options(
                            root.to_owned(),
                            IgnoreRules::default(),
                            &[data_dir.path().to_owned()],
                            Arc::new(ContentPathPolicy::legacy()),
                        )?
                        .with_root_name(primary.name.clone())
                        .with_watch_data_dir(data_dir.path().to_owned())
                        .with_watch_backend(watches.factory()),
                    ),
                };
                let history = options
                    .history
                    .unwrap_or_else(|| Arc::new(NoOpHistoryProvider));
                vec![IndexBuilderSource::new(primary.clone(), store, history)]
            }
        }
        .into();
        // Rank and registered membership come from topology, even for roots outside the scan subset.
        let registered_roots = options.registered_roots_override.unwrap_or_else(|| {
            root_registry
                .roots()
                .iter()
                .map(|root| root.name.clone())
                .collect()
        });
        let policies = options.policies.unwrap_or_else(|| {
            allow_all_policies(root_registry.roots().iter().map(|root| root.name.clone()))
        });

        // The file-backed app database uses production's writable opener and per-thread transactions.
        // The in-memory driver behaves differently under concurrency.
        let app_db = Arc::new(DatabaseFactory::create_driver(
            &data_dir.path().join("plainbase.db"),
        )?);
        let id_map: Arc<dyn IdMapRepository> = Arc::new(SqliteIdMapRepository::new(app_db.clone()));
        let id_map = match options.decorate_id_map {
            Some(decorate) => decorate(id_map),
            None => id_map,
        };
        let aliases = Arc::new(SqliteUrlAliasRepository::new(app_db.clone()));
        let registry = Arc::new(UrlAliasRegistry::new(aliases.clone())?);
        let checkpoints: Arc<dyn PageCheckpointRepository> =
            Arc::new(SqlitePageCheckpointRepository::new(app_db.clone()));
        let retirements = Arc::new(SqliteRetirementRepository::new(app_db.clone()));
        let convergence = Arc::new(RootConvergence::new());
        // Use the repository that can actually apply a proof, also for the epochs that produce it.
        let epochs = Arc::new(ObservationEpoch::new(
            retirements.clone(),
            convergence.clone(),
        ));
        let availability = options
            .availability
            .unwrap_or_else(|| Arc::new(RootAvailability::new(Arc::new(SystemClock))));
        let limbo = Arc::new(RootLimbo::default());
        let bindings = Arc::new(BindingLatch::new(Arc::new(NoTopology)));
        let frontmatter = options
            .frontmatter_parser
            .unwrap_or_else(|| Arc::new(FrontmatterReader));
        let identity_provider = Arc::new(UuidV7IdProvider);
        let identity = Arc::new(PageIdentityService::new(identity_provider.clone()));

        // Search is enabled by default because production wires the search listener.
        let search_db = Arc::new(SearchDb::new(&data_dir.path().join("search.db"))?);
        let search_provider = Arc::new(Fts5SearchProvider::new(search_db.clone()));
        let retired_ids = id_map.clone();
        let is_retired = id_map.clone();
        let search_indexer = Arc::new(SearchIndexer::new(
            search_provider.clone(),
            SectionSplitter,
            move || retired_ids.retired_unbound_ids(),
            move |id| is_retired.is_retired_unbound(id),
            policies.clone(),
        ));
        // Checkpoint replacement comes first so a listener can see the snapshot's persisted URL paths.
        let mut listeners: Vec<Arc<dyn PublicationListener>> = vec![
            Arc::new(CheckpointListener(checkpoints.clone())),
            Arc::new(SearchListener(search_indexer.clone())),
        ];
        listeners.extend(options.listeners);
        let builder = Arc::new(IndexBuilder::new(
            source_list.to_vec(),
            &|root| {
                root_registry
                    .rank(root)
                    .map_or(-1, |rank| i32::try_from(rank).unwrap_or(i32::MAX))
            },
            IndexBuilderPorts {
                frontmatter_parser: frontmatter.clone(),
                renderer_factory: options.renderer_factory.unwrap_or_else(|| Arc::new(render)),
                identity: identity.clone(),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: id_map.clone(),
                alias_registry: registry.clone(),
                checkpoint: checkpoints.clone(),
                citations: CitationFactory,
                registered_roots,
                listeners,
                page_listeners: Vec::new(),
                search_indexer: Some(options.search_indexer.unwrap_or(search_indexer)),
                availability: availability.clone(),
                retirements: retirements.clone(),
                limbo: limbo.clone(),
                epochs: epochs.clone(),
                bindings: bindings.clone(),
                policies: policies.clone(),
            },
        )?);
        let search = SearchService::with_availability(
            search_provider.clone(),
            builder.clone(),
            availability.clone(),
            policies.clone(),
        );

        // Route fixtures seed roles and mint bearers on the same database that holds page identities.
        let api_token_repository = Arc::new(SqliteApiTokenRepository::new(app_db.clone()));
        let token_clock = options.token_clock.unwrap_or_else(|| Arc::new(SystemClock));
        let api_tokens = ApiTokenService::new(
            Arc::new(ApiTokenMinter::default()),
            Arc::new(TokenHasher),
            api_token_repository.clone(),
            token_clock.clone(),
        );
        // Human-auth fixtures share that database and its transaction runner for users, sessions and setup tokens.
        let session_repository = Arc::new(SqliteSessionRepository::new(app_db.clone()));
        let session_service = SessionService::new(
            Arc::new(SessionTokenMinter::with_hasher(TokenHasher)),
            Arc::new(TokenHasher),
            session_repository.clone(),
            Arc::new(SystemClock),
        );
        Ok(Self {
            resolver: Arc::new(PageRootResolver::new(
                id_map.clone(),
                root_registry.clone(),
                policies.clone(),
            )),
            absence: Arc::new(AbsenceClassifier::new(id_map.clone(), policies.clone())),
            dirty_pages: Arc::new(SqliteDirtyPageRepository::new(app_db.clone())),
            role_repository: Arc::new(SqliteRoleRepository::new(app_db.clone())),
            audit_repository: Arc::new(SqliteAuditRepository::new(app_db.clone())),
            proposal_repository: Arc::new(SqliteProposalRepository::new(app_db.clone())),
            user_repository: Arc::new(SqliteUserRepository::new(app_db.clone())),
            setup_token_repository: Arc::new(SqliteSetupTokenRepository::new(app_db.clone())),
            transaction_runner: app_db.clone(),
            root_registry,
            availability,
            policies,
            id_map,
            aliases,
            registry,
            checkpoints,
            retirements,
            api_token_repository,
            api_tokens,
            token_clock,
            session_repository,
            session_service,
            limbo,
            convergence,
            epochs,
            identity_provider,
            identity,
            bindings,
            builder,
            search,
            search_provider,
            frontmatter,
            source_list,
            search_db,
            watches,
            app_db,
            data_dir,
        })
    }

    /// Counts the session rows in the same database used by the session service.
    pub fn session_count_for_test(&self) -> Result<i64, StoreError> {
        self.app_db.autocommit(|connection| {
            // SQLite's COUNT always returns an integer, with no persisted value to coerce.
            connection
                .prepare_cached("SELECT count(*) FROM sessions")
                .and_then(|mut statement| statement.query_row([], |row| row.get(0)))
                .map_err(|error| StoreError::caused_by(error.to_string(), error))
        })
    }

    /// Returns the actual sources in caller order, before the builder's rank sort.
    pub fn actual_sources(&self) -> &[IndexBuilderSource] {
        &self.source_list
    }

    /// Finds a write store among the exact sources the builder scans.
    pub fn stores(&self, name: &RootName) -> io::Result<Arc<dyn ContentStore>> {
        store_for(&self.source_list, name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no store for root '{name}' in this harness"),
            )
        })
    }

    /// Declares watcher coverage for `root` before exercising observation-backed proofs.
    pub fn observe(&self, root: &RootName) -> Result<&Self, StoreError> {
        self.epochs.observing(root)?;
        Ok(self)
    }

    /// Builds the production write path over this fixture's stores and durable repositories.
    /// A primary override can inject a CAS failure while index reads still use the original store.
    pub fn write_pipeline(
        &self,
        history_hook: Option<Arc<dyn WriteHistoryHook>>,
        store: Option<Arc<dyn ContentStore>>,
        monitor: Option<Arc<ContentWriteMonitor>>,
    ) -> WritePipeline {
        let sources = self.source_list.clone();
        let primary = self.root_registry.primary().name.clone();
        WritePipeline::new(WritePipelinePorts {
            // A primary override must never divert writes addressed to a different root.
            stores: Arc::new(move |name| match &store {
                Some(store) if *name == primary => Ok(store.clone()),
                _ => store_for(&sources, name).ok_or_else(|| MissingRootStore(name.clone())),
            }),
            index_builder: self.builder.clone(),
            citations: CitationFactory,
            frontmatter_parser: self.frontmatter.clone(),
            dirty_pages: self.dirty_pages.clone(),
            id_map: self.id_map.clone(),
            alias_registry: self.registry.clone(),
            availability: self.availability.clone(),
            history_hook: history_hook.unwrap_or_else(|| Arc::new(NoWriteHistory)),
            policies: self.policies.clone(),
            monitor: monitor.unwrap_or_default(),
        })
    }

    /// Borrows the owned data directory containing the app and search databases.
    pub fn data_dir(&self) -> &Path {
        self.data_dir.path()
    }

    /// Closes both databases before removing their files, even if either close fails.
    pub fn close(self) -> Result<(), Box<dyn Error + Send + Sync>> {
        let search = self.search_db.close();
        let app = self.app_db.close();
        let removal = self.data_dir.close();
        search?;
        app?;
        removal?;
        Ok(())
    }
}

fn store_for(sources: &[IndexBuilderSource], name: &RootName) -> Option<Arc<dyn ContentStore>> {
    sources
        .iter()
        .find(|source| source.root.name == *name)
        .map(|source| source.store.clone())
}

fn render(view: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
    Box::new(PulldownRenderer::new(view))
}

struct CheckpointListener(Arc<dyn PageCheckpointRepository>);

impl PublicationListener for CheckpointListener {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(self.0.replace_from(snapshot, retired)?)
    }
}

struct SearchListener(Arc<SearchIndexer>);

impl PublicationListener for SearchListener {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        _retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(self.0.sync(snapshot)?)
    }
}

struct NoWriteHistory;

impl WriteHistoryHook for NoWriteHistory {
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

/// Describes a local fixture root. History comes from each source's provider, so this mode is inert.
pub fn local_root(name: &str, path: &Path, editable: bool) -> Result<Root, RootNameError> {
    Ok(Root::new(
        RootName::require(name)?,
        RootBackend::Local {
            path: path.to_owned(),
        },
        editable,
        HistoryMode::Off,
    ))
}

/// Allows all paths for the supplied distinct roots, in first-occurrence order.
pub fn allow_all_policies(
    roots: impl IntoIterator<Item = RootName>,
) -> IndexMap<RootName, Arc<ContentPathPolicy>> {
    let all = ContentPathPolicy::all();
    roots.into_iter().map(|root| (root, all.clone())).collect()
}

/// Seeds a fresh content tree and runs a test with it. The owned tree is cleaned up on every exit.
pub fn with_temp_tree<T, E: From<io::Error>>(
    seed: impl FnOnce(&Path) -> Result<(), E>,
    block: impl FnOnce(&Path) -> Result<T, E>,
) -> Result<T, E> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-index-test")
        .tempdir()?;
    seed(root.path())?;
    block(root.path())
}

/// Writes the exact UTF-8 fixture page and creates any missing parent directories.
pub fn write_page(root: &Path, relative_path: &str, content: &str) -> io::Result<()> {
    let target = root.join(relative_path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = File::create(target)?;
    let write = file.write_all(content.as_bytes());
    // Report close failures too, keeping the original error if the write itself failed.
    write.and(close_file(file))
}

/// Generates the small, representative page shared by the indexing and search scale fixtures.
pub fn page_content(n: i32) -> String {
    // Group sibling links by tens with signed division toward zero and keep the final newline.
    let sibling = (n / 10) * 10;
    format!(
        "---\ntitle: Page {n:03}\n---\n\n# Page {n:03}\n\n\
         Body text for page {n} with a [sibling link](page-{sibling:03}.md).\n\n\
         ## Details\n\nMore text.\n"
    )
}
