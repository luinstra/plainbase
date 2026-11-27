//! Composition of service profiles and their resources.
//! Port of `frameworks/koin/{Repository,Security,Index,Checkpoint,Search}Module.kt`.

use std::error::Error;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use indexmap::{IndexMap, IndexSet};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::ContentPathPolicy;
use plainbase_domain::kt::SystemClock;
use plainbase_domain::page::PageIndex;
use plainbase_domain::principal::{
    PasswordHasher, SessionTokenMinter, SetupTokenMinter, TokenMinter, TokenSecretHasher,
};
use plainbase_domain::repository::{
    ApiTokenRepository, AuditRepository, IdMapRepository, PageCheckpointRepository,
    ProposalRepository, RoleRepository, SessionRepository, SetupTokenRepository, StoreError,
    TransactionRunner, UserRepository,
};
use plainbase_domain::root::{RootName, RootedPageId};
use plainbase_domain::search::SearchProvider;
use plainbase_domain::service::{
    ApiTokenService, ProposalIdProvider, PublicationListener, SearchIndexer, SectionSplitter,
    UuidV7ProposalIdProvider,
};
use plainbase_guard::ObservedIndexRuntime;
use plainbase_lifecycle::{Closer, Phase, ServerResources};
use plainbase_security::{ApiTokenMinter, Argon2PasswordHasher, TokenHasher};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, SqlDelightApiTokenRepository, SqlDelightAuditRepository,
    SqlDelightProposalRepository, SqlDelightRoleRepository, SqlDelightSessionRepository,
    SqlDelightSetupTokenRepository, SqlDelightUserRepository,
};

use crate::runtime::{
    ContentRepositories, IndexRuntimeError, IndexRuntimeFactory, IndexRuntimeInputs, IndexSupport,
    ObservedIndexInputs, SourceObserver,
};

/// The serving repositories and transaction runner over one run-owned app database.
pub struct RepositoryModule {
    database: Arc<AppDb>,
    content: OnceLock<ContentRepositories>,
    pub api_tokens: Arc<dyn ApiTokenRepository>,
    pub proposals: Arc<dyn ProposalRepository>,
    pub roles: Arc<dyn RoleRepository>,
    pub audit: Arc<dyn AuditRepository>,
    pub users: Arc<dyn UserRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub setup_tokens: Arc<dyn SetupTokenRepository>,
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
        api_tokens: Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(&database))),
        proposals: Arc::new(SqlDelightProposalRepository::new(Arc::clone(&database))),
        roles: Arc::new(SqlDelightRoleRepository::new(Arc::clone(&database))),
        audit: Arc::new(SqlDelightAuditRepository::new(Arc::clone(&database))),
        users: Arc::new(SqlDelightUserRepository::new(Arc::clone(&database))),
        sessions: Arc::new(SqlDelightSessionRepository::new(Arc::clone(&database))),
        setup_tokens: Arc::new(SqlDelightSetupTokenRepository::new(Arc::clone(&database))),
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

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use plainbase_config::ConfigLoader;
    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::PageId;
    use plainbase_domain::repository::{DirtyPage, Stage};
    use plainbase_domain::root::RootedPath;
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
}
