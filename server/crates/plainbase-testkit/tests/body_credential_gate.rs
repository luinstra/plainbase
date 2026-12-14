//! Auth routes accept loopback transport for well-formed bodies and refuse malformed credential requests.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::body::{Body, to_bytes};
use http::{HeaderValue, Request, StatusCode, header};
use http_body_util::BodyExt;
use plainbase_domain::repository::Role;
use plainbase_http::LoginRateLimiter;
use plainbase_protocol::ErrorCodes;
use tower::ServiceExt;

pub mod support;
use support::rest_module::rest_module_client;

use support::rest::BoxError;
use support::rest_auth::{
    AuthResponseDecodeError, AuthRouteOptions, auth_route_test, cookie_client, primitive_content,
};

const REQUESTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/body-credential-gate/requests.tsv"
));

fn request(case: &str) -> Result<Request<Body>, BoxError> {
    assert_eq!(REQUESTS.lines().count(), 9);
    let (path, json) = REQUESTS
        .lines()
        .find_map(|row| {
            let (name, request) = row.split_once('\t')?;
            (name == case).then(|| request.split_once('\t')).flatten()
        })
        .ok_or("missing fixture request for the named case")?;
    Ok(Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json))?)
}

// Header credentials activate the transport check during extraction. These public endpoints
// carry credentials in the body, so the handlers have to check transport before reading it.
// The in-process peer is loopback, which exercises the allowed side; the secure-context tests
// cover the predicate's remote plaintext refusal. Malformed fields fail before service work.
fn assert_response(
    case: &str,
    seed_alice: bool,
    status: StatusCode,
    code: &str,
) -> Result<(), BoxError> {
    auth_route_test(
        AuthRouteOptions::default(),
        rest_module_client,
        async |client, harness| {
            if seed_alice {
                harness.seed_user("alice", "secret-pw", Role::Editor, false)?;
            }
            let response = client.oneshot(request(case)?).await?;
            assert_eq!(response.status(), status);
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(error_code(&body)?, code);
            Ok(())
        },
    )
}

fn error_code(body: &[u8]) -> Result<String, AuthResponseDecodeError> {
    primitive_content(body, &["error"], "code")
}

#[test]
fn error_code_requires_nested_objects_and_a_primitive_code() -> Result<(), BoxError> {
    for body in [
        r#"[]"#,
        r#"{}"#,
        r#"{"error":false}"#,
        r#"{"error":{}}"#,
        r#"{"error":{"code":[]}}"#,
    ] {
        assert!(error_code(body.as_bytes()).is_err(), "{body}");
    }
    assert_eq!(error_code(br#"{"error":{"code":1e+02}}"#)?, "1e+02");
    Ok(())
}

#[test]
fn auth_media_type_folds_only_ascii_case() -> Result<(), BoxError> {
    auth_route_test(
        AuthRouteOptions::default(),
        rest_module_client,
        async |router, _| {
            for path in [
                "/api/v1/login",
                "/api/v1/setup/consume",
                "/api/v1/password/reset/consume",
            ] {
                let body_read = Arc::new(AtomicBool::new(false));
                let observed = body_read.clone();
                let body = Body::new(Body::from("malformed JSON").map_frame(move |frame| {
                    observed.store(true, Ordering::Relaxed);
                    frame
                }));
                let request = Request::post(path)
                    .header(
                        header::CONTENT_TYPE,
                        HeaderValue::from_bytes("application/jſon".as_bytes())?,
                    )
                    .body(body)?;
                let response = router.clone().oneshot(request).await?;
                assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
                let body = to_bytes(response.into_body(), usize::MAX).await?;
                assert_eq!(error_code(&body)?, ErrorCodes::UNSUPPORTED_MEDIA_TYPE);
                assert!(!body_read.load(Ordering::Relaxed), "{path} read the body");
            }
            Ok(())
        },
    )
}

#[test]
fn lone_surrogate_and_question_mark_have_distinct_login_windows() -> Result<(), BoxError> {
    // Retain only the last user key so the shared peer window cannot mask a collision.
    let limiter = LoginRateLimiter::with_time_source(
        1,
        Duration::from_nanos(1),
        1,
        Arc::new(|| Duration::ZERO),
    );
    let options = AuthRouteOptions {
        login_rate_limiter: Some(Arc::new(limiter)),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |router, _| {
        for username in [r"\uD800", "?"] {
            for expected in [StatusCode::UNAUTHORIZED, StatusCode::TOO_MANY_REQUESTS] {
                let login = Request::post("/api/v1/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(format!(
                        r#"{{"username":"{username}","password":"wrong"}}"#
                    )))?;
                assert_eq!(
                    router.clone().oneshot(login).await?.status(),
                    expected,
                    "{username}"
                );
            }
        }
        Ok(())
    })
}

#[test]
fn login_over_loopback_passes_the_secure_context_gate_and_reaches_the_service_401_not_421()
-> Result<(), BoxError> {
    assert_response(
        "login",
        true,
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
    )
}

#[test]
fn setup_consume_over_loopback_passes_the_gate_and_reaches_the_service_token_invalid_not_421()
-> Result<(), BoxError> {
    assert_response(
        "setup",
        false,
        StatusCode::BAD_REQUEST,
        "setup_token_invalid",
    )
}

#[test]
fn reset_consume_over_loopback_passes_the_gate_and_reaches_the_service_token_invalid_not_421()
-> Result<(), BoxError> {
    assert_response(
        "reset",
        false,
        StatusCode::BAD_REQUEST,
        "setup_token_invalid",
    )
}

#[test]
fn a_blank_login_username_400_invalid_auth_request_service_not_called_no_credential_oracle()
-> Result<(), BoxError> {
    assert_response(
        "blank-login-username",
        true,
        StatusCode::BAD_REQUEST,
        "invalid_auth_request",
    )
}

#[test]
fn a_blank_login_password_400_invalid_auth_request() -> Result<(), BoxError> {
    assert_response(
        "blank-login-password",
        true,
        StatusCode::BAD_REQUEST,
        "invalid_auth_request",
    )
}

#[test]
fn a_blank_setup_consume_token_400_invalid_auth_request_not_setup_token_invalid_the_body_is_malformed()
-> Result<(), BoxError> {
    assert_response(
        "blank-setup-token",
        false,
        StatusCode::BAD_REQUEST,
        "invalid_auth_request",
    )
}

#[test]
fn a_blank_reset_consume_new_password_400_invalid_auth_request() -> Result<(), BoxError> {
    assert_response(
        "blank-reset-password",
        false,
        StatusCode::BAD_REQUEST,
        "invalid_auth_request",
    )
}

#[test]
fn a_blank_admin_create_username_400_invalid_auth_request() -> Result<(), BoxError> {
    let options = AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |router, harness| {
        harness.seed_user("boss", "pw", Role::Admin, false)?;
        let mut client = cookie_client(router);
        let login = client.request(request("admin-login")?).await?;
        let login_body = to_bytes(login.into_body(), usize::MAX).await?;
        let csrf = primitive_content(&login_body, &[], "csrf_token")?;
        let mut create = request("blank-admin-create-username")?;
        create.headers_mut().insert("x-csrf-token", csrf.parse()?);
        let response = client.request(create).await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        assert_eq!(error_code(&body)?, "invalid_auth_request");
        Ok(())
    })
}
