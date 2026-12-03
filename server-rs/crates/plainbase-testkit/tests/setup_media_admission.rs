//! Setup rejects unsupported request media types before consuming the bootstrap token.

use std::io;
use std::net::Ipv4Addr;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_domain::compat::{decode_to_string, error_chain};
use plainbase_domain::repository::Role;
use plainbase_domain::service::LoginOutcome;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{EngineFailureOwner, HttpServer, PrincipalExtraction};
use plainbase_lifecycle::ServerResources;
use tower::ServiceExt;

pub mod support;

use support::rest::BoxError;
use support::rest_auth::{AuthRouteHarness, AuthRouteOptions, auth_route_test};
use support::rest_module::rest_module_client;

#[path = "login_flow/wire.rs"]
mod wire;

pub use wire::WireResponse as SetupWireResponse;

pub const SETUP_FLOWS: [(bool, &str, &str); 2] = [
    (false, "/api/v1/setup/consume", "Account setup"),
    (true, "/api/v1/password/reset/consume", "Password reset"),
];

pub type MediaFieldsCase = (String, Vec<String>);

pub fn rejected_media() -> Result<[MediaFieldsCase; 12], serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/setup_media_admission/rejected_media.json"
    )))
}

/// Keep missing, malformed and repeated Content-Type fields intact on the wire.
pub fn setup_wire_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[String],
    body: &[u8],
) -> io::Result<SetupWireResponse> {
    wire::media_wire_request(port, method, path, headers, body, false)
}

#[test]
fn message_refuses_label_without_using_the_token_or_changing_credentials() -> Result<(), BoxError> {
    let cases = rejected_media()?;
    for (reset, path, message) in SETUP_FLOWS {
        for (label, media) in &cases {
            check_rejected_media(reset, path, message, label, media)?;
        }
    }
    Ok(())
}

fn check_rejected_media(
    reset: bool,
    path: &str,
    message: &str,
    label: &str,
    media: &[String],
) -> Result<(), BoxError> {
    let (harness, parts) = AuthRouteHarness::new(AuthRouteOptions::default())?;
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<(), BoxError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let owner = ServerResources::new();
        let state = parts.seal();
        let server = HttpServer::new(
            state.clone(),
            EmbeddedFrontend::embedded(),
            None,
            owner.failure_sink(),
            Arc::default(),
            Default::default(),
        )?;
        server.arm(|| {})?;
        let requests = catch_unwind(AssertUnwindSafe(|| -> Result<(), BoxError> {
            let (body, reset_session) = if reset {
                let user = harness.seed_user("root", "old-password", Role::Admin, false)?;
                let user_id = user.clone();
                let admitted = server
                    .admission()
                    .try_admit()
                    .map_err(|refusal| io::Error::other(refusal.message()))?;
                let token = runtime
                    .block_on(state.blocking().run(&admitted, move |services| {
                        services.setup().mint_reset_token(&user_id)
                    }))??
                    .ok_or_else(|| io::Error::other("expected reset token for seeded user"))?;
                // Issuing the reset revokes existing sessions, so create the old session afterward.
                let old_session = harness.session_service().create(&user)?;
                (
                    format!(
                        r#"{{"token":"{}","new_password":"new-password"}}"#,
                        token.plaintext
                    ),
                    Some((user, old_session)),
                )
            } else {
                let token = harness.mint_bootstrap_token()?;
                (
                    format!(r#"{{"token":"{token}","username":"root","password":"new-password"}}"#),
                    None,
                )
            };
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
            let response = setup_wire_request(port, "POST", path, &headers, body.as_bytes())?;
            assert_eq!(response.status, 415, "{message} / {label}");
            assert!(
                !response.headers.contains_key("set-cookie"),
                "{message} / {label}"
            );
            assert!(
                response.body.contains("unsupported_media_type"),
                "{message} / {label}"
            );
            assert!(
                response.body.contains(&format!(
                    "{message} requires Content-Type: application/json"
                )),
                "{message} / {label}"
            );
            let session = setup_wire_request(port, "GET", "/api/v1/session", &[], b"")?;
            assert!(
                session.body.contains("\"authenticated\":false"),
                "{message} / {label}"
            );

            // Check the same login service the router uses, through its admitted hop.
            let login = |password: &'static str| -> Result<LoginOutcome, BoxError> {
                let admitted = server
                    .admission()
                    .try_admit()
                    .map_err(|refusal| io::Error::other(refusal.message()))?;
                Ok(
                    runtime.block_on(state.blocking().run(&admitted, move |services| {
                        let password: Vec<_> = password.encode_utf16().collect();
                        services.login().login("root", &password)
                    }))??,
                )
            };
            if let Some((user, old_session)) = &reset_session {
                assert!(
                    matches!(login("old-password")?, LoginOutcome::Success(_)),
                    "{message} / {label}"
                );
                let authenticated = harness
                    .session_service()
                    .authenticate(&old_session.plaintext)?
                    .ok_or_else(|| {
                        io::Error::other(format!(
                            "{message} / {label}: expected the old session to authenticate"
                        ))
                    })?;
                assert_eq!(
                    &authenticated.principal.external_id, user,
                    "{message} / {label}"
                );
            } else {
                assert!(
                    matches!(login("new-password")?, LoginOutcome::InvalidCredentials),
                    "{message} / {label}"
                );
                assert_eq!(harness.session_count_for_test()?, 0, "{message} / {label}");
            }

            let accepted_media = if label == "plain" {
                "application/json"
            } else {
                "APPLICATION/JSON; charset=\"UTF-8\""
            };
            let headers = [format!("Content-Type: {accepted_media}")];
            let accepted = setup_wire_request(port, "POST", path, &headers, body.as_bytes())?;
            assert_eq!(
                accepted.status,
                if reset { 204 } else { 201 },
                "{message} / {label}"
            );
            if let Some((_, old_session)) = &reset_session {
                assert!(
                    !accepted.headers.contains_key("set-cookie"),
                    "{message} / {label}"
                );
                assert!(
                    harness
                        .session_service()
                        .authenticate(&old_session.plaintext)?
                        .is_none(),
                    "{message} / {label}"
                );
                assert!(
                    matches!(login("new-password")?, LoginOutcome::Success(_)),
                    "{message} / {label}"
                );
                assert!(
                    matches!(login("old-password")?, LoginOutcome::InvalidCredentials),
                    "{message} / {label}"
                );
            } else {
                let cookie = match accepted.headers.get("set-cookie").map(Vec::as_slice) {
                    Some([cookie]) => cookie
                        .split_once(';')
                        .map_or(cookie.as_str(), |(pair, _)| pair),
                    _ => {
                        return Err(io::Error::other(format!(
                            "{message} / {label}: expected one Set-Cookie field"
                        ))
                        .into());
                    }
                };
                let session = setup_wire_request(
                    port,
                    "GET",
                    "/api/v1/session",
                    &[format!("Cookie: {cookie}")],
                    b"",
                )?;
                assert!(
                    session.body.contains("\"authenticated\":true"),
                    "{message} / {label}"
                );
            }

            let replay = setup_wire_request(
                port,
                "POST",
                path,
                &["Content-Type: application/json".into()],
                body.as_bytes(),
            )?;
            assert_eq!(replay.status, 400, "{message} / {label}");
            assert!(
                replay.body.contains("setup_token_invalid"),
                "{message} / {label}"
            );
            Ok(())
        }));
        // Finish shutdown before dropping the runtime or closing the fixture databases.
        server.stop(&mut || {})?;
        requests.unwrap_or_else(|panic| resume_unwind(panic))
    }));
    let closed = harness.close();
    match outcome {
        Ok(Ok(())) => closed?,
        failed => {
            if let Err(error) = closed {
                tracing::warn!(error = %error_chain(error.as_ref()), "closing setup fixture after failure");
            }
            return failed.unwrap_or_else(|panic| resume_unwind(panic));
        }
    }
    Ok(())
}

fn preflight_inputs() -> Result<[[&'static str; 2]; 2], serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/setup_media_admission/preflight.json"
    )))
}

#[test]
fn message_preserves_accepted_media_malformed_json_as_400() -> Result<(), BoxError> {
    let [[content_type, body], _] = preflight_inputs()?;
    for (_, path, message) in SETUP_FLOWS {
        auth_route_test(
            AuthRouteOptions::default(),
            rest_module_client,
            async |router, _| {
                let response = router
                    .oneshot(
                        Request::post(path)
                            .header(header::CONTENT_TYPE, content_type)
                            .body(Body::from(body))?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{message}");
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn message_extraction_refusal_precedes_media_admission() -> Result<(), BoxError> {
    let [_, [content_type, body]] = preflight_inputs()?;
    for (_, path, message) in SETUP_FLOWS {
        let options = AuthRouteOptions {
            extract: Some(Box::new(|_, _| {
                Ok(PrincipalExtraction::InsecureTransportRefused)
            })),
            ..AuthRouteOptions::default()
        };
        auth_route_test(options, rest_module_client, async |router, _| {
            let response = router
                .oneshot(
                    Request::post(path)
                        .header(header::CONTENT_TYPE, content_type)
                        .body(Body::from(body))?,
                )
                .await?;
            assert_eq!(response.status().as_u16(), 421, "{message}");
            let bytes = to_bytes(response.into_body(), usize::MAX).await?;
            assert!(
                decode_to_string(&bytes).contains("transport_insecure"),
                "{message}"
            );
            Ok(())
        })?;
    }
    Ok(())
}
