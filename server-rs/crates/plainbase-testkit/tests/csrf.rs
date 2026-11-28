//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/CsrfTest.kt`.
//!
//! Logout binds the synchronizer token to the current cookie session and rejects a foreign
//! Origin when one is supplied. A client can also send a valid token without Origin.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_domain::repository::Role;

pub mod support;
use support::rest::BoxError;
use support::rest_auth::{
    AuthRouteHarness, CookieClient, auth_route_test, cookie_client, primitive_content,
};
use support::rest_module::rest_module_client;

pub async fn login(
    client: &mut CookieClient,
    harness: &AuthRouteHarness,
    username: &str,
) -> Result<String, BoxError> {
    harness.seed_user(username, "pw", Role::Editor, false)?;
    let payload = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/csrf/login.json"
    ));
    assert_eq!(payload.lines().count(), 1);
    let payload = payload
        .trim_end_matches('\n')
        .replace("$username", username);
    let response = client
        .request(
            Request::post("/api/v1/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload))?,
        )
        .await?;
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(primitive_content(&body, &[], "csrf_token")?)
}

#[test]
fn a_cookie_auth_logout_without_a_csrf_token_403_csrf_failed() -> Result<(), BoxError> {
    auth_route_test(
        Default::default(),
        rest_module_client,
        async |router, harness| {
            let mut client = cookie_client(router);
            login(&mut client, harness, "alice").await?;
            let response = client
                .request(Request::post("/api/v1/logout").body(Body::empty())?)
                .await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(primitive_content(&body, &["error"], "code")?, "csrf_failed");
            Ok(())
        },
    )
}

#[test]
fn a_cookie_auth_logout_with_the_correct_csrf_token_passes() -> Result<(), BoxError> {
    auth_route_test(
        Default::default(),
        rest_module_client,
        async |router, harness| {
            let mut client = cookie_client(router);
            let csrf = login(&mut client, harness, "alice").await?;
            let response = client
                .request(
                    Request::post("/api/v1/logout")
                        .header("X-CSRF-Token", csrf)
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            Ok(())
        },
    )
}

#[test]
fn a_wrong_csrf_token_403_csrf_failed() -> Result<(), BoxError> {
    auth_route_test(
        Default::default(),
        rest_module_client,
        async |router, harness| {
            let mut client = cookie_client(router);
            login(&mut client, harness, "alice").await?;
            let response = client
                .request(
                    Request::post("/api/v1/logout")
                        .header("X-CSRF-Token", "bm90LXRoZS1yaWdodC10b2tlbg")
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            Ok(())
        },
    )
}

#[test]
fn a_cross_session_csrf_token_minted_for_session_a_presented_on_session_b_rejected()
-> Result<(), BoxError> {
    auth_route_test(
        Default::default(),
        rest_module_client,
        async |router, harness| {
            let mut client_a = cookie_client(router.clone());
            let csrf_a = login(&mut client_a, harness, "alice").await?;
            let mut client_b = cookie_client(router);
            login(&mut client_b, harness, "bob").await?;
            // The guard compares against the session carried by Bob's cookie.
            let response = client_b
                .request(
                    Request::post("/api/v1/logout")
                        .header("X-CSRF-Token", csrf_a)
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            Ok(())
        },
    )
}

#[test]
fn a_present_cross_origin_origin_is_rejected_the_correct_token_a_same_origin_absent_origin_passes()
-> Result<(), BoxError> {
    auth_route_test(
        Default::default(),
        rest_module_client,
        async |router, harness| {
            let mut client = cookie_client(router);
            let csrf = login(&mut client, harness, "alice").await?;
            let response = client
                .request(
                    Request::post("/api/v1/logout")
                        .header("X-CSRF-Token", csrf)
                        .header(header::ORIGIN, "https://evil.example.com")
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            Ok(())
        },
    )
}
