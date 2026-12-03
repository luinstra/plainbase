//! The Markdown route preserves UTF-8 bytes and uses the JSON route's replacement decoding for invalid bytes.

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{HeaderName, Request, StatusCode, header};
use indexmap::IndexMap;
use plainbase_domain::compat;
use serde_json::Value;
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::{assert_utf8_media_type, primitive_content};
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_module::rest_module_client;

pub const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
pub const FINAL_NEWLINE_PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b";

pub fn has_header_token(response: &Response, name: HeaderName, expected: &str) -> bool {
    response
        .headers()
        .get_all(name)
        .iter()
        .flat_map(|value| value.to_str().expect("text header value").split(','))
        .any(|token| compat::trim(token).eq_ignore_ascii_case(expected))
}

fn with_raw_pages<T>(
    raw_pages: IndexMap<&str, &[u8]>,
    run: impl AsyncFnOnce(Router) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_rest_services(
        NativeRestOptions {
            raw_pages,
            ..NativeRestOptions::default()
        },
        |parts| {
            let client = rest_module_client(parts)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(run(client))
        },
    )
}

async fn read_page(client: Router, id: &str, accept: &str) -> Result<Response, BoxError> {
    Ok(client
        .oneshot(
            Request::get(format!("/api/v1/pages/{id}"))
                .header(header::ACCEPT, accept)
                .body(Body::empty())?,
        )
        .await?)
}

#[test]
fn markdown_preserves_utf_8_source_bytes_and_headers_in_the_native_route() -> Result<(), BoxError> {
    let native = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/markdown-native/native.md"
    ));
    let final_newline = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/markdown-native/final-newline.md"
    ));
    // The reader must preserve the BOM and CRLF without adding a newline after the closing fence.
    let native = format!(
        "\u{feff}{}",
        native
            .strip_suffix('\n')
            .expect("fixture ends on its fence line")
            .replace('\n', "\r\n")
    );
    let pages = IndexMap::from([
        ("native.md", native.as_bytes()),
        ("final-newline.md", final_newline.as_bytes()),
    ]);
    assert_eq!(pages.len(), 2);

    with_raw_pages(pages, async |client| {
        for (id, expected) in [
            (PAGE_ID, native.as_bytes()),
            (FINAL_NEWLINE_PAGE_ID, final_newline.as_bytes()),
        ] {
            let response = read_page(client.clone(), id, "text/markdown").await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_utf8_media_type(&response, "text", "markdown");
            assert!(has_header_token(
                &response,
                header::CACHE_CONTROL,
                "no-store"
            ));
            assert_eq!(
                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                "nosniff"
            );
            assert!(!response.headers().contains_key(header::ETAG));
            assert_eq!(to_bytes(response.into_body(), usize::MAX).await?, expected);
        }
        Ok(())
    })
}

#[test]
fn markdown_uses_the_same_replacement_decode_as_json_for_invalid_utf_8() -> Result<(), BoxError> {
    let prefix = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/markdown-native/bad.md"
    ));
    let bytes = [prefix.as_bytes(), b"\xFF\xFE tail\n"].concat();
    let pages = IndexMap::from([("bad.md", bytes.as_slice())]);
    assert_eq!(pages.len(), 1);

    with_raw_pages(pages, async |client| {
        let markdown = read_page(client.clone(), PAGE_ID, "text/markdown").await?;
        let json = read_page(client, PAGE_ID, "application/json").await?;
        let json: Value = serde_json::from_slice(&to_bytes(json.into_body(), usize::MAX).await?)?;
        let decoded = primitive_content(json.get("markdown").expect("page Markdown"));
        assert_eq!(markdown.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(markdown.into_body(), usize::MAX).await?,
            decoded.as_bytes()
        );
        Ok(())
    })
}
