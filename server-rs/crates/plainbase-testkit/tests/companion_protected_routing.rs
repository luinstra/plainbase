//! Port of `server/src/test/kotlin/com/plainbase/frameworks/local/CompanionProtectedRoutingTest.kt`.
//!
//! The ordinary server fixture preserves the HTTP auth assertions over loopback TCP.

use std::fs::File;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::kt::{Clock, SystemClock, decode_to_string, error_chain};
use plainbase_domain::principal::{CredentialError, PasswordHasher, Principal};
use plainbase_domain::repository::{AgentMode, Role, RoleRepository, UserRepository, UserRow};
use plainbase_domain::service::{IdProvider, UuidV7IdProvider};
use plainbase_fs::close_file;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{
    EngineFailureOwner, HttpServer, LoginRateLimiter, PrincipalExtraction, RouteParts, http_runtime,
};
use plainbase_lifecycle::ServerResources;
use plainbase_security::{Argon2PasswordHasher, Argon2PasswordHasherError};
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, RestHarness, TestRouteOptions};
use support::rest_auth::{AuthRouteHarness, AuthRouteOptions, auth_route_test, primitive_content};
use support::rest_module::rest_module_client;
use support::{LogCapture, captured, raw_http};

#[derive(Debug)]
pub struct CompanionCountingHasher {
    delegate: Argon2PasswordHasher,
    verifies: AtomicUsize,
}

impl CompanionCountingHasher {
    pub fn new() -> Result<Self, Argon2PasswordHasherError> {
        Ok(Self {
            delegate: Argon2PasswordHasher::with_params(256, 1, 1, 16, 32)?,
            verifies: AtomicUsize::new(0),
        })
    }

    pub fn verifies(&self) -> usize {
        self.verifies.load(Ordering::Relaxed)
    }
}

impl PasswordHasher for CompanionCountingHasher {
    fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
        self.delegate.hash(plain)
    }

    fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
        self.verifies.fetch_add(1, Ordering::Relaxed);
        self.delegate.verify(plain, encoded)
    }
}

pub fn login(port: u16, username: &str, password: &str, extra: &[String]) -> io::Result<String> {
    let payload = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/companion-protected-routing/login.json"
    ));
    assert_eq!(payload.lines().count(), 1);
    let payload = payload
        .trim_end_matches('\n')
        .replace("$username", username)
        .replace("$password", password);
    let host = format!("Host: 127.0.0.1:{port}");
    let length = format!("Content-Length: {}", payload.len());
    let headers: Vec<_> = [host.as_str(), "Content-Type: application/json", &length]
        .into_iter()
        .chain(extra.iter().map(String::as_str))
        .collect();
    raw_http::desktop_http(
        port,
        "POST",
        "/api/v1/login",
        Some(&headers),
        payload.as_bytes(),
        true,
    )
}

pub fn forged_headers(address: &str) -> Vec<String> {
    let template = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/companion-protected-routing/forwarding-headers.txt"
    ));
    assert_eq!(template.lines().count(), 12);
    // Keep the repeated fields in order so the wire request carries both claims.
    template
        .lines()
        .map(|line| line.replace("$address", address))
        .collect()
}

fn page_bodies() -> Result<(&'static str, &'static str), BoxError> {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/companion-protected-routing/page-bodies.md"
    ));
    assert_eq!(fixture.split("===\n").count(), 2);
    fixture
        .split_once("===\n")
        .ok_or_else(|| "missing edited page".into())
}

fn finish<T>(
    outcome: std::thread::Result<Result<T, BoxError>>,
    cleanup: Result<(), BoxError>,
) -> Result<T, BoxError> {
    match outcome {
        Ok(Ok(value)) => cleanup.map(|()| value),
        outcome => {
            if let Err(error) = cleanup {
                tracing::warn!(error = %error_chain(error.as_ref()), "closing the loopback auth fixture after failure");
            }
            match outcome {
                Ok(result) => result,
                Err(panic) => resume_unwind(panic),
            }
        }
    }
}

fn with_auth_harness(
    options: AuthRouteOptions,
    run: impl FnOnce(&AuthRouteHarness, RouteParts) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let (harness, parts) = AuthRouteHarness::new(options)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| run(&harness, parts)));
    finish(outcome, harness.close())
}

fn with_tcp(
    parts: RouteParts,
    run: impl FnOnce(u16) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let runtime = http_runtime()?;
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
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let bound = server.start(
            runtime.handle(),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            "127.0.0.1",
            EngineFailureOwner::Stop,
        )?;
        run(bound.port())
    }));
    // Finish serving before the fixture closes the databases used by blocking HTTP work.
    finish(outcome, server.stop(&mut || {}))
}

struct WireResponse<'a> {
    status: StatusCode,
    headers: &'a str,
    body: &'a str,
}

impl<'a> WireResponse<'a> {
    fn parse(wire: &'a str) -> Result<Self, BoxError> {
        let (head, body) = wire
            .split_once("\r\n\r\n")
            .ok_or("missing HTTP response head")?;
        let (status, headers) = head.split_once("\r\n").unwrap_or((head, ""));
        let status = status
            .split_ascii_whitespace()
            .nth(1)
            .ok_or("missing HTTP status")?
            .parse()?;
        Ok(Self {
            status,
            headers,
            body,
        })
    }

    fn set_cookie(&self) -> Result<&'a str, BoxError> {
        let mut cookies = self.headers.split("\r\n").filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("set-cookie")
                .then(|| value.trim_ascii())
        });
        let cookie = cookies.next().ok_or("missing Set-Cookie")?;
        if cookies.next().is_some() {
            return Err("expected one Set-Cookie header".into());
        }
        Ok(cookie)
    }
}

fn cookie_header(set_cookie: &str) -> String {
    let cookie = set_cookie
        .split_once(';')
        .map_or(set_cookie, |(pair, _)| pair);
    format!("Cookie: {cookie}")
}

fn request_status(
    port: u16,
    method: &str,
    path: &str,
    headers: impl IntoIterator<Item = String>,
    body: &str,
) -> Result<StatusCode, BoxError> {
    let mut fields = vec![
        format!("Host: 127.0.0.1:{port}"),
        format!("Content-Length: {}", body.len()),
    ];
    fields.extend(headers);
    let fields: Vec<_> = fields.iter().map(String::as_str).collect();
    let wire = raw_http::desktop_http(port, method, path, Some(&fields), body.as_bytes(), false)?;
    Ok(WireResponse::parse(&wire)?.status)
}

#[test]
fn builtin_cookies_session_csrf_generation_origins_and_bearer_precedence_use_the_existing_security_graph()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        login_password_hasher: Some(Arc::new(CompanionCountingHasher::new()?)),
        ..Default::default()
    };
    with_auth_harness(options, |harness, parts| {
        let user_id = harness.seed_user("alice", "pw", Role::Admin, false)?;
        let (seed, edit) = page_bodies()?;
        let (id, hash) = harness.seed_page("doc.md", seed)?;
        let page = format!("/api/v1/pages/{id}");
        with_tcp(parts, |port| {
            let logged = login(port, "alice", "pw", &[])?;
            let logged = WireResponse::parse(&logged)?;
            assert_eq!(logged.status, StatusCode::OK);
            let set_cookie = logged.set_cookie()?;
            // The companion supplied Secure itself. Ordinary loopback HTTP keeps the other attributes.
            for attribute in ["HttpOnly", "Path=/", "SameSite=Lax"] {
                assert!(
                    set_cookie.contains(attribute),
                    "missing cookie attribute {attribute}"
                );
            }
            let cookie = cookie_header(set_cookie);
            let csrf = primitive_content(logged.body.as_bytes(), &[], "csrf_token")?;
            let host = format!("Host: 127.0.0.1:{port}");
            let session = raw_http::desktop_http(
                port,
                "GET",
                "/api/v1/session",
                Some(&[&host, &cookie]),
                b"",
                true,
            )?;
            let session = WireResponse::parse(&session)?;
            assert_eq!(session.status, StatusCode::OK);
            assert!(session.body.contains("\"authenticated\":true"));
            assert!(session.body.contains(&user_id));
            assert_eq!(harness.session_count_for_test()?, 1);
            assert_eq!(
                request_status(port, "POST", "/api/v1/logout", [cookie.clone()], "")?,
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                request_status(
                    port,
                    "POST",
                    "/api/v1/logout",
                    [cookie.clone(), "X-CSRF-Token: wrong".into()],
                    ""
                )?,
                StatusCode::FORBIDDEN
            );

            let bearer = harness.mint_agent_token(AgentMode::Commit)?;
            let mutation = request_status(
                port,
                "PUT",
                &page,
                [
                    cookie.clone(),
                    format!("Authorization: Bearer {bearer}"),
                    format!("If-Match: \"{hash}\""),
                    "Content-Type: text/markdown".into(),
                    "Origin: https://evil.invalid".into(),
                ],
                edit,
            )?;
            assert_eq!(mutation, StatusCode::ACCEPTED);

            let other = login(port, "alice", "pw", &[])?;
            let other_cookie = cookie_header(WireResponse::parse(&other)?.set_cookie()?);
            assert_eq!(
                request_status(
                    port,
                    "POST",
                    "/api/v1/logout",
                    [other_cookie, format!("X-CSRF-Token: {csrf}")],
                    ""
                )?,
                StatusCode::FORBIDDEN
            );
            let origin = format!("http://127.0.0.1:{port}");
            for origin_header in [
                None,
                Some(format!("Origin: {origin}")),
                Some(format!("Referer: {origin}/a/b?x=1")),
            ] {
                let fresh = login(port, "alice", "pw", &[])?;
                let fresh = WireResponse::parse(&fresh)?;
                let cookie = cookie_header(fresh.set_cookie()?);
                let csrf = primitive_content(fresh.body.as_bytes(), &[], "csrf_token")?;
                let headers = [cookie, format!("X-CSRF-Token: {csrf}")]
                    .into_iter()
                    .chain(origin_header)
                    .chain(forged_headers("192.0.2.3"));
                assert_eq!(
                    request_status(port, "POST", "/api/v1/logout", headers, "")?,
                    StatusCode::NO_CONTENT
                );
            }
            let admin_headers = [cookie].into_iter().chain(forged_headers("192.0.2.3"));
            assert_eq!(
                request_status(port, "GET", "/api/v1/admin/tokens", admin_headers, "")?,
                StatusCode::OK
            );

            harness.seed_user("reader", "pw", Role::Viewer, false)?;
            let reader = login(port, "reader", "pw", &[])?;
            let reader = WireResponse::parse(&reader)?;
            assert_eq!(reader.status, StatusCode::OK);
            let cookie = cookie_header(reader.set_cookie()?);
            assert_eq!(
                request_status(port, "GET", "/api/v1/admin/tokens", [cookie.clone()], "")?,
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                request_status(port, "GET", &page, [cookie], "")?,
                StatusCode::OK
            );
            Ok(())
        })
    })
}

#[test]
fn native_source_limiter_survives_reconnects_generations_forged_headers_and_username_rotation()
-> Result<(), BoxError> {
    let hasher = Arc::new(CompanionCountingHasher::new()?);
    let options = AuthRouteOptions {
        login_password_hasher: Some(hasher.clone()),
        login_rate_limiter: Some(Arc::new(LoginRateLimiter::with_settings(
            2,
            Duration::from_secs(2),
            10_000,
        ))),
        ..Default::default()
    };
    with_auth_harness(options, |harness, parts| {
        harness.seed_user("alice", "pw", Role::Admin, false)?;
        harness.seed_user("bob", "pw", Role::Admin, false)?;
        with_tcp(parts, |port| {
            // Independent TCP connections share the socket IP even when every forwarded claim changes.
            for (username, address) in [("alice", "192.0.2.3"), ("bob", "198.51.100.8")] {
                let wire = login(port, username, "bad", &forged_headers(address))?;
                assert_eq!(WireResponse::parse(&wire)?.status, StatusCode::UNAUTHORIZED);
            }
            assert_eq!(hasher.verifies(), 2);
            let wire = login(port, "third", "bad", &forged_headers("203.0.113.9"))?;
            assert_eq!(
                WireResponse::parse(&wire)?.status,
                StatusCode::TOO_MANY_REQUESTS
            );
            assert_eq!(hasher.verifies(), 2);
            Ok(())
        })
    })
}

#[test]
fn off_content_ignores_stale_builtin_cookie_and_proxy_identity_while_tcp_spoof_cannot_issue_trusted_context()
-> Result<(), BoxError> {
    let root = tempfile::tempdir()?;
    let (seed, _) = page_bodies()?;
    let mut page_file = File::create(root.path().join("doc.md"))?;
    page_file
        .write_all(seed.as_bytes())
        .and(close_file(page_file))?;
    let (harness, parts) = RestHarness::new(
        root.path(),
        |_| Ok(()),
        TestRouteOptions {
            auth_mode: AuthMode::Off,
            ..Default::default()
        },
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let index = &harness.index;
        let snapshot = index.builder.current();
        let id = snapshot
            .pages()
            .iter()
            .find(|page| matches!(page.path.value().as_str(), "doc" | "doc.md"))
            .ok_or("missing indexed doc.md")?
            .id
            .value();
        let user = UuidV7IdProvider.next().value();
        let now = SystemClock.now();
        let hasher = Arc::new(CompanionCountingHasher::new()?);
        index.user_repository.insert(UserRow {
            id: user.clone(),
            username: "old-builtin-user".into(),
            password_hash: hasher.hash(&"pw".encode_utf16().collect::<Vec<_>>())?,
            display_name: None,
            disabled: false,
            created_at: now,
            updated_at: now,
        })?;
        index
            .role_repository
            .upsert("builtin", &user, Role::Admin, now)?;
        let cookie = format!(
            "Cookie: pb_session={}",
            index.session_service.create(&user)?.plaintext
        );
        let observed = Arc::new(Mutex::new(None));
        let observation = observed.clone();
        // Record what the installed production extractor returns to the route.
        let parts = parts.with_extract_observer(move |extraction| {
            *observation.lock().unwrap() = match extraction {
                PrincipalExtraction::Resolved(resolved) => Some(resolved.principal.clone()),
                _ => None,
            };
        });
        let page = format!("/api/v1/pages/{id}");
        with_tcp(parts, |port| {
            let spoof = [cookie.clone()]
                .into_iter()
                .chain(forged_headers("192.0.2.3"));
            assert_eq!(
                request_status(port, "GET", &page, spoof, "")?,
                StatusCode::OK
            );
            assert_eq!(observed.lock().unwrap().take(), Some(Principal::Anonymous));
            let bearer = index
                .api_tokens
                .mint("ci", AgentMode::ReadOnly, None)?
                .plaintext;
            assert_eq!(
                request_status(
                    port,
                    "GET",
                    &page,
                    [cookie, format!("Authorization: Bearer {bearer}")],
                    ""
                )?,
                StatusCode::OK
            );
            assert!(matches!(
                observed.lock().unwrap().take(),
                Some(Principal::Agent(_))
            ));
            assert_eq!(
                request_status(port, "POST", "/api/v1/login", [], "")?,
                StatusCode::NOT_FOUND
            );
            Ok(())
        })
    }));
    finish(outcome, harness.close())?;

    let options = AuthRouteOptions {
        login_password_hasher: Some(Arc::new(CompanionCountingHasher::new()?)),
        ..Default::default()
    };
    with_auth_harness(options, |_, parts| {
        with_tcp(parts, |port| {
            assert_eq!(
                request_status(
                    port,
                    "GET",
                    "/api/v1/admin/tokens",
                    forged_headers("192.0.2.3"),
                    ""
                )?,
                StatusCode::UNAUTHORIZED
            );
            Ok(())
        })
    })
}

#[test]
fn actual_protocol_refusal_and_ordinary_route_error_logs_never_disclose_the_capability()
-> Result<(), BoxError> {
    let credential = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/companion-protected-routing/invalid-bearer.txt"
    ));
    assert_eq!(credential.lines().count(), 1);
    let credential = credential.trim_end_matches('\n');
    let capture = LogCapture::new(None, None);
    tracing::subscriber::with_default(capture.clone(), || {
        let options = AuthRouteOptions {
            login_password_hasher: Some(Arc::new(CompanionCountingHasher::new()?)),
            ..Default::default()
        };
        auth_route_test(options, rest_module_client, async |client, _| {
            let response = client
                .oneshot(
                    Request::get("/api/v1/admin/tokens")
                        .header(header::AUTHORIZATION, format!("Bearer {credential}"))
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(
                response
                    .headers()
                    .values()
                    .all(|value| !decode_to_string(value.as_bytes()).contains(credential))
            );
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert!(!decode_to_string(&body).contains(credential));
            Ok(())
        })
    })?;
    // Capture both rendered messages and error source chains with the test's scoped dispatcher.
    assert!(
        captured(&capture)
            .iter()
            .all(|(message, error)| !message.contains(credential) && !error.contains(credential))
    );
    Ok(())
}
