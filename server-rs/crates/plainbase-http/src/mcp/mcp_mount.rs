//! The MCP endpoint at `/api/v1/mcp`: authority allowlist, bearer authentication and the Streamable HTTP transport.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use http::uri::Authority;
use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::compat;
use plainbase_domain::principal::{Agent, Principal};
use plainbase_protocol::{ErrorCodes, JsonText, JsonTree, JsonTreeError};
use rmcp::ServerHandler;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{McpArguments, build_plainbase_mcp_server};
use crate::routes::{
    PrincipalRefusal, receive_body_capped, respond_error, respond_rest, respond_transport_insecure,
};
use crate::{Admitted, PrincipalExtraction, PrincipalRequest, RouteState, extract_principal};

pub const MCP_PATH: &str = "/api/v1/mcp";
const MAX_REQUEST_BODY_BYTES: i64 = 4 * 1024 * 1024;
const POST_ACCEPT: HeaderValue = HeaderValue::from_static("application/json, text/event-stream");

/// Invalid configuration prevents the mount from starting with a partial authority allowlist.
#[derive(Debug, thiserror::Error)]
pub enum McpAuthorityConfigError {
    #[error("Invalid host in DnsRebindingProtection.allowedHosts: '{0}'")]
    Host(String),
    #[error("Invalid origin in DnsRebindingProtection.allowedOrigins: '{0}'")]
    Origin(String),
}

struct McpMount<H> {
    state: RouteState,
    service: StreamableHttpService<H, LocalSessionManager>,
    hosts: Vec<String>,
    origin_hosts: Vec<String>,
}

/// Mount the bearer-only, CSRF-exempt MCP endpoint. The engine supplies the admission, socket
/// peer, and shutdown token so forced close can drop connections before cancelling rmcp.
pub fn mcp_routes(
    state: RouteState,
    cancellation_token: CancellationToken,
) -> Result<Router, McpAuthorityConfigError> {
    mcp_routes_with(state, cancellation_token, build_plainbase_mcp_server)
}

/// Use an observing handler with the same authority, authentication, and transport as production.
#[doc(hidden)]
pub fn mcp_routes_with<H: ServerHandler>(
    state: RouteState,
    cancellation_token: CancellationToken,
    build_server: impl Fn(RouteState) -> H + Send + Sync + 'static,
) -> Result<Router, McpAuthorityConfigError> {
    let transport = &state.inputs().transport;
    let hosts = transport
        .mcp_allowed_hosts
        .iter()
        .map(|host| {
            extract_hostname(host)
                .map(compat::lowercase)
                .ok_or_else(|| McpAuthorityConfigError::Host(host.clone()))
        })
        .collect::<Result<_, _>>()?;
    let origin_hosts = transport
        .mcp_allowed_origins
        .iter()
        .map(|origin| {
            origin_host(origin).ok_or_else(|| McpAuthorityConfigError::Origin(origin.clone()))
        })
        .collect::<Result<_, _>>()?;
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_stateless_protocol_metadata_required(false)
        .with_json_response(false)
        .with_sse_keep_alive(Some(Duration::from_secs(15)))
        // prepare_post caps the incoming bytes before rmcp receives the rewritten body.
        .with_max_request_body_bytes(usize::MAX)
        .disable_allowed_hosts()
        .disable_allowed_origins()
        .with_cancellation_token(cancellation_token);
    let services = state.clone();
    let service = StreamableHttpService::new(
        move || Ok(build_server(services.clone())),
        Default::default(),
        config,
    );
    Ok(Router::new()
        .route(MCP_PATH, any(serve_mcp::<H>))
        .with_state(Arc::new(McpMount {
            state,
            service,
            hosts,
            origin_hosts,
        })))
}

async fn serve_mcp<H: ServerHandler>(
    State(mount): State<Arc<McpMount<H>>>,
    request: Request,
) -> Response {
    let method = request.method().clone();
    let uri = request.uri().clone();
    if let Err(message) = mount.check_authority(&request) {
        // The SDK answers a JSON-RPC error with no id because the body has not been read.
        let body = json!({"error": {"code": -32000, "message": message}, "jsonrpc": "2.0"});
        return respond_rest(&method, StatusCode::FORBIDDEN, &body)
            .unwrap_or_else(|error| internal_error(&method, &uri, error));
    }

    let (parts, body) = request.into_parts();
    let Some(admitted) = parts.extensions.get::<Admitted>().cloned() else {
        return internal_error(&method, &uri, "route reached without admission");
    };
    let state = mount.state.clone();
    let extracted = mount
        .state
        .blocking()
        .run(&admitted, move |services| {
            let peer = parts.extensions.get::<IpAddr>().map(ToString::to_string);
            let extraction = extract_principal(
                PrincipalRequest {
                    headers: &parts.headers,
                    socket_peer: peer.as_deref().unwrap_or_default(),
                    trusted_proxy_cidrs: state.inputs().trusted_proxy_cidrs(),
                    builtin_auth_enabled: false,
                    proxy_auth_enabled: false,
                    proxy_identity_header: PlainbaseConfig::DEFAULT_PROXY_IDENTITY_HEADER,
                    configured_proxy_secret: None,
                },
                services.tokens(),
                None,
            );
            (parts, extraction)
        })
        .await;
    let (mut parts, agent) = match extracted {
        Ok((parts, Ok(PrincipalExtraction::Resolved(resolved)))) => match resolved.principal {
            Principal::Agent(agent) => (parts, agent),
            _ => return unauthorized(&method),
        },
        Ok((_, Ok(PrincipalExtraction::InsecureTransportRefused))) => {
            return respond_transport_insecure(&method);
        }
        Ok((_, Ok(PrincipalExtraction::ProxyIdentityRejected(_)))) => return unauthorized(&method),
        Ok((_, Err(error))) => return PrincipalRefusal::Extraction(error).respond(&method, &uri),
        Err(error) => return internal_error(&method, &uri, error),
    };
    parts.extensions.insert::<Agent>(agent);
    let mut request = Request::from_parts(parts, body);

    // `extract_hostname` is looser than rmcp's wire syntax. Let rmcp answer its own
    // malformed header before we handle the old GET shape or inspect a POST body.
    if !rmcp_host_syntax_is_valid(&request) {
        return mount.service.handle(request).await.map(Body::new);
    }
    if method == Method::GET
        && !request.headers().contains_key("mcp-protocol-version")
        && accepts_event_stream(request.headers())
    {
        return respond_error(
            &method,
            StatusCode::NOT_FOUND,
            ErrorCodes::NOT_FOUND,
            "Use Streamable HTTP to connect to Plainbase MCP. See docs/connect-your-agent.md.",
        );
    }
    if method == Method::POST
        && let Err(error) = prepare_post(&mut request).await
    {
        return error.into_response();
    }
    mount.service.handle(request).await.map(Body::new)
}

fn unauthorized(method: &Method) -> Response {
    respond_error(
        method,
        StatusCode::UNAUTHORIZED,
        ErrorCodes::UNAUTHORIZED,
        "Authentication required",
    )
}

fn internal_error(method: &Method, uri: &Uri, error: impl std::fmt::Display) -> Response {
    tracing::error!(%error, "unhandled error serving {uri}");
    respond_error(
        method,
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCodes::INTERNAL_ERROR,
        "Internal server error",
    )
}

impl<H> McpMount<H> {
    fn check_authority(&self, request: &Request) -> Result<(), String> {
        let host = match request.headers().get(header::HOST) {
            Some(raw) => std::str::from_utf8(raw.as_bytes()).ok(),
            None => request.uri().authority().map(Authority::as_str),
        };
        let host = host
            .and_then(extract_hostname)
            .map(compat::lowercase)
            .ok_or("Invalid Host header: (malformed or missing)")?;
        if !self.hosts.contains(&host) {
            return Err(format!("Invalid Host: {host}"));
        }
        if let Some(raw) = request.headers().get(header::ORIGIN) {
            let host = std::str::from_utf8(raw.as_bytes())
                .ok()
                .and_then(origin_host)
                .ok_or("Invalid Origin header: (unparseable)")?;
            if !self.origin_hosts.contains(&host) {
                return Err(format!("Invalid Origin host: {host}"));
            }
        }
        Ok(())
    }
}

fn extract_hostname(raw: &str) -> Option<&str> {
    if raw.is_empty()
        || raw
            .chars()
            .any(|c| compat::is_whitespace(c) || "/@?#".contains(c))
    {
        return None;
    }
    let split = if raw.starts_with('[') {
        raw.find(']').filter(|end| *end > 1)? + 1
    } else {
        raw.find(':').unwrap_or(raw.len())
    };
    let (host, suffix) = raw.split_at(split);
    // The SDK ignores the port value and checks decimal digits by UTF-16 code unit.
    let valid_suffix = suffix.is_empty()
        || suffix.strip_prefix(':').is_some_and(|port| {
            port.chars().all(|c| {
                c.is_ascii_digit() || compat::to_int_or_null(c.encode_utf8(&mut [0; 4])).is_some()
            })
        });
    (!host.is_empty() && valid_suffix).then_some(host)
}

fn origin_host(raw: &str) -> Option<String> {
    let origin = raw.parse::<Uri>().ok()?;
    origin.scheme()?;
    origin
        .host()
        .filter(|host| !host.is_empty())
        .map(compat::lowercase)
}

fn rmcp_host_syntax_is_valid(request: &Request) -> bool {
    match request.headers().get(header::HOST) {
        Some(host) => host
            .to_str()
            .is_ok_and(|host| Authority::try_from(host).is_ok()),
        None => request.uri().authority().is_some(),
    }
}

fn accepts_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|range| media_type(range).eq_ignore_ascii_case("text/event-stream"))
}

fn media_type(header: &str) -> &str {
    header
        .split_once(';')
        .map_or(header, |(media, _)| media)
        .trim()
}

#[derive(Debug, thiserror::Error)]
enum McpPostError {
    #[error("{0}")]
    BadRequest(String),
    #[error("Request body exceeds the maximum of {MAX_REQUEST_BODY_BYTES} bytes.")]
    TooLarge,
}

impl IntoResponse for McpPostError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        };
        (
            status,
            [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")],
            self.to_string(),
        )
            .into_response()
    }
}

async fn prepare_post(request: &mut Request) -> Result<(), McpPostError> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("*/*");
    if !media_type(content_type).eq_ignore_ascii_case("application/json") {
        return Err(McpPostError::BadRequest(format!(
            "Invalid message: Unsupported content-type: {content_type}"
        )));
    }
    let bytes = receive_body_capped(request, MAX_REQUEST_BODY_BYTES)
        .await
        .map_err(|_| {
            McpPostError::BadRequest("Invalid message: Could not read request body".into())
        })?
        .ok_or(McpPostError::TooLarge)?;
    let raw = std::str::from_utf8(&bytes)
        .map_err(|_| McpPostError::BadRequest("Invalid message: Invalid UTF-8".into()))?;
    let mut tree = JsonTree::parse(raw)
        .or_else(|error| JsonTree::parse(&quote_bare_keys(raw)).map_err(|_| error))
        .map_err(|error| {
            let detail = match error {
                JsonTreeError::Syntax(position) if position == compat::utf16_len(raw) => {
                    "Cannot read Json element because of unexpected end of the input at path: $"
                }
                _ => "Cannot read Json element at path: $",
            };
            McpPostError::BadRequest(format!(
                "Error handling message {raw}: {detail}\nJSON input: {raw}"
            ))
        })?;
    if exceeds_depth(&tree, 1) {
        return Err(McpPostError::BadRequest(
            "Invalid message: JSON nesting exceeds 127 containers".into(),
        ));
    }
    if matches!(tree, JsonTree::Array(_)) {
        return Err(McpPostError::BadRequest(format!(
            "Error handling message {raw}: Element class kotlinx.serialization.json.JsonArray is not a JsonObject"
        )));
    }
    request
        .extensions_mut()
        .insert(McpArguments(keep_arguments(&mut tree)));
    let canonical = tree
        .compact()
        .map_err(|_| McpPostError::BadRequest("Invalid message: Could not encode JSON".into()))?;
    // POST accepts every Accept value. rmcp needs both response media types advertised.
    request.headers_mut().insert(header::ACCEPT, POST_ACCEPT);
    request.headers_mut().remove(header::CONTENT_LENGTH);
    *request.body_mut() = Body::from(canonical);
    Ok(())
}

fn keep_arguments(tree: &mut JsonTree) -> Option<JsonTree> {
    let JsonTree::Object(message) = tree else {
        return None;
    };
    if !matches!(message.get(&JsonText::from("method")),
        Some(JsonTree::String(method) | JsonTree::Literal(method)) if *method == JsonText::from("tools/call"))
    {
        return None;
    }
    let JsonTree::Object(params) = message.get_mut(&JsonText::from("params"))? else {
        return None;
    };
    let arguments = params.get_mut(&JsonText::from("arguments"))?;
    // rmcp cannot decode lone UTF-16 surrogates. Preserve the actual value in this request's
    // extensions, but keep the array shape visible so rmcp can dispatch its invalid-params case.
    if matches!(arguments.compact(), Err(JsonTreeError::InvalidUnicode(_))) {
        let placeholder = if matches!(arguments, JsonTree::Array(_)) {
            JsonTree::Array(Vec::new())
        } else {
            JsonTree::Null
        };
        Some(std::mem::replace(arguments, placeholder))
    } else {
        Some(arguments.clone())
    }
}

fn quote_bare_keys(raw: &str) -> String {
    // The shared tree reader expects quoted keys. Only rewrite bare tokens followed by a
    // colon outside strings, leaving actual argument values and their spellings untouched.
    let mut output = String::with_capacity(raw.len());
    let mut source = raw.char_indices().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some((index, ch)) = source.next() {
        output.push(ch);
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            continue;
        }
        if !matches!(ch, '{' | ',') {
            continue;
        }
        let after_delimiter = &raw[index + 1..];
        let key = after_delimiter.trim_start_matches([' ', '\t', '\n', '\r']);
        let start = raw.len() - key.len();
        let end = key
            .find(|c: char| c <= ' ' || "\"\\,:{}[]".contains(c))
            .unwrap_or(key.len());
        if end > 0
            && key[end..]
                .trim_start_matches([' ', '\t', '\n', '\r'])
                .starts_with(':')
        {
            output.push_str(&raw[index + 1..start]);
            output.push('"');
            output.push_str(&key[..end]);
            output.push('"');
            while source.next_if(|(i, _)| *i < start + end).is_some() {}
        }
    }
    output
}

fn exceeds_depth(value: &JsonTree, depth: usize) -> bool {
    // Match serde_json's remaining-depth check before its typed parse, even in unused fields.
    match value {
        JsonTree::Array(items) => depth == 128 || items.iter().any(|v| exceeds_depth(v, depth + 1)),
        JsonTree::Object(items) => {
            depth == 128 || items.values().any(|v| exceeds_depth(v, depth + 1))
        }
        _ => false,
    }
}
