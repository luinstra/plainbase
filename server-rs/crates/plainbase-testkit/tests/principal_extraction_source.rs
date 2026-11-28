//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/PrincipalExtractionSourceTest.kt`.
//!
//! The CSRF guard selects its mechanism by credential source. Cookie sessions must carry
//! the synchronizer token the guard needs.

use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::StoreError;
use plainbase_domain::service::Authenticated;
use plainbase_http::{
    PrincipalExtraction, PrincipalExtractionInput, Resolved, Source, decide_principal_extraction,
};

fn human(id: &str) -> Authenticated {
    Authenticated {
        principal: Human {
            issuer: "builtin".to_owned(),
            external_id: id.to_owned(),
        },
        csrf_token: vec![7; 32],
    }
}

fn resolved(
    bearer: Option<&str>,
    cookie: Option<&str>,
    authenticate_bearer: impl FnOnce(&str) -> Result<Principal, StoreError>,
    authenticate_cookie: impl FnOnce(&str) -> Result<Option<Authenticated>, StoreError>,
) -> Result<Resolved, StoreError> {
    let result = decide_principal_extraction(
        PrincipalExtractionInput {
            bearer,
            cookie,
            remote_host: "127.0.0.1",
            forwarded_proto_values: &[],
            trusted_proxy_cidrs: &[],
            builtin_auth_enabled: true,
            proxy_auth_enabled: false,
            proxy_identity_values: &[],
            presented_proxy_secrets: &[],
            configured_proxy_secret: None,
        },
        authenticate_bearer,
        authenticate_cookie,
    )?;
    let PrincipalExtraction::Resolved(resolved) = result else {
        panic!("expected Resolved, got {result:?}");
    };
    Ok(resolved)
}

#[test]
fn a_cookie_resolved_human_carries_source_cookie_and_a_non_null_csrf_token_the_enforce_csrf_invariant()
-> Result<(), StoreError> {
    let result = resolved(
        None,
        Some("cookie-value"),
        |_| Ok(Principal::Anonymous),
        |_| Ok(Some(human("u1"))),
    )?;
    assert_eq!(result.source, Some(Source::Cookie));
    assert!(result.csrf_token.is_some());
    Ok(())
}

#[test]
fn a_bearer_resolved_agent_carries_source_null_csrf_exempt() -> Result<(), StoreError> {
    let result = resolved(
        Some("pb_abc"),
        None,
        |_| {
            Ok(Principal::Agent(Agent {
                token_id: "token-id".to_owned(),
            }))
        },
        |_| Ok(None),
    )?;
    assert_eq!(result.source, None);
    Ok(())
}

#[test]
fn an_anonymous_resolution_carries_source_null() -> Result<(), StoreError> {
    let result = resolved(None, None, |_| Ok(Principal::Anonymous), |_| Ok(None))?;
    assert_eq!(result.source, None);
    Ok(())
}
