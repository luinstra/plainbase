//! Control the peer and forwarding inputs at the decision seam, then use a loopback request
//! to exercise the real header accessor with the same SQLite, SHA-256 and OS-randomness path.

use std::net::IpAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Extension, State};
use axum::routing::get;
use http::{HeaderMap, Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::compat::{SystemClock, decode_to_string};
use plainbase_domain::principal::Principal;
use plainbase_domain::repository::{AgentMode, StoreError};
use plainbase_domain::service::ApiTokenService;
use plainbase_http::{
    Admitted, Blocking, PrincipalExtraction, PrincipalExtractionInput, PrincipalRequest,
    decide_principal_extraction, extract_principal,
};
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::app_db::{DatabaseFactory, SqliteApiTokenRepository};
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, TestRouteOptions, rest_client, rest_test};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

fn with_service(
    test: impl FnOnce(ApiTokenService) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    let service = ApiTokenService::new(
        Arc::new(ApiTokenMinter::with_hasher(TokenHasher)),
        Arc::new(TokenHasher),
        Arc::new(SqliteApiTokenRepository::new(db.clone())),
        Arc::new(SystemClock),
    );
    let outcome = catch_unwind(AssertUnwindSafe(|| test(service)));
    // Close even after a failed assertion, while keeping the test failure primary.
    finish_rest_fixture(outcome, [db.close().map_err(Into::into)])
}

fn resolved_principal(result: PrincipalExtraction) -> Principal {
    let PrincipalExtraction::Resolved(resolved) = result else {
        panic!("expected Resolved, got {result:?}");
    };
    resolved.principal
}

fn agent_id(principal: Principal) -> String {
    let Principal::Agent(agent) = principal else {
        panic!("expected Agent, got {principal:?}");
    };
    agent.token_id
}

fn decide_bearer(
    bearer: Option<&str>,
    remote_host: &str,
    forwarded_proto_values: &[&[u8]],
    trusted_proxy_cidrs: &[String],
    authenticate: impl FnOnce(&str) -> Result<Principal, StoreError>,
) -> Result<PrincipalExtraction, StoreError> {
    decide_principal_extraction(
        PrincipalExtractionInput {
            bearer,
            cookie: None,
            remote_host,
            forwarded_proto_values,
            trusted_proxy_cidrs,
            builtin_auth_enabled: true,
            proxy_auth_enabled: false,
            proxy_identity_values: &[],
            presented_proxy_secrets: &[],
            configured_proxy_secret: None,
        },
        authenticate,
        |_| Ok(None),
    )
}

#[test]
fn a_valid_bearer_over_loopback_resolves_to_agent_with_the_bound_id() -> Result<(), BoxError> {
    with_service(|service| {
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        let result = decide_bearer(Some(&minted.plaintext), "127.0.0.1", &[], &[], |raw| {
            service.authenticate(raw)
        })?;
        assert_eq!(agent_id(resolved_principal(result)), minted.id);
        Ok(())
    })
}

#[test]
fn a_wrong_secret_bearer_over_loopback_resolves_to_anonymous() -> Result<(), BoxError> {
    with_service(|service| {
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        // Minted tokens are ASCII, so two bytes are exactly the last two character units.
        let mut wrong = minted.plaintext;
        let suffix = if wrong.ends_with('A') { "BB" } else { "AA" };
        wrong.truncate(wrong.len() - 2);
        wrong.push_str(suffix);
        let result = decide_bearer(Some(&wrong), "127.0.0.1", &[], &[], |raw| {
            service.authenticate(raw)
        })?;
        assert_eq!(resolved_principal(result), Principal::Anonymous);
        Ok(())
    })
}

#[test]
fn no_bearer_resolves_to_anonymous_the_gate_does_not_fire() -> Result<(), BoxError> {
    let mut calls = 0;
    let result = decide_bearer(None, "203.0.113.7", &[], &[], |_| {
        calls += 1;
        Ok(Principal::Anonymous)
    })?;
    assert_eq!(resolved_principal(result), Principal::Anonymous);
    assert_eq!(
        calls, 0,
        "authenticate must not be called with no credential"
    );
    Ok(())
}

#[test]
fn a_non_pb_bearer_resolves_to_anonymous_not_misparsed() -> Result<(), BoxError> {
    let mut calls = 0;
    let result = decide_bearer(Some("abc"), "127.0.0.1", &[], &[], |_| {
        calls += 1;
        Ok(Principal::Anonymous)
    })?;
    assert_eq!(resolved_principal(result), Principal::Anonymous);
    assert_eq!(calls, 0, "a non-pb_ bearer is never authenticated");
    Ok(())
}

#[test]
fn a_pb_bearer_over_a_non_secure_transport_is_refused_and_the_secret_is_never_touched()
-> Result<(), BoxError> {
    let bearer = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/bearer-extraction/insecure-bearer.txt"
    ));
    let mut lines = bearer.lines();
    let bearer = lines.next().ok_or("missing insecure bearer fixture")?;
    assert_eq!(lines.count(), 0);

    let mut calls = 0;
    let result = decide_bearer(Some(bearer), "203.0.113.7", &[], &[], |_| {
        calls += 1;
        Ok(Principal::Anonymous)
    })?;
    assert!(
        matches!(result, PrincipalExtraction::InsecureTransportRefused),
        "expected refusal, got {result:?}"
    );
    assert_eq!(
        calls, 0,
        "authenticate must not be called over a leaky transport"
    );
    Ok(())
}

#[test]
fn a_pb_bearer_over_an_allowlisted_proxy_https_context_is_honored() -> Result<(), BoxError> {
    with_service(|service| {
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        let result = decide_bearer(
            Some(&minted.plaintext),
            "10.1.2.3",
            &[b"https"],
            &["10.0.0.0/8".to_owned()],
            |raw| service.authenticate(raw),
        )?;
        assert_eq!(agent_id(resolved_principal(result)), minted.id);
        Ok(())
    })
}

async fn whoami(
    State(tokens): State<Blocking<ApiTokenService>>,
    Extension(admitted): Extension<Admitted>,
    Extension(peer): Extension<IpAddr>,
    headers: HeaderMap,
) -> Result<String, (StatusCode, String)> {
    let result = tokens
        .run(&admitted, move |tokens| {
            extract_principal(
                PrincipalRequest {
                    headers: &headers,
                    socket_peer: &peer.to_string(),
                    trusted_proxy_cidrs: &[],
                    builtin_auth_enabled: true,
                    proxy_auth_enabled: false,
                    proxy_identity_header: "X-Forwarded-User",
                    configured_proxy_secret: None,
                },
                tokens,
                None,
            )
        })
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(match result {
        PrincipalExtraction::Resolved(resolved) => match resolved.principal {
            Principal::Agent(agent) => agent.token_id,
            _ => "anonymous".to_owned(),
        },
        PrincipalExtraction::InsecureTransportRefused => "refused".to_owned(),
        PrincipalExtraction::ProxyIdentityRejected(_) => "proxy-rejected".to_owned(),
    })
}

#[test]
fn the_http_extractor_resolves_a_minted_bearer_over_loopback() -> Result<(), BoxError> {
    with_service(|service| {
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        let app = rest_client(
            Router::new()
                .route("/whoami", get(whoami))
                .with_state(Blocking::new(service)),
        )?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let response = app
                    .oneshot(
                        Request::get("/whoami")
                            .header(
                                header::AUTHORIZATION,
                                format!("Bearer {}", minted.plaintext),
                            )
                            .body(Body::empty())?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::OK);
                let body = to_bytes(response.into_body(), usize::MAX).await?;
                assert_eq!(decode_to_string(&body), minted.id);
                Ok(())
            })
    })
}

#[test]
fn public_tree_ignores_a_valid_bearer_without_marking_it_used() -> Result<(), BoxError> {
    let content = tempfile::tempdir()?;
    rest_test(
        content.path(),
        |_| Ok(()),
        TestRouteOptions {
            public: true,
            auth_mode: AuthMode::Off,
            ..TestRouteOptions::default()
        },
        rest_module_client,
        async |router, harness| {
            let tokens = ApiTokenService::new(
                Arc::new(ApiTokenMinter::default()),
                Arc::new(TokenHasher),
                harness.index.api_token_repository.clone(),
                harness.index.token_clock.clone(),
            );
            let minted = tokens.mint("ci-bot", AgentMode::ReadOnly, None)?;
            let request = Request::get("/api/v1/tree")
                .header(header::HOST, "localhost")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", minted.plaintext),
                )
                .body(Body::empty())?;
            let response = router.oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let token = tokens
                .list()?
                .into_iter()
                .find(|token| token.id == minted.id)
                .expect("minted token is listed");
            assert_eq!(token.last_used_at, None);
            Ok(())
        },
    )
}
