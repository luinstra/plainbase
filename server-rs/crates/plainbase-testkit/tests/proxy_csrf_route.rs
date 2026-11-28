//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProxyCsrfRouteTest.kt`.
//!
//! The trusted loopback client presents proxy headers on each request. Humans use the session
//! route's double-submit proof for mutations, while explicit agent bearers carry no ambient cookie.

use std::panic::{AssertUnwindSafe, catch_unwind};

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode, header, request::Builder};
use plainbase_config::AuthMode;
use plainbase_domain::{
    kt,
    repository::{AgentMode, Role},
};
use plainbase_http::PROXY_SECRET_HEADER;
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_auth::{
    AuthRouteHarness, AuthRouteOptions, CookieClient, auth_route_test, cookie_client,
    primitive_content,
};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

const SECRET: &str = "harness-proxy-secret";

fn proxy_test(
    block: impl AsyncFnOnce(Router, &AuthRouteHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    auth_route_test(
        AuthRouteOptions {
            auth_mode: AuthMode::Proxy,
            enforced: Some(true),
            proxy_secret: Some(SECRET.to_owned()),
            ..AuthRouteOptions::default()
        },
        rest_module_client,
        async |router, harness| {
            // Token minting requires manage permission.
            harness.seed_proxy_role("bob", Role::Admin)?;
            block(router, harness).await
        },
    )
}

fn proxy_headers(request: Builder) -> Builder {
    request
        .header("X-Forwarded-User", "bob")
        .header(PROXY_SECRET_HEADER, SECRET)
}

async fn proxy_session(client: &mut CookieClient) -> Result<Response, BoxError> {
    client
        .request(proxy_headers(Request::get("/api/v1/session")).body(Body::empty())?)
        .await
}

fn mint_request(token: Option<&str>) -> Result<Request<Body>, BoxError> {
    let payload = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proxy-csrf-route/mint.json"
    ));
    assert_eq!(payload.lines().count(), 1);
    let mut request = proxy_headers(Request::post("/api/v1/admin/tokens"))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        request = request.header("X-CSRF-Token", token);
    }
    Ok(request.body(Body::from(payload.trim_end_matches('\n')))?)
}

#[test]
fn a_proxy_human_get_session_issues_a_token_a_pb_proxy_csrf_cookie_auth_mode_proxy_authenticated_true()
-> Result<(), BoxError> {
    proxy_test(async |router, _| {
        let response = proxy_session(&mut cookie_client(router)).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = kt::decode_to_string(&to_bytes(response.into_body(), usize::MAX).await?);
        let body = body.as_bytes();
        assert_eq!(primitive_content(body, &[], "authenticated")?, "true");
        assert_eq!(primitive_content(body, &[], "auth_mode")?, "proxy");
        assert_eq!(primitive_content(body, &[], "username")?, "bob");
        assert!(!kt::is_blank(&primitive_content(body, &[], "csrf_token")?));
        Ok(())
    })
}

#[test]
fn a_proxy_human_mutation_with_the_matching_double_submit_passes_csrf() -> Result<(), BoxError> {
    proxy_test(async |router, _| {
        let mut client = cookie_client(router);
        let session = proxy_session(&mut client).await?;
        let body = kt::decode_to_string(&to_bytes(session.into_body(), usize::MAX).await?);
        let token = primitive_content(body.as_bytes(), &[], "csrf_token")?;
        // The cookie client already has pb_proxy_csrf. Echo the token in the header as well.
        let mint = client.request(mint_request(Some(&token))?).await?;
        assert_eq!(mint.status(), StatusCode::CREATED);
        Ok(())
    })
}

#[test]
fn a_proxy_human_mutation_without_an_x_csrf_token_403_csrf_failed() -> Result<(), BoxError> {
    proxy_test(async |router, _| {
        let mut client = cookie_client(router);
        proxy_session(&mut client).await?;
        let mint = client.request(mint_request(None)?).await?;
        assert_eq!(mint.status(), StatusCode::FORBIDDEN);
        let body = kt::decode_to_string(&to_bytes(mint.into_body(), usize::MAX).await?);
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "code")?,
            "csrf_failed"
        );
        Ok(())
    })
}

#[test]
fn a_proxy_human_mutation_with_a_wrong_x_csrf_token_403() -> Result<(), BoxError> {
    proxy_test(async |router, _| {
        let mut client = cookie_client(router);
        proxy_session(&mut client).await?;
        let mint = client
            .request(mint_request(Some("bm90LXRoZS1yaWdodC10b2tlbg"))?)
            .await?;
        assert_eq!(mint.status(), StatusCode::FORBIDDEN);
        Ok(())
    })
}

#[test]
fn a_cross_site_forged_mutation_no_pb_proxy_csrf_cookie_to_echo_403() -> Result<(), BoxError> {
    proxy_test(async |attacker, _| {
        // A separate fixture can issue a valid header value, but a fresh client has no
        // matching cookie. The signer tests cover attempts to mint a token under another key.
        let (issuer, parts) = AuthRouteHarness::new(AuthRouteOptions::default())?;
        drop(parts);
        let issued = catch_unwind(AssertUnwindSafe(|| Ok(issuer.issue_proxy_csrf()?)));
        let token = finish_rest_fixture(issued, [issuer.close()])?;
        let mint = attacker.oneshot(mint_request(Some(&token))?).await?;
        assert_eq!(mint.status(), StatusCode::FORBIDDEN);
        Ok(())
    })
}

#[test]
fn a_pb_bearer_mutation_in_proxy_mode_is_still_csrf_exempt_regression() -> Result<(), BoxError> {
    proxy_test(async |client, harness| {
        let pages = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/proxy-csrf-route/page-bodies.md"
        ));
        let mut pages = pages.split("===\n");
        let seed = pages.next().ok_or("missing seed page")?;
        let edit = pages.next().ok_or("missing edited page")?;
        assert_eq!(pages.count(), 0);

        // Commit-mode bearers have editor permission. A page PUT exercises the mutation guard
        // without supplying either a cookie or a CSRF token.
        let token = harness.mint_agent_token(AgentMode::Commit)?;
        let (id, hash) = harness.seed_page("doc.md", seed)?;
        let response = client
            .oneshot(
                Request::put(format!("/api/v1/pages/{id}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::IF_MATCH, format!("\"{hash}\""))
                    .header(header::CONTENT_TYPE, "text/markdown")
                    .body(Body::from(edit.replace("$id", &id)))?,
            )
            .await?;
        assert_ne!(response.status(), StatusCode::FORBIDDEN);
        Ok(())
    })
}
