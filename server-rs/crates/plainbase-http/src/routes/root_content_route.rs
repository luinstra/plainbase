//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/RootContentRoute.kt`.

use axum::{extract::Request, response::Response};
use http::{Method, StatusCode, request::Parts};
use plainbase_domain::service::ServiceError;
use plainbase_protocol::ErrorCodes;

use super::{
    AmbiguityRemedy, EmbeddedFrontend, ExtractedPrincipal, PageRepresentation,
    accept_page_representation, append_accept_vary, decoded_tree_path, guarded_failure,
    markdown_cache_headers, principal_or_refuse_to_shell, raw_path_after, respond_error,
    respond_markdown, respond_redirect_preserving_query, respond_shell_not_found,
    respond_spa_shell, respond_unhandled_route_error, spa_shell_route::run_browser_route,
    split_root_tail,
};
use crate::{RouteInputs, RouteState, Services};

/// Serve a root landing or browser document path. An explicit Markdown document request goes
/// through the guarded read facade, while HTML keeps the public shell and readable alias redirects.
pub async fn root_content_routes(
    state: RouteState,
    request: Request,
    frontend: EmbeddedFrontend,
) -> Response {
    let markdown = accept_page_representation(request.headers(), PageRepresentation::Html)
        == PageRepresentation::Markdown;
    let has_document_tail = raw_path_after(request.uri(), "/").is_some_and(|tail| {
        tail.strip_suffix('/').unwrap_or(tail).contains('/')
            || tail.contains("%2f")
            || tail.contains("%2F")
    });
    let mut response = run_browser_route(state, request, move |services, inputs, request, peer| {
        serve_root_content(services, inputs, request, peer, frontend, markdown)
    })
    .await;
    append_accept_vary(response.headers_mut());
    // Set the negotiated document's cache policy even on a transport refusal. A bare root can
    // still serve the shell with its usual cache policy when the client asks for Markdown.
    if markdown && has_document_tail {
        markdown_cache_headers(response.headers_mut());
    }
    response
}

fn serve_root_content(
    services: &Services,
    inputs: &RouteInputs,
    request: &Parts,
    peer: &str,
    frontend: EmbeddedFrontend,
    markdown: bool,
) -> Response {
    let method = &request.method;
    let uri = &request.uri;
    let principal =
        match principal_or_refuse_to_shell(services, method, uri, &request.headers, peer) {
            ExtractedPrincipal::Resolved(principal) => principal,
            ExtractedPrincipal::Refused(response) => return response,
        };
    let Some(raw) = raw_path_after(uri, "/") else {
        return respond_shell_not_found(&frontend);
    };
    let stripped = raw.strip_suffix('/').unwrap_or(raw);
    let invalid_or_unknown_path = || {
        if markdown {
            let mut response =
                page_path_not_found(method, &format!("No page at path '{stripped}'"));
            markdown_cache_headers(response.headers_mut());
            response
        } else {
            respond_shell_not_found(&frontend)
        }
    };
    let Some(path) = decoded_tree_path(stripped) else {
        return invalid_or_unknown_path();
    };
    let Some((root, remainder)) = split_root_tail(&path, inputs.roots()) else {
        return invalid_or_unknown_path();
    };
    let Some(remainder) = remainder else {
        return respond_spa_shell(&frontend);
    };

    let read = services.read();
    if markdown {
        return match read.page_by_url_path(&principal, &root, &remainder) {
            Ok(Some(payload)) => respond_markdown(payload.page.markdown.clone()),
            Ok(None) => page_path_not_found(method, &format!("No page at path {}", path.value())),
            Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
        };
    }

    // The facade lets live canonical paths shadow aliases and treats denied aliases as misses.
    // The HTML shell renders an outage of the addressed root; other failures keep their response.
    match read.resolve_root_content_redirect(&principal, &root, &remainder) {
        Ok(Some(target)) => respond_redirect_preserving_query(uri, &target, true)
            .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error)),
        Ok(None) | Err(ServiceError::RootUnavailable(_)) => respond_spa_shell(&frontend),
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

fn page_path_not_found(method: &Method, message: &str) -> Response {
    respond_error(
        method,
        StatusCode::NOT_FOUND,
        ErrorCodes::PAGE_NOT_FOUND,
        message,
    )
}
