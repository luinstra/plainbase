//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/TreeRoute.kt`.

use std::net::IpAddr;

use axum::Router;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use http::{HeaderValue, header};
use plainbase_domain::root::ServerTopLevel;

use super::page_routes::{MissingAdmission, page_request_uri};
use super::{
    AmbiguityRemedy, api_not_found, guarded_failure, principal_or_refuse,
    respond_unhandled_route_error,
};
use crate::{Admitted, RouteState};

/// Serve the facade's read-gated, memoized JSON for the published snapshot.
pub fn tree_route() -> Router<RouteState> {
    Router::new().route(
        &format!("/{}/v1/tree", ServerTopLevel::API),
        any(api_not_found).get(read_tree).head(api_not_found),
    )
}

async fn read_tree(State(state): State<RouteState>, request: Request) -> Response {
    let uri = page_request_uri(&request).clone();
    let (request, _) = request.into_parts();
    let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&request.method, &uri, &MissingAdmission);
    };
    let method = request.method.clone();
    let raw_uri = uri.clone();
    let served = state
        .blocking()
        .run(&admitted, move |services| {
            let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
            let principal = match principal_or_refuse(
                services,
                &request.headers,
                peer.as_deref().unwrap_or_default(),
            ) {
                Ok(principal) => principal,
                Err(error) => return error.respond(&request.method, &raw_uri),
            };
            match services.read().tree(&principal) {
                // Send the cached JSON as-is so steady-state reads do not serialize it again.
                Ok(json) => (
                    [
                        (
                            header::CONTENT_TYPE,
                            HeaderValue::from_static("application/json"),
                        ),
                        (header::CONTENT_LENGTH, HeaderValue::from(json.len())),
                    ],
                    json,
                )
                    .into_response(),
                Err(error) => {
                    guarded_failure(&request.method, &raw_uri, AmbiguityRemedy::QueryPin, error)
                }
            }
        })
        .await;
    served.unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}
