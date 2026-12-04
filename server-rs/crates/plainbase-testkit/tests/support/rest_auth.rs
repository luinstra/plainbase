//! REST harness for authentication, sessions, and credential handling.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::response::Response;
use axum::{Extension, Router};
use http::{HeaderValue, Request, Uri, header};
use indexmap::IndexMap;
use plainbase_cli::proposal_id_provider;
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::compat::{Clock, SystemClock, error_chain};
use plainbase_domain::history::{HistoryProvider, HistoryProviders};
use plainbase_domain::principal::{CredentialError, PasswordHasher};
use plainbase_domain::repository::{
    AgentMode, Role, RoleRepository, StoreError, UserRepository, UserRow,
};
use plainbase_domain::root::{RootStoreEntry, RootStores};
use plainbase_domain::service::{
    ApiTokenService, CitationFactory, IdProvider, PageService, PolicyService,
    ProposalAuthorLabeler, ProposalService, SearchService, SessionService, SetupService,
    UuidV7IdProvider,
};
use plainbase_domain::theming::BundledThemeStylesheets;
use plainbase_fs::close_file;
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::{IndexProposalBaseReader, ObservedIndexRuntime, ServingRuntime};
use plainbase_http::routes::{EmbeddedFrontend, embedded_theme_builtins};
use plainbase_http::{
    LocalAuthority, LoginRateLimiter, RouteParts, TransportSettings, build_guarded_application,
    security_assembly,
};
use plainbase_security::{ApiTokenMinter, Argon2PasswordHasher, ProxyCsrf, TokenHasher};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_testkit::IndexHarness;
use serde_json::value::RawValue;
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime, Time};
use tower::ServiceExt;

use super::rest::{BoxError, PrincipalOverride, auth_services};

const LOCAL_ADDRESS: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 8080);

/// Auth mode chooses the default policy enforcement. Tests may override the policy independently.
pub struct AuthRouteOptions {
    pub auth_mode: AuthMode,
    pub enforced: Option<bool>,
    pub proxy_secret: Option<String>,
    pub trusted_proxy_cidrs: Vec<String>,
    pub proxy_csrf_key: Vec<u8>,
    pub extract: Option<PrincipalOverride>,
    pub login_password_hasher: Option<Arc<dyn PasswordHasher>>,
    pub login_rate_limiter: Option<Arc<LoginRateLimiter>>,
}

impl Default for AuthRouteOptions {
    fn default() -> Self {
        Self {
            auth_mode: AuthMode::Builtin,
            enforced: None,
            proxy_secret: None,
            trusted_proxy_cidrs: Vec::new(),
            proxy_csrf_key: vec![7; 32],
            extract: None,
            login_password_hasher: None,
            login_rate_limiter: None,
        }
    }
}

impl fmt::Debug for AuthRouteOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthRouteOptions")
            .field("auth_mode", &self.auth_mode)
            .field("enforced", &self.enforced)
            .finish_non_exhaustive()
    }
}

/// Owns the real SQLite auth repos and reports on the same state as the guarded routes.
#[derive(Debug)]
pub struct AuthRouteHarness {
    index: IndexHarness,
    fast_hasher: Argon2PasswordHasher,
    setup: Arc<SetupService>,
    pub proxy_csrf: ProxyCsrf,
    route_search_db: Arc<SearchDb>,
    root: TempDir,
}

impl AuthRouteHarness {
    /// The caller owns the route parts so it can select the routes and drop them before close.
    pub fn new(options: AuthRouteOptions) -> Result<(Self, RouteParts), BoxError> {
        let root = tempfile::Builder::new()
            .prefix("plainbase-auth-route")
            .tempdir()?;
        let content = root.path().join("content");
        fs::create_dir(&content)?;
        let index = IndexHarness::new(&content)?;
        let result = catch_unwind(AssertUnwindSafe(|| {
            // Auth route search gets its own disposable FTS provider, separate from index rebuilds.
            let search = Arc::new(SearchDb::new(&root.path().join("search.db"))?);
            let hasher = Argon2PasswordHasher::with_params(256, 1, 1, 16, 32)?;
            // The signer is stateless. A proof minted directly by the fixture uses the route's key.
            let signer = ProxyCsrf::new(options.proxy_csrf_key.clone())?;
            let (parts, setup) = auth_route_parts(&index, &content, search.clone(), options)?;
            index.builder.rebuild()?;
            Ok((parts, setup, search, hasher, signer))
        }));
        match result {
            Ok(Ok((parts, setup, search, hasher, signer))) => Ok((
                Self {
                    index,
                    fast_hasher: hasher,
                    setup,
                    proxy_csrf: signer,
                    route_search_db: search,
                    root,
                },
                parts,
            )),
            Ok(Err(error)) => {
                log_auth_close_failure(index.close());
                Err(error)
            }
            Err(panic) => {
                log_auth_close_failure(index.close());
                resume_unwind(panic)
            }
        }
    }

    pub fn session_service(&self) -> &SessionService {
        &self.index.session_service
    }

    pub fn session_count_for_test(&self) -> Result<i64, StoreError> {
        self.index.session_count_for_test()
    }

    /// Seed a builtin account and grant its role without going through the public setup endpoint.
    pub fn seed_user(
        &self,
        username: &str,
        password: &str,
        role: Role,
        disabled: bool,
    ) -> Result<String, BoxError> {
        let id = UuidV7IdProvider.next().value();
        let now = SystemClock.now();
        let password_hash = self
            .fast_hasher
            .hash(&password.encode_utf16().collect::<Vec<_>>())?;
        self.index.user_repository.insert(UserRow {
            id: id.clone(),
            username: username.to_owned(),
            password_hash,
            display_name: None,
            disabled,
            created_at: now,
            updated_at: now,
        })?;
        self.index
            .role_repository
            .upsert("builtin", &id, role, now)?;
        Ok(id)
    }

    pub fn seed_proxy_role(&self, subject: &str, role: Role) -> Result<(), StoreError> {
        self.grant_role("proxy", subject, role)
    }

    /// Supports a route test that substitutes a fixed identity at extraction.
    pub fn grant_role(
        &self,
        issuer: &str,
        external_id: &str,
        role: Role,
    ) -> Result<(), StoreError> {
        self.index
            .role_repository
            .upsert(issuer, external_id, role, SystemClock.now())
    }

    pub fn issue_proxy_csrf(&self) -> Result<String, CredentialError> {
        self.proxy_csrf.issue()
    }

    pub fn mint_bootstrap_token(&self) -> Result<String, StoreError> {
        Ok(self.setup.mint_bootstrap_token()?.plaintext)
    }

    pub fn mint_agent_token(&self, mode: AgentMode) -> Result<String, StoreError> {
        Ok(self.index.api_tokens.mint("ci", mode, None)?.plaintext)
    }

    /// Publish a fixture page and return its assigned identity and current content hash.
    pub fn seed_page(&self, relative_path: &str, body: &str) -> Result<(String, String), BoxError> {
        let target = self.root.path().join("content").join(relative_path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::create(target)?;
        file.write_all(body.as_bytes()).and(close_file(file))?;
        self.index.builder.rebuild()?;
        let stem = relative_path.strip_suffix(".md").unwrap_or(relative_path);
        let snapshot = self.index.builder.current();
        let page = snapshot
            .pages()
            .iter()
            .find(|page| {
                let path = page.path.value();
                path == stem || path == relative_path
            })
            .ok_or_else(|| io::Error::other(format!("no indexed page for {relative_path}")))?;
        Ok((page.id.value(), page.content_hash.clone()))
    }

    pub fn close(self) -> Result<(), BoxError> {
        let search = self.route_search_db.close();
        let index = self.index.close();
        let removal = self.root.close();
        search?;
        index?;
        removal?;
        Ok(())
    }
}

fn auth_route_parts(
    index: &IndexHarness,
    content: &Path,
    search_db: Arc<SearchDb>,
    options: AuthRouteOptions,
) -> Result<(RouteParts, Arc<SetupService>), BoxError> {
    let policy = Arc::new(PolicyService::new(
        index.role_repository.clone(),
        index.api_token_repository.clone(),
        index.audit_repository.clone(),
        Arc::new(UuidV7IdProvider),
        Arc::new(SystemClock),
        options
            .enforced
            .unwrap_or(options.auth_mode != AuthMode::Off),
        |_| true,
    ));
    let mut auth = auth_services(index, policy.clone(), options.login_password_hasher)?;
    if let Some(limiter) = options.login_rate_limiter {
        auth.rate_limiter = limiter;
    }
    let setup = auth.setup.clone();
    let tokens = Arc::new(ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        Arc::new(TokenHasher),
        index.api_token_repository.clone(),
        index.token_clock.clone(),
    ));
    let mut config = PlainbaseConfig::new(
        content.to_owned(),
        content.join("auth-fixture-data"),
        PlainbaseConfig::DEFAULT_HOST.into(),
        i32::from(LOCAL_ADDRESS.port()),
    );
    config.auth.mode = options.auth_mode;
    config.auth.trusted_proxy_cidrs = options.trusted_proxy_cidrs;
    config.auth.proxy_secret = options.proxy_secret;
    let security = security_assembly(
        &config,
        policy,
        tokens,
        auth,
        ProxyCsrf::new(options.proxy_csrf_key)?,
    );
    let transport = TransportSettings {
        max_write_body_bytes: config.max_write_body_bytes,
        max_asset_bytes: config.max_asset_bytes,
        mcp_allowed_hosts: vec!["127.0.0.1".into(), "localhost".into()],
        mcp_allowed_origins: vec!["http://127.0.0.1".into(), "http://localhost".into()],
        secure_cookie: false,
    };
    let themes = Arc::new(BundledThemeStylesheets::new(embedded_theme_builtins(
        &EmbeddedFrontend::embedded(),
    )?));
    let parts = build_guarded_application(
        &serving_runtime(index, search_db)?,
        security,
        transport,
        themes,
    );
    let parts = match options.extract {
        Some(extract) => parts.with_extract(extract),
        None => parts,
    };
    Ok((parts, setup))
}

fn serving_runtime(
    index: &IndexHarness,
    search_db: Arc<SearchDb>,
) -> Result<ServingRuntime, BoxError> {
    let primary = index.root_registry.primary().name.clone();
    let stores = RootStores::new(IndexMap::from([(
        primary.clone(),
        RootStoreEntry {
            store: index.stores(&primary)?,
            manifests: None,
        },
    )]));
    let histories = HistoryProviders::new(IndexMap::from([(
        primary,
        Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
    )]));
    let builder = index.builder.clone();
    let resolver = index.resolver.clone();
    let eligibility = index.resolver.clone();
    let availability = index.availability.clone();
    let proposal_service = Arc::new(ProposalService::new(
        index.proposal_repository.clone(),
        CitationFactory,
        Arc::new(IndexProposalBaseReader::new(
            Box::new(move || builder.current()),
            Arc::new(stores.clone()),
            index.absence.clone(),
            index.policies.clone(),
        )),
        proposal_id_provider(),
        Arc::new(SystemClock),
        Box::new(move |root| resolver.status_of(root, &availability.current())),
        Box::new(move |proposal| eligibility.proposal_eligible(proposal)),
    ));
    Ok(ServingRuntime {
        index: ObservedIndexRuntime {
            builder: index.builder.clone(),
            registry: index.root_registry.clone(),
            stores,
            histories,
            availability: index.availability.clone(),
            convergence: index.convergence.clone(),
            limbo: index.limbo.clone(),
            epochs: index.epochs.clone(),
            bindings: index.bindings.clone(),
            identity: index.identity.clone(),
            id_provider: index.identity_provider.clone(),
            alias_registry: index.registry.clone(),
            policies: index.policies.clone(),
        },
        page_service: Arc::new(PageService::new(
            index.builder.clone(),
            index.registry.clone(),
            CitationFactory,
        )),
        search_service: Arc::new(SearchService::with_availability(
            Arc::new(Fts5SearchProvider::new(search_db)),
            index.builder.clone(),
            index.availability.clone(),
            index.policies.clone(),
        )),
        write_pipeline: Arc::new(index.write_pipeline(None, None, None)),
        resolver: index.resolver.clone(),
        absence: index.absence.clone(),
        proposal_service,
        proposal_labeler: Arc::new(ProposalAuthorLabeler::new(
            index.api_token_repository.clone(),
            index.user_repository.clone(),
        )),
        agent_direct_commit_globs: Vec::new(),
        discussion_facade: None,
    })
}

/// Run a mounted auth slice over an in-process loopback connection.
pub fn auth_route_test<T>(
    options: AuthRouteOptions,
    mount: impl FnOnce(RouteParts) -> Result<Router, BoxError>,
    block: impl AsyncFnOnce(Router, &AuthRouteHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let (harness, parts) = AuthRouteHarness::new(options)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let client = mount(parts)?.layer(Extension(LocalAuthority(LOCAL_ADDRESS)));
        runtime.block_on(block(client, &harness))
    }));
    // The router and its blocking work have been dropped before closing the fixture databases.
    let closed = harness.close();
    match outcome {
        Ok(Ok(value)) => closed.map(|()| value),
        Ok(Err(error)) => {
            log_auth_close_failure(closed);
            Err(error)
        }
        Err(panic) => {
            log_auth_close_failure(closed);
            resume_unwind(panic)
        }
    }
}

fn log_auth_close_failure(closed: Result<(), BoxError>) {
    if let Err(error) = closed {
        tracing::warn!(error = %error_chain(error.as_ref()), "closing auth route fixture after failure");
    }
}

#[derive(Debug)]
pub enum AuthResponseDecodeError {
    Json(serde_json::Error),
    MissingField(&'static str),
    ExpectedPrimitive(&'static str),
}

impl fmt::Display for AuthResponseDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(f, "decoding auth response: {error}"),
            Self::MissingField(field) => write!(f, "missing auth response field {field}"),
            Self::ExpectedPrimitive(field) => {
                write!(f, "auth response field {field} must be a JSON primitive")
            }
        }
    }
}

impl std::error::Error for AuthResponseDecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

pub fn primitive_content(
    body: &[u8],
    parents: &[&'static str],
    field: &'static str,
) -> Result<String, AuthResponseDecodeError> {
    let mut value: &RawValue =
        serde_json::from_slice(body).map_err(AuthResponseDecodeError::Json)?;
    for key in parents.iter().copied().chain([field]) {
        let object: BTreeMap<String, &RawValue> =
            serde_json::from_str(value.get()).map_err(AuthResponseDecodeError::Json)?;
        value = object
            .get(key)
            .ok_or(AuthResponseDecodeError::MissingField(key))?;
    }
    let content = value.get();
    match content.as_bytes().first() {
        Some(b'{' | b'[') => Err(AuthResponseDecodeError::ExpectedPrimitive(field)),
        Some(b'"') => serde_json::from_str(content).map_err(AuthResponseDecodeError::Json),
        // Preserve the original spelling of non-string JSON primitives.
        _ => Ok(content.to_owned()),
    }
}

/// Client for the fixture's one loopback origin, retaining response cookies across requests.
pub struct CookieClient {
    router: Router,
    cookies: Vec<StoredCookie>,
}

struct StoredCookie {
    name: String,
    value: String,
    domain: String,
    path: String,
    secure: bool,
    expires_at: Option<OffsetDateTime>,
}

impl StoredCookie {
    fn applies_to(&self, uri: &Uri) -> bool {
        let host = uri.host().unwrap_or("localhost").to_ascii_lowercase();
        let domain_matches = host == self.domain
            || (host.parse::<IpAddr>().is_err()
                && host
                    .strip_suffix(&self.domain)
                    .is_some_and(|prefix| prefix.ends_with('.')));
        let path = uri.path();
        let path_matches = path.starts_with(&self.path)
            || (!path.ends_with('/') && self.path.strip_suffix('/') == Some(path));
        domain_matches && path_matches && (!self.secure || uri.scheme_str() == Some("https"))
    }

    fn is_live(&self, now: OffsetDateTime) -> bool {
        self.expires_at.is_none_or(|expires| expires > now)
    }
}

impl fmt::Debug for CookieClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CookieClient").finish_non_exhaustive()
    }
}

pub fn cookie_client(router: Router) -> CookieClient {
    CookieClient {
        router,
        cookies: Vec::new(),
    }
}

impl CookieClient {
    pub async fn request(&mut self, mut request: Request<Body>) -> Result<Response, BoxError> {
        let uri = request.uri().clone();
        let now = SystemClock.now();
        self.cookies.retain(|cookie| cookie.is_live(now));
        if !self.cookies.is_empty() && !request.headers().contains_key(header::COOKIE) {
            let fields: Vec<_> = self
                .cookies
                .iter()
                .filter(|cookie| cookie.applies_to(&uri))
                .map(|cookie| format!("{}={}", cookie.name, cookie.value))
                .collect();
            if !fields.is_empty() {
                let mut cookie = HeaderValue::from_str(&fields.join("; "))?;
                cookie.set_sensitive(true);
                request.headers_mut().insert(header::COOKIE, cookie);
            }
        }
        let response = self.router.clone().oneshot(request).await?;
        let now = SystemClock.now();
        for raw in response.headers().get_all(header::SET_COOKIE) {
            let mut fields = raw.to_str()?.split(';');
            let (name, value) = fields
                .next()
                .and_then(|field| field.split_once('='))
                .ok_or_else(|| {
                    io::Error::other("fixture response cookie has no name/value pair")
                })?;
            let mut domain = uri.host().unwrap_or("localhost");
            let mut path = uri.path();
            let mut secure = false;
            let mut max_age = None;
            let mut expires = None;
            for attr in fields {
                let (key, value) = attr.trim().split_once('=').unwrap_or((attr.trim(), ""));
                match key.to_ascii_lowercase().as_str() {
                    "domain" if !value.trim_start_matches('.').is_empty() => {
                        domain = value.trim_start_matches('.')
                    }
                    "path" if value.starts_with('/') => path = value,
                    "secure" => secure = true,
                    "max-age" => max_age = value.parse::<i32>().ok(),
                    "expires" => expires = parse_cookie_expires(value),
                    _ => {}
                }
            }
            let mut path = path.to_owned();
            if !path.ends_with('/') {
                path.push('/');
            }
            let cookie = StoredCookie {
                name: name.to_owned(),
                value: value.to_owned(),
                domain: domain.to_ascii_lowercase(),
                path,
                secure,
                expires_at: max_age
                    .map(|seconds| now.saturating_add(time::Duration::seconds(seconds.into())))
                    .or(expires),
            };
            self.cookies
                .retain(|stored| stored.name != cookie.name || !stored.applies_to(&uri));
            if cookie.is_live(now) {
                self.cookies.push(cookie);
            }
        }
        Ok(response)
    }
}

fn parse_cookie_expires(value: &str) -> Option<OffsetDateTime> {
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (mut day, mut month, mut year, mut clock) = (None, None, None, None);
    // Cookie dates use delimiter-separated fields, including in older hyphenated dates.
    for token in value.split(|c| matches!(c, '\t' | ' '..='/' | ';'..='@' | '['..='`' | '{'..='~'))
    {
        match (token.len(), day.is_none()) {
            (1 | 2, true) if token.bytes().all(|b| b.is_ascii_digit()) => {
                day = token.parse().ok();
            }
            (2, false) | (3 | 4, _)
                if year.is_none() && token.bytes().all(|b| b.is_ascii_digit()) =>
            {
                year = token.parse().ok();
            }
            _ if clock.is_none() && token.contains(':') => {
                clock = parse_cookie_time(token);
            }
            _ if month.is_none() => {
                month = token.get(..3).and_then(|prefix| {
                    months
                        .iter()
                        .position(|name| name.eq_ignore_ascii_case(prefix))
                });
            }
            _ => {}
        }
    }
    let year = match year? {
        year @ 0..=69 => 2000 + year,
        year @ 70..=99 => 1900 + year,
        year if year >= 1601 => year,
        _ => return None,
    };
    let month = Month::try_from(month? as u8 + 1).ok()?;
    let date = Date::from_calendar_date(year, month, day?).ok()?;
    Some(date.with_time(clock?).assume_utc())
}

fn parse_cookie_time(value: &str) -> Option<Time> {
    let (hour, rest) = value.split_once(':')?;
    let (minute, second) = rest.split_once(':')?;
    Time::from_hms(
        hour.parse().ok()?,
        minute.parse().ok()?,
        second.parse().ok()?,
    )
    .ok()
}
