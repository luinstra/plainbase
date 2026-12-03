//! Signs and sends S3 requests and bounds response buffering.

use std::fmt;
use std::fs::File;
use std::future::{Future, poll_fn};
use std::io::{self, Read, Write};
use std::path::Path;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, Response, Uri};
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, Incoming, SizeHint};
use indexmap::IndexMap;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::compat;
use plainbase_domain::content::PercentCoding;
use plainbase_fs::close_file;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{
    ClientError, FetchedObject, ListResponseParser, Listing, ObjectFuture, ObjectIo, ObjectStat,
    ObjectStoreClient, ObjectStoreException, ObjectTimeouts, PutCondition, PutOutcome, SigV4Signer,
    Stored,
};

const READ_CHUNK: usize = 64 * 1024;
/// Error bodies only feed the operator message; a few KiB is plenty and bounds a hostile error page.
const ERROR_DETAIL_CAP: usize = 8 * 1024;
static CONSTRUCTIONS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum S3Addressing {
    PathStyle,
    VirtualHost,
}

/// Service endpoint and static credentials. Response buffering is bounded independently of streamed bundles.
#[derive(Clone, PartialEq, Eq)]
pub struct S3ClientConfig {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: Zeroizing<String>,
    pub secret_access_key: Zeroizing<String>,
    pub addressing: S3Addressing,
    pub connect_timeout_millis: u64,
    pub request_timeout_millis: u64,
    pub max_response_bytes: i64,
}

impl fmt::Debug for S3ClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // An endpoint can itself contain credentials, so omit it along with the explicit keys.
        f.debug_struct("S3ClientConfig")
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("addressing", &self.addressing)
            .finish_non_exhaustive()
    }
}

impl S3ClientConfig {
    pub fn new(
        endpoint: String,
        region: String,
        bucket: String,
        access_key_id: String,
        secret_access_key: String,
    ) -> Self {
        Self {
            endpoint,
            region,
            bucket,
            access_key_id: Zeroizing::new(access_key_id),
            secret_access_key: Zeroizing::new(secret_access_key),
            addressing: S3Addressing::PathStyle,
            connect_timeout_millis: 10_000,
            request_timeout_millis: 30_000,
            max_response_bytes: S3ObjectClient::DEFAULT_MAX_RESPONSE_BYTES,
        }
    }
}

/// Optional signing inputs; raw header values must reach the wire unchanged.
#[derive(Default)]
pub struct SigningOptions<'a> {
    pub query: &'a [(&'a str, &'a str)],
    pub extra_headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub content_type: Option<&'a str>,
    pub payload_hash_override: Option<&'a str>,
}

impl fmt::Debug for SigningOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningOptions").finish_non_exhaustive()
    }
}

/// Signed without issuing a request, so virtual-host construction can be inspected without DNS.
pub struct SignedRequest {
    pub method: Method,
    pub protocol: String,
    pub host: String,
    pub port: u16,
    pub encoded_path: String,
    pub query: Vec<(String, String)>,
    pub signed_headers: IndexMap<String, String>,
    pub authorization: Zeroizing<String>,
    pub body: Option<Bytes>,
    pub content_type: Option<String>,
}

impl fmt::Debug for SignedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignedRequest")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

impl SignedRequest {
    fn request<B>(&self, body: B) -> Result<Request<B>, ClientError> {
        // Construct only from protocol, host and port. Endpoint userinfo, paths and queries never ride along.
        let mut url = format!(
            "{}://{}:{}{}",
            self.protocol, self.host, self.port, self.encoded_path
        );
        for (index, (name, value)) in self.query.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            url.push_str(&PercentCoding::encode_segment(name));
            url.push('=');
            url.push_str(&PercentCoding::encode_segment(value));
        }
        let mut builder = Request::builder().method(self.method.clone()).uri(url);
        let headers = builder
            .headers_mut()
            .ok_or_else(|| ClientError::Protocol("invalid object request URL".into()))?;
        for (name, value) in &self.signed_headers {
            // Hyper inserts headers case-insensitively. Raw Content-Type is never parsed and normalized,
            // and Host is derived from the connect authority, preventing an extra header from replacing it.
            if !name.eq_ignore_ascii_case("host") {
                headers.insert(
                    http::header::HeaderName::from_bytes(name.as_bytes())
                        .map_err(|e| ClientError::Protocol(e.to_string()))?,
                    value
                        .parse()
                        .map_err(|e: http::header::InvalidHeaderValue| {
                            ClientError::Protocol(e.to_string())
                        })?,
                );
            }
        }
        let default_port = if self.protocol == "https" { 443 } else { 80 };
        let host = if self.port == default_port {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        };
        headers.insert(
            http::header::HOST,
            host.parse()
                .map_err(|e: http::header::InvalidHeaderValue| {
                    ClientError::Protocol(e.to_string())
                })?,
        );
        headers.insert(
            http::header::AUTHORIZATION,
            self.authorization
                .parse()
                .map_err(|e: http::header::InvalidHeaderValue| {
                    ClientError::Protocol(e.to_string())
                })?,
        );
        headers
            .entry(http::header::ACCEPT)
            .or_insert(http::HeaderValue::from_static("*/*"));
        if let http::header::Entry::Vacant(user_agent) = headers.entry(http::header::USER_AGENT) {
            user_agent.insert(
                http::HeaderValue::try_from(format!("plainbase/{}", PlainbaseConfig::VERSION))
                    .map_err(|error| ClientError::Protocol(error.to_string()))?,
            );
        }
        builder
            .body(body)
            .map_err(|e| ClientError::Protocol(e.to_string()))
    }
}

pub type ThrottleSleep = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Single-chunk SigV4 S3 operations, with exact signed URL bytes and platform-validated TLS through ObjectIo.
/// ETags are opaque; neither multipart uploads nor server-side encryption permit computing them locally.
/// R2 requires the explicit payload hash, so every operation signs x-amz-content-sha256.
pub struct S3ObjectClient {
    config: S3ClientConfig,
    endpoint: Uri,
    signer: SigV4Signer,
    io: Arc<ObjectIo>,
    clock: Arc<dyn compat::Clock>,
    sleeper: Arc<dyn Fn(u64) -> ThrottleSleep + Send + Sync>,
    closed: CancellationToken,
    active_exchanges: AtomicUsize,
}

struct ActiveExchange<'a>(&'a AtomicUsize);

impl Drop for ActiveExchange<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl fmt::Debug for S3ObjectClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3ObjectClient")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl S3ObjectClient {
    pub const EXACT_READ_INITIAL_CLAMP: usize = 1024 * 1024;
    /// Bounds a hostile endpoint while leaving room above ordinary content and asset sizes.
    pub const DEFAULT_MAX_RESPONSE_BYTES: i64 = 64 * 1024 * 1024;
    /// A PUT-able asset must remain GET-able during hydration, even with a raised asset limit.
    pub const RESPONSE_HEADROOM_BYTES: i64 = 1024 * 1024;
    /// Boot waits on GET, so throttled retries are deliberately few and finite.
    pub const THROTTLE_MAX_RETRIES: usize = 3;
    /// A process-wide hook proves that local-only boot constructs no network clients.
    pub const CONSTRUCTIONS: &'static AtomicUsize = &CONSTRUCTIONS;

    pub fn new(config: S3ClientConfig, io: Arc<ObjectIo>) -> Result<Self, ClientError> {
        Self::with_clock_and_sleeper(
            config,
            io,
            Arc::new(compat::SystemClock),
            Arc::new(|millis| Box::pin(tokio::time::sleep(Duration::from_millis(millis)))),
        )
    }

    /// Injectable sleep makes retry counts and jitter windows observable without wall-clock waits.
    pub fn with_clock_and_sleeper(
        config: S3ClientConfig,
        io: Arc<ObjectIo>,
        clock: Arc<dyn compat::Clock>,
        sleeper: Arc<dyn Fn(u64) -> ThrottleSleep + Send + Sync>,
    ) -> Result<Self, ClientError> {
        let endpoint: Uri = config
            .endpoint
            .parse()
            .map_err(|e: http::uri::InvalidUri| ClientError::Protocol(e.to_string()))?;
        if endpoint.host().is_none() || !matches!(endpoint.scheme_str(), Some("http" | "https")) {
            return Err(ClientError::Protocol(
                "object URL must use http or https and have a host".into(),
            ));
        }
        crate::object_io::uri_port(&endpoint)?;
        let signer = SigV4Signer::new(
            config.access_key_id.to_string(),
            config.secret_access_key.to_string(),
            config.region.clone(),
            "s3".into(),
        );
        Self::CONSTRUCTIONS.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            config,
            endpoint,
            signer,
            io,
            clock,
            sleeper,
            closed: CancellationToken::new(),
            active_exchanges: AtomicUsize::new(0),
        })
    }

    pub fn signed_request(
        &self,
        method: Method,
        key: Option<&str>,
        options: SigningOptions<'_>,
    ) -> Result<SignedRequest, ClientError> {
        let endpoint_host = self
            .endpoint
            .host()
            .ok_or_else(|| ClientError::Protocol("object URL has no host".into()))?;
        let host = match self.config.addressing {
            S3Addressing::PathStyle => endpoint_host.to_owned(),
            S3Addressing::VirtualHost => format!("{}.{endpoint_host}", self.config.bucket),
        };
        if host.contains('@') {
            return Err(ClientError::Protocol(
                "object request host must not contain userinfo".into(),
            ));
        }
        let protocol = self
            .endpoint
            .scheme_str()
            .ok_or_else(|| ClientError::Protocol("object URL has no scheme".into()))?;
        let default_port = if protocol == "https" { 443 } else { 80 };
        let port = crate::object_io::uri_port(&self.endpoint)?;
        let mut path = String::new();
        if self.config.addressing == S3Addressing::PathStyle {
            path.push('/');
            path.push_str(&self.config.bucket);
        }
        if let Some(key) = key {
            path.push_str(&SigV4Signer::uri_encode_path(key));
        }
        if path.is_empty() {
            path.push('/');
        }
        let now = self.clock.now().to_offset(time::UtcOffset::UTC);
        let amz_date = format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let payload_hash = options.payload_hash_override.map_or_else(
            || SigV4Signer::sha256_hex(options.body.unwrap_or_default()),
            str::to_owned,
        );
        // Keep insertion order through signing, including exact-name overrides.
        let mut headers = IndexMap::new();
        // Sign the exact host[:port] the wire carries, with the port only when it is not the scheme default.
        headers.insert(
            "Host".to_owned(),
            if port == default_port {
                host.clone()
            } else {
                format!("{host}:{port}")
            },
        );
        headers.insert("x-amz-content-sha256".into(), payload_hash.clone());
        headers.insert("x-amz-date".into(), amz_date.clone());
        if let Some(content_type) = options.content_type {
            headers.insert("Content-Type".into(), content_type.into());
        }
        for &(name, value) in options.extra_headers {
            headers.insert(name.into(), value.into());
        }
        // Require the canonical spelling of managed headers so signing and transport agree.
        for name in headers.keys() {
            for managed in [
                "Content-Type",
                "Content-Length",
                "Transfer-Encoding",
                "Expect",
                "Host",
            ] {
                if name.eq_ignore_ascii_case(managed) && name != managed {
                    return Err(ClientError::Protocol(format!(
                        "header '{name}' must use the exact-case name '{managed}' when signing"
                    )));
                }
            }
        }
        let pairs: Vec<_> = headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let signed = self.signer.sign(
            method.as_str(),
            &path,
            options.query,
            &pairs,
            &payload_hash,
            &amz_date,
        );
        Ok(SignedRequest {
            method,
            protocol: protocol.into(),
            host,
            port,
            encoded_path: path,
            query: options
                .query
                .iter()
                .map(|&(k, v)| (k.into(), v.into()))
                .collect(),
            signed_headers: headers,
            authorization: Zeroizing::new(signed.authorization),
            body: options.body.map(Bytes::copy_from_slice),
            content_type: options.content_type.map(str::to_owned),
        })
    }

    fn bounds(&self, request_timeout_millis: Option<u64>) -> ObjectTimeouts {
        ObjectTimeouts {
            connect: Duration::from_millis(self.config.connect_timeout_millis),
            request: Duration::from_millis(
                request_timeout_millis.unwrap_or(self.config.request_timeout_millis),
            ),
            // A bundle raises only the whole-call bound; the default socket-gap bound stays fixed.
            socket_gap: Duration::from_millis(self.config.request_timeout_millis),
        }
    }

    async fn send<B, F, Fut, T>(
        &self,
        request: Request<B>,
        timeout: Option<u64>,
        consume: F,
    ) -> Result<T, ClientError>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
        F: FnOnce(Response<Incoming>) -> Fut,
        Fut: Future<Output = Result<T, ClientError>>,
    {
        self.active_exchanges.fetch_add(1, Ordering::SeqCst);
        let _exchange = ActiveExchange(&self.active_exchanges);
        let mut cancelled = pin!(self.closed.cancelled());
        let mut send = pin!(self.io.send(request, self.bounds(timeout), consume));
        // Closing drops the connection future too. The shared runtime belongs to the transport owner,
        // which shuts it down after all poll and bundle users have stopped.
        poll_fn(|cx| {
            if cancelled.as_mut().poll(cx).is_ready() {
                Poll::Ready(Err(ClientError::Cancelled))
            } else {
                send.as_mut().poll(cx)
            }
        })
        .await
    }

    fn byte_request(
        &self,
        method: Method,
        key: Option<&str>,
        options: SigningOptions<'_>,
    ) -> Result<Request<Full<Bytes>>, ClientError> {
        let mut signed = self.signed_request(method, key, options)?;
        let body = signed.body.take().unwrap_or_default();
        let length = body.len();
        let mut request = signed.request(Full::new(body))?;
        if matches!(request.method(), &Method::PUT | &Method::DELETE) {
            // Frame PUT and DELETE with the actual body length, even at zero. Keep it unsigned.
            request
                .headers_mut()
                .insert(http::header::CONTENT_LENGTH, length.into());
        }
        Ok(request)
    }

    /// The unparsed ListObjectsV2 body, the seam `s3-smoke` uses to record raw goldens.
    pub async fn list_raw(
        &self,
        prefix: &str,
        continuation_token: Option<&str>,
        max_keys: Option<i32>,
    ) -> Result<String, ClientError> {
        let max_keys_text = max_keys.map(|v| v.to_string());
        let mut query = vec![("list-type", "2"), ("encoding-type", "url")];
        if !prefix.is_empty() {
            query.push(("prefix", prefix));
        }
        if let Some(token) = continuation_token {
            query.push(("continuation-token", token));
        }
        if let Some(max_keys) = &max_keys_text {
            query.push(("max-keys", max_keys));
        }
        let request = self.byte_request(
            Method::GET,
            None,
            SigningOptions {
                query: &query,
                ..SigningOptions::default()
            },
        )?;
        self.send(request, None, |response| async move {
            if !response.status().is_success() {
                return Err(unexpected("LIST", prefix, response).await?);
            }
            // S3/R2 LIST XML is UTF-8 irrespective of the declared response charset.
            Ok(compat::decode_to_string(
                &read_body(response, "LIST", prefix, self.config.max_response_bytes).await?,
            ))
        })
        .await
    }

    #[must_use]
    pub fn is_closed_for_test(&self) -> bool {
        self.closed.is_cancelled()
    }

    /// Whether this client has an in-flight ObjectIo exchange, including one draining after close.
    #[must_use]
    pub fn transport_active_for_test(&self) -> bool {
        self.active_exchanges.load(Ordering::SeqCst) != 0
    }

    /// The first allocation is bounded because a sender's declared length is only a claim.
    /// Most pages and assets fit in one allocation; larger bodies grow only as bytes arrive,
    /// without an accumulator-to-array copy that would double peak memory during hydration.
    pub fn exact_read_initial_capacity(declared: usize) -> usize {
        declared.min(Self::EXACT_READ_INITIAL_CLAMP)
    }

    pub fn derive_max_response_bytes(max_asset_bytes: i64) -> i64 {
        // Saturation prevents a near-i64::MAX asset limit from wrapping and collapsing the response cap.
        Self::DEFAULT_MAX_RESPONSE_BYTES
            .max(max_asset_bytes.saturating_add(Self::RESPONSE_HEADROOM_BYTES))
    }

    /// A clean EOF must not confirm corrupt mirror bytes under an otherwise valid ETag.
    pub async fn read_declared_body<B>(
        body: B,
        declared: usize,
        op: &'static str,
        target: &str,
        cap: i64,
    ) -> Result<Vec<u8>, ClientError>
    where
        B: Body<Data = Bytes, Error = ClientError> + Unpin,
    {
        read_buffered(body, Some(declared), op, target, cap).await
    }
}

impl ObjectStoreClient for S3ObjectClient {
    fn head<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
        Box::pin(async move {
            let request = self.byte_request(Method::HEAD, Some(key), SigningOptions::default())?;
            self.send(request, None, |response| async move {
                if response.status().is_success() {
                    let etag = etag_of(&response, "HEAD")?;
                    // Size is load-bearing, so a response without Content-Length refuses rather than
                    // reporting a zero-size object.
                    let size = declared_length(&response).ok_or_else(|| {
                        ClientError::ObjectStore(ObjectStoreException::new(format!(
                            "HEAD '{key}' returned no Content-Length"
                        )))
                    })?;
                    Ok(Some(ObjectStat { etag, size }))
                } else if response.status() == 404 {
                    Ok(None)
                } else {
                    Err(unexpected("HEAD", key, response).await?)
                }
            })
            .await
        })
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        max_bytes: Option<i64>,
    ) -> ObjectFuture<'a, Option<FetchedObject>> {
        Box::pin(async move {
            // GET is idempotent, and only 503/429 justify backoff. Retrying a 403 or 500 merely
            // delays discovery of a misconfiguration. Each attempt includes its own request deadline:
            // four 30-second attempts plus at most 2.1 seconds of sleeps at the default bounds.
            let mut attempt = 0;
            loop {
                let request =
                    self.byte_request(Method::GET, Some(key), SigningOptions::default())?;
                let result = self
                    .send(request, None, |response| async move {
                        if response.status().is_success() {
                            let etag = etag_of(&response, "GET");
                            let bytes = read_body(
                                response,
                                "GET",
                                key,
                                max_bytes.unwrap_or(self.config.max_response_bytes),
                            )
                            .await?;
                            let etag = etag?;
                            Ok(Ok(Some(FetchedObject { bytes, etag })))
                        } else if response.status() == 404 {
                            Ok(Ok(None))
                        } else if matches!(response.status().as_u16(), 429 | 503)
                            && attempt < Self::THROTTLE_MAX_RETRIES
                        {
                            // S3 signals SlowDown with 503 and some providers use 429; the status alone
                            // decides, without sniffing the error XML.
                            // Drop the response and connection before sleeping; no error-body buffering is needed.
                            let reason = response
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
                                    |reason| {
                                        String::from_utf8_lossy(reason.as_bytes()).into_owned()
                                    },
                                );
                            Ok(Err((response.status(), reason)))
                        } else {
                            // Exhausted retries land here too: the last throttled response surfaces with its own detail.
                            Err(unexpected("GET", key, response).await?)
                        }
                    })
                    .await?;
                match result {
                    Ok(value) => return Ok(value),
                    Err((status, reason)) => {
                        let delay_millis = throttle_delay_millis(attempt)?;
                        tracing::debug!(
                            "GET '{key}' throttled ({} {reason}); retry {}/{} in {delay_millis}ms",
                            status.as_u16(),
                            attempt + 1,
                            Self::THROTTLE_MAX_RETRIES
                        );
                        (self.sleeper)(delay_millis).await;
                        attempt += 1;
                    }
                }
            }
        })
    }

    fn get_to_file<'a>(
        &'a self,
        key: &'a str,
        target: &'a Path,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, bool> {
        Box::pin(async move {
            let request = self.byte_request(Method::GET, Some(key), SigningOptions::default())?;
            self.send(request, request_timeout_millis, |response| async move {
                if response.status() == 404 {
                    return Ok(false);
                }
                if !response.status().is_success() {
                    return Err(unexpected("GET", key, response).await?);
                }
                let declared = declared_length(&response);
                let body = response.into_body().map_err(ClientError::from);
                stream_download(body, key, target, declared, close_file).await
            })
            .await
        })
    }

    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
        condition: PutCondition,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        Box::pin(async move {
            let header;
            let extra_headers = match &condition {
                PutCondition::None => &[][..],
                PutCondition::IfMatch { etag } => {
                    header = [("If-Match", etag.as_str())];
                    &header
                }
                PutCondition::IfAbsent => {
                    header = [("If-None-Match", "*")];
                    &header
                }
            };
            let request = self.byte_request(
                Method::PUT,
                Some(key),
                SigningOptions {
                    body: Some(bytes),
                    content_type,
                    extra_headers,
                    ..SigningOptions::default()
                },
            )?;
            self.send(request, request_timeout_millis, |response| async move {
                if response.status().is_success() {
                    Ok(PutOutcome::Stored(Stored {
                        etag: etag_of(&response, "PUT")?,
                    }))
                } else if condition != PutCondition::None
                    && matches!(response.status().as_u16(), 409 | 412)
                {
                    Ok(PutOutcome::PreconditionFailed {
                        status: i32::from(response.status().as_u16()),
                    })
                } else {
                    Err(unexpected("PUT", key, response).await?)
                }
            })
            .await
        })
    }

    fn put_from_file<'a>(
        &'a self,
        key: &'a str,
        source: &'a Path,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        Box::pin(async move {
            // Hash and upload in chunks, so shipping full history cannot exhaust memory.
            let hash = SigV4Signer::sha256_hex_of_file(source).map_err(ClientError::Transport)?;
            let signed = self.signed_request(
                Method::PUT,
                Some(key),
                SigningOptions {
                    content_type,
                    payload_hash_override: Some(&hash),
                    ..SigningOptions::default()
                },
            )?;
            let length = std::fs::metadata(source)
                .map_err(ClientError::Transport)?
                .len();
            let body = FileBody {
                file: File::open(source).map_err(ClientError::Transport)?,
                remaining: length,
            };
            let request = signed.request(body)?;
            self.send(request, request_timeout_millis, |response| async move {
                if response.status().is_success() {
                    Ok(PutOutcome::Stored(Stored {
                        etag: etag_of(&response, "PUT")?,
                    }))
                } else {
                    Err(unexpected("PUT", key, response).await?)
                }
            })
            .await
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()> {
        Box::pin(async move {
            let request =
                self.byte_request(Method::DELETE, Some(key), SigningOptions::default())?;
            self.send(request, None, |response| async move {
                // 204 is the norm; a 404 stays success because DELETE is idempotent, as in S3.
                if response.status().is_success() || response.status() == 404 {
                    Ok(())
                } else {
                    Err(unexpected("DELETE", key, response).await?)
                }
            })
            .await
        })
    }

    fn list<'a>(
        &'a self,
        prefix: &'a str,
        continuation_token: Option<&'a str>,
        max_keys: Option<i32>,
    ) -> ObjectFuture<'a, Listing> {
        Box::pin(async move {
            Ok(ListResponseParser::parse(
                &self.list_raw(prefix, continuation_token, max_keys).await?,
            )?)
        })
    }

    fn close(&self) {
        self.closed.cancel();
    }

    fn transport_state_for_test(&self) -> Option<(bool, bool)> {
        Some((self.is_closed_for_test(), !self.transport_active_for_test()))
    }
}

struct FileBody {
    file: File,
    remaining: u64,
}

impl Body for FileBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let mut buffer = vec![0; READ_CHUNK];
        loop {
            match self.file.read(&mut buffer) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Poll::Ready(Some(Err(e))),
                Ok(0) => return Poll::Ready(None),
                Ok(read) => {
                    buffer.truncate(read);
                    self.remaining = self.remaining.saturating_sub(read as u64);
                    return Poll::Ready(Some(Ok(Frame::data(Bytes::from(buffer)))));
                }
            }
        }
    }
    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

fn etag_of<B>(response: &Response<B>, method: &str) -> Result<String, ClientError> {
    response
        .headers()
        .get(http::header::ETAG)
        .map(|h| compat::decode_to_string(h.as_bytes()))
        .ok_or_else(|| {
            ClientError::ObjectStore(ObjectStoreException::new(format!(
                "{method} returned no ETag"
            )))
        })
}

fn declared_length<B>(response: &Response<B>) -> Option<i64> {
    // Declared lengths accept a leading plus and BMP decimal digits.
    response
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .and_then(|h| compat::to_long_or_null(&compat::decode_to_string(h.as_bytes())))
}

async fn stream_download(
    mut body: impl Body<Data = Bytes, Error = ClientError> + Unpin,
    key: &str,
    target: &Path,
    declared: Option<i64>,
    close: impl FnOnce(File) -> io::Result<()>,
) -> Result<bool, ClientError> {
    // Files stay on the calling OS thread inside ObjectIo::run, never the HTTP runtime pool.
    // Stream uncapped: a recovery bundle can exceed the replacement host's available heap.
    let mut out = File::create(target).map_err(ClientError::Transport)?;
    let mut written = 0u64;
    let transfer = async {
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame?.into_data() {
                for chunk in data.chunks(READ_CHUNK) {
                    out.write_all(chunk).map_err(ClientError::Transport)?;
                }
                written = written.saturating_add(data.len() as u64);
            }
        }
        out.flush().map_err(ClientError::Transport)
    }
    .await;
    let closed = close(out).map_err(ClientError::Transport);
    transfer.and(closed)?;
    // Refuse a corrupt recovery download here rather than reporting unrelated Git corruption later.
    if let Some(declared) = declared
        && i128::from(written) != i128::from(declared)
    {
        return Err(ClientError::ObjectStore(ObjectStoreException::new(
            format!("GET '{key}' truncated: wrote {written} bytes of a declared {declared}"),
        )));
    }
    Ok(true)
}

/// Content correctness matters for GET and LIST, so a body over `cap` refuses rather than truncates.
/// The cap is per call, so the app-owned bundle GET can pass an effectively unbounded value.
async fn read_body(
    response: Response<Incoming>,
    op: &'static str,
    target: &str,
    cap: i64,
) -> Result<Vec<u8>, ClientError> {
    // Only lengths within the cap and i32 range use declared-size buffering.
    let declared =
        declared_length(&response).filter(|&v| (0..=cap.min(i64::from(i32::MAX))).contains(&v));
    let body = response.into_body().map_err(ClientError::from);
    if let Some(declared) = declared {
        S3ObjectClient::read_declared_body(body, declared as usize, op, target, cap).await
    } else {
        read_buffered(body, None, op, target, cap).await
    }
}

async fn read_buffered<B>(
    mut body: B,
    declared: Option<usize>,
    op: &'static str,
    target: &str,
    cap: i64,
) -> Result<Vec<u8>, ClientError>
where
    B: Body<Data = Bytes, Error = ClientError> + Unpin,
{
    let mut out =
        Vec::with_capacity(declared.map_or(0, S3ObjectClient::exact_read_initial_capacity));
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame?.into_data() else {
            continue;
        };
        if out.len() as i128 + data.len() as i128 > i128::from(cap) {
            return Err(body_cap(op, target, cap));
        }
        // A frame can straddle the clamp. Fill the initial allocation before granting the
        // declared allocation, independent of how the network partitions the body into frames.
        let mut rest = data.as_ref();
        while !rest.is_empty() {
            let take = if let Some(declared) = declared.filter(|&n| out.len() < n) {
                if out.len() == out.capacity() {
                    out.reserve_exact(declared - out.len());
                }
                rest.len().min(out.capacity() - out.len())
            } else {
                rest.len()
            };
            out.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
        }
    }
    if let Some(declared) = declared
        && out.len() < declared
    {
        return Err(ClientError::ObjectStore(ObjectStoreException::new(
            format!(
                "{op} '{target}' truncated: read {} bytes of a declared {declared}",
                out.len()
            ),
        )));
    }
    if out.len() as i128 > i128::from(cap) {
        return Err(body_cap(op, target, cap));
    }
    Ok(out)
}

fn body_cap(op: &str, target: &str, cap: i64) -> ClientError {
    // Name the key and the operator knob: the cap only guarantees that an asset Plainbase can PUT is
    // GET-able, and the bucket can legally hold larger objects.
    ClientError::ObjectStore(ObjectStoreException::new(format!(
        "{op} '{target}' response body exceeds the {cap}-byte cap - raise PLAINBASE_MAX_ASSET_BYTES if this is a legitimate large object, else check for a hostile or misconfigured endpoint"
    )))
}

async fn unexpected(
    op: &'static str,
    target: &str,
    response: Response<Incoming>,
) -> Result<ClientError, ClientError> {
    let (parts, mut body) = response.into_parts();
    let mut bytes = Vec::new();
    while bytes.len() < ERROR_DETAIL_CAP {
        let Some(frame) = body.frame().await else {
            break;
        };
        if let Ok(data) = frame?.into_data() {
            let take = data.len().min(ERROR_DETAIL_CAP - bytes.len());
            bytes.extend_from_slice(&data[..take]);
        }
    }
    // Drop the unread remainder. Diagnostic bodies are truncated, whereas content bodies refuse.
    // A cap ending mid-codepoint must not append a spurious replacement character to an operator message.
    let text = compat::decode_to_string(&bytes[..complete_utf8_end(&bytes)]);
    // Limit operator text to 500 UTF-16 units and replace a trailing split surrogate with '?'.
    let detail: String = char::decode_utf16(text.encode_utf16().take(500))
        .map(|c| c.unwrap_or('?'))
        .collect();
    Ok(ClientError::status(
        op,
        target.into(),
        &Response::from_parts(parts, ()),
        detail,
    ))
}

fn complete_utf8_end(bytes: &[u8]) -> usize {
    let end = bytes.len();
    if end == 0 || bytes[end - 1] & 0x80 == 0 {
        return end;
    }
    let mut k = 0;
    while k < 3 && k < end && bytes[end - 1 - k] & 0xc0 == 0x80 {
        k += 1;
    }
    let Some(lead_index) = end.checked_sub(1 + k) else {
        return end;
    };
    let lead = bytes[lead_index];
    let need = if lead & 0xe0 == 0xc0 {
        2
    } else if lead & 0xf0 == 0xe0 {
        3
    } else if lead & 0xf8 == 0xf0 {
        4
    } else {
        return end;
    };
    if k + 1 < need { lead_index } else { end }
}

fn throttle_delay_millis(attempt: usize) -> Result<u64, ClientError> {
    // Jitter of up to half the delay keeps a 64-way hydrate wave from re-colliding in lockstep.
    let delay = 200u64 << attempt;
    // Retry spreading is scheduling, not secrecy; read OS bytes without constructing an entropy source.
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|e| ClientError::Transport(io::Error::other(e)))?;
    Ok(delay + u64::from_ne_bytes(bytes) % (delay / 2 + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object_io::test_server::{WireRequest, WireServer};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::Mutex;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    #[derive(Debug)]
    struct FixedClock;
    impl compat::Clock for FixedClock {
        fn now(&self) -> time::OffsetDateTime {
            time::OffsetDateTime::from_unix_timestamp(1_783_252_800).unwrap()
        }
    }

    fn config(peer: &WireServer) -> S3ClientConfig {
        S3ClientConfig::new(
            peer.url(""),
            "auto".into(),
            "scratch".into(),
            "AKIDTEST".into(),
            "SECRETTEST".into(),
        )
    }

    fn client(config: S3ClientConfig, io: &Arc<ObjectIo>) -> S3ObjectClient {
        S3ObjectClient::with_clock_and_sleeper(
            config,
            io.clone(),
            Arc::new(FixedClock),
            Arc::new(|_| Box::pin(async {})),
        )
        .unwrap()
    }

    fn transport() -> Arc<ObjectIo> {
        Arc::new(ObjectIo::new().unwrap())
    }

    #[test]
    fn an_out_of_range_endpoint_port_is_a_typed_construction_error() {
        let io = transport();
        for endpoint in [
            "https://127.0.0.1:99999",
            "http://127.0.0.1:65536",
            "https://[::1]:99999",
            "http://127.0.0.1:-1",
        ] {
            let config = S3ClientConfig::new(
                endpoint.into(),
                "auto".into(),
                "scratch".into(),
                "AKID".into(),
                "SECRET".into(),
            );
            let error = S3ObjectClient::new(config, io.clone())
                .map(|_| ())
                .unwrap_err();
            assert!(matches!(error, ClientError::Protocol(_)));
            let port = endpoint.rsplit(':').next().unwrap();
            assert_eq!(
                error.to_string(),
                format!("Port must be between 0 and 65535, or 0 if not set. Provided: {port}")
            );
        }
    }

    #[test]
    fn out_of_range_redirect_ports_fail_once_without_backoff() {
        let peer = WireServer::start(|_| {
            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:99999/x\r\nContent-Length: 0\r\n\r\n"
                .to_vec()
        });
        let io = transport();
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let client = throttle_client(config(&peer), &io, &sleeps);
        let error = io.run(client.get("key", None)).unwrap_err();
        assert!(matches!(error, ClientError::UrlParser { .. }), "{error:?}");
        assert_eq!(
            error.to_string(),
            "Fail to parse url: http://127.0.0.1:99999/x"
        );
        assert_eq!(
            std::error::Error::source(&error).unwrap().to_string(),
            "Port must be between 0 and 65535, or 0 if not set. Provided: 99999"
        );
        assert_eq!(peer.requests.lock().unwrap().len(), 1);
        assert!(sleeps.lock().unwrap().is_empty());
    }

    #[test]
    fn non_numeric_endpoint_ports_are_refused_before_transport() {
        let io = transport();
        for endpoint in [
            "http://h:abc",
            "http://h:8a",
            "http://h:1:2",
            "http://h:999999999999999999999999",
        ] {
            let config = S3ClientConfig::new(
                endpoint.into(),
                "auto".into(),
                "scratch".into(),
                "AKID".into(),
                "SECRET".into(),
            );
            assert!(
                matches!(
                    S3ObjectClient::new(config, io.clone()),
                    Err(ClientError::Protocol(_))
                ),
                "{endpoint}"
            );
        }
    }

    #[test]
    fn endpoint_ports_accept_bounds_userinfo_and_ipv6_without_a_port() {
        let io = transport();
        for (endpoint, port, host) in [
            ("http://127.0.0.1:0", 80, "127.0.0.1"),
            ("https://127.0.0.1:0", 443, "127.0.0.1"),
            ("https://127.0.0.1:65535", 65535, "127.0.0.1:65535"),
            ("https://user:password@example.com", 443, "example.com"),
            ("https://[::1]", 443, "[::1]"),
            ("http://[::1]:65535", 65535, "[::1]:65535"),
            ("http://127.0.0.1:00000080", 80, "127.0.0.1"),
            ("http://127.0.0.1:+80", 80, "127.0.0.1"),
            ("https://127.0.0.1:-0", 443, "127.0.0.1"),
            ("https://127.0.0.1:", 443, "127.0.0.1"),
        ] {
            let config = S3ClientConfig::new(
                endpoint.into(),
                "auto".into(),
                "scratch".into(),
                "AKID".into(),
                "SECRET".into(),
            );
            let client = S3ObjectClient::new(config, io.clone()).unwrap();
            let signed = client
                .signed_request(Method::GET, None, SigningOptions::default())
                .unwrap();
            assert_eq!(signed.port, port, "{endpoint}");
            assert_eq!(signed.signed_headers["Host"], host, "{endpoint}");
            let request = signed.request(Full::new(Bytes::new())).unwrap();
            assert_eq!(request.uri().port_u16(), Some(port), "{endpoint}");
            assert_eq!(request.headers()[http::header::HOST], host, "{endpoint}");
        }
    }

    fn throttle_client(
        config: S3ClientConfig,
        io: &Arc<ObjectIo>,
        sleeps: &Arc<Mutex<Vec<u64>>>,
    ) -> S3ObjectClient {
        let sleeps = sleeps.clone();
        S3ObjectClient::with_clock_and_sleeper(
            config,
            io.clone(),
            Arc::new(FixedClock),
            Arc::new(move |delay| {
                sleeps.lock().unwrap().push(delay);
                Box::pin(async {})
            }),
        )
        .unwrap()
    }

    fn bounded<F: Future>(io: &ObjectIo, future: F) -> F::Output {
        let token = CancellationToken::new();
        let (done, wait) = mpsc::channel();
        thread::scope(|scope| {
            let token = &token;
            scope.spawn(move || {
                if wait.recv_timeout(Duration::from_secs(30)).is_err() {
                    token.cancel();
                }
            });
            let result = io.run_cancellable(token, future);
            let _ = done.send(());
            result.expect("operation must finish before the watchdog cancels it")
        })
    }

    #[derive(Debug, Clone, Copy)]
    enum StallPoint {
        Upload,
        Response,
    }

    // The ordinary wire server consumes the whole upload before invoking its handler. This peer
    // can stop at the headers and observes EOF or reset after the client drops its connection.
    #[derive(Debug)]
    struct StalledPeer {
        port: u16,
        requests: Arc<Mutex<Vec<WireRequest>>>,
        ready: mpsc::Receiver<()>,
        release: mpsc::Sender<()>,
        closed: mpsc::Receiver<usize>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl StalledPeer {
        fn start(point: StallPoint) -> Self {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            listener.set_nonblocking(true).unwrap();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded = requests.clone();
            let (ready, waiting) = mpsc::channel();
            let (release, released) = mpsc::channel();
            let (closed, closing) = mpsc::channel();
            let worker = thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "client must connect");
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("test listener: {e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(20)))
                    .unwrap();
                // Read exactly the headers so an upload stall cannot accidentally drain body bytes.
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    bytes.push(byte[0]);
                    assert!(bytes.len() <= 64 * 1024);
                }
                let text = std::str::from_utf8(&bytes).unwrap();
                let mut lines = text.split("\r\n");
                let mut start = lines.next().unwrap().split(' ');
                let mut request = WireRequest {
                    method: start.next().unwrap().into(),
                    target: start.next().unwrap().into(),
                    headers: lines
                        .filter_map(|s| s.split_once(':'))
                        .map(|(k, v)| (k.into(), v.trim_ascii().into()))
                        .collect(),
                    body: Vec::new(),
                };
                if matches!(point, StallPoint::Response) {
                    let length = request
                        .header("content-length")
                        .unwrap_or("0")
                        .parse()
                        .unwrap();
                    request.body.resize(length, 0);
                    stream.read_exact(&mut request.body).unwrap();
                }
                recorded.lock().unwrap().push(request);
                if ready.send(()).is_err() {
                    return;
                }
                if matches!(point, StallPoint::Upload) {
                    let _ = released.recv_timeout(Duration::from_secs(20));
                }
                let mut unread = 0;
                let mut buffer = [0; 64 * 1024];
                loop {
                    match stream.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => unread += n,
                        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => break,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => panic!("client must close its socket: {e}"),
                    }
                }
                let _ = closed.send(unread);
            });
            Self {
                port,
                requests,
                ready: waiting,
                release,
                closed: closing,
                worker: Some(worker),
            }
        }

        fn config(&self) -> S3ClientConfig {
            S3ClientConfig::new(
                format!("http://localhost:{}", self.port),
                "auto".into(),
                "scratch".into(),
                "AKIDTEST".into(),
                "SECRETTEST".into(),
            )
        }
    }

    impl Drop for StalledPeer {
        fn drop(&mut self) {
            let _ = self.release.send(());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut bytes = format!(
            "HTTP/1.1 {status} {}\r\n",
            http::StatusCode::from_u16(status)
                .unwrap()
                .canonical_reason()
                .unwrap_or("")
        )
        .into_bytes();
        for (name, value) in headers {
            bytes.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
        }
        if !headers.iter().any(|(k, _)| {
            k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding")
        }) {
            bytes.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
        }
        bytes.extend_from_slice(b"\r\n");
        bytes.extend_from_slice(body);
        bytes
    }

    fn verify_signature(request: &WireRequest) {
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((&request.target, ""));
        let query: Vec<_> = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (k, v) = pair.split_once('=').unwrap();
                (
                    crate::S3WireKey::decode(k).unwrap(),
                    crate::S3WireKey::decode(v).unwrap(),
                )
            })
            .collect();
        let query: Vec<_> = query
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let authorization = request.header("authorization").unwrap();
        let names = authorization
            .split_once("SignedHeaders=")
            .unwrap()
            .1
            .split_once(',')
            .unwrap()
            .0;
        let headers: Vec<_> = names
            .split(';')
            .map(|name| {
                // The collapsed header view alone would hide duplicate signed headers and a real provider 403.
                assert_eq!(
                    request
                        .headers
                        .iter()
                        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
                        .count(),
                    1,
                    "{name}"
                );
                (name, request.header(name).unwrap())
            })
            .collect();
        assert_eq!(
            authorization,
            SigV4Signer::new(
                "AKIDTEST".into(),
                "SECRETTEST".into(),
                "auto".into(),
                "s3".into()
            )
            .sign(
                &request.method,
                path,
                &query,
                &headers,
                request.header("x-amz-content-sha256").unwrap(),
                request.header("x-amz-date").unwrap()
            )
            .authorization
        );
    }

    fn verify_signed(request: &SignedRequest) {
        let query: Vec<_> = request
            .query
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let headers: Vec<_> = request
            .signed_headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            request.authorization.as_str(),
            SigV4Signer::new(
                "AKIDTEST".into(),
                "SECRETTEST".into(),
                "auto".into(),
                "s3".into()
            )
            .sign(
                request.method.as_str(),
                &request.encoded_path,
                &query,
                &headers,
                &request.signed_headers["x-amz-content-sha256"],
                &request.signed_headers["x-amz-date"]
            )
            .authorization
        );
    }

    #[test]
    fn exact_duplicate_header_names_keep_the_last_value_before_signing() {
        let io = transport();
        let client = client(
            S3ClientConfig::new(
                "https://s3.example.test:9443".into(),
                "auto".into(),
                "scratch".into(),
                "AKIDTEST".into(),
                "SECRETTEST".into(),
            ),
            &io,
        );
        let extra: Vec<_> = include_str!("../tests/fixtures/s3-client/duplicate-headers.tsv")
            .lines()
            .map(|row| row.split_once('\t').unwrap())
            .collect();
        assert_eq!(extra.len(), 6);
        let signed = client
            .signed_request(
                Method::PUT,
                Some("dir/sp ace & ガ.md"),
                SigningOptions {
                    body: Some(b"# created\n"),
                    content_type: Some("text/markdown;charset=UTF-8"),
                    extra_headers: &extra,
                    ..SigningOptions::default()
                },
            )
            .unwrap();
        assert_eq!(signed.signed_headers.len(), 5);
        assert_eq!(signed.signed_headers["Content-Type"], "text/plain");
        assert_eq!(signed.signed_headers["X-Trace"], "last");
        assert_eq!(
            signed.authorization.as_str(),
            include_str!("../tests/fixtures/s3-client/duplicate-authorization.txt").trim_end()
        );
    }

    #[test]
    fn signed_request_authorization_matches_the_golden_value() {
        let io = transport();
        let client = client(
            S3ClientConfig::new(
                "https://s3.example.test:9443".into(),
                "auto".into(),
                "scratch".into(),
                "AKIDTEST".into(),
                "SECRETTEST".into(),
            ),
            &io,
        );
        let signed = client
            .signed_request(
                Method::PUT,
                Some("dir/sp ace & ガ.md"),
                SigningOptions {
                    body: Some(b"# created\n"),
                    content_type: Some("text/markdown;charset=UTF-8"),
                    extra_headers: &[("If-None-Match", "*")],
                    ..SigningOptions::default()
                },
            )
            .unwrap();
        let expected = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-client/authorization.txt"
        ));
        assert_eq!(
            signed.authorization.as_str(),
            expected.strip_suffix('\n').unwrap()
        );
    }

    #[test]
    fn get_path_style_url_with_an_encoded_key_signed_wire_bytes_bytes_etag_through() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"abc123\"")], b"hello"));
        let io = transport();
        let client = client(config(&peer), &io);
        let fetched = io
            .run(client.get("dir/sp ace & ガ.md", None))
            .unwrap()
            .unwrap();
        assert_eq!(fetched.bytes, b"hello");
        assert_eq!(fetched.etag, "\"abc123\"");
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "GET");
        assert_eq!(request.header("content-length"), None);
        assert_eq!(request.target, "/scratch/dir/sp%20ace%20%26%20%E3%82%AC.md");
        assert_eq!(request.header("x-amz-date"), Some("20260705T120000Z"));
        assert_eq!(
            request.header("x-amz-content-sha256"),
            Some(SigV4Signer::sha256_hex(b"").as_str())
        );
        verify_signature(request);
    }

    #[test]
    fn get_and_head_map_404_to_null() {
        let peer = WireServer::start(|_| response(404, &[], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        assert!(io.run(client.get("absent.md", None)).unwrap().is_none());
        assert!(io.run(client.head("absent.md")).unwrap().is_none());
    }

    #[test]
    fn head_returns_the_etag_and_the_content_length_the_engine_reports() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"e1\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        assert_eq!(
            io.run(client.head("a.md")).unwrap(),
            Some(ObjectStat {
                etag: "\"e1\"".into(),
                size: 0
            })
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].header("content-length"), None);
        verify_signature(&requests[0]);
    }

    #[test]
    fn successful_object_responses_without_an_etag_fail_closed() {
        let peer = WireServer::start(|r| {
            response(200, &[], if r.method == "GET" { b"content" } else { b"" })
        });
        let io = transport();
        let client = client(config(&peer), &io);
        let error = io.run(client.get("missing-get-etag.md", None)).unwrap_err();
        assert!(matches!(error, ClientError::ObjectStore(_)));
        assert_eq!(error.to_string(), "GET returned no ETag");
        assert!(!error.is_definitive_pre_send());
        let error = io
            .run(client.put(
                "missing-put-etag.md",
                b"content",
                PutCondition::None,
                None,
                None,
            ))
            .unwrap_err();
        assert!(matches!(error, ClientError::ObjectStore(_)));
        assert_eq!(error.to_string(), "PUT returned no ETag");
        assert!(!error.is_definitive_pre_send());
    }

    #[test]
    fn empty_byte_puts_send_an_unsigned_zero_content_length() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"empty\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        for condition in [
            PutCondition::IfAbsent,
            PutCondition::IfMatch {
                etag: "\"old\"".into(),
            },
        ] {
            io.run(client.put("empty.md", b"", condition, None, None))
                .unwrap();
        }
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        for request in requests.iter() {
            assert_eq!(request.method, "PUT");
            assert_eq!(request.header("content-length"), Some("0"));
            assert!(
                !request
                    .header("authorization")
                    .unwrap()
                    .contains("content-length")
            );
            assert!(request.body.is_empty());
            verify_signature(request);
        }
    }

    #[test]
    fn empty_file_put_sends_an_unsigned_zero_content_length() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"empty\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        let source = tempfile::NamedTempFile::new().unwrap();
        io.run(client.put_from_file("empty.bundle", source.path(), None, None))
            .unwrap();
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "PUT");
        assert_eq!(request.header("content-length"), Some("0"));
        assert!(
            !request
                .header("authorization")
                .unwrap()
                .contains("content-length")
        );
        assert!(request.body.is_empty());
        verify_signature(request);
    }

    #[test]
    fn throttle_debug_log_preserves_the_wire_reason_and_falls_back_to_the_canonical_reason() {
        #[derive(Clone, Default)]
        struct Logs(Arc<Mutex<Vec<String>>>);
        impl tracing::Subscriber for Logs {
            fn register_callsite(
                &self,
                _: &'static tracing::Metadata<'static>,
            ) -> tracing::subscriber::Interest {
                // Thread-local subscribers must not cache another thread's interest globally.
                tracing::subscriber::Interest::sometimes()
            }
            fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
                *metadata.level() == tracing::Level::DEBUG
                    && metadata.target() == module_path!().trim_end_matches("::tests")
            }
            fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
            fn event(&self, event: &tracing::Event<'_>) {
                struct Message(String);
                impl tracing::field::Visit for Message {
                    fn record_debug(
                        &mut self,
                        field: &tracing::field::Field,
                        value: &dyn fmt::Debug,
                    ) {
                        if field.name() == "message" {
                            self.0 = format!("{value:?}");
                        }
                    }
                }
                let mut message = Message(String::new());
                event.record(&mut message);
                self.0.lock().unwrap().push(message.0);
            }
            fn enter(&self, _: &tracing::span::Id) {}
            fn exit(&self, _: &tracing::span::Id) {}
        }
        for reason in ["Slow Down", "Service Unavailable"] {
            let peer = WireServer::start(move |_| {
                format!("HTTP/1.1 503 {reason}\r\nContent-Length: 0\r\n\r\n").into_bytes()
            });
            let io = transport();
            let client = client(config(&peer), &io);
            let logs = Logs::default();
            // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
            let _interest_guard = tracing::Dispatch::new(logs.clone());
            tracing::subscriber::with_default(logs.clone(), || {
                assert!(io.run(client.get("throttled.md", None)).is_err());
            });
            assert_eq!(peer.requests.lock().unwrap().len(), 4);
            let messages = logs.0.lock().unwrap();
            assert_eq!(messages.len(), 3);
            for (attempt, message) in messages.iter().enumerate() {
                assert!(
                    message.starts_with(&format!(
                        "GET 'throttled.md' throttled (503 {reason}); retry {}/3 in ",
                        attempt + 1
                    )),
                    "{message}"
                );
            }
        }
    }

    #[test]
    fn b1_a_throttled_get_503_503_200_succeeds_after_two_bounded_backoffs() {
        let calls = AtomicUsize::new(0);
        let peer = WireServer::start(move |_| {
            if calls.fetch_add(1, Ordering::Relaxed) < 2 {
                response(503, &[], b"<Error><Code>SlowDown</Code></Error>")
            } else {
                response(200, &[("ETag", "\"s1\"")], b"slowed")
            }
        });
        let io = transport();
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let client = throttle_client(config(&peer), &io, &sleeps);
        assert_eq!(
            bounded(&io, client.get("throttled.md", None))
                .unwrap()
                .unwrap()
                .bytes,
            b"slowed"
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for request in requests.iter() {
            verify_signature(request);
            assert_eq!(request.target, "/scratch/throttled.md");
        }
        let sleeps = sleeps.lock().unwrap();
        assert_eq!(sleeps.len(), 2);
        assert!((200..=300).contains(&sleeps[0]));
        assert!((400..=600).contains(&sleeps[1]));
    }

    #[test]
    fn b2_a_persistently_throttled_get_exhausts_the_bound_and_throws_every_delay_and_the_total_bounded()
     {
        // The injected sleeper returns at once, so an unbounded-retry regression spins rather than
        // waits: the request count and the 30-second watchdog in `bounded` both observe it.
        let peer =
            WireServer::start(|_| response(503, &[], b"<Error><Code>SlowDown</Code></Error>"));
        let io = transport();
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let client = throttle_client(config(&peer), &io, &sleeps);
        let error = bounded(&io, client.get("always-throttled.md", None)).unwrap_err();
        assert!(
            matches!(error, ClientError::Status { status: 503, .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("503"));
        assert_eq!(
            peer.requests.lock().unwrap().len(),
            1 + S3ObjectClient::THROTTLE_MAX_RETRIES
        );
        let sleeps = sleeps.lock().unwrap();
        assert_eq!(sleeps.len(), S3ObjectClient::THROTTLE_MAX_RETRIES);
        assert!((200..=300).contains(&sleeps[0]));
        assert!((400..=600).contains(&sleeps[1]));
        assert!((800..=1200).contains(&sleeps[2]));
        assert!(sleeps.iter().sum::<u64>() <= 2100);
    }

    #[test]
    fn b3_a_non_throttle_5xx_does_not_retry_a_misconfiguration_must_surface_at_once_not_at_triple_the_latency()
     {
        let peer = WireServer::start(|_| response(500, &[], b"boom"));
        let io = transport();
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let client = throttle_client(config(&peer), &io, &sleeps);
        assert!(matches!(
            bounded(&io, client.get("broken.md", None)),
            Err(ClientError::Status { status: 500, .. })
        ));
        assert_eq!(peer.requests.lock().unwrap().len(), 1);
        assert!(sleeps.lock().unwrap().is_empty());
    }

    #[test]
    fn b4_a_429_retries_exactly_like_a_503() {
        let calls = AtomicUsize::new(0);
        let peer = WireServer::start(move |_| {
            if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                response(429, &[], b"too many")
            } else {
                response(200, &[("ETag", "\"s2\"")], b"after 429")
            }
        });
        let io = transport();
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let client = throttle_client(config(&peer), &io, &sleeps);
        assert_eq!(
            bounded(&io, client.get("rate-limited.md", None))
                .unwrap()
                .unwrap()
                .bytes,
            b"after 429"
        );
        assert_eq!(peer.requests.lock().unwrap().len(), 2);
        let sleeps = sleeps.lock().unwrap();
        assert_eq!(sleeps.len(), 1);
        assert!((200..=300).contains(&sleeps[0]));
    }

    #[test]
    fn a_get_timeout_is_ambiguous_closes_the_connection_and_never_retries() {
        let peer = StalledPeer::start(StallPoint::Response);
        let io = transport();
        let mut config = peer.config();
        config.request_timeout_millis = 5000;
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let client = throttle_client(config, &io, &sleeps);
        let error = bounded(&io, client.get("stalled.md", None)).unwrap_err();
        assert!(
            matches!(error, ClientError::Timeout(crate::Phase::Exchange)),
            "{error:?}"
        );
        assert!(!error.is_definitive_pre_send());
        assert!(sleeps.lock().unwrap().is_empty());
        peer.ready.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(
            peer.closed.recv_timeout(Duration::from_secs(20)).unwrap(),
            0
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        verify_signature(&requests[0]);
    }

    #[test]
    fn a_put_timeout_after_the_body_is_ambiguous_and_never_retries() {
        let peer = StalledPeer::start(StallPoint::Response);
        let io = transport();
        let client = client(peer.config(), &io);
        let error = bounded(
            &io,
            client.put(
                "stalled.md",
                b"content",
                PutCondition::None,
                None,
                Some(5000),
            ),
        )
        .unwrap_err();
        assert!(
            matches!(error, ClientError::Timeout(crate::Phase::Exchange)),
            "{error:?}"
        );
        assert!(!error.is_definitive_pre_send());
        peer.ready.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(
            peer.closed.recv_timeout(Duration::from_secs(20)).unwrap(),
            0
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PUT");
        assert_eq!(requests[0].body, b"content");
        verify_signature(&requests[0]);
    }

    #[test]
    fn a_refused_connection_stays_definitive_at_the_client_boundary() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let io = transport();
        let config = S3ClientConfig::new(
            format!("http://localhost:{port}"),
            "auto".into(),
            "scratch".into(),
            "AKIDTEST".into(),
            "SECRETTEST".into(),
        );
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let client = throttle_client(config, &io, &sleeps);
        let error = bounded(
            &io,
            client.put("refused.md", b"content", PutCondition::None, None, None),
        )
        .unwrap_err();
        assert!(matches!(error, ClientError::Connect(_)), "{error:?}");
        assert!(error.is_definitive_pre_send());
        assert!(sleeps.lock().unwrap().is_empty());
    }

    #[test]
    fn an_untrusted_tls_peer_stays_ambiguous_at_the_client_boundary() {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
        let certificate = CertificateDer::from_pem_slice(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/object-io/localhost-cert.pem"
            ))
            .as_bytes(),
        )
        .unwrap();
        let key = PrivateKeyDer::from_pem_slice(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/object-io/localhost-key.pem"
            ))
            .as_bytes(),
        )
        .unwrap();
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
        let peer = WireServer::start_tls(Arc::new(tls), |_| {
            panic!("an untrusted peer cannot receive HTTP")
        });
        let io = transport();
        let mut config = config(&peer);
        config.endpoint = format!("https://localhost:{}", peer.port);
        let client = client(config, &io);
        let error = bounded(
            &io,
            client.put("tls.md", b"content", PutCondition::None, None, None),
        )
        .unwrap_err();
        assert!(matches!(error, ClientError::Tls(_)), "{error:?}");
        assert!(!error.is_definitive_pre_send());
        assert_eq!(peer.requests.lock().unwrap().len(), 0);
    }

    #[test]
    fn a_dropped_connection_after_an_exclusive_create_body_never_retries() {
        let peer = WireServer::start(|_| Vec::new());
        let io = transport();
        let client = client(config(&peer), &io);
        let error = bounded(
            &io,
            client.put("created.md", b"content", PutCondition::IfAbsent, None, None),
        )
        .unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
        assert!(!error.is_definitive_pre_send());
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PUT");
        assert_eq!(requests[0].header("if-none-match"), Some("*"));
        assert_eq!(requests[0].body, b"content");
        verify_signature(&requests[0]);
    }

    #[test]
    fn virtual_host_signatures_match_the_actual_encoded_wire_target_and_host() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"v1\"")], b"hello"));
        let io = transport();
        let mut config = config(&peer);
        config.addressing = S3Addressing::VirtualHost;
        let client = client(config, &io);
        let signed = client
            .signed_request(
                Method::GET,
                Some("dir/sp ace & ガ.md"),
                SigningOptions::default(),
            )
            .unwrap();
        let mut request = signed.request(Full::new(Bytes::new())).unwrap();
        // Route only the TCP connection to localhost. Keep the signed virtual Host and encoded
        // target intact so this tests real HTTP serialization without public bucket DNS.
        *request.uri_mut() = peer.url(signed.encoded_path.as_str()).parse().unwrap();
        let bytes = bounded(
            &io,
            client.send(request, None, |response| {
                read_body(response, "GET", "dir/sp ace & ガ.md", 1024)
            }),
        )
        .unwrap();
        assert_eq!(bytes, b"hello");
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].target, "/dir/sp%20ace%20%26%20%E3%82%AC.md");
        assert_eq!(
            requests[0].header("host"),
            Some(format!("scratch.localhost:{}", peer.port).as_str())
        );
        verify_signature(&requests[0]);
    }

    fn assert_cancelled_put_closes_connection(point: StallPoint) {
        let peer = StalledPeer::start(point);
        let io = transport();
        let client = client(peer.config(), &io);
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("bundle");
        let length = if matches!(point, StallPoint::Upload) {
            64 * 1024 * 1024
        } else {
            7
        };
        File::create(&source).unwrap().set_len(length).unwrap();
        let token = CancellationToken::new();
        thread::scope(|scope| {
            let (done, finished) = mpsc::channel();
            let token = &token;
            let client = &client;
            let io = &io;
            let source = &source;
            let worker = scope.spawn(move || {
                let result = io.run_cancellable(
                    token,
                    client.put_from_file("bundle", source, None, Some(60_000)),
                );
                let _ = done.send(result);
            });
            peer.ready.recv_timeout(Duration::from_secs(20)).unwrap();
            // Cancel only after the peer reaches the chosen stall, independent of scheduler speed.
            // Nothing in the Rust server interrupts threads; disposal must drop the whole exchange.
            token.cancel();
            assert!(matches!(
                finished.recv_timeout(Duration::from_secs(20)).unwrap(),
                Err(crate::Cancelled)
            ));
            let _ = peer.release.send(());
            let unread = peer.closed.recv_timeout(Duration::from_secs(20)).unwrap();
            if matches!(point, StallPoint::Upload) {
                assert!(
                    (unread as u64) < length,
                    "upload must end before the whole file is sent"
                );
            } else {
                assert_eq!(unread, 0);
            }
            worker.join().unwrap();
        });
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PUT");
        assert_eq!(
            requests[0].header("content-length"),
            Some(length.to_string().as_str())
        );
        verify_signature(&requests[0]);
    }

    #[test]
    fn a_cancelled_streamed_put_closes_a_connection_stalled_during_upload() {
        assert_cancelled_put_closes_connection(StallPoint::Upload);
    }

    #[test]
    fn a_cancelled_streamed_put_closes_a_connection_stalled_waiting_for_response() {
        assert_cancelled_put_closes_connection(StallPoint::Response);
    }

    #[test]
    fn put_if_none_match_sends_the_exclusive_create_header_and_signs_the_payload() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"e2\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        let body = b"# created\n";
        assert_eq!(
            io.run(client.put(
                "a.md",
                body,
                PutCondition::IfAbsent,
                Some("text/markdown"),
                None
            ))
            .unwrap(),
            PutOutcome::Stored(Stored {
                etag: "\"e2\"".into()
            })
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.header("if-none-match"), Some("*"));
        assert_eq!(request.header("content-length"), Some("10"));
        assert_eq!(request.header("content-type"), Some("text/markdown"));
        assert_eq!(request.body, body);
        assert_eq!(
            request.header("x-amz-content-sha256"),
            Some(SigV4Signer::sha256_hex(body).as_str())
        );
        verify_signature(request);
    }

    #[test]
    fn put_signs_the_raw_content_type_and_sends_it_byte_for_byte_a_normalizing_content_type_would_403()
     {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"e3\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        assert_eq!(
            io.run(client.put(
                "a.md",
                b"x",
                PutCondition::None,
                Some("text/markdown;charset=UTF-8"),
                None
            ))
            .unwrap(),
            PutOutcome::Stored(Stored {
                etag: "\"e3\"".into()
            })
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].header("content-type"),
            Some("text/markdown;charset=UTF-8")
        );
        verify_signature(&requests[0]);
    }

    #[test]
    fn put_if_match_sends_the_cas_etag_412_and_409_both_surface_as_precondition_failed_with_the_raw_code()
     {
        let peer = WireServer::start(|r| {
            response(
                if r.header("if-match").is_some() {
                    412
                } else {
                    409
                },
                &[],
                b"",
            )
        });
        let io = transport();
        let client = client(config(&peer), &io);
        assert_eq!(
            io.run(client.put(
                "a.md",
                b"v2",
                PutCondition::IfMatch {
                    etag: "\"e2\"".into()
                },
                None,
                None
            ))
            .unwrap(),
            PutOutcome::PreconditionFailed { status: 412 }
        );
        {
            let requests = peer.requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].header("if-match"), Some("\"e2\""));
            verify_signature(&requests[0]);
        }
        assert_eq!(
            io.run(client.put("a.md", b"v2", PutCondition::IfAbsent, None, None))
                .unwrap(),
            PutOutcome::PreconditionFailed { status: 409 }
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        verify_signature(&requests[1]);
    }

    #[test]
    fn unconditional_byte_array_and_streamed_puts_throw_on_409_or_412_instead_of_reporting_a_refused_condition()
     {
        let calls = Mutex::new(0);
        let peer = WireServer::start(move |_| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            response(if *calls == 1 { 409 } else { 412 }, &[], b"")
        });
        let io = transport();
        let client = client(config(&peer), &io);
        assert!(
            io.run(client.put("history.bundle", b"bundle", PutCondition::None, None, None))
                .unwrap_err()
                .to_string()
                .contains("409 Conflict")
        );
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(b"bundle").unwrap();
        assert!(
            io.run(client.put_from_file("history.bundle", source.path(), None, None))
                .unwrap_err()
                .to_string()
                .contains("412 Precondition Failed")
        );
    }

    #[test]
    fn delete_succeeds_on_204_and_on_404_idempotent_throws_on_anything_else() {
        let calls = Mutex::new(0);
        let peer = WireServer::start(move |_| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            response(
                match *calls {
                    1 => 204,
                    2 => 404,
                    _ => 500,
                },
                &[],
                b"",
            )
        });
        let io = transport();
        let client = client(config(&peer), &io);
        io.run(client.delete("a.md")).unwrap();
        io.run(client.delete("a.md")).unwrap();
        assert!(
            io.run(client.delete("a.md"))
                .unwrap_err()
                .to_string()
                .contains("500")
        );
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for request in requests.iter() {
            assert_eq!(request.method, "DELETE");
            assert_eq!(request.header("content-length"), Some("0"));
            assert!(
                !request
                    .header("authorization")
                    .unwrap()
                    .contains("content-length")
            );
            verify_signature(request);
        }
    }

    #[test]
    fn list_v2_encoding_type_url_always_prefix_and_pagination_params_encoded_and_signed() {
        let xml = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-client/list.xml"
        ));
        assert_eq!(xml.matches("<Contents>").count(), 1);
        let peer = WireServer::start(move |_| response(200, &[], xml.as_bytes()));
        let io = transport();
        let client = client(config(&peer), &io);
        let page = io.run(client.list("smoke-1/", None, Some(2))).unwrap();
        assert!(page.is_truncated);
        assert_eq!(page.next_continuation_token.as_deref(), Some("1/tok+X="));
        assert_eq!(
            page.contents,
            vec![crate::Entry {
                key: "smoke-1/a.md".into(),
                etag: "\"e1\"".into(),
                size: None
            }]
        );
        {
            let requests = peer.requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].header("content-length"), None);
            assert_eq!(
                requests[0].target,
                "/scratch?list-type=2&encoding-type=url&prefix=smoke-1%2F&max-keys=2"
            );
            verify_signature(&requests[0]);
        }
        io.run(client.list("smoke-1/", page.next_continuation_token.as_deref(), None))
            .unwrap();
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].header("content-length"), None);
        assert!(
            requests[1]
                .target
                .contains("continuation-token=1%2Ftok%2BX%3D")
        );
        verify_signature(&requests[1]);
    }

    fn full(bytes: Vec<u8>) -> impl Body<Data = Bytes, Error = ClientError> + Unpin {
        Full::new(Bytes::from(bytes)).map_err(|never| match never {})
    }

    #[test]
    fn a_truncated_get_declared_content_length_short_body_refuses_never_a_silent_short_body() {
        let io = transport();
        let error = io
            .run(S3ObjectClient::read_declared_body(
                full(b"hello".to_vec()),
                10,
                "GET",
                "truncated.md",
                1024,
            ))
            .unwrap_err();
        assert!(matches!(error, ClientError::ObjectStore(_)));
        assert_eq!(
            error.to_string(),
            "GET 'truncated.md' truncated: read 5 bytes of a declared 10"
        );
        assert!(!error.is_definitive_pre_send());
        let peer = WireServer::start(|_| {
            response(
                200,
                &[("ETag", "\"t1\""), ("Content-Length", "10")],
                b"hello",
            )
        });
        let client = client(config(&peer), &io);
        assert!(io.run(client.get("truncated.md", None)).is_err());
    }

    #[test]
    fn the_exact_size_path_round_trips_a_declared_length_body_byte_for_byte_the_common_get_shape() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"x1\"")], b"exact body bytes"));
        let io = transport();
        let client = client(config(&peer), &io);
        assert_eq!(
            io.run(client.get("exact.md", None)).unwrap().unwrap().bytes,
            b"exact body bytes"
        );
    }

    #[test]
    fn c1_a_body_past_the_clamp_grows_to_the_declared_size_and_round_trips_byte_for_byte() {
        let body: Vec<_> = (0..S3ObjectClient::EXACT_READ_INITIAL_CLAMP + 3)
            .map(|i| (i % 251) as u8)
            .collect();
        let io = transport();
        assert_eq!(
            io.run(S3ObjectClient::read_declared_body(
                full(body.clone()),
                body.len(),
                "GET",
                "grow.md",
                i64::MAX
            ))
            .unwrap(),
            body
        );
    }

    #[test]
    fn c2_a_body_of_exactly_the_clamp_round_trips_with_no_growth_at_all() {
        let body: Vec<_> = (0..S3ObjectClient::EXACT_READ_INITIAL_CLAMP)
            .map(|i| (i % 241) as u8)
            .collect();
        let io = transport();
        assert_eq!(
            io.run(S3ObjectClient::read_declared_body(
                full(body.clone()),
                body.len(),
                "GET",
                "boundary.md",
                i64::MAX
            ))
            .unwrap(),
            body
        );
    }

    #[test]
    fn c3_a_short_body_past_the_clamp_still_refuses_the_clamp_must_not_reopen_the_silent_truncation_hole()
     {
        let io = transport();
        let sent = vec![0; S3ObjectClient::EXACT_READ_INITIAL_CLAMP + 10];
        let length = sent.len();
        let error = io
            .run(S3ObjectClient::read_declared_body(
                full(sent),
                2 * S3ObjectClient::EXACT_READ_INITIAL_CLAMP,
                "GET",
                "short.md",
                i64::MAX,
            ))
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("truncated: read {length} bytes of a declared"))
        );
    }

    #[test]
    fn c4_the_initial_capacity_is_clamped_and_a_small_declared_length_is_left_alone() {
        assert_eq!(
            S3ObjectClient::exact_read_initial_capacity(64 * 1024 * 1024),
            S3ObjectClient::EXACT_READ_INITIAL_CLAMP
        );
        assert_eq!(S3ObjectClient::exact_read_initial_capacity(10), 10);
    }

    #[test]
    fn head_on_a_2xx_with_no_content_length_fails_closed_never_a_silent_zero_size_m5() {
        let peer = WireServer::start(|_| {
            response(
                200,
                &[("ETag", "\"e\""), ("Transfer-Encoding", "chunked")],
                b"0\r\n\r\n",
            )
        });
        let io = transport();
        let client = client(config(&peer), &io);
        let error = io.run(client.head("a.md")).unwrap_err();
        assert!(matches!(error, ClientError::ObjectStore(_)));
        assert_eq!(error.to_string(), "HEAD 'a.md' returned no Content-Length");
        assert!(!error.is_definitive_pre_send());
    }

    #[test]
    fn get_and_list_refuse_a_response_body_over_the_configured_cap_m2() {
        let peer = WireServer::start(|r| {
            response(
                200,
                &[("ETag", "\"e\"")],
                &[if r.target.contains('?') { b'<' } else { b'a' }; 64],
            )
        });
        let io = transport();
        let mut config = config(&peer);
        config.max_response_bytes = 8;
        let client = client(config, &io);
        for (error, op, target) in [
            (
                io.run(client.get("big.md", None)).unwrap_err(),
                "GET",
                "big.md",
            ),
            (
                io.run(client.list("p/", None, None)).unwrap_err(),
                "LIST",
                "p/",
            ),
        ] {
            assert!(matches!(error, ClientError::ObjectStore(_)));
            assert_eq!(
                error.to_string(),
                format!(
                    "{op} '{target}' response body exceeds the 8-byte cap - raise PLAINBASE_MAX_ASSET_BYTES if this is a legitimate large object, else check for a hostile or misconfigured endpoint"
                )
            );
            assert!(!error.is_definitive_pre_send());
        }
    }

    #[test]
    fn get_with_an_unbounded_max_bytes_override_bypasses_the_response_cap_the_override_exists_for_completeness_tests()
     {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"e\"")], &vec![b'b'; 4096]));
        let io = transport();
        let mut config = config(&peer);
        config.max_response_bytes = 8;
        let client = client(config, &io);
        assert!(
            io.run(client.get("over", None))
                .unwrap_err()
                .to_string()
                .contains("exceeds")
        );
        assert_eq!(
            io.run(client.get("over", Some(i64::MAX)))
                .unwrap()
                .unwrap()
                .bytes
                .len(),
            4096
        );
    }

    #[test]
    fn get_to_file_streams_the_body_to_a_file_uncapped_b_c3_a_body_over_the_response_cap_still_lands_a_404_returns_false()
     {
        let peer = WireServer::start(|r| {
            if r.target.ends_with("absent") {
                response(404, &[], b"")
            } else {
                response(200, &[("ETag", "\"e\"")], &vec![b'z'; 4096])
            }
        });
        let io = transport();
        let mut config = config(&peer);
        config.max_response_bytes = 8;
        let client = client(config, &io);
        let target = tempfile::NamedTempFile::new().unwrap();
        assert!(
            io.run(client.get_to_file("bundle", target.path(), None))
                .unwrap()
        );
        assert_eq!(std::fs::read(target.path()).unwrap(), vec![b'z'; 4096]);
        assert!(
            !io.run(client.get_to_file("absent", target.path(), None))
                .unwrap()
        );
    }

    #[test]
    fn put_from_file_streams_the_file_body_over_the_wire_and_stream_hashes_it_for_sig_v4_signed_wire_b_c3()
     {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"e4\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        let body: Vec<_> = (0..200_000).map(|i| (i * 31 % 251) as u8).collect();
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&body).unwrap();
        assert_eq!(
            io.run(client.put_from_file(
                "bundle.bin",
                source.path(),
                Some("application/x-git-bundle"),
                None
            ))
            .unwrap(),
            PutOutcome::Stored(Stored {
                etag: "\"e4\"".into()
            })
        );
        let requests = peer.requests.lock().unwrap();
        let request = &requests[0];
        assert_eq!(requests.len(), 1);
        assert_eq!(request.method, "PUT");
        assert_eq!(
            request.header("content-type"),
            Some("application/x-git-bundle")
        );
        // Compare the actual body with its signed hash too; signature recomputation alone trusts that header.
        assert_eq!(request.body, body);
        assert_eq!(
            request.header("x-amz-content-sha256"),
            Some(SigV4Signer::sha256_hex(&body).as_str())
        );
        verify_signature(request);
    }

    #[test]
    fn derive_max_response_bytes_default_floor_wins_for_small_assets_a_raised_asset_cap_lifts_it_overflow_saturates_r2_4_r3_1()
     {
        assert_eq!(
            S3ObjectClient::derive_max_response_bytes(10 * 1024 * 1024),
            S3ObjectClient::DEFAULT_MAX_RESPONSE_BYTES
        );
        assert_eq!(
            S3ObjectClient::derive_max_response_bytes(100 * 1024 * 1024),
            100 * 1024 * 1024 + S3ObjectClient::RESPONSE_HEADROOM_BYTES
        );
        assert_eq!(
            S3ObjectClient::derive_max_response_bytes(i64::MAX),
            i64::MAX
        );
    }

    #[test]
    fn an_unexpected_status_surfaces_as_object_store_exception_with_the_status_and_body() {
        let peer =
            WireServer::start(|_| response(403, &[], b"<Error><Code>AccessDenied</Code></Error>"));
        let io = transport();
        let client = client(config(&peer), &io);
        assert!(
            io.run(client.get("a.md", None))
                .unwrap_err()
                .to_string()
                .contains("AccessDenied")
        );
    }

    #[test]
    fn an_oversized_hostile_error_body_stays_bounded_while_preserving_the_status_and_useful_prefix()
    {
        let peer = WireServer::start(|_| {
            response(
                403,
                &[],
                format!(
                    "<Error><Code>AccessDenied</Code><Message>{}SECRET-TAIL",
                    "x".repeat(100_000)
                )
                .as_bytes(),
            )
        });
        let io = transport();
        let client = client(config(&peer), &io);
        let message = io
            .run(client.get("bounded-error.md", None))
            .unwrap_err()
            .to_string();
        assert!(message.contains("403 Forbidden"));
        assert!(message.contains("AccessDenied"));
        assert!(compat::utf16_len(&message) < 600);
        assert!(!message.contains("SECRET-TAIL"));
    }

    #[test]
    fn a_case_variant_of_an_engine_managed_header_name_refuses_at_the_signing_seam() {
        let peer = WireServer::start(|_| panic!("signing does not send"));
        let io = transport();
        let client = client(config(&peer), &io);
        assert!(
            client
                .signed_request(
                    Method::PUT,
                    Some("a.md"),
                    SigningOptions {
                        extra_headers: &[("content-length", "3")],
                        ..SigningOptions::default()
                    }
                )
                .unwrap_err()
                .to_string()
                .contains("exact-case")
        );
        assert!(
            client
                .signed_request(
                    Method::GET,
                    Some("a.md"),
                    SigningOptions {
                        extra_headers: &[("host", "evil.example")],
                        ..SigningOptions::default()
                    }
                )
                .unwrap_err()
                .to_string()
                .contains("exact-case")
        );
    }

    #[test]
    fn virtual_host_addressing_bucket_prefixes_the_host_drops_out_of_the_path_and_is_the_signed_host()
     {
        let peer = WireServer::start(|_| panic!("virtual-host construction does not resolve DNS"));
        let io = transport();
        let mut config = config(&peer);
        config.endpoint = format!("http://127.0.0.1:{}", peer.port);
        config.addressing = S3Addressing::VirtualHost;
        let client = client(config, &io);
        let get = client
            .signed_request(Method::GET, Some("dir/a.md"), SigningOptions::default())
            .unwrap();
        assert_eq!(get.host, "scratch.127.0.0.1");
        assert_eq!(get.encoded_path, "/dir/a.md");
        assert_eq!(
            get.signed_headers["Host"],
            format!("scratch.127.0.0.1:{}", peer.port)
        );
        verify_signed(&get);
        let list = client
            .signed_request(
                Method::GET,
                None,
                SigningOptions {
                    query: &[("list-type", "2")],
                    ..SigningOptions::default()
                },
            )
            .unwrap();
        assert_eq!(list.encoded_path, "/");
        verify_signed(&list);
    }

    fn decimal_bytes(text: &str) -> Vec<u8> {
        if text == "-" {
            Vec::new()
        } else {
            text.split(',').map(|b| b.parse().unwrap()).collect()
        }
    }

    #[test]
    fn error_details_respect_utf8_byte_and_utf16_unit_limits() {
        let rows = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-client/error-detail.tsv"
        ));
        assert_eq!(rows.lines().count(), 24);
        let io = transport();
        for (index, row) in rows.lines().enumerate() {
            let fields: Vec<_> = row.split('\t').collect();
            let input = decimal_bytes(fields[0]);
            assert_eq!(
                complete_utf8_end(&input[..input.len().min(ERROR_DETAIL_CAP)]),
                fields[1].parse::<usize>().unwrap(),
                "row {index}"
            );
            let expected = decimal_bytes(fields[2]);
            let peer = WireServer::start(move |_| response(403, &[], &input));
            let client = client(config(&peer), &io);
            let error = io.run(client.get("error.md", None)).unwrap_err();
            match error {
                ClientError::Status {
                    op,
                    target,
                    status,
                    reason,
                    detail,
                } => {
                    assert_eq!(op, "GET");
                    assert_eq!(target, "error.md");
                    assert_eq!(status, 403);
                    assert_eq!(reason, "Forbidden");
                    assert_eq!(detail.as_bytes(), expected, "row {index}");
                }
                other => panic!("row {index}: {other:?}"),
            }
        }
    }

    #[test]
    fn declared_lengths_follow_the_signed_bmp_decimal_grammar() {
        let rows = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-client/lengths.tsv"
        ));
        assert_eq!(rows.lines().count(), 10);
        for row in rows.lines() {
            let (input, expected) = row.split_once('\t').unwrap();
            let mut response = Response::new(());
            if input != "missing" {
                response.headers_mut().insert(
                    http::header::CONTENT_LENGTH,
                    http::HeaderValue::from_bytes(input.as_bytes()).unwrap(),
                );
            }
            assert_eq!(
                declared_length(&response),
                if expected == "null" {
                    None
                } else {
                    Some(expected.parse().unwrap())
                },
                "{row}"
            );
        }
    }

    #[test]
    fn buffered_reads_preserve_over_declared_bytes_and_refuse_negative_or_exceeded_caps() {
        let io = transport();
        assert_eq!(
            io.run(S3ObjectClient::read_declared_body(
                full(b"hello!".to_vec()),
                5,
                "GET",
                "over.md",
                6
            ))
            .unwrap(),
            b"hello!"
        );
        assert!(
            io.run(S3ObjectClient::read_declared_body(
                full(b"hello!".to_vec()),
                5,
                "GET",
                "over.md",
                5
            ))
            .unwrap_err()
            .to_string()
            .contains("5-byte cap")
        );
        assert!(
            io.run(read_buffered(
                full(Vec::new()),
                None,
                "GET",
                "negative.md",
                -1
            ))
            .is_err()
        );
        assert_eq!(
            io.run(S3ObjectClient::read_declared_body(
                full(Vec::new()),
                0,
                "GET",
                "empty.md",
                0
            ))
            .unwrap(),
            b""
        );
    }

    #[test]
    fn chunked_content_is_bounded_and_lists_ignore_the_charset_header() {
        let xml = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-client/list.xml"
        ));
        let peer = WireServer::start(move |request| {
            if request.target.contains('?') {
                response(
                    200,
                    &[("Content-Type", "application/xml;charset=UTF-16")],
                    xml.as_bytes(),
                )
            } else {
                response(
                    200,
                    &[("ETag", "\"e\""), ("Transfer-Encoding", "chunked")],
                    b"5\r\nhello\r\n1\r\n!\r\n0\r\n\r\n",
                )
            }
        });
        let io = transport();
        let client = client(config(&peer), &io);
        assert_eq!(
            io.run(client.get("chunked", None)).unwrap().unwrap().bytes,
            b"hello!"
        );
        assert!(io.run(client.get("chunked", Some(5))).is_err());
        assert_eq!(io.run(client.list_raw("", None, None)).unwrap(), xml);
    }

    #[test]
    fn streamed_download_refuses_a_short_body_and_leaves_an_absent_target_untouched() {
        let peer = WireServer::start(|r| {
            if r.target.ends_with("missing") {
                response(404, &[], b"")
            } else {
                response(200, &[("Content-Length", "10")], b"hello")
            }
        });
        let io = transport();
        let client = client(config(&peer), &io);
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("bundle");
        assert!(
            !io.run(client.get_to_file("missing", &target, None))
                .unwrap()
        );
        assert!(!target.exists());
        let error = io
            .run(client.get_to_file("short", &target, None))
            .unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    }

    #[test]
    fn signed_urls_strip_userinfo_endpoint_path_and_query_and_omit_default_host_ports() {
        let peer = WireServer::start(|_| panic!("signing does not send"));
        let io = transport();
        let mut config = config(&peer);
        config.endpoint = "https://username:password@example.com:443/ignored?ignored=true".into();
        let client = client(config, &io);
        let signed = client
            .signed_request(Method::GET, Some("x%?+"), SigningOptions::default())
            .unwrap();
        assert_eq!(signed.host, "example.com");
        assert_eq!(signed.signed_headers["Host"], "example.com");
        let request = signed.request(Full::new(Bytes::new())).unwrap();
        assert_eq!(
            request.uri().to_string(),
            "https://example.com:443/scratch/x%25%3F%2B"
        );
        assert_eq!(request.headers()["host"], "example.com");
        verify_signed(&signed);
        assert!(!format!("{:?}", client.config).contains("SECRETTEST"));
        assert!(!format!("{signed:?}").contains("Credential="));
        let mut invalid = client.config.clone();
        invalid.addressing = S3Addressing::VirtualHost;
        invalid.bucket = "attacker@bucket".into();
        let invalid_client = S3ObjectClient::new(invalid, io.clone()).unwrap();
        assert!(
            invalid_client
                .signed_request(Method::GET, Some("a.md"), SigningOptions::default())
                .is_err()
        );
    }

    #[test]
    fn requests_use_the_server_version_unless_user_agent_is_supplied() {
        let io = transport();
        let client = client(
            S3ClientConfig::new(
                "https://s3.example.test".into(),
                "auto".into(),
                "scratch".into(),
                "AKIDTEST".into(),
                "SECRETTEST".into(),
            ),
            &io,
        );
        let signed = client
            .signed_request(Method::GET, Some("a.md"), SigningOptions::default())
            .unwrap();
        let request = signed.request(Full::new(Bytes::new())).unwrap();
        let expected = format!("plainbase/{}", PlainbaseConfig::VERSION);
        assert_eq!(request.headers()[http::header::USER_AGENT], expected);
        assert!(!signed.authorization.contains("user-agent"));

        let signed = client
            .signed_request(
                Method::GET,
                Some("a.md"),
                SigningOptions {
                    extra_headers: &[("User-Agent", "custom-client")],
                    ..SigningOptions::default()
                },
            )
            .unwrap();
        let request = signed.request(Full::new(Bytes::new())).unwrap();
        assert_eq!(request.headers()[http::header::USER_AGENT], "custom-client");
    }

    #[test]
    fn engine_headers_are_unsigned_on_every_request_shape() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"ok\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        let methods = include_str!("../tests/fixtures/s3-client/methods.txt");
        let mut cases = 0;
        for method in methods.lines() {
            let request = client
                .byte_request(
                    method.parse().unwrap(),
                    Some("a.md"),
                    SigningOptions::default(),
                )
                .unwrap();
            io.run(client.send(request, None, |response| async move {
                response.into_body().collect().await?;
                Ok(())
            }))
            .unwrap();
            cases += 1;
        }
        assert_eq!(cases, 4);
        let source = tempfile::NamedTempFile::new().unwrap();
        io.run(client.put_from_file("bundle", source.path(), None, None))
            .unwrap();
        let requests = peer.requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        let fixture = include_str!("../tests/fixtures/s3-client/engine-headers.tsv")
            .replace("<server-version>", PlainbaseConfig::VERSION);
        let expected: Vec<_> = fixture
            .lines()
            .map(|line| line.split_once('\t').unwrap())
            .collect();
        assert_eq!(expected.len(), 2);
        for request in requests.iter() {
            for (name, value) in &expected {
                assert_eq!(
                    request.header(name),
                    Some(*value),
                    "{} {name}",
                    request.method
                );
                assert!(!request.header("authorization").unwrap().contains(name));
            }
            verify_signature(request);
        }
    }

    #[test]
    fn transport_activity_observes_pending_io_and_drains_after_close() {
        let peer = WireServer::start(|_| response(200, &[("ETag", "\"ok\"")], b""));
        let io = transport();
        let client = client(config(&peer), &io);
        assert!(
            !client.transport_active_for_test(),
            "an open idle client has no exchange"
        );
        io.run(client.get("a.md", None)).unwrap();
        assert!(
            !client.transport_active_for_test(),
            "a completed exchange is idle"
        );
        let consuming = std::cell::Cell::new(false);
        io.run(async {
            let mut request = pin!(
                client.send(
                    client
                        .byte_request(Method::GET, Some("a.md"), SigningOptions::default())
                        .unwrap(),
                    None,
                    |_| {
                        consuming.set(true);
                        std::future::pending::<Result<(), ClientError>>()
                    }
                )
            );
            poll_fn(|cx| {
                assert!(request.as_mut().poll(cx).is_pending());
                assert!(client.transport_active_for_test());
                if !consuming.get() {
                    return Poll::Pending;
                }
                client.close();
                assert!(
                    client.transport_active_for_test(),
                    "close has not yet drained the future"
                );
                assert!(matches!(
                    request.as_mut().poll(cx),
                    Poll::Ready(Err(ClientError::Cancelled))
                ));
                Poll::Ready(())
            })
            .await;
        });
        assert!(!client.transport_active_for_test());
        assert_eq!(peer.requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn close_refuses_new_requests_and_bundle_overrides_keep_the_socket_gap_bound() {
        let peer = WireServer::start(|_| panic!("closed clients cannot send"));
        let io = transport();
        let client = client(config(&peer), &io);
        assert_eq!(
            client.bounds(Some(600_000)).request,
            Duration::from_secs(600)
        );
        assert_eq!(
            client.bounds(Some(600_000)).connect,
            Duration::from_secs(10)
        );
        assert_eq!(
            client.bounds(Some(600_000)).socket_gap,
            Duration::from_secs(30)
        );
        assert!(!client.is_closed_for_test());
        assert!(!client.transport_active_for_test());
        client.close();
        client.close();
        assert!(client.is_closed_for_test());
        assert!(!client.transport_active_for_test());
        assert!(matches!(
            io.run(client.get("a.md", None)),
            Err(ClientError::Cancelled)
        ));
        assert!(peer.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn streamed_download_reports_close_failure_before_checking_length() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("bundle");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();

        for declared in [10, 5] {
            let error = runtime
                .block_on(stream_download(
                    full(b"hello".to_vec()),
                    "bundle",
                    &target,
                    Some(declared),
                    |out| {
                        close_file(out)?;
                        Err(io::Error::other("injected download close failure"))
                    },
                ))
                .unwrap_err();
            assert!(
                matches!(error, ClientError::Transport(ref source)
                if source.to_string() == "injected download close failure"),
                "{error:?}"
            );
            assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        }
    }

    #[test]
    fn streamed_download_closes_after_body_failure_and_returns_the_body_error() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("bundle");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let body = full(b"partial".to_vec()).with_trailers(std::future::ready(Some(Err(
            ClientError::Transport(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "injected body failure",
            )),
        ))));
        let mut closed = false;

        let error = runtime
            .block_on(stream_download(body, "bundle", &target, Some(10), |out| {
                close_file(out)?;
                closed = true;
                Err(io::Error::other("injected download close failure"))
            }))
            .unwrap_err();
        assert!(
            matches!(error, ClientError::Transport(ref source)
            if source.kind() == io::ErrorKind::UnexpectedEof && source.to_string() == "injected body failure"),
            "{error:?}"
        );
        assert!(closed);
        assert_eq!(std::fs::read(&target).unwrap(), b"partial");
    }
}
