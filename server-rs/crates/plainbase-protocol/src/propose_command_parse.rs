//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/ProposeCommandParse.kt`.

use plainbase_domain::service::ProposeCommand;

use crate::ErrorCodes;

/// The shared `ProposeChangeRequest` to `ProposeCommand` validation result (the malformed-shape matrix), used by both
/// the REST route and the MCP `propose_change` tool so their transport mappings cannot drift.
// No PartialEq: ProposeCommand has none, and its byte payload is compared by identity.
#[derive(Debug, Clone)]
pub enum ProposeCommandParse {
    Ok {
        command: ProposeCommand,
    },
    /// `code` is the wire error code the caller emits: the default for every malformed shape, `invalid_root` for a root
    /// that is not a legal slug or names no registered root. Carrying it here is what keeps the vocabulary one across
    /// the three write surfaces instead of each mapping site hardcoding its own.
    Invalid {
        message: String,
        code: &'static str,
    },
}

impl ProposeCommandParse {
    /// Kotlin's `Invalid(message)`, with the default code.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid {
            message: message.into(),
            code: ErrorCodes::INVALID_PROPOSE_REQUEST,
        }
    }
}
