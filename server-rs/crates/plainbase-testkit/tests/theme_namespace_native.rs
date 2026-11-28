//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/ThemeNamespaceNativeTest.kt`.
//!
//! Exercise native path decoding through the theme namespace and alternate bundle readers.

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode, header};
use plainbase_http::routes::{
    EmbeddedFrontend, MissingEmbeddedThemeStylesheet, X_CONTENT_TYPE_OPTIONS, bundle_resource_bytes,
};
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
#[path = "browser_support/theme_response.rs"]
mod theme_response;

use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_module::rest_module_client;
use theme_response::{
    DARK_RESOURCE, LIGHT_RESOURCE, contains_fallback, error_code, has_media_type, header_values,
};

fn embedded_resource(path: &'static str) -> Result<&'static [u8], MissingEmbeddedThemeStylesheet> {
    bundle_resource_bytes(&EmbeddedFrontend::embedded(), path)
        .ok_or(MissingEmbeddedThemeStylesheet { path })
}

fn request_targets() -> [&'static str; 6] {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-namespace-native/targets.txt"
    ))
    .lines()
    .collect::<Vec<_>>()
    .try_into()
    .expect("one exact endpoint and five unreachable request targets")
}

fn with_native_client(
    run: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_rest_services(NativeRestOptions::default(), |parts| {
        let client = rest_module_client(parts)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(run(client))
    })
}

async fn get(client: Router, path: &str) -> Result<Response, BoxError> {
    // Send the original target and inspect the first response so redirects cannot hide exposure.
    Ok(client
        .oneshot(Request::get(path).body(Body::empty())?)
        .await?)
}

#[test]
fn fallback_resource_is_embedded_in_native_image() -> Result<(), BoxError> {
    assert!(!embedded_resource(LIGHT_RESOURCE)?.is_empty());
    Ok(())
}

#[test]
fn exact_light_endpoint_serves_embedded_definition() -> Result<(), BoxError> {
    let light = embedded_resource(LIGHT_RESOURCE)?;
    with_native_client(async |client| {
        let response = get(client, request_targets()[0]).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(has_media_type(&response, "text", "css"));
        assert_eq!(to_bytes(response.into_body(), usize::MAX).await?, light);
        Ok(())
    })
}

#[test]
fn encoded_asset_traversal_cannot_reach_fallback() -> Result<(), BoxError> {
    assert_unreachable(
        request_targets()[1],
        StatusCode::BAD_REQUEST,
        "invalid_path",
        false,
    )
}

#[test]
fn encoded_font_traversal_cannot_reach_fallback() -> Result<(), BoxError> {
    assert_unreachable(
        request_targets()[2],
        StatusCode::NOT_FOUND,
        "not_found",
        false,
    )
}

#[test]
fn encoded_namespace_remains_fail_closed() -> Result<(), BoxError> {
    assert_unreachable(
        request_targets()[3],
        StatusCode::NOT_FOUND,
        "not_found",
        true,
    )
}

#[test]
fn namespace_dot_segment_cannot_reach_fallback() -> Result<(), BoxError> {
    assert_unreachable(
        request_targets()[4],
        StatusCode::NOT_FOUND,
        "not_found",
        true,
    )
}

#[test]
fn plain_fallback_name_remains_fail_closed() -> Result<(), BoxError> {
    assert_unreachable(
        request_targets()[5],
        StatusCode::NOT_FOUND,
        "not_found",
        true,
    )
}

fn assert_unreachable(
    path: &str,
    status: StatusCode,
    expected_code: &str,
    namespace: bool,
) -> Result<(), BoxError> {
    let light = embedded_resource(LIGHT_RESOURCE)?;
    let dark = embedded_resource(DARK_RESOURCE)?;
    with_native_client(async |client| {
        let mut response = get(client, path).await?;
        let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
        let mut failures = Vec::new();
        let mut check = |passed: bool, message: String| {
            if !passed {
                failures.push(message);
            }
        };
        let content_type = response.headers().get(header::CONTENT_TYPE);
        check(
            !has_media_type(&response, "text", "css"),
            format!("not served as CSS: {content_type:?}"),
        );
        let contains_light = contains_fallback(&bytes, light);
        let contains_dark = contains_fallback(&bytes, dark);
        check(
            !contains_light && !contains_dark,
            format!("no fallback byte run: light={contains_light}, dark={contains_dark}"),
        );
        let actual_status = response.status();
        check(
            actual_status == status,
            format!("status family: expected {status}, got {actual_status}"),
        );
        check(
            has_media_type(&response, "application", "json"),
            format!("JSON content type: {content_type:?}"),
        );
        let code = error_code(&bytes);
        check(
            code.as_deref() == Some(expected_code),
            format!("error envelope: expected {expected_code}, got {code:?}"),
        );
        if namespace {
            let cache_control = header_values(&response, header::CACHE_CONTROL);
            let content_type_options = header_values(&response, X_CONTENT_TYPE_OPTIONS);
            check(
                cache_control == ["no-store"],
                format!("namespace cache policy: {cache_control:?}"),
            );
            check(
                content_type_options == ["nosniff"],
                format!("namespace MIME defense: {content_type_options:?}"),
            );
        }
        assert!(failures.is_empty(), "{path}\n{}", failures.join("\n"));
        Ok(())
    })
}
