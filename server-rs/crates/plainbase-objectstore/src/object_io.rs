//! Object-store I/O: the private runtime that runs every outbound HTTP exchange.

use std::error::Error;
use std::fmt;
use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::header::{AUTHORIZATION, HOST, LOCATION};
use http::{HeaderMap, HeaderValue, Method, Request, Response, Uri};
use http_body_util::{Either, Empty};
use hyper::body::{Body, Incoming};
use hyper_util::rt::TokioIo;
use plainbase_domain::kt;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::time::{Instant, Sleep, sleep, timeout};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

#[cfg(debug_assertions)]
thread_local! {
    static APPLY_LOCK_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Restores the calling thread's apply-lock marker when the guard releases.
#[cfg(debug_assertions)]
#[derive(Debug)]
pub(crate) struct ApplyLockMarker(bool);

#[cfg(debug_assertions)]
impl ApplyLockMarker {
    pub(crate) fn enter() -> Self {
        Self(APPLY_LOCK_HELD.replace(true))
    }
}

#[cfg(debug_assertions)]
impl Drop for ApplyLockMarker {
    fn drop(&mut self) {
        APPLY_LOCK_HELD.set(self.0);
    }
}

/// The active phase distinguishes a definitive pre-send timeout from an ambiguous exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Connect,
    Tls,
    Exchange,
    Body,
}

impl Phase {
    fn load(value: &AtomicU8) -> Self {
        match value.load(Ordering::Relaxed) {
            0 => Self::Connect,
            1 => Self::Tls,
            2 => Self::Exchange,
            _ => Self::Body,
        }
    }
}

/// Network failures retain their capability class until the content adapter decides whether
/// a possibly landed write needs read-back. A network error never establishes root loss.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("{0}")]
    Dns(#[source] io::Error),
    #[error("{0}")]
    Connect(#[source] io::Error),
    #[error("{0}")]
    Tls(#[source] rustls::Error),
    #[error("object request timed out during {0:?}")]
    Timeout(Phase),
    #[error("{0}")]
    Transport(#[source] io::Error),
    #[error("{op} '{target}' failed with {status} {reason}: {detail}")]
    Status {
        op: &'static str,
        target: String,
        status: u16,
        reason: String,
        detail: String,
    },
    #[error("{0}")]
    ObjectStore(#[from] crate::ObjectStoreException),
    #[error("{0}")]
    Protocol(String),
    #[error("Fail to parse url: {url}")]
    UrlParser {
        url: String,
        #[source]
        cause: UrlPortError,
    },
    #[error("object operation cancelled")]
    Cancelled,
}

/// Why Ktor's URL parser refused a port; the texts are the JVM exception messages operators saw.
#[derive(Debug, thiserror::Error)]
pub enum UrlPortError {
    #[error("For input string: \"{0}\"")]
    NotANumber(String),
    #[error("Port must be between 0 and 65535, or 0 if not set. Provided: {0}")]
    OutOfRange(i32),
}

impl UrlPortError {
    /// The JVM exception class Kotlin printed for this refusal.
    #[must_use]
    pub fn jvm_class(&self) -> &'static str {
        match self {
            Self::NotANumber(_) => "NumberFormatException",
            Self::OutOfRange(_) => "IllegalArgumentException",
        }
    }
}

impl ClientError {
    pub fn status<B>(
        op: &'static str,
        target: String,
        response: &Response<B>,
        detail: String,
    ) -> Self {
        Self::Status {
            op,
            target,
            status: response.status().as_u16(),
            reason: response
                .extensions()
                .get::<hyper::ext::ReasonPhrase>()
                .map_or_else(
                    || {
                        response
                            .status()
                            .canonical_reason()
                            .unwrap_or("")
                            .to_owned()
                    },
                    |reason| String::from_utf8_lossy(reason.as_bytes()).into_owned(),
                ),
            detail,
        }
    }

    /// Only these failures prove that no request bytes could have reached the authority.
    #[must_use]
    pub fn is_definitive_pre_send(&self) -> bool {
        matches!(self, Self::Dns(_) | Self::Connect(_))
    }
}

impl From<hyper::Error> for ClientError {
    fn from(error: hyper::Error) -> Self {
        // Response readers use ? without losing socket-gap timeout classification.
        exchange_failure(error, Phase::Body)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("object operation cancelled")]
pub struct Cancelled;

/// The whole-call bound includes DNS, every redirect, and consumption of the response body.
/// A bundle override changes only `request`; connect and socket-gap bounds remain unchanged.
/// A hung endpoint must never block a caller indefinitely; static keys make a fresh connection
/// per operation cheap, so the defaults are generous rather than aggressive.
#[derive(Debug, Clone, Copy)]
pub struct ObjectTimeouts {
    pub connect: Duration,
    pub request: Duration,
    pub socket_gap: Duration,
}

impl Default for ObjectTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            request: Duration::from_secs(30),
            socket_gap: Duration::from_secs(30),
        }
    }
}

#[cfg(test)]
type TestConnector = dyn for<'a> Fn(&'a str, u16) -> Pin<Box<dyn Future<Output = io::Result<TcpStream>> + Send + 'a>>
    + Send
    + Sync;

/// A transport created only for object-backed roots, shared with recovery-bundle operations.
/// Synchronous bridges run on owned OS threads, never inside an asynchronous task.
pub struct ObjectIo {
    runtime: Mutex<Option<Runtime>>,
    handle: Handle,
    closed: CancellationToken,
    /// A trust-root failure is returned by every TLS use instead of construction, so a plain http endpoint never
    /// needs platform roots.
    tls: Result<Arc<rustls::ClientConfig>, rustls::Error>,
    #[cfg(test)]
    connector: Option<Box<TestConnector>>,
}

impl fmt::Debug for ObjectIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectIo").finish_non_exhaustive()
    }
}

impl ObjectIo {
    pub fn new() -> Result<Self, ClientError> {
        Self::with_roots(platform_roots(rustls_native_certs::load_native_certs()))
    }

    fn with_roots(
        roots: Result<rustls::RootCertStore, rustls::Error>,
    ) -> Result<Self, ClientError> {
        // Select one crypto provider explicitly, independently of other libraries' defaults.
        let builder = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(ClientError::Tls)?;
        let tls = roots
            .map(|roots| Arc::new(builder.with_root_certificates(roots).with_no_client_auth()));
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("plainbase-object-io")
            .enable_io()
            .enable_time()
            .build()
            .map_err(ClientError::Transport)?;
        Ok(Self {
            handle: runtime.handle().clone(),
            runtime: Mutex::new(Some(runtime)),
            closed: CancellationToken::new(),
            tls,
            #[cfg(test)]
            connector: None,
        })
    }

    /// Replaces TCP connect inside the normal deadlines so tests can count or stall attempts.
    #[cfg(test)]
    pub(crate) fn with_test_connector(connector: Box<TestConnector>) -> Result<Self, ClientError> {
        let mut io = Self::without_trust_roots_for_test()?;
        io.connector = Some(connector);
        Ok(io)
    }

    #[cfg(test)]
    pub(crate) fn without_trust_roots_for_test() -> Result<Self, ClientError> {
        Self::with_roots(Ok(rustls::RootCertStore::empty()))
    }

    async fn connect(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        #[cfg(test)]
        if let Some(connector) = &self.connector {
            return connector(host, port).await;
        }
        connect(host, port).await
    }

    /// Drives the future on the caller's OS thread in the private runtime's context.
    /// Even when called from another runtime's blocking thread, DNS uses this runtime's pool.
    #[expect(
        clippy::disallowed_methods,
        reason = "the private object runtime is driven on a synchronous caller's thread"
    )]
    pub fn run<F: Future>(&self, future: F) -> F::Output {
        // Debug builds only. The marker is set only while the mirror apply lock is held, so whether
        // it is set here depends on the calling code path, never on a request, a reply or stored data.
        #[cfg(debug_assertions)]
        debug_assert!(
            !APPLY_LOCK_HELD.get(),
            "object network work must run outside the mirror apply lock"
        );
        self.handle.block_on(future)
    }

    /// Joins the transport runtime on the synchronous lifecycle owner after its users have drained.
    pub(crate) fn shutdown(&self) {
        self.closed.cancel();
        let mut runtime = self.runtime.lock().unwrap_or_else(PoisonError::into_inner);
        // Keep concurrent shutdowns waiting until the runtime's worker and DNS pool have joined.
        drop(runtime.take());
    }

    /// Cancellation drops the entire in-flight exchange, including its unspawned connection
    /// driver. Content writes use `run` instead, so cancellation cannot split a durable write.
    /// Nothing in the Rust server interrupts threads; cancellation is explicit future disposal.
    pub fn run_cancellable<F: Future>(
        &self,
        token: &CancellationToken,
        future: F,
    ) -> Result<F::Output, Cancelled> {
        self.run(async {
            let mut cancelled = pin!(token.cancelled());
            let mut future = pin!(future);
            poll_fn(|cx| {
                if cancelled.as_mut().poll(cx).is_ready() {
                    Poll::Ready(Err(Cancelled))
                } else {
                    future.as_mut().poll(cx).map(Ok)
                }
            })
            .await
        })
    }

    /// Sends an already-signed request without retrying or re-encoding its URI. Consume the
    /// body inside this callback: returning it would outlive the connection and its deadlines.
    /// S3 GET and HEAD requests are bodyless; redirect hops retain those methods and headers.
    /// The callback owns status interpretation, bounded buffering, and streamed file output.
    pub async fn send<B, F, Fut, T>(
        &self,
        request: Request<B>,
        bounds: ObjectTimeouts,
        consume: F,
    ) -> Result<T, ClientError>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
        F: FnOnce(Response<Incoming>) -> Fut,
        Fut: Future<Output = Result<T, ClientError>>,
    {
        if self.closed.is_cancelled() {
            return Err(ClientError::Cancelled);
        }
        let phase = Arc::new(AtomicU8::new(Phase::Connect as u8));
        timeout(
            bounds.request,
            self.send_redirects(request, bounds, &phase, consume),
        )
        .await
        .unwrap_or_else(|_| Err(deadline_failure(Phase::load(&phase))))
    }

    async fn send_redirects<B, F, Fut, T>(
        &self,
        request: Request<B>,
        bounds: ObjectTimeouts,
        phase: &Arc<AtomicU8>,
        consume: F,
    ) -> Result<T, ClientError>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
        F: FnOnce(Response<Incoming>) -> Fut,
        Fut: Future<Output = Result<T, ClientError>>,
    {
        let (parts, body) = request.into_parts();
        let mut uri = parts.uri;
        let method = parts.method;
        let mut headers = parts.headers;
        let mut body = Some(body);
        let mut consume = Some(consume);
        for send_count in 1..=20 {
            let mut request = Request::new(match body.take() {
                Some(body) => Either::Left(body),
                None => Either::Right(Empty::<Bytes>::new()),
            });
            *request.method_mut() = method.clone();
            *request.uri_mut() = uri.clone();
            *request.headers_mut() = headers.clone();
            let hop = self
                .exchange(request, bounds, phase, |response| async {
                    if let Some(next) = redirect_target(
                        &method,
                        &uri,
                        response.status().as_u16(),
                        response.headers(),
                    )? {
                        if send_count == 20 {
                            return Err(ClientError::Protocol("redirect limit".into()));
                        }
                        Ok(Hop::Redirect(next))
                    } else {
                        // Only the terminal response takes the callback, and the loop returns immediately.
                        let consume = consume.take().ok_or_else(|| {
                            ClientError::Protocol("response already consumed".into())
                        })?;
                        consume(response).await.map(Hop::Done)
                    }
                })
                .await?;
            match hop {
                Hop::Done(value) => return Ok(value),
                Hop::Redirect(next) => {
                    // A redirect is never re-signed. Credentials must not cross authorities;
                    // date and payload-hash headers retain their original signed values.
                    if !same_authority(&uri, &next)? {
                        headers.remove(AUTHORIZATION);
                    }
                    headers.insert(HOST, host_header(&next)?);
                    uri = next;
                }
            }
        }
        Err(ClientError::Protocol("redirect limit".into()))
    }

    async fn exchange<B, F, Fut, T>(
        &self,
        mut request: Request<B>,
        bounds: ObjectTimeouts,
        phase: &Arc<AtomicU8>,
        consume: F,
    ) -> Result<T, ClientError>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
        F: FnOnce(Response<Incoming>) -> Fut,
        Fut: Future<Output = Result<T, ClientError>>,
    {
        let uri = request.uri().clone();
        let host = uri
            .host()
            .ok_or_else(|| ClientError::Protocol("object URL has no host".into()))?;
        let scheme = uri
            .scheme_str()
            .ok_or_else(|| ClientError::Protocol("object URL has no scheme".into()))?;
        if !matches!(scheme, "http" | "https") {
            return Err(ClientError::Protocol(
                "object URL must use http or https".into(),
            ));
        }
        let port = uri_port(&uri)?;
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        phase.store(Phase::Connect as u8, Ordering::Relaxed);
        // DNS and every address attempt share one bound in the private runtime entered by run().
        let socket = timeout(bounds.connect, self.connect(host, port))
            .await
            .map_err(|_| deadline_failure(Phase::Connect))?
            .map_err(ClientError::Connect)?;
        if !request.headers().contains_key(HOST) {
            request.headers_mut().insert(HOST, host_header(&uri)?);
        }
        // Origin form preserves the signer's exact encoded path and query on the wire.
        *request.uri_mut() = uri
            .path_and_query()
            .map_or_else(|| "/".parse(), |path| path.as_str().parse())
            .map_err(|error: http::uri::InvalidUri| ClientError::Protocol(error.to_string()))?;
        if scheme == "https" {
            phase.store(Phase::Tls as u8, Ordering::Relaxed);
            let name = ServerName::try_from(host.to_owned())
                .map_err(|error| ClientError::Protocol(error.to_string()))?;
            let tls = self.tls.clone().map_err(ClientError::Tls)?;
            let stream = TlsConnector::from(tls)
                .connect(name, socket)
                .await
                .map_err(tls_failure)?;
            self.drive(stream, request, bounds, phase, consume).await
        } else {
            self.drive(socket, request, bounds, phase, consume).await
        }
    }

    async fn drive<S, B, F, Fut, T>(
        &self,
        socket: S,
        request: Request<B>,
        bounds: ObjectTimeouts,
        phase: &Arc<AtomicU8>,
        consume: F,
    ) -> Result<T, ClientError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
        F: FnOnce(Response<Incoming>) -> Fut,
        Fut: Future<Output = Result<T, ClientError>>,
    {
        phase.store(Phase::Exchange as u8, Ordering::Relaxed);
        let socket = GapIo::new(socket, bounds.socket_gap);
        let request = request.map(|body| GapBody::new(body, bounds.socket_gap));
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(socket))
            .await
            .map_err(|error| exchange_failure(error, Phase::load(phase)))?;
        let mut connection = pin!(connection);
        let mut finished = false;
        let exchange = async {
            let response = sender
                .send_request(request)
                .await
                .map_err(|error| exchange_failure(error, Phase::load(phase)))?;
            phase.store(Phase::Body as u8, Ordering::Relaxed);
            consume(response).await
        };
        let mut exchange = pin!(exchange);
        // The connection is polled here, never spawned. A deadline or cancellation drops
        // both futures and the socket, so no detached exchange can mutate the bucket later.
        poll_fn(|cx| {
            if let Poll::Ready(value) = exchange.as_mut().poll(cx) {
                return Poll::Ready(value);
            }
            let mut connection_error = None;
            if !finished {
                match connection.as_mut().poll(cx) {
                    Poll::Ready(Err(error)) => {
                        finished = true;
                        connection_error = Some(error);
                    }
                    Poll::Ready(Ok(())) => finished = true,
                    Poll::Pending => {}
                }
            }
            // A peer can close immediately after a complete response. Deliver frames made
            // ready by the driver before deciding whether its final socket error matters.
            match exchange.as_mut().poll(cx) {
                Poll::Ready(value) => Poll::Ready(value),
                Poll::Pending => match connection_error {
                    Some(error) => Poll::Ready(Err(exchange_failure(error, Phase::load(phase)))),
                    None => Poll::Pending,
                },
            }
        })
        .await
    }
}

impl Drop for ObjectIo {
    fn drop(&mut self) {
        let runtime = self
            .runtime
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(runtime) = runtime.take() {
            // The last owner can be dropped in an async context; Runtime's blocking destructor
            // would panic there. Lifecycle owners cancel and join their operations before this.
            runtime.shutdown_background();
        }
    }
}

enum Hop<T> {
    Redirect(Uri),
    Done(T),
}

#[expect(
    clippy::disallowed_methods,
    reason = "name resolution runs only in the object store's private runtime"
)]
async fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let mut addresses: Vec<_> = tokio::net::lookup_host((host, port)).await?.collect();
    ipv4_first(&mut addresses);
    TcpStream::connect(addresses.as_slice()).await
}

fn ipv4_first(addresses: &mut [SocketAddr]) {
    addresses.sort_by_key(|address| address.is_ipv6());
}

fn platform_roots(
    certificates: rustls_native_certs::CertificateResult,
) -> Result<rustls::RootCertStore, rustls::Error> {
    let mut roots = rustls::RootCertStore::empty();
    for certificate in certificates.certs {
        if let Err(error) = roots.add(certificate) {
            tracing::warn!("Skipping an unparsable platform trust root: {error}");
        }
    }
    if roots.is_empty() {
        return Err(rustls::Error::General(format!(
            "no platform trust roots: {:?}",
            certificates.errors
        )));
    }
    Ok(roots)
}

fn deadline_failure(phase: Phase) -> ClientError {
    if phase == Phase::Connect {
        ClientError::Connect(io::Error::new(
            io::ErrorKind::TimedOut,
            "object connect timed out",
        ))
    } else {
        ClientError::Timeout(phase)
    }
}

fn tls_failure(error: io::Error) -> ClientError {
    if let Some(error) = error
        .get_ref()
        .and_then(|error| error.downcast_ref::<rustls::Error>())
    {
        ClientError::Tls(error.clone())
    } else {
        ClientError::Transport(error)
    }
}

fn exchange_failure(error: hyper::Error, phase: Phase) -> ClientError {
    let mut source: Option<&(dyn Error + 'static)> = Some(&error);
    while let Some(error) = source {
        if error
            .downcast_ref::<io::Error>()
            .is_some_and(|error| error.kind() == io::ErrorKind::TimedOut)
        {
            return ClientError::Timeout(phase);
        }
        source = error.source();
    }
    ClientError::Transport(io::Error::other(error))
}

fn default_port(uri: &Uri) -> u16 {
    match uri.scheme_str() {
        Some("http" | "ws") => 80,
        Some("https" | "wss") => 443,
        Some("socks") => 1080,
        _ => 0,
    }
}

pub(crate) fn uri_port(uri: &Uri) -> Result<u16, ClientError> {
    // http::Uri silently treats an out-of-range port as absent; Ktor refuses it and treats zero as unset.
    let authority = uri
        .authority()
        .ok_or_else(|| ClientError::Protocol("object URL has no authority".into()))?;
    let port =
        ktor_port(authority.as_str()).map_err(|error| ClientError::Protocol(error.to_string()))?;
    Ok(port.unwrap_or_else(|| default_port(uri)))
}

/// Ktor's port rule: the text after the host (a bracketed IPv6 literal, else everything up to the first colon) is
/// parsed as a JVM `Int` and must lie in 0..=65535; zero, like an empty port, means unset.
fn ktor_port(authority: &str) -> Result<Option<u16>, UrlPortError> {
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let after_host = if host_port.starts_with('[') {
        host_port.find(']').map_or("", |end| &host_port[end + 1..])
    } else {
        host_port.find(':').map_or("", |at| &host_port[at..])
    };
    let port = after_host.strip_prefix(':').unwrap_or_default();
    if port.is_empty() {
        return Ok(None);
    }
    let value = port
        .parse::<i32>()
        .map_err(|_| UrlPortError::NotANumber(port.to_owned()))?;
    let value = u16::try_from(value).map_err(|_| UrlPortError::OutOfRange(value))?;
    Ok((value != 0).then_some(value))
}

fn host_header(uri: &Uri) -> Result<HeaderValue, ClientError> {
    let host = uri
        .host()
        .ok_or_else(|| ClientError::Protocol("object URL has no host".into()))?;
    let port = uri_port(uri)?;
    let value = if port == default_port(uri) {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    };
    HeaderValue::from_str(&value).map_err(|error| ClientError::Protocol(error.to_string()))
}

fn same_authority(left: &Uri, right: &Uri) -> Result<bool, ClientError> {
    Ok(authority_string(left)? == authority_string(right)?)
}

fn authority_string(uri: &Uri) -> Result<String, ClientError> {
    let port = uri_port(uri)?;
    let authority = uri
        .authority()
        .ok_or_else(|| ClientError::Protocol("object URL has no authority".into()))?;
    let mut value = String::new();
    if let Some((userinfo, _)) = authority.as_str().rsplit_once('@') {
        value.push_str(userinfo);
        value.push('@');
    }
    value.push_str(
        uri.host()
            .ok_or_else(|| ClientError::Protocol("object URL has no host".into()))?,
    );
    if port != default_port(uri) {
        value.push(':');
        value.push_str(&port.to_string());
    }
    Ok(value)
}

fn redirect_target(
    method: &Method,
    current: &Uri,
    status: u16,
    headers: &HeaderMap,
) -> Result<Option<Uri>, ClientError> {
    if !matches!(*method, Method::GET | Method::HEAD)
        || !matches!(status, 301 | 302 | 303 | 307 | 308)
    {
        return Ok(None);
    }
    let Some(location) = headers.get(LOCATION) else {
        return Ok(None);
    };
    let location = location
        .to_str()
        .map_err(|error| ClientError::Protocol(error.to_string()))?;
    let next = resolve_location(current, location)?;
    if current.scheme_str() == Some("https") && next.scheme_str() != Some("https") {
        return Ok(None);
    }
    Ok(Some(next))
}

fn resolve_location(current: &Uri, location: &str) -> Result<Uri, ClientError> {
    let original = kt::trim(location);
    let reference_is_empty = original.is_empty();
    let location = original.split('#').next().unwrap_or("");
    let scheme = current.scheme_str().unwrap_or("http");
    let authority = current
        .authority()
        .ok_or_else(|| ClientError::Protocol("object URL has no authority".into()))?;
    // Absoluteness is syntactic: a reference with a scheme that http::Uri cannot parse is still absolute and must
    // refuse, never resolve as a path under the current authority while carrying its credentials.
    let mut absolute = if has_scheme(location) {
        location.to_owned()
    } else if location.starts_with("//") {
        format!("{scheme}:{location}")
    } else {
        // Ktor keeps literal dot segments, clears the old query, and resolves even a
        // query-only or fragment-only reference against the containing directory.
        let path = if location.starts_with('/') {
            location.to_owned()
        } else if reference_is_empty {
            current.path().to_owned()
        } else {
            let end = current.path().rfind('/').map_or(0, |at| at + 1);
            format!("{}{location}", &current.path()[..end])
        };
        format!("{scheme}://{authority}{path}")
    };
    // URLBuilder replaces only userinfo fields explicitly present in the reference.
    if let Some((old_userinfo, _)) = authority.as_str().rsplit_once('@')
        && let Some((next_scheme, rest)) = absolute.split_once("://")
    {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (userinfo, host) = rest[..end]
            .rsplit_once('@')
            .unwrap_or((old_userinfo, &rest[..end]));
        let userinfo = match (userinfo.contains(':'), old_userinfo.split_once(':')) {
            (false, Some((_, password))) => format!("{userinfo}:{password}"),
            _ => userinfo.to_owned(),
        };
        absolute = format!("{next_scheme}://{userinfo}@{host}{}", &rest[end..]);
    }
    // Ktor parses the port before following, including ports http::Uri rejects outright (`h:1:2`, `h:80:`).
    if let Some((_, rest)) = absolute.split_once("://") {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        ktor_port(&rest[..end]).map_err(|cause| ClientError::UrlParser {
            url: original.to_owned(),
            cause,
        })?;
    }
    absolute
        .parse::<Uri>()
        .map_err(|error| ClientError::Protocol(error.to_string()))
}

/// RFC 3986 scheme syntax: `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":"`.
fn has_scheme(reference: &str) -> bool {
    reference.split_once(':').is_some_and(|(scheme, _)| {
        let mut chars = scheme.chars();
        chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

struct GapIo<S> {
    inner: S,
    gap: Duration,
    read: Pin<Box<Sleep>>,
    write: Pin<Box<Sleep>>,
}

impl<S> GapIo<S> {
    fn new(inner: S, gap: Duration) -> Self {
        Self {
            inner,
            gap,
            read: Box::pin(sleep(gap)),
            write: Box::pin(sleep(gap)),
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for GapIo<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Pending if self.read.as_mut().poll(cx).is_ready() => {
                Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
            }
            Poll::Ready(Ok(())) => {
                if buf.filled().len() > before {
                    let deadline = Instant::now() + self.gap;
                    self.read.as_mut().reset(deadline);
                }
                Poll::Ready(Ok(()))
            }
            result => result,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for GapIo<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        match Pin::new(&mut self.inner).poll_write(cx, bytes) {
            Poll::Pending if self.write.as_mut().poll(cx).is_ready() => {
                Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
            }
            Poll::Ready(Ok(size)) => {
                if size > 0 {
                    let deadline = Instant::now() + self.gap;
                    self.write.as_mut().reset(deadline);
                }
                Poll::Ready(Ok(size))
            }
            result => result,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct GapBody<B> {
    inner: Pin<Box<B>>,
    gap: Duration,
    timer: Pin<Box<Sleep>>,
}

impl<B> GapBody<B> {
    fn new(body: B, gap: Duration) -> Self {
        Self {
            inner: Box::pin(body),
            gap,
            timer: Box::pin(sleep(gap)),
        }
    }
}

impl<B: Body> Body for GapBody<B>
where
    B::Error: Into<Box<dyn Error + Send + Sync>>,
{
    type Data = B::Data;
    type Error = Box<dyn Error + Send + Sync>;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        match self.inner.as_mut().poll_frame(cx) {
            Poll::Pending if self.timer.as_mut().poll(cx).is_ready() => Poll::Ready(Some(Err(
                Box::new(io::Error::from(io::ErrorKind::TimedOut)),
            ))),
            Poll::Ready(frame) => {
                let deadline = Instant::now() + self.gap;
                self.timer.as_mut().reset(deadline);
                Poll::Ready(frame.map(|frame| frame.map_err(Into::into)))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
    fn size_hint(&self) -> hyper::body::SizeHint {
        self.inner.size_hint()
    }
}

/// A real loopback peer shared by the object client's wire tests. Requests still use
/// localhost so those tests exercise the private runtime's resolver.
#[cfg(test)]
pub(crate) mod test_server {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    use tokio::runtime::Builder;
    use tokio_rustls::TlsAcceptor;

    #[derive(Debug, Clone)]
    pub(crate) struct WireRequest {
        pub method: String,
        pub target: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl WireRequest {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        }
    }

    #[derive(Debug)]
    pub(crate) struct WireServer {
        pub port: u16,
        pub requests: Arc<Mutex<Vec<WireRequest>>>,
        connections: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl WireServer {
        pub fn start(handler: impl Fn(&WireRequest) -> Vec<u8> + Send + 'static) -> Self {
            Self::start_with_timeout(Duration::from_secs(2), handler)
        }

        pub fn start_with_timeout(
            socket_timeout: Duration,
            handler: impl Fn(&WireRequest) -> Vec<u8> + Send + 'static,
        ) -> Self {
            Self::start_inner(None, socket_timeout, move |request| Some(handler(request)))
        }

        pub fn start_tls(
            config: Arc<rustls::ServerConfig>,
            handler: impl Fn(&WireRequest) -> Vec<u8> + Send + 'static,
        ) -> Self {
            Self::start_inner(Some(config), Duration::from_secs(2), move |request| {
                Some(handler(request))
            })
        }

        pub fn start_silent(socket_timeout: Duration) -> Self {
            Self::start_inner(None, socket_timeout, |_| None)
        }

        pub fn start_untrusted_tls(handshake_timeout: Duration) -> Self {
            let runtime = Builder::new_current_thread().enable_all().build().unwrap();
            let acceptor = TlsAcceptor::from(localhost_tls_config());
            Self::listen(move |stream, _| {
                stream.set_nonblocking(true).unwrap();
                runtime.block_on(async {
                    let stream = tokio::net::TcpStream::from_std(stream).unwrap();
                    let _ = tokio::time::timeout(handshake_timeout, acceptor.accept(stream)).await;
                });
            })
        }

        pub fn connection_count(&self) -> usize {
            self.connections.load(Ordering::SeqCst)
        }

        fn start_inner(
            config: Option<Arc<rustls::ServerConfig>>,
            socket_timeout: Duration,
            handler: impl Fn(&WireRequest) -> Option<Vec<u8>> + Send + 'static,
        ) -> Self {
            Self::listen(move |mut stream, recorded| {
                stream.set_read_timeout(Some(socket_timeout)).unwrap();
                stream.set_write_timeout(Some(socket_timeout)).unwrap();
                if let Some(config) = &config {
                    let session = rustls::ServerConnection::new(config.clone()).unwrap();
                    let mut stream = rustls::StreamOwned::new(session, stream);
                    let _ = serve(&mut stream, recorded, &handler);
                    stream.conn.send_close_notify();
                    let _ = stream.flush();
                } else {
                    let _ = serve(&mut stream, recorded, &handler);
                }
            })
        }

        fn listen(
            serve_connection: impl Fn(TcpStream, &Mutex<Vec<WireRequest>>) + Send + 'static,
        ) -> Self {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded = requests.clone();
            let connections = Arc::new(AtomicUsize::new(0));
            let accepted = connections.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let stopping = stop.clone();
            let worker = thread::spawn(move || {
                loop {
                    let (stream, _) = listener.accept().unwrap();
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    accepted.fetch_add(1, Ordering::SeqCst);
                    serve_connection(stream, &recorded);
                }
            });
            Self {
                port,
                requests,
                connections,
                stop,
                worker: Some(worker),
            }
        }

        pub fn url(&self, path: &str) -> String {
            format!("http://localhost:{}{path}", self.port)
        }
    }

    fn serve<S: Read + Write>(
        stream: &mut S,
        requests: &Mutex<Vec<WireRequest>>,
        handler: &impl Fn(&WireRequest) -> Option<Vec<u8>>,
    ) -> std::io::Result<()> {
        let mut bytes = Vec::new();
        let mut byte = [0];
        while !bytes.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            bytes.push(byte[0]);
            assert!(bytes.len() <= 64 * 1024, "test request header bound");
        }
        let text = std::str::from_utf8(&bytes).unwrap();
        let mut lines = text.split("\r\n");
        let mut start = lines.next().unwrap().split(' ');
        let method = start.next().unwrap().to_owned();
        let target = start.next().unwrap().to_owned();
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_owned(), value.trim_ascii().to_owned()))
            .collect();
        let mut request = WireRequest {
            method,
            target,
            headers,
            body: Vec::new(),
        };
        let length = request
            .header("content-length")
            .unwrap_or("0")
            .parse()
            .unwrap();
        request.body.resize(length, 0);
        stream.read_exact(&mut request.body)?;
        requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(request.clone());
        if let Some(response) = handler(&request) {
            stream.write_all(&response)?;
            stream.flush()
        } else {
            // Hold the socket open without sending response headers until the client leaves.
            stream.read_exact(&mut byte)
        }
    }

    impl Drop for WireServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    pub(crate) fn certificate() -> CertificateDer<'static> {
        CertificateDer::from_pem_slice(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/object-io/localhost-cert.pem"
            ))
            .as_bytes(),
        )
        .unwrap()
    }

    pub(crate) fn localhost_tls_config() -> Arc<rustls::ServerConfig> {
        let key = PrivateKeyDer::from_pem_slice(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/object-io/localhost-key.pem"
            ))
            .as_bytes(),
        )
        .unwrap();
        Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate()], key)
            .unwrap(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::test_server::{WireServer, certificate, localhost_tls_config};
    use super::*;
    use http_body_util::{BodyExt, Full};
    use rustls::pki_types::CertificateDer;

    fn io() -> ObjectIo {
        ObjectIo::without_trust_roots_for_test().unwrap()
    }

    fn request(method: Method, url: &str) -> Request<Full<Bytes>> {
        Request::builder()
            .method(method)
            .uri(url)
            .header(AUTHORIZATION, "original-signature")
            .header("x-amz-date", "20261113T000000Z")
            .header("x-amz-content-sha256", "original-payload-hash")
            .body(Full::new(Bytes::new()))
            .unwrap()
    }

    async fn status(response: Response<Incoming>) -> Result<u16, ClientError> {
        Ok(response.status().as_u16())
    }

    #[test]
    fn redirect_userinfo_inheritance_matches_ktor_locations() {
        let rows = include_str!("../tests/fixtures/object-io/userinfo.tsv");
        let mut cases = 0;
        for row in rows.lines() {
            let cells: Vec<_> = row.split('\t').collect();
            assert_eq!(cells.len(), 3);
            let current: Uri = cells[0].parse().unwrap();
            let expected = cells[2]
                .strip_prefix("next=")
                .unwrap()
                .split_once(" port=")
                .unwrap()
                .0;
            let next = resolve_location(&current, cells[1]).unwrap();
            assert_eq!(next.to_string(), expected, "{row}");
            assert_eq!(
                !same_authority(&current, &next).unwrap(),
                cells[2].contains("removeAuth=true")
            );
            cases += 1;
        }
        assert_eq!(cases, 8);
    }

    #[test]
    fn ipv4_first_preserves_resolver_order_within_each_family() {
        let original: [SocketAddr; 6] = [
            "[::3]:30",
            "127.0.0.3:30",
            "[::1]:10",
            "127.0.0.1:10",
            "127.0.0.2:20",
            "[::2]:20",
        ]
        .map(|address| address.parse().unwrap());
        let mut addresses = original;
        ipv4_first(&mut addresses);
        assert_eq!(
            addresses,
            [
                original[1],
                original[3],
                original[4],
                original[0],
                original[2],
                original[5]
            ]
        );
    }

    #[test]
    fn redirect_ports_reject_out_of_range_values_before_authority_comparison() {
        let current: Uri = "http://127.0.0.1/start".parse().unwrap();
        for location in [
            "http://127.0.0.1:99999/x",
            "http://[::1]:65536/x",
            "http://127.0.0.1:-1/x",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(LOCATION, location.parse().unwrap());
            let error = redirect_target(&Method::GET, &current, 302, &headers).unwrap_err();
            assert_eq!(error.to_string(), format!("Fail to parse url: {location}"));
            assert!(
                error
                    .source()
                    .unwrap()
                    .to_string()
                    .starts_with("Port must be between 0 and 65535, or 0 if not set. Provided: ")
            );
            assert!(host_header(&location.parse().unwrap()).is_err());
            assert!(same_authority(&current, &location.parse().unwrap()).is_err());
        }
    }

    #[test]
    fn redirect_zero_ports_use_the_scheme_default_and_omit_it_from_host_and_authority() {
        for scheme in ["http", "https"] {
            let current: Uri = format!("{scheme}://127.0.0.1/start").parse().unwrap();
            let mut headers = HeaderMap::new();
            headers.insert(
                LOCATION,
                format!("{scheme}://127.0.0.1:0/x").parse().unwrap(),
            );
            let next = redirect_target(&Method::GET, &current, 302, &headers)
                .unwrap()
                .unwrap();
            assert_eq!(host_header(&next).unwrap(), "127.0.0.1");
            assert_eq!(authority_string(&next).unwrap(), "127.0.0.1");
            assert_eq!(
                authority_string(&current).unwrap(),
                authority_string(&next).unwrap()
            );
            assert_eq!(
                uri_port(&next).unwrap(),
                if scheme == "https" { 443 } else { 80 }
            );
        }
    }

    #[test]
    fn malformed_location_ports_refuse_with_the_ktor_parser_failure_never_a_relative_follow() {
        // Regenerate with `java -cp "<install>/lib/*" LocationOracle.java malformed-locations-input.tsv`.
        let rows = include_str!("../tests/fixtures/object-io/malformed-locations.tsv");
        assert_eq!(rows.lines().count(), 19);
        for row in rows.lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let current: Uri = fields[0].parse().unwrap();
            let mut headers = HeaderMap::new();
            headers.insert(LOCATION, HeaderValue::from_str(fields[1]).unwrap());
            let error = redirect_target(&Method::GET, &current, 302, &headers).unwrap_err();
            let ClientError::UrlParser { cause, .. } = &error else {
                panic!("{row}: {error:?}");
            };
            assert_eq!(
                format!(
                    "ERR URLParserException: {error} <- {}: {cause}",
                    cause.jvm_class()
                ),
                fields[2],
                "{row}"
            );
        }
    }

    #[test]
    fn redirect_authorization_matches_the_ktor_authority_oracle() {
        let rows = include_str!("../tests/fixtures/object-io/authority.tsv");
        assert_eq!(rows.lines().count(), 22);
        for row in rows.lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let current: Uri = fields[0].parse().unwrap();
            let next: Uri = fields[2].parse().unwrap();
            assert_eq!(
                authority_string(&current).unwrap(),
                &fields[3][4..],
                "{row}"
            );
            assert_eq!(authority_string(&next).unwrap(), &fields[4][5..], "{row}");
            assert_eq!(
                !same_authority(&current, &next).unwrap(),
                fields[5] == "removeAuth=true",
                "{row}"
            );
        }
    }

    #[test]
    fn redirect_downgrades_match_the_ktor_authority_oracle() {
        let rows = include_str!("../tests/fixtures/object-io/authority.tsv");
        assert_eq!(rows.lines().count(), 22);
        for row in rows.lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let current: Uri = fields[0].parse().unwrap();
            let mut headers = HeaderMap::new();
            headers.insert(LOCATION, fields[1].parse().unwrap());
            assert_eq!(
                redirect_target(&Method::GET, &current, 302, &headers)
                    .unwrap()
                    .is_none(),
                fields[6] == "downgradeRefused=true",
                "{row}"
            );
        }
    }

    fn assert_status_phrase(reason: &'static str) {
        let peer = WireServer::start(move |_| {
            format!("HTTP/1.1 503 {reason}\r\nContent-Length: 4\r\n\r\nwait").into_bytes()
        });
        let io = io();
        let error = io
            .run(io.send(
                request(Method::GET, &peer.url("/")),
                ObjectTimeouts::default(),
                |mut response| async move {
                    let bytes = response.body_mut().collect().await?.to_bytes();
                    Err::<(), _>(ClientError::status(
                        "GET",
                        "key".into(),
                        &response,
                        String::from_utf8(bytes.to_vec()).unwrap(),
                    ))
                },
            ))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("GET 'key' failed with 503 {reason}: wait")
        );
    }

    #[test]
    fn custom_wire_status_phrase_is_preserved() {
        assert_status_phrase("Slow Down");
    }

    #[test]
    fn blank_wire_status_phrase_is_preserved() {
        assert_status_phrase("");
    }

    #[test]
    fn canonical_wire_status_phrase_is_preserved() {
        assert_status_phrase("Service Unavailable");
    }

    #[test]
    fn object_store_conversion_retains_the_original_error_and_its_cause() {
        let original = crate::ObjectStoreException::with_source(
            "refused LIST",
            io::Error::new(io::ErrorKind::InvalidData, "invalid XML"),
        );
        let error = ClientError::from(original);
        assert_eq!(error.to_string(), "refused LIST");
        let source = error.source().unwrap();
        assert!(source.is::<crate::ObjectStoreException>());
        let cause = source
            .source()
            .unwrap()
            .downcast_ref::<io::Error>()
            .unwrap();
        assert_eq!(cause.kind(), io::ErrorKind::InvalidData);
        assert_eq!(cause.to_string(), "invalid XML");
        assert!(!error.is_definitive_pre_send());
    }

    #[test]
    fn invalid_platform_roots_are_skipped_but_an_empty_trust_store_refuses() {
        let invalid = CertificateDer::from(vec![0_u8]);
        let mut certificates = rustls_native_certs::CertificateResult::default();
        certificates.certs = vec![invalid.clone(), certificate(), invalid.clone()];
        let roots = platform_roots(certificates).unwrap();
        assert_eq!(roots.len(), 1);
        for certs in [vec![], vec![invalid]] {
            let mut certificates = rustls_native_certs::CertificateResult::default();
            certificates.certs = certs;
            let error = platform_roots(certificates).unwrap_err();
            assert!(
                matches!(error, rustls::Error::General(ref message)
                    if message.starts_with("no platform trust roots:")),
                "{error:?}"
            );
        }
    }

    /// Reruns `test` in a child process whose platform trust store is a file with no certificate, then runs `body`
    /// there; the override never reaches another test.
    fn in_empty_trust_store_child(test: &str, body: impl FnOnce()) {
        const CHILD: &str = "PLAINBASE_EMPTY_TRUST_STORE_CHILD";
        if std::env::var_os(CHILD).is_some() {
            body();
            return;
        }
        let store = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/object-io/empty-trust-store.pem"
        );
        let loaded =
            rustls_native_certs::load_certs_from_paths(Some(std::path::Path::new(store)), None);
        assert_eq!((loaded.certs.len(), loaded.errors.len()), (0, 0));
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("object_io::tests::{test}"),
                "--exact",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("SSL_CERT_FILE", store)
            // A certificate directory would be loaded alongside the file.
            .env_remove("SSL_CERT_DIR")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn an_http_endpoint_needs_no_platform_trust_roots() {
        in_empty_trust_store_child("an_http_endpoint_needs_no_platform_trust_roots", || {
            let peer =
                WireServer::start(|_| b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec());
            let io = ObjectIo::new().unwrap();
            assert_eq!(
                io.run(io.send(
                    request(Method::GET, &peer.url("/")),
                    ObjectTimeouts::default(),
                    status
                ))
                .unwrap(),
                200
            );
            assert_eq!(peer.requests.lock().unwrap().len(), 1);
        });
    }

    #[test]
    fn an_https_hop_refuses_an_empty_platform_trust_store_before_any_request() {
        in_empty_trust_store_child(
            "an_https_hop_refuses_an_empty_platform_trust_store_before_any_request",
            || {
                let peer = tls_server(|_| panic!("a client without trust roots sent a request"));
                let https = format!("https://localhost:{}/", peer.port);
                let location = https.clone();
                let redirect = WireServer::start(move |_| {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n"
                    )
                    .into_bytes()
                });
                let io = ObjectIo::new().unwrap();
                // The https endpoint itself, then an http endpoint whose redirect is the first https use.
                for url in [https, redirect.url("/")] {
                    let error = io
                        .run(io.send(
                            request(Method::GET, &url),
                            ObjectTimeouts::default(),
                            status,
                        ))
                        .unwrap_err();
                    assert!(
                        matches!(error, ClientError::Tls(rustls::Error::General(_))),
                        "{url}: {error:?}"
                    );
                    assert_eq!(
                        error.to_string(),
                        "unexpected error: no platform trust roots: []",
                        "{url}"
                    );
                }
                assert!(peer.requests.lock().unwrap().is_empty());
                assert_eq!(redirect.requests.lock().unwrap().len(), 1);
            },
        );
    }

    #[test]
    fn relative_redirects_match_the_ktor_oracle() {
        let rows = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/object-io/redirects.tsv"
        ));
        assert_eq!(rows.lines().count(), 16);
        for row in rows.lines() {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(
                resolve_location(&fields[0].parse().unwrap(), fields[1]).unwrap(),
                fields[2].parse::<Uri>().unwrap(),
                "{row}"
            );
        }
    }

    #[test]
    fn same_authority_relative_redirect_keeps_the_original_signature_and_encoded_target() {
        let peer = WireServer::start(|request| {
            if request.target == "/a/start?old=1" {
                b"HTTP/1.1 307 Temporary Redirect\r\nLocation: ../next%2fkey?new=a%2bb\r\nContent-Length: 0\r\n\r\n".to_vec()
            } else {
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec()
            }
        });
        let io = io();
        assert_eq!(
            io.run(io.send(
                request(Method::GET, &peer.url("/a/start?old=1")),
                ObjectTimeouts::default(),
                status
            ))
            .unwrap(),
            200
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].target, "/a/../next%2fkey?new=a%2bb");
        assert_eq!(
            requests[1].header("authorization"),
            Some("original-signature")
        );
        assert_eq!(
            requests[1].header("x-amz-date"),
            requests[0].header("x-amz-date")
        );
        assert_eq!(
            requests[1].header("x-amz-content-sha256"),
            requests[0].header("x-amz-content-sha256")
        );
        assert_eq!(
            requests[1]
                .headers
                .iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case("host"))
                .count(),
            1
        );
    }

    #[test]
    fn cross_authority_redirect_removes_authorization_without_resigning_other_headers() {
        let destination =
            WireServer::start(|_| b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec());
        let next = destination.url("/next?new=1");
        let source = WireServer::start(move |_| {
            format!("HTTP/1.1 302 Found\r\nLocation: {next}\r\nContent-Length: 0\r\n\r\n")
                .into_bytes()
        });
        let io = io();
        assert_eq!(
            io.run(io.send(
                request(Method::GET, &source.url("/start?old=1")),
                ObjectTimeouts::default(),
                status
            ))
            .unwrap(),
            200
        );
        let requests = destination.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].target, "/next?new=1");
        assert_eq!(requests[0].header("authorization"), None);
        assert_eq!(
            requests[0].header("host"),
            Some(format!("localhost:{}", destination.port).as_str())
        );
        assert_eq!(requests[0].header("x-amz-date"), Some("20261113T000000Z"));
        assert_eq!(
            requests[0].header("x-amz-content-sha256"),
            Some("original-payload-hash")
        );
    }

    #[test]
    fn only_get_and_head_follow_the_five_redirect_statuses_with_a_location() {
        let rows = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/object-io/redirect-wire.tsv"
        ));
        assert_eq!(rows.lines().count(), 11);
        let io = io();
        for row in rows.lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let method: Method = fields[0].parse().unwrap();
            let code: u16 = fields[1].parse().unwrap();
            let location = fields[2].to_owned();
            let follows = fields[3] == "true";
            let peer = WireServer::start(move |request| {
                if request.target == "/next" {
                    return b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec();
                }
                let location = if location.is_empty() {
                    String::new()
                } else {
                    format!("Location: {location}\r\n")
                };
                format!("HTTP/1.1 {code} Redirect\r\n{location}Content-Length: 0\r\n\r\n")
                    .into_bytes()
            });
            assert_eq!(
                io.run(io.send(
                    request(method.clone(), &peer.url("/start")),
                    ObjectTimeouts::default(),
                    status
                ))
                .unwrap(),
                if follows { 200 } else { code },
                "{row}"
            );
            let requests = peer.requests.lock().unwrap();
            assert_eq!(requests.len(), if follows { 2 } else { 1 });
            assert!(
                requests
                    .iter()
                    .all(|request| request.method == method.as_str())
            );
        }
    }

    #[test]
    fn nineteen_redirect_hops_succeed_but_twenty_redirect_hops_refuse_after_twenty_sends() {
        let io = io();
        for hops in 19..=20 {
            let peer = WireServer::start(move |request| {
                let at: usize = request.target.strip_prefix('/').unwrap().parse().unwrap();
                if at < hops {
                    format!(
                        "HTTP/1.1 307 Redirect\r\nLocation: /{}\r\nContent-Length: 0\r\n\r\n",
                        at + 1
                    )
                    .into_bytes()
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec()
                }
            });
            let result = io.run(io.send(
                request(Method::GET, &peer.url("/0")),
                ObjectTimeouts::default(),
                status,
            ));
            if hops == 19 {
                assert_eq!(result.unwrap(), 200);
            } else {
                assert!(
                    matches!(result, Err(ClientError::Protocol(ref message)) if message == "redirect limit")
                );
            }
            assert_eq!(peer.requests.lock().unwrap().len(), 20);
        }
    }

    fn tls_server(
        handler: impl Fn(&test_server::WireRequest) -> Vec<u8> + Send + 'static,
    ) -> WireServer {
        WireServer::start_tls(localhost_tls_config(), handler)
    }

    #[test]
    fn https_to_http_redirect_is_returned_without_contacting_the_http_destination() {
        let destination = WireServer::start(|_| panic!("an HTTPS downgrade must not be followed"));
        let next = destination.url("/next");
        let source = tls_server(move |_| {
            format!("HTTP/1.1 302 Found\r\nLocation: {next}\r\nContent-Length: 0\r\n\r\n")
                .into_bytes()
        });
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificate()).unwrap();
        let io = ObjectIo::with_roots(Ok(roots)).unwrap();
        assert_eq!(
            io.run(io.send(
                request(
                    Method::GET,
                    &format!("https://localhost:{}/start", source.port)
                ),
                ObjectTimeouts::default(),
                status
            ))
            .unwrap(),
            302
        );
        assert_eq!(source.requests.lock().unwrap().len(), 1);
        assert!(destination.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn https_to_ftp_redirect_returns_the_original_status() {
        let source = tls_server(|_| {
            b"HTTP/1.1 302 Found\r\nLocation: ftp://h/b\r\nContent-Length: 0\r\n\r\n".to_vec()
        });
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificate()).unwrap();
        let io = ObjectIo::with_roots(Ok(roots)).unwrap();
        assert_eq!(
            io.run(io.send(
                request(Method::GET, &format!("https://localhost:{}/a", source.port)),
                ObjectTimeouts::default(),
                status,
            ))
            .unwrap(),
            302
        );
        assert_eq!(source.requests.lock().unwrap().len(), 1);
    }

    #[test]
    fn untrusted_tls_is_ambiguous_and_no_transport_failure_is_retried() {
        let peer = tls_server(|_| panic!("an untrusted peer cannot receive an HTTP request"));
        let io = io();
        let error = io
            .run(io.send(
                request(Method::GET, &format!("https://localhost:{}/", peer.port)),
                ObjectTimeouts::default(),
                status,
            ))
            .unwrap_err();
        assert!(matches!(error, ClientError::Tls(_)), "{error:?}");
        assert!(!error.is_definitive_pre_send());
        let peer = WireServer::start(|_| Vec::new());
        let error = io
            .run(io.send(
                request(Method::PUT, &peer.url("/")),
                ObjectTimeouts::default(),
                status,
            ))
            .unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
        assert!(!error.is_definitive_pre_send());
        assert_eq!(peer.requests.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_connect_deadline_is_definitive_and_later_deadlines_are_ambiguous() {
        // A connect that never completes sent nothing, as the JVM's ConnectTimeoutException (a ConnectException) said.
        assert!(deadline_failure(Phase::Connect).is_definitive_pre_send());
        for phase in [Phase::Tls, Phase::Exchange, Phase::Body] {
            assert!(!deadline_failure(phase).is_definitive_pre_send());
        }
    }

    #[test]
    fn refused_connect_is_definitive_and_preserves_the_io_cause() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let io = io();
        let error = io
            .run(io.send(
                request(Method::GET, &format!("http://localhost:{port}/")),
                ObjectTimeouts::default(),
                status,
            ))
            .unwrap_err();
        assert!(error.is_definitive_pre_send(), "{error:?}");
        assert!(error.source().unwrap().is::<io::Error>());
        assert!(!ClientError::Timeout(Phase::Tls).is_definitive_pre_send());
        assert!(!ClientError::Cancelled.is_definitive_pre_send());
        assert_eq!(
            ClientError::Status {
                op: "GET",
                target: "key".into(),
                status: 403,
                reason: "Forbidden".into(),
                detail: "denied".into()
            }
            .to_string(),
            "GET 'key' failed with 403 Forbidden: denied"
        );
    }

    #[test]
    fn redirects_and_response_consumption_share_one_deadline() {
        let peer = WireServer::start(|_| {
            std::thread::sleep(Duration::from_millis(150));
            b"HTTP/1.1 307 Redirect\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n".to_vec()
        });
        let io = io();
        let bounds = ObjectTimeouts {
            request: Duration::from_millis(250),
            ..ObjectTimeouts::default()
        };
        let error = io
            .run(io.send(request(Method::GET, &peer.url("/")), bounds, status))
            .unwrap_err();
        assert!(matches!(error, ClientError::Timeout(_)), "{error:?}");
        assert!(peer.requests.lock().unwrap().len() <= 2);

        let peer =
            WireServer::start(|_| b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec());
        let result = io.run(io.send(
            request(Method::GET, &peer.url("/")),
            bounds,
            |response| async {
                let bytes = response
                    .into_body()
                    .collect()
                    .await
                    .map_err(|error| ClientError::Transport(io::Error::other(error)))?
                    .to_bytes();
                assert_eq!(bytes.as_ref(), b"ok");
                std::future::pending::<Result<(), ClientError>>().await
            },
        ));
        assert!(matches!(result, Err(ClientError::Timeout(Phase::Body))));
    }

    #[test]
    fn cancellation_drops_the_future_and_uncancelled_run_still_works() {
        struct Dropped(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let io = io();
        let token = CancellationToken::new();
        let cancel = token.clone();
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let guard = Dropped(dropped.clone());
        let result = io.run_cancellable(&token, async move {
            let _guard = guard;
            cancel.cancel();
            std::future::pending::<()>().await;
        });
        assert_eq!(result, Err(Cancelled));
        assert!(dropped.load(Ordering::Relaxed));
        assert_eq!(io.run(async { 7 }), 7);
    }
}
