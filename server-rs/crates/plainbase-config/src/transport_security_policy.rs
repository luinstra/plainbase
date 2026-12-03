//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/TransportSecurityPolicy.kt`.

use indexmap::IndexSet;
use plainbase_domain::compat;

use crate::{AuthMode, PlainbaseConfig, net::RemoteAddress};

/// Pure bind, cookie, and MCP transport values shared by configuration and HTTP assembly.
#[derive(Debug, Clone, Copy)]
pub struct TransportSecurityPolicy;

impl TransportSecurityPolicy {
    pub fn derive(config: &PlainbaseConfig) -> TransportSecurityValues {
        let non_loopback_bind = RemoteAddress::is_non_loopback_bind(&config.host);
        let bind_refusal = if config.auth.mode == AuthMode::Proxy
            && (config.auth.trusted_proxy_cidrs.is_empty()
                // JVM whitespace includes the ASCII separators but excludes U+0085.
                || config.auth.proxy_secret.as_deref().is_none_or(compat::is_blank))
        {
            // Proxy completeness must precede loopback and insecure admission.
            Some("auth.mode=proxy requires both a trusted-proxy allowlist and a shared secret. Remedies: set PLAINBASE_TRUSTED_PROXY to the proxy's /32; set PLAINBASE_PROXY_SECRET to a shared value the proxy stamps.".to_owned())
        } else if !non_loopback_bind
            || !config.auth.trusted_proxy_cidrs.is_empty()
            || config.auth.insecure_http
        {
            None
        } else {
            Some(format!(
                "binds {} with auth.mode={} but no TLS/trusted-proxy and no insecure override. Remedies: (1) front with a TLS proxy and set PLAINBASE_TRUSTED_PROXY CIDRs; (2) bind loopback (PLAINBASE_HOST=127.0.0.1) behind the proxy; (3) set PLAINBASE_INSECURE_HTTP=1 to knowingly serve plaintext.",
                config.host,
                config.auth.mode.name().to_ascii_lowercase(),
            ))
        };
        let effective_mcp_hosts = if config.auth.mcp_allowed_hosts.is_empty() {
            // Default lists deduplicate in insertion order; explicit overrides keep duplicates.
            [config.host.as_str(), "127.0.0.1", "localhost"]
                .into_iter()
                .collect::<IndexSet<_>>()
                .into_iter()
                .map(str::to_owned)
                .collect()
        } else {
            config.auth.mcp_allowed_hosts.clone()
        };
        let effective_mcp_origins = if config.auth.mcp_allowed_origins.is_empty() {
            [
                format!("http://{}:{}", config.host, config.port),
                format!("https://{}:{}", config.host, config.port),
                format!("http://127.0.0.1:{}", config.port),
                format!("http://localhost:{}", config.port),
            ]
            .into_iter()
            .collect::<IndexSet<_>>()
            .into_iter()
            .collect()
        } else {
            config.auth.mcp_allowed_origins.clone()
        };
        TransportSecurityValues {
            bind_refusal,
            non_loopback_bind,
            // The insecure bind override never relaxes cookie security.
            secure_cookie: non_loopback_bind || !config.auth.trusted_proxy_cidrs.is_empty(),
            effective_mcp_hosts,
            effective_mcp_origins,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TransportSecurityValues {
    pub bind_refusal: Option<String>,
    pub non_loopback_bind: bool,
    pub secure_cookie: bool,
    pub effective_mcp_hosts: Vec<String>,
    pub effective_mcp_origins: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AuthConfig;

    const UNPROTECTED_BIND_REFUSAL: &str = concat!(
        "binds 0.0.0.0 with auth.mode=builtin but no TLS/trusted-proxy and no insecure override. ",
        "Remedies: (1) front with a TLS proxy and set PLAINBASE_TRUSTED_PROXY CIDRs; ",
        "(2) bind loopback (PLAINBASE_HOST=127.0.0.1) behind the proxy; ",
        "(3) set PLAINBASE_INSECURE_HTTP=1 to knowingly serve plaintext."
    );
    const INCOMPLETE_PROXY_REFUSAL: &str = concat!(
        "auth.mode=proxy requires both a trusted-proxy allowlist and a shared secret. ",
        "Remedies: set PLAINBASE_TRUSTED_PROXY to the proxy's /32; set PLAINBASE_PROXY_SECRET to a shared value the proxy stamps."
    );

    fn config(host: &str, auth: AuthConfig) -> PlainbaseConfig {
        let mut config = PlainbaseConfig::new(
            "/tmp/content".into(),
            "/tmp/data".into(),
            host.to_owned(),
            PlainbaseConfig::DEFAULT_PORT,
        );
        config.auth = auth;
        config
    }

    #[test]
    fn non_loopback_bind_builtin_no_proxy_override_refuses_naming_all_three_remedies() {
        let config = config(
            "0.0.0.0",
            AuthConfig {
                mode: AuthMode::Builtin,
                ..AuthConfig::default()
            },
        );
        let message = TransportSecurityPolicy::derive(&config).bind_refusal;
        assert_eq!(message.as_deref(), Some(UNPROTECTED_BIND_REFUSAL));
    }

    #[test]
    fn loopback_bind_builtin_is_allowed() {
        let config = config(
            "127.0.0.1",
            AuthConfig {
                mode: AuthMode::Builtin,
                ..AuthConfig::default()
            },
        );
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
    }

    #[test]
    fn non_loopback_bind_builtin_trusted_proxy_cidrs_is_allowed() {
        let config = config(
            "0.0.0.0",
            AuthConfig {
                mode: AuthMode::Builtin,
                trusted_proxy_cidrs: vec!["10.0.0.0/8".to_owned()],
                ..AuthConfig::default()
            },
        );
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
    }

    #[test]
    fn non_loopback_bind_builtin_insecure_override_is_allowed() {
        let config = config(
            "0.0.0.0",
            AuthConfig {
                mode: AuthMode::Builtin,
                insecure_http: true,
                ..AuthConfig::default()
            },
        );
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
    }

    #[test]
    fn non_loopback_bind_auth_off_no_override_refuses_off_is_not_exempt_it_is_the_most_dangerous_mode()
     {
        let config = config(
            "0.0.0.0",
            AuthConfig {
                mode: AuthMode::Off,
                ..AuthConfig::default()
            },
        );
        let message = TransportSecurityPolicy::derive(&config)
            .bind_refusal
            .unwrap();
        assert!(message.contains("PLAINBASE_INSECURE_HTTP"));
    }

    #[test]
    fn non_loopback_bind_auth_off_insecure_override_is_allowed_explicit_knowing_plaintext() {
        let config = config(
            "0.0.0.0",
            AuthConfig {
                mode: AuthMode::Off,
                insecure_http: true,
                ..AuthConfig::default()
            },
        );
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
    }

    #[test]
    fn loopback_bind_auth_off_is_allowed_the_open_dev_surface_is_preserved() {
        let config = config(
            "127.0.0.1",
            AuthConfig {
                mode: AuthMode::Off,
                ..AuthConfig::default()
            },
        );
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
    }

    #[test]
    fn proxy_mode_non_loopback_no_cidrs_still_refuses_proxy_declared_but_not_allowlisted() {
        let config = config(
            "0.0.0.0",
            AuthConfig {
                mode: AuthMode::Proxy,
                ..AuthConfig::default()
            },
        );
        assert!(
            TransportSecurityPolicy::derive(&config)
                .bind_refusal
                .is_some()
        );
    }

    #[test]
    fn proxy_mode_empty_trusted_proxy_cidrs_refuses_before_insecure_override_with_exact_refusal() {
        let config = config(
            "127.0.0.1",
            AuthConfig {
                mode: AuthMode::Proxy,
                proxy_secret: Some("fixture-proxy-secret".to_owned()),
                insecure_http: true,
                ..AuthConfig::default()
            },
        );
        let message = TransportSecurityPolicy::derive(&config)
            .bind_refusal
            .unwrap();
        assert_eq!(message, INCOMPLETE_PROXY_REFUSAL);
        assert!(!message.contains("fixture-proxy-secret"));
    }

    #[test]
    fn proxy_mode_cidrs_but_a_blank_absent_secret_even_loopback_refuse() {
        let mut config = config(
            "127.0.0.1",
            AuthConfig {
                mode: AuthMode::Proxy,
                trusted_proxy_cidrs: vec!["10.0.0.0/8".to_owned()],
                ..AuthConfig::default()
            },
        );
        assert!(
            TransportSecurityPolicy::derive(&config)
                .bind_refusal
                .is_some()
        );
        config.auth.proxy_secret = Some("  ".to_owned());
        assert!(
            TransportSecurityPolicy::derive(&config)
                .bind_refusal
                .is_some()
        );
    }

    #[test]
    fn proxy_mode_cidrs_a_secret_null_boot_permitted() {
        let config = config(
            "127.0.0.1",
            AuthConfig {
                mode: AuthMode::Proxy,
                trusted_proxy_cidrs: vec!["10.0.0.0/8".to_owned()],
                proxy_secret: Some("fixture-proxy-secret".to_owned()),
                ..AuthConfig::default()
            },
        );
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
    }

    #[test]
    fn secure_cookie_loopback_no_proxy_false_dev_http_localhost_login_works() {
        let config = config(
            "127.0.0.1",
            AuthConfig {
                mode: AuthMode::Builtin,
                ..AuthConfig::default()
            },
        );
        assert!(!TransportSecurityPolicy::derive(&config).secure_cookie);
    }

    #[test]
    fn secure_cookie_loopback_trusted_proxy_true_canonical_prod_loopback_behind_a_tls_proxy() {
        let config = config(
            "127.0.0.1",
            AuthConfig {
                mode: AuthMode::Builtin,
                trusted_proxy_cidrs: vec!["10.0.0.0/8".to_owned()],
                ..AuthConfig::default()
            },
        );
        assert!(TransportSecurityPolicy::derive(&config).secure_cookie);
    }

    #[test]
    fn non_loopback_insecure_override_permits_bind_but_keeps_secure_cookie_true() {
        let config = config(
            "0.0.0.0",
            AuthConfig {
                mode: AuthMode::Builtin,
                insecure_http: true,
                ..AuthConfig::default()
            },
        );
        assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
        assert!(TransportSecurityPolicy::derive(&config).secure_cookie);
    }

    #[test]
    fn transport_security_policy_has_no_effectful_operations() {
        let production = include_str!("transport_security_policy.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for forbidden in [
            "std::fs",
            "std::net",
            "std::env",
            "tracing",
            "ToSocketAddrs",
        ] {
            assert!(
                !production.contains(forbidden),
                "forbidden operation: {forbidden}"
            );
        }
    }

    fn cases() -> Vec<(PlainbaseConfig, TransportSecurityValues)> {
        fn decode(hex: &str) -> String {
            let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
            assert!(remainder.is_empty());
            String::from_utf8(
                pairs
                    .iter()
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                    .collect(),
            )
            .unwrap()
        }
        fn list(hex: &str) -> Vec<String> {
            let value = decode(hex);
            if value.is_empty() {
                Vec::new()
            } else {
                value.split('|').map(str::to_owned).collect()
            }
        }
        let cases: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/transport/jvm.tsv"
        ))
        .split_terminator('\n')
        .map(|line| {
            let cells: Vec<_> = line.split('\t').collect();
            assert_eq!(cells.len(), 13);
            let mut config = PlainbaseConfig::new(
                "/tmp/content".into(),
                "/tmp/data".into(),
                decode(cells[0]),
                cells[1].parse().unwrap(),
            );
            config.auth.mode = AuthMode::parse(Some(cells[2])).unwrap();
            config.auth.trusted_proxy_cidrs = list(cells[3]);
            config.auth.proxy_secret = (cells[4] != "-").then(|| decode(cells[4]));
            config.auth.insecure_http = cells[5].parse().unwrap();
            config.auth.mcp_allowed_hosts = list(cells[6]);
            config.auth.mcp_allowed_origins = list(cells[7]);
            let expected = TransportSecurityValues {
                bind_refusal: (cells[8] != "-").then(|| decode(cells[8])),
                non_loopback_bind: cells[9].parse().unwrap(),
                secure_cookie: cells[10].parse().unwrap(),
                effective_mcp_hosts: list(cells[11]),
                effective_mcp_origins: list(cells[12]),
            };
            (config, expected)
        })
        .collect();
        assert_eq!(cases.len(), 26);
        cases
    }

    #[test]
    fn derive_matches_the_jvm_for_bind_refusals_cookies_and_mcp_lists() {
        for (config, expected) in cases() {
            assert_eq!(
                TransportSecurityPolicy::derive(&config),
                expected,
                "{config:?}"
            );
        }
    }

    #[test]
    fn mcp_defaults_preserve_host_and_origin_order_for_loopback_and_routable_binds() {
        let cases = cases();
        for index in [0, 2, 1] {
            let (config, expected) = &cases[index];
            let actual = TransportSecurityPolicy::derive(config);
            assert_eq!(actual.effective_mcp_hosts, expected.effective_mcp_hosts);
            assert_eq!(actual.effective_mcp_origins, expected.effective_mcp_origins);
        }
    }

    #[test]
    fn directly_constructed_mcp_overrides_preserve_order_and_duplicates() {
        let cases = cases();
        let (config, expected) = &cases[23];
        assert_eq!(config.auth.mcp_allowed_hosts.len(), 3);
        assert_eq!(config.auth.mcp_allowed_origins.len(), 3);
        let actual = TransportSecurityPolicy::derive(config);
        assert_eq!(actual.effective_mcp_hosts, expected.effective_mcp_hosts);
        assert_eq!(actual.effective_mcp_origins, expected.effective_mcp_origins);
    }
}
