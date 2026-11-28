//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/RootPathDecodingNativeTest.kt`.
//!
//! Keep the raw request target and inspect the first response so redirects cannot hide a decoding
//! change. The encoded-slash cases distinguish a rejected address from a reachable page.

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode};
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_module::rest_module_client;

pub async fn no_redirect_get(
    client: &Router,
    path: &str,
) -> Result<Response, Box<dyn std::error::Error + Send + Sync>> {
    Ok(client
        .clone()
        .oneshot(Request::get(path).body(Body::empty())?)
        .await?)
}

pub async fn assert_shell(
    response: Response,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    read_assertions::assert_utf8_media_type(&response, "text", "html");
    assert!(
        read_assertions::body_as_text(response)
            .await?
            .contains(r#"<div id="root">"#)
    );
    Ok(())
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

struct RequestTargets {
    encoded_root: &'static str,
    canonical_root: &'static str,
    slash_in_root_tail: &'static str,
    slash_in_rooted_path: &'static str,
    invalid_utf8: &'static str,
    valid_multi_byte_utf8: &'static str,
}

fn request_targets() -> RequestTargets {
    let targets = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root-path-decoding-native/targets.txt"
    ));
    let [
        encoded_root,
        canonical_root,
        slash_in_root_tail,
        slash_in_rooted_path,
        invalid_utf8,
        valid_multi_byte_utf8,
    ] = targets
        .lines()
        .collect::<Vec<_>>()
        .try_into()
        .expect("six raw request targets for five path decoding cases");
    RequestTargets {
        encoded_root,
        canonical_root,
        slash_in_root_tail,
        slash_in_rooted_path,
        invalid_utf8,
        valid_multi_byte_utf8,
    }
}

#[test]
fn encoded_root_spelling_is_an_invariant_and_serves_the_same_shell_page() -> Result<(), BoxError> {
    with_native_client(async |client| {
        let targets = request_targets();
        let encoded = no_redirect_get(&client, targets.encoded_root).await?;
        let canonical = no_redirect_get(&client, targets.canonical_root).await?;
        assert_eq!(encoded.status(), StatusCode::OK);
        assert_eq!(canonical.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(canonical.into_body(), usize::MAX).await?,
            to_bytes(encoded.into_body(), usize::MAX).await?
        );
        Ok(())
    })
}

#[test]
fn encoded_slash_in_a_root_tail_is_rejected() -> Result<(), BoxError> {
    with_native_client(async |client| {
        assert_shell(no_redirect_get(&client, request_targets().slash_in_root_tail).await?).await
    })
}

#[test]
fn encoded_slash_in_a_rooted_path_is_rejected() -> Result<(), BoxError> {
    with_native_client(async |client| {
        assert_shell(no_redirect_get(&client, request_targets().slash_in_rooted_path).await?).await
    })
}

#[test]
fn invalid_utf8_in_a_rooted_path_serves_the_shell() -> Result<(), BoxError> {
    with_native_client(async |client| {
        assert_shell(no_redirect_get(&client, request_targets().invalid_utf8).await?).await
    })
}

#[test]
fn valid_multi_byte_utf8_in_a_rooted_path_serves_the_shell() -> Result<(), BoxError> {
    with_native_client(async |client| {
        let response = no_redirect_get(&client, request_targets().valid_multi_byte_utf8).await?;
        assert_eq!(response.status(), StatusCode::OK);
        read_assertions::assert_utf8_media_type(&response, "text", "html");
        assert!(
            read_assertions::body_as_text(response)
                .await?
                .contains(r#"<div id="root">"#)
        );
        Ok(())
    })
}
