//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/AdminRoute.kt`.

use std::borrow::Cow;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::any;
use http::{Method, StatusCode, Uri};
use plainbase_config::AuthMode;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::ServerTopLevel;
use plainbase_domain::service::{ReindexResult, ServiceError};
use plainbase_protocol::ErrorCodes;
use plainbase_protocol::rest::{ReindexResponse, RescanResponse};

use super::auth_routes::{AuthCall, AuthResult, AuthRouteError};
use super::{
    AmbiguityRemedy, api_not_found, decode_query_component, guarded_failure, id_parameter,
    malformed_query_message, page_request_uri, respond_error, respond_rest,
};
use crate::RouteState;

/// Register the manage-gated rebuilds. Rescan publishes a snapshot for search diff-sync;
/// reindex replaces the search generation from the current snapshot.
pub fn admin_route() -> Router<RouteState> {
    let api = ServerTopLevel::API;
    Router::new()
        .route(
            &format!("/{api}/v1/admin/rescan"),
            any(api_not_found).post(rescan),
        )
        .route(
            &format!("/{api}/v1/admin/reindex"),
            any(api_not_found).post(reindex),
        )
        .route_layer(middleware::from_fn(restore_admin_uri))
}

#[derive(Clone)]
struct RawAdminUri(Uri);

/// Wrap the assembled router before applying the common HTTP layers. Use the same auth mode
/// as route registration to decode only mounted admin paths and preserve the original target.
pub fn with_admin_route_matching(routes: Router, auth_mode: AuthMode) -> Router {
    Router::new()
        .fallback_service(routes)
        .layer(middleware::from_fn_with_state(auth_mode, match_admin_path))
}

async fn match_admin_path(
    State(auth_mode): State<AuthMode>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Some(uri) = admin_match_uri(request.uri(), auth_mode) {
        let raw = page_request_uri(&request).clone();
        *request.uri_mut() = uri;
        request.extensions_mut().insert(RawAdminUri(raw));
    }
    next.run(request).await
}

pub(super) async fn restore_admin_uri(mut request: Request, next: Next) -> Response {
    // Restore before auth and fallback handlers extract the URI for errors and logs.
    let raw = request.extensions_mut().remove::<RawAdminUri>();
    let uri = raw
        .as_ref()
        .map_or_else(|| page_request_uri(&request), |raw| &raw.0);
    if uri != request.uri() {
        *request.uri_mut() = uri.clone();
    }
    next.run(request).await
}

fn admin_match_uri(uri: &Uri, auth_mode: AuthMode) -> Option<Uri> {
    let path = uri.path();
    if uri.scheme().is_some()
        || uri.authority().is_some()
        || path.ends_with('/')
        || (!path.contains("//") && !path.contains('%'))
    {
        return None;
    }
    let mut segments = admin_path_segments(path.strip_prefix('/')?);
    let decode = |segment| decode_query_component(segment, false).ok();
    let api = ServerTopLevel::API;
    if decode(segments.next()?)? != api
        || decode(segments.next()?)? != "v1"
        || decode(segments.next()?)? != "admin"
    {
        return None;
    }

    let section = decode(segments.next()?)?;
    match section.as_ref() {
        "users" | "sessions" if auth_mode != AuthMode::Builtin => return None,
        "tokens" | "audit" | "roles" if auth_mode == AuthMode::Off => return None,
        _ => {}
    }
    let mut matched = format!("/{api}/v1/admin/{section}");
    match (
        section.as_ref(),
        segments.next(),
        segments.next(),
        segments.next(),
    ) {
        ("rescan" | "reindex" | "tokens" | "audit" | "roles" | "users", None, None, None) => {}
        ("sessions", Some(action), None, None) if decode(action)? == "revoke" => {
            matched.push_str("/revoke");
        }
        ("tokens" | "users", Some(id), Some(action), None) => {
            let action = decode(action)?;
            if !matches!(
                (section.as_ref(), action.as_ref()),
                ("tokens", "revoke") | ("users", "disable" | "reset")
            ) {
                return None;
            }
            // Axum only needs the ID to occupy one segment. The handler decodes it from the raw URI.
            matched.push('/');
            matched.push_str(id);
            matched.push('/');
            matched.push_str(&action);
        }
        _ => return None,
    }
    if matched == path {
        return None;
    }
    if let Some(query) = uri.query() {
        matched.push('?');
        matched.push_str(query);
    }
    matched.parse().ok()
}

fn admin_path_segments(path: &str) -> impl DoubleEndedIterator<Item = &str> {
    path.split('/').filter(|segment| !segment.is_empty())
}

async fn rescan(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let origin = call.origin_inputs(&state);
    call.run(&state, move |services| {
        let principal = origin.resolve_mutation(services)?.principal;
        let result = services.mutate().rescan(&principal);
        let snapshot = guarded_admin(&Method::POST, &uri, result)?;
        services.admin_rebuild_completed();
        Ok(respond_rest(
            &Method::POST,
            StatusCode::OK,
            &RescanResponse {
                status: "ok".into(),
                pages: page_count(snapshot.pages().len(), &uri)?,
            },
        )?)
    })
    .await
}

async fn reindex(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let principal = mutation_principal(&mut call, &state).await?;
    call.run(&state, move |services| {
        // The manage check and single-flight generation swap belong to the facade's blocking work.
        let result = services.mutate().reindex(&principal);
        Ok(match guarded_admin(&Method::POST, &uri, result)? {
            ReindexResult::Done(pages) => {
                services.admin_rebuild_completed();
                respond_rest(
                    &Method::POST,
                    StatusCode::OK,
                    &ReindexResponse {
                        status: "ok".into(),
                        pages: page_count(pages, &uri)?,
                    },
                )?
            }
            ReindexResult::InFlight => respond_error(
                &Method::POST,
                StatusCode::CONFLICT,
                ErrorCodes::REINDEX_IN_FLIGHT,
                "a reindex is already running",
            ),
        })
    })
    .await
}

pub(super) async fn mutation_principal(
    call: &mut AuthCall,
    state: &RouteState,
) -> AuthResult<Principal> {
    let origin = call.origin_inputs(state);
    call.run(state, move |services| {
        Ok(origin.resolve_mutation(services)?.principal)
    })
    .await
}

pub(super) fn guarded_admin<T>(
    method: &Method,
    uri: &Uri,
    result: Result<T, ServiceError>,
) -> Result<T, AuthRouteError> {
    result.map_err(|error| {
        AuthRouteError::Refused(Box::new(guarded_failure(
            method,
            uri,
            AmbiguityRemedy::QueryPin,
            error,
        )))
    })
}

fn page_count(count: usize, uri: &Uri) -> Result<i32, AuthRouteError> {
    guarded_admin(
        &Method::POST,
        uri,
        i32::try_from(count).map_err(|error| ServiceError::Internal(Box::new(error))),
    )
}

pub(super) fn admin_id(uri: &Uri) -> Result<String, AuthRouteError> {
    // Read the raw segment so an escaped slash still belongs to the ID and a plus stays literal.
    let path_id = admin_path_segments(uri.path())
        .nth_back(1)
        .map(|raw| decode_query_component(raw, false))
        .transpose()
        .map_err(|_| {
            AuthRouteError::Refused(Box::new(respond_error(
                &Method::POST,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_PATH,
                "Malformed percent-encoding in request path",
            )))
        })?;
    id_parameter(uri, path_id.as_deref())
        .map(|id| id.map_or_else(String::new, Cow::into_owned))
        .map_err(|_| invalid_admin_query(&Method::POST, uri))
}

pub(super) fn invalid_admin_query(method: &Method, uri: &Uri) -> AuthRouteError {
    AuthRouteError::Refused(Box::new(respond_error(
        method,
        StatusCode::BAD_REQUEST,
        ErrorCodes::INVALID_QUERY,
        &malformed_query_message(uri.query().unwrap_or_default()),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_matching_only_rewrites_paths_mounted_in_the_auth_mode() {
        for (mode, path) in [
            (AuthMode::Proxy, "/api/v1/admin/%75sers"),
            (AuthMode::Off, "/api/v1/admin/%74okens"),
        ] {
            let uri = path.parse().unwrap();
            assert!(admin_match_uri(&uri, mode).is_none(), "{mode}: {path}");
            assert!(admin_match_uri(&uri, AuthMode::Builtin).is_some(), "{path}");
        }
    }
}
