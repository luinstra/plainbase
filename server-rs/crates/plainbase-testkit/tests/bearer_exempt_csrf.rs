//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/BearerExemptCsrfTest.kt`.
//!
//! The same mutation exercises an explicit bearer and an ambient session cookie.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header, request::Builder};
use plainbase_domain::repository::{AgentMode, Role};
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_auth::{AuthRouteOptions, auth_route_test, cookie_client, primitive_content};
use support::rest_module::rest_module_client;

const PAGE_BODIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/bearer-exempt-csrf/page-bodies.md"
));
const LOGIN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/bearer-exempt-csrf/login.json"
));

fn page_bodies() -> Result<(&'static str, &'static str), BoxError> {
    let mut bodies = PAGE_BODIES.split("===\n");
    let seed = bodies.next().ok_or("missing seed page")?;
    let edit = bodies.next().ok_or("missing edited page")?;
    assert_eq!(bodies.count(), 0);
    Ok((seed, edit))
}

fn page_put(id: &str, hash: &str) -> Builder {
    // The seeded page has no id field. Adding one would trigger the id-tamper guard.
    Request::put(format!("/api/v1/pages/{id}"))
        .header(header::IF_MATCH, format!("\"{hash}\""))
        .header(header::CONTENT_TYPE, "text/markdown")
}

#[test]
fn an_agent_bearer_put_is_accepted_with_no_x_csrf_token_bearer_is_csrf_exempt()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, harness| {
        let (seed, edit) = page_bodies()?;
        let (id, hash) = harness.seed_page("doc.md", seed)?;
        let bearer = harness.mint_agent_token(AgentMode::Commit)?;
        let response = client
            .oneshot(
                page_put(&id, &hash)
                    .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                    .body(Body::from(edit))?,
            )
            .await?;
        // With no direct-commit globs, even a commit-mode agent submits a proposal.
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        Ok(())
    })
}

#[test]
fn the_same_put_via_a_cookie_session_without_a_csrf_token_403_csrf_failed() -> Result<(), BoxError>
{
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |router, harness| {
        let (seed, edit) = page_bodies()?;
        let (id, hash) = harness.seed_page("doc.md", seed)?;
        harness.seed_user("alice", "pw", Role::Editor, false)?;
        let mut client = cookie_client(router);
        assert_eq!(LOGIN.lines().count(), 1);
        client
            .request(
                Request::post("/api/v1/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(LOGIN.trim_end_matches('\n')))?,
            )
            .await?;
        let response = client
            .request(page_put(&id, &hash).body(Body::from(edit))?)
            .await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        assert_eq!(primitive_content(&body, &["error"], "code")?, "csrf_failed");
        Ok(())
    })
}
