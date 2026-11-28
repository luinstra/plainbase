//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SetupTokenTest.kt`.
//!
//! Bootstrap secrets come from the harness's explicit mint. A successful body consume creates
//! the first admin and sets a login cookie. Replay and query-only submissions are refused.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_domain::kt::decode_to_string;
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_auth::{
    AuthResponseDecodeError, AuthRouteOptions, auth_route_test, cookie_client, primitive_content,
};
use support::rest_module::rest_module_client;

const BODIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/setup-token/requests.jsonl"
));
const CONSUME_PATH: &str = "/api/v1/setup/consume";

pub fn auth_of(body: &str) -> Result<String, AuthResponseDecodeError> {
    primitive_content(body.as_bytes(), &[], "authenticated")
}

fn request_bodies() -> [&'static str; 4] {
    BODIES
        .lines()
        .collect::<Vec<_>>()
        .try_into()
        .expect("four setup consume request bodies")
}

fn consume_request(path: &str, body: String) -> Result<Request<Body>, http::Error> {
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
}

#[test]
fn consuming_a_bootstrap_token_creates_the_first_admin_and_logs_them_in() -> Result<(), BoxError> {
    let [body, ..] = request_bodies();
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, harness| {
        let token = harness.mint_bootstrap_token()?;
        let mut client = cookie_client(client);
        let consume = client
            .request(consume_request(
                CONSUME_PATH,
                body.replace("{token}", &token),
            )?)
            .await?;
        assert_eq!(consume.status(), StatusCode::CREATED);

        // The cookie issued at consume time authenticates the next request.
        let session = client
            .request(Request::get("/api/v1/session").body(Body::empty())?)
            .await?;
        let body = to_bytes(session.into_body(), usize::MAX).await?;
        assert_eq!(auth_of(&decode_to_string(&body))?, "true");
        Ok(())
    })
}

#[test]
fn a_second_consume_of_the_same_token_fails_single_use() -> Result<(), BoxError> {
    let [_, first, second, _] = request_bodies();
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, harness| {
        let token = harness.mint_bootstrap_token()?;
        let response = client
            .clone()
            .oneshot(consume_request(
                CONSUME_PATH,
                first.replace("{token}", &token),
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        let response = client
            .oneshot(consume_request(
                CONSUME_PATH,
                second.replace("{token}", &token),
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        assert_eq!(
            primitive_content(decode_to_string(&body).as_bytes(), &["error"], "code")?,
            "setup_token_invalid"
        );
        Ok(())
    })
}

#[test]
fn a_token_presented_via_the_url_query_is_not_accepted_only_the_body() -> Result<(), BoxError> {
    let [.., body] = request_bodies();
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |client, harness| {
        let token = harness.mint_bootstrap_token()?;
        // A query token cannot supply the required field missing from the JSON body.
        let response = client
            .oneshot(consume_request(
                &format!("{CONSUME_PATH}?token={token}"),
                body.to_owned(),
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        Ok(())
    })
}
