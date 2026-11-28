//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/WriteRouteNativeTest.kt`.
//!
//! Exercise the streaming request body and write-response serialization together through the
//! composed module. The conditional PUT covers both the saved response and stale-content error.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use indexmap::IndexMap;
use plainbase_domain::kt::decode_to_string;
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_auth::primitive_content;
use support::rest_module::rest_module_client;

const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const MARKDOWN: &str = "text/markdown";
const ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-route-native/native.md"
));
const EDIT_SUFFIX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-route-native/edit-suffix.txt"
));
const STALE_SUFFIX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-route-native/stale-suffix.txt"
));

#[test]
fn put_writes_on_a_matching_if_match_and_conflicts_on_a_stale_one_natively() -> Result<(), BoxError>
{
    with_rest_services(
        NativeRestOptions {
            pages: IndexMap::from([("guides/native.md", ORIGINAL)]),
            ..NativeRestOptions::default()
        },
        |parts| {
            // Each request receives the first response directly, including any redirect.
            let client = rest_module_client(parts)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let page = format!("/api/v1/pages/{PAGE_ID}");
                    // Use the GET's strong ETag as the precondition for both writes.
                    let get = Request::get(&page).body(Body::empty())?;
                    let got = client.clone().oneshot(get).await?;
                    assert_eq!(got.status(), StatusCode::OK);
                    let tag = got.headers().get(header::ETAG).ok_or("missing ETag")?;

                    let put = Request::put(&page)
                        .header(header::IF_MATCH, tag)
                        .header(header::CONTENT_TYPE, MARKDOWN)
                        .body(Body::from(format!("{ORIGINAL}{EDIT_SUFFIX}")))?;
                    let saved = client.clone().oneshot(put).await?;
                    assert_eq!(saved.status(), StatusCode::OK);
                    let body = decode_to_string(&to_bytes(saved.into_body(), usize::MAX).await?);
                    primitive_content(body.as_bytes(), &[], "content_hash")?;

                    let put = Request::put(&page)
                        .header(header::IF_MATCH, tag)
                        .header(header::CONTENT_TYPE, MARKDOWN)
                        .body(Body::from(format!("{ORIGINAL}{STALE_SUFFIX}")))?;
                    let stale = client.oneshot(put).await?;
                    assert_eq!(stale.status(), StatusCode::CONFLICT);
                    let body = decode_to_string(&to_bytes(stale.into_body(), usize::MAX).await?);
                    assert_eq!(
                        primitive_content(body.as_bytes(), &["error"], "code")?,
                        "conflict"
                    );
                    assert_eq!(
                        primitive_content(body.as_bytes(), &["error"], "reason")?,
                        "content_changed"
                    );
                    Ok(())
                })
        },
    )
}
