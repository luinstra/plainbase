//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/PrincipalExtractionNativeTest.kt`.
//!
//! Exercise the credential-free seam through a request and keep the composed health route open.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::routing::get;
use http::{Request, StatusCode};
use plainbase_domain::{kt, principal::Principal};
use plainbase_http::extract_anonymous_principal;
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, rest_client, with_rest_services};
use support::rest_module::rest_module_client;

#[tokio::test]
async fn a_credential_less_request_resolves_to_anonymous() -> Result<(), BoxError> {
    let router = rest_client(Router::new().route(
        "/whoami",
        get(|| async {
            match extract_anonymous_principal() {
                Principal::Anonymous => "anonymous".to_owned(),
                principal => format!("{principal:?}"),
            }
        }),
    ))?;
    let response = router
        .oneshot(Request::get("/whoami").body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    assert_eq!(kt::decode_to_string(&body), "anonymous");
    Ok(())
}

#[test]
fn the_existing_open_surface_still_serves() -> Result<(), BoxError> {
    with_rest_services(NativeRestOptions::default(), |parts| {
        let router = rest_module_client(parts)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let response = router
                    .oneshot(Request::get("/healthz").body(Body::empty())?)
                    .await?;
                assert_eq!(response.status(), StatusCode::OK);
                Ok(())
            })
    })
}
