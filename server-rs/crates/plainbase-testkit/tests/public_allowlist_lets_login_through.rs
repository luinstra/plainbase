//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/PublicAllowlistLetsLoginThroughTest.kt`.
//!
//! The enforced policy denies anonymous content access. Public login, setup and session routes
//! must reach their own handlers so clients can authenticate without granting access to content.
//! Proxy mode keeps the public session probe for CSRF bootstrap and leaves builtin login, setup
//! and user management unregistered.

use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::kt::decode_to_string;
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_auth::{AuthRouteOptions, auth_route_test, primitive_content};
use support::rest_module::rest_module_client;

const LOGIN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/public-allowlist/login.json"
));
const SETUP: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/public-allowlist/setup.json"
));
const PAGE_BODIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/public-allowlist/page-bodies.md"
));

pub fn error_code(body: &str) -> Option<String> {
    primitive_content(body.as_bytes(), &["error"], "code").ok()
}

fn json_post(path: &str, fixture: &'static str) -> Result<Request<Body>, http::Error> {
    assert_eq!(fixture.lines().count(), 1);
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(fixture.trim_end_matches('\n')))
}

async fn body_as_text(response: Response) -> Result<String, axum::Error> {
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(decode_to_string(&body))
}

#[test]
fn anonymous_login_reaches_the_handler_under_enforced_mode_its_own_401_bad_creds_not_the_auth_z_unauthorized()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, _| {
        let response = client.oneshot(json_post("/api/v1/login", LOGIN)?).await?;
        // Bad credentials and a policy denial share the status, so compare the handler's code.
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = body_as_text(response).await?;
        assert_eq!(error_code(&body).as_deref(), Some("invalid_credentials"));
        Ok(())
    })
}

#[test]
fn anonymous_get_api_v1_session_reaches_the_handler_authenticated_false_never_a_401_from_check()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, _| {
        let response = client
            .oneshot(Request::get("/api/v1/session").body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_as_text(response).await?;
        assert_eq!(
            primitive_content(body.as_bytes(), &[], "authenticated")?,
            "false"
        );
        Ok(())
    })
}

#[test]
fn anonymous_setup_consume_reaches_the_handler_bad_token_setup_token_invalid_not_the_auth_z_unauthorized()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, _| {
        let response = client
            .oneshot(json_post("/api/v1/setup/consume", SETUP)?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = body_as_text(response).await?;
        assert_eq!(error_code(&body).as_deref(), Some("setup_token_invalid"));
        Ok(())
    })
}

#[test]
fn a_gated_route_put_a_page_anonymous_401_unauthorized() -> Result<(), BoxError> {
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, harness| {
        let mut bodies = PAGE_BODIES.split("===\n");
        let seed = bodies.next().ok_or("missing seed page")?;
        let edit = bodies.next().ok_or("missing edited page")?;
        assert_eq!(bodies.count(), 0);
        let (id, hash) = harness.seed_page("doc.md", seed)?;
        let response = client
            .oneshot(
                Request::put(format!("/api/v1/pages/{id}"))
                    .header(header::CONTENT_TYPE, "text/markdown")
                    .header(header::IF_MATCH, format!("\"{hash}\""))
                    .body(Body::from(edit.replace("{id}", &id)))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = body_as_text(response).await?;
        assert_eq!(error_code(&body).as_deref(), Some("unauthorized"));
        Ok(())
    })
}

#[test]
fn under_proxy_mode_login_setup_admin_users_stay_404_but_session_is_public_200_authenticated_false()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        auth_mode: AuthMode::Proxy,
        enforced: Some(true),
        proxy_secret: Some("s".to_owned()),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, _| {
        let login = client
            .clone()
            .oneshot(json_post("/api/v1/login", LOGIN)?)
            .await?;
        assert_eq!(login.status(), StatusCode::NOT_FOUND);

        let setup = client
            .clone()
            .oneshot(json_post("/api/v1/setup/consume", SETUP)?)
            .await?;
        assert_eq!(setup.status(), StatusCode::NOT_FOUND);

        let admin_users = client
            .clone()
            .oneshot(Request::get("/api/v1/admin/users").body(Body::empty())?)
            .await?;
        assert_eq!(admin_users.status(), StatusCode::NOT_FOUND);

        // The session probe tells the SPA to hide builtin-only panels in proxy mode.
        let session = client
            .oneshot(Request::get("/api/v1/session").body(Body::empty())?)
            .await?;
        assert_eq!(session.status(), StatusCode::OK);
        let body = body_as_text(session).await?;
        assert_eq!(
            primitive_content(body.as_bytes(), &[], "authenticated")?,
            "false"
        );
        assert_eq!(
            primitive_content(body.as_bytes(), &[], "auth_mode")?,
            "proxy"
        );
        Ok(())
    })
}
