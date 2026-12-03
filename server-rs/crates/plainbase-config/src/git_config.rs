//! Content history settings and the default commit identity.

use crate::PlainbaseConfig;

/// None preserves automatic repository detection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GitConfig {
    pub enabled: Option<bool>,
    pub author_name: String,
    pub author_email: String,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            author_name: PlainbaseConfig::DEFAULT_GIT_AUTHOR_NAME.to_owned(),
            author_email: PlainbaseConfig::DEFAULT_GIT_AUTHOR_EMAIL.to_owned(),
        }
    }
}
