//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/ApiFallbackRoute.kt`.

use axum::Router;
use axum::extract::Request;
use axum::response::Response;
use axum::routing::any;
use http::StatusCode;
use plainbase_domain::root::ServerTopLevel;
use plainbase_protocol::ErrorCodes;

use super::{page_request_uri, respond_error};
use crate::RouteState;

/// Keep unknown API targets under the JSON error contract, including the bare mount and HEAD.
pub fn api_fallback_route() -> Router<RouteState> {
    let mount = format!("/{}", ServerTopLevel::API);
    Router::new()
        .route(&mount, any(api_not_found))
        .route(&format!("{mount}/"), any(api_not_found))
        .route(&format!("{mount}/{{*tail}}"), any(api_not_found))
}

/// The method fallback for a matched API path also answers with the requested path's envelope.
pub async fn api_not_found(request: Request) -> Response {
    respond_error(
        request.method(),
        StatusCode::NOT_FOUND,
        ErrorCodes::NOT_FOUND,
        &format!(
            "No such API endpoint: {}",
            page_request_uri(&request).path()
        ),
    )
}
