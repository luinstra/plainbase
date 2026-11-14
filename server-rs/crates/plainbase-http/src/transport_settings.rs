//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/TransportSettings.kt`.

use plainbase_config::{PlainbaseConfig, TransportSecurityPolicy};

/// Pure route-facing transport values derived from normalized production configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportSettings {
    pub max_write_body_bytes: i64,
    pub max_asset_bytes: i64,
    pub mcp_allowed_hosts: Vec<String>,
    pub mcp_allowed_origins: Vec<String>,
    pub secure_cookie: bool,
}

pub fn transport_settings(config: &PlainbaseConfig) -> TransportSettings {
    let policy = TransportSecurityPolicy::derive(config);
    TransportSettings {
        max_write_body_bytes: config.max_write_body_bytes,
        max_asset_bytes: config.max_asset_bytes,
        // Move the derived lists intact: defaults retain order and explicit lists retain duplicates.
        mcp_allowed_hosts: policy.effective_mcp_hosts,
        mcp_allowed_origins: policy.effective_mcp_origins,
        secure_cookie: policy.secure_cookie,
    }
}

#[cfg(test)]
mod tests {
    use plainbase_config::AuthConfig;
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        host: String,
        port: i32,
        max_write_body_bytes: i64,
        max_asset_bytes: i64,
        trusted_proxy_cidrs: Vec<String>,
        mcp_allowed_hosts: Vec<String>,
        mcp_allowed_origins: Vec<String>,
        expected_hosts: Vec<String>,
        expected_origins: Vec<String>,
        secure_cookie: bool,
    }

    fn check(name: &str) {
        let cases: Vec<Case> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-policy/transport_settings.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 2);
        let case = cases.into_iter().find(|case| case.name == name).unwrap();
        let mut config = PlainbaseConfig::new(
            "/tmp/content".into(),
            "/tmp/data".into(),
            case.host,
            case.port,
        );
        config.max_write_body_bytes = case.max_write_body_bytes;
        config.max_asset_bytes = case.max_asset_bytes;
        config.auth = AuthConfig {
            trusted_proxy_cidrs: case.trusted_proxy_cidrs,
            mcp_allowed_hosts: case.mcp_allowed_hosts,
            mcp_allowed_origins: case.mcp_allowed_origins,
            ..AuthConfig::default()
        };
        let settings = transport_settings(&config);
        assert_eq!(settings.max_write_body_bytes, case.max_write_body_bytes);
        assert_eq!(settings.max_asset_bytes, case.max_asset_bytes);
        assert_eq!(settings.mcp_allowed_hosts, case.expected_hosts);
        assert_eq!(settings.mcp_allowed_origins, case.expected_origins);
        assert_eq!(settings.secure_cookie, case.secure_cookie);
    }

    #[test]
    fn transport_settings_projects_concrete_defaults_for_a_loopback_config() {
        check("loopback");
    }

    #[test]
    fn transport_settings_projects_explicit_mcp_values_and_secure_cookie_for_a_routable_config() {
        check("routable");
    }
}
