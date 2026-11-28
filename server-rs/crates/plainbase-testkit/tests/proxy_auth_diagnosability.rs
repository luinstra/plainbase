//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProxyAuthDiagnosabilityTest.kt`.
//!
//! Operators need to distinguish the reasons for refusal while the client verdict stays
//! generic. Neither the identity nor the shared secret belongs in the diagnostic.

use plainbase_domain::principal::Principal;
use plainbase_domain::repository::StoreError;
use plainbase_http::{PrincipalExtraction, PrincipalExtractionInput, decide_principal_extraction};

pub mod support;
use support::rest::BoxError;
use support::{LogCapture, captured};

const SECRET: &str = "super-secret-value";
const IDENTITY: &str = "secret-subject-handle";

type DecisionCapture = (PrincipalExtraction, Vec<String>);

fn capture_decision(
    remote_host: &str,
    forwarded_proto: &[&[u8]],
    presented_secrets: &[&[u8]],
) -> Result<DecisionCapture, StoreError> {
    let capture = LogCapture::new(None, None);
    let result = tracing::subscriber::with_default(capture.clone(), || {
        decide_principal_extraction(
            PrincipalExtractionInput {
                bearer: None,
                cookie: None,
                remote_host,
                forwarded_proto_values: forwarded_proto,
                trusted_proxy_cidrs: &["10.0.0.0/8".to_owned()],
                builtin_auth_enabled: false,
                proxy_auth_enabled: true,
                proxy_identity_values: &[IDENTITY.as_bytes()],
                presented_proxy_secrets: presented_secrets,
                configured_proxy_secret: Some(SECRET),
            },
            |_| Ok(Principal::Anonymous),
            |_| Ok(None),
        )
    })?;
    let messages = captured(&capture)
        .into_iter()
        .map(|(message, _)| message)
        .collect();
    Ok((result, messages))
}

fn capture_cases() -> Result<[DecisionCapture; 3], BoxError> {
    let cases = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proxy-auth-diagnosability/decisions.tsv"
    ));
    assert_eq!(cases.lines().count(), 3);
    let captures = cases
        .lines()
        .map(|line| -> Result<DecisionCapture, BoxError> {
            let [peer, proto, secret] = line.split('\t').collect::<Vec<_>>()[..] else {
                return Err("expected peer, forwarded proto and presented secret".into());
            };
            let proto = (!proto.is_empty()).then_some(proto.as_bytes());
            Ok(capture_decision(
                peer,
                proto.as_slice(),
                &[secret.as_bytes()],
            )?)
        })
        .collect::<Result<Vec<_>, _>>()?;
    captures
        .try_into()
        .map_err(|_| "expected three captures".into())
}

#[test]
fn cidr_miss_vs_proto_mismatch_vs_secret_mismatch_are_three_distinct_log_lines_identical_client_response()
-> Result<(), BoxError> {
    let [
        (cidr_result, cidr_logs),
        (proto_result, proto_logs),
        (secret_result, secret_logs),
    ] = capture_cases()?;

    assert_eq!(cidr_result, PrincipalExtraction::InsecureTransportRefused);
    assert_eq!(proto_result, PrincipalExtraction::InsecureTransportRefused);
    let PrincipalExtraction::Resolved(resolved) = secret_result else {
        panic!("expected Resolved, got {secret_result:?}");
    };
    assert_eq!(resolved.principal, Principal::Anonymous);

    // Each decision emits its own category and none of the other categories.
    let captures = [
        ("CIDR miss", cidr_logs),
        ("proto mismatch", proto_logs),
        ("secret mismatch", secret_logs),
    ];
    for (category, messages) in &captures {
        let matches = messages.iter().filter(|message| message.contains(category));
        assert_eq!(matches.count(), 1, "{category}: {messages:?}");
        for (other, _) in &captures {
            if other != category {
                assert!(messages.iter().all(|message| !message.contains(other)));
            }
        }
    }
    Ok(())
}

#[test]
fn no_log_line_carries_the_secret_value_or_the_identity_value() -> Result<(), BoxError> {
    let captures = capture_cases()?;
    assert!(
        captures
            .into_iter()
            .flat_map(|(_, messages)| messages)
            .all(|message| !message.contains(SECRET) && !message.contains(IDENTITY))
    );
    Ok(())
}
