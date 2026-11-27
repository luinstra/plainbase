//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/PreviewRoute.kt`.

use std::{borrow::Cow, net::IpAddr};

use axum::Router;
use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::post;
use http::{Method, StatusCode, Uri, request::Parts};
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::{RootName, RootRegistry, ServerTopLevel};
use plainbase_protocol::rest::PreviewResponse;
use plainbase_protocol::{ErrorCodes, HeadingDto};

use super::page_routes::{MissingAdmission, page_request_uri};
use super::page_write_routes::{has_markdown_content_type, receive_write_body};
use super::{
    AmbiguityRemedy, MalformedQueryComponent, api_not_found, decode_query_component,
    guarded_failure, malformed_query_message, principal_or_refuse, respond_error, respond_rest,
    respond_unhandled_route_error,
};
use crate::{Admitted, RouteState, Services};

const SYNTHETIC_PREVIEW_PATH: &str = "preview.md";

/// Mount the editor's read-only preview. It uses the index renderer and the current published
/// link space without creating a page, writing to disk or publishing an index update.
pub fn preview_route() -> Router<RouteState> {
    Router::new().route(
        &format!("/{}/v1/preview", ServerTopLevel::API),
        post(render_preview).fallback(api_not_found),
    )
}

async fn render_preview(State(state): State<RouteState>, request: Request) -> Response {
    let uri = page_request_uri(&request).clone();
    let (parts, body) = request.into_parts();
    let Some(admitted) = parts.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&parts.method, &uri, &MissingAdmission);
    };
    let method = parts.method.clone();
    let pre_body_uri = uri.clone();
    let blocking = state.blocking();
    let prepared = blocking
        .run(&admitted, move |services| -> Result<_, Box<Response>> {
            let principal = prepare_preview(services, &parts, &pre_body_uri)?;
            Ok((principal, parts))
        })
        .await;
    let (principal, parts) = match prepared {
        Ok(Ok(preview)) => preview,
        Ok(Err(response)) => return *response,
        Err(error) => return respond_unhandled_route_error(&method, &uri, &error),
    };

    let mut request = Request::from_parts(parts, body);
    let inputs = state.inputs();
    let bytes =
        match receive_write_body(&mut request, inputs.transport.max_write_body_bytes, &uri).await {
            Ok(bytes) => bytes,
            Err(response) => return *response,
        };
    let registry = inputs.registry.clone();
    let (render_method, render_uri) = (method.clone(), uri.clone());
    blocking
        .run(&admitted, move |services| {
            render_buffer(
                services,
                &render_method,
                &render_uri,
                &registry,
                &principal,
                &bytes,
            )
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

fn prepare_preview(
    services: &Services,
    request: &Parts,
    uri: &Uri,
) -> Result<Principal, Box<Response>> {
    let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
    let principal = principal_or_refuse(
        services,
        &request.headers,
        peer.as_deref().unwrap_or_default(),
    )
    .map_err(|error| Box::new(error.respond(&request.method, uri)))?;
    if !has_markdown_content_type(&request.headers) {
        return Err(Box::new(respond_error(
            &request.method,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCodes::UNSUPPORTED_MEDIA_TYPE,
            "Preview requires Content-Type: text/markdown (the raw document buffer)",
        )));
    }
    Ok(principal)
}

fn render_buffer(
    services: &Services,
    method: &Method,
    uri: &Uri,
    registry: &RootRegistry,
    principal: &Principal,
    bytes: &[u8],
) -> Response {
    let query = uri.query().unwrap_or_default();
    let (Ok(path), Ok(root)) = (
        preview_parameter(query, "path"),
        preview_parameter(query, "root"),
    ) else {
        return respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_QUERY,
            &malformed_query_message(query),
        );
    };
    // This path only locates links in the renderer. Encoded slashes legitimately separate path
    // segments, and an unusable path falls back to the content root for an unsaved buffer.
    let source_path = match path
        .as_deref()
        .and_then(TreePath::of)
        .map_or_else(|| TreePath::require(SYNTHETIC_PREVIEW_PATH), Ok)
    {
        Ok(path) => path,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    // Guessing a root would resolve links in the wrong published snapshot.
    let root = match root {
        None => RootName::PRIMARY,
        Some(raw) => {
            let Some(root) = RootName::of(&raw).filter(|root| registry.by_name(root).is_some())
            else {
                return respond_error(
                    method,
                    StatusCode::BAD_REQUEST,
                    ErrorCodes::INVALID_ROOT,
                    &format!("Unknown root: '{raw}'"),
                );
            };
            root
        }
    };
    match services
        .read()
        .preview(principal, &root, &source_path, bytes)
    {
        Ok(rendered) => respond_rest(
            method,
            StatusCode::OK,
            &PreviewResponse {
                html: rendered.html,
                headings: rendered.headings.iter().map(HeadingDto::from).collect(),
            },
        )
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error)),
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

fn preview_parameter<'a>(
    query: &'a str,
    key: &str,
) -> Result<Option<Cow<'a, str>>, MalformedQueryComponent> {
    let mut groups: Vec<(&str, Option<&str>)> = Vec::new();
    for field in query.split('&').take(1000) {
        let (name, value) = field
            .split_once('=')
            .map_or((field, None), |(name, value)| (name, Some(value)));
        let name = kt::trim(name);
        if !decode_query_component(name, false)?.eq_ignore_ascii_case(key) {
            continue;
        }
        // Names are grouped before decoding, so a bare key establishes its group's position.
        if let Some((_, first)) = groups
            .iter_mut()
            .find(|(raw, _)| raw.eq_ignore_ascii_case(name))
        {
            if first.is_none() {
                *first = value;
            }
        } else {
            groups.push((name, value));
        }
    }
    let first = groups.iter().find_map(|(_, value)| *value);
    if let Some(raw) = first {
        return decode_query_component(kt::trim(raw), true).map(Some);
    }
    // A bare root is a malformed pin. A bare path can use the synthetic location.
    Ok((key == "root" && !groups.is_empty()).then_some(Cow::Borrowed("")))
}
