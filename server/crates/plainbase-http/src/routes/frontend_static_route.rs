//! Serves static resources from the embedded frontend bundle.

use std::{borrow::Cow, net::IpAddr};

use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, Method, StatusCode, Uri, header};
use plainbase_domain::{compat, root::ServerTopLevel};
use plainbase_protocol::ErrorCodes;

use super::page_routes::MissingAdmission;
use super::{
    CACHE_CONTROL_NO_CACHE, EmbeddedFrontend, ExtractedPrincipal, MalformedQueryComponent,
    decode_query_component, malformed_query_message, principal_or_refuse_to_shell,
    respond_bundle_file, respond_error, respond_spa_shell, respond_unhandled_route_error,
};
use crate::{Admitted, RouteState};

/// Top-level bundle ownership. Bundle entries outside this inventory have no static route.
#[derive(Debug)]
pub struct FrontendBundle;

/// A bundle entry served by a separate route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnedBundleEntry {
    pub name: &'static str,
    pub owner: FrontendBundleOwner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrontendBundleOwner {
    AssetRoute,
    /// Only the fixed public theme endpoints and configured named pairs serve CSS from this namespace.
    ThemeRoute,
}

impl FrontendBundleOwner {
    pub const fn top_level_segment(self) -> &'static str {
        match self {
            Self::AssetRoute => ServerTopLevel::ASSETS,
            Self::ThemeRoute => ServerTopLevel::PLAINBASE,
        }
    }
}

/// A path selected by the fixed-file or flat-directory registration.
#[derive(Debug)]
pub struct FrontendStaticPath(StaticPath);

#[derive(Debug)]
enum StaticPath {
    File(&'static str),
    Directory { name: &'static str, file: String },
}

impl FrontendBundle {
    pub const SHELL: &str = "index.html";
    pub const THEME_GENERIC: &str = "plainbase-theme-generic.css";
    pub const FILES: &[&str] = &[
        "apple-touch-icon.png",
        "favicon.svg",
        Self::SHELL,
        "plainbase-logo-dark.svg",
        "plainbase-logo.svg",
        Self::THEME_GENERIC,
    ];
    pub const DIRECTORIES: &[&str] = &["fonts"];
    pub const OWNED_ELSEWHERE: &[OwnedBundleEntry] = &[
        OwnedBundleEntry {
            name: FrontendBundleOwner::AssetRoute.top_level_segment(),
            owner: FrontendBundleOwner::AssetRoute,
        },
        OwnedBundleEntry {
            name: FrontendBundleOwner::ThemeRoute.top_level_segment(),
            owner: FrontendBundleOwner::ThemeRoute,
        },
    ];

    /// The directory registration takes one segment. An encoded separator within that segment
    /// stays part of the file parameter and must still pass the filename check.
    #[must_use]
    pub fn match_path(path: &str) -> Option<FrontendStaticPath> {
        if path.ends_with('/') {
            return None;
        }
        let mut segments = path.split('/').filter(|segment| !segment.is_empty());
        let first = decode_query_component(segments.next()?, false).ok()?;
        let matched = if let Some(file) = segments.next() {
            let name = Self::DIRECTORIES
                .iter()
                .copied()
                .find(|&name| name == first)?;
            if segments.next().is_some() {
                return None;
            }
            StaticPath::Directory {
                name,
                file: decode_query_component(file, false).ok()?.into_owned(),
            }
        } else {
            StaticPath::File(Self::FILES.iter().copied().find(|&name| name == first)?)
        };
        Some(FrontendStaticPath(matched))
    }

    /// Require a whole ASCII filename, with an alphanumeric first byte.
    #[must_use]
    pub fn file_name_matches(file: &str) -> bool {
        let mut bytes = file.bytes();
        bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    }
}

/// Serve a path selected by [`FrontendBundle::match_path`].
pub async fn frontend_static_routes(
    state: RouteState,
    frontend: EmbeddedFrontend,
    matched: FrontendStaticPath,
    request: Request,
) -> Response {
    let (request, _) = request.into_parts();
    match matched.0 {
        StaticPath::File(_) if request.method != Method::GET => {
            StatusCode::METHOD_NOT_ALLOWED.into_response()
        }
        StaticPath::File(FrontendBundle::SHELL) => {
            // The shell is public, but must refuse an insecure credential before serving HTML.
            // The shared HTML responder sets the content type that triggers the shell's CSP layer.
            let method = request.method.clone();
            let uri = request.uri.clone();
            let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
                return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
            };
            state
                .blocking()
                .run(&admitted, move |services| {
                    let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
                    match principal_or_refuse_to_shell(
                        services,
                        &request.method,
                        &request.uri,
                        &request.headers,
                        peer.as_deref().unwrap_or_default(),
                    ) {
                        ExtractedPrincipal::Resolved(_) => respond_spa_shell(&frontend),
                        ExtractedPrincipal::Refused(response) => response,
                    }
                })
                .await
                .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
        }
        StaticPath::File(name) => {
            // The login view needs its own logo and favicon before a session exists.
            let mut response = respond_bundle_file(&frontend, name);
            if name == FrontendBundle::THEME_GENERIC {
                response.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static(CACHE_CONTROL_NO_CACHE),
                );
            }
            response
        }
        StaticPath::Directory { .. } if request.method != Method::GET => {
            StatusCode::NOT_FOUND.into_response()
        }
        StaticPath::Directory { name, file } => {
            let file = match file_parameter(&request.uri, &file) {
                Ok(file) => file,
                Err(_) => {
                    return respond_error(
                        &request.method,
                        StatusCode::BAD_REQUEST,
                        ErrorCodes::INVALID_QUERY,
                        &malformed_query_message(request.uri.query().unwrap_or_default()),
                    );
                }
            };
            if FrontendBundle::file_name_matches(&file) {
                respond_bundle_file(&frontend, &format!("{name}/{file}"))
            } else {
                respond_error(
                    &request.method,
                    StatusCode::NOT_FOUND,
                    ErrorCodes::NOT_FOUND,
                    "not bundled",
                )
            }
        }
    }
}

fn file_parameter<'a>(
    uri: &'a Uri,
    path_file: &'a str,
) -> Result<Cow<'a, str>, MalformedQueryComponent> {
    // The query can supply the file parameter, but only the same filename gate can admit it.
    // Group spellings before decoding values, so a bare key still establishes query order.
    let mut groups: Vec<(&str, Option<&str>)> = Vec::new();
    for field in uri.query().unwrap_or_default().split('&').take(1000) {
        let (key, value) = field.split_once('=').map_or((field, None), |(key, value)| {
            (key, Some(compat::trim(value)))
        });
        let key = compat::trim(key);
        if !decode_query_component(key, false)?.eq_ignore_ascii_case("file") {
            continue;
        }
        if let Some((_, first)) = groups
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
        {
            if first.is_none() {
                *first = value;
            }
        } else {
            groups.push((key, value));
        }
    }
    groups
        .into_iter()
        .find_map(|(_, value)| value)
        .map_or(Ok(Cow::Borrowed(path_file)), |value| {
            decode_query_component(value, true)
        })
}
