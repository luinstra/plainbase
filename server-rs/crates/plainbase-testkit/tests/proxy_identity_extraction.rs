//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProxyIdentityExtractionTest.kt`.

#[path = "support/log_capture.rs"]
pub mod log_capture;

use std::collections::BTreeMap;
use std::sync::Arc;

use http::{HeaderMap, HeaderName};
use log_capture::{LogCapture, captured};
use plainbase_domain::kt::SystemClock;
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::service::ApiTokenService;
use plainbase_http::{
    PrincipalExtraction, PrincipalExtractionInput, PrincipalRequest, ProxyRejectReason, Resolved,
    Source, decide_principal_extraction, extract_principal,
};
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightApiTokenRepository};
use tracing::Level;

pub const SECRET: &str = "the-shared-secret";

#[derive(Debug)]
pub struct ProxyTransport<'a> {
    pub peer: &'a str,
    pub proto: &'a [&'a str],
    pub cidrs: &'a [&'a str],
}

impl Default for ProxyTransport<'_> {
    fn default() -> Self {
        Self {
            peer: "10.1.2.3",
            proto: &["https"],
            cidrs: &["10.0.0.0/8"],
        }
    }
}

/// The cookie source stays off. Only tests of bearer precedence supply a bearer authenticator.
pub fn decide(
    identities: &[&[u8]],
    presented_secrets: &[&[u8]],
    transport: ProxyTransport<'_>,
    bearer: Option<&str>,
    authenticate_bearer: Option<&dyn Fn(&str) -> Principal>,
) -> PrincipalExtraction {
    let proto: Vec<_> = transport
        .proto
        .iter()
        .map(|value| value.as_bytes())
        .collect();
    let cidrs: Vec<_> = transport
        .cidrs
        .iter()
        .map(|cidr| (*cidr).to_owned())
        .collect();
    decide_principal_extraction(
        PrincipalExtractionInput {
            bearer,
            cookie: None,
            remote_host: transport.peer,
            forwarded_proto_values: &proto,
            trusted_proxy_cidrs: &cidrs,
            builtin_auth_enabled: false,
            proxy_auth_enabled: true,
            proxy_identity_values: identities,
            presented_proxy_secrets: presented_secrets,
            configured_proxy_secret: Some(SECRET),
        },
        |raw| Ok(authenticate_bearer.map_or(Principal::Anonymous, |authenticate| authenticate(raw))),
        |_| Ok(None),
    )
    .unwrap()
}

fn fixture_outcome(case: &str, transport: ProxyTransport<'_>) -> PrincipalExtraction {
    let cases: BTreeMap<String, [Vec<String>; 2]> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proxy-identity/cases.json"
    )))
    .unwrap();
    assert_eq!(cases.len(), 13);
    let [identities, secrets] = cases
        .get(case)
        .unwrap_or_else(|| panic!("missing proxy identity case {case}"));
    let identities: Vec<_> = identities.iter().map(|value| value.as_bytes()).collect();
    let secrets: Vec<_> = secrets.iter().map(|value| value.as_bytes()).collect();
    decide(&identities, &secrets, transport, None, None)
}

fn resolved(outcome: PrincipalExtraction) -> Resolved {
    let PrincipalExtraction::Resolved(resolved) = outcome else {
        panic!("expected resolved principal, got {outcome:?}");
    };
    resolved
}

fn assert_anonymous(case: &str) {
    assert_eq!(
        resolved(fixture_outcome(case, ProxyTransport::default())).principal,
        Principal::Anonymous,
        "{case}"
    );
}

#[test]
fn secure_context_right_secret_a_clean_identity_human_proxy_value_source_proxy() {
    let resolved = resolved(fixture_outcome("secure", ProxyTransport::default()));
    assert_eq!(
        resolved.principal,
        Principal::Human(Human {
            issuer: "proxy".to_owned(),
            external_id: "alice@idp".to_owned(),
        })
    );
    assert_eq!(resolved.source, Some(Source::Proxy));
    // The route issues the proxy double-submit token.
    assert_eq!(resolved.csrf_token, None);
}

#[test]
fn the_identity_value_is_trimmed() {
    let resolved = resolved(fixture_outcome("trimmed", ProxyTransport::default()));
    assert_eq!(
        resolved.principal,
        Principal::Human(Human {
            issuer: "proxy".to_owned(),
            external_id: "bob".to_owned(),
        })
    );
}

#[test]
fn a_forged_identity_from_a_non_allowlisted_peer_insecure_transport_refused_gate_fails_before_secret_header()
 {
    let transport = ProxyTransport {
        peer: "203.0.113.9",
        ..ProxyTransport::default()
    };
    assert_eq!(
        fixture_outcome("outside_cidr", transport),
        PrincipalExtraction::InsecureTransportRefused
    );
}

#[test]
fn an_in_cidr_peer_without_x_forwarded_proto_https_insecure_transport_refused_gate_fails_before_secret()
 {
    let transport = ProxyTransport {
        proto: &[],
        ..ProxyTransport::default()
    };
    assert_eq!(
        fixture_outcome("missing_proto", transport),
        PrincipalExtraction::InsecureTransportRefused
    );
}

#[test]
fn a_wrong_secret_over_a_trusted_transport_resolved_anonymous_never_a_human_never_a_400() {
    assert_anonymous("wrong_secret");
}

#[test]
fn a_missing_secret_over_a_trusted_transport_resolved_anonymous_constant_time_no_early_out() {
    assert_anonymous("missing_secret");
}

#[test]
fn an_odd_length_secret_resolved_anonymous_fixed_length_digest_compare_no_length_leak() {
    assert_anonymous("odd_length_secret");
}

#[test]
fn a_duplicate_secret_header_not_authenticated_even_when_one_copy_is_correct_blocking_1() {
    assert_anonymous("duplicate_correct_secret");
    assert_anonymous("duplicate_mixed_secret");
}

#[test]
fn a_multi_value_duplicate_identity_header_with_the_right_secret_proxy_identity_rejected_multi_value()
 {
    assert_eq!(
        fixture_outcome("duplicate_identity", ProxyTransport::default()),
        PrincipalExtraction::ProxyIdentityRejected(ProxyRejectReason::MultiValue)
    );
}

#[test]
fn a_blank_identity_header_right_secret_proxy_identity_rejected_blank() {
    assert_eq!(
        fixture_outcome("blank_identity", ProxyTransport::default()),
        PrincipalExtraction::ProxyIdentityRejected(ProxyRejectReason::Blank)
    );
}

#[test]
fn a_control_char_identity_right_secret_proxy_identity_rejected_control_chars() {
    // The fixture JSON escapes the NUL to keep the file readable as text in Git.
    assert_eq!(
        fixture_outcome("control_char_identity", ProxyTransport::default()),
        PrincipalExtraction::ProxyIdentityRejected(ProxyRejectReason::ControlChars)
    );
}

#[test]
fn an_oversized_identity_right_secret_proxy_identity_rejected_oversized() {
    assert_eq!(
        fixture_outcome("oversized_identity", ProxyTransport::default()),
        PrincipalExtraction::ProxyIdentityRejected(ProxyRejectReason::Oversized)
    );
}

#[test]
fn a_256_char_identity_is_the_boundary_accepted_not_oversized() {
    let identity = "x".repeat(256);
    let outcome = decide(
        &[identity.as_bytes()],
        &[SECRET.as_bytes()],
        ProxyTransport::default(),
        None,
        None,
    );
    assert_eq!(
        resolved(outcome).principal,
        Principal::Human(Human {
            issuer: "proxy".to_owned(),
            external_id: identity,
        })
    );
}

#[test]
fn a_bearer_in_proxy_mode_still_authenticates_bearer_wins_unchanged() {
    let agent = Principal::Agent(Agent {
        token_id: "token-id".to_owned(),
    });
    let outcome = decide(
        &[b"alice"],
        &[SECRET.as_bytes()],
        ProxyTransport::default(),
        Some("pb_abc"),
        Some(&|_| agent.clone()),
    );
    assert_eq!(resolved(outcome).principal, agent);
}

#[test]
fn no_credentials_at_all_in_proxy_mode_resolved_anonymous_the_gate_does_not_fire() {
    let transport = ProxyTransport {
        peer: "203.0.113.9",
        ..ProxyTransport::default()
    };
    let outcome = decide(&[], &[], transport, None, None);
    assert_eq!(resolved(outcome).principal, Principal::Anonymous);
}

#[test]
fn secret_mismatch_info_names_the_socket_peer() {
    let [fields]: [Vec<[String; 2]>; 1] = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proxy-identity/secret-mismatch-headers.json"
    )))
    .unwrap();
    let mut headers = HeaderMap::new();
    for [name, value] in fields {
        headers.append(name.parse::<HeaderName>().unwrap(), value.parse().unwrap());
    }
    let tokens = ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        Arc::new(TokenHasher),
        Arc::new(SqlDelightApiTokenRepository::new(Arc::new(
            DatabaseFactory::create_in_memory_driver().unwrap(),
        ))),
        Arc::new(SystemClock),
    );
    let capture = LogCapture::new(Level::INFO, Some("principal_extraction"));
    let outcome = tracing::subscriber::with_default(capture.clone(), || {
        extract_principal(
            PrincipalRequest {
                headers: &headers,
                socket_peer: "10.1.2.3",
                trusted_proxy_cidrs: &["10.0.0.0/8".to_owned()],
                builtin_auth_enabled: false,
                proxy_auth_enabled: true,
                proxy_identity_header: "x-proxy-identity",
                configured_proxy_secret: Some(SECRET),
            },
            &tokens,
            None,
        )
        .unwrap()
    });
    assert_eq!(
        outcome,
        PrincipalExtraction::Resolved(Resolved::without_source(Principal::Anonymous))
    );
    assert_eq!(
        captured(&capture),
        [(
            "proxy auth: secret mismatch from 10.1.2.3 (transport trusted, secret absent/wrong/duplicate) \u{2014} not authenticated".to_owned(),
            String::new(),
        )]
    );
}
