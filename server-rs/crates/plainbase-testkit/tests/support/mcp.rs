//! MCP request harness and discussion fixtures.
//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpHarness.kt`.
//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpDiscussionFixture.kt`.

use std::fmt;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::{Extension, Router, body::Body};
use http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt;
use hyper_util::rt::{TokioIo, TokioTimer};
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{ContentPathPolicy, ContentRead};
use plainbase_domain::discussion::{
    BootTombstone, COLLECTION_DIR, CollectionVisit, CommentId, DiscussionId, DiscussionIndex,
    DiscussionStore, EntriesRead, EntryListing, EntryName, EntryPath, EntryPut, EntryVersion,
    PageRef, RESERVED_COLLECTION_ROOT, Stamp, StoreWrite, Tombstone,
};
use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_domain::page::{IndexedPage, PageId};
use plainbase_domain::principal::Principal;
use plainbase_domain::repository::{
    AgentMode, AuditEntry, AuditRepository, IdMapRepository, ProposalRepository,
    ProposalSummaryRow, StoreError,
};
use plainbase_domain::root::{
    RootBackend, RootName, RootRegistry, RootStoreEntry, RootStores, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, AnchorMatches, ContentWriteMonitor, DiscussionAnchorRequest,
    DiscussionFacade, DiscussionFullReads, DiscussionIdProvider, DiscussionPageResolver,
    DiscussionReads, DiscussionSyncState, DiscussionWriteOutcome, DiscussionWriter,
    DiscussionWriterPorts, IndexBuilder, PageRootResolver, PolicyService, ProposalAuthorLabeler,
    Quote, RootStoreError, ServiceError, SyncedDiscussionIndex, UuidV7IdProvider,
};
use plainbase_fs::LocalDiscussionStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::{
    DiscussionReadProjection, GuardedDiscussionFacade, GuardedDiscussionFacadePorts,
};
use plainbase_http::mcp::MCP_PATH;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{
    HttpAdmission, HttpModule, HttpReadDeadline, READ_TIMEOUT, RouteParts, RouteState,
    plainbase_module, plainbase_module_with_mcp, serve_http1,
};
use plainbase_protocol::{
    DiscussionDetailDto, DiscussionListDto, DiscussionPreviewDto, DiscussionTransportFacade,
};
use plainbase_store::discussion::{DiscussionDb, JdbcDiscussionRows};
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, allow_all_policies, local_root, write_page,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tower::Service;
use tracing::instrument::WithSubscriber;

use super::ambiguous_id_map::AmbiguousIdMap;
use super::discussion_seed::seed_transport_discussion;
use super::rest::{BoxError, TestRouteOptions, test_route_context};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const TOOL_CALL_ID: u64 = 1;

pub type ProposalRepositoryDecorator =
    Box<dyn FnOnce(Arc<dyn ProposalRepository>) -> Arc<dyn ProposalRepository>>;

pub struct McpHarnessOptions {
    /// Disables writes to the primary root while leaving its reads available.
    pub editable: bool,
    /// Applies visibility through the facade after the page has been indexed.
    pub primary_policy: Arc<ContentPathPolicy>,
    /// Synthetic live claimants for the seeded page only.
    pub ambiguous_roots: Vec<RootName>,
    /// Synthetic tombstones let retry responses exercise mixed live and retired claims.
    pub retired_roots: Vec<RootName>,
    pub proposal_repository_decorator: Option<ProposalRepositoryDecorator>,
    pub enforced: bool,
    pub write_body_cap: Option<i64>,
    pub auth_clock: Arc<dyn Clock>,
    pub discussions_enabled: bool,
}

impl Default for McpHarnessOptions {
    fn default() -> Self {
        Self {
            editable: true,
            primary_policy: ContentPathPolicy::all(),
            ambiguous_roots: Vec::new(),
            retired_roots: Vec::new(),
            proposal_repository_decorator: None,
            enforced: true,
            write_body_cap: None,
            auth_clock: Arc::new(SystemClock),
            discussions_enabled: true,
        }
    }
}

impl fmt::Debug for McpHarnessOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpHarnessOptions").finish_non_exhaustive()
    }
}

/// The real guarded services and search index. The caller chooses the router they serve.
pub struct McpHarness {
    pub port: u16,
    pub propose_bearer: String,
    pub propose_token_id: String,
    pub read_only_bearer: String,
    pub commit_bearer: String,
    pub seed_page_id: PageId,
    pub seed_base_hash: String,
    pub discussions: McpDiscussionFixture,
    pub index: IndexHarness,
    content: TempDir,
}

impl fmt::Debug for McpHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpHarness")
            .field("port", &self.port)
            .field("seed_page_id", &self.seed_page_id)
            .finish_non_exhaustive()
    }
}

impl McpHarness {
    fn new(options: McpHarnessOptions) -> Result<(Self, RouteParts), BoxError> {
        let content = tempfile::Builder::new()
            .prefix("plainbase-mcp-test")
            .tempdir()?;
        let root = content.path().join("docs");
        write_page(
            &root,
            "doc.md",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/mcp/doc.md"
            )),
        )?;
        let mut primary = local_root(RootName::PRIMARY.value(), &root, options.editable)?;
        primary.discussions_enabled = options.discussions_enabled;
        let mut roots = vec![primary];
        // A synthetic claimant must be registered or the resolver discards it before checking ambiguity.
        for name in options
            .ambiguous_roots
            .iter()
            .chain(&options.retired_roots)
            .collect::<IndexSet<_>>()
        {
            if *name != RootName::PRIMARY {
                let path = content.path().join(name.value());
                fs::create_dir(&path)?;
                roots.push(local_root(name.value(), &path, true)?);
            }
        }
        let index = IndexHarness::with_options(
            &root,
            IndexHarnessOptions {
                root_registry: Some(Arc::new(RootRegistry::of(roots)?)),
                token_clock: Some(options.auth_clock.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        let services = (|| -> Result<_, BoxError> {
            index.builder.rebuild()?;
            let snapshot = index.builder.current();
            let [page] = snapshot.pages() else {
                return Err(
                    io::Error::other("Expected exactly one indexed MCP fixture page").into(),
                );
            };
            let propose = index.api_tokens.mint("propose", AgentMode::Propose, None)?;
            let read_only = index.api_tokens.mint("ro", AgentMode::ReadOnly, None)?;
            let commit = index.api_tokens.mint("commit", AgentMode::Commit, None)?;
            let id_map: Arc<dyn IdMapRepository> =
                if options.ambiguous_roots.is_empty() && options.retired_roots.is_empty() {
                    index.id_map.clone()
                } else {
                    Arc::new(AmbiguousIdMap::new(
                        index.id_map.clone(),
                        page.id,
                        options.ambiguous_roots,
                        options.retired_roots,
                    ))
                };
            // Build the store and index first so the visibility override exercises the facade.
            let mut policies = allow_all_policies(
                index
                    .root_registry
                    .roots()
                    .iter()
                    .map(|root| root.name.clone()),
            );
            policies.insert(RootName::PRIMARY, options.primary_policy);
            // The resolver and absence classifier must see the same live and retired claims.
            let resolver = Arc::new(PageRootResolver::new(
                id_map.clone(),
                index.root_registry.clone(),
                policies.clone(),
            ));
            let absence = Arc::new(AbsenceClassifier::new(id_map, policies.clone()));
            let discussions = McpDiscussionFixture::new(
                &index,
                index
                    .root_registry
                    .roots()
                    .iter()
                    .map(|configured| {
                        (
                            configured.name.clone(),
                            configured.local_path().unwrap_or(&root).to_owned(),
                        )
                    })
                    .collect(),
                resolver.clone(),
                absence.clone(),
                options.enforced,
                options.auth_clock.clone(),
            )?;
            let parts = test_route_context(
                &index,
                index.search_provider.clone(),
                TestRouteOptions {
                    enforced: options.enforced,
                    policies: Some(policies),
                    resolver: Some(resolver),
                    absence: Some(absence),
                    proposal_repository: options
                        .proposal_repository_decorator
                        .map(|decorate| decorate(index.proposal_repository.clone())),
                    auth_clock: options.auth_clock,
                    ..TestRouteOptions::default()
                },
            )?
            .with_discussions(Some(discussions.transport.clone()));
            let parts = match options.write_body_cap {
                Some(cap) => parts.with_write_body_cap(cap),
                None => parts,
            };
            Ok((
                page.clone(),
                propose,
                read_only.plaintext,
                commit.plaintext,
                discussions,
                parts,
            ))
        })();
        let (page, propose, read_only_bearer, commit_bearer, discussions, parts) = match services {
            Ok(services) => services,
            Err(error) => {
                if let Err(close) = index.close() {
                    tracing::warn!(%close, "closing MCP index fixture after setup failed");
                }
                return Err(error);
            }
        };
        Ok((
            Self {
                port: 0,
                propose_bearer: propose.plaintext,
                propose_token_id: propose.id,
                read_only_bearer,
                commit_bearer,
                seed_page_id: page.id,
                seed_base_hash: page.content_hash.clone(),
                discussions,
                index,
                content,
            },
            parts,
        ))
    }

    pub fn revoke_propose_token(&self) -> Result<(), StoreError> {
        self.index.api_tokens.revoke(&self.propose_token_id)
    }

    pub fn mint_expiring_bearer(&self, ttl: Duration) -> Result<String, StoreError> {
        Ok(self
            .index
            .api_tokens
            .mint("expiring", AgentMode::Propose, Some(ttl))?
            .plaintext)
    }

    pub fn proposal_rows(&self) -> Result<Vec<ProposalSummaryRow>, StoreError> {
        self.index.proposal_repository.all()
    }

    /// Read the full stored proposal without interpreting its content bytes.
    pub fn proposal_content_bytes(&self) -> Result<Vec<u8>, BoxError> {
        let rows = self.proposal_rows()?;
        let [row] = rows.as_slice() else {
            return Err(io::Error::other("Expected exactly one proposal").into());
        };
        let row = self
            .index
            .proposal_repository
            .find_by_id(row.id)?
            .ok_or_else(|| io::Error::other("The listed proposal has no stored row"))?;
        Ok(row.proposed_content)
    }

    pub fn mark_main_unavailable(&self) {
        self.mark_unavailable(&RootName::PRIMARY);
    }

    pub fn mark_unavailable(&self, root: &RootName) {
        self.index
            .availability
            .mark_unavailable(root, UnavailableCause::Vanished);
    }

    pub fn move_seed_page_to_limbo(&self) -> Result<(), BoxError> {
        let root = self.content.path().join("docs");
        // Keep one indexed page so the empty-corpus guard cannot mask the seeded page's limbo.
        write_page(
            &root,
            "keeper.md",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/mcp/keeper.md"
            )),
        )?;
        fs::remove_file(root.join("doc.md"))?;
        self.index.builder.rebuild()?;
        Ok(())
    }

    /// Issue a caller-built HTTP request. Keeping it raw lets wire tests set arbitrary headers and bodies.
    pub async fn request(&self, request: Request<Body>) -> Result<McpResponse, BoxError> {
        timeout(REQUEST_TIMEOUT, async {
            let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).await?;
            mcp_http1_request(stream, request).await
        })
        .await?
    }

    pub async fn raw_mcp_get(
        &self,
        bearer: Option<&str>,
        origin: Option<&str>,
    ) -> Result<McpResponse, BoxError> {
        let mut request = Request::get(MCP_PATH);
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        self.request(self.request_headers(request, bearer).body(Body::empty())?)
            .await
    }

    pub async fn post_rpc(
        &self,
        bearer: Option<&str>,
        body: impl Into<Body>,
    ) -> Result<McpResponse, BoxError> {
        self.request(self.rpc_request(bearer, body.into())?).await
    }

    pub fn rpc_request(
        &self,
        bearer: Option<&str>,
        body: Body,
    ) -> Result<Request<Body>, http::Error> {
        let request = Request::post(MCP_PATH)
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(header::CONTENT_TYPE, "application/json");
        self.request_headers(request, bearer).body(body)
    }

    /// A single stateless request with a numeric id. The checked result is required to match it.
    pub async fn call(
        &self,
        bearer: &str,
        name: &str,
        arguments: Value,
    ) -> Result<Value, BoxError> {
        self.call_response(bearer, name, arguments)
            .await?
            .rpc_result(TOOL_CALL_ID)
    }

    pub async fn call_response(
        &self,
        bearer: &str,
        name: &str,
        arguments: Value,
    ) -> Result<McpResponse, BoxError> {
        self.request(self.tool_request(bearer, name, arguments)?)
            .await
    }

    /// Build the same tool request for the socket client and the in-process router.
    pub fn tool_request(
        &self,
        bearer: &str,
        name: &str,
        arguments: Value,
    ) -> Result<Request<Body>, http::Error> {
        let request = json!({"jsonrpc": "2.0", "id": TOOL_CALL_ID, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        self.rpc_request(Some(bearer), Body::from(request.to_string()))
    }

    pub async fn rest_get_response(
        &self,
        path: &str,
        bearer: &str,
    ) -> Result<McpResponse, BoxError> {
        self.request(
            self.request_headers(Request::get(path), Some(bearer))
                .body(Body::empty())?,
        )
        .await
    }

    pub async fn rest_get(&self, path: &str, bearer: &str) -> Result<String, BoxError> {
        Ok(self.rest_get_response(path, bearer).await?.body)
    }

    pub async fn rest_post(
        &self,
        path: &str,
        bearer: &str,
        json: &str,
    ) -> Result<String, BoxError> {
        let request = Request::post(path).header(header::CONTENT_TYPE, "application/json");
        Ok(self
            .request(
                self.request_headers(request, Some(bearer))
                    .body(Body::from(json.to_owned()))?,
            )
            .await?
            .body)
    }

    fn request_headers(
        &self,
        request: http::request::Builder,
        bearer: Option<&str>,
    ) -> http::request::Builder {
        let request = request
            .header(header::HOST, format!("127.0.0.1:{}", self.port))
            .header(header::CONNECTION, "close");
        match bearer {
            Some(bearer) => request.header(header::AUTHORIZATION, format!("Bearer {bearer}")),
            None => request,
        }
    }

    pub fn close(self) -> Result<(), BoxError> {
        let discussions = self.discussions.close();
        let index = self.index.close();
        let content = self.content.close();
        discussions?;
        index?;
        Ok(content?)
    }
}

/// Drive one raw HTTP request on a caller-owned connection.
pub async fn mcp_http1_request(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    request: Request<Body>,
) -> Result<McpResponse, BoxError> {
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    let drive = async move {
        let (parts, body) = sender.send_request(request).await?.into_parts();
        let body = String::from_utf8(body.collect().await?.to_bytes().to_vec())?;
        Ok::<_, BoxError>(McpResponse {
            status: parts.status,
            headers: parts.headers,
            body,
        })
    };
    let (response, ()) = tokio::try_join!(drive, async { Ok::<_, BoxError>(connection.await?) })?;
    Ok(response)
}

#[derive(Debug)]
pub struct McpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl McpResponse {
    pub fn rpc_result(&self, id: u64) -> Result<Value, BoxError> {
        if self.status != StatusCode::OK {
            return Err(io::Error::other(format!(
                "Expected MCP status 200, got {}: {}",
                self.status, self.body
            ))
            .into());
        }
        // rmcp emits each compact JSON-RPC message on one SSE data line.
        for data in self
            .body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
        {
            let message: Value = serde_json::from_str(data)?;
            if message["jsonrpc"] == "2.0" && message["id"] == id {
                if let Some(result) = message.get("result").filter(|result| result.is_object()) {
                    return Ok(result.clone());
                }
                break;
            }
        }
        Err(io::Error::other(format!("Expected MCP result for id {id}: {}", self.body)).into())
    }
}

pub fn mcp_module(parts: RouteParts, token: CancellationToken) -> Result<HttpModule, BoxError> {
    Ok(plainbase_module(
        parts.seal(),
        EmbeddedFrontend::embedded(),
        None,
        token,
    )?)
}

pub fn mcp_module_with<H: rmcp::ServerHandler>(
    parts: RouteParts,
    token: CancellationToken,
    build_server: impl Fn(RouteState) -> H + Send + Sync + 'static,
) -> Result<HttpModule, BoxError> {
    Ok(plainbase_module_with_mcp(
        parts.seal(),
        EmbeddedFrontend::embedded(),
        None,
        token,
        build_server,
    )?)
}

/// Runs the composed module on a disposable loopback listener and closes it before the fixture databases.
/// Requests are async so a test can make a REST call during an MCP scenario on the same runtime.
pub fn mcp_test<T>(
    options: McpHarnessOptions,
    mount: impl FnOnce(RouteParts, CancellationToken) -> Result<HttpModule, BoxError>,
    block: impl AsyncFnOnce(&McpHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_mcp_fixture(options, mount, |runtime, router, harness, _, _| {
        runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            harness.port = listener.local_addr()?.port();
            tokio::select! {
                result = block(harness) => result,
                result = serve_loopback(listener, router) => {
                    result?;
                    Err(io::Error::other("MCP fixture stopped accepting connections").into())
                }
            }
        })
    })
}

/// Send requests through the selected router and its common layers. The test supplies the socket
/// peer extension so it can exercise remote transport rules from a loopback-only fixture.
pub fn mcp_router_test<T>(
    options: McpHarnessOptions,
    mount: impl FnOnce(RouteParts, CancellationToken) -> Result<HttpModule, BoxError>,
    block: impl AsyncFnOnce(Router, &McpHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    mcp_connection_test(options, mount, async move |router, harness, _, _| {
        block(router, harness).await
    })
}

/// Expose the router's admission and shutdown controls to tests that drive connections.
pub fn mcp_connection_test<T>(
    options: McpHarnessOptions,
    mount: impl FnOnce(RouteParts, CancellationToken) -> Result<HttpModule, BoxError>,
    block: impl AsyncFnOnce(
        Router,
        &McpHarness,
        Arc<HttpAdmission>,
        CancellationToken,
    ) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_mcp_fixture(
        options,
        mount,
        |runtime, router, harness, admission, shutdown| {
            runtime.block_on(block(router, harness, admission, shutdown))
        },
    )
}

fn with_mcp_fixture<T>(
    options: McpHarnessOptions,
    mount: impl FnOnce(RouteParts, CancellationToken) -> Result<HttpModule, BoxError>,
    block: impl FnOnce(
        &tokio::runtime::Runtime,
        Router,
        &mut McpHarness,
        Arc<HttpAdmission>,
        CancellationToken,
    ) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (mut harness, parts) = McpHarness::new(options)?;
    let token = CancellationToken::new();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let admission = Arc::new(HttpAdmission::new());
        if !admission.arm()? {
            return Err(
                io::Error::other("MCP fixture admission closed before mounting routes").into(),
            );
        }
        let router = mount(parts, token.clone())?.into_router(admission.clone(), READ_TIMEOUT);
        block(&runtime, router, &mut harness, admission, token.clone())
    }));
    // Runtime shutdown joins blocking work even if the test unwinds while a request is pending.
    drop(runtime);
    token.cancel();
    let closed = harness.close();
    match outcome {
        Ok(Ok(value)) => closed.map(|()| value),
        failed => {
            if let Err(error) = closed {
                tracing::warn!(%error, "closing MCP fixture after failure");
            }
            match failed {
                Ok(result) => result,
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    }
}

async fn serve_loopback(listener: TcpListener, router: Router) -> io::Result<()> {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = accepted?;
                let router = router.clone();
                connections.spawn(async move {
                    if let Err(error) = serve_mcp_connection(router, peer.ip(), stream).await {
                        tracing::debug!(%error, "serving MCP fixture connection");
                    }
                }.with_current_subscriber());
            }
            Some(joined) = connections.join_next() => joined?,
        }
    }
}

/// Serve a single test connection with the production HTTP/1 settings.
pub async fn serve_mcp_connection(
    router: Router,
    peer: IpAddr,
    stream: impl AsyncRead + AsyncWrite + Unpin,
) -> Result<(), hyper::Error> {
    let service = router.layer(Extension(peer));
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder
        .half_close(true)
        .timer(TokioTimer::new())
        .header_read_timeout(READ_TIMEOUT)
        .auto_date_header(false);
    let deadline = HttpReadDeadline::default();
    let read_deadline = deadline.clone();
    let connection = serve_http1(&builder, stream, move |mut request| {
        request.extensions_mut().insert(read_deadline.clone());
        service.clone().call(request.map(Body::new))
    });
    tokio::select! {
        () = deadline.expired() => Ok(()),
        result = connection => result,
    }
}

/// Real discussion files, guarded transport, and disposable derived index for MCP tests.
pub struct McpDiscussionFixture {
    pub facade: Arc<GuardedDiscussionFacade>,
    pub transport: Arc<dyn DiscussionTransportFacade>,
    pub calls: Arc<AtomicUsize>,
    pub store_calls: Arc<AtomicUsize>,
    store: Arc<ObservedDiscussionStore>,
    unexpected_detail: Arc<AtomicBool>,
    index: Arc<SyncedDiscussionIndex>,
    audit: Arc<dyn AuditRepository>,
    builder: Arc<IndexBuilder>,
    root_paths: IndexMap<RootName, PathBuf>,
    db: Arc<DiscussionDb>,
    data_dir: Option<TempDir>,
}

impl fmt::Debug for McpDiscussionFixture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpDiscussionFixture")
            .finish_non_exhaustive()
    }
}

impl McpDiscussionFixture {
    pub fn new(
        harness: &IndexHarness,
        root_paths: IndexMap<RootName, PathBuf>,
        resolver: Arc<PageRootResolver>,
        absence: Arc<AbsenceClassifier>,
        enforced: bool,
        auth_clock: Arc<dyn Clock>,
    ) -> Result<Self, BoxError> {
        let data_dir = tempfile::Builder::new()
            .prefix("plainbase-mcp-discussions")
            .tempdir()?;
        let db = Arc::new(DiscussionDb::new(&data_dir.path().join("discussions.db"))?);
        let rows = Arc::new(JdbcDiscussionRows::new(db.clone()));
        let scope: IndexSet<_> = harness
            .root_registry
            .roots()
            .iter()
            .filter(|root| root.supports_discussions())
            .map(|root| root.name.clone())
            .collect();
        let local_store = LocalDiscussionStore::new(
            root_paths
                .iter()
                .filter(|(root, _)| scope.contains(*root))
                .map(|(root, path)| (root.clone(), path.clone()))
                .collect(),
        )?;
        let sync = Arc::new(DiscussionSyncState::new(scope));
        let store_calls = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(ObservedDiscussionStore {
            local: local_store,
            failed_listing: Mutex::new(None),
            calls: store_calls.clone(),
        });
        let full_reads = Arc::new(DiscussionFullReads::new(store.clone()));
        let index = Arc::new(SyncedDiscussionIndex::new(
            rows.clone(),
            store.clone(),
            full_reads.clone(),
            sync.clone(),
        ));
        let reads = Arc::new(DiscussionReads::new(
            rows.clone(),
            store.clone(),
            full_reads.clone(),
            sync.clone(),
            harness.availability.clone(),
        ));
        let stores = Arc::new(RootStores::new(
            harness
                .actual_sources()
                .iter()
                .map(|source| {
                    (
                        source.root.name.clone(),
                        RootStoreEntry {
                            store: source.store.clone(),
                            manifests: source.manifests.clone(),
                        },
                    )
                })
                .collect(),
        ));
        let page_builder = harness.builder.clone();
        let page_stores = stores.clone();
        let page_absence = absence.clone();
        let writer = Arc::new(DiscussionWriter::new(DiscussionWriterPorts {
            monitor: Arc::new(ContentWriteMonitor::default()),
            store: store.clone(),
            pages: Arc::new(
                move |root: &RootName, page: &PageRef| -> Result<ContentRead, ServiceError> {
                    let snapshot = page_builder.current();
                    let Some(indexed) = snapshot.page_at(&RootedPageId {
                        root: root.clone(),
                        id: page.page_id,
                    }) else {
                        return Ok(ContentRead::ConfirmedAbsent);
                    };
                    let path = RootedPath {
                        root: root.clone(),
                        path: indexed.path.clone(),
                    };
                    Ok(page_absence.read(page_stores.get(root)?.as_ref(), &path)?)
                },
            ),
            histories: Arc::new(|_| Arc::new(NoOpHistoryProvider)),
            index: index.clone(),
            ids: Arc::new(FixtureDiscussionIds {
                discussion: AtomicU32::new(1),
                comment: AtomicU32::new(101),
            }),
            clock: Arc::new(DiscussionClock(
                Date::from_calendar_date(2026, Month::September, 28)?
                    .with_hms(12, 0, 0)?
                    .assume_utc(),
            )),
        }));
        let discussion_roots = harness.root_registry.clone();
        let editable_roots = discussion_roots.clone();
        let object_roots = discussion_roots.clone();
        let policy = Arc::new(
            PolicyService::new(
                harness.role_repository.clone(),
                harness.api_token_repository.clone(),
                harness.audit_repository.clone(),
                Arc::new(UuidV7IdProvider),
                auth_clock,
                enforced,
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
            })
            .with_object_backend_of(move |root| {
                object_roots
                    .by_name(root)
                    .is_some_and(|root| matches!(root.backend, RootBackend::Object { .. }))
            }),
        );
        let projection = Arc::new(DiscussionReadProjection::new(
            reads.clone(),
            Arc::new(DiscussionPageResolver::new(
                sync.clone(),
                harness.availability.clone(),
                absence.clone(),
            )),
            Arc::new(AnchorMatches::new(rows, store.clone(), full_reads, sync)),
            absence.clone(),
            stores.clone(),
        ));
        let facade = Arc::new(GuardedDiscussionFacade::new(GuardedDiscussionFacadePorts {
            policy,
            writer,
            reads,
            registry: harness.root_registry.clone(),
            availability: harness.availability.clone(),
            resolver,
            absence,
            index_builder: harness.builder.clone(),
            stores,
            labeler: Arc::new(ProposalAuthorLabeler::new(
                harness.api_token_repository.clone(),
                harness.user_repository.clone(),
            )),
            projection,
        }));
        let calls = Arc::new(AtomicUsize::new(0));
        let unexpected_detail = Arc::new(AtomicBool::new(false));
        let transport = Arc::new(ObservedDiscussionFacade {
            facade: facade.clone(),
            calls: calls.clone(),
            unexpected_detail: unexpected_detail.clone(),
        });
        Ok(Self {
            facade,
            transport,
            calls,
            store_calls,
            store,
            unexpected_detail,
            index,
            audit: harness.audit_repository.clone(),
            builder: harness.builder.clone(),
            root_paths,
            db,
            data_dir: Some(data_dir),
        })
    }

    pub fn audit_rows(&self) -> Result<Vec<AuditEntry>, StoreError> {
        self.audit.recent(100)
    }

    pub fn seed_disabled_thread(
        &self,
        id: DiscussionId,
        comment: CommentId,
    ) -> Result<IndexMap<String, Vec<u8>>, BoxError> {
        let root = self.root_path(&RootName::PRIMARY)?;
        let page = self.single_page()?;
        seed_transport_discussion(root, &page, id.clone(), comment)?;
        Ok(self.thread_bytes(&id)?)
    }

    pub fn thread_bytes(&self, id: &DiscussionId) -> io::Result<IndexMap<String, Vec<u8>>> {
        let mut bytes = IndexMap::new();
        let directory = self.thread_path(&RootName::PRIMARY, id)?;
        collect_thread_bytes(&directory, &mut bytes)?;
        Ok(bytes)
    }

    pub fn fail_detail_listing(&self, id: DiscussionId) {
        *self
            .store
            .failed_listing
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(id);
    }

    pub fn fail_next_detail_unexpectedly(&self) {
        self.unexpected_detail.store(true, Ordering::SeqCst);
    }

    pub fn duplicate_to(&self, id: &DiscussionId, destination: &RootName) -> Result<(), BoxError> {
        let source = self.thread_path(&RootName::PRIMARY, id)?;
        let target = self.thread_path(destination, id)?;
        fs::create_dir_all(&target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            fs::copy(entry.path(), target.join(entry.file_name()))?;
        }
        // The copied files become visible to the destination's readers through normal publication.
        self.index.publish(destination, id, true, &mut || {
            self.store.read(destination, id, None)
        })?;
        Ok(())
    }

    pub fn page_id(&self) -> io::Result<PageId> {
        Ok(self.single_page()?.id)
    }

    pub fn close(mut self) -> Result<(), BoxError> {
        self.close_resources()
    }

    fn root_path(&self, name: &RootName) -> io::Result<&Path> {
        self.root_paths
            .get(name)
            .map(PathBuf::as_path)
            .ok_or_else(|| io::Error::other(format!("Missing discussion fixture root '{name}'")))
    }

    fn thread_path(&self, root: &RootName, id: &DiscussionId) -> io::Result<PathBuf> {
        Ok(self
            .root_path(root)?
            .join(RESERVED_COLLECTION_ROOT)
            .join(COLLECTION_DIR)
            .join(id.value()))
    }

    fn single_page(&self) -> io::Result<Arc<IndexedPage>> {
        let snapshot = self.builder.current();
        let [page] = snapshot.pages() else {
            return Err(io::Error::other(
                "Expected exactly one page in the discussion fixture",
            ));
        };
        Ok(page.clone())
    }

    fn close_resources(&mut self) -> Result<(), BoxError> {
        if let Some(dir) = self.data_dir.take() {
            self.db.close()?;
            dir.close()?;
        }
        Ok(())
    }
}

impl Drop for McpDiscussionFixture {
    fn drop(&mut self) {
        if let Err(error) = self.close_resources() {
            tracing::warn!(%error, "closing MCP discussion fixture");
        }
    }
}

fn collect_thread_bytes(path: &Path, bytes: &mut IndexMap<String, Vec<u8>>) -> io::Result<()> {
    // The walk skips directory symlinks, while the regular-file filter follows file symlinks.
    if fs::symlink_metadata(path)?.is_dir() {
        for entry in fs::read_dir(path)? {
            collect_thread_bytes(&entry?.path(), bytes)?;
        }
    } else if let Some(name) = path.file_name().filter(|_| path.is_file()) {
        bytes.insert(name.to_string_lossy().into_owned(), fs::read(path)?);
    }
    Ok(())
}

struct DiscussionClock(OffsetDateTime);

impl Clock for DiscussionClock {
    fn now(&self) -> OffsetDateTime {
        self.0
    }
}

struct FixtureDiscussionIds {
    discussion: AtomicU32,
    comment: AtomicU32,
}

impl DiscussionIdProvider for FixtureDiscussionIds {
    fn next_discussion(&self) -> DiscussionId {
        DiscussionId::require(&fixture_uuid(
            self.discussion.fetch_add(1, Ordering::SeqCst),
        ))
        .expect("fixture counter always produces canonical UUIDv7 text")
    }

    fn next_comment(&self) -> CommentId {
        CommentId::require(&fixture_uuid(self.comment.fetch_add(1, Ordering::SeqCst)))
            .expect("fixture counter always produces canonical UUIDv7 text")
    }
}

fn fixture_uuid(number: u32) -> String {
    format!("01900000-0000-7000-8000-{number:012x}")
}

struct ObservedDiscussionStore {
    local: LocalDiscussionStore,
    failed_listing: Mutex<Option<DiscussionId>>,
    calls: Arc<AtomicUsize>,
}

impl DiscussionStore for ObservedDiscussionStore {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        let result = self.local.visit(root, visitor)?;
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(result)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        let result = self.local.read(root, id, only)?;
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(result)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        let fail = self
            .failed_listing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            == Some(id);
        let result = if fail {
            EntryListing::Failed {
                cause: "private disk diagnostics".into(),
            }
        } else {
            self.local.list_entries(root, id)?
        };
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(result)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        self.local.stamp(root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.local.sweep_boot_residue(root, now, min_age)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.local.tombstone_bytes(root, tombstone)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.local.read_known_entry(root, id, name)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.create_files(root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.replace(root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.purge(root, entry, version)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.discard(root, tombstone)
    }
}

struct ObservedDiscussionFacade {
    facade: Arc<GuardedDiscussionFacade>,
    calls: Arc<AtomicUsize>,
    unexpected_detail: Arc<AtomicBool>,
}

impl DiscussionTransportFacade for ObservedDiscussionFacade {
    fn page_list(
        &self,
        principal: &Principal,
        page_id: PageId,
        pin: Option<&RootName>,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<DiscussionListDto, ServiceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.facade.page_list(principal, page_id, pin, after, limit)
    }

    fn root_list(
        &self,
        principal: &Principal,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
        state: Option<&str>,
    ) -> Result<DiscussionListDto, ServiceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.facade.root_list(principal, root, after, limit, state)
    }

    fn detail(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        pin: Option<&RootName>,
        after: Option<&CommentId>,
        limit: i32,
    ) -> Result<DiscussionDetailDto, ServiceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.unexpected_detail.swap(false, Ordering::SeqCst) {
            return Err(ServiceError::Internal(
                io::Error::other("private test diagnostics").into(),
            ));
        }
        self.facade.detail(principal, id, pin, after, limit)
    }

    fn preview(
        &self,
        principal: &Principal,
        page_id: PageId,
        pin: Option<&RootName>,
        request: &Quote,
    ) -> Result<DiscussionPreviewDto, ServiceError> {
        self.facade.preview(principal, page_id, pin, request)
    }
}

impl DiscussionFacade for ObservedDiscussionFacade {
    fn start(
        &self,
        principal: &Principal,
        page_id: PageId,
        root: Option<&RootName>,
        anchor: &DiscussionAnchorRequest,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.facade.start(principal, page_id, root, anchor, body)
    }

    fn comment(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.facade.comment(principal, id, root, body)
    }

    fn edit(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment: &CommentId,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.facade.edit(principal, id, root, comment, body)
    }

    fn retract(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment: &CommentId,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.facade.retract(principal, id, root, comment)
    }

    fn resolve(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.facade.resolve(principal, id, root)
    }

    fn reopen(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.facade.reopen(principal, id, root)
    }

    fn reattach(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        anchor: &Quote,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.facade.reattach(principal, id, root, anchor)
    }

    fn purge(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment: &CommentId,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        self.facade.purge(principal, id, root, comment)
    }
}
