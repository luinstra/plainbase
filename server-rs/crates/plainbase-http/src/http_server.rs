//! HTTP routing, connection handling, and server lifecycle.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::future::poll_fn;
use std::io::{self, IoSlice};
use std::net::{IpAddr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::task::{Context, Poll, ready};
use std::thread;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::put_service;
use axum::{Extension, Router};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use http_body_util::BodyExt;
use hyper::body::{Body as HttpBody, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::{Service as HyperService, service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use plainbase_config::AuthMode;
use plainbase_domain::{compat, root::ServerTopLevel};
use plainbase_lifecycle::{CleanupDomain, CompletionWait, FailureSink, StopCause, StopLatch};
use plainbase_protocol::ErrorCodes;
use rmcp::ServerHandler;
use tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::sync::{mpsc as async_mpsc, oneshot, watch};
use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, sleep, sleep_until, timeout_at};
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
    validate_links_route, with_admin_route_matching, with_create_route_matching,
    with_discussion_route_matching, with_page_route_matching, with_proposal_history_route_matching,
    with_remaining_api_route_matching,
};
use crate::{
    AdmissionError, Admitted, HttpAdmission, InlineScriptHashError, LocalAuthority,
    ManagedHttpPolicy, ManagedHttpPolicyRefusal, RouteState, install_shell_security_headers,
    shell_security_headers_plugin,
};

/// Time from a response to the next request's headers, including any unread body.
pub const READ_TIMEOUT: Duration = Duration::from_secs(45);

const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;

const STOP_GRACE: Duration = Duration::from_secs(3);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Engine and application disposal forecast for shutdown diagnostics. Tickets still drain to completion.
pub const HTTP_STOP_BOUND_MILLIS: i64 = 10_000;

type BoxError = Box<dyn Error + Send + Sync>;
type PanicPayload = Box<dyn std::any::Any + Send>;

pub fn http_runtime() -> io::Result<Runtime> {
    let cores = thread::available_parallelism().map_or(1, std::num::NonZero::get);
    Builder::new_multi_thread()
        .max_blocking_threads(64.max(cores))
        .enable_all()
        .build()
}

/// An uncaught task or stop-step failure with its original error or panic payload.
#[derive(Debug)]
pub enum HttpFailure {
    Error(BoxError),
    Panic(PanicPayload),
}

impl HttpFailure {
    pub fn message(&self) -> String {
        match self {
            Self::Error(error) => error.to_string(),
            Self::Panic(payload) => panic_detail(payload.as_ref()).to_owned(),
        }
    }

    fn diagnostic(&self) -> String {
        match self {
            Self::Error(error) => compat::error_chain(error.as_ref()),
            Self::Panic(_) => self.message(),
        }
    }

    /// Returns a typed error as a value and resumes an original panic.
    pub fn into_result(self) -> Result<(), BoxError> {
        match self {
            Self::Error(error) => Err(error),
            Self::Panic(payload) => resume_unwind(payload),
        }
    }
}

#[derive(Debug, Default)]
pub struct HttpStopOutcome {
    /// First failure and subsequent failures, in stop-step order.
    pub stop_failures: Vec<HttpFailure>,
    /// The original application failure, delivered after the stop steps to its selected owner.
    pub engine_failure: Option<HttpFailure>,
}

impl HttpStopOutcome {
    /// Teardown failures precede the engine failure delivered by stop.
    fn into_failures(self) -> impl Iterator<Item = HttpFailure> {
        self.stop_failures.into_iter().chain(self.engine_failure)
    }
}

#[derive(Clone)]
enum StopFailureReplay {
    Error(String),
    Panic(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineFailureOwner {
    Stop,
    Join,
    /// The HTTP closer reports the failure at its teardown position.
    Closer,
}

pub type HttpEngineHook = Arc<dyn Fn() -> Result<(), BoxError> + Send + Sync>;

/// An injected result at the accept boundary. Socket I/O errors use the retry path.
#[doc(hidden)]
#[derive(Debug)]
pub enum AcceptAction {
    Accept,
    Retry(io::Error),
    Terminate(io::Error),
}

#[derive(Clone)]
pub struct HttpServerControl {
    /// Runs after the listener is bound and published, with the engine able to serve.
    pub after_engine_start: Option<HttpEngineHook>,
    /// Runs on the teardown thread after admission closes and before engine shutdown begins.
    pub before_engine_stop: Option<HttpEngineHook>,
    /// Runs after successful engine shutdown. Its failure belongs to the same stop outcome.
    pub after_engine_stop: Option<HttpEngineHook>,
    #[doc(hidden)]
    pub before_accept: Option<Arc<dyn Fn() -> AcceptAction + Send + Sync>>,
    /// Observes the first body poll by the inner service for each admitted request.
    #[doc(hidden)]
    pub body_entry_observer: Option<Arc<dyn Fn() + Send + Sync>>,
    pub read_timeout: Duration,
    pub stop_grace: Duration,
}

impl Default for HttpServerControl {
    fn default() -> Self {
        Self {
            after_engine_start: None,
            before_engine_stop: None,
            after_engine_stop: None,
            before_accept: None,
            body_entry_observer: None,
            read_timeout: READ_TIMEOUT,
            stop_grace: STOP_GRACE,
        }
    }
}

impl fmt::Debug for HttpServerControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpServerControl")
            .field("read_timeout", &self.read_timeout)
            .field("stop_grace", &self.stop_grace)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HttpStartError {
    #[error("HTTP start must be armed exactly once before start")]
    CannotArm,
    #[error("HTTP server is stopping or stopped")]
    Stopping,
    #[error("HTTP admission is terminally closed")]
    AdmissionClosed,
    #[error("HTTP start requires explicit admission authority")]
    Unarmed,
    #[error("HTTP server has already started")]
    AlreadyStarted,
    #[error(transparent)]
    Admission(#[from] AdmissionError),
    #[error(transparent)]
    Bind(#[from] io::Error),
    #[error(transparent)]
    AfterStart(BoxError),
}

#[derive(Debug, thiserror::Error)]
#[error("HTTP engine has stopped accepting application tasks")]
pub struct HttpEngineStopped;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ServerPhase {
    #[default]
    Unarmed,
    Armed,
    Started,
    Stopping,
    Stopped,
}

#[derive(Default)]
struct ServerState {
    phase: ServerPhase,
    terminal: Option<Box<dyn FnOnce() + Send>>,
    terminal_delivered: bool,
    bound: Option<SocketAddr>,
    engine: Option<EngineHandle>,
    failure_owner: Option<EngineFailureOwner>,
    stop_outcome: HttpStopOutcome,
    stop_failure: Option<StopFailureReplay>,
}

struct EngineHandle {
    tasks: async_mpsc::UnboundedSender<ApplicationTask>,
    stopped: mpsc::Receiver<()>,
    joined: mpsc::Receiver<()>,
}

type EngineTask = Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>>;

struct ApplicationTask {
    future: EngineTask,
    observed: oneshot::Sender<()>,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
struct EngineErrorDiagnostic {
    message: String,
    #[source]
    source: Option<Box<Self>>,
}

impl EngineErrorDiagnostic {
    fn capture(error: &dyn Error) -> Self {
        let message = error.to_string();
        let causes: Vec<_> = std::iter::successors(error.source(), |&source| source.source())
            .map(ToString::to_string)
            .collect();
        let source = causes.into_iter().rev().fold(None, |source, message| {
            Some(Box::new(Self { message, source }))
        });
        Self { message, source }
    }
}

struct EngineFailures {
    sink: FailureSink,
    first: Mutex<Option<HttpFailure>>,
}

impl EngineFailures {
    fn record(&self, failure: HttpFailure, owner: EngineFailureOwner) {
        // Snapshot the cause chain outside the lock so delivery keeps sole ownership of the original payload.
        let (diagnostic, report_error): (String, BoxError) = match &failure {
            HttpFailure::Error(error) => {
                match catch_unwind(AssertUnwindSafe(|| {
                    EngineErrorDiagnostic::capture(error.as_ref())
                })) {
                    Ok(error) => (compat::error_chain(&error), Box::new(error)),
                    Err(_) => (
                        "engine failure (formatting its message panicked)".to_owned(),
                        "failure could not be rendered".into(),
                    ),
                }
            }
            HttpFailure::Panic(_) => {
                let message = failure.message();
                (message.clone(), message.into())
            }
        };
        {
            let mut first = self.first.lock().unwrap_or_else(PoisonError::into_inner);
            if first.is_none() {
                // The closer records its own failure when it reaches this payload during teardown.
                if owner != EngineFailureOwner::Closer {
                    self.sink.record(CleanupDomain::Construction, report_error);
                }
                *first = Some(failure);
            }
        }
        tracing::error!(error = %diagnostic, "Uncaught server coroutine failure retained for its lifecycle owner");
    }

    fn take(&self) -> Option<HttpFailure> {
        self.first
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// Owns one listener and its request boundary. Constructing it never opens a socket.
pub struct HttpServer {
    state: Mutex<ServerState>,
    stopped: Condvar,
    admission: Arc<HttpAdmission>,
    router: Router,
    control: HttpServerControl,
    configured_failure_owner: EngineFailureOwner,
    failures: Arc<EngineFailures>,
    stop_latch: Arc<StopLatch>,
    shutdown: CancellationToken,
    force: CancellationToken,
    mcp: CancellationToken,
    stop_secondaries: Mutex<Vec<HttpFailure>>,
}

impl fmt::Debug for HttpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpServer")
            .field("bound", &self.bound_address())
            .field("admission", &self.admission)
            .finish_non_exhaustive()
    }
}

impl HttpServer {
    pub fn new(
        state: RouteState,
        frontend: EmbeddedFrontend,
        managed: Option<Arc<ManagedHttpPolicy>>,
        sink: FailureSink,
        stop_latch: Arc<StopLatch>,
        control: HttpServerControl,
    ) -> Result<Self, HttpModuleError> {
        Self::with_router(sink, stop_latch, control, |admission, read_timeout, mcp| {
            Ok(plainbase_module(state, frontend, managed, mcp)?
                .into_router(admission, read_timeout))
        })
    }

    fn with_router<E>(
        sink: FailureSink,
        stop_latch: Arc<StopLatch>,
        control: HttpServerControl,
        build: impl FnOnce(Arc<HttpAdmission>, Duration, CancellationToken) -> Result<Router, E>,
    ) -> Result<Self, E> {
        let admission = Arc::new(HttpAdmission::new());
        let mcp = CancellationToken::new();
        let router = build(admission.clone(), control.read_timeout, mcp.clone())?;
        let router = match &control.body_entry_observer {
            Some(observer) => router.layer(Extension(BodyEntryObserver(observer.clone()))),
            None => router,
        };
        Ok(Self {
            state: Mutex::default(),
            stopped: Condvar::new(),
            admission,
            router,
            control,
            configured_failure_owner: EngineFailureOwner::Join,
            failures: Arc::new(EngineFailures {
                sink,
                first: Mutex::default(),
            }),
            stop_latch,
            shutdown: CancellationToken::new(),
            force: CancellationToken::new(),
            mcp,
            stop_secondaries: Mutex::default(),
        })
    }

    pub fn admission(&self) -> &Arc<HttpAdmission> {
        &self.admission
    }

    /// Selects which lifecycle boundary receives an application-task failure.
    #[must_use]
    pub fn with_engine_failure_owner(mut self, owner: EngineFailureOwner) -> Self {
        self.configured_failure_owner = owner;
        self
    }

    pub fn configured_engine_failure_owner(&self) -> EngineFailureOwner {
        self.configured_failure_owner
    }

    pub fn arm(&self, on_terminal: impl FnOnce() + Send + 'static) -> Result<(), HttpStartError> {
        let mut state = self.lock();
        if state.phase != ServerPhase::Unarmed {
            return Err(HttpStartError::CannotArm);
        }
        self.admission.arm()?;
        if !state.terminal_delivered {
            state.terminal = Some(Box::new(on_terminal));
        }
        state.phase = ServerPhase::Armed;
        Ok(())
    }

    /// Binds synchronously, retaining the configured host spelling for the readiness log.
    /// The owner resolves the bind address and keeps the runtime alive through `stop`.
    /// An admitted start owned by `Join` drains teardown before returning a startup failure.
    pub fn start(
        &self,
        runtime: &Handle,
        address: SocketAddr,
        configured_host: &str,
        failure_owner: EngineFailureOwner,
    ) -> Result<SocketAddr, HttpStartError> {
        self.start_with_pre_bind(runtime, configured_host, failure_owner, || Ok(address))
    }

    /// Runs the caller's startup diagnostic and obtains the bind address after start is admitted.
    pub fn start_with_pre_bind(
        &self,
        runtime: &Handle,
        configured_host: &str,
        failure_owner: EngineFailureOwner,
        before_bind: impl FnOnce() -> io::Result<SocketAddr>,
    ) -> Result<SocketAddr, HttpStartError> {
        let mut state = self.admit_start(failure_owner)?;
        let started = catch_unwind(AssertUnwindSafe(move || {
            let listener = std::net::TcpListener::bind(before_bind()?)?;
            listener.set_nonblocking(true)?;
            let address = listener.local_addr()?;
            let listener = {
                let _runtime = runtime.enter();
                Arc::new(TcpListener::from_std(listener)?)
            };
            self.spawn_engine(&mut state, runtime, failure_owner, move || {
                let listener = listener.clone();
                async move {
                    let (socket, peer) = listener.accept().await?;
                    let local = socket.local_addr()?;
                    Ok((socket, peer, local))
                }
            });
            state.bound = Some(address);
            drop(state);
            tracing::info!("Responding at http://{configured_host}:{}", address.port());
            run_hook(&self.control.after_engine_start).map_err(HttpStartError::AfterStart)?;
            Ok(address)
        }));
        if failure_owner == EngineFailureOwner::Join && !matches!(started, Ok(Ok(_))) {
            drop(self.drain_stop(&mut || {}));
        }
        match started {
            Ok(result) => result,
            Err(payload) => resume_unwind(payload),
        }
    }

    #[must_use]
    pub fn bound_address(&self) -> Option<SocketAddr> {
        self.lock().bound
    }

    /// Drives the production engine over a test transport with no socket bind. The acceptor may
    /// observe the MCP shutdown token, including when the engine drops an accepted transport.
    #[doc(hidden)]
    pub fn start_with_test_acceptor<I, F>(
        &self,
        runtime: &Handle,
        failure_owner: EngineFailureOwner,
        mut accept: impl FnMut(&CancellationToken) -> F + Send + 'static,
    ) -> Result<(), HttpStartError>
    where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        F: Future<Output = io::Result<(I, SocketAddr, SocketAddr)>> + Send,
    {
        let mut state = self.admit_start(failure_owner)?;
        let mcp = self.mcp.clone();
        self.spawn_engine(&mut state, runtime, failure_owner, move || accept(&mcp));
        Ok(())
    }

    fn admit_start(
        &self,
        failure_owner: EngineFailureOwner,
    ) -> Result<MutexGuard<'_, ServerState>, HttpStartError> {
        let mut state = self.lock();
        // The latch read under the server lock orders start admission against a stop request.
        if self.stop_latch.is_requested()
            || matches!(state.phase, ServerPhase::Stopping | ServerPhase::Stopped)
        {
            return Err(HttpStartError::Stopping);
        }
        if self.admission.is_closed() {
            return Err(HttpStartError::AdmissionClosed);
        }
        match state.phase {
            ServerPhase::Unarmed => return Err(HttpStartError::Unarmed),
            ServerPhase::Started => return Err(HttpStartError::AlreadyStarted),
            _ => {}
        }
        state.phase = ServerPhase::Started;
        state.failure_owner = Some(failure_owner);
        Ok(state)
    }

    fn spawn_engine<I, F>(
        &self,
        state: &mut ServerState,
        runtime: &Handle,
        failure_owner: EngineFailureOwner,
        accept: impl FnMut() -> F + Send + 'static,
    ) where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        F: Future<Output = io::Result<(I, SocketAddr, SocketAddr)>> + Send,
    {
        let (tasks, application) = async_mpsc::unbounded_channel();
        let (engine_stopped, stopped) = mpsc::channel();
        let (engine_joined, joined) = mpsc::channel();
        let engine = RunningEngine {
            admission: self.admission.clone(),
            router: self.router.clone(),
            control: self.control.clone(),
            failure_owner,
            failures: self.failures.clone(),
            stop_latch: self.stop_latch.clone(),
            shutdown: self.shutdown.clone(),
            force: self.force.clone(),
            mcp: self.mcp.clone(),
        };
        let failures = self.failures.clone();
        let worker = runtime.spawn(
            async move {
                tokio::join!(engine.connections(accept), engine.application(application));
                let _ = engine_stopped.send(());
            }
            .with_current_subscriber(),
        );
        runtime.spawn(
            async move {
                if let Err(error) = worker.await
                    && error.is_panic()
                {
                    failures.record(HttpFailure::Panic(error.into_panic()), failure_owner);
                }
                let _ = engine_joined.send(());
            }
            .with_current_subscriber(),
        );
        state.engine = Some(EngineHandle {
            tasks,
            stopped,
            joined,
        });
    }

    /// Runs a child in the engine's application scope. Stop signals the supplied token and joins
    /// the child through disposal. The receipt resolves after any failure is recorded.
    #[doc(hidden)]
    pub fn launch_application_child<F>(
        &self,
        task: impl FnOnce(CancellationToken) -> F + Send + 'static,
    ) -> Result<oneshot::Receiver<()>, HttpEngineStopped>
    where
        F: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        let state = self.lock();
        let engine = state.engine.as_ref().ok_or(HttpEngineStopped)?;
        let shutdown = self.shutdown.child_token();
        let (observed, receipt) = oneshot::channel();
        let future = Box::pin(async move { task(shutdown).await });
        engine
            .tasks
            .send(ApplicationTask { future, observed })
            .map_err(|_| HttpEngineStopped)?;
        Ok(receipt)
    }

    /// The owner's early fence can refuse new calls without waiting on the ticket ledger.
    pub fn close_new_admissions(&self) {
        self.admission.close_new_admissions();
    }

    pub fn close_admission(&self) {
        self.admission.close();
        let terminal = {
            let mut state = self.lock();
            state.terminal_delivered = true;
            state.terminal.take()
        };
        if let Some(terminal) = terminal {
            terminal();
        }
    }

    /// Blocks on the teardown thread. Running hops own tickets past forced connection close.
    pub fn stop(&self, tick: &mut dyn FnMut()) -> Result<(), BoxError> {
        let mut failures = self.stop_retaining(tick).into_failures();
        if let Some(primary) = failures.next() {
            self.stop_secondaries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(failures);
            return primary.into_result();
        }
        // Only teardown failures replay after the original payload has been claimed.
        let failure = self.lock().stop_failure.clone();
        match failure {
            Some(StopFailureReplay::Error(message)) => Err(message.into()),
            Some(StopFailureReplay::Panic(message)) => resume_unwind(Box::new(message)),
            None => Ok(()),
        }
    }

    pub fn take_stop_secondaries(&self) -> Vec<HttpFailure> {
        std::mem::take(
            &mut *self
                .stop_secondaries
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// The resource owner uses this form to preserve stop order and claim the closer's engine failure.
    /// Payloads for the resource report are delivered once across all stop callers.
    pub fn stop_retaining(&self, tick: &mut dyn FnMut()) -> HttpStopOutcome {
        std::mem::take(&mut self.drain_stop(tick).stop_outcome)
    }

    /// Delivers the failures that belong in the HTTP closer's resource report.
    pub fn closer_failures(
        &self,
        mut stopped: HttpStopOutcome,
    ) -> impl Iterator<Item = HttpFailure> {
        // A direct stop owner already recorded its engine diagnostic at construction.
        if self.lock().failure_owner != Some(EngineFailureOwner::Closer) {
            stopped.engine_failure = None;
        }
        stopped.into_failures()
    }

    fn drain_stop(&self, tick: &mut dyn FnMut()) -> MutexGuard<'_, ServerState> {
        let (engine, owner) = {
            let mut state = self.lock();
            if matches!(state.phase, ServerPhase::Stopping | ServerPhase::Stopped) {
                drop(state);
                self.wait_stopped(tick);
                return self.lock();
            }
            state.phase = ServerPhase::Stopping;
            (state.engine.take(), state.failure_owner)
        };
        let mut stop_failures = Vec::new();
        retain_step(&mut stop_failures, || {
            self.close_admission();
            Ok(())
        });
        retain_step(&mut stop_failures, || {
            run_hook(&self.control.before_engine_stop)
        });
        self.shutdown.cancel();

        let mut tick = Some(tick);
        let engine_stopped = if let Some(engine) = &engine {
            let limit = std::time::Instant::now() + STOP_TIMEOUT;
            with_stop_tick(&mut tick, &mut stop_failures, |tick| {
                receive_engine(&engine.stopped, tick, || {
                    if !self.force.is_cancelled() && std::time::Instant::now() >= limit {
                        self.admission.force();
                        self.force.cancel();
                    }
                })
            })
        } else {
            self.admission.force();
            self.mcp.cancel();
            true
        };
        if engine_stopped {
            retain_step(&mut stop_failures, || {
                run_hook(&self.control.after_engine_stop)
            });
        } else {
            stop_failures.push(HttpFailure::Error(
                "HTTP engine stopped before completing shutdown".into(),
            ));
        }
        with_stop_tick(&mut tick, &mut stop_failures, |tick| {
            self.admission.wait_drained(tick)
        });
        if let Some(engine) = engine {
            with_stop_tick(&mut tick, &mut stop_failures, |tick| {
                receive_engine(&engine.joined, tick, || {})
            });
        }
        let engine_failure = matches!(
            owner,
            Some(EngineFailureOwner::Stop | EngineFailureOwner::Closer)
        )
        .then(|| self.failures.take())
        .flatten();
        let stop_failure = stop_failures.first().map(|failure| match failure {
            HttpFailure::Error(_) => StopFailureReplay::Error(
                catch_unwind(AssertUnwindSafe(|| failure.diagnostic()))
                    .unwrap_or_else(|_| "HTTP teardown error could not be formatted".to_owned()),
            ),
            HttpFailure::Panic(_) => StopFailureReplay::Panic(failure.message()),
        });
        let mut state = self.lock();
        state.stop_failure = stop_failure;
        state.stop_outcome = HttpStopOutcome {
            stop_failures,
            engine_failure,
        };
        state.phase = ServerPhase::Stopped;
        self.stopped.notify_all();
        state
    }

    /// Receives the waiting start's fatal result after another caller has stopped and drained HTTP.
    #[must_use]
    pub fn join_engine(&self, tick: &mut dyn FnMut()) -> Option<HttpFailure> {
        if self.lock().failure_owner != Some(EngineFailureOwner::Join) {
            return None;
        }
        self.wait_stopped(tick);
        self.failures.take()
    }

    fn wait_stopped(&self, tick: &mut dyn FnMut()) {
        CompletionWait::await_forever(
            &self.state,
            &self.stopped,
            |state| state.phase == ServerPhase::Stopped,
            tick,
        );
    }

    fn lock(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

fn run_hook(hook: &Option<HttpEngineHook>) -> Result<(), BoxError> {
    hook.as_ref().map_or(Ok(()), |hook| hook())
}

fn retain_step(failures: &mut Vec<HttpFailure>, step: impl FnOnce() -> Result<(), BoxError>) {
    match catch_unwind(AssertUnwindSafe(step)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failures.push(HttpFailure::Error(error)),
        Err(payload) => failures.push(HttpFailure::Panic(payload)),
    }
}

fn with_stop_tick<T>(
    tick: &mut Option<&mut dyn FnMut()>,
    failures: &mut Vec<HttpFailure>,
    wait: impl FnOnce(&mut dyn FnMut()) -> T,
) -> T {
    // A broken diagnostic cannot release dependencies while engine work or a ticket is still live.
    wait(&mut || {
        if let Some(callback) = tick.take() {
            match catch_unwind(AssertUnwindSafe(&mut *callback)) {
                Ok(()) => *tick = Some(callback),
                Err(payload) => failures.push(HttpFailure::Panic(payload)),
            }
        }
    })
}

fn receive_engine(
    receiver: &mpsc::Receiver<()>,
    tick: &mut dyn FnMut(),
    mut on_timeout: impl FnMut(),
) -> bool {
    let slice = Duration::from_millis(CompletionWait::WAIT_SLICE_MILLIS.get());
    loop {
        match receiver.recv_timeout(slice) {
            Ok(()) => return true,
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                on_timeout();
                tick();
            }
        }
    }
}

async fn contain_future<F: Future>(future: F) -> Result<F::Output, PanicPayload> {
    let mut future = std::pin::pin!(future);
    poll_fn(
        |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(payload) => Poll::Ready(Err(payload)),
        },
    )
    .await
}

struct RunningEngine {
    admission: Arc<HttpAdmission>,
    router: Router,
    control: HttpServerControl,
    failure_owner: EngineFailureOwner,
    failures: Arc<EngineFailures>,
    stop_latch: Arc<StopLatch>,
    shutdown: CancellationToken,
    force: CancellationToken,
    mcp: CancellationToken,
}

impl RunningEngine {
    async fn application(&self, mut incoming: async_mpsc::UnboundedReceiver<ApplicationTask>) {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                () = self.shutdown.cancelled() => break,
                Some(result) = tasks.join_next(), if !tasks.is_empty() => self.task_finished(result),
                Some(task) = incoming.recv() => self.spawn_application(&mut tasks, task),
            }
        }
        // Every queued child was accepted before stop took the sender. Give those children the
        // same cancellation and disposal as running children, and keep their failures observable.
        incoming.close();
        while let Some(task) = incoming.recv().await {
            self.spawn_application(&mut tasks, task);
        }
        while let Some(result) = tasks.join_next().await {
            self.task_finished(result);
        }
    }

    fn spawn_application(&self, tasks: &mut JoinSet<()>, task: ApplicationTask) {
        let failures = self.failures.clone();
        let owner = self.failure_owner;
        tasks.spawn(
            async move {
                match contain_future(task.future).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => failures.record(HttpFailure::Error(error), owner),
                    Err(payload) => failures.record(HttpFailure::Panic(payload), owner),
                }
                let _ = task.observed.send(());
            }
            .with_current_subscriber(),
        );
    }

    fn task_finished(&self, result: Result<(), JoinError>) {
        if let Err(error) = result
            && error.is_panic()
        {
            self.failures
                .record(HttpFailure::Panic(error.into_panic()), self.failure_owner);
        }
    }

    async fn connections<I, F>(&self, mut accept: impl FnMut() -> F)
    where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        F: Future<Output = io::Result<(I, SocketAddr, SocketAddr)>> + Send,
    {
        let mut tasks = JoinSet::new();
        let ended = contain_future(async {
            loop {
                tokio::select! {
                    biased;
                    () = self.shutdown.cancelled() => return Ok::<(), io::Error>(()),
                    Some(result) = tasks.join_next(), if !tasks.is_empty() => self.task_finished(result),
                    next = self.accept_next(&mut accept) => {
                        let (io, peer, local) = next?;
                        tasks.spawn(serve_engine_connection(
                            io, peer, local, self.router.clone(), self.shutdown.clone(), self.control.read_timeout,
                        ).with_current_subscriber());
                    }
                }
            }
        }).await;
        // Only the cancellation branch can finish successfully. A later stop cannot change a
        // terminal accept outcome, even if it starts while the listener is being dropped.
        drop(accept);
        match ended {
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.accept_failed(error.to_string()),
            Err(payload) => self.accept_failed(panic_detail(payload.as_ref()).to_owned()),
        }
        self.shutdown.cancelled().await;

        let graceful = async {
            while let Some(result) = tasks.join_next().await {
                self.task_finished(result);
            }
        };
        tokio::select! {
            biased;
            () = self.force.cancelled() => {}
            () = graceful => return,
            () = sleep(self.control.stop_grace) => {}
        }
        self.admission.force();
        tasks.abort_all();
        while let Some(result) = tasks.join_next().await {
            self.task_finished(result);
        }
        // Cancelling MCP can produce a response for a call still waiting for its first result.
        // Join every connection before allowing that response to be generated.
        self.mcp.cancel();
    }

    async fn accept_next<I, F>(
        &self,
        accept: &mut impl FnMut() -> F,
    ) -> io::Result<(I, SocketAddr, SocketAddr)>
    where
        F: Future<Output = io::Result<(I, SocketAddr, SocketAddr)>>,
    {
        loop {
            let action = self
                .control
                .before_accept
                .as_ref()
                .map_or(AcceptAction::Accept, |hook| hook());
            let error = match action {
                AcceptAction::Accept => match accept().await {
                    Ok(connection) => return Ok(connection),
                    Err(error) => error,
                },
                AcceptAction::Retry(error) => error,
                AcceptAction::Terminate(error) => return Err(error),
            };
            tracing::trace!(%error, "Failed to accept connection");
            // A repeatedly ready listener error must still let this owner observe shutdown.
            tokio::task::yield_now().await;
        }
    }

    fn accept_failed(&self, message: String) {
        self.failures
            .sink
            .record(CleanupDomain::Construction, message.clone());
        self.stop_latch
            .request(StopCause::EngineFailed(message.into()));
    }
}

async fn serve_engine_connection<I: AsyncRead + AsyncWrite + Unpin>(
    io: I,
    peer: SocketAddr,
    local: SocketAddr,
    router: Router,
    shutdown: CancellationToken,
    read_timeout: Duration,
) {
    let mut builder = http1::Builder::new();
    builder
        .half_close(true)
        .timer(TokioTimer::new())
        .header_read_timeout(read_timeout)
        .auto_date_header(false);
    let deadline = HttpReadDeadline::default();
    let connection = serve_http1(&builder, io, |mut request| {
        request.extensions_mut().insert(peer.ip());
        request.extensions_mut().insert(LocalAuthority(local));
        request.extensions_mut().insert(deadline.clone());
        router.clone().call(request.map(Body::new))
    });
    let mut connection = std::pin::pin!(connection);
    let result = tokio::select! {
        biased;
        () = deadline.expired() => return,
        () = shutdown.cancelled() => {
            connection.as_mut().graceful_shutdown();
            tokio::select! {
                biased;
                () = deadline.expired() => return,
                result = &mut connection => result,
            }
        }
        result = &mut connection => result,
    };
    if let Err(error) = result {
        tracing::debug!(%error, %peer, "HTTP connection closed");
    }
}

#[derive(Clone, Copy)]
enum AuthSurface {
    /// Mounts in every auth mode outside public mode.
    All,
    Builtin,
    Enforced,
    /// Mounts in every auth mode and in public mode.
    Public,
}

impl AuthSurface {
    #[must_use]
    fn mounts(self, auth_mode: AuthMode, public: bool) -> bool {
        match self {
            Self::Public => true,
            _ if public => false,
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
    PageWrites,
    Discussions,
    Mcp,
    Browser(BrowserMount),
}

impl Registration {
    fn mounts(&self, auth_mode: AuthMode, public: bool) -> bool {
        match self {
            Self::Rest(surface, _) => surface.mounts(auth_mode, public),
            _ => {
                !public
                    || matches!(
                        self,
                        Self::Health
                            | Self::Pages
                            | Self::Browser(
                                BrowserMount::Assets
                                    | BrowserMount::Permalink
                                    | BrowserMount::Browse
                                    | BrowserMount::Theme
                                    | BrowserMount::Bundle
                                    | BrowserMount::RootContent
                                    | BrowserMount::PrimaryRedirect
                            )
                    )
            }
        }
    }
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
    Registration::PageWrites,
    Registration::Rest(AuthSurface::All, validate_links_route),
    Registration::Rest(AuthSurface::All, page_create_routes),
    Registration::Rest(AuthSurface::All, proposal_routes),
    Registration::Discussions,
    Registration::Mcp,
    Registration::Rest(AuthSurface::All, history_routes),
    Registration::Rest(AuthSurface::All, preview_route),
    Registration::Rest(AuthSurface::Public, tree_route),
    Registration::Rest(AuthSurface::Public, search_route),
    Registration::Rest(AuthSurface::All, admin_route),
    Registration::Rest(AuthSurface::Public, api_fallback_route),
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

/// The constant top-level routes mounted for this deployment. Configured roots are parameters.
pub fn mounted_top_level_segments(auth_mode: AuthMode, public: bool) -> BTreeSet<&'static str> {
    let mut segments = BTreeSet::new();
    for registration in REGISTRATIONS.iter().filter(|r| r.mounts(auth_mode, public)) {
        match registration {
            Registration::Health => {
                segments.insert(ServerTopLevel::HEALTHZ);
            }
            Registration::Rest(..) | Registration::Pages => {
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
    let public = state.inputs().public();
    let mut build_mcp_handler = Some(build_mcp_handler);
    let browser = state.clone();
    let mut routes: Router = Router::<RouteState>::new().with_state(state.clone());
    for registration in REGISTRATIONS.iter().filter(|r| r.mounts(auth_mode, public)) {
        match registration {
            Registration::Health => {
                let instance_id = managed.as_deref().map(ManagedHttpPolicy::instance_id);
                routes = routes.merge(health_route(instance_id).with_state(state.clone()));
            }
            Registration::Rest(_, mount) => {
                routes = routes.merge(mount().with_state(state.clone()));
            }
            Registration::Pages => {
                routes = routes.merge(page_routes().with_state(state.clone()));
            }
            Registration::PageWrites => {
                let writes: Router = page_write_routes().with_state(state.clone());
                routes = routes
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
    let routes = routes
        .fallback(move |request| dispatch_browser(browser, frontend, auth_mode, public, request));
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
    auth_mode: AuthMode,
    public: bool,
    request: Request,
) -> Response {
    let path = request.uri().path();
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let segment = segments
        .next()
        .and_then(|segment| decode_query_component(segment, false).ok());
    let get = request.method() == Method::GET;
    let mut content_fallback = false;
    for registration in REGISTRATIONS.iter().filter(|r| r.mounts(auth_mode, public)) {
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
        tracing::error!(error = %compat::error_chain(error), "unhandled error serving {uri}");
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

#[derive(Clone)]
struct BodyEntryObserver(Arc<dyn Fn() + Send + Sync>);

struct ObservedBody {
    body: Body,
    observer: Option<BodyEntryObserver>,
}

impl HttpBody for ObservedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        if let Some(observer) = self.observer.take() {
            (observer.0)();
        }
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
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
    if let Some(observer) = request.extensions_mut().remove::<BodyEntryObserver>() {
        // The outer drain's handoff contains the original body, so cleanup cannot fire this observer.
        request = request.map(|body| {
            Body::new(ObservedBody {
                body,
                observer: Some(observer),
            })
        });
    }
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
            !compat::is_blank(name) && malformed_escape(field)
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
    struct CapturedLog(Arc<Mutex<Vec<(tracing::Level, String)>>>);

    impl tracing::Subscriber for CapturedLog {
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
            self.0
                .lock()
                .unwrap()
                .push((*event.metadata().level(), fields.0));
        }

        fn enter(&self, _: &tracing::span::Id) {}

        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[tokio::test]
    async fn drain_panic_is_logged_and_closes_the_connection() {
        let log = CapturedLog::default();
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
        let events = log.0.lock().unwrap();
        let lines: Vec<_> = events.iter().map(|(_, fields)| fields.as_str()).collect();
        let lines = lines.join("\n");
        assert!(lines.contains("drain body failure"), "{lines}");
        assert!(lines.contains("panic while draining"), "{lines}");
    }

    #[tokio::test]
    async fn drain_skips_an_unpolled_expect_continue_body() {
        exercise_refused_body("expect_continue").await;
    }

    const TEST_PEER: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::LOCALHOST,
        41000,
    ));
    const TEST_LOCAL: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::LOCALHOST,
        8675,
    ));
    const KEEP_ALIVE_GET: &[u8] = b"GET /probe HTTP/1.1\r\nHost: plainbase\r\n\r\n";
    type TestAcceptor =
        async_mpsc::UnboundedSender<io::Result<(DuplexStream, SocketAddr, SocketAddr)>>;

    fn engine_fixture(
        control: HttpServerControl,
        routes: Router,
    ) -> (HttpServer, plainbase_lifecycle::CleanupReport) {
        let owner = plainbase_lifecycle::ServerResources::new();
        let engine = HttpServer::with_router(
            owner.failure_sink(),
            Arc::default(),
            control,
            |admission, timeout, _| {
                Ok::<_, Infallible>(apply_layers(routes, None, admission, None, timeout))
            },
        )
        .unwrap();
        (engine, owner.shutdown())
    }

    #[test]
    fn engine_failure_whose_display_panics_still_records_one_construction_entry() {
        #[derive(Debug)]
        struct UnprintableError;
        impl std::fmt::Display for UnprintableError {
            fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                panic!("display panicked")
            }
        }
        impl std::error::Error for UnprintableError {}

        let owner = plainbase_lifecycle::ServerResources::new();
        let failures = EngineFailures {
            sink: owner.failure_sink(),
            first: Mutex::default(),
        };
        failures.record(
            HttpFailure::Error(Box::new(UnprintableError)),
            EngineFailureOwner::Join,
        );
        let kept = failures.take().expect("the first failure is kept");
        assert!(matches!(&kept, HttpFailure::Error(error) if error.is::<UnprintableError>()));
        let mut written = Vec::new();
        owner.shutdown().write_to(&mut written).unwrap();
        assert_eq!(written, b"Construction: failure could not be rendered\n");
    }

    fn engine_test_runtime() -> Runtime {
        Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    fn start_in_memory(
        server: &HttpServer,
        runtime: &Runtime,
        owner: EngineFailureOwner,
    ) -> TestAcceptor {
        let (sender, receiver) = async_mpsc::unbounded_channel();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        server
            .start_with_test_acceptor(runtime.handle(), owner, move |_| {
                let receiver = receiver.clone();
                async move {
                    let accepted = receiver.lock().await.recv().await;
                    match accepted {
                        Some(accepted) => accepted,
                        None => std::future::pending().await,
                    }
                }
            })
            .unwrap();
        sender
    }

    fn engine_client(accept: &TestAcceptor) -> BufReader<DuplexStream> {
        let (client, server) = tokio::io::duplex(4096);
        accept.send(Ok((server, TEST_PEER, TEST_LOCAL))).unwrap();
        BufReader::new(client)
    }

    fn engine_probe() -> Router {
        Router::new().route("/probe", get(|| async { StatusCode::OK }))
    }

    fn engine_wait<F: Future>(runtime: &Runtime, future: F) -> F::Output {
        runtime.block_on(async { timeout(WIRE_TIMEOUT, future).await.unwrap() })
    }

    fn await_engine_condition(runtime: &Runtime, mut condition: impl FnMut() -> bool) {
        engine_wait(runtime, async {
            while !condition() {
                sleep(Duration::from_millis(5)).await;
            }
        });
    }

    #[test]
    fn engine_disconnect_during_upload_never_runs_the_save() {
        use crate::Blocking;

        const PAGE: &str = "/api/v1/pages/0199aaaa-bbbb-7ccc-8ddd-0000000000a1";
        const ORIGINAL: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-server/held-original.md"
        ));
        let runtime = engine_test_runtime();
        let stored = Arc::new(Mutex::new(ORIGINAL.as_bytes().to_vec()));
        let save = Blocking::new(stored.clone());
        let (body_entered, entry) = mpsc::channel();
        let (body_finished, finished) = mpsc::channel();
        let route = put(move |mut request: Request| {
            let save = save.clone();
            let body_finished = body_finished.clone();
            async move {
                let ticket = request.extensions().get::<Admitted>().unwrap().clone();
                let result = receive_body_capped(&mut request, 8192).await;
                body_finished.send(result.is_err()).unwrap();
                if let Ok(Some(bytes)) = result {
                    save.run(&ticket, move |stored| *stored.lock().unwrap() = bytes)
                        .await
                        .unwrap();
                }
                StatusCode::OK
            }
        });
        let (server, report) = engine_fixture(
            HttpServerControl {
                body_entry_observer: Some(Arc::new(move || body_entered.send(()).unwrap())),
                ..Default::default()
            },
            Router::new().route(PAGE, route),
        );
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);

        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-server/incomplete-put.tsv"
        ));
        assert_eq!(cases.lines().count(), 2);
        let prefix = ORIGINAL.strip_suffix("\noriginal.\n").unwrap();
        for case in cases.lines() {
            let (framing, chunk) = case
                .split_once('\t')
                .map_or((case, String::new()), |(framing, chunk)| {
                    (framing, format!("{chunk}\r\n"))
                });
            let mut wire = engine_client(&accept);
            let request = format!(
                "PUT {PAGE} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/markdown\r\n\
                 {framing}\r\nConnection: close\r\n\r\n{chunk}{prefix}",
            );
            runtime.block_on(write_wire(&mut wire, request.as_bytes()));
            entry.recv_timeout(WIRE_TIMEOUT).unwrap();
            assert_eq!(server.admission().admitted_count(), 1);
            assert!(finished.try_recv().is_err());
            drop(wire);
            assert!(finished.recv_timeout(WIRE_TIMEOUT).unwrap(), "{framing}");
            await_engine_condition(&runtime, || server.admission().admitted_count() == 0);
            assert_eq!(*stored.lock().unwrap(), ORIGINAL.as_bytes(), "{framing}");
        }
        let mut wire = engine_client(&accept);
        let request = format!(
            "PUT {PAGE} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{prefix}",
            prefix.len()
        );
        runtime.block_on(async {
            write_wire(&mut wire, request.as_bytes()).await;
            assert_response(&mut wire, "200", "-", "").await;
        });
        assert_eq!(*stored.lock().unwrap(), prefix.as_bytes());
        drop(wire);
        server.stop(&mut || {}).unwrap();
        assert!(report.is_clean());
    }

    #[test]
    fn engine_observes_only_the_first_handler_body_poll() {
        let runtime = engine_test_runtime();
        let (entered, first_poll) = mpsc::channel();
        let routes = Router::new()
            .route("/unread", put(|| async { StatusCode::PAYLOAD_TOO_LARGE }))
            .route(
                "/read",
                put(|mut request: Request| async move {
                    let received = receive_body_capped(&mut request, 4).await.unwrap().unwrap();
                    assert_eq!(received, b"abcd");
                    StatusCode::OK
                }),
            );
        let (server, report) = engine_fixture(
            HttpServerControl {
                body_entry_observer: Some(Arc::new(move || entered.send(()).unwrap())),
                ..Default::default()
            },
            routes,
        );
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let mut wire = engine_client(&accept);

        runtime.block_on(async {
            write_wire(
                &mut wire,
                b"PUT /unread HTTP/1.1\r\nHost: plainbase\r\nContent-Length: 4\r\n\r\nab",
            )
            .await;
            assert_response(&mut wire, "413", "-", "").await;
            write_wire(&mut wire, b"cd").await;
            // The next handler leaves its body alone too. Its response proves the first drain finished.
            write_wire(
                &mut wire,
                b"PUT /unread HTTP/1.1\r\nHost: plainbase\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
            assert_response(&mut wire, "413", "-", "").await;
            assert!(first_poll.try_recv().is_err());
            write_wire(
                &mut wire,
                b"PUT /read HTTP/1.1\r\nHost: plainbase\r\nContent-Length: 4\r\n\r\n",
            )
            .await;
        });
        first_poll.recv_timeout(WIRE_TIMEOUT).unwrap();
        assert_eq!(server.admission().admitted_count(), 1);
        runtime.block_on(async {
            write_wire(&mut wire, b"ab").await;
            write_wire(&mut wire, b"cd").await;
            assert_response(&mut wire, "200", "-", "").await;
        });
        assert!(first_poll.try_recv().is_err());
        drop(wire);
        server.stop(&mut || {}).unwrap();
        assert!(report.is_clean());
    }

    #[derive(Debug, PartialEq, Eq)]
    struct EnginePanic(u32);

    #[derive(Debug, thiserror::Error)]
    #[error("typed engine failure")]
    struct EngineError;

    #[derive(Debug, thiserror::Error)]
    #[error("outer engine failure")]
    struct EngineErrorWithCause(#[source] EngineError);

    #[test]
    fn engine_error_reaches_first_stop_typed_once() {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
        server.arm(|| {}).unwrap();
        let _accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let receipt = server
            .launch_application_child(|shutdown| async move {
                shutdown.cancelled().await;
                Err(Box::new(EngineErrorWithCause(EngineError)) as BoxError)
            })
            .unwrap();

        let error = server.stop(&mut || {}).unwrap_err();
        assert!(error.downcast::<EngineErrorWithCause>().is_ok());
        engine_wait(&runtime, receipt).unwrap();
        server.stop(&mut || {}).unwrap();
        assert_eq!(
            report.failures(),
            [(
                CleanupDomain::Construction,
                "outer engine failure".to_owned()
            )]
        );
        let mut written = Vec::new();
        report.write_to(&mut written).unwrap();
        assert_eq!(
            written,
            b"Construction: outer engine failure: typed engine failure\n"
        );
    }

    #[test]
    fn engine_task_failure_logs_both_and_delivers_first_construction_payload_once() {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
        let log = CapturedLog::default();
        // Keep the callsite subscriber-dependent while other test runtimes reach it.
        let _peer_dispatch = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
        let _subscriber = tracing::subscriber::set_default(log.clone());
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let first = server
            .launch_application_child(|_| async { std::panic::panic_any(EnginePanic(7)) })
            .unwrap();
        engine_wait(&runtime, first).unwrap();
        let second = server
            .launch_application_child(|_| async {
                Err(Box::new(EngineErrorWithCause(EngineError)) as BoxError)
            })
            .unwrap();
        engine_wait(&runtime, second).unwrap();
        assert!(!server.stop_latch.is_requested());
        let mut wire = engine_client(&accept);
        runtime.block_on(async {
            write_wire(&mut wire, KEEP_ALIVE_GET).await;
            assert_response(&mut wire, "200", "-", "").await;
        });
        let payload = catch_unwind(AssertUnwindSafe(|| server.stop(&mut || {}))).unwrap_err();
        assert_eq!(*payload.downcast::<EnginePanic>().unwrap(), EnginePanic(7));
        server.stop(&mut || {}).unwrap();
        assert!(!server.stop_latch.is_requested());
        assert_eq!(
            report.failures(),
            [(
                CleanupDomain::Construction,
                "non-string panic payload".to_owned()
            )]
        );
        let events = log.0.lock().unwrap();
        let retained: Vec<_> = events
            .iter()
            .map(|(_, fields)| fields)
            .filter(|event| event.contains("Uncaught server coroutine failure"))
            .collect();
        assert_eq!(retained.len(), 2);
        assert!(retained[0].contains("non-string panic payload"));
        assert!(retained[1].contains("outer engine failure: typed engine failure"));
    }

    #[test]
    fn engine_connection_pipeline_panic_leaves_latch_unrequested_and_next_request_answers_200() {
        let runtime = engine_test_runtime();
        let (mut server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
        server.router = server.router.clone().layer(middleware::from_fn(
            |request: Request, next: Next| async move {
                assert_ne!(request.uri().path(), "/panic", "connection pipeline panic");
                next.run(request).await
            },
        ));
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let mut failed = engine_client(&accept);
        runtime.block_on(async {
            write_wire(
                &mut failed,
                b"GET /panic HTTP/1.1\r\nHost: plainbase\r\n\r\n",
            )
            .await;
            assert_eof(&mut failed).await;
        });
        await_engine_condition(&runtime, || !report.is_clean());
        assert!(!server.stop_latch.is_requested());
        let mut next = engine_client(&accept);
        runtime.block_on(async {
            write_wire(&mut next, KEEP_ALIVE_GET).await;
            assert_response(&mut next, "200", "-", "").await;
        });
        let payload = catch_unwind(AssertUnwindSafe(|| server.stop(&mut || {}))).unwrap_err();
        let message = panic_detail(payload.as_ref());
        assert!(message.contains("connection pipeline panic"));
        assert_eq!(
            report.failures(),
            [(CleanupDomain::Construction, message.to_owned())]
        );
    }

    #[test]
    fn engine_retries_accept_io_and_inserts_local_authority_without_host() {
        let runtime = engine_test_runtime();
        let routes = Router::new().route(
            "/probe",
            get(|request: Request| async move {
                assert!(!request.headers().contains_key(header::HOST));
                assert_eq!(
                    request
                        .extensions()
                        .get::<LocalAuthority>()
                        .map(|local| local.0),
                    Some(TEST_LOCAL)
                );
                assert_eq!(request.extensions().get::<IpAddr>(), Some(&TEST_PEER.ip()));
                StatusCode::OK
            }),
        );
        let calls = AtomicUsize::new(0);
        let control = HttpServerControl {
            before_accept: Some(Arc::new(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    AcceptAction::Retry(io::Error::from(io::ErrorKind::Interrupted))
                } else {
                    AcceptAction::Accept
                }
            })),
            ..Default::default()
        };
        let (server, report) = engine_fixture(control, routes);
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        accept
            .send(Err(io::Error::from(io::ErrorKind::ConnectionAborted)))
            .unwrap();
        let mut wire = engine_client(&accept);
        runtime.block_on(async {
            write_wire(&mut wire, b"GET /probe HTTP/1.1\r\n\r\n").await;
            assert_response(&mut wire, "200", "-", "").await;
        });
        server.stop(&mut || {}).unwrap();
        assert!(!server.stop_latch.is_requested());
        assert!(report.is_clean());
    }

    #[test]
    fn engine_terminal_accept_failure_records_once_and_preserves_first_stop_cause() {
        let runtime = engine_test_runtime();
        for eof_first in [false, true] {
            let (mut server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
            let latch = Arc::clone(&server.stop_latch);
            server.control.before_accept = Some(Arc::new(move || {
                if eof_first {
                    assert!(latch.request(StopCause::StdinClosed));
                    AcceptAction::Terminate(io::Error::other("accept terminated"))
                } else {
                    panic!("accept terminated");
                }
            }));
            server.arm(|| {}).unwrap();
            let _accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
            await_engine_condition(&runtime, || {
                server.stop_latch.is_requested() && !report.is_clean()
            });
            match server.stop_latch.wait() {
                Some(StopCause::StdinClosed) if eof_first => {}
                Some(StopCause::EngineFailed(error)) if !eof_first => {
                    assert_eq!(error.to_string(), "accept terminated")
                }
                other => panic!("unexpected stop cause {other:?}"),
            }
            server.stop(&mut || {}).unwrap();
            assert_eq!(
                report.failures(),
                [(CleanupDomain::Construction, "accept terminated".to_owned())]
            );
        }
    }

    #[test]
    fn engine_terminal_accept_failure_survives_a_racing_stop() {
        struct HoldAcceptorDrop(mpsc::Sender<()>, mpsc::Receiver<()>);

        impl Drop for HoldAcceptorDrop {
            fn drop(&mut self) {
                self.0.send(()).unwrap();
                self.1.recv_timeout(WIRE_TIMEOUT).unwrap();
            }
        }

        let runtime = engine_test_runtime();
        let (dropping, dropped) = mpsc::channel();
        let (stopping, stopped) = mpsc::channel();
        let acceptor = HoldAcceptorDrop(dropping, stopped);
        let control = HttpServerControl {
            before_accept: Some(Arc::new(|| {
                AcceptAction::Terminate(io::Error::other("accept terminated"))
            })),
            before_engine_stop: Some(Arc::new(move || {
                stopping.send(())?;
                Ok(())
            })),
            ..Default::default()
        };
        let (server, report) = engine_fixture(control, engine_probe());
        server.arm(|| {}).unwrap();
        server
            .start_with_test_acceptor(runtime.handle(), EngineFailureOwner::Stop, move |_| {
                let _hold = &acceptor;
                std::future::pending::<io::Result<(DuplexStream, SocketAddr, SocketAddr)>>()
            })
            .unwrap();
        dropped.recv_timeout(WIRE_TIMEOUT).unwrap();
        assert!(server.stop_latch.request(StopCause::StdinClosed));
        server.stop(&mut || {}).unwrap();
        assert!(matches!(
            server.stop_latch.wait(),
            Some(StopCause::StdinClosed)
        ));
        assert_eq!(
            report.failures(),
            [(CleanupDomain::Construction, "accept terminated".to_owned())]
        );
    }

    #[test]
    fn engine_application_disposal_is_signalled_and_joined_before_waiting_failure_delivery() {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
        server.arm(|| {}).unwrap();
        let _accept = start_in_memory(&server, &runtime, EngineFailureOwner::Join);
        let (disposing, disposed) = mpsc::channel();
        let (dispose, release) = oneshot::channel();
        let receipt = server
            .launch_application_child(move |shutdown| async move {
                shutdown.cancelled().await;
                disposing.send(()).unwrap();
                release.await.unwrap();
                Err(Box::new(EngineError) as BoxError)
            })
            .unwrap();
        thread::scope(|scope| {
            let (finished, done) = mpsc::channel();
            let stop = scope.spawn(|| server.stop(&mut || {}));
            let server = &server;
            let join = scope.spawn(move || finished.send(server.join_engine(&mut || {})).unwrap());
            disposed.recv_timeout(WIRE_TIMEOUT).unwrap();
            assert!(matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)));
            assert!(report.is_clean());
            dispose.send(()).unwrap();
            engine_wait(&runtime, receipt).unwrap();
            assert!(
                matches!(done.recv_timeout(WIRE_TIMEOUT).unwrap(), Some(HttpFailure::Error(error)) if error.is::<EngineError>())
            );
            stop.join().unwrap().unwrap();
            join.join().unwrap();
        });
        assert!(server.join_engine(&mut || {}).is_none());
        assert!(!server.stop_latch.is_requested());
        assert_eq!(
            report.failures(),
            [(
                CleanupDomain::Construction,
                "typed engine failure".to_owned()
            )]
        );
    }

    #[test]
    fn engine_late_application_panic_goes_to_waiting_caller_and_stop_keeps_its_error() {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(
            HttpServerControl {
                after_engine_stop: Some(Arc::new(|| Err(Box::new(EngineError)))),
                ..Default::default()
            },
            engine_probe(),
        );
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Join);
        let mut wire = engine_client(&accept);
        runtime.block_on(async {
            write_wire(&mut wire, KEEP_ALIVE_GET).await;
            assert_response(&mut wire, "200", "-", "").await;
        });
        let receipt = server
            .launch_application_child(|_| async { std::panic::panic_any(EnginePanic(19)) })
            .unwrap();
        engine_wait(&runtime, receipt).unwrap();
        assert!(!server.stop_latch.is_requested());
        runtime.block_on(async {
            write_wire(&mut wire, KEEP_ALIVE_GET).await;
            assert_response(&mut wire, "200", "-", "").await;
        });

        thread::scope(|scope| {
            let (waiting, wait_entered) = mpsc::channel();
            let server = &server;
            let waiter = scope.spawn(move || {
                server.join_engine(&mut || {
                    let _ = waiting.send(());
                })
            });
            let blocked = wait_entered.recv_timeout(WIRE_TIMEOUT);
            let stop = server.stop(&mut || {});
            blocked.unwrap();
            let run_primary = waiter.join().unwrap().unwrap();
            assert!(stop.unwrap_err().is::<EngineError>());
            let payload = catch_unwind(AssertUnwindSafe(|| run_primary.into_result())).unwrap_err();
            assert_eq!(*payload.downcast::<EnginePanic>().unwrap(), EnginePanic(19));
        });
        assert!(server.join_engine(&mut || {}).is_none());
        assert!(server.take_stop_secondaries().is_empty());
        assert_eq!(
            report.failures(),
            [(
                CleanupDomain::Construction,
                "non-string panic payload".to_owned()
            )]
        );
    }

    #[test]
    fn engine_keep_alive_closes_at_header_read_timeout() {
        let runtime = engine_test_runtime();
        assert_eq!(HttpServerControl::default().read_timeout, READ_TIMEOUT);
        let timeout_config = Duration::from_millis(300);
        let (server, report) = engine_fixture(
            HttpServerControl {
                read_timeout: timeout_config,
                ..Default::default()
            },
            engine_probe(),
        );
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let mut wire = engine_client(&accept);
        runtime.block_on(async {
            write_wire(&mut wire, KEEP_ALIVE_GET).await;
            assert_response(&mut wire, "200", "-", "").await;
            let started = Instant::now();
            assert_eof(&mut wire).await;
            assert!(started.elapsed() >= timeout_config - OBSERVATION_TOLERANCE);
            assert!(started.elapsed() < timeout_config * 3);
        });
        server.stop(&mut || {}).unwrap();
        assert!(report.is_clean());
    }

    #[test]
    fn engine_refused_body_completion_does_not_renew_next_header_deadline() {
        let runtime = engine_test_runtime();
        let read_timeout = SHORT_READ_TIMEOUT;
        let control = HttpServerControl {
            read_timeout,
            ..Default::default()
        };
        let (server, report) = engine_fixture(control, engine_probe().route("/cap", put(over_cap)));
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let mut wire = engine_client(&accept);
        runtime.block_on(async {
            let case = RefusalCase::load("late_headers");
            case.begin(&mut wire).await;
            assert_response(&mut wire, case.status, case.connection, case.body).await;
            assert_eq!(server.admission().admitted_count(), 0);
            let refused = Instant::now();
            sleep(read_timeout / 2).await;
            case.finish(&mut wire).await;
            sleep_until(refused + read_timeout * 6 / 5).await;
            // The old deadline has elapsed and a timer renewed by the last body byte has not.
            let _ = wire.write_all(KEEP_ALIVE_GET).await;
            assert_eof(&mut wire).await;
        });
        server.stop(&mut || {}).unwrap();
        assert!(report.is_clean());
    }

    #[test]
    fn engine_forced_close_ends_a_held_remainder_with_no_admission_ticket() {
        let runtime = engine_test_runtime();
        let grace = Duration::from_millis(100);
        let (server, report) = engine_fixture(
            HttpServerControl {
                stop_grace: grace,
                ..Default::default()
            },
            Router::new().route("/cap", put(over_cap)),
        );
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let mut wire = engine_client(&accept);
        runtime.block_on(async {
            let case = RefusalCase::load("late_headers");
            case.begin(&mut wire).await;
            assert_response(&mut wire, case.status, case.connection, case.body).await;
            // More than the transport buffer fits, so the refusal must be draining. Leave
            // the rest of the declared body unsent while the server shuts down.
            write_wire(&mut wire, &vec![b'x'; REMAINDER_SIZE / 2]).await;
            assert_eq!(server.admission().admitted_count(), 0);
            assert!(timeout(grace, wire.read(&mut [0])).await.is_err());
        });
        server.stop(&mut || {}).unwrap();
        runtime.block_on(assert_eof(&mut wire));
        assert!(server.admission().is_forced());
        assert_eq!(server.admission().admitted_count(), 0);
        assert!(report.is_clean());
    }

    #[test]
    fn engine_each_stop_seam_runs_once_and_returns_typed_failure_after_ticket_drain() {
        let runtime = engine_test_runtime();
        for fail_before in [false, true] {
            for panic in [false, true] {
                let counter = Arc::new(AtomicUsize::new(0));
                let (entered, ready) = mpsc::channel();
                let hook = |before: bool| -> HttpEngineHook {
                    let entered = entered.clone();
                    let counter = counter.clone();
                    Arc::new(move || {
                        assert_eq!(counter.fetch_add(1, Ordering::SeqCst), usize::from(!before));
                        let failure = before == fail_before;
                        if !before {
                            entered.send(()).unwrap();
                        }
                        if failure {
                            if panic {
                                std::panic::panic_any(EnginePanic(u32::from(fail_before)));
                            }
                            return Err(Box::new(EngineError));
                        }
                        Ok(())
                    })
                };
                let control = HttpServerControl {
                    before_engine_stop: Some(hook(true)),
                    after_engine_stop: Some(hook(false)),
                    ..Default::default()
                };
                let (server, report) = engine_fixture(control, engine_probe());
                server.arm(|| {}).unwrap();
                let mut ticket = Some(server.admission().try_admit().unwrap());
                let _accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
                thread::scope(|scope| {
                    let (finished, done) = mpsc::channel();
                    let server = &server;
                    scope.spawn(move || {
                        finished
                            .send(catch_unwind(AssertUnwindSafe(|| server.stop(&mut || {}))))
                            .unwrap()
                    });
                    let seam_ran = ready.recv_timeout(WIRE_TIMEOUT);
                    let before_release = done.recv_timeout(Duration::from_millis(150));
                    let (waiting, waited) = mpsc::channel();
                    let concurrent = scope.spawn(move || {
                        assert_repeated_stop_failure(server, panic, &mut || {
                            let _ = waiting.send(());
                        });
                    });
                    let entered_wait = waited.recv_timeout(WIRE_TIMEOUT);
                    drop(ticket.take());
                    seam_ran.unwrap();
                    entered_wait.unwrap();
                    assert!(matches!(
                        before_release,
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ));
                    let stopped = done.recv_timeout(WIRE_TIMEOUT).unwrap();
                    if panic {
                        assert_eq!(
                            *stopped.unwrap_err().downcast::<EnginePanic>().unwrap(),
                            EnginePanic(u32::from(fail_before))
                        );
                    } else {
                        assert!(stopped.unwrap().unwrap_err().is::<EngineError>());
                    }
                    concurrent.join().unwrap();
                });
                assert_repeated_stop_failure(&server, panic, &mut || {});
                assert_eq!(counter.load(Ordering::SeqCst), 2);
                assert!(server.take_stop_secondaries().is_empty());
                assert!(report.is_clean());
            }
        }
    }

    #[test]
    fn engine_mixed_stop_failures_keep_the_first_and_retain_the_second_once() {
        let runtime = engine_test_runtime();
        for panic_first in [false, true] {
            let hook = |before| -> HttpEngineHook {
                Arc::new(move || {
                    if before == panic_first {
                        std::panic::panic_any(EnginePanic(23));
                    }
                    Err(Box::new(EngineError))
                })
            };
            let (server, report) = engine_fixture(
                HttpServerControl {
                    before_engine_stop: Some(hook(true)),
                    after_engine_stop: Some(hook(false)),
                    ..Default::default()
                },
                engine_probe(),
            );
            server.arm(|| {}).unwrap();
            let _accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
            let primary = catch_unwind(AssertUnwindSafe(|| server.stop(&mut || {})));
            let mut secondary = server.take_stop_secondaries();
            assert_eq!(secondary.len(), 1);
            let secondary = secondary.pop().unwrap();
            let (error, payload) = if panic_first {
                let HttpFailure::Error(error) = secondary else {
                    panic!("after-stop error was lost");
                };
                (error, primary.unwrap_err())
            } else {
                let HttpFailure::Panic(payload) = secondary else {
                    panic!("after-stop panic was lost");
                };
                (primary.unwrap().unwrap_err(), payload)
            };
            assert!(error.is::<EngineError>());
            assert_eq!(*payload.downcast::<EnginePanic>().unwrap(), EnginePanic(23));
            assert_repeated_stop_failure(&server, panic_first, &mut || {});
            assert!(server.take_stop_secondaries().is_empty());
            assert!(report.is_clean());
        }
    }

    fn assert_repeated_stop_failure(server: &HttpServer, panicked: bool, tick: &mut dyn FnMut()) {
        let result = catch_unwind(AssertUnwindSafe(|| server.stop(tick)));
        if panicked {
            assert_eq!(
                panic_detail(result.unwrap_err().as_ref()),
                "non-string panic payload"
            );
        } else {
            assert_eq!(
                result.unwrap().unwrap_err().to_string(),
                "typed engine failure"
            );
        }
    }

    #[test]
    fn engine_after_stop_error_is_retained_as_the_owners_stop_failure() {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(
            HttpServerControl {
                after_engine_stop: Some(Arc::new(|| Err(Box::new(EngineError)))),
                ..Default::default()
            },
            engine_probe(),
        );
        server.arm(|| {}).unwrap();
        let _accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let outcome = server.stop_retaining(&mut || {});
        assert!(
            matches!(outcome.stop_failures.as_slice(), [HttpFailure::Error(error)] if error.is::<EngineError>())
        );
        assert!(outcome.engine_failure.is_none());
        assert!(server.stop_retaining(&mut || {}).stop_failures.is_empty());
        assert_repeated_stop_failure(&server, false, &mut || {});
        assert!(report.is_clean());
    }

    #[test]
    fn engine_before_stop_panic_still_stops_and_drains_before_database_close() {
        use plainbase_lifecycle::{Closer, Phase, ServerResources};

        let runtime = engine_test_runtime();
        let mut owner = ServerResources::new();
        let (engine_stopped, stopped) = mpsc::channel();
        let control = HttpServerControl {
            before_engine_stop: Some(Arc::new(|| panic!("before engine stop failed"))),
            after_engine_stop: Some(Arc::new(move || {
                engine_stopped.send(())?;
                Ok(())
            })),
            ..Default::default()
        };
        let server = Arc::new(
            HttpServer::with_router(owner.failure_sink(), Arc::default(), control, |_, _, _| {
                Ok::<_, Infallible>(engine_probe())
            })
            .unwrap(),
        );
        server.arm(|| {}).unwrap();
        let ticket = server.admission().try_admit().unwrap();
        let _accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        owner.own(
            Phase::Http,
            "HTTP",
            Closer::new({
                let server = server.clone();
                move || server.stop(&mut || {})
            }),
        );
        let (database_closed, closed) = mpsc::channel();
        owner.own(
            Phase::AppDatabase,
            "database",
            Closer::new({
                let server = server.clone();
                move || {
                    database_closed.send(server.admission().admitted_count())?;
                    Ok(())
                }
            }),
        );
        let report = thread::scope(|scope| {
            let teardown = scope.spawn(move || owner.shutdown());
            let stopped = stopped.recv_timeout(WIRE_TIMEOUT);
            let premature = closed.recv_timeout(Duration::from_millis(150));
            drop(ticket);
            stopped.unwrap();
            assert!(matches!(premature, Err(mpsc::RecvTimeoutError::Timeout)));
            assert_eq!(closed.recv_timeout(WIRE_TIMEOUT).unwrap(), 0);
            teardown.join().unwrap()
        });
        assert_eq!(
            report.failures(),
            [(
                CleanupDomain::Resource,
                "before engine stop failed".to_owned()
            )]
        );
        assert!(server.take_stop_secondaries().is_empty());
    }

    #[test]
    fn engine_stop_waits_for_a_held_save_after_forced_connection_close() {
        use crate::Blocking;
        use plainbase_lifecycle::{Closer, Phase, ServerResources};

        let runtime = engine_test_runtime();
        let (entered, saving) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let finished = Arc::new(AtomicUsize::new(0));
        let work = Blocking::new(Mutex::new(released));
        let write = {
            let finished = finished.clone();
            move |request: Request| {
                let work = work.clone();
                let entered = entered.clone();
                let finished = finished.clone();
                async move {
                    let ticket = request.extensions().get::<Admitted>().unwrap();
                    work.run(ticket, move |released| {
                        entered.send(()).unwrap();
                        released.lock().unwrap().recv_timeout(WIRE_TIMEOUT).unwrap();
                        finished.fetch_add(1, Ordering::SeqCst);
                    })
                    .await
                    .unwrap();
                    StatusCode::OK
                }
            }
        };
        let control = HttpServerControl {
            stop_grace: Duration::from_millis(100),
            ..Default::default()
        };
        let mut owner = ServerResources::new();
        let routes = Router::new().route("/save", put(write));
        let server = Arc::new(
            HttpServer::with_router(
                owner.failure_sink(),
                Arc::default(),
                control,
                |admission, timeout, _| {
                    Ok::<_, Infallible>(apply_layers(routes, None, admission, None, timeout))
                },
            )
            .unwrap(),
        );
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let mut wire = engine_client(&accept);
        runtime.block_on(write_wire(
            &mut wire,
            b"PUT /save HTTP/1.1\r\nHost: plainbase\r\nContent-Length: 0\r\n\r\n",
        ));
        saving.recv_timeout(WIRE_TIMEOUT).unwrap();
        owner.own(
            Phase::Http,
            "HTTP",
            Closer::new({
                let server = server.clone();
                move || server.stop(&mut || {})
            }),
        );
        let (closed, next_phase) = mpsc::channel();
        owner.own(
            Phase::AppDatabase,
            "database",
            Closer::new({
                let server = server.clone();
                let finished = finished.clone();
                move || {
                    closed.send((
                        server.admission().admitted_count(),
                        finished.load(Ordering::SeqCst),
                    ))?;
                    Ok(())
                }
            }),
        );
        thread::scope(|scope| {
            let teardown = scope.spawn(move || owner.shutdown());
            runtime.block_on(assert_eof(&mut wire));
            assert!(server.admission().is_forced());
            assert_eq!(server.admission().admitted_count(), 1);
            let premature = next_phase.recv_timeout(Duration::from_millis(150));
            release.send(()).unwrap();
            assert!(
                matches!(premature, Err(mpsc::RecvTimeoutError::Timeout)),
                "the database closer entered while the save was held: {premature:?}"
            );
            assert_eq!(next_phase.recv_timeout(WIRE_TIMEOUT).unwrap(), (0, 1));
            assert!(teardown.join().unwrap().is_clean());
        });
    }

    #[test]
    fn engine_stop_before_start_runs_terminal_once_and_refuses_start() {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
        assert!(matches!(
            server.start(
                runtime.handle(),
                TEST_LOCAL,
                "test",
                EngineFailureOwner::Stop
            ),
            Err(HttpStartError::Unarmed)
        ));
        let fired = Arc::new(AtomicUsize::new(0));
        let terminal = fired.clone();
        server
            .arm(move || {
                terminal.fetch_add(1, Ordering::SeqCst);
            })
            .unwrap();
        assert!(matches!(server.arm(|| {}), Err(HttpStartError::CannotArm)));
        server.stop(&mut || {}).unwrap();
        server.stop(&mut || {}).unwrap();
        assert_eq!(fired.load(Ordering::SeqCst), 1);
        assert!(server.admission().is_forced());
        assert!(server.bound_address().is_none());
        assert!(matches!(
            server.start(
                runtime.handle(),
                TEST_LOCAL,
                "test",
                EngineFailureOwner::Stop
            ),
            Err(HttpStartError::Stopping)
        ));
        assert!(report.is_clean());
    }

    #[test]
    fn engine_pre_stop_hook_holds_shutdown_after_admission_closes() {
        let runtime = engine_test_runtime();
        let (entered, entry) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let released = Mutex::new(released);
        let (stopped, stopped_engine) = mpsc::channel();
        let control = HttpServerControl {
            before_engine_stop: Some(Arc::new(move || {
                entered.send(())?;
                released.lock().unwrap().recv_timeout(WIRE_TIMEOUT)?;
                Ok(())
            })),
            after_engine_stop: Some(Arc::new(move || Ok(stopped.send(())?))),
            ..Default::default()
        };
        let (server, report) = engine_fixture(control, engine_probe());
        server.arm(|| {}).unwrap();
        let accept = start_in_memory(&server, &runtime, EngineFailureOwner::Stop);
        let mut wire = engine_client(&accept);
        runtime.block_on(async {
            write_wire(&mut wire, KEEP_ALIVE_GET).await;
            assert_response(&mut wire, "200", "-", "").await;
        });

        thread::scope(|scope| {
            let stopper = scope.spawn(|| server.stop(&mut || {}));
            entry.recv_timeout(WIRE_TIMEOUT).unwrap();
            assert!(!server.admission().is_accepting());
            assert!(stopped_engine.try_recv().is_err());
            runtime.block_on(async {
                write_wire(&mut wire, KEEP_ALIVE_GET).await;
                assert_response(
                    &mut wire,
                    "503",
                    "close",
                    r#"{"error":{"code":"server_shutting_down","message":"Server is shutting down"}}"#,
                )
                .await;
            });
            assert!(!stopper.is_finished());
            release.send(()).unwrap();
            stopped_engine.recv_timeout(WIRE_TIMEOUT).unwrap();
            stopper.join().unwrap().unwrap();
        });
        assert_eq!(server.admission().admitted_count(), 0);
        assert!(report.is_clean());
    }

    #[test]
    fn engine_post_bind_hook_holds_start_while_the_listener_serves() -> Result<(), BoxError> {
        let runtime = engine_test_runtime();
        let (start_event, events) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let released = Mutex::new(released);
        let hook_started = start_event.clone();
        let control = HttpServerControl {
            after_engine_start: Some(Arc::new(move || {
                hook_started
                    .send(Ok(None))
                    .map_err(|_| "start observer closed")?;
                released.lock().unwrap().recv_timeout(WIRE_TIMEOUT)?;
                Ok(())
            })),
            ..Default::default()
        };
        let routes = Router::new().route("/healthz", get(|| async { StatusCode::OK }));
        let (server, report) = engine_fixture(control, routes);
        server.arm(|| {})?;
        thread::scope(|scope| -> Result<(), BoxError> {
            let server = &server;
            let runtime = &runtime;
            let starter = scope.spawn(move || {
                let result = server.start(
                    runtime.handle(),
                    (TEST_LOCAL.ip(), 0).into(),
                    "127.0.0.1",
                    EngineFailureOwner::Stop,
                );
                let _ = start_event.send(result.map(Some));
            });
            assert_eq!(events.recv_timeout(WIRE_TIMEOUT)??, None);
            let address = server.bound_address().unwrap();
            assert_ne!(address.port(), 0);
            engine_wait(runtime, async {
                let mut client = BufReader::new(tokio::net::TcpStream::connect(address).await?);
                let request = format!(
                    "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
                );
                client.write_all(request.as_bytes()).await?;
                let mut status = String::new();
                client.read_line(&mut status).await?;
                assert_eq!(status, "HTTP/1.1 200 OK\r\n");
                Ok::<_, io::Error>(())
            })?;
            server.stop(&mut || {})?;
            assert_eq!(server.admission().admitted_count(), 0);
            assert!(!starter.is_finished());
            release.send(())?;
            assert_eq!(events.recv_timeout(WIRE_TIMEOUT)??, Some(address));
            starter.join().unwrap();
            Ok(())
        })?;
        assert!(report.is_clean());
        Ok(())
    }

    #[test]
    fn engine_real_listener_publishes_ephemeral_address_and_serves() -> Result<(), BoxError> {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
        server.arm(|| {})?;
        let log = CapturedLog::default();
        let _peer_dispatch = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
        let address = tracing::subscriber::with_default(log.clone(), || {
            server.start(
                runtime.handle(),
                (TEST_LOCAL.ip(), 0).into(),
                "LocalHost",
                EngineFailureOwner::Stop,
            )
        })?;
        assert_ne!(address.port(), 0);
        assert_eq!(server.bound_address(), Some(address));
        assert_eq!(
            *log.0.lock().unwrap(),
            [(
                tracing::Level::INFO,
                format!("message=Responding at http://LocalHost:{} ", address.port())
            )]
        );
        engine_wait(&runtime, async {
            let mut client = tokio::net::TcpStream::connect(address).await?;
            client
                .write_all(b"GET /probe HTTP/1.1\r\nHost: plainbase\r\nConnection: close\r\n\r\n")
                .await?;
            let mut response = String::new();
            client.read_to_string(&mut response).await?;
            assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
            assert!(!response.to_ascii_lowercase().contains("\r\ndate:"));
            Ok::<_, io::Error>(())
        })?;
        server.stop(&mut || {})?;
        assert!(report.is_clean());
        Ok(())
    }

    #[test]
    fn engine_waiting_bind_failure_finishes_stop_without_readiness() {
        let runtime = engine_test_runtime();
        let (server, report) = engine_fixture(HttpServerControl::default(), engine_probe());
        server.arm(|| {}).unwrap();
        let log = CapturedLog::default();
        let _peer_dispatch = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
        let occupied = std::net::TcpListener::bind((TEST_LOCAL.ip(), 0));
        let address = occupied.as_ref().map_or_else(
            |_| "192.0.2.1:0".parse().unwrap(),
            |listener| listener.local_addr().unwrap(),
        );
        let start = tracing::subscriber::with_default(log.clone(), || {
            server.start(
                runtime.handle(),
                address,
                "LocalHost",
                EngineFailureOwner::Join,
            )
        });
        let Err(HttpStartError::Bind(error)) = start else {
            panic!("expected bind failure, got {start:?}");
        };
        if let Ok(occupied) = occupied {
            assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
            drop(occupied);
            assert_eq!(
                std::net::TcpStream::connect(address).unwrap_err().kind(),
                io::ErrorKind::ConnectionRefused
            );
        }
        assert!(log.0.lock().unwrap().is_empty());
        assert!(server.bound_address().is_none());
        assert_eq!(server.lock().phase, ServerPhase::Stopped);
        assert!(server.admission().is_forced());
        assert!(report.is_clean());
    }

    #[test]
    fn engine_waiting_post_bind_failure_closes_listener_and_keeps_original() -> Result<(), BoxError>
    {
        let runtime = engine_test_runtime();
        for panic in [false, true] {
            let (server, report) = engine_fixture(
                HttpServerControl {
                    after_engine_start: Some(Arc::new(move || {
                        if panic {
                            std::panic::panic_any(EnginePanic(31));
                        }
                        Err(Box::new(EngineError))
                    })),
                    after_engine_stop: Some(Arc::new(|| Err("distinct teardown failure".into()))),
                    ..Default::default()
                },
                engine_probe(),
            );
            server.arm(|| {})?;
            let start = catch_unwind(AssertUnwindSafe(|| {
                server.start(
                    runtime.handle(),
                    (TEST_LOCAL.ip(), 0).into(),
                    "LocalHost",
                    EngineFailureOwner::Join,
                )
            }));
            if panic {
                assert_eq!(
                    *start.unwrap_err().downcast::<EnginePanic>().unwrap(),
                    EnginePanic(31)
                );
            } else {
                match start.unwrap() {
                    Err(HttpStartError::AfterStart(error)) => assert!(error.is::<EngineError>()),
                    Err(error) => return Err(error.into()),
                    Ok(_) => panic!("start returned successfully after the hook failed"),
                }
            }
            assert_eq!(server.lock().phase, ServerPhase::Stopped);
            assert_eq!(
                std::net::TcpStream::connect(server.bound_address().unwrap())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::ConnectionRefused
            );
            assert_eq!(
                server.stop(&mut || {}).unwrap_err().to_string(),
                "distinct teardown failure"
            );
            assert!(report.is_clean());
        }
        Ok(())
    }
}
