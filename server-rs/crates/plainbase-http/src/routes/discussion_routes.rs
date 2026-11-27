//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/DiscussionRoutes.kt`.

use std::collections::HashMap;
use std::net::IpAddr;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, request::Parts};
use plainbase_domain::discussion::{CommentId, DiscussionId};
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{Principal, TOKEN_PREFIX};
use plainbase_domain::root::ServerTopLevel;
use plainbase_domain::service::{DiscussionWriteOutcome, ServiceError};
use plainbase_protocol::{
    DISCUSSION_JSON_ENVELOPE_CAP, DiscussionMutationDto, DiscussionRequestInvalid,
    DiscussionRequestParser, DiscussionTransportFacade, ErrorCodes, JsonTree,
};
use serde::Serialize;

use super::page_routes::{MissingAdmission, page_request_uri};
use super::route_support::respond_unhandled_route_error;
use super::{
    AmbiguityRemedy, PrincipalRefusal, RequestBodyError, api_not_found, decode_query_component,
    enforce_csrf, guarded_failure, malformed_query_message, pinned_root_or_refuse,
    principal_or_refuse, receive_body_capped, resolve_or_refuse, respond_body_too_large,
    respond_error, respond_rest, strict_utf8_decode, take_media_range,
};
use crate::csrf_guard::{NO_REQUEST_AUTHORITY, request_authority};
use crate::{Admitted, LocalAuthority, OriginRequest, RouteState, Services, bearer_token};

const DISCUSSION_CONTENT_UNREADABLE_RETRY_AFTER_SECONDS: u32 = 30;

const DISCUSSION_PATHS: &[(&str, Option<ReadRoute>, Option<PostRoute>)] = &[
    (
        "/pages/{id}/discussions",
        Some(ReadRoute::Page),
        Some(PostRoute::Start),
    ),
    (
        "/pages/{id}/discussions/anchor-preview",
        None,
        Some(PostRoute::Preview),
    ),
    ("/discussions", Some(ReadRoute::Root), None),
    ("/discussions/{id}", Some(ReadRoute::Detail), None),
    ("/discussions/{id}/comments", None, Some(PostRoute::Comment)),
    (
        "/discussions/{id}/comments/{commentId}/edit",
        None,
        Some(PostRoute::Edit),
    ),
    (
        "/discussions/{id}/comments/{commentId}/retract",
        None,
        Some(PostRoute::Retract),
    ),
    (
        "/discussions/{id}/comments/{commentId}/purge",
        None,
        Some(PostRoute::Purge),
    ),
    ("/discussions/{id}/resolve", None, Some(PostRoute::Resolve)),
    ("/discussions/{id}/reopen", None, Some(PostRoute::Reopen)),
    (
        "/discussions/{id}/reattach",
        None,
        Some(PostRoute::Reattach),
    ),
];

/// Register the discussion surface only when the assembled state has a discussion facade.
/// Apply [`with_discussion_route_matching`] to the assembled router before the common HTTP layers.
/// The listener supplies the peer as an `IpAddr` and the local connector as a `LocalAuthority`.
pub fn discussion_routes(state: &RouteState) -> Router<RouteState> {
    let mut router = Router::new();
    if state.discussions_enabled() {
        let api = format!("/{}/v1", ServerTopLevel::API);
        for (path, read, write) in DISCUSSION_PATHS {
            let mut methods = read.map_or_else(MethodRouter::new, ReadRoute::route);
            if let Some(write) = write {
                methods = methods.merge(write.route());
            }
            router = router.route(
                &format!("{api}{path}"),
                methods.fallback(discussion_not_found),
            );
        }
    }
    router
}

#[derive(Clone)]
struct RawDiscussionUri(Uri);

/// Decode literal segments and skip interior empty segments before matching discussion paths.
/// Responses, including ambiguity retry URLs, still use the original request target.
pub fn with_discussion_route_matching(routes: Router, state: &RouteState) -> Router {
    if !state.discussions_enabled() {
        return routes;
    }
    Router::new()
        .fallback_service(routes)
        .layer(middleware::from_fn(match_discussion_path))
}

async fn match_discussion_path(mut request: Request, next: Next) -> Response {
    if let Some(uri) = discussion_match_uri(request.uri()) {
        let raw = page_request_uri(&request).clone();
        *request.uri_mut() = uri;
        request.extensions_mut().insert(RawDiscussionUri(raw));
    }
    next.run(request).await
}

fn discussion_match_uri(uri: &Uri) -> Option<Uri> {
    let path = uri.path();
    if uri.scheme().is_some()
        || uri.authority().is_some()
        || path.ends_with('/')
        || (!path.contains("//") && !path.contains('%'))
    {
        return None;
    }
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    if decode_query_component(segments.next()?, false).ok()? != ServerTopLevel::API
        || decode_query_component(segments.next()?, false).ok()? != "v1"
    {
        return None;
    }
    let mut matched = DISCUSSION_PATHS.iter().find_map(|(pattern, _, _)| {
        let mut segments = segments.clone();
        let mut matched = format!("/{}/v1", ServerTopLevel::API);
        for part in pattern.trim_start_matches('/').split('/') {
            let raw = segments.next()?;
            matched.push('/');
            if part.starts_with('{') {
                matched.push_str(raw);
            } else if decode_query_component(raw, false).ok()? == part {
                matched.push_str(part);
            } else {
                return None;
            }
        }
        segments.next().is_none().then_some(matched)
    })?;
    if matched == path {
        return None;
    }
    if let Some(query) = uri.query() {
        matched.push('?');
        matched.push_str(query);
    }
    matched.parse().ok()
}

fn discussion_request_uri(request: &Request) -> &Uri {
    request
        .extensions()
        .get::<RawDiscussionUri>()
        .map_or_else(|| page_request_uri(request), |raw| &raw.0)
}

async fn discussion_not_found(mut request: Request) -> Response {
    if let Some(raw) = request.extensions_mut().remove::<RawDiscussionUri>() {
        *request.uri_mut() = raw.0;
    }
    api_not_found(request).await
}

#[derive(Clone, Copy)]
enum ReadRoute {
    Page,
    Root,
    Detail,
}

impl ReadRoute {
    fn route(self) -> MethodRouter<RouteState> {
        get(move |State(state), request| discussion_get(state, request, self))
            .head(discussion_not_found)
    }

    fn serve(
        self,
        call: &DiscussionCall<'_>,
        discussions: &dyn DiscussionTransportFacade,
        principal: &Principal,
    ) -> Result<Response, Box<Response>> {
        let pin = pinned_root_or_refuse(call.method(), call.uri)?;
        let root = pin.root.as_ref();
        Ok(match self {
            Self::Page => {
                let query =
                    call.parse(DiscussionRequestParser::list_query(&call.query()?, false))?;
                let id = call.page_id()?;
                call.reply(
                    StatusCode::OK,
                    discussions.page_list(principal, id, root, query.cursor.as_ref(), query.limit),
                )
            }
            Self::Root => {
                let root = call.parse(root.ok_or_else(|| {
                    DiscussionRequestInvalid::new(
                        400,
                        ErrorCodes::INVALID_ROOT,
                        "A root pin is required",
                    )
                }))?;
                let query =
                    call.parse(DiscussionRequestParser::list_query(&call.query()?, true))?;
                call.reply(
                    StatusCode::OK,
                    discussions.root_list(
                        principal,
                        root,
                        query.cursor.as_ref(),
                        query.limit,
                        query.state.as_deref(),
                    ),
                )
            }
            Self::Detail => {
                let query = call.parse(DiscussionRequestParser::detail_query(&call.query()?))?;
                let id = call.discussion_id()?;
                call.reply(
                    StatusCode::OK,
                    discussions.detail(principal, &id, root, query.cursor.as_ref(), query.limit),
                )
            }
        })
    }
}

#[derive(Clone, Copy)]
enum PostRoute {
    Preview,
    Start,
    Comment,
    Edit,
    Retract,
    Purge,
    Resolve,
    Reopen,
    Reattach,
}

impl PostRoute {
    fn route(self) -> MethodRouter<RouteState> {
        post(move |State(state), request| discussion_post(state, request, self))
    }

    #[must_use]
    fn empty_allowed(self) -> bool {
        matches!(
            self,
            Self::Retract | Self::Purge | Self::Resolve | Self::Reopen
        )
    }

    fn serve(
        self,
        call: &DiscussionCall<'_>,
        discussions: &dyn DiscussionTransportFacade,
        principal: &Principal,
        bytes: &[u8],
    ) -> Result<Response, Box<Response>> {
        let body = if bytes.is_empty() && self.empty_allowed() {
            None
        } else {
            Some(call.parse(parse_discussion_body(bytes))?)
        };
        let pin = pinned_root_or_refuse(call.method(), call.uri)?;
        let root = pin.root.as_ref();
        call.parse(DiscussionRequestParser::root_only_query(&call.query()?))?;
        let body = body.as_ref();
        let required = || call.parse(required_body(body));
        let empty_action_id = || {
            call.parse(DiscussionRequestParser::empty(body))?;
            call.discussion_id()
        };
        let outcome = match self {
            Self::Preview => {
                let page = call.page_id()?;
                let anchor = call.parse(DiscussionRequestParser::preview(required()?))?;
                return Ok(call.reply(
                    StatusCode::OK,
                    discussions.preview(principal, page, root, &anchor),
                ));
            }
            Self::Start => {
                let page = call.page_id()?;
                let request = call.parse(DiscussionRequestParser::start(required()?))?;
                discussions.start(principal, page, root, &request.anchor, &request.body)
            }
            Self::Comment => {
                let text = call.parse(DiscussionRequestParser::body(required()?))?;
                discussions.comment(principal, &call.discussion_id()?, root, &text)
            }
            Self::Edit => {
                let text = call.parse(DiscussionRequestParser::body(required()?))?;
                discussions.edit(
                    principal,
                    &call.discussion_id()?,
                    root,
                    &call.comment_id()?,
                    &text,
                )
            }
            Self::Retract => {
                discussions.retract(principal, &empty_action_id()?, root, &call.comment_id()?)
            }
            Self::Purge => {
                discussions.purge(principal, &empty_action_id()?, root, &call.comment_id()?)
            }
            Self::Resolve => discussions.resolve(principal, &empty_action_id()?, root),
            Self::Reopen => discussions.reopen(principal, &empty_action_id()?, root),
            Self::Reattach => {
                let anchor = call.parse(DiscussionRequestParser::reattach(required()?))?;
                discussions.reattach(principal, &call.discussion_id()?, root, &anchor)
            }
        };
        Ok(call.respond_outcome(outcome, matches!(self, Self::Start | Self::Comment)))
    }
}

async fn discussion_get(state: RouteState, request: Request, route: ReadRoute) -> Response {
    let uri = discussion_request_uri(&request).clone();
    let method = request.method().clone();
    let Some(admitted) = request.extensions().get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let (request, _) = request.into_parts();
    let raw = uri.clone();
    match state
        .blocking()
        .run(&admitted, move |services| {
            let call = DiscussionCall {
                request: &request,
                uri: &raw,
            };
            let peer = call.socket_peer();
            let principal = principal_or_refuse(services, &request.headers, &peer)
                .map_err(|error| Box::new(error.respond(call.method(), call.uri)))?;
            call.refuse_unresolved_bearer(&principal)?;
            route.serve(&call, call.facade(services)?, &principal)
        })
        .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(response)) => *response,
        Err(error) => respond_unhandled_route_error(&method, &uri, &error),
    }
}

async fn discussion_post(state: RouteState, mut request: Request, route: PostRoute) -> Response {
    let uri = discussion_request_uri(&request).clone();
    let method = request.method().clone();
    let Some(admitted) = request.extensions().get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let (parts, body) = request.into_parts();
    let raw = uri.clone();
    let preflight_state = state.clone();
    // Credential and media refusals must be sent even when the client withholds the body.
    let (principal, parts) = match state
        .blocking()
        .run(&admitted, move |services| {
            let call = DiscussionCall {
                request: &parts,
                uri: &raw,
            };
            let principal =
                call.prepare_post(services, preflight_state.inputs().trusted_proxy_cidrs())?;
            Ok::<_, Box<Response>>((principal, parts))
        })
        .await
    {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(response)) => return *response,
        Err(error) => return respond_unhandled_route_error(&method, &uri, &error),
    };
    request = Request::from_parts(parts, body);
    let cap = state
        .inputs()
        .transport
        .max_write_body_bytes
        .min(DISCUSSION_JSON_ENVELOPE_CAP);
    let bytes = match receive_body_capped(&mut request, cap).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return respond_body_too_large(cap),
        Err(RequestBodyError::Short(error)) => {
            tracing::debug!(error = %kt::error_chain(&error), "rejected short request body {uri}");
            return error.into_response();
        }
        Err(RequestBodyError::Read(error)) => {
            return respond_unhandled_route_error(&method, &uri, &error);
        }
    };
    let (request, _) = request.into_parts();
    let raw = uri.clone();
    match state
        .blocking()
        .run(&admitted, move |services| {
            let call = DiscussionCall {
                request: &request,
                uri: &raw,
            };
            route.serve(&call, call.facade(services)?, &principal, &bytes)
        })
        .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(response)) => *response,
        Err(error) => respond_unhandled_route_error(&method, &uri, &error),
    }
}

struct DiscussionCall<'a> {
    request: &'a Parts,
    uri: &'a Uri,
}

impl DiscussionCall<'_> {
    fn method(&self) -> &Method {
        &self.request.method
    }

    fn socket_peer(&self) -> String {
        self.request
            .extensions
            .get::<IpAddr>()
            .map_or_else(String::new, ToString::to_string)
    }

    fn facade<'a>(
        &self,
        services: &'a Services,
    ) -> Result<&'a dyn DiscussionTransportFacade, Box<Response>> {
        // The router and blocking services come from the same sealed assembly.
        services.discussions().ok_or_else(|| {
            Box::new(respond_unhandled_route_error(
                self.method(),
                self.uri,
                &MissingDiscussionFacade,
            ))
        })
    }

    fn prepare_post(
        &self,
        services: &Services,
        trusted_proxy_cidrs: &[String],
    ) -> Result<Principal, Box<Response>> {
        let headers = &self.request.headers;
        let peer = self.socket_peer();
        let refusal = |error: PrincipalRefusal| Box::new(error.respond(self.method(), self.uri));
        let resolved = resolve_or_refuse(services, headers, &peer).map_err(refusal)?;
        let local = self.request.extensions.get::<LocalAuthority>().copied();
        let authority = request_authority(headers, local);
        let (request_host, request_port) = authority
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map_or(NO_REQUEST_AUTHORITY, |(host, port)| (host.as_str(), *port));
        let origin = OriginRequest {
            headers,
            socket_peer: &peer,
            request_host,
            request_port,
            trusted_proxy_cidrs,
        };
        let csrf = enforce_csrf(services, &origin, &resolved);
        // A malformed explicit port only reaches the HTTP error boundary if the token passed.
        if let (Err(PrincipalRefusal::CrossOrigin), Err(error)) = (&csrf, authority) {
            return Err(Box::new(respond_unhandled_route_error(
                self.method(),
                self.uri,
                &error,
            )));
        }
        csrf.map_err(refusal)?;
        self.refuse_unresolved_bearer(&resolved.principal)?;
        if !is_json_content_type(headers) {
            return Err(Box::new(respond_error(
                self.method(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ErrorCodes::UNSUPPORTED_MEDIA_TYPE,
                "POST requires Content-Type: application/json",
            )));
        }
        Ok(resolved.principal)
    }

    fn refuse_unresolved_bearer(&self, principal: &Principal) -> Result<(), Box<Response>> {
        if *principal == Principal::Anonymous
            && bearer_token(&self.request.headers)
                .is_some_and(|token| token.starts_with(TOKEN_PREFIX))
        {
            return Err(Box::new(respond_error(
                self.method(),
                StatusCode::UNAUTHORIZED,
                ErrorCodes::UNAUTHORIZED,
                "Authentication required",
            )));
        }
        Ok(())
    }

    fn query(&self) -> Result<HashMap<String, Vec<String>>, Box<Response>> {
        let raw = self.uri.query().unwrap_or_default();
        query_values(raw).map_err(|_| {
            Box::new(respond_error(
                self.method(),
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_QUERY,
                &malformed_query_message(raw),
            ))
        })
    }

    // Discussion IDs come solely from the matched path. The query is validated independently.
    fn path_parameter(&self, index: usize) -> std::borrow::Cow<'_, str> {
        let segment = self
            .request
            .uri
            .path()
            .split('/')
            .nth(index)
            .unwrap_or_default();
        decode_query_component(segment, false).unwrap_or_default()
    }

    fn page_id(&self) -> Result<PageId, Box<Response>> {
        self.parse(DiscussionRequestParser::page_id(&self.path_parameter(4)))
    }

    fn discussion_id(&self) -> Result<DiscussionId, Box<Response>> {
        self.parse(DiscussionRequestParser::discussion_id(
            &self.path_parameter(4),
        ))
    }

    fn comment_id(&self) -> Result<CommentId, Box<Response>> {
        self.parse(DiscussionRequestParser::comment_id(&self.path_parameter(6)))
    }

    fn parse<T>(&self, result: Result<T, DiscussionRequestInvalid>) -> Result<T, Box<Response>> {
        result.map_err(|invalid| {
            let response = match StatusCode::from_u16(invalid.status) {
                Ok(status) => respond_error(self.method(), status, invalid.code, &invalid.message),
                Err(error) => respond_unhandled_route_error(self.method(), self.uri, &error),
            };
            Box::new(response)
        })
    }

    fn reply(&self, status: StatusCode, dto: Result<impl Serialize, ServiceError>) -> Response {
        match dto {
            Ok(dto) => respond_rest(self.method(), status, &dto).unwrap_or_else(|error| {
                respond_unhandled_route_error(self.method(), self.uri, &error)
            }),
            Err(error) => {
                guarded_failure(self.method(), self.uri, AmbiguityRemedy::QueryPin, error)
            }
        }
    }

    fn respond_outcome(
        &self,
        outcome: Result<DiscussionWriteOutcome, ServiceError>,
        created: bool,
    ) -> Response {
        match outcome {
            Ok(DiscussionWriteOutcome::Done {
                id,
                comment_id,
                commit,
            }) => {
                let dto = DiscussionMutationDto {
                    id: id.value().to_owned(),
                    comment_id: comment_id
                        .filter(|_| created)
                        .map(|id| id.value().to_owned()),
                    commit,
                };
                let status = if created {
                    StatusCode::CREATED
                } else {
                    StatusCode::OK
                };
                self.reply(status, Ok(dto))
            }
            Ok(DiscussionWriteOutcome::Refused(refusal)) => {
                respond_discussion_refusal(self.method(), self.uri, refusal.status, &refusal.code)
            }
            Err(error) => {
                guarded_failure(self.method(), self.uri, AmbiguityRemedy::QueryPin, error)
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("missing discussion facade")]
struct MissingDiscussionFacade;

#[must_use]
fn is_json_content_type(headers: &HeaderMap) -> bool {
    let Some(header) = headers.get(header::CONTENT_TYPE) else {
        return false;
    };
    let header = kt::decode_to_string(header.as_bytes());
    let mut field = header.as_str();
    let mut media = "";
    // Content-Type takes the last comma-separated value and ignores its parameters.
    while !field.is_empty() {
        media = take_media_range(&mut field, |_, _| {});
    }
    media.split_once('/').is_some_and(|(kind, subtype)| {
        kt::trim(kind).eq_ignore_ascii_case("application")
            && kt::trim(subtype).eq_ignore_ascii_case("json")
    })
}

fn parse_discussion_body(bytes: &[u8]) -> Result<JsonTree, DiscussionRequestInvalid> {
    let text = strict_utf8_decode(bytes).ok_or_else(|| {
        DiscussionRequestInvalid::new(400, ErrorCodes::INVALID_UTF8, "Request is not valid UTF-8")
    })?;
    DiscussionRequestParser::require_safe_json_nesting(text)?;
    // The shared tree keeps the final duplicate field and can detect unpaired escaped surrogates.
    let parsed = JsonTree::parse(text).map_err(|_| {
        DiscussionRequestInvalid::new(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Malformed JSON request body",
        )
    })?;
    DiscussionRequestParser::valid_unicode(&parsed)?;
    Ok(parsed)
}

fn required_body(body: Option<&JsonTree>) -> Result<&JsonTree, DiscussionRequestInvalid> {
    body.ok_or_else(|| {
        DiscussionRequestInvalid::new(
            400,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Request body is required",
        )
    })
}

fn query_values(raw: &str) -> Result<HashMap<String, Vec<String>>, super::MalformedQueryComponent> {
    let mut values = HashMap::new();
    for field in raw.split('&').take(1000) {
        let (name, value) = field
            .split_once('=')
            .map_or((field, None), |(name, value)| (name, Some(value)));
        let name = kt::trim(name);
        if name.is_empty() {
            continue;
        }
        let name = decode_query_component(name, false)?;
        let (_, supplied) = values
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| (name.into_owned(), Vec::new()));
        if let Some(value) = value {
            supplied.push(decode_query_component(kt::trim(value), true)?.into_owned());
        }
    }
    // Fold names while collecting duplicates, then keep the first spelling for the discussion grammar.
    Ok(values.into_values().collect())
}

/// Answer the same refusal envelope for discussion reads and write outcomes.
pub fn respond_discussion_refusal(method: &Method, uri: &Uri, status: i32, code: &str) -> Response {
    let status = match StatusCode::from_bytes(status.to_string().as_bytes()) {
        Ok(status) => status,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    let unreadable = code == ErrorCodes::CONTENT_UNREADABLE;
    let mut response = if unreadable {
        respond_error(
            method,
            status,
            code,
            "Discussion content is temporarily unreadable; retry shortly",
        )
    } else {
        respond_error(
            method,
            status,
            code,
            &format!("Discussion request refused: {code}"),
        )
    };
    if status == StatusCode::SERVICE_UNAVAILABLE && unreadable {
        response.headers_mut().insert(
            header::RETRY_AFTER,
            HeaderValue::from(DISCUSSION_CONTENT_UNREADABLE_RETRY_AFTER_SECONDS),
        );
    }
    response
}
