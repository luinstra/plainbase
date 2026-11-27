//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/HistoryRoutes.kt`.

use std::borrow::Cow;
use std::error::Error;
use std::net::IpAddr;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use http::{Method, StatusCode, Uri, request::Parts};
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::{RootName, ServerTopLevel};
use plainbase_domain::service::ServiceError;
use plainbase_git::GitError;
use plainbase_protocol::ErrorCodes;
use plainbase_protocol::rest::{CommitDto, DiffResponse, HistoryResponse};

use super::page_routes::{MissingAdmission, page_request_uri};
use super::{
    AmbiguityRemedy, api_not_found, decode_query_component, guarded_failure,
    malformed_query_message, page_id, pinned_root_or_refuse, principal_or_refuse, respond_error,
    respond_rest, respond_unhandled_route_error,
};
use crate::{Admitted, RouteState, Services};

// Bound the newest-first response even when the Git command stays below its stdout cap.
const DEFAULT_HISTORY_LIMIT: i32 = 100;

/// Register the per-page commit history and diff reads. When Git is off the provider returns
/// empty data with `git_enabled: false`, so the client can explain why history is unavailable.
/// Git bounds each command's time and output. A process concurrency limit belongs at the server boundary.
pub fn history_routes() -> Router<RouteState> {
    let page = format!("/{}/v1/pages/{{id}}", ServerTopLevel::API);
    Router::new()
        .route(
            &format!("{page}/history"),
            get(|State(state), request| read_history(state, request, HistoryRead::Commits))
                .head(api_not_found)
                .fallback(api_not_found),
        )
        .route(
            &format!("{page}/diff"),
            get(|State(state), request| read_history(state, request, HistoryRead::Diff))
                .head(api_not_found)
                .fallback(api_not_found),
        )
}

#[derive(Clone)]
struct RawProposalHistoryUri(Uri);

pub(super) fn matched_route_uri(request: &Request) -> &Uri {
    request
        .extensions()
        .get::<RawProposalHistoryUri>()
        .map_or_else(|| page_request_uri(request), |raw| &raw.0)
}

pub(super) fn routed_id(uri: &Uri) -> Option<Cow<'_, str>> {
    uri.path()
        .split('/')
        .nth(4)
        .and_then(|segment| decode_query_component(segment, false).ok())
}

/// Wrap the assembled routes before the common HTTP layers. Empty interior segments and encoded
/// literals affect matching, while refusals and retries retain the target the client sent.
pub fn with_proposal_history_route_matching(routes: Router) -> Router {
    Router::new()
        .fallback_service(routes)
        .layer(middleware::from_fn(match_proposal_history_path))
}

async fn match_proposal_history_path(mut request: Request, next: Next) -> Response {
    if let Some(uri) = proposal_history_match_uri(request.uri(), request.method()) {
        let raw = matched_route_uri(&request).clone();
        *request.uri_mut() = uri;
        request.extensions_mut().insert(RawProposalHistoryUri(raw));
    }
    next.run(request).await
}

fn proposal_history_match_uri(uri: &Uri, method: &Method) -> Option<Uri> {
    let path = uri.path();
    if uri.scheme().is_some()
        || uri.authority().is_some()
        || path.ends_with('/')
        || (!path.contains("//") && !path.contains('%'))
    {
        return None;
    }
    let mut parts = path.split('/').filter(|segment| !segment.is_empty());
    let literal = |segment| decode_query_component(segment, false).ok();
    if literal(parts.next()?)? != ServerTopLevel::API || literal(parts.next()?)? != "v1" {
        return None;
    }
    let group = literal(parts.next()?)?;
    let id = parts.next();
    let leaf = parts
        .next()
        .map(literal)
        .map_or(Some(None), |leaf| leaf.map(Some))?;
    if parts.next().is_some() {
        return None;
    }
    match (group.as_ref(), id, leaf.as_deref(), method) {
        ("changes", None, None, &Method::GET | &Method::POST)
        | ("changes", Some(_), None, &Method::GET)
        | ("changes", Some(_), Some("reject" | "approve" | "rebase"), &Method::POST) => {}
        ("pages", Some(id), Some("history" | "diff"), &Method::GET)
            if literal(id)? != "by-path" => {}
        _ => return None,
    }
    let mut target = format!("/{}/v1/{group}", ServerTopLevel::API);
    for segment in [id, leaf.as_deref()].into_iter().flatten() {
        target.push('/');
        target.push_str(segment);
    }
    if target == path {
        return None;
    }
    if let Some(query) = uri.query() {
        target.push('?');
        target.push_str(query);
    }
    target.parse().ok()
}

#[derive(Clone, Copy)]
enum HistoryRead {
    Commits,
    Diff,
}

enum HistoryQuery {
    Commits,
    Diff { from: String, to: String },
}

struct HistoryRequest {
    principal: Principal,
    root: RootName,
    path: TreePath,
    query: HistoryQuery,
}

async fn read_history(state: RouteState, request: Request, read: HistoryRead) -> Response {
    let uri = matched_route_uri(&request).clone();
    let (request, _) = request.into_parts();
    let method = request.method.clone();
    let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let raw_uri = uri.clone();
    let blocking = state.blocking();
    let resolved = match blocking
        .run(&admitted, move |services| {
            prepare_history(services, &request, &raw_uri, read)
        })
        .await
    {
        Ok(Ok(resolved)) => resolved,
        Ok(Err(response)) => return *response,
        Err(error) => return respond_unhandled_route_error(&method, &uri, &error),
    };

    let (work_method, work_uri) = (method.clone(), uri.clone());
    blocking
        .run(&admitted, move |services| {
            serve_history(services, &work_method, &work_uri, resolved)
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

fn prepare_history(
    services: &Services,
    request: &Parts,
    uri: &Uri,
    read: HistoryRead,
) -> Result<HistoryRequest, Box<Response>> {
    let method = &request.method;
    let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
    let principal = principal_or_refuse(
        services,
        &request.headers,
        peer.as_deref().unwrap_or_default(),
    )
    .map_err(|error| Box::new(error.respond(method, uri)))?;
    let path_id = routed_id(&request.uri);
    let id = page_id(method, uri, path_id.as_deref())?;
    let query = match read {
        HistoryRead::Commits => HistoryQuery::Commits,
        HistoryRead::Diff => HistoryQuery::Diff {
            from: commit_ref(method, uri, "from")?,
            to: commit_ref(method, uri, "to")?,
        },
    };
    let pin = pinned_root_or_refuse(method, uri)?;
    // Resolve through the read gate first. A down root, missing page or pin miss must make no Git call.
    let page = match services
        .read()
        .page_by_id(&principal, id, pin.root.as_ref())
    {
        Ok(Some(payload)) => payload.page,
        Ok(None) => {
            return Err(Box::new(respond_error(
                method,
                StatusCode::NOT_FOUND,
                ErrorCodes::PAGE_NOT_FOUND,
                &format!("No page with id {}", id.value()),
            )));
        }
        Err(error) => {
            return Err(Box::new(guarded_failure(
                method,
                uri,
                AmbiguityRemedy::QueryPin,
                error,
            )));
        }
    };
    Ok(HistoryRequest {
        principal,
        root: page.root.clone(),
        path: page.path.clone(),
        query,
    })
}

fn serve_history(
    services: &Services,
    method: &Method,
    uri: &Uri,
    request: HistoryRequest,
) -> Response {
    let HistoryRequest {
        principal,
        root,
        path,
        query,
    } = request;
    let read = services.read();
    // The page's provider determines both the data and the capability flag, even in multi-root setups.
    let response = match query {
        HistoryQuery::Commits => read
            .history(&principal, &root, &path, DEFAULT_HISTORY_LIMIT)
            .and_then(|commits| {
                let git_enabled = read.git_enabled(&principal, &root)?;
                let dto = HistoryResponse {
                    git_enabled,
                    commits: commits.iter().map(CommitDto::from).collect(),
                };
                Ok(respond_rest(method, StatusCode::OK, &dto))
            }),
        HistoryQuery::Diff { from, to } => {
            let diff = match read.diff(&principal, &root, &from, &to, &path) {
                Ok(diff) => diff,
                Err(ServiceError::Internal(error)) if unknown_revision(error.as_ref()) => {
                    tracing::debug!(
                        error = %kt::error_chain(error.as_ref()),
                        "diff {from}..{to} of {} failed (unknown/unresolvable ref)",
                        path.value(),
                    );
                    return respond_error(
                        method,
                        StatusCode::NOT_FOUND,
                        ErrorCodes::NOT_FOUND,
                        &format!("No diff between {from} and {to}"),
                    );
                }
                Err(error) => {
                    return guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error);
                }
            };
            read.git_enabled(&principal, &root).map(|git_enabled| {
                respond_rest(
                    method,
                    StatusCode::OK,
                    &DiffResponse::from_file_diff(&diff, git_enabled),
                )
            })
        }
    };
    match response {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => respond_unhandled_route_error(method, uri, &error),
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

fn unknown_revision(mut error: &(dyn Error + 'static)) -> bool {
    // Timeouts, corrupt repositories and other operational failures still use the 500 funnel.
    loop {
        if matches!(
            error.downcast_ref::<GitError>(),
            Some(GitError::UnknownRevision { .. })
        ) {
            return true;
        }
        let Some(source) = error.source() else {
            return false;
        };
        error = source;
    }
}

fn commit_ref(method: &Method, uri: &Uri, name: &str) -> Result<String, Box<Response>> {
    let malformed = |_| {
        Box::new(respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_QUERY,
            &malformed_query_message(uri.query().unwrap_or_default()),
        ))
    };
    let mut groups: Vec<(&str, Option<&str>)> = Vec::new();
    for field in uri.query().unwrap_or_default().split('&').take(1000) {
        let (key, value) = match field.split_once('=') {
            Some((key, value)) => (key, Some(kt::trim(value))),
            None => (field, None),
        };
        let key = kt::trim(key);
        if !decode_query_component(key, false)
            .map_err(malformed)?
            .eq_ignore_ascii_case(name)
        {
            continue;
        }
        // Repeated wire names are merged before decoding. Keep the first value in each group.
        if let Some((_, first)) = groups
            .iter_mut()
            .find(|(raw, _)| raw.eq_ignore_ascii_case(key))
        {
            if first.is_none() {
                *first = value;
            }
        } else {
            groups.push((key, value));
        }
    }
    if let Some(value) = groups.into_iter().find_map(|(_, value)| value) {
        let value = decode_query_component(value, true).map_err(malformed)?;
        // Whole ASCII hex refs only; reject them here before sending either argument to Git.
        if (7..=64).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(value.into_owned());
        }
    }
    Err(Box::new(respond_error(
        method,
        StatusCode::BAD_REQUEST,
        ErrorCodes::INVALID_QUERY,
        &format!("{name} must be a hex commit ref"),
    )))
}
