//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/AssetRoute.kt`.

use std::{net::IpAddr, sync::LazyLock};

use axum::body::Bytes;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, Method, StatusCode, header};
use plainbase_domain::{content::TreePath, root::ServerTopLevel, service::AssetReadOutcome};
use plainbase_protocol::ErrorCodes;

use super::page_routes::MissingAdmission;
use super::{
    AmbiguityRemedy, EmbeddedFrontend, asset_content_type, asset_needs_sandbox, decoded_tree_path,
    guarded_failure, principal_or_refuse, raw_path_after, respond_error,
    respond_unhandled_route_error, split_root_tail, static_resource_bytes,
};
use crate::{Admitted, RouteState};

static ASSET_PREFIX: LazyLock<String> = LazyLock::new(|| format!("/{}/", ServerTopLevel::ASSETS));

/// Serve a request selected by the assets mount, including its bare mount point.
pub async fn asset_route(
    state: RouteState,
    frontend: EmbeddedFrontend,
    request: Request,
) -> Response {
    let (request, _) = request.into_parts();
    let method = request.method.clone();
    if method != Method::GET {
        return StatusCode::NOT_FOUND.into_response();
    }
    let uri = request.uri.clone();
    let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let blocking = state.blocking().clone();
    blocking
        .run(&admitted, move |services| {
            let method = &request.method;
            let uri = &request.uri;
            let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
            let principal = match principal_or_refuse(
                services,
                &request.headers,
                peer.as_deref().unwrap_or_default(),
            ) {
                Ok(principal) => principal,
                Err(refusal) => return refusal.respond(method, uri),
            };
            let Some(raw) = raw_path_after(uri, ASSET_PREFIX.as_str()) else {
                return respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_PATH,
                    "Expected an asset path: /assets/{path}",
                );
            };
            // Decode the raw tail once. TreePath rejects traversal and normalizes names before
            // either the bundle lookup or the content facade sees them.
            let Some(decoded) = decoded_tree_path(raw) else {
                return respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_PATH,
                    &format!("Not a valid asset path: '{raw}'"),
                );
            };
            // Resolve the full tail before splitting out a root. Even a nested bundle path
            // must win over a content shadow, and the login shell needs these bytes anonymously.
            if let Some(bytes) = static_resource_bytes(&frontend, &decoded) {
                return asset_response(
                    Bytes::from_static(bytes),
                    asset_content_type(decoded.name()),
                );
            }
            let missing = |path: &TreePath| {
                respond_error(
                    method,
                    StatusCode::NOT_FOUND,
                    ErrorCodes::NOT_FOUND,
                    &format!("No such asset: {path}"),
                )
            };
            let Some((root, Some(path))) = split_root_tail(&decoded, state.inputs().roots()) else {
                return missing(&decoded);
            };
            // The facade checks access before membership and reads current bytes from disk.
            match services.read().asset_read(&principal, &root, &path) {
                Ok(AssetReadOutcome::Found { bytes }) => {
                    let content_type = asset_content_type(path.name());
                    let mut response = asset_response(Bytes::from(bytes), content_type);
                    // Only content can contain untrusted scriptable bytes. The SPA's bundled
                    // JavaScript and other trusted resources must remain usable by the shell.
                    if asset_needs_sandbox(content_type) {
                        response.headers_mut().insert(
                            header::CONTENT_SECURITY_POLICY,
                            HeaderValue::from_static("sandbox; script-src 'none'"),
                        );
                    }
                    response
                }
                Ok(AssetReadOutcome::NotContentAsset | AssetReadOutcome::IndexedButMissing) => {
                    missing(&path)
                }
                Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
            }
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

fn asset_response(bytes: Bytes, content_type: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response()
}
