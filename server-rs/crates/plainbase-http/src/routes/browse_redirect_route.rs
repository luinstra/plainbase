//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/BrowseRedirectRoute.kt`.

use std::sync::LazyLock;

use axum::{extract::Request, response::Response};
use http::StatusCode;
use plainbase_domain::{content::DiagramAsset, root::ServerTopLevel};
use plainbase_protocol::ErrorCodes;

use super::{
    AmbiguityRemedy, EmbeddedFrontend, ExtractedPrincipal, decoded_tree_path, guarded_failure,
    principal_or_refuse_to_shell, raw_path_after, respond_error, respond_redirect_preserving_query,
    respond_shell_not_found, respond_spa_shell, respond_unhandled_route_error,
    spa_shell_route::run_browser_route, split_root_tail,
};
use crate::RouteState;

static BROWSE_PREFIX: LazyLock<String> = LazyLock::new(|| format!("/{}/", ServerTopLevel::BROWSE));

/// Redirect an exact rooted file path to its current URL. Standalone diagrams get the public shell
/// after path validation; the shell fetches their bytes from the guarded asset route.
pub async fn browse_redirect_route(
    state: RouteState,
    request: Request,
    frontend: EmbeddedFrontend,
) -> Response {
    run_browser_route(state, request, move |services, inputs, request, peer| {
        let method = &request.method;
        let uri = &request.uri;
        let principal =
            match principal_or_refuse_to_shell(services, method, uri, &request.headers, peer) {
                ExtractedPrincipal::Resolved(principal) => principal,
                ExtractedPrincipal::Refused(response) => return response,
            };
        let Some(raw) = raw_path_after(uri, BROWSE_PREFIX.as_str()) else {
            return respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_PATH,
                "Expected a content file path: /browse/{file-path}",
            );
        };
        let decoded = decoded_tree_path(raw);
        // Lowercase `.mmd` still selects the diagram arm when its raw address is malformed.
        if raw.ends_with(".mmd") || decoded.as_ref().is_some_and(DiagramAsset::is_standalone) {
            return match decoded
                .as_ref()
                .and_then(|path| split_root_tail(path, inputs.roots()))
            {
                Some((_, Some(path))) if DiagramAsset::is_browser_addressable(&path) => {
                    respond_spa_shell(&frontend)
                }
                _ => respond_shell_not_found(&frontend),
            };
        }

        let invalid_path = || {
            respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_PATH,
                &format!("Not a valid file path: '{raw}'"),
            )
        };
        let missing_file = |path: &str| {
            respond_error(
                method,
                StatusCode::NOT_FOUND,
                ErrorCodes::NOT_FOUND,
                &format!("No such page file: {path}"),
            )
        };
        let Some(decoded) = decoded else {
            return invalid_path();
        };
        // A bare known root is a malformed file address. An unknown first segment names no file
        // in any root, even if the exact tail happens to exist under the primary.
        let (root, path) = match split_root_tail(&decoded, inputs.roots()) {
            Some((root, Some(path))) => (root, path),
            Some((_, None)) => return invalid_path(),
            None => return missing_file(&decoded.value()),
        };
        // The facade gates by read permission and root availability before using its snapshot.
        // Its permalink fallback gives a path-space collision loser a durable redirect target.
        match services.read().browse_target(&principal, &root, &path) {
            Ok(Some(target)) => respond_redirect_preserving_query(uri, &target, false)
                .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error)),
            Ok(None) => missing_file(&path.value()),
            Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
        }
    })
    .await
}
