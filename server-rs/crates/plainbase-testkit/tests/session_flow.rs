//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SessionFlowTest.kt`.
//!
//! The HTTP flows check that successful login replaces any inbound session identifier,
//! and that logout or a password change leaves the next request anonymous.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use plainbase_domain::repository::Role;
use plainbase_http::routes::{auth_routes, session_routes, setup_routes};
use plainbase_http::{CSRF_HEADER, RouteParts};
use plainbase_protocol::ErrorCodes;
use serde_json::Value;
use tower::ServiceExt;

#[path = "support/rest.rs"]
pub mod rest;
#[path = "support/rest_auth.rs"]
pub mod rest_auth;

use rest::BoxError;
use rest_auth::{
    AuthResponseDecodeError, AuthRouteOptions, auth_route_test, cookie_client, primitive_content,
};

const REQUESTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/session-flow/requests.tsv"
));
const ATTACKER_COOKIE: &str = "pb_session=attacker-chosen-value";
const SESSION_PATH: &str = "/api/v1/session";
const LOGOUT_PATH: &str = "/api/v1/logout";

fn mount(parts: RouteParts) -> Router {
    auth_routes()
        .merge(setup_routes())
        .merge(session_routes())
        .with_state(parts.seal())
}

fn json_post(path: &str, case: &str) -> Result<Request<Body>, http::Error> {
    assert_eq!(REQUESTS.lines().count(), 3);
    let json = REQUESTS
        .lines()
        .filter_map(|row| row.split_once('\t'))
        .find_map(|(name, json)| (name == case).then_some(json))
        .expect("fixture body for the named case");
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json))
}

async fn authenticated(response: Response) -> Result<String, BoxError> {
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(auth_of(&body)?)
}

pub fn csrf_of(body: &[u8]) -> Result<String, AuthResponseDecodeError> {
    primitive_content(body, &[], "csrf_token")
}

pub fn auth_of(body: &[u8]) -> Result<String, AuthResponseDecodeError> {
    primitive_content(body, &[], "authenticated")
}

#[test]
fn session_readers_report_shape_errors_and_compare_primitive_content() -> Result<(), BoxError> {
    assert!(matches!(
        csrf_of(b"{}"),
        Err(AuthResponseDecodeError::MissingField("csrf_token"))
    ));
    assert!(matches!(
        auth_of(br#"{"authenticated":{}}"#),
        Err(AuthResponseDecodeError::ExpectedPrimitive("authenticated"))
    ));
    assert_eq!(csrf_of(br#"{"csrf_token":"a\u0062"}"#)?, "ab");
    assert_eq!(auth_of(br#"{"authenticated":false}"#)?, "false");
    assert_eq!(auth_of(br#"{"authenticated":null}"#)?, "null");
    Ok(())
}

#[tokio::test]
async fn cookie_client_sends_only_live_cookies_matching_path_and_transport() -> Result<(), BoxError>
{
    let router = Router::new()
        .route(
            "/login",
            get(|| async {
                let mut response = StatusCode::NO_CONTENT.into_response();
                for cookie in [
                    "root=1; Path=/",
                    "private=1; Path=/session/",
                    "secure=1; Path=/; Secure",
                    "expired=1; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
                    "expired_legacy=1; Path=/; Expires=Thursday, 01-Jan-70 00:00:00 GMT",
                    "deleted=1; Path=/; Max-Age=0; Expires=Fri, 31 Dec 9999 23:59:59 GMT",
                    "kept=1; Path=/; Max-Age=3600; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
                    "default=1",
                ] {
                    response
                        .headers_mut()
                        .append(header::SET_COOKIE, HeaderValue::from_static(cookie));
                }
                response
            }),
        )
        .fallback(|headers: HeaderMap| async move {
            headers
                .get(header::COOKIE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        });
    let mut client = cookie_client(router);
    client
        .request(Request::get("/login").body(Body::empty())?)
        .await?;
    for (uri, expected) in [
        ("/session-other", "root=1; kept=1"),
        ("/session?one=1", "root=1; private=1; kept=1"),
        (
            "https://localhost/session/child",
            "root=1; private=1; secure=1; kept=1",
        ),
        ("/login/child", "root=1; kept=1; default=1"),
    ] {
        let response = client
            .request(Request::get(uri).body(Body::empty())?)
            .await?;
        assert_eq!(
            to_bytes(response.into_body(), usize::MAX).await?,
            expected,
            "{uri}"
        );
    }
    Ok(())
}

#[test]
fn login_mints_a_fresh_session_an_inbound_attacker_cookie_does_not_survive_fixation()
-> Result<(), BoxError> {
    auth_route_test(
        AuthRouteOptions::default(),
        mount,
        async |router, harness| {
            harness.seed_user("alice", "pw", Role::Editor, false)?;
            let mut client = cookie_client(router.clone());
            let mut login = json_post("/api/v1/login", "login")?;
            login
                .headers_mut()
                .insert(header::COOKIE, HeaderValue::from_static(ATTACKER_COOKIE));
            assert_eq!(client.request(login).await?.status(), StatusCode::OK);

            // The caller's original value never names the session row minted by login.
            let attacker = Request::get(SESSION_PATH)
                .header(header::COOKIE, ATTACKER_COOKIE)
                .body(Body::empty())?;
            assert_eq!(
                authenticated(router.oneshot(attacker).await?).await?,
                "false"
            );
            let session = Request::get(SESSION_PATH).body(Body::empty())?;
            assert_eq!(authenticated(client.request(session).await?).await?, "true");
            Ok(())
        },
    )
}

#[test]
fn logout_revokes_the_session_the_next_request_is_anonymous() -> Result<(), BoxError> {
    auth_route_test(
        AuthRouteOptions::default(),
        mount,
        async |router, harness| {
            harness.seed_user("alice", "pw", Role::Editor, false)?;
            let mut client = cookie_client(router);
            let login = client.request(json_post("/api/v1/login", "login")?).await?;
            let csrf = csrf_of(&to_bytes(login.into_body(), usize::MAX).await?)?;
            let logout = Request::post(LOGOUT_PATH)
                .header(CSRF_HEADER, csrf)
                .body(Body::empty())?;
            assert_eq!(
                client.request(logout).await?.status(),
                StatusCode::NO_CONTENT
            );
            let session = Request::get(SESSION_PATH).body(Body::empty())?;
            assert_eq!(
                authenticated(client.request(session).await?).await?,
                "false"
            );

            Ok(())
        },
    )
}

#[test]
fn a_password_change_revokes_the_session_force_re_login() -> Result<(), BoxError> {
    auth_route_test(
        AuthRouteOptions::default(),
        mount,
        async |router, harness| {
            harness.seed_user("alice", "old-pw", Role::Editor, false)?;
            let mut client = cookie_client(router);
            let login = client
                .request(json_post("/api/v1/login", "old-login")?)
                .await?;
            let csrf = csrf_of(&to_bytes(login.into_body(), usize::MAX).await?)?;
            let mut change = json_post("/api/v1/password/change", "change")?;
            change
                .headers_mut()
                .insert(CSRF_HEADER, HeaderValue::from_str(&csrf)?);
            assert_eq!(
                client.request(change).await?.status(),
                StatusCode::NO_CONTENT
            );
            let session = Request::get(SESSION_PATH).body(Body::empty())?;
            assert_eq!(
                authenticated(client.request(session).await?).await?,
                "false"
            );
            Ok(())
        },
    )
}

#[test]
fn builtin_session_reports_builtin_auth_mode() -> Result<(), BoxError> {
    auth_route_test(AuthRouteOptions::default(), mount, async |router, _| {
        let request = Request::get(SESSION_PATH).body(Body::empty())?;
        let response = router.oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        let session: Value = serde_json::from_slice(&body)?;
        assert_eq!(session["authenticated"], false);
        assert_eq!(session["auth_mode"], "builtin");
        Ok(())
    })
}

#[test]
fn enforced_builtin_logout_without_csrf_returns_403() -> Result<(), BoxError> {
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, mount, async |router, harness| {
        harness.seed_user("alice", "pw", Role::Editor, false)?;
        let mut client = cookie_client(router);
        let login = client.request(json_post("/api/v1/login", "login")?).await?;
        assert_eq!(login.status(), StatusCode::OK);
        let csrf = csrf_of(&to_bytes(login.into_body(), usize::MAX).await?)?;

        let logout = Request::post(LOGOUT_PATH)
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .body(Body::empty())?;
        let response = client.request(logout).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        let error: Value = serde_json::from_slice(&body)?;
        assert_eq!(error["error"]["code"], ErrorCodes::CSRF_FAILED);
        let session = Request::get(SESSION_PATH).body(Body::empty())?;
        assert_eq!(authenticated(client.request(session).await?).await?, "true");

        // The same origin is accepted from the fixture's local connection address without Host.
        let logout = Request::post(LOGOUT_PATH)
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .header(CSRF_HEADER, csrf)
            .body(Body::empty())?;
        assert_eq!(
            client.request(logout).await?.status(),
            StatusCode::NO_CONTENT
        );
        Ok(())
    })
}
