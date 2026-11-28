//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/SessionLoginNativeTest.kt`.
//!
//! The composed module must verify the seeded password, mint an opaque session with OS
//! randomness, and accept it when the client sends the response cookie on its next request.

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_domain::kt::decode_to_string;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_auth::cookie_client;
use support::rest_module::rest_module_client;

#[test]
fn login_over_the_real_module_sets_a_session_cookie_and_the_next_request_is_the_human_session()
-> Result<(), BoxError> {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/session-login-native/login.json"
    ));
    assert_eq!(fixture.lines().count(), 1);
    with_rest_services(
        NativeRestOptions {
            seed_admin: Some(("alice", "secret-pw")),
            ..NativeRestOptions::default()
        },
        |parts| {
            let mut client = cookie_client(rest_module_client(parts)?);
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let login = client
                        .request(
                            Request::post("/api/v1/login")
                                .header(header::CONTENT_TYPE, "application/json")
                                .body(Body::from(fixture.trim_end_matches('\n')))?,
                        )
                        .await?;
                    assert_eq!(login.status(), StatusCode::OK);
                    let login_body = to_bytes(login.into_body(), usize::MAX).await?;
                    assert!(
                        decode_to_string(&login_body).contains("csrf_token"),
                        "login should return a CSRF token"
                    );

                    let session = client
                        .request(Request::get("/api/v1/session").body(Body::empty())?)
                        .await?;
                    let session_body = to_bytes(session.into_body(), usize::MAX).await?;
                    assert!(
                        decode_to_string(&session_body).contains("\"authenticated\":true"),
                        "next request should be the human session"
                    );
                    Ok(())
                })
        },
    )
}
