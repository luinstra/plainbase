//! Port of server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/WriteRouteCreateNativeTest.kt.
//!
//! The compiled HTTP module exercises create-request decoding, response encoding and YAML
//! composition together. The native REST fixture shares one identity map between create and read.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use tower::ServiceExt;

use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_auth::primitive_content;
use support::rest_module::rest_module_client;

pub mod support;

const JSON: &str = "application/json";

fn requests() -> [&'static str; 3] {
    let requests = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/write-route-create-native/requests.jsonl"
    ));
    requests
        .lines()
        .collect::<Vec<_>>()
        .try_into()
        .expect("three native create requests")
}

fn with_client(block: impl AsyncFnOnce(Router) -> Result<(), BoxError>) -> Result<(), BoxError> {
    with_rest_services(NativeRestOptions::default(), |parts| {
        // A single Router request exposes redirects directly, as the original client does.
        let client = rest_module_client(parts)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(block(client))
    })
}

async fn post_create(client: &Router, request: &'static str) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(
            Request::post("/api/v1/pages")
                .header(header::CONTENT_TYPE, JSON)
                .body(Body::from(request))?,
        )
        .await?)
}

async fn response_text(response: Response) -> Result<String, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[test]
fn post_creates_a_page_and_the_created_page_reads_back_natively() -> Result<(), BoxError> {
    with_client(async |client| {
        let [legacy, ..] = requests();
        let post = post_create(&client, legacy).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        let body = response_text(post).await?;
        // Kotlin JsonPrimitive.content is present even for a JSON null.
        primitive_content(body.as_bytes(), &[], "content_hash")?;

        // Immediate read-back at the canonical path proves the create published the index.
        let got = client
            .oneshot(
                Request::get("/api/v1/pages/by-path/docs/guides/native-create")
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(got.status(), StatusCode::OK);
        let page = response_text(got).await?;
        assert_eq!(
            primitive_content(page.as_bytes(), &[], "path")?,
            "guides/native-create.md"
        );
        assert_eq!(
            primitive_content(page.as_bytes(), &[], "title")?,
            "Native Create"
        );
        Ok(())
    })
}

#[test]
fn typed_post_decodes_its_optional_field_and_preserves_astral_metadata_natively()
-> Result<(), BoxError> {
    with_client(async |client| {
        let [_, typed, lone_surrogate] = requests();
        let created = post_create(&client, typed).await?;
        assert_eq!(created.status(), StatusCode::CREATED);
        let body = response_text(created).await?;
        let id = primitive_content(body.as_bytes(), &[], "id")?;
        let read = client
            .clone()
            .oneshot(Request::get(format!("/api/v1/pages/{id}")).body(Body::empty())?)
            .await?;
        assert_eq!(read.status(), StatusCode::OK);
        let page = response_text(read).await?;
        assert_eq!(
            primitive_content(page.as_bytes(), &["frontmatter"], "type")?,
            "Type 😀"
        );

        let rejected = post_create(&client, lone_surrogate).await?;
        assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
        let error = response_text(rejected).await?;
        assert_eq!(
            primitive_content(error.as_bytes(), &["error"], "code")?,
            "invalid_create_request"
        );
        Ok(())
    })
}
