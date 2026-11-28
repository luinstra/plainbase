//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProxyRoleDenyByDefaultTest.kt`.
//!
//! A trusted proxy header supplies a human identity. The guarded route reads its role from the
//! same repository used for grants, so a missing role denies the authenticated caller.

use http::StatusCode;
use http::request::Builder;
use plainbase_domain::repository::Role;
use plainbase_http::PROXY_SECRET_HEADER;

use super::proxy_auth_route::{request, tokens, with_proxy};
use crate::support::rest::BoxError;

const SECRET: &str = "deny-test-secret";

fn proxy_headers(request: Builder) -> Builder {
    request
        .header("X-Forwarded-User", "bob")
        .header(PROXY_SECRET_HEADER, SECRET)
}

#[test]
fn a_proxy_human_with_no_role_403_on_a_gated_read_after_grant_admin_200() -> Result<(), BoxError> {
    with_proxy(SECRET, async |client, harness| {
        let denied = request(&client, proxy_headers(tokens())).await?;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);

        harness.seed_proxy_role("bob", Role::Admin)?;
        let allowed = request(&client, proxy_headers(tokens())).await?;
        assert_eq!(allowed.status(), StatusCode::OK);
        Ok(())
    })
}

#[test]
fn an_anonymous_proxy_request_no_identity_header_on_a_gated_route_401() -> Result<(), BoxError> {
    with_proxy(SECRET, async |client, _| {
        let response = request(&client, tokens()).await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        Ok(())
    })
}
