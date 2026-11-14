//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/SecureContext.kt`.

use plainbase_config::net::RemoteAddress;

/// Whether transport is trustworthy enough to carry credentials, independent of their presence.
/// Credential extraction and body-credential routes decide when to enforce this predicate.
/// Source identity must be the socket peer, never a client-supplied header.
#[must_use]
pub fn is_secure_context(
    remote_host: &str,
    forwarded_proto_values: &[String],
    trusted_proxy_cidrs: &[String],
) -> bool {
    // Reuse the canonical loopback, CIDR and repeated-proto rules, including their text handling.
    // Untrusted sources cannot spoof HTTPS, and any non-HTTPS or empty proto token fails closed.
    RemoteAddress::is_loopback_address(remote_host)
        || (RemoteAddress::is_in_any_cidr(remote_host, trusted_proxy_cidrs)
            && RemoteAddress::forwarded_proto_is_https(forwarded_proto_values))
}

#[cfg(test)]
mod tests {
    use plainbase_config::{PlainbaseConfig, TransportSecurityPolicy};
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        test: String,
        remote_host: String,
        forwarded_proto_values: Vec<String>,
        trusted_proxy_cidrs: Vec<String>,
        secure: bool,
    }

    fn cases(test: &str) -> Vec<Case> {
        let cases: Vec<Case> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-policy/secure_context.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 13);
        let selected: Vec<_> = cases.into_iter().filter(|case| case.test == test).collect();
        assert!(!selected.is_empty(), "missing cases for {test}");
        selected
    }

    fn check(test: &str) {
        for case in cases(test) {
            assert_eq!(
                is_secure_context(
                    &case.remote_host,
                    &case.forwarded_proto_values,
                    &case.trusted_proxy_cidrs
                ),
                case.secure,
                "{test}: {} {:?}",
                case.remote_host,
                case.forwarded_proto_values
            );
        }
    }

    #[test]
    fn loopback_is_secure_regardless_of_proto_headers() {
        check("loopback");
    }

    #[test]
    fn non_loopback_https_from_an_allowlisted_source_is_secure() {
        check("trusted_https");
    }

    #[test]
    fn non_loopback_https_from_a_non_allowlisted_source_is_not_secure_the_spoof_case() {
        check("spoof");
    }

    #[test]
    fn allowlisted_source_presenting_http_is_not_secure() {
        check("trusted_http");
    }

    #[test]
    fn allowlisted_source_with_a_duplicate_proto_containing_http_is_not_secure() {
        check("duplicate_proto");
    }

    #[test]
    fn allowlisted_source_with_a_trailing_blank_empty_proto_token_is_not_secure_spoofer_appended_blank()
     {
        check("blank_proto");
    }

    #[test]
    fn plain_http_with_no_proxy_config_is_not_secure() {
        check("plaintext");
    }

    #[test]
    fn wi_9_body_credential_gate_verdicts_a_routable_plaintext_peer_refuses_loopback_allowlisted_https_admit()
     {
        // Body-credential routes evaluate this before reading credentials: plaintext is refused,
        // while loopback development and HTTPS from a trusted proxy reach the handler.
        check("body_credentials");
    }

    #[test]
    fn insecure_http_permits_bind_only_it_does_not_enter_or_relax_the_secure_context_predicate() {
        let cases = cases("insecure_bind");
        assert_eq!(cases.len(), 1);
        let case = &cases[0];
        let mut config = PlainbaseConfig::new(
            "/tmp/content".into(),
            "/tmp/data".into(),
            case.remote_host.clone(),
            PlainbaseConfig::DEFAULT_PORT,
        );
        config.auth.insecure_http = true;
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
        assert_eq!(
            is_secure_context(
                &config.host,
                &case.forwarded_proto_values,
                &config.auth.trusted_proxy_cidrs
            ),
            case.secure
        );
    }
}
