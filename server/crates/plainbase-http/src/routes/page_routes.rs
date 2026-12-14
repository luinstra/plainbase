//! HTTP endpoints for reading pages by ID or path.

use std::net::IpAddr;
use std::sync::LazyLock;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{MethodRouter, any};
use http::{Method, StatusCode, Uri, request::Parts};
use plainbase_domain::root::ServerTopLevel;
use plainbase_domain::service::{PagePayload, ServiceError};
use plainbase_protocol::rest::PageHtmlResponse;
use plainbase_protocol::{ErrorCodes, PageMetadataResponse, PageResponse, ValidateLinksResponse};
use serde::Serialize;

use super::{
    AmbiguityRemedy, PageRepresentation, accept_page_representation, api_not_found,
    append_accept_vary, decode_query_component, decoded_tree_path, guarded_failure,
    markdown_cache_headers, page_id, pinned_root_or_refuse, principal_or_refuse, raw_path_after,
    respond_error, respond_markdown, respond_rest, respond_unhandled_route_error,
    set_content_hash_etag, split_root_tail,
};
use crate::{Admitted, RouteInputs, RouteState, Services};

static PAGE_PREFIX: LazyLock<String> =
    LazyLock::new(|| format!("/{}/v1/pages/", ServerTopLevel::API));
static BY_PATH_PREFIX: LazyLock<String> =
    LazyLock::new(|| format!("{}by-path/", PAGE_PREFIX.as_str()));

#[derive(Clone, Copy)]
enum PageRead {
    ByPath,
    ById(PageProjection),
}

#[derive(Clone, Copy)]
enum PageProjection {
    Full,
    Html,
    ValidateLinks,
    Metadata,
}

impl PageRead {
    fn route(self) -> MethodRouter<RouteState> {
        // Axum's implicit HEAD would otherwise run GET instead of the API fallback.
        any(api_not_found)
            .get(move |State(state), request| read_page(state, request, self))
            .head(api_not_found)
    }
}

/// Register full page, rendered HTML and metadata reads. Wrap the assembled
/// router with [`with_page_route_matching`] to preserve the API's path matching semantics.
/// The listener supplies the socket peer as an `IpAddr` request extension.
pub fn page_routes() -> Router<RouteState> {
    let path = |tail| format!("{}{tail}", PAGE_PREFIX.as_str());
    // The literal by-path segment outranks a page ID, and its tail can be empty.
    Router::new()
        .route(&path("by-path"), PageRead::ByPath.route())
        .route(BY_PATH_PREFIX.as_str(), PageRead::ByPath.route())
        .route(&path("by-path/{*path}"), PageRead::ByPath.route())
        .route(&path("{id}"), PageRead::ById(PageProjection::Full).route())
        .route(
            &path("{id}/html"),
            PageRead::ById(PageProjection::Html).route(),
        )
        .route(
            &path("{id}/metadata"),
            PageRead::ById(PageProjection::Metadata).route(),
        )
}

/// Register the agent's per-page link validation check.
pub fn validate_links_route() -> Router<RouteState> {
    Router::new().route(
        &format!("{}{{id}}/validate-links", PAGE_PREFIX.as_str()),
        PageRead::ById(PageProjection::ValidateLinks).route(),
    )
}

#[derive(Clone)]
struct RawPageUri(Uri);

pub(super) fn page_request_uri(request: &Request) -> &Uri {
    request
        .extensions()
        .get::<RawPageUri>()
        .map_or(request.uri(), |raw| &raw.0)
}

/// Match page reads, saves and asset uploads before applying the common HTTP layers.
/// The raw target still drives responses and logs.
pub fn with_page_route_matching(routes: Router) -> Router {
    Router::new()
        .fallback_service(routes)
        .layer(middleware::from_fn(match_page_path))
}

async fn match_page_path(mut request: Request, next: Next) -> Response {
    if let Some(uri) = page_match_uri(request.uri(), request.method()) {
        let raw = std::mem::replace(request.uri_mut(), uri);
        request.extensions_mut().insert(RawPageUri(raw));
    }
    next.run(request).await
}

/// Match health and the literal API endpoints without a family matcher.
pub fn with_remaining_api_route_matching(routes: Router) -> Router {
    Router::new()
        .fallback_service(routes)
        .layer(middleware::from_fn(match_remaining_api_path))
}

async fn match_remaining_api_path(mut request: Request, next: Next) -> Response {
    let uri = request.uri();
    let mut segments = uri.path().split('/').filter(|segment| !segment.is_empty());
    let mount = segments.next();
    let decoded = mount.and_then(|segment| decode_query_component(segment, false).ok());
    let is_api = decoded.as_deref() == Some(ServerTopLevel::API);
    if needs_literal_matching(uri) {
        let target = match decoded.as_deref() {
            Some(ServerTopLevel::HEALTHZ)
                if segments.next().is_none() && !uri.path().ends_with('/') =>
            {
                Some(format!("/{}", ServerTopLevel::HEALTHZ))
            }
            Some(ServerTopLevel::API) => remaining_api_target(segments, uri.path().ends_with('/')),
            _ => None,
        };
        if let Some(matched) = target.and_then(|target| matched_uri(uri, target)) {
            let raw = std::mem::replace(request.uri_mut(), matched);
            if request.extensions().get::<RawPageUri>().is_none() {
                request.extensions_mut().insert(RawPageUri(raw));
            }
        } else if is_api
            && !uri
                .path()
                .strip_prefix('/')
                .is_some_and(|path| path.split('/').next() == Some(ServerTopLevel::API))
        {
            // A nonliteral API mount must not fall through into browser dispatch.
            return api_not_found(request).await;
        }
    }
    let mut response = next.run(request).await;
    // The method router may synthesize Allow after the REST fallback has answered 404.
    if is_api && response.status() == StatusCode::NOT_FOUND {
        response.headers_mut().remove(http::header::ALLOW);
    }
    response
}

fn remaining_api_target<'a>(
    mut segments: impl Iterator<Item = &'a str>,
    trailing_slash: bool,
) -> Option<String> {
    let api = ServerTopLevel::API;
    let Some(version) = segments.next() else {
        return Some(if trailing_slash {
            format!("/{api}/")
        } else {
            format!("/{api}")
        });
    };
    if trailing_slash || decode_query_component(version, false).ok()? != "v1" {
        return None;
    }
    let mut literals = segments.map(|segment| decode_query_component(segment, false));
    let endpoint = literals.next()?.ok()?;
    let action = literals.next().transpose().ok()?;
    let leaf = literals.next().transpose().ok()?;
    if literals.next().is_some() {
        return None;
    }
    let suffix = match (endpoint.as_ref(), action.as_deref(), leaf.as_deref()) {
        ("search" | "tree" | "preview" | "login" | "logout" | "session" | "mcp", None, None) => "",
        ("setup", Some("consume"), None) => "/consume",
        ("password", Some("change"), None) => "/change",
        ("password", Some("reset"), Some("consume")) => "/reset/consume",
        _ => return None,
    };
    Some(format!("/{api}/v1/{endpoint}{suffix}"))
}

fn needs_literal_matching(uri: &Uri) -> bool {
    uri.scheme().is_none()
        && uri.authority().is_none()
        && (uri.path().contains("//") || uri.path().contains('%'))
}

fn matched_uri(uri: &Uri, mut matched: String) -> Option<Uri> {
    if uri.path() == matched {
        return None;
    }
    if let Some(query) = uri.query() {
        matched.push('?');
        matched.push_str(query);
    }
    matched.parse().ok()
}

fn page_match_uri(uri: &Uri, method: &Method) -> Option<Uri> {
    if !needs_literal_matching(uri) {
        return None;
    }
    let path = uri.path();
    let trailing_slash = path.ends_with('/');
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    for expected in [ServerTopLevel::API, "v1", "pages"] {
        if decode_query_component(segments.next()?, false).ok()? != expected {
            return None;
        }
    }
    let mut matched = match *method {
        Method::GET => match_page_segments(segments)?,
        Method::PUT if !trailing_slash => {
            let id = segments.next()?;
            if segments.next().is_some() {
                return None;
            }
            format!("{}{id}", PAGE_PREFIX.as_str())
        }
        Method::POST if !trailing_slash => {
            let id = segments.next()?;
            if decode_query_component(segments.next()?, false).ok()? != "assets"
                || segments.next().is_some()
            {
                return None;
            }
            format!("{}{id}/assets", PAGE_PREFIX.as_str())
        }
        _ => return None,
    };
    if trailing_slash {
        matched.push('/');
    }
    matched_uri(uri, matched)
}

fn match_page_segments<'a>(mut segments: impl Iterator<Item = &'a str>) -> Option<String> {
    let id = segments.next()?;
    let mut matched = PAGE_PREFIX.clone();
    if decode_query_component(id, false).is_ok_and(|decoded| decoded == "by-path") {
        matched.push_str("by-path");
        for tail in segments {
            matched.push('/');
            matched.push_str(tail);
        }
    } else {
        matched.push_str(id);
        if let Some(segment) = segments.next() {
            let name = decode_query_component(segment, false).ok()?;
            if !matches!(name.as_ref(), "html" | "validate-links" | "metadata")
                || segments.next().is_some()
            {
                return None;
            }
            matched.push('/');
            matched.push_str(&name);
        }
    }
    Some(matched)
}

async fn read_page(state: RouteState, request: Request, endpoint: PageRead) -> Response {
    let representation = matches!(
        endpoint,
        PageRead::ByPath | PageRead::ById(PageProjection::Full)
    )
    .then(|| accept_page_representation(request.headers(), PageRepresentation::Json));
    let uri = page_request_uri(&request).clone();
    let (request, _) = request.into_parts();
    let method = request.method.clone();

    let mut response = if let Some(admitted) = request.extensions.get::<Admitted>().cloned() {
        let blocking = state.blocking().clone();
        let raw_uri = uri.clone();
        let served = blocking
            .run(&admitted, move |services| {
                serve_page(
                    services,
                    state.inputs(),
                    &request,
                    &raw_uri,
                    endpoint,
                    representation == Some(PageRepresentation::Markdown),
                )
            })
            .await;
        match served {
            Ok(Ok(response)) => response,
            Ok(Err(response)) => *response,
            Err(error) => respond_unhandled_route_error(&method, &uri, &error),
        }
    } else {
        respond_unhandled_route_error(&method, &uri, &MissingAdmission)
    };

    // These headers are selected before credentials or page lookup, so refusals carry them too.
    if let Some(representation) = representation {
        append_accept_vary(response.headers_mut());
        if representation == PageRepresentation::Markdown {
            markdown_cache_headers(response.headers_mut());
        }
    }
    response
}

fn serve_page(
    services: &Services,
    inputs: &RouteInputs,
    request: &Parts,
    uri: &Uri,
    endpoint: PageRead,
    markdown: bool,
) -> Result<Response, Box<Response>> {
    let method = &request.method;
    let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
    let principal = principal_or_refuse(
        services,
        &request.headers,
        peer.as_deref().unwrap_or_default(),
    )
    .map_err(|error| Box::new(error.respond(method, uri)))?;
    let read = services.read();

    let projection = match endpoint {
        PageRead::ByPath => {
            let raw = raw_path_after(uri, BY_PATH_PREFIX.as_str()).ok_or_else(|| {
                Box::new(respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_PATH,
                    "Expected a page path: /api/v1/pages/by-path/{path}",
                ))
            })?;
            let decoded = decoded_tree_path(raw).ok_or_else(|| {
                Box::new(respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_PATH,
                    &format!("Not a valid page path: '{raw}'"),
                ))
            })?;
            // A rootless tail, a bare root and a missing page deliberately share one response.
            let found = match split_root_tail(&decoded, inputs.roots()) {
                Some((root, Some(path))) => read.page_by_url_path(&principal, &root, &path),
                _ => Ok(None),
            };
            let payload = require_page(method, uri, found, || {
                format!("No page at path {}", decoded.value())
            })?;
            return Ok(full_page_response(method, uri, &payload, markdown));
        }
        PageRead::ById(projection) => projection,
    };

    let path_id = request
        .uri
        .path()
        .strip_prefix(PAGE_PREFIX.as_str())
        .and_then(|path| path.split('/').next())
        .and_then(|segment| decode_query_component(segment, false).ok());
    let id = page_id(method, uri, path_id.as_deref())?;
    let pin = pinned_root_or_refuse(method, uri)?;
    let root = pin.root.as_ref();
    let missing = || format!("No page with id {}", id.value());

    Ok(match projection {
        PageProjection::Full => {
            let payload =
                require_page(method, uri, read.page_by_id(&principal, id, root), missing)?;
            full_page_response(method, uri, &payload, markdown)
        }
        PageProjection::Html => {
            let payload = require_page(method, uri, read.page_html(&principal, id, root), missing)?;
            // The content hash describes the source, which need not determine the rendered HTML.
            page_json(method, uri, &PageHtmlResponse::from(payload))
        }
        PageProjection::ValidateLinks => {
            let report = require_page(
                method,
                uri,
                read.validate_links(&principal, id, root),
                missing,
            )?;
            page_json(method, uri, &ValidateLinksResponse::from(&report))
        }
        PageProjection::Metadata => {
            let page = require_page(
                method,
                uri,
                read.page_metadata(&principal, id, root),
                missing,
            )?;
            page_json(method, uri, &PageMetadataResponse::from(&page))
        }
    })
}

#[derive(Debug, thiserror::Error)]
#[error("missing request admission")]
pub(super) struct MissingAdmission;

fn require_page<T>(
    method: &Method,
    uri: &Uri,
    result: Result<Option<T>, ServiceError>,
    missing: impl FnOnce() -> String,
) -> Result<T, Box<Response>> {
    match result {
        Ok(Some(payload)) => Ok(payload),
        Ok(None) => Err(Box::new(respond_error(
            method,
            StatusCode::NOT_FOUND,
            ErrorCodes::PAGE_NOT_FOUND,
            &missing(),
        ))),
        Err(error) => Err(Box::new(guarded_failure(
            method,
            uri,
            AmbiguityRemedy::QueryPin,
            error,
        ))),
    }
}

fn full_page_response(
    method: &Method,
    uri: &Uri,
    payload: &PagePayload,
    markdown: bool,
) -> Response {
    if markdown {
        return respond_markdown(payload.page.markdown.clone());
    }
    let dto = PageResponse::from(payload);
    let mut response = match respond_rest(method, StatusCode::OK, &dto) {
        Ok(response) => response,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    if let Err(error) = set_content_hash_etag(response.headers_mut(), &dto.content_hash) {
        return respond_unhandled_route_error(method, uri, &error);
    }
    response
}

fn page_json(method: &Method, uri: &Uri, dto: &impl Serialize) -> Response {
    respond_rest(method, StatusCode::OK, dto)
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error))
}
