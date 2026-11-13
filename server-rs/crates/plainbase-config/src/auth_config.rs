//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/AuthConfig.kt`.

use std::fmt;

use indexmap::IndexMap;
use plainbase_domain::{kt, root::RootName};

use crate::PlainbaseConfig;

/// How requests authenticate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthMode {
    Off,
    Builtin,
    Proxy,
}

impl AuthMode {
    pub const ENTRIES: [Self; 3] = [Self::Off, Self::Builtin, Self::Proxy];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Builtin => "BUILTIN",
            Self::Proxy => "PROXY",
        }
    }

    /// Absent and blank values use OFF.
    // hazard 11: Kotlin throws; ConfigLoader.kt:437 contains it as a "<command>: <message>" line, and
    // ConfigLoader.kt:153 as INVALID_CONFIG during eligibility.
    pub fn parse(raw: Option<&str>) -> Result<Self, AuthModeError> {
        // hazard 5: Kotlin trim includes U+001C..U+001F and excludes U+0085.
        let token = kt::trim(raw.unwrap_or(""));
        if token.is_empty() {
            return Ok(Self::Off);
        }
        Self::ENTRIES
            .into_iter()
            .find(|mode| {
                // hazard 4: JDK equals(ignoreCase) also folds dotted/dotless I to ASCII I.
                // These enum names have no other non-ASCII case equivalents.
                token.chars().count() == mode.name().len()
                    && token.chars().zip(mode.name().chars()).all(|(a, b)| {
                        a.eq_ignore_ascii_case(&b)
                            || (b == 'I' && matches!(a, '\u{0130}' | '\u{0131}'))
                    })
            })
            .ok_or_else(|| AuthModeError::Unknown {
                token: token.to_owned(),
            })
    }
}

impl fmt::Display for AuthMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthModeError {
    #[error("Unknown auth.mode '{token}' - legal values: off, builtin, proxy")]
    Unknown { token: String },
}

/// Restart-only authentication configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthConfig {
    pub mode: AuthMode,
    pub trusted_proxy_cidrs: Vec<String>,
    pub insecure_http: bool,
    pub agent_direct_commit_globs: Vec<String>,
    // hazard 3: Kotlin maps retain insertion order, including per-root policies.
    pub agent_direct_commit_globs_by_root: IndexMap<RootName, Vec<String>>,
    pub proxy_secret: Option<String>,
    pub proxy_identity_header: String,
    pub mcp_allowed_hosts: Vec<String>,
    pub mcp_allowed_origins: Vec<String>,
}

impl fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthConfig")
            .field("mode", &self.mode)
            .field("trusted_proxy_cidrs", &self.trusted_proxy_cidrs)
            .field("insecure_http", &self.insecure_http)
            .field("agent_direct_commit_globs", &self.agent_direct_commit_globs)
            .field(
                "agent_direct_commit_globs_by_root",
                &self.agent_direct_commit_globs_by_root,
            )
            .field("proxy_secret", &"[REDACTED]")
            .field("proxy_identity_header", &self.proxy_identity_header)
            .field("mcp_allowed_hosts", &self.mcp_allowed_hosts)
            .field("mcp_allowed_origins", &self.mcp_allowed_origins)
            .finish_non_exhaustive()
    }
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            mode: AuthMode::Off,
            trusted_proxy_cidrs: Vec::new(),
            insecure_http: false,
            agent_direct_commit_globs: Vec::new(),
            agent_direct_commit_globs_by_root: IndexMap::new(),
            proxy_secret: None,
            proxy_identity_header: PlainbaseConfig::DEFAULT_PROXY_IDENTITY_HEADER.to_owned(),
            mcp_allowed_hosts: Vec::new(),
            mcp_allowed_origins: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_input_catalog::oracle;

    #[test]
    fn auth_mode_parsing_and_refusals_match_the_jvm_dump() {
        for (raw, expected) in oracle::rows("auth") {
            let actual = match AuthMode::parse(raw.as_deref()) {
                Ok(mode) => format!("OK:{mode}"),
                Err(error) => format!("ERR:{error}"),
            };
            assert_eq!(actual, expected, "{raw:?}");
        }
        let non_ascii_pairs = oracle::rows("case");
        assert_eq!(non_ascii_pairs.len(), 4);
        for (letter, code) in non_ascii_pairs {
            assert_eq!(letter.as_deref(), Some("I"));
            assert!(matches!(code.as_str(), "130" | "131"));
        }
        for raw in ["buİltin", "buıltın", "BUİLTİN"] {
            assert_eq!(AuthMode::parse(Some(raw)), Ok(AuthMode::Builtin));
        }
    }

    #[test]
    fn auth_defaults_and_root_policy_order_match_kotlin() {
        let mut auth = AuthConfig::default();
        assert_eq!(
            auth,
            AuthConfig {
                mode: AuthMode::Off,
                trusted_proxy_cidrs: vec![],
                insecure_http: false,
                agent_direct_commit_globs: vec![],
                agent_direct_commit_globs_by_root: IndexMap::new(),
                proxy_secret: None,
                proxy_identity_header: "X-Forwarded-User".to_owned(),
                mcp_allowed_hosts: vec![],
                mcp_allowed_origins: vec![],
            }
        );
        for name in ["zeta", "docs", "alpha"] {
            auth.agent_direct_commit_globs_by_root
                .insert(RootName::require(name).unwrap(), vec!["**".to_owned()]);
        }
        assert_eq!(
            auth.agent_direct_commit_globs_by_root
                .keys()
                .map(RootName::value)
                .collect::<Vec<_>>(),
            ["zeta", "docs", "alpha"]
        );
    }
}
