//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/SearchRoute.kt`.

use std::net::IpAddr;

use axum::Router;
use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::any;
use http::{StatusCode, Uri, request::Parts};
use plainbase_domain::kt;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::{RootName, ServerTopLevel};
use plainbase_domain::service::Outcome;
use plainbase_protocol::{ErrorCodes, SearchResponse};

use super::page_routes::{MissingAdmission, page_request_uri};
use super::{
    AmbiguityRemedy, api_not_found, decode_query_component, guarded_failure,
    malformed_query_message, pinned_root_or_refuse, principal_or_refuse, respond_error,
    respond_rest, respond_unhandled_route_error,
};
use crate::{Admitted, RouteState, Services};

/// Register the read-gated search endpoint. The facade owns query grammar and engine selection.
pub fn search_route() -> Router<RouteState> {
    Router::new().route(
        &format!("/{}/v1/search", ServerTopLevel::API),
        any(api_not_found).get(read_search).head(api_not_found),
    )
}

async fn read_search(State(state): State<RouteState>, request: Request) -> Response {
    let uri = page_request_uri(&request).clone();
    let (request, _) = request.into_parts();
    let method = request.method.clone();
    let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let blocking = state.blocking();
    let raw_uri = uri.clone();
    let search = match blocking
        .run(&admitted, move |services| {
            prepare_search(services, &request, &raw_uri)
        })
        .await
    {
        Ok(Ok(search)) => search,
        Ok(Err(response)) => return *response,
        Err(error) => return respond_unhandled_route_error(&method, &uri, &error),
    };

    // The facade's read gate and database query stay on the blocking pool after request checks.
    let (search_method, search_uri) = (method.clone(), uri.clone());
    blocking
        .run(&admitted, move |services| {
            let method = &search_method;
            let uri = &search_uri;
            match services.read().search(
                &search.principal,
                search.q.as_deref(),
                search.limit.as_deref(),
                search.offset.as_deref(),
                search.root.as_ref(),
            ) {
                Ok(Outcome::InvalidQuery(message)) => respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_QUERY,
                    &message,
                ),
                Ok(Outcome::InvalidRoot(message)) => respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_ROOT,
                    &message,
                ),
                Ok(Outcome::Results(payload)) => {
                    respond_rest(method, StatusCode::OK, &SearchResponse::from(&payload))
                        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error))
                }
                Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
            }
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

struct SearchRequest {
    principal: Principal,
    q: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
    root: Option<RootName>,
}

fn prepare_search(
    services: &Services,
    request: &Parts,
    uri: &Uri,
) -> Result<SearchRequest, Box<Response>> {
    let method = &request.method;
    let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
    let principal = principal_or_refuse(
        services,
        &request.headers,
        peer.as_deref().unwrap_or_default(),
    )
    .map_err(|error| Box::new(error.respond(method, uri)))?;

    let query = uri.query().unwrap_or_default();
    let raw_value = |name: &str| {
        // Match names before percent decoding. A bare field has no value, and repeated values use the first.
        let raw = query
            .split('&')
            .take(1000)
            .filter_map(|field| field.split_once('='))
            .find_map(|(key, value)| {
                kt::trim(key)
                    .eq_ignore_ascii_case(name)
                    .then(|| kt::trim(value))
            });
        raw.map(|value| decode_query_component(value, true))
            .transpose()
            .map_err(|_| {
                Box::new(respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_QUERY,
                    &malformed_query_message(query),
                ))
            })
    };
    let q = raw_value("q")?.map(|value| value.into_owned());
    let limit = raw_value("limit")?.map(|value| value.into_owned());
    let offset = raw_value("offset")?.map(|value| value.into_owned());
    // The defensive decoder checks the raw root value too; the pin parser applies the root grammar.
    raw_value("root")?;
    let root = pinned_root_or_refuse(method, uri)?.root;
    Ok(SearchRequest {
        principal,
        q,
        limit,
        offset,
        root,
    })
}
