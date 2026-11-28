//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/KtorServer.kt`.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::io::{self, IoSlice};
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::put_service;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use http_body_util::BodyExt;
use hyper::body::{Body as HttpBody, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::{Service as HyperService, service_fn};
use hyper_util::rt::TokioIo;
use plainbase_config::AuthMode;
use plainbase_domain::{kt, root::ServerTopLevel};
use plainbase_protocol::ErrorCodes;
use rmcp::ServerHandler;
use tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::sync::{oneshot, watch};
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_util::sync::CancellationToken;
use tower::{Layer, Service};
use tower_http::catch_panic::CatchPanicLayer;
use tracing::instrument::WithSubscriber;

use crate::mcp::{McpAuthorityConfigError, build_plainbase_mcp_server, mcp_routes_with};
use crate::routes::{
    EmbeddedFrontend, ExtractedPrincipal, FrontendBundle, SpaTopLevel, admin_route,
    admin_token_routes, admin_user_routes, api_fallback_route, asset_route, auth_routes,
    browse_redirect_route, decode_query_component, discussion_routes, frontend_static_routes,
    health_route, history_routes, malformed_query_message, page_create_routes, page_routes,
    page_write_routes, permalink_route, preview_route, principal_or_refuse_to_shell,
    proposal_routes, respond_error, respond_redirect_preserving_query, root_content_routes,
    search_route, session_routes, setup_routes, spa_shell_routes, theme_routes, tree_route,
    with_admin_route_matching, with_create_route_matching, with_discussion_route_matching,
    with_page_route_matching, with_proposal_history_route_matching,
    with_remaining_api_route_matching,
};
use crate::{
    Admitted, HttpAdmission, InlineScriptHashError, ManagedHttpPolicy, ManagedHttpPolicyRefusal,
    RouteState, install_shell_security_headers, shell_security_headers_plugin,
};

/// Time from a response to the next request's headers, including any unread body.
pub const READ_TIMEOUT: Duration = Duration::from_secs(45);

const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy)]
enum AuthSurface {
    All,
    Builtin,
    Enforced,
}

impl AuthSurface {
    #[must_use]
    fn mounts(self, auth_mode: AuthMode) -> bool {
        match self {
            Self::All => true,
            Self::Builtin => auth_mode == AuthMode::Builtin,
            Self::Enforced => auth_mode != AuthMode::Off,
        }
    }
}

#[derive(Clone, Copy)]
enum BrowserMount {
    Assets,
    Permalink,
    Browse,
    Theme,
    Bundle,
    RootContent,
    Spa,
    PrimaryRedirect,
}

enum Registration {
    Health,
    Rest(AuthSurface, fn() -> Router<RouteState>),
    Pages,
    Discussions,
    Mcp,
    Browser(BrowserMount),
}

const REGISTRATIONS: &[Registration] = &[
    Registration::Health,
    // Password routes must be absent when builtin credentials are disabled.
    Registration::Rest(AuthSurface::Builtin, auth_routes),
    Registration::Rest(AuthSurface::Builtin, setup_routes),
    Registration::Rest(AuthSurface::Builtin, admin_user_routes),
    Registration::Rest(AuthSurface::Enforced, session_routes),
    Registration::Rest(AuthSurface::Enforced, admin_token_routes),
    Registration::Pages,
    Registration::Rest(AuthSurface::All, page_create_routes),
    Registration::Rest(AuthSurface::All, proposal_routes),
    Registration::Discussions,
    Registration::Mcp,
    Registration::Rest(AuthSurface::All, history_routes),
    Registration::Rest(AuthSurface::All, preview_route),
    Registration::Rest(AuthSurface::All, tree_route),
    Registration::Rest(AuthSurface::All, search_route),
    Registration::Rest(AuthSurface::All, admin_route),
    Registration::Rest(AuthSurface::All, api_fallback_route),
    Registration::Browser(BrowserMount::Assets),
    Registration::Browser(BrowserMount::Permalink),
    Registration::Browser(BrowserMount::Browse),
    Registration::Browser(BrowserMount::Theme),
    Registration::Browser(BrowserMount::Bundle),
    Registration::Browser(BrowserMount::RootContent),
    Registration::Browser(BrowserMount::Spa),
    Registration::Browser(BrowserMount::PrimaryRedirect),
];

impl BrowserMount {
    const fn segments(self) -> &'static [&'static str] {
        match self {
            Self::Assets => &[ServerTopLevel::ASSETS],
            Self::Permalink => &[ServerTopLevel::PERMALINK],
            Self::Browse => &[ServerTopLevel::BROWSE],
            Self::Theme => &[ServerTopLevel::PLAINBASE],
            Self::Spa => SpaTopLevel::SEGMENTS,
            Self::Bundle | Self::RootContent | Self::PrimaryRedirect => &[],
        }
    }
}

/// The constant top-level routes mounted for this auth mode. Configured roots are parameters.
pub fn mounted_top_level_segments(auth_mode: AuthMode) -> BTreeSet<&'static str> {
    let mut segments = BTreeSet::new();
    for registration in REGISTRATIONS {
        match registration {
            Registration::Health => {
                segments.insert(ServerTopLevel::HEALTHZ);
            }
            Registration::Rest(surface, _) if surface.mounts(auth_mode) => {
                segments.insert(ServerTopLevel::API);
            }
            Registration::Pages => {
                segments.insert(ServerTopLevel::API);
            }
            Registration::Browser(BrowserMount::Bundle) => {
                segments.extend(FrontendBundle::FILES);
                segments.extend(FrontendBundle::DIRECTORIES);
            }
            Registration::Browser(mount) => segments.extend(mount.segments()),
            _ => {}
        }
    }
    segments
}

#[derive(Debug, thiserror::Error)]
pub enum HttpModuleError {
    #[error(transparent)]
    Shell(#[from] InlineScriptHashError),
    #[error(transparent)]
    Mcp(#[from] McpAuthorityConfigError),
}

/// The mounted HTTP routes and their request boundary. Transport-derived cookie settings are
/// already part of the sealed state so the login and session routes agree about the cookie.
#[derive(Debug)]
pub struct HttpModule {
    routes: Router,
    state: RouteState,
    auth_mode: AuthMode,
    managed: Option<Arc<ManagedHttpPolicy>>,
    shell_csp: Option<HeaderValue>,
}

impl HttpModule {
    /// Diagnostic view of the route tree before the HTTP boundary wraps it as a service.
    #[doc(hidden)]
    pub fn registered_routes(&self) -> impl std::fmt::Debug + '_ {
        &self.routes
    }

    pub fn into_router(self, admission: Arc<HttpAdmission>, read_timeout: Duration) -> Router {
        let routes = with_remaining_api_route_matching(self.routes);
        let routes = with_create_route_matching(routes);
        let routes = with_admin_route_matching(routes, self.auth_mode);
        let routes = with_proposal_history_route_matching(routes);
        let routes = with_discussion_route_matching(routes, &self.state);
        let routes = with_page_route_matching(routes);
        apply_layers(
            routes,
            self.managed,
            admission,
            self.shell_csp,
            read_timeout,
        )
    }
}

/// Build the same module for the server and in-process clients. Managed listeners expose the
/// instance identity through health and never construct the MCP service.
pub fn plainbase_module(
    state: RouteState,
    frontend: EmbeddedFrontend,
    managed: Option<Arc<ManagedHttpPolicy>>,
    cancellation_token: CancellationToken,
) -> Result<HttpModule, HttpModuleError> {
    plainbase_module_with_mcp(
        state,
        frontend,
        managed,
        cancellation_token,
        build_plainbase_mcp_server,
    )
}

/// Compose the full module with an observing MCP handler for integration tests.
#[doc(hidden)]
pub fn plainbase_module_with_mcp<H: ServerHandler>(
    state: RouteState,
    frontend: EmbeddedFrontend,
    managed: Option<Arc<ManagedHttpPolicy>>,
    cancellation_token: CancellationToken,
    build_mcp_handler: impl Fn(RouteState) -> H + Send + Sync + 'static,
) -> Result<HttpModule, HttpModuleError> {
    let shell_csp = install_shell_security_headers(&frontend)?;
    let auth_mode = if state.inputs().builtin_auth_enabled() {
        AuthMode::Builtin
    } else if state.inputs().proxy_auth_enabled() {
        AuthMode::Proxy
    } else {
        AuthMode::Off
    };
    let mut build_mcp_handler = Some(build_mcp_handler);
    let browser = state.clone();
    let mut routes: Router = Router::<RouteState>::new().with_state(state.clone());
    for registration in REGISTRATIONS {
        match registration {
            Registration::Health => {
                let instance_id = managed.as_deref().map(ManagedHttpPolicy::instance_id);
                routes = routes.merge(health_route(instance_id).with_state(state.clone()));
            }
            Registration::Rest(surface, mount) if surface.mounts(auth_mode) => {
                routes = routes.merge(mount().with_state(state.clone()));
            }
            Registration::Pages => {
                let writes: Router = page_write_routes().with_state(state.clone());
                routes = routes
                    .merge(page_routes().with_state(state.clone()))
                    .merge(writes.clone())
                    // Axum selects the literal path before the ID parameter, even for PUT.
                    .route(
                        &format!("/{}/v1/pages/by-path", ServerTopLevel::API),
                        put_service(writes),
                    );
            }
            Registration::Discussions => {
                routes = routes.merge(discussion_routes(&state).with_state(state.clone()));
            }
            Registration::Mcp if managed.is_none() => {
                if let Some(build_handler) = build_mcp_handler.take() {
                    routes = routes.merge(mcp_routes_with(
                        state.clone(),
                        cancellation_token.clone(),
                        build_handler,
                    )?);
                }
            }
            _ => {}
        }
    }
    let routes = routes.fallback(move |request| dispatch_browser(browser, frontend, request));
    Ok(HttpModule {
        routes,
        state,
        auth_mode,
        managed,
        shell_csp,
    })
}

async fn dispatch_browser(
    state: RouteState,
    frontend: EmbeddedFrontend,
    request: Request,
) -> Response {
    let path = request.uri().path();
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let segment = segments
        .next()
        .and_then(|segment| decode_query_component(segment, false).ok());
    let get = request.method() == Method::GET;
    let mut content_fallback = false;
    for registration in REGISTRATIONS {
        let Registration::Browser(mount) = registration else {
            continue;
        };
        let matches_segment = segment
            .as_deref()
            .is_some_and(|segment| mount.segments().contains(&segment));
        match mount {
            BrowserMount::Assets | BrowserMount::Permalink | BrowserMount::Browse
                if matches_segment =>
            {
                if !get {
                    return StatusCode::NOT_FOUND.into_response();
                }
                // The handler reads the original target to validate the raw prefix and tail.
                return match mount {
                    BrowserMount::Assets => asset_route(state, frontend, request).await,
                    BrowserMount::Permalink => permalink_route(state, request, frontend).await,
                    _ => browse_redirect_route(state, request, frontend).await,
                };
            }
            BrowserMount::Theme if matches_segment => {
                return theme_routes(state, request).await;
            }
            BrowserMount::Bundle => {
                if let Some(matched) = FrontendBundle::match_path(path) {
                    return frontend_static_routes(state, frontend, matched, request).await;
                }
            }
            // The parameterized content mount loses to a constant SPA registration.
            BrowserMount::RootContent => content_fallback = true,
            BrowserMount::Spa if matches_segment => {
                if let Some(literal) = spa_literal(
                    segment.as_deref().unwrap_or_default(),
                    segments.clone().count(),
                    path,
                ) {
                    return if get {
                        spa_shell_routes(state, request, frontend).await
                    } else if literal {
                        StatusCode::METHOD_NOT_ALLOWED.into_response()
                    } else {
                        StatusCode::NOT_FOUND.into_response()
                    };
                }
            }
            BrowserMount::PrimaryRedirect if path == "/" => {
                return if get {
                    redirect_to_primary(state, request).await
                } else {
                    StatusCode::METHOD_NOT_ALLOWED.into_response()
                };
            }
            _ => {}
        }
    }
    if get && content_fallback {
        return root_content_routes(state, request, frontend).await;
    }
    StatusCode::NOT_FOUND.into_response()
}

fn spa_literal(segment: &str, tail_len: usize, path: &str) -> Option<bool> {
    if path.ends_with('/') {
        return None;
    }
    if tail_len == 0 {
        return Some(true);
    }
    SpaTopLevel::PARAMETERIZED
        .iter()
        .filter_map(|pattern| pattern.trim_start_matches('/').split_once('/'))
        .any(|(mount, parameters)| mount == segment && parameters.split('/').count() == tail_len)
        .then_some(false)
}

async fn redirect_to_primary(state: RouteState, request: Request) -> Response {
    let (request, _) = request.into_parts();
    let method = request.method.clone();
    let uri = request.uri.clone();
    let internal = |error: &dyn std::error::Error| {
        tracing::error!(error = %kt::error_chain(error), "unhandled error serving {uri}");
        respond_error(
            &method,
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCodes::INTERNAL_ERROR,
            "Internal server error",
        )
    };
    let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
        return internal(&io::Error::other("request reached route without admission"));
    };
    let target = format!("/{}", state.inputs().primary().value());
    state
        .blocking()
        .run(&admitted, move |services| {
            let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
            // Extract before redirecting even though the destination is a public shell.
            match principal_or_refuse_to_shell(
                services,
                &request.method,
                &request.uri,
                &request.headers,
                peer.as_deref().unwrap_or_default(),
            ) {
                ExtractedPrincipal::Refused(response) => Ok(response),
                ExtractedPrincipal::Resolved(_) => {
                    respond_redirect_preserving_query(&request.uri, &target, false)
                }
            }
        })
        .await
        .map_or_else(
            |error| internal(&error),
            |result| result.unwrap_or_else(|error| internal(&error)),
        )
}

/// Serve HTTP/1 with a per-line request header limit, before Hyper trims header whitespace.
pub fn serve_http1<I, F>(
    builder: &http1::Builder,
    io: I,
    service: impl Fn(http::Request<Incoming>) -> F,
) -> http1::Connection<
    impl hyper::rt::Read + hyper::rt::Write + Unpin,
    impl HyperService<http::Request<Incoming>, Response = Response, Error = Infallible, Future = F>,
>
where
    I: AsyncRead + AsyncWrite + Unpin,
    F: Future<Output = Result<Response, Infallible>>,
{
    let phase = Arc::new(Mutex::new(ReadPhase::head()));
    let io = HeaderLineIo {
        inner: BufReader::new(io),
        phase: Arc::clone(&phase),
    };
    builder.serve_connection(
        TokioIo::new(io),
        service_fn(move |request: http::Request<Incoming>| {
            // Do not interpret lengths or transfer codings independently of Hyper.
            let next = if request.body().is_end_stream() {
                ReadPhase::head()
            } else if let Some(length) = request.body().size_hint().exact() {
                ReadPhase::Fixed(length)
            } else {
                ReadPhase::chunk_size()
            };
            *phase
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = next;
            service(request)
        }),
    )
}

enum ReadPhase {
    Head {
        in_fields: bool,
        line_bytes: usize,
        last_cr: bool,
    },
    AwaitingFraming,
    Fixed(u64),
    ChunkSize {
        size: u64,
        suffix: bool,
    },
    ChunkData(u64),
    ChunkDataEnd,
    Trailers {
        nonempty: bool,
    },
    Refusing(&'static [u8]),
}

impl ReadPhase {
    const fn head() -> Self {
        Self::Head {
            in_fields: false,
            line_bytes: 0,
            last_cr: false,
        }
    }

    const fn chunk_size() -> Self {
        Self::ChunkSize {
            size: 0,
            suffix: false,
        }
    }

    fn scan(&mut self, bytes: &[u8]) -> usize {
        let mut offset = 0;
        while offset < bytes.len() {
            let byte = bytes[offset];
            match self {
                Self::Head {
                    in_fields,
                    line_bytes,
                    last_cr,
                } => {
                    if byte == b'\n' {
                        let blank = *line_bytes == usize::from(*last_cr);
                        if *in_fields && blank {
                            // Hand exactly the head to Hyper before reading any body bytes.
                            *self = Self::AwaitingFraming;
                            return offset + 1;
                        }
                        *in_fields |= !blank;
                        *line_bytes = 0;
                    } else {
                        *line_bytes += 1;
                        if *in_fields
                            && *line_bytes - usize::from(byte == b'\r') > MAX_HEADER_LINE_BYTES
                        {
                            // Hyper emits its normal 400 and closes on a malformed head.
                            *self = Self::Refusing(b"\0\r\n\r\n");
                            return offset;
                        }
                    }
                    *last_cr = byte == b'\r';
                }
                Self::Fixed(remaining) | Self::ChunkData(remaining) => {
                    let count = (bytes.len() - offset)
                        .min(usize::try_from(*remaining).unwrap_or(usize::MAX));
                    *remaining -= count as u64;
                    offset += count;
                    if *remaining == 0 {
                        *self = if matches!(self, Self::Fixed(_)) {
                            Self::head()
                        } else {
                            Self::ChunkDataEnd
                        };
                    }
                    continue;
                }
                Self::ChunkSize { size, suffix } => {
                    // Track boundaries only. Hyper validates chunk framing and extensions.
                    if byte == b'\n' {
                        *self = if *size == 0 {
                            Self::Trailers { nonempty: false }
                        } else {
                            Self::ChunkData(*size)
                        };
                    } else if !*suffix {
                        if let Some(digit) = char::from(byte).to_digit(16) {
                            *size = size.saturating_mul(16).saturating_add(u64::from(digit));
                        } else {
                            *suffix = true;
                        }
                    }
                }
                Self::ChunkDataEnd if byte == b'\n' => *self = Self::chunk_size(),
                Self::ChunkDataEnd => {}
                Self::Trailers { nonempty } => {
                    if byte == b'\n' {
                        if *nonempty {
                            *nonempty = false;
                        } else {
                            *self = Self::head();
                        }
                    } else {
                        *nonempty |= byte != b'\r';
                    }
                }
                Self::AwaitingFraming | Self::Refusing(_) => return offset,
            }
            offset += 1;
        }
        offset
    }
}

struct HeaderLineIo<I> {
    inner: BufReader<I>,
    phase: Arc<Mutex<ReadPhase>>,
}

impl<I: AsyncRead + Unpin> AsyncRead for HeaderLineIo<I> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut phase = this
            .phase
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut inner = Pin::new(&mut this.inner);
        loop {
            match &mut *phase {
                ReadPhase::Refusing(bytes) => {
                    let count = bytes.len().min(out.remaining());
                    out.put_slice(&bytes[..count]);
                    *bytes = &bytes[count..];
                    return Poll::Ready(Ok(()));
                }
                // Hyper calls the service synchronously after parsing the complete head.
                ReadPhase::AwaitingFraming => return Poll::Pending,
                _ => {}
            }
            let bytes = ready!(inner.as_mut().poll_fill_buf(cx))?;
            let bytes = &bytes[..bytes.len().min(out.remaining())];
            let count = phase.scan(bytes);
            if count != 0 || bytes.is_empty() {
                out.put_slice(&bytes[..count]);
                inner.consume(count);
                return Poll::Ready(Ok(()));
            }
        }
    }
}

impl<I: AsyncRead + AsyncWrite + Unpin> AsyncWrite for HeaderLineIo<I> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(self.get_mut().inner.get_mut()).poll_write(cx, bytes)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.get_ref().is_write_vectored()
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(self.get_mut().inner.get_mut()).poll_write_vectored(cx, bytes)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.get_mut().inner.get_mut()).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.get_mut().inner.get_mut()).poll_shutdown(cx)
    }
}

/// One per HTTP/1 connection. Insert a clone into each request's extensions and race
/// [`Self::expired`] against the connection future, in addition to hyper's header timer.
#[derive(Debug, Clone, Default)]
pub struct HttpReadDeadline(watch::Sender<Option<Instant>>, watch::Sender<bool>);

impl HttpReadDeadline {
    /// Resolves when the connection must close while draining or waiting for the next headers.
    /// Requests with no unread body use hyper's regular header timer.
    pub async fn expired(&self) {
        let mut changes = self.0.subscribe();
        let mut closed = self.1.subscribe();
        loop {
            // A later request resets the deadline but cannot clear a terminal close.
            if *closed.borrow_and_update() {
                return;
            }
            let deadline = *changes.borrow_and_update();
            if let Some(deadline) = deadline {
                tokio::select! {
                    biased;
                    _ = closed.changed() => {}
                    _ = changes.changed() => {}
                    () = sleep_until(deadline) => return,
                }
            } else {
                tokio::select! {
                    biased;
                    _ = closed.changed() => {}
                    _ = changes.changed() => {}
                }
            }
        }
    }
}

/// Apply the common request boundary after registering routes and supplying their state.
pub fn apply_layers(
    router: Router,
    managed: Option<Arc<ManagedHttpPolicy>>,
    admission: Arc<HttpAdmission>,
    shell_csp: Option<HeaderValue>,
    read_timeout: Duration,
) -> Router {
    let shell_headers = move |response: Response| {
        let shell_csp = shell_csp.as_ref();
        std::future::ready(match shell_csp {
            Some(csp) => shell_security_headers_plugin(csp, response),
            None => response,
        })
    };

    // Wrap the router as a service so even fallbacks and invalid targets go through the boundary
    // before route lookup. Axum applies the last layer first.
    Router::new()
        .fallback_service(router)
        .layer(middleware::map_response(shell_headers))
        .layer(middleware::from_fn(catch_panic))
        .layer(middleware::from_fn(malformed_target))
        .layer(middleware::from_fn_with_state(admission, admit))
        .layer(middleware::from_fn_with_state(managed, managed_refusal))
        .layer(middleware::from_fn(refuse_unknown_expectation))
        .layer(middleware::from_fn_with_state(read_timeout, drain_request))
}

/// The one reading of `Expect` shared by the 417 refusal and drain suppression. An unknown
/// expectation in any field wins over a `100-continue` in another, whatever their order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expectation {
    Absent,
    Continue,
    Unknown,
}

impl Expectation {
    fn of(headers: &HeaderMap) -> Self {
        let mut fields = headers.get_all(header::EXPECT).iter().peekable();
        if fields.peek().is_none() {
            Self::Absent
        } else if fields.all(is_continue) {
            Self::Continue
        } else {
            Self::Unknown
        }
    }
}

async fn refuse_unknown_expectation(request: Request, next: Next) -> Response {
    if Expectation::of(request.headers()) == Expectation::Unknown {
        return Response::builder()
            .status(StatusCode::EXPECTATION_FAILED)
            .body(Body::empty())
            .unwrap_or_else(|_| unreachable!("fixed status and empty body"));
    }
    next.run(request).await
}

fn is_continue(value: &HeaderValue) -> bool {
    value.as_bytes().eq_ignore_ascii_case(b"100-continue")
}

async fn drain_request(
    State(read_timeout): State<Duration>,
    request: Request,
    next: Next,
) -> Response {
    let connection = request.extensions().get::<HttpReadDeadline>().cloned();
    if let Some(connection) = &connection {
        connection
            .0
            .send_if_modified(|deadline| deadline.take().is_some());
    }
    if request.body().is_end_stream() {
        return next.run(request).await;
    }

    let expect_continue = Expectation::of(request.headers()) == Expectation::Continue;
    let (handoff, mut remainder) = oneshot::channel();
    let response = next
        .run(request.map(|body| {
            Body::new(DrainBody {
                body: Some(body),
                handoff: Some(handoff),
                expect_continue,
                polled: false,
            })
        }))
        .await;
    if let Ok(mut body) = remainder.try_recv()
        && !body.is_end_stream()
    {
        // The refusal can go out while the client still has the rest of the body. The drain
        // holds only the body, so it cannot extend the admission ticket's lifetime.
        let deadline = Instant::now() + read_timeout;
        if let Some(connection) = &connection {
            connection.0.send_replace(Some(deadline));
        }
        let drain = tokio::spawn(
            async move {
                let _ = timeout_at(deadline, async {
                    while let Some(Ok(_)) = body.frame().await {}
                })
                .await;
            }
            .with_current_subscriber(),
        );
        // A panic stays contained to this connection: log it and close the connection.
        tokio::spawn(
            async move {
                if let Err(error) = drain.await
                    && error.is_panic()
                {
                    let payload = error.into_panic();
                    tracing::error!(
                        error = panic_detail(payload.as_ref()),
                        "panic while draining a refused request body"
                    );
                    if let Some(connection) = connection {
                        connection.1.send_replace(true);
                    }
                }
            }
            .with_current_subscriber(),
        );
    }
    response
}

fn panic_detail(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("non-string panic payload")
}

struct DrainBody {
    body: Option<Body>,
    handoff: Option<oneshot::Sender<Body>>,
    expect_continue: bool,
    polled: bool,
}

impl HttpBody for DrainBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = self.get_mut();
        this.polled = true;
        let Some(body) = this.body.as_mut() else {
            return Poll::Ready(None);
        };
        let frame = Pin::new(body).poll_frame(cx);
        if matches!(frame, Poll::Ready(None | Some(Err(_)))) {
            this.body = None;
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.as_ref().is_none_or(HttpBody::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        self.body
            .as_ref()
            .map_or_else(|| SizeHint::with_exact(0), HttpBody::size_hint)
    }
}

impl Drop for DrainBody {
    fn drop(&mut self) {
        // Polling a never-read Expect body would invite an upload that was already refused.
        if self.expect_continue && !self.polled {
            return;
        }
        if let (Some(handoff), Some(body)) = (self.handoff.take(), self.body.take()) {
            let _ = handoff.send(body);
        }
    }
}

async fn managed_refusal(
    State(managed): State<Option<Arc<ManagedHttpPolicy>>>,
    request: Request,
    next: Next,
) -> Response {
    if let Some(managed) = managed {
        let hosts = managed_header_values(request.headers(), header::HOST);
        let origins = managed_header_values(request.headers(), header::ORIGIN);
        if let Some(refusal) = managed.refusal(request.method().as_str(), &hosts, &origins) {
            let status = match refusal {
                ManagedHttpPolicyRefusal::Host => StatusCode::MISDIRECTED_REQUEST,
                ManagedHttpPolicyRefusal::Origin => StatusCode::FORBIDDEN,
            };
            let response = respond_error(
                request.method(),
                status,
                refusal.code(),
                "Managed request authority refused",
            );
            return close_after_response(response);
        }
    }
    next.run(request).await
}

fn managed_header_values(headers: &HeaderMap, name: HeaderName) -> Vec<&str> {
    // Keep every field, including undecodable ones. Empty text cannot match a bound authority
    // or origin, while dropping an invalid Origin would make it indistinguishable from absence.
    headers
        .get_all(name)
        .iter()
        .map(|value| value.to_str().unwrap_or_default())
        .collect()
}

async fn admit(
    State(admission): State<Arc<HttpAdmission>>,
    mut request: Request,
    next: Next,
) -> Response {
    let admitted = match admission.try_admit() {
        Ok(admitted) => admitted,
        Err(refusal) => {
            let response = respond_error(
                request.method(),
                StatusCode::SERVICE_UNAVAILABLE,
                refusal.code(),
                refusal.message(),
            );
            return close_after_response(response);
        }
    };
    // The request and any running hops share one ticket. Keep it here until the request finishes,
    // even if an inner service takes ownership of the extension.
    request.extensions_mut().insert(admitted.clone());
    let response = next.run(request).await;
    drop(admitted);
    response
}

fn close_after_response(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

async fn malformed_target(request: Request, next: Next) -> Response {
    let uri = request.uri();
    if malformed_escape(uri.path()) {
        tracing::debug!("rejected undecodable request {uri}");
        return respond_error(
            request.method(),
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_PATH,
            "Malformed percent-encoding in request path",
        );
    }
    if let Some(query) = uri.query()
        && query.split('&').take(1000).any(|field| {
            let name = field.split_once('=').map_or(field, |(name, _)| name);
            !kt::is_blank(name) && malformed_escape(field)
        })
    {
        tracing::debug!("rejected undecodable query string {uri}");
        return respond_error(
            request.method(),
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_QUERY,
            &malformed_query_message(query),
        );
    }
    next.run(request).await
}

#[must_use]
fn malformed_escape(text: &str) -> bool {
    // Check the wire grammar without decoding it. Routes still need the original escapes,
    // including valid escapes for separators that their own path grammar can refuse.
    let mut bytes = text.bytes();
    while bytes.any(|byte| byte == b'%') {
        if !bytes.next().is_some_and(|byte| byte.is_ascii_hexdigit())
            || !bytes.next().is_some_and(|byte| byte.is_ascii_hexdigit())
        {
            return true;
        }
    }
    false
}

async fn catch_panic(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let uri = request.uri().clone();
    let catch = CatchPanicLayer::custom(move |payload: Box<dyn std::any::Any + Send>| {
        tracing::error!(
            error = panic_detail(payload.as_ref()),
            "unhandled error serving {uri}"
        );
        respond_error(
            &method,
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCodes::INTERNAL_ERROR,
            "Internal server error",
        )
    });
    // Dropping a cancelled future has no panic or response to handle.
    catch
        .layer(next)
        .call(request)
        .await
        .unwrap_or_else(|never| match never {})
        .map(Body::new)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::routing::{get, put};
    use hyper::body::Incoming;
    use hyper::client::conn::http1::{self, SendRequest};
    use hyper_util::rt::{TokioIo, TokioTimer};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
    use tokio::time::timeout;

    use super::*;
    use crate::Admitted;
    use crate::routes::{receive_body_capped, respond_body_too_large};

    const WIRE_TIMEOUT: Duration = Duration::from_secs(5);

    async fn connection(
        admission: Arc<HttpAdmission>,
        reached: Arc<AtomicUsize>,
    ) -> SendRequest<Body> {
        let probe = move |request: Request| {
            reached.fetch_add(1, Ordering::Relaxed);
            std::future::ready(if request.extensions().get::<Admitted>().is_some() {
                StatusCode::OK
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            })
        };
        let routes = Router::new()
            .route("/probe", get(probe.clone()))
            .fallback(probe);
        let service = apply_layers(routes, None, admission, None, READ_TIMEOUT);
        let (client, _) = raw_connection(service);
        let (send, connection) = http1::handshake(TokioIo::new(client.into_inner()))
            .await
            .unwrap();
        tokio::spawn(connection.with_current_subscriber());
        send
    }

    fn raw_connection(service: Router) -> (BufReader<DuplexStream>, HttpReadDeadline) {
        raw_connection_with(service, Body::new, WIRE_TIMEOUT)
    }

    fn raw_connection_with(
        service: Router,
        wrap: fn(Incoming) -> Body,
        header_timeout: Duration,
    ) -> (BufReader<DuplexStream>, HttpReadDeadline) {
        let (client, server) = tokio::io::duplex(4096);
        let deadline = HttpReadDeadline::default();
        let server_deadline = deadline.clone();
        tokio::spawn(
            async move {
                let mut builder = hyper::server::conn::http1::Builder::new();
                builder
                    .half_close(true)
                    .timer(TokioTimer::new())
                    .header_read_timeout(header_timeout)
                    .auto_date_header(false);
                let connection = serve_http1(&builder, server, |mut request| {
                    request.extensions_mut().insert(server_deadline.clone());
                    service.clone().call(request.map(wrap))
                });
                tokio::select! {
                    biased;
                    () = server_deadline.expired() => {}
                    result = connection => result.unwrap(),
                }
            }
            .with_current_subscriber(),
        );
        (BufReader::new(client), deadline)
    }

    async fn send(client: &mut SendRequest<Body>, path: &str) -> http::Response<Incoming> {
        let request = http::Request::builder()
            .uri(path)
            .header(header::HOST, "plainbase")
            .body(Body::empty())
            .unwrap();
        tokio::time::timeout(WIRE_TIMEOUT, client.send_request(request))
            .await
            .unwrap()
            .unwrap()
    }

    async fn assert_refusal(response: http::Response<Incoming>, case: &str) {
        let rows = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-layers/admission.tsv"
        ));
        assert_eq!(rows.lines().count(), 2);
        let (status, close, body) = rows
            .lines()
            .find_map(|line| {
                let mut fields = line.split('\t');
                (fields.next() == Some(case)).then(|| {
                    let [status, close, body] = std::array::from_fn(|_| fields.next().unwrap());
                    assert!(fields.next().is_none());
                    (status.parse::<StatusCode>().unwrap(), close, body)
                })
            })
            .unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(response.headers()[header::CONNECTION], close);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
        let bytes = tokio::time::timeout(WIRE_TIMEOUT, response.into_body().collect())
            .await
            .unwrap()
            .unwrap()
            .to_bytes();
        assert_eq!(bytes, body);
    }

    #[tokio::test]
    async fn admission_refuses_before_arm_without_reaching_the_handler() {
        let reached = Arc::new(AtomicUsize::new(0));
        let mut client = connection(Arc::new(HttpAdmission::new()), Arc::clone(&reached)).await;
        let response = send(&mut client, "/probe").await;
        assert_eq!(
            reached.load(Ordering::Relaxed),
            0,
            "handler reached before arm"
        );
        assert_refusal(response, "starting").await;
    }

    #[tokio::test]
    async fn admission_refuses_after_close_without_reaching_the_handler() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        admission.close();
        let reached = Arc::new(AtomicUsize::new(0));
        let mut client = connection(admission, Arc::clone(&reached)).await;
        let response = send(&mut client, "/fallback").await;
        assert_eq!(
            reached.load(Ordering::Relaxed),
            0,
            "handler reached after close"
        );
        assert_refusal(response, "shutting_down").await;
    }

    #[tokio::test]
    async fn admission_refuses_after_close_on_an_open_keep_alive_connection() {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let reached = Arc::new(AtomicUsize::new(0));
        let mut client = connection(Arc::clone(&admission), Arc::clone(&reached)).await;
        assert_eq!(send(&mut client, "/probe").await.status(), StatusCode::OK);
        assert_eq!(reached.load(Ordering::Relaxed), 1);
        admission.close();
        let response = send(&mut client, "/fallback").await;
        assert_eq!(
            reached.load(Ordering::Relaxed),
            1,
            "handler reached after close"
        );
        assert_refusal(response, "shutting_down").await;
    }

    async fn over_cap(mut request: Request) -> Response {
        assert!(
            receive_body_capped(&mut request, 128)
                .await
                .unwrap()
                .is_none()
        );
        respond_body_too_large(128)
    }

    const REMAINDER_SIZE: usize = 128 * 1024;
    const OBSERVATION_TOLERANCE: Duration = Duration::from_millis(100);
    const SHORT_READ_TIMEOUT: Duration = Duration::from_secs(1);

    #[derive(Debug)]
    struct RefusalCase {
        target: &'static str,
        host: &'static str,
        origin: &'static str,
        framing: &'static str,
        initially_sent: usize,
        status: &'static str,
        connection: &'static str,
        outcome: &'static str,
        body: &'static str,
    }

    impl RefusalCase {
        fn load(case: &str) -> Self {
            let fixture = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/http-layers/refused-bodies.tsv"
            ));
            assert_eq!(fixture.lines().count(), 9);
            let mut fields = fixture
                .lines()
                .map(|row| row.split('\t'))
                .find(|fields| fields.clone().next() == Some(case))
                .unwrap();
            assert_eq!(fields.next(), Some(case));
            let [
                target,
                host,
                origin,
                framing,
                initially_sent,
                status,
                connection,
                outcome,
                body,
            ] = std::array::from_fn(|_| fields.next().unwrap());
            assert!(fields.next().is_none());
            Self {
                target,
                host,
                origin,
                framing,
                initially_sent: initially_sent.parse().unwrap(),
                status,
                connection,
                outcome,
                body,
            }
        }

        async fn begin(&self, wire: &mut BufReader<DuplexStream>) {
            let length = REMAINDER_SIZE + self.initially_sent;
            let mut head = format!("PUT {} HTTP/1.1\r\nHost: {}\r\n", self.target, self.host);
            if self.origin != "-" {
                head.push_str(&format!("Origin: {}\r\n", self.origin));
            }
            if self.outcome == "expect" {
                head.push_str("Expect: 100-Continue\r\n");
            }
            if self.framing == "chunked" {
                head.push_str(&format!("Transfer-Encoding: chunked\r\n\r\n{length:x}\r\n"));
            } else {
                head.push_str(&format!("Content-Length: {length}\r\n\r\n"));
            }
            write_wire(wire, head.as_bytes()).await;
            write_wire(wire, &vec![b'x'; self.initially_sent]).await;
        }

        async fn finish(&self, wire: &mut BufReader<DuplexStream>) {
            write_wire(wire, &vec![b'x'; REMAINDER_SIZE]).await;
            if self.framing == "chunked" {
                write_wire(wire, b"\r\n0\r\n\r\n").await;
            }
        }
    }

    async fn write_wire(wire: &mut BufReader<DuplexStream>, bytes: &[u8]) {
        timeout(WIRE_TIMEOUT, wire.write_all(bytes))
            .await
            .expect("timed out writing request")
            .expect("connection closed while sending the request");
    }

    async fn assert_response(
        wire: &mut BufReader<DuplexStream>,
        status: &str,
        connection: &str,
        body: &str,
    ) {
        timeout(WIRE_TIMEOUT, async {
            let mut line = String::new();
            wire.read_line(&mut line).await.unwrap();
            assert_eq!(line.split_ascii_whitespace().next(), Some("HTTP/1.1"));
            assert_eq!(line.split_ascii_whitespace().nth(1), Some(status), "{line}");
            let mut headers = HeaderMap::new();
            loop {
                line.clear();
                assert_ne!(wire.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                headers.append(
                    name.parse::<HeaderName>().unwrap(),
                    value.trim().parse().unwrap(),
                );
            }
            assert_eq!(
                headers
                    .get(header::CONNECTION)
                    .map(|value| value.to_str().unwrap()),
                (connection != "-").then_some(connection)
            );
            let length: usize = headers[header::CONTENT_LENGTH]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(length, body.len());
            let mut bytes = vec![0; length];
            wire.read_exact(&mut bytes).await.unwrap();
            assert_eq!(bytes, body.as_bytes());
        })
        .await
        .expect("timed out reading the full HTTP response");
    }

    async fn assert_eof(wire: &mut BufReader<DuplexStream>) {
        assert_eq!(
            timeout(WIRE_TIMEOUT, wire.read(&mut [0]))
                .await
                .expect("connection did not close")
                .unwrap(),
            0
        );
    }

    fn probe_service() -> Router {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let routes = Router::new().route(
            "/probe",
            get(|| async { StatusCode::OK }).put(|| async { StatusCode::CREATED }),
        );
        apply_layers(routes, None, admission, None, READ_TIMEOUT)
    }

    #[tokio::test]
    async fn unknown_expect_is_refused_before_body_and_connection_is_reusable() {
        for expect in [
            "Expect: surprise\r\n",
            "Expect: surprise\r\nExpect: 100-continue\r\n",
            "Expect: 100-continue\r\nExpect: surprise\r\n",
        ] {
            let (mut wire, _) = raw_connection(probe_service());
            let head = format!(
                "PUT /probe HTTP/1.1\r\nHost: plainbase\r\nContent-Length: 3\r\n{expect}\r\n"
            );
            write_wire(&mut wire, head.as_bytes()).await;
            assert_response(&mut wire, "417", "-", "").await;
            write_wire(
                &mut wire,
                b"abcGET /probe HTTP/1.1\r\nHost: plainbase\r\n\r\n",
            )
            .await;
            assert_response(&mut wire, "200", "-", "").await;
        }
    }

    #[tokio::test]
    async fn header_line_at_8_kib_is_accepted() {
        let (mut wire, _) = raw_connection(probe_service());
        write_wire(&mut wire, b"GET /probe HTTP/1.1\r\nHost: plainbase\r\n").await;
        let line = format!("X-Probe: {}", "x".repeat(8192 - "X-Probe: ".len()));
        write_wire(&mut wire, line.as_bytes()).await;
        write_wire(&mut wire, b"\r").await;
        write_wire(&mut wire, b"\n\r\n").await;
        assert_response(&mut wire, "200", "-", "").await;
    }

    #[tokio::test]
    async fn header_line_over_8_kib_is_refused_and_connection_closes() {
        for length in [8193, 16 * 1024] {
            let (mut wire, _) = raw_connection(probe_service());
            write_wire(&mut wire, b"GET /probe HTTP/1.1\r\nHost: plainbase\r\n\r\n").await;
            assert_response(&mut wire, "200", "-", "").await;

            let prefix = "GET /probe HTTP/1.1\r\nHost: plainbase\r\nX-Probe: ";
            let request = format!("{prefix}{}\r\n\r\n", " ".repeat(length - "X-Probe: ".len()));
            // The peer may close while the oversized line is still being written.
            let result = timeout(WIRE_TIMEOUT, wire.write_all(request.as_bytes()))
                .await
                .expect("timed out sending the oversized header");
            if let Err(error) = result {
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            }
            let mut line = String::new();
            timeout(WIRE_TIMEOUT, wire.read_line(&mut line))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(line, "HTTP/1.1 400 Bad Request\r\n");
            timeout(WIRE_TIMEOUT, wire.read_to_end(&mut Vec::new()))
                .await
                .unwrap()
                .unwrap();
        }
    }

    async fn exercise_refused_body(name: &str) {
        let case = RefusalCase::load(name);
        let admission = Arc::new(HttpAdmission::new());
        if case.status != "503" {
            assert_eq!(admission.arm(), Ok(true));
        }
        let managed = matches!(name, "managed_host" | "managed_origin").then(|| {
            let policy = ManagedHttpPolicy::new("test".into());
            policy.bind("127.0.0.1", 8675).unwrap();
            Arc::new(policy)
        });
        let routes = Router::new()
            .route("/probe", get(|| async { StatusCode::OK }))
            .route("/cap", put(over_cap));
        let read_timeout = if matches!(case.outcome, "held" | "late_headers") {
            SHORT_READ_TIMEOUT
        } else {
            READ_TIMEOUT
        };
        let service = apply_layers(routes, managed, Arc::clone(&admission), None, read_timeout);
        let (mut wire, deadline) = raw_connection(service);
        case.begin(&mut wire).await;
        assert_response(&mut wire, case.status, case.connection, case.body).await;
        let received = Instant::now();
        assert_eq!(admission.admitted_count(), 0);

        match case.outcome {
            "reuse" => {
                case.finish(&mut wire).await;
                write_wire(&mut wire, b"GET /probe HTTP/1.1\r\nHost: plainbase\r\n\r\n").await;
                assert_response(&mut wire, "200", "-", "").await;
                assert_eq!(*deadline.0.borrow(), None);
            }
            "close" => {
                case.finish(&mut wire).await;
                assert_eof(&mut wire).await;
            }
            "expect" => {
                assert_eof(&mut wire).await;
                assert_eq!(*deadline.0.borrow(), None);
            }
            "held" | "late_headers" => {
                // One deadline runs from the refusal: neither body progress nor drain completion
                // at half the interval may start a fresh one.
                assert!(timeout(read_timeout / 2, wire.read_u8()).await.is_err());
                if case.outcome == "held" {
                    write_wire(&mut wire, b"more body bytes").await;
                } else {
                    case.finish(&mut wire).await;
                }
                assert_eof(&mut wire).await;
                // The deadline runs from the refusal, which precedes the client's receipt of it.
                let elapsed = received.elapsed();
                assert!(
                    elapsed >= read_timeout - OBSERVATION_TOLERANCE,
                    "closed early: {elapsed:?}"
                );
                assert!(
                    elapsed < read_timeout * 5 / 4,
                    "deadline was renewed: {elapsed:?}"
                );
            }
            _ => panic!("unknown refusal outcome: {}", case.outcome),
        }
    }

    #[tokio::test]
    async fn drain_over_cap_content_length() {
        exercise_refused_body("cap_fixed").await;
    }

    #[tokio::test]
    async fn drain_over_cap_chunked() {
        exercise_refused_body("cap_chunked").await;
    }

    #[tokio::test]
    async fn drain_malformed_target() {
        exercise_refused_body("malformed_target").await;
    }

    #[tokio::test]
    async fn drain_admission_refusal_then_close() {
        exercise_refused_body("admission").await;
    }

    #[tokio::test]
    async fn drain_managed_host_refusal_then_close() {
        exercise_refused_body("managed_host").await;
    }

    #[tokio::test]
    async fn drain_managed_origin_refusal_then_close() {
        exercise_refused_body("managed_origin").await;
    }

    #[tokio::test]
    async fn drain_held_remainder_ends_at_the_supplied_deadline() {
        exercise_refused_body("held").await;
    }

    #[tokio::test]
    async fn drain_completion_does_not_renew_the_read_deadline() {
        exercise_refused_body("late_headers").await;
    }

    struct PanicBody(Incoming);

    impl HttpBody for PanicBody {
        type Data = Bytes;
        type Error = axum::Error;

        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
            panic!("drain body failure");
        }

        fn is_end_stream(&self) -> bool {
            self.0.is_end_stream()
        }
    }

    #[derive(Clone, Default)]
    struct ErrorLog(Arc<Mutex<Vec<String>>>);

    impl tracing::Subscriber for ErrorLog {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            struct Fields(String);
            impl tracing::field::Visit for Fields {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    self.0.push_str(&format!("{}={value:?} ", field.name()));
                }
            }
            let mut fields = Fields(String::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields.0);
        }

        fn enter(&self, _: &tracing::span::Id) {}

        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[tokio::test]
    async fn drain_panic_is_logged_and_closes_the_connection() {
        let log = ErrorLog::default();
        let _guard = tracing::subscriber::set_default(log.clone());
        // Hyper's next-header timer outlasts the client wait, so it cannot close the stream.
        let (mut wire, _) = raw_connection_with(
            probe_service(),
            |body| Body::new(PanicBody(body)),
            WIRE_TIMEOUT * 10,
        );
        write_wire(
            &mut wire,
            b"PUT /assets/%GG HTTP/1.1\r\nHost: plainbase\r\nContent-Length: 3\r\n\r\nabc",
        )
        .await;
        let body = r#"{"error":{"code":"invalid_path","message":"Malformed percent-encoding in request path"}}"#;
        assert_response(&mut wire, "400", "-", body).await;
        // The body is complete, and neither Hyper's header timer nor the 45 s read deadline can
        // fire within the wire timeout, so only the close signal ends the connection.
        assert_eof(&mut wire).await;
        let lines = log.0.lock().unwrap().join("\n");
        assert!(lines.contains("drain body failure"), "{lines}");
        assert!(lines.contains("panic while draining"), "{lines}");
    }

    #[tokio::test]
    async fn drain_skips_an_unpolled_expect_continue_body() {
        exercise_refused_body("expect_continue").await;
    }
}
