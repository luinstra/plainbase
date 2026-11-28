//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/DirectClientHeaderSpoofTest.kt`.
//!
//! Use the pure decision seam to control the actual socket peer independently of forwarded
//! fields. A claimed admin still needs both a trusted transport and the configured secret.

use plainbase_domain::principal::{Human, Principal};
use plainbase_domain::repository::StoreError;
use plainbase_http::{PrincipalExtraction, PrincipalExtractionInput, decide_principal_extraction};

pub const SECRET: &str = "real-secret";

pub fn decide(
    remote_host: &str,
    forwarded_proto: &[&[u8]],
    presented_secrets: &[&[u8]],
) -> Result<PrincipalExtraction, StoreError> {
    decide_principal_extraction(
        PrincipalExtractionInput {
            bearer: None,
            cookie: None,
            remote_host,
            forwarded_proto_values: forwarded_proto,
            trusted_proxy_cidrs: &["10.0.0.0/8".to_owned()],
            builtin_auth_enabled: false,
            proxy_auth_enabled: true,
            proxy_identity_values: &[b"admin"],
            presented_proxy_secrets: presented_secrets,
            configured_proxy_secret: Some(SECRET),
        },
        |_| Ok(Principal::Anonymous),
        |_| Ok(None),
    )
}

#[test]
fn a_forged_x_forwarded_user_from_a_routable_peer_with_no_secret_insecure_transport_refused_not_a_human()
-> Result<(), StoreError> {
    assert_eq!(
        decide("203.0.113.9", &[], &[])?,
        PrincipalExtraction::InsecureTransportRefused
    );
    Ok(())
}

#[test]
fn a_forged_header_from_a_routable_peer_claiming_https_but_outside_the_cidr_insecure_transport_refused()
-> Result<(), StoreError> {
    // A peer outside the allowlist cannot establish HTTPS by setting a forwarding header.
    assert_eq!(
        decide("203.0.113.9", &[b"https"], &[b"guess"])?,
        PrincipalExtraction::InsecureTransportRefused
    );
    Ok(())
}

#[test]
fn a_peer_inside_the_cidr_https_but_a_wrong_secret_resolved_anonymous_never_a_human()
-> Result<(), StoreError> {
    let result = decide("10.1.2.3", &[b"https"], &[b"guess"])?;
    let PrincipalExtraction::Resolved(resolved) = result else {
        panic!("expected Resolved, got {result:?}");
    };
    assert_eq!(resolved.principal, Principal::Anonymous);
    Ok(())
}

#[test]
fn the_only_path_to_a_proxy_human_is_in_cidr_https_the_correct_secret() -> Result<(), StoreError> {
    let result = decide("10.1.2.3", &[b"https"], &[SECRET.as_bytes()])?;
    let PrincipalExtraction::Resolved(resolved) = result else {
        panic!("expected Resolved, got {result:?}");
    };
    assert_eq!(
        resolved.principal,
        Principal::Human(Human {
            issuer: "proxy".to_owned(),
            external_id: "admin".to_owned(),
        })
    );
    Ok(())
}
