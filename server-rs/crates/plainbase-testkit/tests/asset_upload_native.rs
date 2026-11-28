//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/AssetUploadNativeTest.kt`.
//!
//! The seeded page gives the upload a real target directory. Serving the response URL exercises
//! the exclusive write, rebuild, response serialization and asset lookup together.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode};
use indexmap::IndexMap;
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_module::rest_module_client;

const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/asset-upload-native/native.md"
));
const PNG: &[u8; 8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/asset-upload-native/n.png"
));

#[test]
fn an_asset_uploads_and_serves_back_natively() -> Result<(), BoxError> {
    with_rest_services(
        NativeRestOptions {
            pages: IndexMap::from([("guides/native.md", PAGE)]),
            ..NativeRestOptions::default()
        },
        |parts| {
            // A direct router request exposes redirects instead of following them.
            let client = rest_module_client(parts)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let post =
                        Request::post(format!("/api/v1/pages/{PAGE_ID}/assets?filename=n.png"))
                            .body(Body::from(PNG.as_slice()))?;
                    let uploaded = client.clone().oneshot(post).await?;
                    assert_eq!(uploaded.status(), StatusCode::CREATED);
                    let body = to_bytes(uploaded.into_body(), usize::MAX).await?;
                    let body: serde_json::Value = serde_json::from_slice(&body)?;
                    let url = body["url"].as_str().ok_or("upload response URL missing")?;
                    assert!(!url.is_empty());
                    assert_eq!(url, "/assets/docs/guides/n.png");

                    let served = client
                        .oneshot(Request::get(url).body(Body::empty())?)
                        .await?;
                    assert_eq!(served.status(), StatusCode::OK);
                    assert_eq!(
                        to_bytes(served.into_body(), usize::MAX).await?.as_ref(),
                        PNG
                    );
                    Ok(())
                })
        },
    )
}
