//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/HealthRoute.kt`.

use std::borrow::Cow;

use axum::Router;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use http::header::HeaderValue;
use http::{StatusCode, header};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::{kt, root::ServerTopLevel};
use plainbase_protocol::ErrorCodes;
use serde::Serialize;

use super::markdown_negotiation::take_media_range;
use super::page_routes::page_request_uri;
use super::{respond_error, respond_rest, respond_unhandled_route_error};
use crate::{RouteInputs, RouteState};

/// Liveness stays `ok` when a root goes down. Restarting cannot remount a disk and would disrupt the surviving roots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HealthStatus {
    pub status: String,
    pub version: String,
    pub roots: Vec<RootHealth>,
}

/// One configured root, in registry order. Root names are public URL segments. Paths and exception details stay in logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RootHealth {
    pub root: String,
    pub available: bool,
    /// A fixed cause. Availability stays down until restart because a lost root's scan and identity cannot be trusted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A partially watched root can still serve. Its edits converge on a full pass until watch registration recovers.
    /// Persistent partial coverage can indicate a watch limit or an unreadable subtree.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<String>,
    /// Unwitnessed bindings without an absence proof return 503 and keep their rows. The count clears as pages are read again.
    pub limbo: usize,
}

/// Register the unauthenticated liveness probe. Its optional instance identity is public evidence, not a credential.
pub fn health_route(instance_id: Option<&str>) -> Router<RouteState> {
    let instance_id = instance_id.map(str::to_owned);
    Router::new().route(
        &format!("/{}", ServerTopLevel::HEALTHZ),
        any(method_not_allowed)
            .get(
                move |State(state): State<RouteState>, request: Request| async move {
                    read_health(state.inputs(), &request, instance_id.as_deref())
                },
            )
            .head(method_not_allowed),
    )
}

async fn method_not_allowed() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

fn read_health(inputs: &RouteInputs, request: &Request, instance_id: Option<&str>) -> Response {
    let method = request.method();
    let uri = page_request_uri(request);
    let instance_id = match instance_id.map(HeaderValue::from_str).transpose() {
        Ok(instance_id) => instance_id,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    let mut response = match accepts_json(request.headers().get(header::ACCEPT)) {
        Ok(true) => respond_rest(method, StatusCode::OK, &health_status(inputs))
            .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error)),
        Ok(false) => StatusCode::NOT_ACCEPTABLE.into_response(),
        Err(error) => {
            tracing::debug!(error = %kt::error_chain(&error), "rejected undecodable request {uri}");
            respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_PATH,
                "Malformed percent-encoding in request path",
            )
        }
    };
    if let Some(instance_id) = instance_id {
        response
            .headers_mut()
            .append("x-plainbase-instance", instance_id);
    }
    response
}

fn health_status(inputs: &RouteInputs) -> HealthStatus {
    // Read each holder once so all roots use the same view of it. Detached roots surface in the boot warning.
    let availability = inputs.availability.current();
    let degraded = inputs.convergence.degraded();
    let limbo = inputs.limbo.current();
    HealthStatus {
        status: "ok".to_owned(),
        version: PlainbaseConfig::VERSION.to_owned(),
        roots: inputs
            .roots()
            .map(|root| {
                let down = availability.unavailable().get(root);
                RootHealth {
                    root: root.value().to_owned(),
                    available: down.is_none(),
                    reason: down.map(|down| down.cause.name().to_ascii_lowercase()),
                    coverage: degraded.contains(root).then(|| "partial".to_owned()),
                    limbo: limbo.get(root).map_or(0, |bindings| bindings.len()),
                }
            })
            .collect(),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Illegal Accept header format: {field}")]
struct InvalidAccept {
    field: String,
    #[source]
    cause: BadMediaType,
}

#[derive(Debug, thiserror::Error)]
#[error("Bad Content-Type format: {0}")]
struct BadMediaType(String);

fn accepts_json(accept: Option<&HeaderValue>) -> Result<bool, InvalidAccept> {
    let Some(accept) = accept else {
        return Ok(true);
    };
    let field = match std::str::from_utf8(accept.as_bytes()) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => Cow::Owned(kt::decode_to_string(accept.as_bytes())),
    };
    let mut rest = field.as_ref();
    let mut matches = rest.is_empty();
    // The single JSON converter uses the first field. Parameters such as q only rank converters,
    // so even q=0 qualifies here. Keep parsing after a match because it rejects a malformed range anywhere.
    while !rest.is_empty() {
        let media = kt::trim(take_media_range(&mut rest, |_, _| {}));
        if matches!(media, "" | "*") {
            matches = true;
            continue;
        }
        let invalid = || InvalidAccept {
            field: field.to_string(),
            cause: BadMediaType(media.to_owned()),
        };
        let (media_type, subtype) = media.split_once('/').ok_or_else(invalid)?;
        let (media_type, subtype) = (kt::trim(media_type), kt::trim(subtype));
        if media_type.is_empty()
            || subtype.is_empty()
            || media_type.contains(' ')
            || subtype.contains([' ', '/'])
        {
            return Err(invalid());
        }
        matches |= (media_type == "*" || media_type.eq_ignore_ascii_case("application"))
            && (subtype == "*" || subtype.eq_ignore_ascii_case("json"));
    }
    Ok(matches)
}
