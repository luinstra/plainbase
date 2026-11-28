//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SessionCookieExtractionTest.kt`.
//!
//! Cookies use the same extraction gate as bearers. A secure, valid cookie resolves to a human,
//! a revoked or absent cookie leaves the request anonymous, and insecure transport refuses a
//! cookie before authentication can touch its secret. A bearer takes precedence over a cookie.

use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::StoreError;
use plainbase_domain::service::Authenticated;
use plainbase_http::{
    PrincipalExtraction, PrincipalExtractionInput, Resolved, decide_principal_extraction,
};

pub const CSRF: [u8; 32] = [7; 32];

pub fn human(user_id: &str) -> Authenticated {
    Authenticated {
        principal: Human {
            issuer: "builtin".to_owned(),
            external_id: user_id.to_owned(),
        },
        csrf_token: CSRF.to_vec(),
    }
}

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn decide(
    case: &str,
    authenticate_bearer: impl FnOnce(&str) -> Result<Principal, StoreError>,
    authenticate_cookie: impl FnOnce(&str) -> Result<Option<Authenticated>, StoreError>,
) -> TestResult<PrincipalExtraction> {
    let cases = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/session-cookie-extraction/inputs.tsv"
    ));
    assert_eq!(cases.lines().skip(1).count(), 10);
    let fields: Vec<_> = cases
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(name, fields)| (name == case).then_some(fields))
        .ok_or("missing session cookie fixture case")?
        .split('\t')
        .collect();
    let &[bearer, cookie, peer, proto, cidr, builtin] = fields.as_slice() else {
        return Err("invalid session cookie fixture row".into());
    };
    let proto = (!proto.is_empty()).then_some(proto.as_bytes());
    let cidr = (!cidr.is_empty()).then(|| cidr.to_owned());
    Ok(decide_principal_extraction(
        PrincipalExtractionInput {
            bearer: (!bearer.is_empty()).then_some(bearer),
            cookie: (!cookie.is_empty()).then_some(cookie),
            remote_host: peer,
            forwarded_proto_values: proto.as_slice(),
            trusted_proxy_cidrs: cidr.as_slice(),
            builtin_auth_enabled: builtin.parse()?,
            proxy_auth_enabled: false,
            proxy_identity_values: &[],
            presented_proxy_secrets: &[],
            configured_proxy_secret: None,
        },
        authenticate_bearer,
        authenticate_cookie,
    )?)
}

fn resolved(result: PrincipalExtraction) -> Resolved {
    let PrincipalExtraction::Resolved(resolved) = result else {
        panic!("expected Resolved, got {result:?}");
    };
    resolved
}

fn anonymous(_: &str) -> Result<Principal, StoreError> {
    Ok(Principal::Anonymous)
}

fn valid_bearer(_: &str) -> Result<Principal, StoreError> {
    Ok(Principal::Agent(Agent {
        token_id: "token-id".to_owned(),
    }))
}

fn valid_cookie(_: &str) -> Result<Option<Authenticated>, StoreError> {
    Ok(Some(human("u1")))
}

fn expected_human() -> Principal {
    Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: "u1".to_owned(),
    })
}

#[test]
fn a_valid_cookie_over_loopback_resolves_to_human_with_the_sessions_csrf_token() -> TestResult {
    let resolved = resolved(decide("valid_loopback", anonymous, valid_cookie)?);
    assert_eq!(resolved.principal, expected_human());
    assert_eq!(resolved.csrf_token.as_deref(), Some(CSRF.as_slice()));
    Ok(())
}

#[test]
fn a_revoked_absent_cookie_resolves_to_anonymous() -> TestResult {
    let result = decide("revoked", anonymous, |_| Ok(None))?;
    assert_eq!(resolved(result).principal, Principal::Anonymous);
    Ok(())
}

#[test]
fn no_credential_at_all_resolves_to_anonymous_the_gate_does_not_fire() -> TestResult {
    let mut cookie_calls = 0;
    let result = decide("absent", anonymous, |_| {
        cookie_calls += 1;
        Ok(None)
    })?;
    assert_eq!(resolved(result).principal, Principal::Anonymous);
    assert_eq!(cookie_calls, 0);
    Ok(())
}

#[test]
fn a_cookie_over_a_non_secure_transport_is_refused_and_the_session_is_never_authenticated()
-> TestResult {
    let mut cookie_calls = 0;
    let result = decide("insecure", anonymous, |cookie| {
        cookie_calls += 1;
        valid_cookie(cookie)
    })?;
    assert!(matches!(
        result,
        PrincipalExtraction::InsecureTransportRefused
    ));
    // A leaky transport must be refused before the cookie can be hashed or looked up.
    assert_eq!(cookie_calls, 0);
    Ok(())
}

#[test]
fn a_cookie_over_an_allowlisted_proxy_https_context_is_honored() -> TestResult {
    let result = decide("proxy_https", anonymous, valid_cookie)?;
    assert_eq!(resolved(result).principal, expected_human());
    Ok(())
}

#[test]
fn bearer_wins_when_both_a_valid_bearer_and_a_cookie_are_present_pinned_precedence() -> TestResult {
    let mut cookie_calls = 0;
    let result = decide("bearer_wins", valid_bearer, |cookie| {
        cookie_calls += 1;
        valid_cookie(cookie)
    })?;
    assert_eq!(
        resolved(result).principal,
        Principal::Agent(Agent {
            token_id: "token-id".to_owned(),
        })
    );
    // A winning bearer makes looking up the session unnecessary.
    assert_eq!(cookie_calls, 0);
    Ok(())
}

#[test]
fn a_stray_cookie_falls_through_to_cookie_auth_when_the_bearer_does_not_resolve() -> TestResult {
    let result = decide("bearer_rejected", anonymous, valid_cookie)?;
    assert_eq!(resolved(result).principal, expected_human());
    Ok(())
}

#[test]
fn a_pb_session_cookie_is_not_resolved_to_human_when_builtin_auth_is_disabled_off_proxy_ignored_as_absent()
-> TestResult {
    let mut cookie_calls = 0;
    // A leftover cookie from a builtin run must be dropped before authentication.
    let result = decide("builtin_disabled", anonymous, |cookie| {
        cookie_calls += 1;
        valid_cookie(cookie)
    })?;
    assert_eq!(resolved(result).principal, Principal::Anonymous);
    assert_eq!(cookie_calls, 0);
    Ok(())
}

#[test]
fn the_same_cookie_is_resolved_to_human_when_builtin_auth_is_enabled_builtin() -> TestResult {
    let result = decide("builtin_enabled", anonymous, valid_cookie)?;
    assert_eq!(resolved(result).principal, expected_human());
    Ok(())
}

#[test]
fn a_bearer_still_authenticates_in_off_proxy_only_the_cookie_source_is_mode_gated_not_the_bearer()
-> TestResult {
    let result = decide("bearer_builtin_disabled", valid_bearer, valid_cookie)?;
    assert_eq!(
        resolved(result).principal,
        Principal::Agent(Agent {
            token_id: "token-id".to_owned(),
        })
    );
    Ok(())
}
