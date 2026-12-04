//! HTTP endpoint for creating pages directly or through a proposal.

use std::net::IpAddr;
use std::sync::{Arc, LazyLock};

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::any;
use http::{HeaderMap, Method, StatusCode, Uri, header, request::Parts};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::principal::Principal;
use plainbase_domain::render::HeadingSlugger;
use plainbase_domain::root::{Permalink, RootName, RootedPath, ServerTopLevel};
use plainbase_domain::service::{CreateIntent, CreateOutcome, ServiceError, WriteOrigin};
use plainbase_protocol::rest::{
    CreatePageRequest, CreatedButUnindexedResponse, CreatedResponse, DegradedToProposalResponse,
    PageExistsBody, PageExistsEnvelope, WriteWarning, WriteWarningCode,
};
use plainbase_protocol::{ErrorCodes, ProposalStatusWire, decode_rest, wire_utf8};
use regex::bytes::Regex;
use serde::Serialize;

use super::page_routes::{MissingAdmission, page_request_uri};
use super::page_write_routes::receive_write_body;
use super::{
    AmbiguityRemedy, PrincipalRefusal, api_not_found, compose_document, decode_query_component,
    enforce_csrf, guarded_failure, invalid_typed_create_field, is_bidi_control, resolve_or_refuse,
    respond_body_too_large, respond_error, respond_rest, respond_unhandled_route_error,
    set_content_hash_etag, strict_utf8_decode,
};
use crate::csrf_guard::{NO_REQUEST_AUTHORITY, request_authority};
use crate::{Admitted, LocalAuthority, OriginRequest, RouteInputs, RouteState, Services};

const REINDEX_DEFERRED_MESSAGE: &str =
    "Saved to disk; search/history update deferred to next startup reconciliation.";

/// Register server-composed page creation. Collision checks and exclusive writes belong to the
/// serialized write pipeline, which also publishes the page before a clean 201.
pub fn page_create_routes() -> Router<RouteState> {
    Router::new().route(
        &format!("/{}/v1/pages", ServerTopLevel::API),
        any(api_not_found).post(create_page),
    )
}

#[derive(Clone)]
struct RawCreateUri(Uri);

/// Wrap the assembled routes before the HTTP layers to match decoded create path segments.
pub fn with_create_route_matching(routes: Router) -> Router {
    Router::new()
        .fallback_service(routes)
        .layer(middleware::from_fn(match_create_path))
}

async fn match_create_path(mut request: Request, next: Next) -> Response {
    if request.method() == Method::POST
        && let Some(uri) = create_match_uri(request.uri())
    {
        let raw = page_request_uri(&request).clone();
        *request.uri_mut() = uri;
        request.extensions_mut().insert(RawCreateUri(raw));
    }
    next.run(request).await
}

fn create_match_uri(uri: &Uri) -> Option<Uri> {
    let path = uri.path();
    if uri.scheme().is_some()
        || uri.authority().is_some()
        || path.ends_with('/')
        || (!path.contains("//") && !path.contains('%'))
    {
        return None;
    }
    // To match existing URLs, split at literal slashes before decoding and skip empty interior
    // segments. A trailing slash remains significant.
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    for expected in [ServerTopLevel::API, "v1", "pages"] {
        if decode_query_component(segments.next()?, false).ok()? != expected {
            return None;
        }
    }
    if segments.next().is_some() {
        return None;
    }
    let mut target = format!("/{}/v1/pages", ServerTopLevel::API);
    if let Some(query) = uri.query() {
        target.push('?');
        target.push_str(query);
    }
    target.parse().ok()
}

async fn create_page(State(state): State<RouteState>, request: Request) -> Response {
    let uri = request
        .extensions()
        .get::<RawCreateUri>()
        .map_or_else(|| page_request_uri(&request), |raw| &raw.0)
        .clone();
    let (parts, body) = request.into_parts();
    let method = parts.method.clone();
    let Some(admitted) = parts.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let blocking = state.blocking().clone();
    let prepare_uri = uri.clone();
    let prepare_state = state.clone();
    let (parts, principal) = match blocking
        .run(&admitted, move |services| -> Result<_, Box<Response>> {
            let principal = prepare_create(services, prepare_state.inputs(), &parts, &prepare_uri)?;
            Ok((parts, principal))
        })
        .await
    {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(response)) => return *response,
        Err(error) => return respond_unhandled_route_error(&method, &uri, &error),
    };

    let cap = state.inputs().transport.max_write_body_bytes;
    let mut request = Request::from_parts(parts, body);
    let bytes = match receive_write_body(&mut request, cap, &uri).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };

    blocking
        .run(&admitted, {
            let (method, uri) = (method.clone(), uri.clone());
            move |services| {
                finish_create(services, state.inputs(), &principal, &method, &uri, &bytes)
            }
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

fn prepare_create(
    services: &Services,
    inputs: &RouteInputs,
    request: &Parts,
    uri: &Uri,
) -> Result<Principal, Box<Response>> {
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
            trusted_proxy_cidrs: inputs.trusted_proxy_cidrs(),
        },
        &resolved,
    );
    // A malformed explicit port reaches the error boundary only after a valid CSRF token.
    if let (Err(PrincipalRefusal::CrossOrigin), Err(error)) = (&csrf, authority) {
        return Err(Box::new(respond_unhandled_route_error(method, uri, &error)));
    }
    csrf.map_err(|error| Box::new(error.respond(method, uri)))?;

    if !has_json_content_type(headers) {
        return Err(Box::new(respond_error(
            method,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCodes::UNSUPPORTED_MEDIA_TYPE,
            "POST requires Content-Type: application/json",
        )));
    }
    Ok(resolved.principal)
}

fn has_json_content_type(headers: &HeaderMap) -> bool {
    let mut fields = headers.get_all(header::CONTENT_TYPE).into_iter();
    let Some(field) = fields.next().filter(|_| fields.next().is_none()) else {
        return false;
    };
    // A Content-Type is a single media type. A comma is data only inside a quoted parameter.
    static JSON_MEDIA_TYPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i-u)\A[ \t]*application/json",
            r"(?:[ \t]*;[ \t]*(?:[!#$%&'*+.^_|~0-9a-z\x60-]+=",
            r#"(?:[!#$%&'*+.^_|~0-9a-z\x60-]+|"(?:[\t !\x23-\x5b\x5d-\x7e\x80-\xff]|\\[\t \x21-\x7e\x80-\xff])*"))?)*"#,
            r"[ \t]*\z",
        ))
        .expect("literal JSON media type expression")
    });
    JSON_MEDIA_TYPE.is_match(field.as_bytes())
}

fn finish_create(
    services: &Services,
    inputs: &RouteInputs,
    principal: &Principal,
    method: &Method,
    uri: &Uri,
    body: &[u8],
) -> Response {
    let invalid = |message: &str| {
        respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_CREATE_REQUEST,
            message,
        )
    };
    // Malformed UTF-8 and DTO errors receive the same refusal. The root must be supplied explicitly.
    let Some(request) =
        strict_utf8_decode(body).and_then(|text| decode_rest::<CreatePageRequest>(text).ok())
    else {
        return invalid("Request body must be JSON: {root, title, folder?, slug?, body?, type?}");
    };
    let slug = request.slug.as_ref().map(|slug| slug.0.as_slice());
    let body = request.body.as_ref().map(|body| body.0.as_slice());
    let kind = request.r#type.as_ref().map(|kind| kind.0.as_slice());
    if is_blank_utf16(&request.title.0) {
        return invalid("title is required and must be non-blank");
    }
    // Controls can break the frontmatter. Keep the original title and slug diagnostics first,
    // even when the caller also opts into typed metadata.
    if let Some(field) = control_char_field(&request.title.0, slug) {
        return invalid(&format!(
            "{field} must not contain control characters (newline, CR, tab, …)"
        ));
    }
    // Check the original UTF-16 units so escaped lone surrogates reach field-specific validation.
    if let Some(kind) = kind
        && let Some(field) = invalid_typed_create_field(&request.title.0, slug, kind, body)
    {
        let message = match field {
            "body" => "body must not contain unpaired Unicode surrogates".to_owned(),
            "type" if is_blank_utf16(kind) => "type must be non-blank".to_owned(),
            _ => format!(
                "{field} must not contain ISO control characters, U+FFFE/U+FFFF, U+2028/U+2029, or unpaired Unicode surrogates"
            ),
        };
        return invalid(&message);
    }
    // Existing names may contain controls. Client-supplied folders have a stricter boundary
    // because controls and directional overrides can misrepresent the rendered path.
    if request.folder.0.iter().copied().any(|unit| {
        is_iso_control(unit) || char::from_u32(u32::from(unit)).is_some_and(is_bidi_control)
    }) {
        return invalid(
            "folder must not contain control characters (NUL, newline, CR, tab, …) or bidi overrides",
        );
    }

    // Unknown names are malformed input. Resolve the declared root before the guarded write,
    // where the editability check would otherwise report an unknown root as read-only.
    let raw_root = wire_utf8(&request.root);
    let Some(root) = RootName::of(&raw_root).filter(|root| inputs.registry.by_name(root).is_some())
    else {
        return respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_ROOT,
            &format!("Unknown root: '{raw_root}'"),
        );
    };
    let invalid_folder = || {
        let raw = wire_utf8(&request.folder);
        invalid(&format!(
            "folder is not a valid content-relative path: '{raw}'"
        ))
    };
    let folder_units = request.folder.0.as_slice();
    let top_level = folder_units.is_empty();
    let dot = u16::from(b'.');
    // Check path syntax on the original UTF-16 units. The folder control check already rejected NUL.
    if !top_level
        && folder_units
            .split(|unit| *unit == u16::from(b'/'))
            .any(|segment| segment.is_empty() || segment == [dot] || segment == [dot; 2])
    {
        return invalid_folder();
    }

    // A legacy lone surrogate is a separator discarded by the slugger. Keep the original
    // units for composition, where the UTF-8 encoder emits '?'.
    let slug_intent = wire_utf8(request.slug.as_ref().unwrap_or(&request.title));
    let filename = format!(
        "{}.md",
        HeadingSlugger::slugify(&slug_intent, HeadingSlugger::PAGE_FALLBACK)
    );
    if kind.is_some() && matches!(filename.as_str(), "index.md" | "log.md") {
        return invalid(&format!(
            "Type-bearing concepts cannot use {filename}; choose another title or supply a non-reserved slug"
        ));
    }
    let id = services.id_provider().next();
    let units: Vec<_> = id.value().encode_utf16().collect();
    let bytes = match compose_document(&units, &request.title.0, slug, body, kind) {
        Ok(bytes) => bytes,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    // The frontmatter can push a request that fit the stream cap over the on-disk byte cap.
    let cap = inputs.transport.max_write_body_bytes;
    if bytes.len() as u64 > u64::try_from(cap).unwrap_or_default() {
        return respond_body_too_large(cap);
    }

    let folder = if top_level {
        None
    } else {
        // Substituting for an unpaired surrogate could send the write to a different folder.
        let Some(path) = request
            .folder
            .to_utf8()
            .ok()
            .and_then(|raw| TreePath::of(&raw))
        else {
            return invalid_folder();
        };
        Some(path)
    };
    let path = match TreePath::child_of(folder.as_ref(), &filename) {
        Ok(path) => path,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    let target = RootedPath {
        root: root.clone(),
        path: path.clone(),
    };
    let intent = CreateIntent {
        page_id: id,
        root,
        path,
        bytes,
        author: None,
        committer: None,
    };
    // The facade owns authorization and agent degradation. Leave path and URL conflict detection
    // under the pipeline's write monitor so concurrent creates cannot both pass a pre-check.
    match services
        .mutate()
        .create(principal, intent, WriteOrigin::DirectPut)
    {
        Ok(CreateOutcome::DirectCreated(outcome)) => {
            respond_create_outcome(method, uri, outcome, &target, id, || {
                services.read().current_snapshot(principal, &id.value())
            })
        }
        Ok(CreateOutcome::DegradedToProposal {
            proposal_id,
            unified_diff,
        }) => encode(
            method,
            uri,
            StatusCode::ACCEPTED,
            &DegradedToProposalResponse::new(
                proposal_id.value(),
                ProposalStatusWire::PENDING.to_owned(),
                unified_diff,
            ),
        ),
        Ok(CreateOutcome::InvalidContent(message)) => respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_CREATE_CONTENT,
            &message,
        ),
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

fn control_char_field(title: &[u16], slug: Option<&[u16]>) -> Option<&'static str> {
    if title.iter().copied().any(is_iso_control) {
        Some("title")
    } else if slug.is_some_and(|slug| slug.iter().copied().any(is_iso_control)) {
        Some("slug")
    } else {
        None
    }
}

fn is_iso_control(unit: u16) -> bool {
    matches!(unit, 0x0000..=0x001f | 0x007f..=0x009f)
}

fn is_blank_utf16(value: &[u16]) -> bool {
    value
        .iter()
        .copied()
        .all(|unit| char::from_u32(u32::from(unit)).is_some_and(compat::is_whitespace))
}

#[derive(Debug, thiserror::Error)]
#[error("create produced an edit-only outcome: {0}")]
struct EditOnlyOutcome(&'static str);

fn respond_create_outcome(
    method: &Method,
    uri: &Uri,
    outcome: WriteOutcome,
    target: &RootedPath,
    id: PageId,
    snapshot: impl FnOnce() -> Result<Arc<PageIndex>, ServiceError>,
) -> Response {
    match outcome {
        WriteOutcome::Written { new_hash, commit } => {
            with_create_etag(method, uri, new_hash, |content_hash| match snapshot() {
                Ok(snapshot) => {
                    let created = created_identity(target, id, &snapshot);
                    encode(
                        method,
                        uri,
                        StatusCode::CREATED,
                        &CreatedResponse {
                            id: created.id.value(),
                            url: created.url,
                            content_hash,
                            commit,
                        },
                    )
                }
                Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
            })
        }
        WriteOutcome::WrittenButUnindexed { new_hash, .. } => {
            // The durable bytes keep their hash. Until publication there is no canonical URL
            // for the client to follow, so the response keeps the URL explicitly null.
            with_create_etag(method, uri, new_hash, |content_hash| {
                encode(
                    method,
                    uri,
                    StatusCode::CREATED,
                    &CreatedButUnindexedResponse {
                        id: id.value(),
                        url: None,
                        content_hash,
                        commit: None,
                        warning: WriteWarning {
                            code: WriteWarningCode::REINDEX_DEFERRED.to_owned(),
                            message: REINDEX_DEFERRED_MESSAGE.to_owned(),
                        },
                    },
                )
            })
        }
        WriteOutcome::AlreadyExists { path } => respond_create_conflict(
            method,
            uri,
            ErrorCodes::PAGE_EXISTS,
            format!("A page already exists at {path}"),
            path.value(),
        ),
        WriteOutcome::InvalidLocation { reason } => respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_CREATE_REQUEST,
            &format!("The requested folder cannot hold content: {reason}"),
        ),
        // URL space belongs to the requested root; name that root in the conflict.
        WriteOutcome::SlugConflict { url_path } => respond_create_conflict(
            method,
            uri,
            ErrorCodes::SLUG_CONFLICT,
            format!(
                "Another page already owns the canonical URL /{}/{url_path}",
                target.root
            ),
            url_path,
        ),
        WriteOutcome::Unreadable { .. } => respond_error(
            method,
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCodes::CONTENT_UNREADABLE,
            "The page could not be created on disk; nothing was written. Retry.",
        ),
        WriteOutcome::Conflict(_) => {
            respond_unhandled_route_error(method, uri, &EditOnlyOutcome("Conflict"))
        }
        WriteOutcome::UnsupportedEdit { .. } => {
            respond_unhandled_route_error(method, uri, &EditOnlyOutcome("UnsupportedEdit"))
        }
    }
}

fn respond_create_conflict(
    method: &Method,
    uri: &Uri,
    code: &str,
    message: String,
    path: String,
) -> Response {
    encode(
        method,
        uri,
        StatusCode::CONFLICT,
        &PageExistsEnvelope {
            error: PageExistsBody {
                code: code.to_owned(),
                message,
                path,
            },
        },
    )
}

fn encode(method: &Method, uri: &Uri, status: StatusCode, dto: &impl Serialize) -> Response {
    respond_rest(method, status, dto)
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error))
}

fn with_create_etag(
    method: &Method,
    uri: &Uri,
    hash: String,
    respond: impl FnOnce(String) -> Response,
) -> Response {
    // The hash is attached before the snapshot lookup, including if that lookup fails.
    let mut headers = HeaderMap::new();
    if let Err(error) = set_content_hash_etag(&mut headers, &hash) {
        return respond_unhandled_route_error(method, uri, &error);
    }
    let mut response = respond(hash);
    response.headers_mut().extend(headers);
    response
}

/// The page published at the create location and its server-authoritative URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CreatedIdentity {
    pub id: PageId,
    pub url: String,
}

/// Resolve by the written root and path, which identify the location even if the published page
/// carries a different id. A canonical URL incorporates slug overrides, Unicode encoding and
/// collision handling. Use the rooted permalink when the canonical URL is absent or the snapshot
/// lacks the location. Only a successfully published write calls this resolver.
pub fn created_identity(
    target: &RootedPath,
    minted: PageId,
    snapshot: &PageIndex,
) -> CreatedIdentity {
    let page = snapshot.by_path().get(target);
    let id = page.map_or(minted, |page| page.id);
    let url = page
        .and_then(|page| page.url())
        .unwrap_or_else(|| Permalink::of(&target.root, id));
    CreatedIdentity { id, url }
}
