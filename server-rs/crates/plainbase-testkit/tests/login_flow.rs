//! Port of `LoginFlowTest.kt`.
//!
//! Login issues an HttpOnly, SameSite=Lax cookie carrying the opaque session token and returns
//! a CSRF token. The loopback cookie omits Secure, and the next request resolves the human session.
//! Wrong or disabled credentials receive the same 401 without a session cookie.

use std::fmt;
use std::io;
use std::net::Ipv4Addr;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use axum::response::Response;
use http::{StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::kt;
use plainbase_domain::principal::{CredentialError, PasswordHasher};
use plainbase_domain::repository::Role;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{EngineFailureOwner, HttpServer, PrincipalExtraction};
use plainbase_lifecycle::ServerResources;
use plainbase_security::{Argon2PasswordHasher, Argon2PasswordHasherError};
use tower::ServiceExt;

pub mod support;

#[path = "login_flow/wire.rs"]
mod wire;

use support::rest::BoxError;
use support::rest_auth::{
    AuthRouteHarness, AuthRouteOptions, auth_route_test, cookie_client, primitive_content,
};
use support::rest_module::rest_module_client;

#[test]
fn login_refuses_label_before_password_work_or_session_creation() -> Result<(), BoxError> {
    const LOGIN_PATH: &str = "/api/v1/login";

    let form_body = form_body()?;
    for (label, media) in rejected_media()? {
        let hasher = Arc::new(CountingLoginPasswordHasher::new()?);
        let options = AuthRouteOptions {
            login_password_hasher: Some(hasher.clone()),
            ..AuthRouteOptions::default()
        };
        auth_route_test(options, rest_module_client, async |router, harness| {
            harness.seed_user("attacker", "knownPassword=", Role::Editor, false)?;
            let router = router.layer(from_fn(async |request: Request, next: Next| {
                if request.uri().path() != LOGIN_PATH {
                    return next.run(request).await;
                }
                // Capture raw fields at router entry so client normalization cannot weaken a case.
                let fields: Vec<_> = request
                    .headers()
                    .get_all(header::CONTENT_TYPE)
                    .iter()
                    .cloned()
                    .collect();
                let mut response = next.run(request).await;
                response.extensions_mut().insert(fields);
                response
            }));
            let mut client = cookie_client(router);
            let before = harness.session_count_for_test()?;
            let mut request = Request::post(LOGIN_PATH);
            for field in &media {
                request = request.header(header::CONTENT_TYPE, field);
            }
            let response = client
                .request(
                    request
                        .header(header::ORIGIN, "http://localhost:19876")
                        .body(Body::from(form_body.clone()))?,
                )
                .await?;
            let observed = response
                .extensions()
                .get::<Vec<http::HeaderValue>>()
                .map_or(&[][..], Vec::as_slice);
            assert_eq!(
                observed
                    .iter()
                    .map(http::HeaderValue::as_bytes)
                    .collect::<Vec<_>>(),
                media.iter().map(String::as_bytes).collect::<Vec<_>>(),
                "{label}"
            );
            let after = harness.session_count_for_test()?;
            let session = client
                .request(Request::get("/api/v1/session").body(Body::empty())?)
                .await?;
            let session_body = to_bytes(session.into_body(), usize::MAX).await?;
            let anonymous = kt::decode_to_string(&session_body).contains("\"authenticated\":false");
            assert_eq!(
                response.status(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "{label}"
            );
            assert!(
                response.headers().get(header::SET_COOKIE).is_none(),
                "{label}"
            );
            assert_eq!(after, before, "{label}");
            assert_eq!(hasher.verifies(), 0, "{label}");
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            let body = kt::decode_to_string(&body);
            assert_eq!(
                primitive_content(body.as_bytes(), &["error"], "code")?,
                "unsupported_media_type",
                "{label}"
            );
            assert_eq!(
                primitive_content(body.as_bytes(), &["error"], "message")?,
                "Login requires Content-Type: application/json",
                "{label}"
            );
            assert!(anonymous, "{label}");
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn raw_cio_login_refuses_label_without_authentication_work() -> Result<(), BoxError> {
    let form_body = form_body()?;
    for (label, media) in rejected_wire_media()? {
        let hasher = Arc::new(CountingLoginPasswordHasher::new()?);
        let (harness, parts) = AuthRouteHarness::new(AuthRouteOptions {
            login_password_hasher: Some(hasher.clone()),
            ..AuthRouteOptions::default()
        })?;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            harness.seed_user("attacker", "knownPassword=", Role::Editor, false)?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?;
            let owner = ServerResources::new();
            let server = HttpServer::new(
                parts.seal(),
                EmbeddedFrontend::embedded(),
                None,
                owner.failure_sink(),
                Arc::default(),
                Default::default(),
            )?;
            server.arm(|| {})?;
            let requests = catch_unwind(AssertUnwindSafe(|| -> Result<(), BoxError> {
                let address = server.start(
                    runtime.handle(),
                    (Ipv4Addr::LOCALHOST, 0).into(),
                    "127.0.0.1",
                    EngineFailureOwner::Stop,
                )?;
                let port = address.port();
                let headers: Vec<_> = media
                    .iter()
                    .map(|field| format!("Content-Type: {field}"))
                    .collect();
                let response =
                    login_wire_request(port, "POST", "/api/v1/login", &headers, &form_body)?;
                let cookies = response
                    .headers
                    .get("set-cookie")
                    .map_or(&[][..], Vec::as_slice);
                let after = harness.session_count_for_test()?;
                let cookie_headers: Vec<_> = cookies
                    .iter()
                    .map(|cookie| {
                        let pair = cookie
                            .split_once(';')
                            .map_or(cookie.as_str(), |(pair, _)| pair);
                        format!("Cookie: {pair}")
                    })
                    .collect();
                let session =
                    login_wire_request(port, "GET", "/api/v1/session", &cookie_headers, b"")?;
                let anonymous = session.body.contains("\"authenticated\":false");

                assert_eq!(response.status, 415, "{label}");
                assert!(cookies.is_empty(), "{label}");
                assert_eq!(after, 0, "{label}");
                assert_eq!(hasher.verifies(), 0, "{label}");
                assert!(response.body.contains("unsupported_media_type"), "{label}");
                assert!(
                    response
                        .body
                        .contains("Login requires Content-Type: application/json"),
                    "{label}"
                );
                assert!(anonymous, "{label}");
                Ok(())
            }));
            // Drain the listener before dropping its runtime or closing the fixture databases.
            server.stop(&mut || {})?;
            requests.unwrap_or_else(|panic| resume_unwind(panic))
        }));
        let closed = harness.close();
        match outcome {
            Ok(Ok(())) => closed?,
            Ok(Err(error)) => return Err(error),
            Err(panic) => resume_unwind(panic),
        }
    }
    Ok(())
}

#[test]
fn login_preserves_label_with_the_valid_chosen_form_credentials() -> Result<(), BoxError> {
    let form_body = form_body()?;
    for (label, (media, origin)) in accepted_media()? {
        let hasher = Arc::new(CountingLoginPasswordHasher::new()?);
        let options = AuthRouteOptions {
            login_password_hasher: Some(hasher.clone()),
            ..AuthRouteOptions::default()
        };
        auth_route_test(options, rest_module_client, async |router, harness| {
            harness.seed_user("attacker", "knownPassword=", Role::Editor, false)?;
            let mut client = cookie_client(router);
            let mut request = Request::post("/api/v1/login")
                .header(header::HOST, "localhost")
                .header(header::CONTENT_TYPE, media);
            if let Some(origin) = origin {
                request = request.header(header::ORIGIN, origin);
            }
            let response = client
                .request(request.body(Body::from(form_body.clone()))?)
                .await?;
            assert_eq!(response.status(), StatusCode::OK, "{label}");
            assert_eq!(hasher.verifies(), 1, "{label}");
            assert_eq!(harness.session_count_for_test()?, 1, "{label}");
            assert!(
                response
                    .headers()
                    .get(header::SET_COOKIE)
                    .is_some_and(
                        |cookie| kt::decode_to_string(cookie.as_bytes()).contains("pb_session=")
                    ),
                "{label}"
            );

            let session = client
                .request(Request::get("/api/v1/session").body(Body::empty())?)
                .await?;
            let body = to_bytes(session.into_body(), usize::MAX).await?;
            assert!(
                kt::decode_to_string(&body).contains("\"authenticated\":true"),
                "{label}"
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn accepted_json_media_preserves_the_label_400_contract() -> Result<(), BoxError> {
    for (label, body) in rejected_json_bodies()? {
        auth_route_test(
            AuthRouteOptions::default(),
            rest_module_client,
            async |router, harness| {
                harness.seed_user("attacker", "knownPassword=", Role::Editor, false)?;
                let response = router
                    .oneshot(
                        Request::post("/api/v1/login")
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(body))?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{label}");
                let (parts, body) = response.into_parts();
                let body = to_bytes(body, usize::MAX).await?;
                assert!(
                    kt::decode_to_string(&body).contains("invalid_auth_request"),
                    "{label}"
                );
                assert!(parts.headers.get(header::SET_COOKIE).is_none(), "{label}");
                assert_eq!(harness.session_count_for_test()?, 0, "{label}");
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn insecure_credential_refusal_precedes_the_login_media_boundary() -> Result<(), BoxError> {
    let form_body = form_body()?;
    let options = AuthRouteOptions {
        extract: Some(Box::new(|_, _| {
            Ok(PrincipalExtraction::InsecureTransportRefused)
        })),
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |router, harness| {
        let response = router
            .oneshot(
                Request::post("/api/v1/login")
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(Body::from(form_body))?,
            )
            .await?;
        assert_eq!(response.status().as_u16(), 421);
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, usize::MAX).await?;
        assert!(kt::decode_to_string(&body).contains("transport_insecure"));
        assert!(parts.headers.get(header::SET_COOKIE).is_none());
        assert_eq!(harness.session_count_for_test()?, 0);
        Ok(())
    })
}

#[test]
fn login_stays_absent_in_mode_mode() -> Result<(), BoxError> {
    let form_body = form_body()?;
    for mode in MODES_WITHOUT_LOGIN {
        let options = AuthRouteOptions {
            auth_mode: mode,
            ..AuthRouteOptions::default()
        };
        auth_route_test(options, rest_module_client, async |router, _| {
            let response = router
                .oneshot(
                    Request::post("/api/v1/login")
                        .header(header::CONTENT_TYPE, "text/plain")
                        .body(Body::from(form_body.clone()))?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{}", mode.name());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn correct_credentials_set_a_pb_session_cookie_return_a_csrf_token_the_next_request_is_the_human_session()
-> Result<(), BoxError> {
    let [credentials, _, _] = login_bodies()?;
    auth_route_test(
        AuthRouteOptions::default(),
        rest_module_client,
        async |router, harness| {
            harness.seed_user("alice", "secret-pw", Role::Editor, false)?;
            let mut client = cookie_client(router);
            let login = client.request(login_request(credentials)?).await?;
            assert_eq!(login.status(), StatusCode::OK);
            let cookie = login
                .headers()
                .get(header::SET_COOKIE)
                .ok_or("no Set-Cookie")?;
            let cookie = kt::decode_to_string(cookie.as_bytes());
            assert!(cookie.contains("pb_session="));
            assert!(cookie.contains("HttpOnly"));
            assert!(cookie.contains("SameSite=Lax"));
            // Loopback requests do not set Secure.
            assert!(!cookie.contains("Secure"));
            assert!(
                !response_primitive(login, &[], "csrf_token")
                    .await?
                    .is_empty()
            );

            let session = client
                .request(Request::get("/api/v1/session").body(Body::empty())?)
                .await?;
            assert_eq!(
                response_primitive(session, &[], "authenticated").await?,
                "true"
            );
            Ok(())
        },
    )
}

#[test]
fn a_wrong_password_401_invalid_credentials_with_no_cookie() -> Result<(), BoxError> {
    let [_, credentials, _] = login_bodies()?;
    auth_route_test(
        AuthRouteOptions::default(),
        rest_module_client,
        async |router, harness| {
            harness.seed_user("alice", "secret-pw", Role::Editor, false)?;
            let response = router.oneshot(login_request(credentials)?).await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(
                !response
                    .headers()
                    .get(header::SET_COOKIE)
                    .is_some_and(
                        |cookie| kt::decode_to_string(cookie.as_bytes()).contains("pb_session=")
                    )
            );
            assert_eq!(
                response_primitive(response, &["error"], "code").await?,
                "invalid_credentials"
            );
            Ok(())
        },
    )
}

#[test]
fn a_disabled_user_the_same_401_invalid_credentials_not_an_oracle() -> Result<(), BoxError> {
    let [credentials, _, _] = login_bodies()?;
    auth_route_test(
        AuthRouteOptions::default(),
        rest_module_client,
        async |router, harness| {
            harness.seed_user("alice", "secret-pw", Role::Editor, true)?;
            let response = router.oneshot(login_request(credentials)?).await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(
                response_primitive(response, &["error"], "code").await?,
                "invalid_credentials"
            );
            Ok(())
        },
    )
}

#[test]
fn a_malformed_login_body_400_invalid_auth_request_never_500() -> Result<(), BoxError> {
    let [_, _, missing_password] = login_bodies()?;
    auth_route_test(
        AuthRouteOptions::default(),
        rest_module_client,
        async |router, _| {
            let response = router.oneshot(login_request(missing_password)?).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(
                response_primitive(response, &["error"], "code").await?,
                "invalid_auth_request"
            );
            Ok(())
        },
    )
}

#[test]
fn auth_mode_off_defaults_the_real_auth_harness_to_an_open_policy() -> Result<(), BoxError> {
    let options = AuthRouteOptions {
        auth_mode: AuthMode::Off,
        ..AuthRouteOptions::default()
    };
    auth_route_test(options, rest_module_client, async |router, harness| {
        let (page_id, _) = harness.seed_page("doc.md", OPEN_PAGE.trim_end_matches('\n'))?;
        let response = router
            .oneshot(Request::get(format!("/api/v1/pages/{page_id}")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        Ok(())
    })
}

const OPEN_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/login_flow/open_page.txt"
));

fn login_bodies() -> Result<[String; 3], serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/login_flow/login_bodies.json"
    )))
}

fn login_request(body: String) -> Result<Request, http::Error> {
    Request::post("/api/v1/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
}

async fn response_primitive(
    response: Response,
    parents: &[&'static str],
    field: &'static str,
) -> Result<String, BoxError> {
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(primitive_content(
        kt::decode_to_string(&body).as_bytes(),
        parents,
        field,
    )?)
}

pub fn form_body() -> Result<Vec<u8>, serde_json::Error> {
    // Escapes in the fixture preserve the form's final CRLF through checkout.
    serde_json::from_str::<String>(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/login_flow/form_body.json"
    )))
    .map(String::into_bytes)
}

pub type MediaFieldsCase = (String, Vec<String>);

pub fn rejected_media() -> Result<[MediaFieldsCase; 13], serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/login_flow/rejected_media.json"
    )))
}

pub fn rejected_wire_media() -> Result<[MediaFieldsCase; 7], serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/login_flow/rejected_wire_media.json"
    )))
}

pub type AcceptedMediaCase = (String, (String, Option<String>));

pub fn accepted_media() -> Result<[AcceptedMediaCase; 6], serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/login_flow/accepted_media.json"
    )))
}

pub fn rejected_json_bodies() -> Result<[(String, String); 3], serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/login_flow/rejected_json_bodies.json"
    )))
}

pub const MODES_WITHOUT_LOGIN: [AuthMode; 2] = [AuthMode::Off, AuthMode::Proxy];

pub struct CountingLoginPasswordHasher {
    delegate: Box<dyn PasswordHasher>,
    verifies: AtomicI32,
}

impl CountingLoginPasswordHasher {
    pub fn new() -> Result<Self, Argon2PasswordHasherError> {
        let delegate = Argon2PasswordHasher::with_params(256, 1, 1, 16, 32)?;
        Ok(Self::with_delegate(Box::new(delegate)))
    }

    pub fn with_delegate(delegate: Box<dyn PasswordHasher>) -> Self {
        Self {
            delegate,
            verifies: AtomicI32::new(0),
        }
    }

    pub fn verifies(&self) -> i32 {
        self.verifies.load(Ordering::SeqCst)
    }
}

impl fmt::Debug for CountingLoginPasswordHasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CountingLoginPasswordHasher")
            .field("verifies", &self.verifies())
            .finish_non_exhaustive()
    }
}

impl PasswordHasher for CountingLoginPasswordHasher {
    fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
        self.delegate.hash(plain)
    }

    fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
        self.verifies.fetch_add(1, Ordering::SeqCst);
        self.delegate.verify(plain, encoded)
    }
}

pub use wire::WireResponse as LoginWireResponse;

pub fn login_wire_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[String],
    body: &[u8],
) -> io::Result<LoginWireResponse> {
    wire::media_wire_request(port, method, path, headers, body, true)
}
