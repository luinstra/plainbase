//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/TokenAntiEnumerationTest.kt`.
//!
//! Compare status and raw response bytes so neither response reveals whether the token ID exists.
//! Count calls to the real verifier to prove that both paths compare once without a timing test.

use std::net::IpAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Extension, State};
use axum::response::Response;
use axum::routing::get;
use http::{HeaderMap, Request, StatusCode, header};
use plainbase_domain::kt::SystemClock;
use plainbase_domain::principal::{Principal, TokenSecretHasher};
use plainbase_domain::repository::AgentMode;
use plainbase_domain::service::ApiTokenService;
use plainbase_http::{
    Admitted, Blocking, PrincipalExtraction, PrincipalRequest, extract_principal,
};
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightApiTokenRepository};
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, rest_client};
use support::rest_multiroot::finish_rest_fixture;

const TOKEN_PARTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/token-anti-enumeration/token-parts.txt"
));

#[derive(Debug, Default)]
struct CountingHasher {
    delegate: TokenHasher,
    verifies: AtomicUsize,
}

impl TokenSecretHasher for CountingHasher {
    fn hash(&self, secret: &[u8]) -> [u8; 32] {
        self.delegate.hash(secret)
    }

    fn verify(&self, secret: &[u8], stored_hash: Option<&[u8]>) -> bool {
        self.verifies.fetch_add(1, Ordering::SeqCst);
        self.delegate.verify(secret, stored_hash)
    }
}

// The fixture route maps both anonymous extraction outcomes to one response.
async fn whoami(
    State(tokens): State<Blocking<ApiTokenService>>,
    Extension(admitted): Extension<Admitted>,
    Extension(peer): Extension<IpAddr>,
    headers: HeaderMap,
) -> Result<(StatusCode, &'static str), StatusCode> {
    let extracted = tokens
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
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(match extracted {
        PrincipalExtraction::Resolved(resolved) => match resolved.principal {
            Principal::Agent(_) => (StatusCode::OK, "ok"),
            _ => (StatusCode::UNAUTHORIZED, "unauthorized"),
        },
        PrincipalExtraction::InsecureTransportRefused => (StatusCode::UPGRADE_REQUIRED, "insecure"),
        PrincipalExtraction::ProxyIdentityRejected(_) => {
            (StatusCode::BAD_REQUEST, "proxy-rejected")
        }
    })
}

async fn assert_content_equals(a: Response, b: Response) -> Result<(), axum::Error> {
    let a = to_bytes(a.into_body(), usize::MAX).await?;
    let b = to_bytes(b.into_body(), usize::MAX).await?;
    assert_eq!(a, b, "responses differ in body bytes");
    Ok(())
}

#[test]
fn unknown_id_and_wrong_secret_are_http_indistinguishable_and_both_run_the_compare_once()
-> Result<(), BoxError> {
    let [unknown_id, valid_secret]: [&str; 2] = TOKEN_PARTS
        .lines()
        .collect::<Vec<_>>()
        .try_into()
        .expect("one unknown ID and one well-formed secret");
    let db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let counting = Arc::new(CountingHasher::default());
        let service = ApiTokenService::new(
            Arc::new(ApiTokenMinter::with_hasher(TokenHasher)),
            counting.clone(),
            Arc::new(SqlDelightApiTokenRepository::new(db.clone())),
            Arc::new(SystemClock),
        );
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        counting.verifies.store(0, Ordering::SeqCst);

        let client = rest_client(
            Router::new()
                .route("/whoami", get(whoami))
                .with_state(Blocking::new(service)),
        )?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                // A valid-shaped ID and secret let both requests reach the verifier.
                let request = |id| {
                    Request::get("/whoami")
                        .header(
                            header::AUTHORIZATION,
                            format!("Bearer pb_{id}_{valid_secret}"),
                        )
                        .body(Body::empty())
                };
                let unknown = client.clone().oneshot(request(unknown_id)?).await?;
                let after_unknown = counting.verifies.load(Ordering::SeqCst);
                let wrong = client.oneshot(request(&minted.id)?).await?;

                assert_eq!(unknown.status(), wrong.status());
                assert_content_equals(unknown, wrong).await?;
                assert_eq!(
                    after_unknown, 1,
                    "unknown-id path must run the compare once"
                );
                assert_eq!(
                    counting.verifies.load(Ordering::SeqCst),
                    2,
                    "wrong-secret path must also run the compare once"
                );
                Ok(())
            })
    }));
    // Close the database even if a response assertion fails, keeping the failure primary.
    finish_rest_fixture(outcome, [db.close().map_err(Into::into)])
}
