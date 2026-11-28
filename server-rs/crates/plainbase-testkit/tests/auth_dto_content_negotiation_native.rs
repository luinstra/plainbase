//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt`.
//!
//! Exercise the production auth routes and their request and response DTOs through the full module.

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock};

use axum::Extension;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::request::Builder;
use http::{Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::kt;
use plainbase_domain::service::LoginOutcome;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{
    Admitted, HttpAdmission, LocalAuthority, PROXY_SECRET_HEADER, READ_TIMEOUT, RouteParts,
    RouteState, plainbase_module,
};
use regex::Regex;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};
use support::rest_auth::cookie_client;
use support::rest_module::rest_module_client;

const LOGIN: &str = "/api/v1/login";
const SESSION: &str = "/api/v1/session";
const JSON: &str = "application/json";
const JSON_UTF8: &str = "application/json; charset=\"UTF-8\"";
const PLAIN: &str = "text/plain";
const ANONYMOUS: &str = "\"authenticated\":false";
const AUTHENTICATED: &str = "\"authenticated\":true";
const REQUESTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-dto-content-negotiation/requests.json"
));

fn request_bodies() -> Result<BTreeMap<String, String>, serde_json::Error> {
    let bodies: BTreeMap<_, _> = serde_json::from_str(REQUESTS)?;
    assert_eq!(bodies.len(), 6);
    Ok(bodies)
}

fn post(path: &str, media: &str) -> Builder {
    Request::post(path).header(header::CONTENT_TYPE, media)
}

fn get_session() -> Result<Request<Body>, http::Error> {
    Request::get(SESSION).body(Body::empty())
}

async fn body_text(response: Response) -> Result<String, BoxError> {
    Ok(kt::decode_to_string(
        &to_bytes(response.into_body(), usize::MAX).await?,
    ))
}

fn with_native_rest(
    options: NativeRestOptions<'_>,
    block: impl AsyncFnOnce(RouteParts) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_rest_services(options, |parts| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(block(parts))
    })
}

async fn login_native_owner(
    state: &RouteState,
    ticket: &Admitted,
    password: &'static str,
) -> Result<LoginOutcome, BoxError> {
    Ok(state
        .blocking()
        .run(ticket, move |services| {
            services
                .login()
                .login("native-owner", &password.encode_utf16().collect::<Vec<_>>())
        })
        .await??)
}

#[test]
fn native_setup_and_reset_reject_plain_media_then_consume_the_same_token_as_json()
-> Result<(), BoxError> {
    with_native_rest(NativeRestOptions::default(), async |parts| {
        let bodies = request_bodies()?;
        let state = parts.seal();
        // Direct setup and session observations share the exact service instances mounted on the router.
        let admission = Arc::new(HttpAdmission::new());
        admission.arm()?;
        let ticket = admission
            .try_admit()
            .map_err(|refusal| io::Error::other(refusal.message()))?;
        let router = plainbase_module(
            state.clone(),
            EmbeddedFrontend::embedded(),
            None,
            CancellationToken::new(),
        )?
        .into_router(admission, READ_TIMEOUT)
        .layer(Extension(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        let mut client = cookie_client(router);
        let token = state
            .blocking()
            .run(&ticket, |services| services.setup().mint_bootstrap_token())
            .await??;
        let setup_body = bodies["setup"].replace("$token", &token.plaintext);
        let setup = "/api/v1/setup/consume";

        let rejected = client
            .request(post(setup, PLAIN).body(Body::from(setup_body.clone()))?)
            .await?;
        assert_eq!(rejected.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(!rejected.headers().contains_key(header::SET_COOKIE));
        assert!(
            body_text(client.request(get_session()?).await?)
                .await?
                .contains(ANONYMOUS)
        );

        let created = client
            .request(post(setup, JSON_UTF8).body(Body::from(setup_body))?)
            .await?;
        assert_eq!(created.status(), StatusCode::CREATED);
        assert!(
            created
                .headers()
                .get(header::SET_COOKIE)
                .is_some_and(|field| field
                    .to_str()
                    .is_ok_and(|text| text.contains("pb_session=")))
        );
        assert!(
            body_text(client.request(get_session()?).await?)
                .await?
                .contains(AUTHENTICATED)
        );

        let login = login_native_owner(&state, &ticket, "old-password").await?;
        let LoginOutcome::Success(login) = login else {
            panic!("expected successful login, got {login:?}");
        };
        let (reset, session) = state
            .blocking()
            .run(&ticket, move |services| -> Result<_, BoxError> {
                let user = services
                    .session()
                    .authenticate(&login.plaintext)?
                    .ok_or("login did not mint an authenticating session")?
                    .principal
                    .external_id;
                let reset = services
                    .setup()
                    .mint_reset_token(&user)?
                    .ok_or("user has no reset token")?;
                let session = services.session().create(&user)?;
                Ok((reset, session))
            })
            .await??;
        let session_cookie = session.plaintext;
        let reset_body = bodies["reset"].replace("$token", &reset.plaintext);
        let reset = "/api/v1/password/reset/consume";

        let rejected = client
            .request(post(reset, PLAIN).body(Body::from(reset_body.clone()))?)
            .await?;
        assert_eq!(rejected.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(!rejected.headers().contains_key(header::SET_COOKIE));
        let live_cookie = session_cookie.clone();
        let live = state
            .blocking()
            .run(&ticket, move |services| {
                services.session().authenticate(&live_cookie)
            })
            .await??;
        assert!(live.is_some());
        assert!(matches!(
            login_native_owner(&state, &ticket, "old-password").await?,
            LoginOutcome::Success(_)
        ));

        let accepted = client
            .request(post(reset, JSON).body(Body::from(reset_body))?)
            .await?;
        assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
        assert!(!accepted.headers().contains_key(header::SET_COOKIE));
        let revoked = state
            .blocking()
            .run(&ticket, move |services| {
                services.session().authenticate(&session_cookie)
            })
            .await??;
        assert!(revoked.is_none());
        assert!(matches!(
            login_native_owner(&state, &ticket, "new-password").await?,
            LoginOutcome::Success(_)
        ));
        Ok(())
    })
}

#[test]
fn valid_plain_form_credentials_cannot_mint_a_native_login_cookie() -> Result<(), BoxError> {
    with_native_rest(
        NativeRestOptions {
            seed_admin: Some(("attacker", "knownPassword=")),
            ..NativeRestOptions::default()
        },
        async |parts| {
            let mut client = cookie_client(rest_module_client(parts)?);
            let mut bodies = request_bodies()?;
            let response = client
                .request(
                    post(LOGIN, PLAIN)
                        .header(header::ORIGIN, "http://localhost:19876")
                        .body(Body::from(
                            bodies
                                .remove("attacker_login")
                                .ok_or("missing attacker login fixture")?,
                        ))?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
            assert!(!response.headers().contains_key(header::SET_COOKIE));
            assert!(
                body_text(response)
                    .await?
                    .contains("unsupported_media_type")
            );
            assert!(
                body_text(client.request(get_session()?).await?)
                    .await?
                    .contains(ANONYMOUS)
            );
            Ok(())
        },
    )
}

#[test]
fn native_login_accepts_json_charset_without_origin_with_the_same_valid_credentials()
-> Result<(), BoxError> {
    with_native_rest(
        NativeRestOptions {
            seed_admin: Some(("attacker", "knownPassword=")),
            ..NativeRestOptions::default()
        },
        async |parts| {
            let mut client = cookie_client(rest_module_client(parts)?);
            let mut bodies = request_bodies()?;
            let response = client
                .request(
                    post(LOGIN, JSON_UTF8).body(Body::from(
                        bodies
                            .remove("attacker_login")
                            .ok_or("missing attacker login fixture")?,
                    ))?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert!(
                response
                    .headers()
                    .get(header::SET_COOKIE)
                    .is_some_and(|field| field
                        .to_str()
                        .is_ok_and(|text| text.contains("pb_session=")))
            );
            assert!(
                body_text(client.request(get_session()?).await?)
                    .await?
                    .contains(AUTHENTICATED)
            );
            Ok(())
        },
    )
}

#[test]
fn login_session_dtos_round_trip_through_rest_json_natively_with_no_reflect_config_triple()
-> Result<(), BoxError> {
    with_native_rest(
        NativeRestOptions {
            seed_admin: Some(("alice", "secret-pw")),
            ..NativeRestOptions::default()
        },
        async |parts| {
            let client = rest_module_client(parts)?;
            let bodies = request_bodies()?;
            let login = client
                .clone()
                .oneshot(post(LOGIN, JSON).body(Body::from(bodies["alice_login"].clone()))?)
                .await?;
            assert_eq!(login.status(), StatusCode::OK);
            assert!(body_text(login).await?.contains("csrf_token"));

            // This client keeps no cookies, so the session response is anonymous even after login.
            let session = client.clone().oneshot(get_session()?).await?;
            assert_eq!(session.status(), StatusCode::OK);
            assert!(body_text(session).await?.contains(ANONYMOUS));

            let bad = client
                .oneshot(post(LOGIN, JSON).body(Body::from(bodies["malformed_login"].clone()))?)
                .await?;
            assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
            Ok(())
        },
    )
}

#[test]
fn the_a4b_admin_token_audit_role_dtos_round_trip_through_rest_json_natively()
-> Result<(), BoxError> {
    static CSRF_FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""csrf_token":"([^"]+)""#).expect("valid fixed CSRF token pattern")
    });
    with_native_rest(
        NativeRestOptions {
            auth_mode: AuthMode::Proxy,
            seed_proxy_admin: Some("alice"),
            ..NativeRestOptions::default()
        },
        async |parts| {
            // The in-process client needs the local authority normally supplied by the connection.
            let local = SocketAddr::from((Ipv4Addr::LOCALHOST, 80));
            let router = rest_module_client(parts)?.layer(Extension(LocalAuthority(local)));
            let mut client = cookie_client(router);
            let mut bodies = request_bodies()?;
            let proxy = |request: Builder| {
                request
                    .header("X-Forwarded-User", "alice")
                    .header(PROXY_SECRET_HEADER, "native-proxy-secret")
            };
            let session = client
                .request(proxy(Request::get(SESSION)).body(Body::empty())?)
                .await?;
            let body = body_text(session).await?;
            let csrf = CSRF_FIELD
                .captures(&body)
                .and_then(|captures| captures.get(1))
                .ok_or("proxy session did not supply a CSRF token")?
                .as_str();

            // The cookie jar must carry the other half of the proxy double-submit proof.
            let tokens = "/api/v1/admin/tokens";
            let mint = client
                .request(
                    proxy(post(tokens, JSON))
                        .header("X-CSRF-Token", csrf)
                        .body(Body::from(
                            bodies.remove("mint").ok_or("missing admin mint fixture")?,
                        ))?,
                )
                .await?;
            assert_eq!(mint.status(), StatusCode::CREATED);

            for (path, field) in [
                (tokens, "tokens"),
                ("/api/v1/admin/audit", "entries"),
                ("/api/v1/admin/roles", "roles"),
            ] {
                let list = client
                    .request(proxy(Request::get(path)).body(Body::empty())?)
                    .await?;
                assert!(body_text(list).await?.contains(field));
            }
            Ok(())
        },
    )
}
