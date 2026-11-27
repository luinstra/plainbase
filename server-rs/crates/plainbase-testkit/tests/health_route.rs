//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/HealthRouteTest.kt`.

use std::error::Error;

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_config::PlainbaseConfig;
use plainbase_http::routes::health_route;
use serde_json::{Map, Value};
use tower::ServiceExt;

use rest::{NativeRestOptions, rest_client, with_rest_services};

#[path = "support/rest.rs"]
pub mod rest;

#[test]
fn healthz_returns_ok_with_version() -> Result<(), Box<dyn Error + Send + Sync>> {
    with_rest_services(NativeRestOptions::default(), |parts| {
        let client = rest_client(health_route(None).with_state(parts.seal()))?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let response = client
                    .oneshot(Request::get("/healthz").body(Body::empty())?)
                    .await?;
                assert_eq!(response.status(), StatusCode::OK);
                let media_type = response.headers()[header::CONTENT_TYPE]
                    .to_str()?
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim();
                assert!(
                    media_type.eq_ignore_ascii_case("application/json"),
                    "{media_type}"
                );

                let bytes = to_bytes(response.into_body(), usize::MAX).await?;
                let body: Map<String, Value> = serde_json::from_slice(&bytes)?;
                assert_eq!(body["status"], "ok");
                // Use the reported build version so the assertion also holds for development builds.
                assert_eq!(body["version"], PlainbaseConfig::VERSION);
                Ok(())
            })
    })
}
