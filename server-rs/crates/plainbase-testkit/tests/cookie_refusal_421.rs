//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/CookieRefusal421Test.kt`.
//!
//! A transport refusal must use credential-generic wording because session cookies and
//! bearers share the gate. The extractor seam supplies the refusal without a routable peer.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_domain::repository::Role;
use plainbase_http::PrincipalExtraction;
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_auth::{AuthRouteOptions, auth_route_test, primitive_content};
use support::rest_module::rest_module_client;

fn login_request(case: usize) -> Result<Request<Body>, BoxError> {
    let payloads = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/cookie-refusal-421/login.jsonl"
    ));
    assert_eq!(payloads.lines().count(), 2);
    let payload = payloads.lines().nth(case).ok_or("missing login body")?;
    Ok(Request::post("/api/v1/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload))?)
}

#[test]
fn an_insecure_transport_credential_421_transport_insecure_with_a_credential_generic_message_not_bearer()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        extract: Some(Box::new(|_, _| {
            Ok(PrincipalExtraction::InsecureTransportRefused)
        })),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, _| {
        let response = client.oneshot(login_request(0)?).await?;
        assert_eq!(response.status(), StatusCode::MISDIRECTED_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        assert_eq!(
            primitive_content(&body, &["error"], "code")?,
            "transport_insecure"
        );
        assert!(!primitive_content(&body, &["error"], "message")?.contains("bearer"));
        Ok(())
    })
}

#[test]
fn over_a_secure_transport_the_same_login_reaches_the_handler_no_421() -> Result<(), BoxError> {
    auth_route_test(
        Default::default(),
        rest_module_client,
        async |client, harness| {
            harness.seed_user("alice", "secret-pw", Role::Editor, false)?;
            let response = client.oneshot(login_request(1)?).await?;
            assert_ne!(response.status(), StatusCode::MISDIRECTED_REQUEST);
            Ok(())
        },
    )
}
