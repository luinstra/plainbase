//! Request harness for REST integration tests.
//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/RestHarness.kt`.
//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/NativeRestWiring.kt`.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use axum::{Extension, Router};
use http::HeaderMap;
use indexmap::IndexMap;
use plainbase_cli::runtime::{IndexRuntimeInputs, ObservedIndexInputs};
use plainbase_cli::{
    RepositoryModule, SearchModule, SecurityModule, create_repository_module, index_module,
    index_support, proposal_id_provider, proxy_csrf_for_serving, search_module, security_module,
    serving_absence,
};
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::content::{ContentPathPolicy, TreePath};
use plainbase_domain::history::{CommitIdentity, HistoryError, HistoryProvider, HistoryProviders};
use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{CredentialError, PasswordHasher, Principal};
use plainbase_domain::repository::{
    IdMapRepository, NoRetirements, NoTopology, ProposalRepository, Role, StoreError, UserRow,
};
use plainbase_domain::root::{
    BindingLatch, ObservationEpoch, RootAvailability, RootConvergence, RootLimbo, RootName,
    RootRegistry, RootStoreEntry, RootStores, RootedPath,
};
use plainbase_domain::search::SearchProvider;
use plainbase_domain::service::{
    AbsenceClassifier, ApiTokenService, CitationFactory, CommitGlob, IdProvider, LoginService,
    MissingRootStore, PageRootResolver, PageService, PolicyService, ProposalAuthorLabeler,
    ProposalService, SearchService, SessionService, SetupService, SetupServicePorts,
    UuidV7IdProvider, WriteHistoryHook, WritePipeline, WritePipelinePorts,
};
use plainbase_domain::theming::{BundledThemeStylesheets, ThemeSelection, ThemeStylesheets};
use plainbase_fs::{LocalContentStore, LocalThemeStylesheets, close_file};
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::{
    GuardedAdminFacade, GuardedAdminFacadePorts, IndexProposalBaseReader, ObservedIndexRuntime,
    ServingRuntime, TreeJsonCache,
};
use plainbase_http::routes::{EmbeddedFrontend, embedded_theme_builtins};
use plainbase_http::{
    AuthServices, HttpAdmission, LoginRateLimiter, PrincipalExtraction, PrincipalExtractionError,
    READ_TIMEOUT, Resolved, RouteParts, TransportSettings, apply_layers, build_guarded_application,
    security_assembly,
};
use plainbase_lifecycle::{CleanupReport, ServerResources};
use plainbase_protocol::DiscussionTransportFacade;
use plainbase_security::{
    ApiTokenMinter, Argon2PasswordHasher, ProxyCsrf, SessionTokenMinter, SetupTokenMinter,
    TokenHasher, dummy_password_hash,
};
use plainbase_store::search::Fts5SearchProvider;
use plainbase_store::sqldelight::{AppDb, DatabaseFactory};
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, allow_all_policies, local_root};

pub type BoxError = Box<dyn Error + Send + Sync>;

pub type PrincipalOverride = Box<
    dyn Fn(&HeaderMap, &str) -> Result<PrincipalExtraction, PrincipalExtractionError> + Send + Sync,
>;
pub type HistoriesByRoot = Box<dyn Fn(&RootName) -> Arc<dyn HistoryProvider>>;

/// Test wiring overrides for the guarded route graph. Default policy is loopback development
/// behavior with builtin auth still mounted. Enforced tests must opt in and seed any required roles.
pub struct TestRouteOptions {
    pub write_pipeline: Option<WritePipeline>,
    pub history: Arc<dyn HistoryProvider>,
    pub histories_by_root: Option<HistoriesByRoot>,
    pub id_provider: Option<Arc<dyn IdProvider>>,
    pub enforced: bool,
    pub auth_mode: AuthMode,
    pub trusted_proxy_cidrs: Vec<String>,
    pub proxy_secret: Option<String>,
    pub proxy_identity_header: String,
    pub secure_cookie: bool,
    pub proxy_csrf: Option<ProxyCsrf>,
    pub mcp_allowed_hosts: Vec<String>,
    pub mcp_allowed_origins: Vec<String>,
    /// Exercises the real direct-commit policy with a test-supplied glob list.
    pub agent_direct_commit_globs: Vec<CommitGlob>,
    pub extract: Option<PrincipalOverride>,
    /// Replaces the watch coverage read by health checks. By default no root has degraded coverage.
    pub convergence: Option<Arc<RootConvergence>>,
    pub policies: Option<IndexMap<RootName, Arc<ContentPathPolicy>>>,
    /// Window tests can substitute a resolver over a fake identity repository.
    pub resolver: Option<Arc<PageRootResolver>>,
    /// Pair an overridden resolver with a classifier over the same identity repository so the
    /// guarded read can distinguish an unverified absence from a missing page.
    pub absence: Option<Arc<AbsenceClassifier>>,
    pub proposal_repository: Option<Arc<dyn ProposalRepository>>,
    pub auth_clock: Arc<dyn Clock>,
    pub themes: Option<Arc<dyn ThemeStylesheets>>,
}

impl Default for TestRouteOptions {
    fn default() -> Self {
        Self {
            write_pipeline: None,
            history: Arc::new(NoOpHistoryProvider),
            histories_by_root: None,
            id_provider: None,
            enforced: false,
            auth_mode: AuthMode::Builtin,
            trusted_proxy_cidrs: Vec::new(),
            proxy_secret: None,
            proxy_identity_header: PlainbaseConfig::DEFAULT_PROXY_IDENTITY_HEADER.to_owned(),
            secure_cookie: false,
            proxy_csrf: None,
            mcp_allowed_hosts: vec!["127.0.0.1".into(), "localhost".into()],
            mcp_allowed_origins: vec!["http://127.0.0.1".into(), "http://localhost".into()],
            agent_direct_commit_globs: Vec::new(),
            extract: None,
            convergence: None,
            policies: None,
            resolver: None,
            absence: None,
            proposal_repository: None,
            auth_clock: Arc::new(SystemClock),
            themes: None,
        }
    }
}

impl fmt::Debug for TestRouteOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestRouteOptions")
            .field("auth_mode", &self.auth_mode)
            .field("enforced", &self.enforced)
            .finish_non_exhaustive()
    }
}

/// Owns the real index, stores and FTS publication listener behind the guarded route fixture.
#[derive(Debug)]
pub struct RestHarness {
    /// Exposes the shared builder, identity state, checkpoints, retirements and liveness holders
    /// so tests can drive and inspect the same state that the mounted services see.
    pub index: IndexHarness,
    tree_json: OnceLock<TreeJsonCache>,
}

impl RestHarness {
    /// Seed stable page identities before the first rebuild synchronizes the search index.
    /// Returns the services separately so the caller can mount and drop its router before closing.
    pub fn new(
        root: &Path,
        seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
        options: TestRouteOptions,
    ) -> Result<(Self, RouteParts), BoxError> {
        let index = IndexHarness::with_options(
            root,
            IndexHarnessOptions {
                history: Some(options.history.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        let services = catch_unwind(AssertUnwindSafe(|| {
            seed(index.id_map.as_ref())?;
            index.builder.rebuild()?;
            test_route_context(&index, index.search_provider.clone(), options)
        }));
        match services {
            Ok(Ok(services)) => Ok((
                Self {
                    index,
                    tree_json: OnceLock::new(),
                },
                services,
            )),
            Ok(Err(error)) => {
                close_after_rest_failure(index.close());
                Err(error)
            }
            Err(panic) => {
                close_after_rest_failure(index.close());
                resume_unwind(panic)
            }
        }
    }

    pub fn search_provider(&self) -> &Arc<Fts5SearchProvider> {
        &self.index.search_provider
    }

    /// Exposes the same cache type as the read facade to test memo identity across snapshots.
    pub fn tree_json(&self) -> &TreeJsonCache {
        self.tree_json.get_or_init(|| {
            TreeJsonCache::new(
                self.index.builder.clone(),
                self.index.root_registry.clone(),
                self.index.availability.clone(),
            )
        })
    }

    pub fn close(self) -> Result<(), BoxError> {
        self.index.close()
    }
}

/// Runs requests against the router selected by the test, scoped to the disposable harness.
pub fn rest_test<T>(
    root: &Path,
    seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
    options: TestRouteOptions,
    mount: impl FnOnce(RouteParts) -> Result<Router, BoxError>,
    block: impl AsyncFnOnce(Router, &RestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let (harness, services) = RestHarness::new(root, seed, options)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let router = mount(services)?;
        runtime.block_on(block(router, &harness))
    }));
    // The runtime has joined its request work before we close databases, even on assertion unwind.
    let closed = harness.close();
    match outcome {
        Ok(Ok(value)) => closed.map(|()| value),
        Ok(Err(error)) => {
            close_after_rest_failure(closed);
            Err(error)
        }
        Err(panic) => {
            close_after_rest_failure(closed);
            resume_unwind(panic)
        }
    }
}

fn close_after_rest_failure(closed: Result<(), BoxError>) {
    if let Err(error) = closed {
        tracing::warn!(%error, "closing REST fixture after failure");
    }
}

/// In-process loopback client for a mounted route slice. Use `ServiceExt::oneshot` to receive
/// each response directly, including raw redirects. Requests still go through the common layers.
pub fn rest_client(router: Router) -> Result<Router, BoxError> {
    let admission = Arc::new(HttpAdmission::new());
    if !admission.arm()? {
        return Err(
            io::Error::other("REST fixture admission closed before mounting routes").into(),
        );
    }
    Ok(apply_layers(router, None, admission, None, READ_TIMEOUT)
        .layer(Extension(IpAddr::V4(Ipv4Addr::LOCALHOST))))
}

/// Builds the route context over the harness's real repos and policy choke point.
pub fn test_route_context(
    harness: &IndexHarness,
    search_provider: Arc<dyn SearchProvider>,
    options: TestRouteOptions,
) -> Result<RouteParts, BoxError> {
    let registry = &harness.root_registry;
    let discussion_roots = registry.clone();
    let editable_roots = registry.clone();
    let policy = Arc::new(
        PolicyService::new(
            harness.role_repository.clone(),
            harness.api_token_repository.clone(),
            harness.audit_repository.clone(),
            Arc::new(UuidV7IdProvider),
            options.auth_clock,
            options.enforced,
            move |root| {
                discussion_roots
                    .by_name(root)
                    .is_some_and(|root| root.discussions_enabled)
            },
        )
        .with_editable_of(move |root| {
            editable_roots
                .by_name(root)
                .is_some_and(|root| root.editable)
        }),
    );

    // Only sources the builder scans enter the route view. A configured root can still lack a store.
    let source_by_root: IndexMap<_, _> = harness
        .actual_sources()
        .iter()
        .map(|source| (&source.root.name, source))
        .collect();
    let mut stores = IndexMap::new();
    let mut histories = IndexMap::new();
    for root in registry.roots() {
        if let Some(source) = source_by_root.get(&root.name) {
            stores.insert(
                root.name.clone(),
                RootStoreEntry {
                    store: source.store.clone(),
                    manifests: source.manifests.clone(),
                },
            );
            let history = match &options.histories_by_root {
                Some(lookup) => lookup(&root.name),
                None if registry.is_primary(root) => options.history.clone(),
                None => Arc::new(NoOpHistoryProvider),
            };
            histories.insert(root.name.clone(), history);
        }
    }
    let stores = RootStores::new(stores);
    let policies = options.policies.unwrap_or_else(|| {
        allow_all_policies(registry.roots().iter().map(|root| root.name.clone()))
    });
    let resolver = options.resolver.unwrap_or_else(|| {
        Arc::new(PageRootResolver::new(
            harness.id_map.clone(),
            registry.clone(),
            policies.clone(),
        ))
    });
    let absence = options.absence.unwrap_or_else(|| {
        Arc::new(AbsenceClassifier::new(
            harness.id_map.clone(),
            policies.clone(),
        ))
    });
    let builder = harness.builder.clone();
    let availability = harness.availability.clone();
    let status_resolver = resolver.clone();
    let eligibility_resolver = resolver.clone();
    let proposal_service = Arc::new(ProposalService::new(
        options
            .proposal_repository
            .unwrap_or_else(|| harness.proposal_repository.clone()),
        CitationFactory,
        Arc::new(IndexProposalBaseReader::new(
            Box::new(move || builder.current()),
            Arc::new(stores.clone()),
            absence.clone(),
            policies.clone(),
        )),
        proposal_id_provider(),
        Arc::new(SystemClock),
        Box::new(move |root| status_resolver.status_of(root, &availability.current())),
        Box::new(move |target| eligibility_resolver.proposal_eligible(target)),
    ));
    let search_service = Arc::new(SearchService::with_availability(
        search_provider,
        harness.builder.clone(),
        harness.availability.clone(),
        policies.clone(),
    ));
    let serving = ServingRuntime {
        index: ObservedIndexRuntime {
            builder: harness.builder.clone(),
            registry: registry.clone(),
            stores,
            histories: HistoryProviders::new(histories),
            availability: harness.availability.clone(),
            convergence: options
                .convergence
                .unwrap_or_else(|| harness.convergence.clone()),
            limbo: harness.limbo.clone(),
            epochs: harness.epochs.clone(),
            bindings: harness.bindings.clone(),
            identity: harness.identity.clone(),
            id_provider: options
                .id_provider
                .unwrap_or_else(|| harness.identity_provider.clone()),
            alias_registry: harness.registry.clone(),
            policies,
        },
        page_service: Arc::new(PageService::new(
            harness.builder.clone(),
            harness.registry.clone(),
            CitationFactory,
        )),
        search_service,
        write_pipeline: Arc::new(
            options
                .write_pipeline
                .unwrap_or_else(|| harness.write_pipeline(None, None, None)),
        ),
        resolver,
        absence,
        proposal_service,
        proposal_labeler: Arc::new(ProposalAuthorLabeler::new(
            harness.api_token_repository.clone(),
            harness.user_repository.clone(),
        )),
        agent_direct_commit_globs: options.agent_direct_commit_globs,
        discussion_facade: None,
    };
    let mut config = PlainbaseConfig::new(
        ".".into(),
        ".".into(),
        PlainbaseConfig::DEFAULT_HOST.to_owned(),
        PlainbaseConfig::DEFAULT_PORT,
    );
    config.auth.mode = options.auth_mode;
    config.auth.trusted_proxy_cidrs = options.trusted_proxy_cidrs;
    config.auth.proxy_secret = options.proxy_secret;
    config.auth.proxy_identity_header = options.proxy_identity_header;
    let tokens = harness_api_tokens(harness);
    let auth = build_auth_services(harness, policy.clone(), tokens.clone(), None)?;
    let security = security_assembly(
        &config,
        policy,
        tokens,
        auth,
        match options.proxy_csrf {
            Some(csrf) => csrf,
            None => ProxyCsrf::new(vec![7; 32])?,
        },
    );
    let transport = TransportSettings {
        max_write_body_bytes: config.max_write_body_bytes,
        max_asset_bytes: config.max_asset_bytes,
        mcp_allowed_hosts: options.mcp_allowed_hosts,
        mcp_allowed_origins: options.mcp_allowed_origins,
        secure_cookie: options.secure_cookie,
    };
    let themes = match options.themes {
        Some(themes) => themes,
        None => Arc::new(BundledThemeStylesheets::new(embedded_theme_builtins(
            &EmbeddedFrontend::embedded(),
        )?)),
    };
    let context = build_guarded_application(&serving, security, transport, themes);
    Ok(match options.extract {
        Some(extract) => context.with_extract(extract),
        None => context,
    })
}

/// Builds the fixture's builtin auth services over the same repos and the shared admin policy.
/// The hasher override affects only login, including its dummy hash for unknown usernames.
pub fn auth_services(
    harness: &IndexHarness,
    policy: Arc<PolicyService>,
    login_password_hasher: Option<Arc<dyn PasswordHasher>>,
) -> Result<AuthServices, CredentialError> {
    build_auth_services(
        harness,
        policy,
        harness_api_tokens(harness),
        login_password_hasher,
    )
}

fn harness_api_tokens(harness: &IndexHarness) -> Arc<ApiTokenService> {
    Arc::new(ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        Arc::new(TokenHasher),
        harness.api_token_repository.clone(),
        harness.token_clock.clone(),
    ))
}

fn build_auth_services(
    harness: &IndexHarness,
    policy: Arc<PolicyService>,
    tokens: Arc<ApiTokenService>,
    login_password_hasher: Option<Arc<dyn PasswordHasher>>,
) -> Result<AuthServices, CredentialError> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let password_hasher: Arc<dyn PasswordHasher> = Arc::new(Argon2PasswordHasher::new());
    let token_hasher = Arc::new(TokenHasher);
    // The harness exposes owned services, so rebuild the same session wiring over its shared rows.
    let session = Arc::new(SessionService::new(
        Arc::new(SessionTokenMinter::with_hasher(TokenHasher)),
        token_hasher.clone(),
        harness.session_repository.clone(),
        clock.clone(),
    ));
    let setup = Arc::new(SetupService::new(SetupServicePorts {
        minter: Arc::new(SetupTokenMinter::with_hasher(TokenHasher)),
        hasher: token_hasher,
        setup_tokens: harness.setup_token_repository.clone(),
        users: harness.user_repository.clone(),
        sessions: session.clone(),
        password_hasher: password_hasher.clone(),
        id_provider: Arc::new(UuidV7IdProvider),
        transactions: harness.transaction_runner.clone(),
        clock: clock.clone(),
    }));
    let admin = Arc::new(GuardedAdminFacade::new(GuardedAdminFacadePorts {
        policy,
        users: harness.user_repository.clone(),
        roles: harness.role_repository.clone(),
        setup: setup.clone(),
        sessions: session.clone(),
        password_hasher: password_hasher.clone(),
        id_provider: Arc::new(UuidV7IdProvider),
        transactions: harness.transaction_runner.clone(),
        clock,
        tokens,
        audit: harness.audit_repository.clone(),
    }));
    let login_hasher = login_password_hasher.unwrap_or(password_hasher);
    let dummy_hash = dummy_password_hash(login_hasher.as_ref())?;
    let login = Arc::new(LoginService::new(
        harness.user_repository.clone(),
        login_hasher,
        session.clone(),
        harness.transaction_runner.clone(),
        dummy_hash,
    ));
    Ok(AuthServices {
        session,
        login,
        setup,
        admin,
        rate_limiter: Arc::new(LoginRateLimiter::new()),
    })
}

/// Test principal source for route matrices that still use the real facade gates.
pub fn fixed_principal(
    principal: Principal,
) -> impl Fn(&HeaderMap, &str) -> Result<PrincipalExtraction, PrincipalExtractionError> + Send + Sync
{
    move |_, _| {
        Ok(PrincipalExtraction::Resolved(Resolved::without_source(
            principal.clone(),
        )))
    }
}

/// Apply the test overrides to the assembled guarded graph before sealing its router state.
/// `None` keeps the existing discussion transport, while `Some(None)` clears it.
pub fn with_extract(
    parts: RouteParts,
    extract: impl Fn(&HeaderMap, &str) -> Result<PrincipalExtraction, PrincipalExtractionError>
    + Send
    + Sync
    + 'static,
    discussions: Option<Option<Arc<dyn DiscussionTransportFacade>>>,
    write_body_cap: Option<i64>,
) -> RouteParts {
    let mut parts = parts.with_extract(extract);
    if let Some(discussions) = discussions {
        parts = parts.with_discussions(discussions);
    }
    if let Some(write_body_cap) = write_body_cap {
        parts = parts.with_write_body_cap(write_body_cap);
    }
    parts
}

/// Resolve a live id only when one root claims it. Tests with multiple claimants must inspect
/// each root explicitly so the assertion cannot silently select one binding.
pub fn live_path_of(
    id_map: &dyn IdMapRepository,
    id: PageId,
) -> Result<Option<RootedPath>, StoreError> {
    let roots = id_map.roots_holding_id(id)?;
    let [root] = roots.as_slice() else {
        return Ok(None);
    };
    Ok(id_map
        .binding_in_root(root, id)?
        .map(|binding| binding.path))
}

/// Seeds for the native REST fixture. Raw pages are written after UTF-8 pages so they can
/// replace the bytes at the same path.
pub struct NativeRestOptions<'a> {
    pub pages: IndexMap<&'a str, &'a str>,
    pub raw_pages: IndexMap<&'a str, &'a [u8]>,
    /// Username and password for a builtin admin inserted before requests run.
    pub seed_admin: Option<(&'a str, &'a str)>,
    pub auth_mode: AuthMode,
    pub seed_proxy_admin: Option<&'a str>,
    pub agent_direct_commit_globs: Vec<CommitGlob>,
}

impl Default for NativeRestOptions<'_> {
    fn default() -> Self {
        Self {
            pages: IndexMap::new(),
            raw_pages: IndexMap::new(),
            seed_admin: None,
            auth_mode: AuthMode::Builtin,
            seed_proxy_admin: None,
            agent_direct_commit_globs: Vec::new(),
        }
    }
}

impl fmt::Debug for NativeRestOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeRestOptions")
            .field("auth_mode", &self.auth_mode)
            .finish_non_exhaustive()
    }
}

/// Runs a test with the guarded REST graph over a disposable content tree, an in-memory app
/// DB and a file-backed search DB. Mount and finish all requests inside `block`.
pub fn with_rest_services<T>(
    options: NativeRestOptions<'_>,
    block: impl FnOnce(RouteParts) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let content = tempfile::Builder::new()
        .prefix("pb-native-rest")
        .tempdir()?;
    let data = tempfile::Builder::new()
        .prefix("pb-native-rest-data")
        .tempdir()?;
    let mut resources = ServerResources::new();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let parts = native_rest_parts(content.path(), data.path(), options, &mut resources)?;
        block(parts)
    }));

    // Even an assertion unwinding out of a test must close search, then app state, before
    // removing the fixture directories.
    let databases = resources.shutdown();
    let content_removed = content.close();
    let data_removed = data.close();
    // Directory removal is outside the database and callback scope, so its error takes precedence.
    content_removed?;
    data_removed?;
    finish_rest_callback(outcome, databases)
}

fn finish_rest_callback<T>(
    outcome: std::thread::Result<Result<T, BoxError>>,
    databases: CleanupReport,
) -> Result<T, BoxError> {
    let close = (!databases.is_clean()).then(|| {
        format!(
            "closing REST fixture databases failed: {:?}",
            databases.failures()
        )
    });
    match (outcome, close) {
        (Ok(result), None) => result,
        (Ok(Ok(_)), Some(close)) => Err(io::Error::other(close).into()),
        (Ok(Err(primary)), Some(close)) => Err(Box::new(RestCallbackFailure { primary, close })),
        (Err(panic), close) => {
            if let Some(close) = close {
                eprintln!("{close}");
            }
            resume_unwind(panic)
        }
    }
}

#[derive(Debug)]
struct RestCallbackFailure {
    primary: BoxError,
    close: String,
}

impl fmt::Display for RestCallbackFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}\n{}", self.primary, self.close)
    }
}

impl Error for RestCallbackFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.primary.as_ref())
    }
}

#[test]
fn rest_callback_failure_retains_both_database_close_failures() {
    use plainbase_lifecycle::CleanupDomain;

    let databases = ServerResources::new().shutdown();
    databases.record(CleanupDomain::Resource, "search close failed");
    databases.record(CleanupDomain::Resource, "app close failed");
    let result = finish_rest_callback::<()>(Ok(Err("callback failed".into())), databases);
    let error = result.expect_err("callback failure");
    assert_eq!(error.source().unwrap().to_string(), "callback failed");
    let diagnostic = error.to_string();
    assert!(diagnostic.starts_with("callback failed\n"));
    assert!(diagnostic.contains("search close failed"));
    assert!(diagnostic.contains("app close failed"));
}

#[test]
fn rest_callback_panic_and_close_failure_are_preserved() -> Result<(), BoxError> {
    use plainbase_lifecycle::CleanupDomain;

    const CHILD: &str = "PLAINBASE_TEST_REST_CALLBACK_PANIC_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let outcome = catch_unwind(|| panic!("callback panicked"));
        let databases = ServerResources::new().shutdown();
        databases.record(CleanupDomain::Resource, "search close failed");
        let panic = catch_unwind(AssertUnwindSafe(|| {
            finish_rest_callback::<()>(outcome, databases)
        }))
        .expect_err("the callback panic must resume");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"callback panicked"));
        return Ok(());
    }

    // Libtest prints captured test output on stdout, apart from raw process stderr.
    let thread = std::thread::current();
    let name = thread.name().expect("libtest test name");
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", name, "--show-output"])
        .env(CHILD, "1")
        .env_remove("RUST_TEST_NOCAPTURE")
        .output()?;
    let captured = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{captured}");
    assert!(
        captured.lines().any(
            |line| line.starts_with("closing REST fixture databases failed:")
                && line.contains("search close failed")
        ),
        "{captured}"
    );
    Ok(())
}

fn native_rest_parts(
    content: &Path,
    data: &Path,
    options: NativeRestOptions<'_>,
    resources: &mut ServerResources,
) -> Result<RouteParts, BoxError> {
    let pages = options
        .pages
        .into_iter()
        .map(|(relative, body)| (relative, body.as_bytes()));
    for (relative, bytes) in pages.chain(options.raw_pages) {
        let target = content.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::create(target)?;
        file.write_all(bytes).and(close_file(file))?;
    }

    let mut config = PlainbaseConfig::new(
        content.to_owned(),
        data.to_owned(),
        PlainbaseConfig::DEFAULT_HOST.to_owned(),
        PlainbaseConfig::DEFAULT_PORT,
    );
    config.auth.mode = options.auth_mode;
    // The loopback test client is secure enough to present the proxy identity and secret.
    if options.auth_mode == AuthMode::Proxy {
        config.auth.proxy_secret = Some("native-proxy-secret".to_owned());
    }
    let repositories = create_repository_module(
        &config,
        resources,
        |_| DatabaseFactory::create_in_memory_driver(),
        AppDb::close,
    )?;
    let registry = Arc::new(RootRegistry::of(vec![local_root("docs", content, true)?])?);
    let root = registry.primary().name.clone();
    let store = Arc::new(LocalContentStore::new(content.to_owned())?.with_root_name(root.clone()));
    let policies = allow_all_policies([root.clone()]);
    let support = index_support(repositories.content_repositories())?;
    // The builder, search indexer and write pipeline share one identity map.
    let search = search_module(
        &config,
        resources,
        Arc::clone(&support.id_map),
        policies.clone(),
    )?;
    let frontmatter_parser = Arc::clone(&support.frontmatter_parser);
    let convergence = Arc::new(RootConvergence::new());
    let retirements = Arc::new(NoRetirements);
    let history: Arc<dyn HistoryProvider> = Arc::new(NoOpHistoryProvider);
    let index = index_module(
        IndexRuntimeInputs {
            registry: Arc::clone(&registry),
            policies,
            stores: RootStores::new(IndexMap::from([(
                root.clone(),
                RootStoreEntry {
                    store,
                    manifests: None,
                },
            )])),
            support,
            retirements: retirements.clone(),
            search_indexer: Some(Arc::clone(&search.indexer)),
        },
        ObservedIndexInputs {
            histories: IndexMap::from([(root, history)]),
            availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
            limbo: Arc::new(RootLimbo::default()),
            epochs: Arc::new(ObservationEpoch::new(retirements, Arc::clone(&convergence))),
            convergence,
            bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
            listeners: Vec::new(),
            page_listeners: Vec::new(),
        },
        None,
        None,
    )?;
    // The same publication listener used by serving synchronizes FTS before the test starts.
    index.builder.rebuild()?;

    let credentials = security_module(Arc::clone(&repositories.api_tokens));
    let policy = Arc::new(PolicyService::new(
        Arc::clone(&repositories.roles),
        Arc::clone(&repositories.api_tokens),
        Arc::clone(&repositories.audit),
        Arc::new(UuidV7IdProvider),
        Arc::new(SystemClock),
        // Builtin smokes use the open development policy. A proxy user needs a real role row.
        options.auth_mode == AuthMode::Proxy,
        move |root| {
            registry
                .by_name(root)
                .is_some_and(|root| root.discussions_enabled)
        },
    ));
    let auth = native_rest_auth(&repositories, &credentials, Arc::clone(&policy))?;
    if let Some((username, password)) = options.seed_admin {
        let now = SystemClock.now();
        let id = UuidV7IdProvider.next().value();
        let password_hash = credentials
            .password_hasher
            .hash(&password.encode_utf16().collect::<Vec<_>>())?;
        repositories.users.insert(UserRow {
            id: id.clone(),
            username: username.to_owned(),
            password_hash,
            display_name: None,
            disabled: false,
            created_at: now,
            updated_at: now,
        })?;
        repositories
            .roles
            .upsert("builtin", &id, Role::Admin, now)?;
    }
    if let Some(subject) = options.seed_proxy_admin {
        repositories
            .roles
            .upsert("proxy", subject, Role::Admin, SystemClock.now())?;
    }

    let write_stores = index.stores.clone();
    let write_pipeline = WritePipeline::new(WritePipelinePorts {
        stores: Arc::new(move |root| {
            write_stores
                .find(root)
                .cloned()
                .ok_or_else(|| MissingRootStore(root.clone()))
        }),
        index_builder: Arc::clone(&index.builder),
        citations: CitationFactory,
        frontmatter_parser,
        dirty_pages: Arc::clone(&repositories.content_repositories().dirty_pages),
        id_map: Arc::clone(&repositories.content_repositories().id_map),
        alias_registry: Arc::clone(&index.alias_registry),
        availability: Arc::clone(&index.availability),
        history_hook: Arc::new(NoWriteHistory),
        policies: index.policies.clone(),
        monitor: Arc::default(),
    });
    let serving = native_serving_runtime(
        index,
        &repositories,
        &search,
        write_pipeline,
        options.agent_direct_commit_globs,
    );
    let security = security_assembly(
        &config,
        policy,
        credentials.api_token_service,
        auth,
        // Use the real app metadata key load and persistence path, even outside proxy mode.
        proxy_csrf_for_serving(&repositories)?,
    );
    let transport = TransportSettings {
        max_write_body_bytes: config.max_write_body_bytes,
        max_asset_bytes: config.max_asset_bytes,
        mcp_allowed_hosts: vec!["127.0.0.1".into(), "localhost".into()],
        mcp_allowed_origins: vec!["http://127.0.0.1".into(), "http://localhost".into()],
        secure_cookie: false,
    };
    let themes = Arc::new(LocalThemeStylesheets::new(
        config.data_dir,
        ThemeSelection::BUNDLED,
        embedded_theme_builtins(&EmbeddedFrontend::embedded())?,
    ));
    Ok(build_guarded_application(
        &serving, security, transport, themes,
    ))
}

fn native_rest_auth(
    repositories: &RepositoryModule,
    credentials: &SecurityModule,
    policy: Arc<PolicyService>,
) -> Result<AuthServices, plainbase_domain::principal::CredentialError> {
    let session = Arc::new(SessionService::new(
        Arc::clone(&credentials.session_token_minter),
        Arc::clone(&credentials.token_hasher),
        Arc::clone(&repositories.sessions),
        Arc::new(SystemClock),
    ));
    let setup = Arc::new(SetupService::new(SetupServicePorts {
        minter: Arc::clone(&credentials.setup_token_minter),
        hasher: Arc::clone(&credentials.token_hasher),
        setup_tokens: Arc::clone(&repositories.setup_tokens),
        users: Arc::clone(&repositories.users),
        sessions: Arc::clone(&session),
        password_hasher: Arc::clone(&credentials.password_hasher),
        id_provider: Arc::new(UuidV7IdProvider),
        transactions: Arc::clone(&repositories.transactions),
        clock: Arc::new(SystemClock),
    }));
    let login = Arc::new(LoginService::new(
        Arc::clone(&repositories.users),
        Arc::clone(&credentials.password_hasher),
        Arc::clone(&session),
        Arc::clone(&repositories.transactions),
        dummy_password_hash(credentials.password_hasher.as_ref())?,
    ));
    let admin = Arc::new(GuardedAdminFacade::new(GuardedAdminFacadePorts {
        policy,
        users: Arc::clone(&repositories.users),
        roles: Arc::clone(&repositories.roles),
        setup: Arc::clone(&setup),
        sessions: Arc::clone(&session),
        password_hasher: Arc::clone(&credentials.password_hasher),
        id_provider: Arc::new(UuidV7IdProvider),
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

fn native_serving_runtime(
    index: ObservedIndexRuntime,
    repositories: &RepositoryModule,
    search: &SearchModule,
    write_pipeline: WritePipeline,
    agent_direct_commit_globs: Vec<CommitGlob>,
) -> ServingRuntime {
    let resolver = Arc::new(PageRootResolver::new(
        Arc::clone(&repositories.content_repositories().id_map),
        Arc::clone(&index.registry),
        index.policies.clone(),
    ));
    let absence = serving_absence(repositories, &index);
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
        CitationFactory,
        proposal_base,
        proposal_id_provider(),
        Arc::new(SystemClock),
        Box::new(move |root| status_resolver.status_of(root, &availability.current())),
        Box::new(move |target| eligibility_resolver.proposal_eligible(target)),
    ));
    ServingRuntime {
        page_service: Arc::new(PageService::new(
            Arc::clone(&index.builder),
            Arc::clone(&index.alias_registry),
            CitationFactory,
        )),
        search_service: Arc::new(SearchService::with_availability(
            Arc::clone(&search.provider),
            Arc::clone(&index.builder),
            Arc::clone(&index.availability),
            index.policies.clone(),
        )),
        index,
        write_pipeline: Arc::new(write_pipeline),
        resolver,
        absence,
        proposal_service,
        proposal_labeler: Arc::new(ProposalAuthorLabeler::new(
            Arc::clone(&repositories.api_tokens),
            Arc::clone(&repositories.users),
        )),
        agent_direct_commit_globs,
        discussion_facade: None,
    }
}

struct NoWriteHistory;

impl WriteHistoryHook for NoWriteHistory {
    fn commit(
        &self,
        _: &RootName,
        _: &TreePath,
        _: &[u8],
        _: Option<&CommitIdentity>,
        _: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Ok(None)
    }
}
