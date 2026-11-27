//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/SpaShellRoute.kt`.

use std::net::IpAddr;

use axum::{
    Router,
    extract::{Request, State},
    response::{IntoResponse, Response},
    routing::{MethodRouter, get},
};
use http::{Method, StatusCode, request::Parts};
use plainbase_domain::root::ServerTopLevel;

use super::{
    EmbeddedFrontend, ExtractedPrincipal, browse_redirect_route, page_routes::MissingAdmission,
    permalink_route, principal_or_refuse_to_shell, respond_spa_shell,
    respond_unhandled_route_error, root_content_routes,
};
use crate::{Admitted, RouteInputs, RouteState, Services};

/// The SPA-owned route patterns, separate from the embedded bundle inventory. Browser tests of
/// selected deep links cover the server/frontend boundary without duplicating the frontend's table.
#[derive(Debug)]
pub struct SpaTopLevel;

impl SpaTopLevel {
    pub const SEGMENTS: &[&str] = &["admin", "discussions", "new", "review"];
    pub const PARAMETERIZED: &[&str] = &[
        "/review/{id}",
        "/discussions/{root}",
        "/discussions/{root}/{id}",
    ];
}

/// Serve a public SPA entry after checking credential transport and extraction.
pub async fn spa_shell_routes(
    state: RouteState,
    request: Request,
    frontend: EmbeddedFrontend,
) -> Response {
    run_browser_route(state, request, move |services, _, request, peer| {
        match principal_or_refuse_to_shell(
            services,
            &request.method,
            &request.uri,
            &request.headers,
            peer,
        ) {
            ExtractedPrincipal::Resolved(_) => respond_spa_shell(&frontend),
            ExtractedPrincipal::Refused(response) => response,
        }
    })
    .await
}

/// Mount just the document routes over a raw-path prefix fallback for wire tests. The caller
/// supplies sealed state and the HTTP admission and target-validation layers.
pub fn browser_a_test_routes(frontend: EmbeddedFrontend) -> Router<RouteState> {
    let shell = get(move |State(state), request| spa_shell_routes(state, request, frontend));
    mount_spa_shell(shell).fallback(move |State(state), request: Request| async move {
        if request.method() != Method::GET || request.uri().path() == "/" {
            return StatusCode::NOT_FOUND.into_response();
        }
        match request.uri().path().split('/').nth(1) {
            Some(ServerTopLevel::PERMALINK) => permalink_route(state, request, frontend).await,
            Some(ServerTopLevel::BROWSE) => browse_redirect_route(state, request, frontend).await,
            _ => root_content_routes(state, request, frontend).await,
        }
    })
}

fn mount_spa_shell<S: Clone + Send + Sync + 'static>(shell: MethodRouter<S>) -> Router<S> {
    let shell = shell.fallback(|| async { StatusCode::NOT_FOUND });
    let literal_shell = shell
        .clone()
        .head(|| async { StatusCode::METHOD_NOT_ALLOWED });
    let parameterized_shell = shell.head(|| async { StatusCode::NOT_FOUND });
    let mut routes = Router::new();
    for segment in SpaTopLevel::SEGMENTS {
        routes = routes.route(&format!("/{segment}"), literal_shell.clone());
    }
    for pattern in SpaTopLevel::PARAMETERIZED {
        routes = routes.route(pattern, parameterized_shell.clone());
    }
    routes
}

pub(super) async fn run_browser_route(
    state: RouteState,
    request: Request,
    serve: impl FnOnce(&Services, &RouteInputs, &Parts, &str) -> Response + Send + 'static,
) -> Response {
    let (request, _) = request.into_parts();
    let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&request.method, &request.uri, &MissingAdmission);
    };
    let method = request.method.clone();
    let uri = request.uri.clone();
    let blocking = state.blocking().clone();
    // Extraction can touch session state. Keep it and the rest of the read in one admitted hop.
    blocking
        .run(&admitted, move |services| {
            let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
            serve(
                services,
                state.inputs(),
                &request,
                peer.as_deref().unwrap_or_default(),
            )
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};
    use http::header;
    use tower::ServiceExt;

    use super::*;

    #[tokio::test]
    async fn spa_shell_head_responses_match_by_route_class() {
        let routes = mount_spa_shell(get(|| async { StatusCode::OK }));
        for (path, status) in [
            ("/admin", StatusCode::METHOD_NOT_ALLOWED),
            ("/review/fixture-id", StatusCode::NOT_FOUND),
        ] {
            let request = Request::builder()
                .method(Method::HEAD)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            let response = routes.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status, "{path}");
            assert_eq!(response.headers()[header::CONTENT_LENGTH], "0", "{path}");
            assert!(!response.headers().contains_key(header::ALLOW), "{path}");
            assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
        }
    }
}
