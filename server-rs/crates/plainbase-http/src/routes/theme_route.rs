//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/ThemeRoute.kt`.

use axum::body::Bytes;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, Method, StatusCode, header};
use plainbase_domain::{root::ServerTopLevel, theming::ThemeMode};
use plainbase_protocol::ErrorCodes;

use super::page_routes::MissingAdmission;
use super::{
    CACHE_CONTROL_NO_STORE, decode_query_component, respond_error, respond_unhandled_route_error,
};
use crate::{Admitted, RouteState};

enum ThemeEndpoint {
    Definition(ThemeMode),
    Override,
}

/// Serve any method in the theme namespace. The embedded fallback resources have no URL here.
pub async fn theme_routes(state: RouteState, request: Request) -> Response {
    let (request, _) = request.into_parts();
    let method = &request.method;
    let uri = &request.uri;
    let mut response = match theme_endpoint(uri.path()) {
        None => respond_error(
            method,
            StatusCode::NOT_FOUND,
            ErrorCodes::NOT_FOUND,
            "No such theme endpoint",
        ),
        Some(_) if method != Method::GET => (
            StatusCode::METHOD_NOT_ALLOWED,
            [
                (header::ALLOW, "GET"),
                (header::CONTENT_TYPE, "text/plain; charset=UTF-8"),
            ],
        )
            .into_response(),
        Some(endpoint) => match request.extensions.get::<Admitted>() {
            Some(admitted) => match state
                .blocking()
                .run(admitted, move |services| match endpoint {
                    ThemeEndpoint::Definition(mode) => services.themes().definition(mode),
                    ThemeEndpoint::Override => services.themes().r#override(),
                })
                .await
            {
                Ok(bytes) => (
                    [(header::CONTENT_TYPE, "text/css; charset=UTF-8")],
                    Bytes::from(bytes),
                )
                    .into_response(),
                Err(error) => respond_unhandled_route_error(method, uri, &error),
            },
            None => respond_unhandled_route_error(method, uri, &MissingAdmission),
        },
    };
    // These headers are selected before reading CSS, so they also belong on the frozen 500.
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL_NO_STORE),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

fn theme_endpoint(path: &str) -> Option<ThemeEndpoint> {
    if path.ends_with('/') {
        return None;
    }
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let mount = decode_query_component(segments.next()?, false).ok()?;
    let file = decode_query_component(segments.next()?, false).ok()?;
    // Compare decoded segments separately so an encoded separator cannot create a route.
    if mount != ServerTopLevel::PLAINBASE || segments.next().is_some() {
        return None;
    }
    match file.as_ref() {
        "theme-light.css" => Some(ThemeEndpoint::Definition(ThemeMode::Light)),
        "theme-dark.css" => Some(ThemeEndpoint::Definition(ThemeMode::Dark)),
        "custom.css" => Some(ThemeEndpoint::Override),
        _ => None,
    }
}
