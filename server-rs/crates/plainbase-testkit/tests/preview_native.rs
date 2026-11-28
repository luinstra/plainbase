//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/PreviewNativeTest.kt`.
//!
//! Exercise both the renderer and response serialization through the composed route.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use serde_json::{Map, Value};
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_module::rest_module_client;

const BUFFER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/preview-native/preview.md"
));

#[test]
fn preview_renders_a_submitted_buffer_with_headings_natively() -> Result<(), BoxError> {
    with_rest_services(NativeRestOptions::default(), |parts| {
        // A direct router request exposes redirects instead of following them.
        let client = rest_module_client(parts)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let request = Request::post("/api/v1/preview")
                    .header(header::CONTENT_TYPE, "text/markdown")
                    .body(Body::from(BUFFER))?;
                let response = client.oneshot(request).await?;
                assert_eq!(response.status(), StatusCode::OK);
                let body = to_bytes(response.into_body(), usize::MAX).await?;
                let body: Map<String, Value> = serde_json::from_slice(&body)?;
                let html = body
                    .get("html")
                    .and_then(Value::as_str)
                    .ok_or("missing HTML")?;
                assert!(!html.is_empty());
                let headings = body
                    .get("headings")
                    .and_then(Value::as_array)
                    .ok_or("missing headings")?;
                assert!(!headings.is_empty());
                assert_eq!(headings[0]["text"], "Native Preview");
                Ok(())
            })
    })
}
