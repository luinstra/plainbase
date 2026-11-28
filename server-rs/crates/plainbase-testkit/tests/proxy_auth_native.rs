//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/ProxyAuthNativeTest.kt`.
//!
//! The production proxy graph uses the stored HMAC key for the CSRF double-submit check.
//! Its loopback client can present a proxy identity over the trusted transport.

use std::net::{Ipv4Addr, SocketAddr};

use axum::{
    Extension, Router,
    body::{Body, to_bytes},
};
use http::{Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::kt;
use plainbase_http::{LocalAuthority, PROXY_SECRET_HEADER};
use regex::Regex;
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_auth::cookie_client;
use support::rest_module::rest_module_client;

pub const SECRET: &str = "native-proxy-secret";

fn with_proxy_rest(
    block: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_rest_services(
        NativeRestOptions {
            auth_mode: AuthMode::Proxy,
            seed_proxy_admin: Some("alice"),
            ..NativeRestOptions::default()
        },
        |parts| {
            // Supply the local authority that the test connection would otherwise provide.
            let local = SocketAddr::from((Ipv4Addr::LOCALHOST, 80));
            let router = rest_module_client(parts)?.layer(Extension(LocalAuthority(local)));
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(block(router))
        },
    )
}

#[test]
fn proxy_identity_authenticates_the_double_submit_csrf_round_trips_natively() -> Result<(), BoxError>
{
    with_proxy_rest(async |router| {
        let mut client = cookie_client(router);
        // The authenticated read supplies both halves of the double-submit proof.
        let session = client
            .request(
                Request::get("/api/v1/session")
                    .header("X-Forwarded-User", "alice")
                    .header(PROXY_SECRET_HEADER, SECRET)
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(session.status(), StatusCode::OK);
        let body = kt::decode_to_string(&to_bytes(session.into_body(), usize::MAX).await?);
        assert!(
            body.contains("\"authenticated\":true"),
            "proxy human should be authenticated"
        );
        assert!(
            body.contains("\"auth_mode\":\"proxy\""),
            "authMode should be proxy"
        );
        let csrf_pattern = Regex::new(r#""csrf_token":"([^"]+)""#)?;
        let token = csrf_pattern
            .captures(&body)
            .and_then(|captures| captures.get(1))
            .ok_or("missing CSRF token in session response")?
            .as_str();

        // The same client returns the cookie alongside the explicit header.
        let payload = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/proxy-auth-native/mint.json"
        ));
        assert_eq!(payload.lines().count(), 1);
        let mint = client
            .request(
                Request::post("/api/v1/admin/tokens")
                    .header("X-Forwarded-User", "alice")
                    .header(PROXY_SECRET_HEADER, SECRET)
                    .header("X-CSRF-Token", token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.trim_end_matches('\n')))?,
            )
            .await?;
        assert_eq!(mint.status(), StatusCode::CREATED);
        let body = kt::decode_to_string(&to_bytes(mint.into_body(), usize::MAX).await?);
        assert!(body.contains("pb_"), "mint returns the one-time plaintext");
        Ok(())
    })
}

#[test]
fn a_request_with_no_secret_is_not_authenticated_401_on_a_gated_route() -> Result<(), BoxError> {
    with_proxy_rest(async |router| {
        let response = router
            .oneshot(
                Request::get("/api/v1/admin/tokens")
                    .header("X-Forwarded-User", "alice")
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        Ok(())
    })
}
