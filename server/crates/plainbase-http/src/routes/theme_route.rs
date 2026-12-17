//! Serves theme stylesheets and handles theme route errors.

use axum::body::Bytes;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, Method, StatusCode, header};
use plainbase_domain::{
    root::ServerTopLevel,
    theming::{ThemeMode, ThemeName},
};
use plainbase_protocol::ErrorCodes;

use super::page_routes::MissingAdmission;
use super::{
    CACHE_CONTROL_NO_STORE, decode_query_component, respond_error, respond_unhandled_route_error,
};
use crate::{Admitted, RouteState};

enum ThemeEndpoint {
    Definition(ThemeMode),
    Override,
    Named(ThemeName, ThemeMode),
}

enum ThemeAnswer {
    Css(Vec<u8>),
    NotFound,
    MethodNotAllowed,
}

/// Serve any method in the theme namespace. The embedded fallback resources have no URL here.
pub async fn theme_routes(state: RouteState, request: Request) -> Response {
    let (request, _) = request.into_parts();
    let method = &request.method;
    let uri = &request.uri;
    let mut response = match theme_endpoint(uri.path()) {
        None => not_found(method),
        // Only the port knows the declared and shipped names, so a named path enters the hop for every method.
        Some(ThemeEndpoint::Definition(_) | ThemeEndpoint::Override) if method != Method::GET => {
            method_not_allowed()
        }
        Some(endpoint) => match request.extensions.get::<Admitted>() {
            Some(admitted) => {
                let get = method == Method::GET;
                match state
                    .blocking()
                    .run(admitted, move |services| {
                        let themes = services.themes();
                        match endpoint {
                            ThemeEndpoint::Definition(mode) => {
                                ThemeAnswer::Css(themes.definition(mode))
                            }
                            ThemeEndpoint::Override => ThemeAnswer::Css(themes.r#override()),
                            ThemeEndpoint::Named(name, mode) if get => themes
                                .named(&name, mode)
                                .map_or(ThemeAnswer::NotFound, ThemeAnswer::Css),
                            ThemeEndpoint::Named(name, _)
                                if themes.catalog().names.contains(&name) =>
                            {
                                ThemeAnswer::MethodNotAllowed
                            }
                            ThemeEndpoint::Named(..) => ThemeAnswer::NotFound,
                        }
                    })
                    .await
                {
                    Ok(ThemeAnswer::Css(bytes)) => (
                        [(header::CONTENT_TYPE, "text/css; charset=UTF-8")],
                        Bytes::from(bytes),
                    )
                        .into_response(),
                    Ok(ThemeAnswer::NotFound) => not_found(method),
                    Ok(ThemeAnswer::MethodNotAllowed) => method_not_allowed(),
                    Err(error) => respond_unhandled_route_error(method, uri, &error),
                }
            }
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

fn not_found(method: &Method) -> Response {
    respond_error(
        method,
        StatusCode::NOT_FOUND,
        ErrorCodes::NOT_FOUND,
        "No such theme endpoint",
    )
}

fn method_not_allowed() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [
            (header::ALLOW, "GET"),
            (header::CONTENT_TYPE, "text/plain; charset=UTF-8"),
        ],
    )
        .into_response()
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
        file => {
            let stem = file.strip_prefix("theme-")?;
            let (name, mode) = match stem.strip_suffix("-light.css") {
                Some(name) => (name, ThemeMode::Light),
                None => (stem.strip_suffix("-dark.css")?, ThemeMode::Dark),
            };
            Some(ThemeEndpoint::Named(ThemeName::of(name)?, mode))
        }
    }
}
