//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/MarkdownRouteTest.kt`.

use std::{fs, path::Path};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::response::Response;
use http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{AgentMode, IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_domain::service::ReadFacade;
use plainbase_http::RouteParts;
use plainbase_http::routes::{
    api_fallback_route, page_routes, take_media_range, with_page_route_matching,
};
use serde_json::Value;
use tower::ServiceExt;

use rest::{BoxError, TestRouteOptions, rest_test};

#[path = "support/rest.rs"]
pub mod rest;

const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const DEPLOY_GUIDE_PATH: &str = "guides/deploy-guide.md";

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

fn seed_deploy_guide(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(DEPLOY_GUIDE_PATH)?,
        },
        PageId::require(DEPLOY_GUIDE_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

pub fn has_header_token(response: &Response, name: HeaderName, expected: &str) -> bool {
    response
        .headers()
        .get_all(name)
        .iter()
        .flat_map(|value| value.to_str().expect("text header value").split(','))
        .any(|token| kt::trim(token).eq_ignore_ascii_case(expected))
}

pub async fn markdown_body(response: Response) -> Result<Bytes, BoxError> {
    assert_eq!(response.status(), StatusCode::OK);
    let mut content_type = response.headers()[header::CONTENT_TYPE].to_str()?;
    let mut parameters = Vec::new();
    let media = take_media_range(&mut content_type, |name, value| {
        if !name.is_empty() {
            parameters.push((name.to_ascii_lowercase(), value.to_ascii_lowercase()));
        }
    });
    assert!(content_type.is_empty());
    let (kind, subtype) = media.split_once('/').expect("media type and subtype");
    assert!(kt::trim(kind).eq_ignore_ascii_case("text"));
    assert!(kt::trim(subtype).eq_ignore_ascii_case("markdown"));
    assert_eq!(parameters, [("charset".to_owned(), "utf-8".to_owned())]);
    assert!(has_header_token(&response, header::VARY, "Accept"));
    assert!(has_header_token(
        &response,
        header::CACHE_CONTROL,
        "no-store"
    ));
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert!(!response.headers().contains_key(header::ETAG));
    Ok(to_bytes(response.into_body(), usize::MAX).await?)
}

pub fn markdown_routes(parts: RouteParts, read: Option<Box<dyn ReadFacade>>) -> Router {
    let parts = match read {
        Some(read) => parts.with_read(read),
        None => parts,
    };
    with_page_route_matching(page_routes().with_state(parts.seal()))
}

#[test]
fn markdown_body_accepts_a_trailing_content_type_semicolon() -> Result<(), BoxError> {
    let response = Response::builder()
        .header(header::CONTENT_TYPE, "text/markdown;charset=UTF-8;")
        .header(header::VARY, "Accept")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Body::from("# Markdown"))?;
    let body = tokio::runtime::Builder::new_current_thread()
        .build()?
        .block_on(markdown_body(response))?;
    assert_eq!(body, "# Markdown");
    Ok(())
}

#[test]
fn an_encoded_api_mount_uses_the_fallback_and_keeps_the_original_path() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        |parts| with_page_route_matching(api_fallback_route().with_state(parts.seal())),
        async |client, _| {
            for method in [Method::GET, Method::POST, Method::HEAD] {
                let response = client
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method.clone())
                            .uri("/%61pi/missing?ignored=yes")
                            .body(Body::empty())?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method}");
                assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
                let body = to_bytes(response.into_body(), usize::MAX).await?;
                if method == Method::HEAD {
                    assert!(body.is_empty());
                } else {
                    let json: Value = serde_json::from_slice(&body)?;
                    assert_eq!(json["error"]["code"], "not_found");
                    assert_eq!(
                        json["error"]["message"],
                        "No such API endpoint: /%61pi/missing"
                    );
                }
            }
            Ok(())
        },
    )
}

#[test]
fn rest_markdown_is_the_indexed_source_while_json_stays_byte_identical() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        |parts| markdown_routes(parts, None),
        async |client, _| {
            let source = fs::read(demo_docs().join(DEPLOY_GUIDE_PATH))?;
            let uri = format!("/api/v1/pages/{DEPLOY_GUIDE_ID}");
            let json = client
                .clone()
                .oneshot(Request::get(&uri).body(Body::empty())?)
                .await?;
            let explicit_json = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(header::ACCEPT, "application/json")
                        .body(Body::empty())?,
                )
                .await?;
            let validator = json
                .headers()
                .get(header::ETAG)
                .cloned()
                .unwrap_or_else(|| HeaderValue::from_static(""));
            let conditional_json = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(header::IF_NONE_MATCH, &validator)
                        .body(Body::empty())?,
                )
                .await?;
            let markdown = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(header::ACCEPT, "text/markdown")
                        .header(header::IF_NONE_MATCH, validator)
                        .body(Body::empty())?,
                )
                .await?;
            let by_path = client
                .oneshot(
                    Request::get("/api/v1/pages/by-path/docs/old/deployment")
                        .header(header::ACCEPT, "text/markdown")
                        .body(Body::empty())?,
                )
                .await?;

            assert_eq!(json.status(), StatusCode::OK);
            assert_eq!(explicit_json.status(), StatusCode::OK);
            assert!(has_header_token(&json, header::VARY, "Accept"));
            assert!(has_header_token(&explicit_json, header::VARY, "Accept"));
            assert_eq!(conditional_json.status(), StatusCode::OK);
            assert_eq!(
                explicit_json.headers().get(header::ETAG),
                json.headers().get(header::ETAG)
            );
            let json = to_bytes(json.into_body(), usize::MAX).await?;
            assert_eq!(
                to_bytes(conditional_json.into_body(), usize::MAX).await?,
                json
            );
            assert_eq!(to_bytes(explicit_json.into_body(), usize::MAX).await?, json);
            assert_eq!(markdown_body(markdown).await?, source);
            assert_eq!(markdown_body(by_path).await?, source);
            Ok(())
        },
    )
}

#[test]
fn a_markdown_rest_failure_remains_structured_and_carries_the_local_cache_policy()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        |parts| markdown_routes(parts, None),
        async |client, _| {
            let response = client
                .oneshot(
                    Request::get("/api/v1/pages/a3bb189e-8bf9-4888-9912-ace4e6543002")
                        .header(header::ACCEPT, "text/markdown")
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(!response.headers().contains_key(header::ETAG));
            assert!(has_header_token(&response, header::VARY, "Accept"));
            assert!(has_header_token(
                &response,
                header::CACHE_CONTROL,
                "no-store"
            ));
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
            assert_eq!(body["error"]["code"], "page_not_found");
            Ok(())
        },
    )
}

#[test]
fn enforced_anonymous_page_read_returns_401_before_validators() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions {
            enforced: true,
            ..TestRouteOptions::default()
        },
        |parts| markdown_routes(parts, None),
        async |client, harness| {
            let uri = format!("/api/v1/pages/{DEPLOY_GUIDE_ID}");
            let bearer =
                harness
                    .index
                    .api_tokens
                    .mint("page read witness", AgentMode::ReadOnly, None)?;
            let authorized = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(
                            header::AUTHORIZATION,
                            format!("Bearer {}", bearer.plaintext),
                        )
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(authorized.status(), StatusCode::OK);
            let validator = &authorized.headers()[header::ETAG];
            // A matching validator must not disclose a page the anonymous caller cannot read.
            let response = client
                .oneshot(
                    Request::get(&uri)
                        .header(header::IF_NONE_MATCH, validator)
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(!response.headers().contains_key(header::ETAG));
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
            assert_eq!(body["error"]["code"], "unauthorized");
            assert_eq!(body["error"]["message"], "Authentication required");
            Ok(())
        },
    )
}
