//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/PageWriteRoutes.kt`.

use std::net::IpAddr;

use axum::Router;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{post, put};
use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, request::Parts};
use plainbase_domain::content::{DecodeResult, Nfc, PercentCoding, TreePath};
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::{RootName, ServerTopLevel};
use plainbase_domain::service::{AssetWriteOutcome, CitationFactory, SaveRequest, SaveResult};
use plainbase_protocol::rest::{
    AssetUploadResponse, DegradedToProposalResponse, PageExistsBody, PageExistsEnvelope,
    UnsupportedEditBody, UnsupportedEditEnvelope, WriteWire, to_wire, unsupported_edit_code,
};
use plainbase_protocol::{ErrorCodes, ProposalStatusWire};

use super::page_routes::{MissingAdmission, page_request_uri};
use super::{
    AmbiguityRemedy, PrincipalRefusal, RequestBodyError, api_not_found, decode_query_component,
    enforce_csrf, guarded_failure, is_bidi_control, page_id, pinned_root_or_refuse,
    receive_body_capped, resolve_or_refuse, respond_body_too_large, respond_error,
    respond_head_aware, respond_rest, respond_unhandled_route_error, take_media_range,
};
use crate::csrf_guard::{NO_REQUEST_AUTHORITY, request_authority};
use crate::{Admitted, LocalAuthority, OriginRequest, RouteState, Services};

const CITATIONS: CitationFactory = CitationFactory;

/// Register the raw page save and asset upload handlers alongside the page reads.
pub fn page_write_routes() -> Router<RouteState> {
    let page = format!("/{}/v1/pages/{{id}}", ServerTopLevel::API);
    Router::new()
        .route(
            &page,
            put(|State(state), request| write(state, request, WriteKind::Page)),
        )
        .route(
            &format!("{page}/assets"),
            post(|State(state), request| write(state, request, WriteKind::Asset))
                .fallback(api_not_found),
        )
}

#[derive(Clone, Copy)]
enum WriteKind {
    Page,
    Asset,
}

enum WriteTarget {
    Page { base_hash: String },
    Asset { filename: String },
}

struct PreparedWrite {
    principal: Principal,
    id: PageId,
    root: Option<RootName>,
    target: WriteTarget,
}

async fn write(state: RouteState, request: Request, kind: WriteKind) -> Response {
    let uri = page_request_uri(&request).clone();
    let (parts, body) = request.into_parts();
    let method = parts.method.clone();
    let Some(admitted) = parts.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let blocking = state.blocking().clone();
    let pre_body_uri = uri.clone();
    let prepare_state = state.clone();
    let prepared = blocking
        .run(&admitted, move |services| {
            let prepared = prepare_write(services, &prepare_state, &parts, &pre_body_uri, kind)?;
            Ok::<_, Box<Response>>((prepared, parts))
        })
        .await;
    let (
        PreparedWrite {
            principal,
            id,
            root,
            target,
        },
        parts,
    ) = match prepared {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(response)) => return *response,
        Err(error) => return respond_unhandled_route_error(&method, &uri, &error),
    };
    let transport = &state.inputs().transport;
    let cap = match target {
        WriteTarget::Page { .. } => transport.max_write_body_bytes,
        WriteTarget::Asset { .. } => transport.max_asset_bytes,
    };
    let mut request = Request::from_parts(parts, body);
    let bytes = match receive_write_body(&mut request, cap, &uri).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };

    let (write_method, write_uri) = (method.clone(), uri.clone());
    blocking
        .run(&admitted, move |services| {
            let method = &write_method;
            let uri = &write_uri;
            let result = match target {
                WriteTarget::Page { base_hash } => {
                    let submitted_hash = CITATIONS.content_hash(&bytes);
                    let save = SaveRequest::new(id, base_hash, bytes, root);
                    services
                        .mutate()
                        .save(&principal, save)
                        .map(|result| respond_saved_page(method, uri, id, result, &submitted_hash))
                }
                WriteTarget::Asset { filename } => services
                    .mutate()
                    .write_asset(
                        &principal,
                        id,
                        &filename,
                        &bytes,
                        &|bytes| CITATIONS.content_hash(bytes),
                        root.as_ref(),
                    )
                    .map(|outcome| respond_uploaded_asset(method, uri, id, outcome)),
            };
            result.unwrap_or_else(|error| {
                guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error)
            })
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

fn prepare_write(
    services: &Services,
    state: &RouteState,
    request: &Parts,
    uri: &Uri,
    kind: WriteKind,
) -> Result<PreparedWrite, Box<Response>> {
    let method = &request.method;
    let headers = &request.headers;
    let peer = request
        .extensions
        .get::<IpAddr>()
        .map_or_else(String::new, ToString::to_string);
    let resolved = resolve_or_refuse(services, headers, &peer)
        .map_err(|error| Box::new(error.respond(method, uri)))?;
    let authority = request_authority(headers, request.extensions.get::<LocalAuthority>().copied());
    let (request_host, request_port) = authority
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map_or(NO_REQUEST_AUTHORITY, |(host, port)| (host.as_str(), *port));
    let csrf = enforce_csrf(
        services,
        &OriginRequest {
            headers,
            socket_peer: &peer,
            request_host,
            request_port,
            trusted_proxy_cidrs: state.inputs().trusted_proxy_cidrs(),
        },
        &resolved,
    );
    // A malformed explicit port only reaches the HTTP error boundary after a valid CSRF token.
    if let (Err(PrincipalRefusal::CrossOrigin), Err(error)) = (&csrf, authority) {
        return Err(Box::new(respond_unhandled_route_error(method, uri, &error)));
    }
    csrf.map_err(|error| Box::new(error.respond(method, uri)))?;

    let path = request.uri.path();
    let segment = match kind {
        WriteKind::Page => path.rsplit('/').next(),
        WriteKind::Asset => path
            .strip_suffix("/assets")
            .and_then(|path| path.rsplit('/').next()),
    };
    let path_id = segment.and_then(|segment| decode_query_component(segment, false).ok());
    let id = page_id(method, uri, path_id.as_deref())?;
    // Check the pin's grammar before reading the body. Only the guarded facade checks ownership.
    let root = pinned_root_or_refuse(method, uri)?.root;
    let refusal = |status, code, message| Box::new(respond_error(method, status, code, message));
    let target = match kind {
        WriteKind::Asset => {
            let filename = asset_filename(uri).ok_or_else(|| refusal(
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_ASSET_REQUEST,
                "filename must be a single valid, non-`.md`, non-reserved name (see ?filename=)",
            ))?;
            WriteTarget::Asset { filename }
        }
        WriteKind::Page => {
            if !has_markdown_content_type(headers) {
                return Err(refusal(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    ErrorCodes::UNSUPPORTED_MEDIA_TYPE,
                    "PUT requires Content-Type: text/markdown (the raw document bytes)",
                ));
            }
            let base_hash = parse_if_match_base_hash(headers).ok_or_else(|| refusal(
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_BASE_HASH,
                "If-Match must be a strong entity-tag \"sha256:<64 lowercase hex>\" (the base_hash you last saw)",
            ))?;
            WriteTarget::Page {
                base_hash: base_hash.to_owned(),
            }
        }
    };
    Ok(PreparedWrite {
        principal: resolved.principal,
        id,
        root,
        target,
    })
}

fn respond_saved_page(
    method: &Method,
    uri: &Uri,
    id: PageId,
    result: SaveResult,
    submitted_hash: &str,
) -> Response {
    match result {
        SaveResult::PageNotFound => respond_page_not_found(method, id),
        SaveResult::IdMismatch => respond_unsupported_edit(method, uri, "id"),
        SaveResult::Written(outcome) => match to_wire(&outcome, submitted_hash) {
            Ok(wire) => respond_write_wire(method, uri, &wire),
            Err(error) => respond_unhandled_route_error(method, uri, &error),
        },
        SaveResult::DegradedToProposal {
            proposal_id,
            unified_diff,
        } => respond_rest(
            method,
            StatusCode::ACCEPTED,
            &DegradedToProposalResponse::new(
                proposal_id.value().to_owned(),
                ProposalStatusWire::PENDING.to_owned(),
                unified_diff,
            ),
        )
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error)),
        SaveResult::DegradeStaleBase => respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::STALE_BASE,
            "The base you proposed against is no longer current; re-read the page and re-propose.",
        ),
    }
}

fn respond_uploaded_asset(
    method: &Method,
    uri: &Uri,
    id: PageId,
    outcome: AssetWriteOutcome,
) -> Response {
    match outcome {
        AssetWriteOutcome::Created {
            url,
            path,
            content_hash,
        } => respond_rest(
            method,
            StatusCode::CREATED,
            &AssetUploadResponse {
                url,
                path: path.to_string(),
                content_hash,
            },
        )
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error)),
        AssetWriteOutcome::WrittenButUnindexed(path) => {
            tracing::error!("asset written but rebuild failed for '{path}'; bytes are durable");
            respond_error(
                method,
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCodes::CONTENT_UNREADABLE,
                "The asset was written to disk but the index update failed; it will become reachable after the next rebuild.",
            )
        }
        AssetWriteOutcome::Exists(path) => respond_asset_exists(method, uri, &path),
        AssetWriteOutcome::PageMissing => respond_page_not_found(method, id),
        AssetWriteOutcome::Rejected(reason) => {
            tracing::warn!("Refusing asset upload for page {id}: {reason}");
            respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_PATH,
                "The asset location cannot hold content",
            )
        }
        AssetWriteOutcome::Unreadable => respond_error(
            method,
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCodes::CONTENT_UNREADABLE,
            "The asset could not be written to disk; nothing was written. Retry.",
        ),
    }
}

fn respond_page_not_found(method: &Method, id: PageId) -> Response {
    respond_error(
        method,
        StatusCode::NOT_FOUND,
        ErrorCodes::PAGE_NOT_FOUND,
        &format!("No page with id {}", id.value()),
    )
}

const FOLDER_META_NAME: &str = "_folder.yaml";
// Apply the filesystem's common NAME_MAX to the final NFC UTF-8 bytes.
const ASSET_FILENAME_MAX_BYTES: usize = 255;
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];
const WINDOWS_INVALID_CHARS: &str = "<>:\"|?*";

/// Decode the raw filename once and validate the exact segment the content store will receive.
#[must_use]
pub fn asset_filename(uri: &Uri) -> Option<String> {
    let raw = uri
        .query()?
        .split('&')
        .take(1000)
        .filter_map(|field| field.split_once('='))
        .find(|(key, _)| kt::trim(key).eq_ignore_ascii_case("filename"))?
        .1;
    // Form-style spaces apply to bare pluses only. `%2B` must survive as a literal plus.
    let DecodeResult::Success(decoded) =
        PercentCoding::decode_once(&kt::trim(raw).replace('+', " "), false)
    else {
        return None;
    };
    let name = Nfc::normalize(&decoded);
    (name.len() <= ASSET_FILENAME_MAX_BYTES && is_valid_asset_segment(&name)).then_some(name)
}

fn is_valid_asset_segment(name: &str) -> bool {
    if kt::is_blank(name)
        || matches!(name, "." | "..")
        || name.chars().any(is_invalid_asset_character)
    {
        return false;
    }
    // Windows strips trailing dots and spaces and treats the stem before the first dot as a device.
    if name.ends_with(['.', ' ']) {
        return false;
    }
    let stem = name.split_once('.').map_or(name, |(stem, _)| stem);
    if WINDOWS_RESERVED_NAMES.contains(&kt::uppercase(stem).as_str()) {
        return false;
    }
    // Markdown would become a page and the metadata sidecar would be skipped. The rooted content
    // policy decides hidden names and the store enforces ignore rules and containment.
    !name
        .rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("md"))
        && !name.eq_ignore_ascii_case(FOLDER_META_NAME)
}

fn is_invalid_asset_character(character: char) -> bool {
    matches!(character, '/' | '\\')
        || character.is_control()
        || is_bidi_control(character)
        || WINDOWS_INVALID_CHARS.contains(character)
}

/// Reuse the page-exists envelope when an asset already occupies the target path.
pub fn respond_asset_exists(method: &Method, uri: &Uri, path: &TreePath) -> Response {
    let envelope = PageExistsEnvelope {
        error: PageExistsBody {
            code: ErrorCodes::PAGE_EXISTS.to_owned(),
            message: format!("An asset already exists at {path}"),
            path: path.to_string(),
        },
    };
    respond_rest(method, StatusCode::CONFLICT, &envelope)
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error))
}

/// Extract the bare hash from a single strong tag. Matching it against disk belongs to the save.
#[must_use]
pub fn parse_if_match_base_hash(headers: &HeaderMap) -> Option<&str> {
    let tag = headers.get(header::IF_MATCH)?.to_str().ok()?;
    let hash = tag.strip_prefix('"')?.strip_suffix('"')?;
    let hex = hash.strip_prefix("sha256:")?;
    (hex.len() == 64
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
    .then_some(hash)
}

/// Respond with the immutable frontmatter identity refusal before entering the save pipeline.
pub fn respond_unsupported_edit(method: &Method, uri: &Uri, field: &str) -> Response {
    let code = match unsupported_edit_code(field) {
        Ok(code) => code,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    let envelope = UnsupportedEditEnvelope {
        error: UnsupportedEditBody {
            code: code.to_owned(),
            field: field.to_owned(),
            message: "The submitted body's frontmatter id does not match the page id \u{2014} identity is immutable.".to_owned(),
        },
    };
    respond_rest(method, StatusCode::UNPROCESSABLE_ENTITY, &envelope)
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error))
}

/// Send an already encoded write outcome with its wire status and content type.
pub fn respond_write_wire(method: &Method, uri: &Uri, wire: &WriteWire) -> Response {
    match StatusCode::from_u16(wire.status) {
        Ok(status) => {
            let body = wire.encode().to_owned();
            let headers = [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                ),
                (header::CONTENT_LENGTH, HeaderValue::from(body.len())),
            ];
            respond_head_aware(method, (status, headers, body).into_response())
        }
        Err(error) => respond_unhandled_route_error(method, uri, &error),
    }
}

pub(super) fn has_markdown_content_type(headers: &HeaderMap) -> bool {
    let Some(value) = headers.get(header::CONTENT_TYPE) else {
        return false;
    };
    let field = kt::decode_to_string(value.as_bytes());
    let mut field = field.as_str();
    let mut media = "";
    // The request content-type parser takes the last media range and ignores its parameters here.
    while !field.is_empty() {
        media = take_media_range(&mut field, |_, _| {});
    }
    media.split_once('/').is_some_and(|(kind, subtype)| {
        kt::trim(kind).eq_ignore_ascii_case("text")
            && kt::trim(subtype).eq_ignore_ascii_case("markdown")
    })
}

pub(super) async fn receive_write_body(
    request: &mut Request,
    limit: i64,
    uri: &Uri,
) -> Result<Vec<u8>, Box<Response>> {
    match receive_body_capped(request, limit).await {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => Err(Box::new(respond_body_too_large(limit))),
        Err(RequestBodyError::Short(error)) => {
            tracing::debug!(error = %kt::error_chain(&error), "rejected short request body {uri}");
            Err(Box::new(error.into_response()))
        }
        Err(RequestBodyError::Read(error)) => Err(Box::new(respond_unhandled_route_error(
            request.method(),
            uri,
            &error,
        ))),
    }
}
