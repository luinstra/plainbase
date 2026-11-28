//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/SearchRouteNativeTest.kt`.

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode};
use indexmap::IndexMap;
use serde_json::Value;
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use plainbase_domain::kt;
use read_assertions::primitive_content;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_module::rest_module_client;

const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search-route-native/search-smoke.md"
));

async fn get(client: &Router, q: &str) -> Result<Response, BoxError> {
    let request = Request::get(format!("/api/v1/search?q={q}")).body(Body::empty())?;
    Ok(client.clone().oneshot(request).await?)
}

async fn json_body(response: Response) -> Result<Value, BoxError> {
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX).await?,
    )?)
}

#[test]
fn search_endpoint_serves_assembled_hits_and_the_invalid_query_envelope_natively()
-> Result<(), BoxError> {
    let pages = IndexMap::from([("guides/search-smoke.md", PAGE)]);
    assert_eq!(pages.len(), 1);
    with_rest_services(
        NativeRestOptions {
            pages,
            ..NativeRestOptions::default()
        },
        |parts| {
            let client = rest_module_client(parts)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    // Exercise the blocking search hop, assembly, and JSON encoding through the module.
                    let response = get(&client, "capacitor").await?;
                    assert_eq!(response.status(), StatusCode::OK);
                    let body = json_body(response).await?;
                    assert_eq!(body["engine"], "embedded");
                    assert_eq!(body["query"], "capacitor");
                    let total = primitive_content(body.get("total").expect("total"));
                    assert_eq!(kt::to_int_or_null(&total), Some(1));

                    let hits = body["hits"].as_array().expect("hits array");
                    assert_eq!(hits.len(), 1);
                    let hit = hits[0].as_object().expect("hit object");
                    assert_eq!(hit["page_id"], PAGE_ID);
                    assert_eq!(hit["url"], "/docs/guides/search-smoke");
                    assert_eq!(hit["title"], "Native Search");
                    assert_eq!(hit["heading_id"], "usage");
                    let citation = hit["citation"].as_object().expect("citation object");
                    assert_eq!(citation["heading_id"], "usage");

                    let invalid = get(&client, "").await?;
                    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
                    let error = json_body(invalid).await?;
                    assert_eq!(error["error"]["code"], "invalid_query");
                    Ok(())
                })
        },
    )
}
