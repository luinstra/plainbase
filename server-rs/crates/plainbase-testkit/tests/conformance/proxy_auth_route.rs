//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProxyAuthRouteTest.kt`.
//!
//! The loopback peer meets the proxy transport requirement. A malformed identity with the
//! trusted secret signals misconfiguration with 400. An untrusted claim leaves the caller anonymous.

use std::net::{Ipv4Addr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind};

use axum::body::{Body, to_bytes};
use axum::response::Response;
use axum::{Extension, Router};
use http::request::Builder;
use http::{Request, StatusCode};
use plainbase_config::AuthMode;
use plainbase_domain::{kt, repository::Role};
use plainbase_http::{LocalAuthority, PROXY_SECRET_HEADER};
use tower::ServiceExt;

use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use crate::support::rest::BoxError;
use crate::support::rest_auth::{AuthRouteHarness, AuthRouteOptions, primitive_content};
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::finish_rest_fixture;

const SECRET: &str = "route-proxy-secret";

pub(super) fn with_proxy(
    secret: &str,
    block: impl AsyncFnOnce(Router, &AuthRouteHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let (harness, parts) = AuthRouteHarness::new(AuthRouteOptions {
        auth_mode: AuthMode::Proxy,
        enforced: Some(true),
        proxy_secret: Some(secret.to_owned()),
        ..AuthRouteOptions::default()
    })?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(parts)?.layer(Extension(LocalAuthority(SocketAddr::from(
            (Ipv4Addr::LOCALHOST, 8080),
        ))));
        runtime().block_on(block(client, &harness))
    }));
    // Join request work before closing the role and search stores.
    finish_rest_fixture(outcome, [harness.close()])
}

pub(super) fn tokens() -> Builder {
    Request::get("/api/v1/admin/tokens")
}

pub(super) async fn request(client: &Router, request: Builder) -> Result<Response, BoxError> {
    Ok(request_watchdog(
        client.clone().oneshot(request.body(Body::empty())?),
        REQUEST_DEADLINE,
    )
    .await??)
}

fn secret_header() -> (&'static str, &'static str) {
    (PROXY_SECRET_HEADER, SECRET)
}

#[test]
fn a_control_char_identity_400_invalid_proxy_identity() -> Result<(), BoxError> {
    with_proxy(SECRET, async |client, _| {
        // The embedded Kotlin client coalesces duplicate header lines. The extraction tests
        // cover the multiple-value verdict, while an embedded tab reaches the route intact.
        let (header, value) = secret_header();
        let response = request(
            &client,
            tokens()
                .header("X-Forwarded-User", "a\tb")
                .header(header, value),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let text = kt::decode_to_string(&to_bytes(response.into_body(), usize::MAX).await?);
        assert_eq!(
            primitive_content(text.as_bytes(), &["error"], "code")?,
            "invalid_proxy_identity"
        );
        Ok(())
    })
}

#[test]
fn an_oversized_identity_400_invalid_proxy_identity() -> Result<(), BoxError> {
    with_proxy(SECRET, async |client, _| {
        let (header, value) = secret_header();
        let response = request(
            &client,
            tokens()
                .header("X-Forwarded-User", "x".repeat(300))
                .header(header, value),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        Ok(())
    })
}

#[test]
fn an_identity_header_without_the_secret_resolves_to_anonymous_401_on_a_gated_route_no_human_conjured()
-> Result<(), BoxError> {
    with_proxy(SECRET, async |client, _| {
        let response = request(&client, tokens().header("X-Forwarded-User", "alice")).await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        Ok(())
    })
}

#[test]
fn an_alice_proxy_role_with_the_wrong_secret_401_on_the_protected_token_route()
-> Result<(), BoxError> {
    with_proxy(SECRET, async |client, harness| {
        harness.seed_proxy_role("alice", Role::Admin)?;
        let response = request(
            &client,
            tokens()
                .header("X-Forwarded-User", "alice")
                .header(PROXY_SECRET_HEADER, format!("wrong-{SECRET}")),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        Ok(())
    })
}
