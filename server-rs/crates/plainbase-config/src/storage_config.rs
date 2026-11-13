//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/StorageConfig.kt`.

use std::fmt;

use plainbase_domain::kt;

use crate::PlainbaseConfig;

/// Shared by decoding and retained boot inspection; secrets are environment-only.
pub const MISSING_S3_CREDENTIALS_MESSAGE: &str = "PLAINBASE_S3_ACCESS_KEY_ID and PLAINBASE_S3_SECRET_ACCESS_KEY are required when storage.backend=object (secrets stay in env, never plainbase.conf)";

/// Which backend holds the authoritative content bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StorageBackend {
    Local,
    Object,
}

impl StorageBackend {
    pub const ENTRIES: [Self; 2] = [Self::Local, Self::Object];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Object => "OBJECT",
        }
    }

    /// Absent and blank values use LOCAL.
    // hazard 11: Kotlin throws; ConfigLoader.kt:437 contains it as a "<command>: <message>" line, and
    // ConfigLoader.kt:153 as INVALID_CONFIG during eligibility.
    pub fn parse(raw: Option<&str>) -> Result<Self, StorageBackendError> {
        // hazard 5: Use Kotlin's whitespace set rather than Rust's.
        let token = kt::trim(raw.unwrap_or(""));
        if token.is_empty() {
            return Ok(Self::Local);
        }
        Self::ENTRIES
            .into_iter()
            // hazard 4: LOCAL and OBJECT have only ASCII case equivalents in the JDK tables.
            .find(|backend| token.eq_ignore_ascii_case(backend.name()))
            .ok_or_else(|| StorageBackendError::Unknown {
                token: token.to_owned(),
            })
    }
}

impl fmt::Display for StorageBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageBackendError {
    #[error("Unknown storage.backend '{token}' - legal values: local, object")]
    Unknown { token: String },
}

/// Restart-only backend configuration. Secrets are supplied only by environment variables.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct StorageConfig {
    pub backend: StorageBackend,
    pub endpoint: Option<String>,
    pub bucket: Option<String>,
    pub region: String,
    pub prefix: String,
    pub path_style: bool,
    pub poll_seconds: i64,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    pub ignored_object_keys: Vec<String>,
}

impl fmt::Debug for StorageConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageConfig")
            .field("backend", &self.backend)
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("prefix", &self.prefix)
            .field("path_style", &self.path_style)
            .field("poll_seconds", &self.poll_seconds)
            .field("access_key_id", &"[REDACTED]")
            .field("secret_access_key", &"[REDACTED]")
            .field("ignored_object_keys", &self.ignored_object_keys)
            .finish_non_exhaustive()
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            backend: StorageBackend::Local,
            endpoint: None,
            bucket: None,
            region: PlainbaseConfig::DEFAULT_S3_REGION.to_owned(),
            prefix: String::new(),
            path_style: true,
            poll_seconds: PlainbaseConfig::DEFAULT_S3_POLL_SECONDS,
            access_key_id: None,
            secret_access_key: None,
            ignored_object_keys: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_input_catalog::oracle;

    #[test]
    fn backend_parsing_and_refusals_match_the_jvm_dump() {
        for (raw, expected) in oracle::rows("storage") {
            let actual = match StorageBackend::parse(raw.as_deref()) {
                Ok(backend) => format!("OK:{backend}"),
                Err(error) => format!("ERR:{error}"),
            };
            assert_eq!(actual, expected, "{raw:?}");
        }
    }

    #[test]
    fn storage_defaults_match_kotlin() {
        assert_eq!(
            StorageConfig::default(),
            StorageConfig {
                backend: StorageBackend::Local,
                endpoint: None,
                bucket: None,
                region: "auto".to_owned(),
                prefix: String::new(),
                path_style: true,
                poll_seconds: 60,
                access_key_id: None,
                secret_access_key: None,
                ignored_object_keys: vec![],
            }
        );
        assert_eq!(
            MISSING_S3_CREDENTIALS_MESSAGE,
            concat!(
                "PLAINBASE_S3_ACCESS_KEY_ID and PLAINBASE_S3_SECRET_ACCESS_KEY are required when storage.backend=object ",
                "(secrets stay in env, never plainbase.conf)"
            )
        );
    }
}
