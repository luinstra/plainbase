//! Module wiring for REST integration tests.
//! Port of `HttpWire.kt` and the shared frontend bundle and shell assertions.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::{Extension, Router, response::Response};
use http::header;
use indexmap::IndexMap;
use plainbase_config::AuthMode;
use plainbase_domain::kt;
use plainbase_http::routes::{
    CONTENT_SECURITY_POLICY, EmbeddedFrontend, X_CONTENT_TYPE_OPTIONS, bundle_resource_bytes,
    take_media_range,
};
use plainbase_http::{
    HttpAdmission, LocalAuthority, ManagedHttpPolicy, READ_TIMEOUT, RouteParts, plainbase_module,
};
use regex::Regex;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::instrument::WithSubscriber;

use super::mcp::serve_mcp_connection;
use super::rest::{BoxError, RestHarness, TestRouteOptions};
use super::rest_multiroot::finish_rest_fixture;

pub fn module_client(
    parts: RouteParts,
    managed: Option<Arc<ManagedHttpPolicy>>,
) -> Result<Router, BoxError> {
    Ok(module_router(parts, managed, CancellationToken::new())?
        .layer(Extension(IpAddr::V4(Ipv4Addr::LOCALHOST))))
}

pub fn rest_module_client(parts: RouteParts) -> Result<Router, BoxError> {
    module_client(parts, None)
}

fn module_router(
    parts: RouteParts,
    managed: Option<Arc<ManagedHttpPolicy>>,
    cancellation_token: CancellationToken,
) -> Result<Router, BoxError> {
    let admission = Arc::new(HttpAdmission::new());
    if !admission.arm()? {
        return Err(
            io::Error::other("REST fixture admission closed before mounting routes").into(),
        );
    }
    Ok(plainbase_module(
        parts.seal(),
        EmbeddedFrontend::embedded(),
        managed,
        cancellation_token,
    )?
    .into_router(admission, READ_TIMEOUT))
}

pub fn bundle_dir() -> Result<PathBuf, BoxError> {
    let selected =
        option_env!("PLAINBASE_FRONTEND_DIST").ok_or("No frontend build input was selected")?;
    let dir = Path::new(selected).canonicalize()?;
    let index = dir.join("index.html");
    if !index.is_file() {
        return Err(io::Error::other(format!("{} holds no index.html", dir.display())).into());
    }
    let embedded = bundle_resource_bytes(&EmbeddedFrontend::embedded(), "index.html");
    if Some(fs::read(&index)?.as_slice()) != embedded {
        return Err(io::Error::other(format!(
            "{} differs from the embedded index.html",
            index.display()
        ))
        .into());
    }
    Ok(dir)
}

pub fn bundle_top_level() -> Result<BTreeSet<String>, BoxError> {
    fs::read_dir(bundle_dir()?)?
        .map(|entry| {
            entry?.file_name().into_string().map_err(|name| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Non-UTF-8 bundle entry: {name:?}"),
                )
                .into()
            })
        })
        .collect()
}

pub fn assert_shell_headers(response: &Response) {
    let headers = response.headers();
    assert!(headers.contains_key(CONTENT_SECURITY_POLICY));
    assert_eq!(
        headers[header::REFERRER_POLICY],
        "strict-origin-when-cross-origin"
    );
    assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
    // A single-value lookup would hide a duplicate header written by both route and layer.
    assert_eq!(headers.get_all(X_CONTENT_TYPE_OPTIONS).iter().count(), 1);
}

pub fn assert_shell_cache_policy(response: &Response) {
    let headers = response.headers();
    let mut field = headers[header::CONTENT_TYPE]
        .to_str()
        .expect("Content-Type");
    // Kotlin compares the whole parameter list: exactly one parameter, charset=UTF-8.
    let mut params = Vec::new();
    let media = take_media_range(&mut field, |name, value| {
        params.push((name.to_owned(), value.to_owned()));
    });
    let utf8 = matches!(params.as_slice(), [(name, value)]
        if name.eq_ignore_ascii_case("charset") && value.eq_ignore_ascii_case("UTF-8"));
    let (kind, subtype) = media.split_once('/').expect("Content-Type type/subtype");
    assert!(
        kind.trim_ascii().eq_ignore_ascii_case("text")
            && subtype.trim_ascii().eq_ignore_ascii_case("html")
            && utf8
            && field.is_empty(),
        "unexpected Content-Type: {:?}",
        headers[header::CONTENT_TYPE],
    );
    assert_eq!(
        headers
            .get_all(header::CACHE_CONTROL)
            .iter()
            .collect::<Vec<_>>(),
        ["no-cache"]
    );
    assert!(!headers.contains_key(header::ETAG));
    assert!(!headers.contains_key(header::LAST_MODIFIED));
    assert_shell_headers(response);
}

#[derive(Debug)]
pub struct WireHead {
    pub status_line: String,
    pub headers: IndexMap<String, Vec<String>>,
    pub raw: String,
}

impl WireHead {
    pub fn header(&self, name: &str) -> Option<&[String]> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(Vec::as_slice)
    }
}

#[derive(Debug)]
pub enum WireOutcome {
    NextResponse {
        leftover: usize,
        status_line: String,
    },
    Unparseable {
        raw: String,
        reason: &'static str,
    },
}

#[derive(Debug)]
pub struct WireObservation {
    pub head: WireHead,
    pub outcome: WireOutcome,
    pub raw: String,
}

const WIRE_READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HEADER_BLOCK: usize = 16_384;
static STATUS_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"HTTP/1\.1 [0-9]{3} [^\r\n]*\r\n").expect("valid fixed status line pattern")
});

pub async fn observe_wire(
    port: u16,
    method: &str,
    path: &str,
) -> Result<WireObservation, BoxError> {
    let mut wire =
        BufReader::new(tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?);
    let first = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: keep-alive\r\n\r\n"
    );
    let first: Vec<u8> = first
        .chars()
        .map(|character| match character {
            '\0'..='\x7f' => character as u8,
            _ => b'?',
        })
        .collect();
    wire.get_mut().write_all(&first).await?;
    wire.get_mut().flush().await?;
    let mut header_buf = Vec::new();
    while header_buf.len() < MAX_HEADER_BLOCK && !header_buf.ends_with(b"\r\n\r\n") {
        match timeout(WIRE_READ_TIMEOUT, wire.read_u8()).await? {
            Ok(byte) => header_buf.push(byte),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(error.into()),
        }
    }
    let header_block = us_ascii(&header_buf);
    let Some(block) = header_block.strip_suffix("\r\n\r\n") else {
        return Err(
            io::Error::other(format!("No complete HTTP header block: {header_block}")).into(),
        );
    };
    let (status_line, lines) = block.split_once("\r\n").unwrap_or((block, ""));
    let mut headers = IndexMap::<_, Vec<_>>::new();
    for line in lines.split("\r\n").filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').unwrap_or((line, line));
        headers
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push(kt::trim(value).to_owned());
    }
    let head = WireHead {
        status_line: status_line.to_owned(),
        headers,
        raw: header_block,
    };
    wire.get_mut()
        .write_all(
            format!("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    wire.get_mut().flush().await?;
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    let ended = loop {
        match timeout(WIRE_READ_TIMEOUT, wire.read(&mut buffer)).await {
            Ok(Ok(0)) => break true,
            Ok(Ok(count)) => bytes.extend_from_slice(&buffer[..count]),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => break false,
        }
    };
    let raw = us_ascii(&bytes);
    let outcome = match (ended, STATUS_LINE.find(&raw)) {
        (true, Some(status)) => WireOutcome::NextResponse {
            // US-ASCII replaces each non-ASCII byte with one character.
            leftover: raw[..status.start()].chars().count(),
            status_line: status.as_str().trim_end_matches("\r\n").to_owned(),
        },
        _ => WireOutcome::Unparseable {
            raw: raw.clone(),
            reason: if !ended {
                "socket timed out before connection closed"
            } else if method == "HEAD" {
                "connection closed after HEAD before a second response"
            } else {
                "connection closed before a second response"
            },
        },
    };
    let observation = WireObservation { head, outcome, raw };
    tracing::info!("{method} {path}: {observation:?}");
    Ok(observation)
}

fn us_ascii(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| {
            if byte.is_ascii() {
                char::from(byte)
            } else {
                char::REPLACEMENT_CHARACTER
            }
        })
        .collect()
}

/// Exercise the same module and HTTP/1 framing as a real client on a disposable listener.
pub fn wire_server<T>(block: impl AsyncFnOnce(u16) -> Result<T, BoxError>) -> Result<T, BoxError> {
    let demo = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ));
    let (harness, parts) = RestHarness::new(
        demo,
        |_| Ok(()),
        TestRouteOptions {
            auth_mode: AuthMode::Off,
            ..TestRouteOptions::default()
        },
    )?;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let token = CancellationToken::new();
        let router = module_router(parts, None, token.clone())?;
        runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            let local = listener.local_addr()?;
            let served = router.layer(Extension(LocalAuthority(local)));
            let mut connections = JoinSet::new();
            let result = async {
                let block = block(local.port());
                tokio::pin!(block);
                loop {
                    tokio::select! {
                        result = &mut block => break result,
                        accepted = listener.accept() => {
                            let (stream, peer) = accepted?;
                            let router = served.clone();
                            connections.spawn(async move {
                                if let Err(error) = serve_mcp_connection(router, peer.ip(), stream).await {
                                    tracing::debug!(%error, "serving HTTP wire fixture connection");
                                }
                            }.with_current_subscriber());
                        }
                        Some(joined) = connections.join_next() => joined?,
                    }
                }
            }
            .await;
            connections.shutdown().await;
            token.cancel();
            result
        })
    }));
    finish_rest_fixture(outcome, [harness.close()])
}
