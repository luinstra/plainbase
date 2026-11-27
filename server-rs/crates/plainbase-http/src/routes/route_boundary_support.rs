//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/RouteBoundarySupport.kt`.

use std::{borrow::Cow, error::Error, io};

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
pub use http::header::{CONTENT_SECURITY_POLICY, X_CONTENT_TYPE_OPTIONS};
use http::{Method, StatusCode, Uri, header};
use http_body_util::BodyExt;
use plainbase_domain::content::{DecodeResult, PercentCoding, TreePath};
use plainbase_domain::theming::ThemeBuiltins;
use plainbase_domain::{kt, root::RootName};
use plainbase_protocol::ErrorCodes;
use plainbase_protocol::rest::{BodyTooLargeBody, BodyTooLargeEnvelope};

use super::route_support::{respond_error, respond_rest};

/// Read only up to the cap, counting streamed bytes instead of trusting the request header.
pub async fn receive_body_capped(
    request: &mut Request,
    limit: i64,
) -> Result<Option<Vec<u8>>, RequestBodyError> {
    let declared_length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
        .and_then(kt::to_long_or_null);
    read_body_capped(request.body_mut(), limit, declared_length).await
}

#[derive(Debug, thiserror::Error)]
#[error("request body ended before Content-Length ({received}/{declared} bytes)")]
pub struct ShortRequestBodyException {
    pub received: u64,
    pub declared: u64,
    #[source]
    source: Option<axum::Error>,
}

impl IntoResponse for ShortRequestBodyException {
    fn into_response(self) -> Response {
        respond_error(
            &Method::POST,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_REQUEST_BODY,
            "Request body is shorter than declared Content-Length",
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RequestBodyError {
    #[error(transparent)]
    Short(#[from] ShortRequestBodyException),
    #[error(transparent)]
    Read(#[from] axum::Error),
}

/// Return `Ok(None)` on the first frame containing a byte beyond the cap. The engine owns draining.
pub async fn read_body_capped(
    body: &mut Body,
    limit: i64,
    declared_length: Option<i64>,
) -> Result<Option<Vec<u8>>, RequestBodyError> {
    let declared_length = declared_length.and_then(|length| u64::try_from(length).ok());
    let mut remaining = u64::try_from(limit).unwrap_or_default();
    let mut buffered = Vec::new();
    let source = loop {
        let frame = match body.frame().await {
            Some(Ok(frame)) => frame,
            Some(Err(error)) => break Some(error),
            None => break None,
        };
        if let Ok(data) = frame.into_data() {
            let count = data.len() as u64;
            // Refuse before copying or waiting for another frame. The engine can finish reading
            // the remainder without risking cancellation of the refusal response.
            if count > remaining {
                return Ok(None);
            }
            remaining -= count;
            buffered.extend_from_slice(&data);
        }
    };
    let received = buffered.len() as u64;
    // The declared length only catches a premature end before a handler uses the partial data.
    if let Some(declared) = declared_length
        && received < declared
        && source.as_ref().is_none_or(body_ended_early)
    {
        return Err(ShortRequestBodyException {
            received,
            declared,
            source,
        }
        .into());
    }
    match source {
        Some(error) => Err(error.into()),
        None => Ok(Some(buffered)),
    }
}

fn body_ended_early(error: &axum::Error) -> bool {
    // Hyper can signal an early end as a body error instead of returning end of stream.
    let mut cause: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(error) = cause {
        if error
            .downcast_ref::<io::Error>()
            .is_some_and(|error| error.kind() == io::ErrorKind::UnexpectedEof)
            || error
                .downcast_ref::<hyper::Error>()
                .is_some_and(hyper::Error::is_incomplete_message)
        {
            return true;
        }
        cause = error.source();
    }
    false
}

/// The shared 413 envelope names the configured byte limit.
pub fn respond_body_too_large(max_bytes: i64) -> Response {
    let envelope = BodyTooLargeEnvelope {
        error: BodyTooLargeBody {
            code: ErrorCodes::BODY_TOO_LARGE.to_owned(),
            message: format!("Request body exceeds the {max_bytes}-byte limit"),
            max_bytes,
        },
    };
    respond_rest(&Method::POST, StatusCode::PAYLOAD_TOO_LARGE, &envelope)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("malformed percent-encoding in query parameter")]
pub struct MalformedQueryComponent;

/// The query decoder accepts encoded slashes and replaces malformed UTF-8 within escape runs.
/// Only values interpret a literal plus sign as a space.
pub fn decode_query_component(
    raw: &str,
    plus_is_space: bool,
) -> Result<Cow<'_, str>, MalformedQueryComponent> {
    if !raw.contains('%') && !(plus_is_space && raw.contains('+')) {
        return Ok(Cow::Borrowed(raw));
    }
    let mut decoded = String::with_capacity(raw.len());
    let mut escaped = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '+' if plus_is_space => decoded.push(' '),
            '%' => {
                loop {
                    let high = chars
                        .next()
                        .and_then(|c| c.to_digit(16))
                        .ok_or(MalformedQueryComponent)?;
                    let low = chars
                        .next()
                        .and_then(|c| c.to_digit(16))
                        .ok_or(MalformedQueryComponent)?;
                    escaped.push((high * 16 + low) as u8);
                    if chars.next_if_eq(&'%').is_none() {
                        break;
                    }
                }
                decoded.push_str(&kt::decode_to_string(&escaped));
                escaped.clear();
            }
            _ => decoded.push(character),
        }
    }
    Ok(Cow::Owned(decoded))
}

fn raw_query_parameters(raw: &str) -> impl Iterator<Item = (&str, Option<&str>)> {
    // Empty fields also count toward the server's limit of 1000 query fields.
    raw.split('&').take(1000).filter_map(|field| {
        let (name, value) = match field.split_once('=') {
            Some((name, value)) => (name, Some(kt::trim(value))),
            None => (field, None),
        };
        let name = kt::trim(name);
        (!name.is_empty()).then_some((name, value))
    })
}

/// Give search parameters priority in the frozen diagnostic. An unknown field can still make the
/// entire request undecodable, because the HTTP layer validates the query before routing.
pub fn malformed_query_message(raw_query: &str) -> String {
    let parameter = ["q", "limit", "offset"].into_iter().find(|name| {
        raw_query_parameters(raw_query).any(|(key, value)| {
            // The query map hashes names with simple character lowercase, where İ maps to i.
            let matches_name = key.eq_ignore_ascii_case(name)
                || (*name == "limit"
                    && key.contains('İ')
                    && key.replace('İ', "i").eq_ignore_ascii_case(name));
            matches_name && value.is_some_and(|value| decode_query_component(value, true).is_err())
        })
    });
    format!(
        "{} contains malformed percent-encoding",
        parameter.unwrap_or("query string")
    )
}

/// Take the still-encoded tail, bypassing route parameters that may already have been decoded.
/// Kotlin matches the raw request target, so a URI with a scheme or authority cannot match.
/// A bare mount leaves no candidate path, so callers can name the expected form in their refusal.
#[must_use]
pub fn raw_path_after<'a>(uri: &'a Uri, prefix: &str) -> Option<&'a str> {
    if uri.scheme().is_some() || uri.authority().is_some() {
        return None;
    }
    uri.path()
        .strip_prefix(prefix)
        .filter(|tail| !tail.is_empty())
}

/// Decode exactly once, then validate the content-relative path and normalize its segments to NFC.
#[must_use]
pub fn decoded_tree_path(raw: &str) -> Option<TreePath> {
    let DecodeResult::Success(decoded) = PercentCoding::decode_once(raw, false) else {
        return None;
    };
    TreePath::of(&decoded)
}

/// Query pin grammar only. Root registration and ownership are decided later by the facade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootPin {
    Absent,
    Named(RootName),
    Malformed(String),
    Repeated,
}

pub fn root_pin(uri: &Uri) -> Result<RootPin, MalformedQueryComponent> {
    let mut present = false;
    let mut values = 0;
    let mut first = None;
    for (name, value) in raw_query_parameters(uri.query().unwrap_or_default()) {
        let name = decode_query_component(name, false)?;
        let value = value
            .map(|raw| decode_query_component(raw, true))
            .transpose()?;
        if name.eq_ignore_ascii_case("root") {
            present = true;
            if let Some(value) = value {
                values += 1;
                if first.is_none() {
                    first = Some(value);
                }
            }
        }
    }
    // A bare key has no value. When it stands alone it is a malformed pin, just like `?root=`.
    // Multiple values cannot safely select a root for a write, even if each slug is valid.
    Ok(match (present, values, first) {
        (false, _, _) => RootPin::Absent,
        (_, 2.., _) => RootPin::Repeated,
        (_, _, Some(raw)) => RootName::of(&raw)
            .map(RootPin::Named)
            .unwrap_or_else(|| RootPin::Malformed(raw.into_owned())),
        _ => RootPin::Malformed(String::new()),
    })
}

/// Grammar-valid pin. `None` means the request allows resolution without a root pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinResolved {
    pub root: Option<RootName>,
}

/// Refuse invalid pin syntax before the facade checks authorization or root registration.
pub fn pinned_root_or_refuse(method: &Method, uri: &Uri) -> Result<PinResolved, Box<Response>> {
    let (code, message) = match root_pin(uri) {
        Ok(RootPin::Absent) => return Ok(PinResolved { root: None }),
        Ok(RootPin::Named(root)) => return Ok(PinResolved { root: Some(root) }),
        Ok(RootPin::Malformed(raw)) => (
            ErrorCodes::INVALID_ROOT,
            format!("?root must be a valid root name: '{raw}'"),
        ),
        Ok(RootPin::Repeated) => (
            ErrorCodes::INVALID_ROOT,
            "?root was given more than once; name exactly one root".to_owned(),
        ),
        Err(_) => (
            ErrorCodes::INVALID_QUERY,
            malformed_query_message(uri.query().unwrap_or_default()),
        ),
    };
    Err(Box::new(respond_error(
        method,
        StatusCode::BAD_REQUEST,
        code,
        &message,
    )))
}

/// The first segment must name a registered root. Guessing a primary root would make a URL change
/// meaning when another root is registered. A bare root has no remainder.
#[must_use]
pub fn split_root_tail<'a>(
    path: &TreePath,
    known: impl IntoIterator<Item = &'a RootName>,
) -> Option<(RootName, Option<TreePath>)> {
    let (first, remainder) = path.segments().split_first()?;
    let root = RootName::of(first).filter(|root| known.into_iter().any(|known| root == known))?;
    let remainder = if remainder.is_empty() {
        None
    } else {
        // The remainder contains only whole, validated segments from the original path.
        Some(
            TreePath::require(&remainder.join("/")).expect("a nonempty suffix is a valid TreePath"),
        )
    };
    Some((root, remainder))
}

mod embedded_frontend_files {
    include!(concat!(env!("OUT_DIR"), "/frontend_files.rs"));
}

/// Immutable frontend resources embedded in the binary.
#[derive(Debug, Clone, Copy)]
pub struct EmbeddedFrontend {
    entries: &'static [(&'static str, &'static [u8])],
}

impl EmbeddedFrontend {
    pub const fn embedded() -> Self {
        Self::from_entries(embedded_frontend_files::EMBEDDED_FRONTEND_FILES)
    }

    pub const fn from_entries(entries: &'static [(&'static str, &'static [u8])]) -> Self {
        Self { entries }
    }
}

/// Revalidate shell HTML and the generic theme stylesheet on every request.
pub const CACHE_CONTROL_NO_CACHE: &str = "no-cache";

/// Prevent storage of dynamic theme responses.
pub const CACHE_CONTROL_NO_STORE: &str = "no-store";

pub fn respond_spa_shell(frontend: &EmbeddedFrontend) -> Response {
    respond_shell(frontend, StatusCode::OK)
}

/// The SPA renders the not-found view, while callers and crawlers see the actual status.
pub fn respond_shell_not_found(frontend: &EmbeddedFrontend) -> Response {
    respond_shell(frontend, StatusCode::NOT_FOUND)
}

fn respond_shell(frontend: &EmbeddedFrontend, status: StatusCode) -> Response {
    let Some(shell) = bundle_resource_bytes(frontend, "index.html") else {
        return respond_error(
            &Method::GET,
            StatusCode::NOT_FOUND,
            ErrorCodes::NOT_FOUND,
            "SPA shell is not bundled",
        );
    };
    // The security-header layer recognizes shell responses from this content type.
    (
        status,
        [
            (header::CACHE_CONTROL, CACHE_CONTROL_NO_CACHE),
            (header::CONTENT_TYPE, "text/html; charset=UTF-8"),
        ],
        Bytes::from_static(shell),
    )
        .into_response()
}

/// Bundle assets take precedence so a content file cannot shadow a script or stylesheet.
#[must_use]
pub fn static_resource_bytes(
    frontend: &EmbeddedFrontend,
    relative_path: &TreePath,
) -> Option<&'static [u8]> {
    bundle_resource_bytes(frontend, &format!("assets/{relative_path}"))
}

/// Read from the bundle's top level, separately from the asset lookup namespace.
#[must_use]
pub fn bundle_resource_bytes(frontend: &EmbeddedFrontend, relative: &str) -> Option<&'static [u8]> {
    frontend
        .entries
        .iter()
        .find_map(|&(name, bytes)| (name == relative).then_some(bytes))
}

#[derive(Debug, thiserror::Error)]
#[error("Missing embedded theme stylesheet: {path}")]
pub struct MissingEmbeddedThemeStylesheet {
    pub path: &'static str,
}

/// Both definitions are required to compose the theme service, even with an override configured.
pub fn embedded_theme_builtins(
    frontend: &EmbeddedFrontend,
) -> Result<ThemeBuiltins, MissingEmbeddedThemeStylesheet> {
    let required = |path| {
        bundle_resource_bytes(frontend, path)
            .map(<[u8]>::to_vec)
            .ok_or(MissingEmbeddedThemeStylesheet { path })
    };
    Ok(ThemeBuiltins {
        light: required("_plainbase/plainbase-theme-light.css")?,
        dark: required("_plainbase/plainbase-theme-dark.css")?,
    })
}

/// Serve a trusted bundle file with its emitted media type and MIME-sniff defense.
pub fn respond_bundle_file(frontend: &EmbeddedFrontend, relative: &str) -> Response {
    let Some(bytes) = bundle_resource_bytes(frontend, relative) else {
        return respond_error(
            &Method::GET,
            StatusCode::NOT_FOUND,
            ErrorCodes::NOT_FOUND,
            &format!("not bundled: {relative}"),
        );
    };
    (
        [
            (X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_TYPE, asset_content_type(relative)),
        ],
        Bytes::from_static(bytes),
    )
        .into_response()
}

/// Use UTF-8 for text assets, as required by the content tree's text conventions.
pub fn asset_content_type(file_name: &str) -> &'static str {
    let extension = file_name
        .rsplit_once('.')
        .map_or("", |(_, extension)| extension);
    match kt::lowercase(extension).as_str() {
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "css" => "text/css; charset=UTF-8",
        "js" | "mjs" => "text/javascript; charset=UTF-8",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "txt" => "text/plain; charset=UTF-8",
        "csv" => "text/csv; charset=UTF-8",
        "pdf" => "application/pdf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// A new media type is sandboxed until it is known to be inert as a top-level document.
#[must_use]
pub fn asset_needs_sandbox(content_type: &str) -> bool {
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim_ascii();
    ![
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "image/x-icon",
        "text/css",
        "text/plain",
        "text/csv",
        "application/json",
        "application/yaml",
        "application/octet-stream",
        "font/woff",
        "font/woff2",
    ]
    .iter()
    .any(|inert| media_type.eq_ignore_ascii_case(inert))
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use tokio_util::codec::{FramedRead, LinesCodec};

    use super::*;

    #[test]
    fn raw_path_after_matches_origin_form_but_not_absolute_form() {
        let origin_form = "/assets/icon.svg".parse::<Uri>().unwrap();
        let absolute_form = "http://example.test/assets/icon.svg"
            .parse::<Uri>()
            .unwrap();

        assert_eq!(raw_path_after(&origin_form, "/assets/"), Some("icon.svg"));
        assert_eq!(raw_path_after(&absolute_form, "/assets/"), None);
    }

    fn body_fixture() -> &'static str {
        let body = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/route-boundary/request-body.txt"
        ));
        assert_eq!(body.lines().count(), 1);
        body
    }

    #[tokio::test]
    async fn lying_content_length_does_not_bypass_the_cap() {
        let mut request = Request::builder()
            .header(header::CONTENT_LENGTH, "1")
            .body(Body::from(body_fixture()))
            .unwrap();
        assert_eq!(receive_body_capped(&mut request, 4).await.unwrap(), None);
    }

    #[tokio::test]
    async fn absent_content_length_still_enforces_the_cap() {
        let frames = FramedRead::new(&b"abc\ndef\n"[..], LinesCodec::new());
        let mut request = Request::new(Body::from_stream(frames));
        assert_eq!(receive_body_capped(&mut request, 4).await.unwrap(), None);
    }

    #[tokio::test]
    async fn short_content_length_body_is_refused() {
        let body = body_fixture();
        let mut request = Request::builder()
            .header(header::CONTENT_LENGTH, body.len() + 1)
            .body(Body::from(body))
            .unwrap();
        let error = receive_body_capped(&mut request, 64).await.unwrap_err();
        let RequestBodyError::Short(error) = error else {
            panic!("expected a short-body refusal, got {error}");
        };
        assert_eq!(error.received, body.len() as u64);
        assert_eq!(error.declared, body.len() as u64 + 1);
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            to_bytes(response.into_body(), 1024).await.unwrap(),
            r#"{"error":{"code":"invalid_request_body","message":"Request body is shorter than declared Content-Length"}}"#
        );
    }

    #[tokio::test]
    async fn correctly_framed_body_is_copied_byte_for_byte() {
        let body = body_fixture();
        let mut request = Request::builder()
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .unwrap();
        let received = receive_body_capped(&mut request, body.len() as i64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received, body.as_bytes());
    }
}
