//! The failure the credential ports report when their primitive cannot run.

/// The OS random source failed, or password hashing could not allocate memory or accept its input.
/// On a request path the failure propagates as a store error or `ServiceError::Internal` (HTTP 500
/// `internal_error`, MCP `internal`, `admin: unexpected failure`). A failure while computing the dummy hash
/// prevents the login service from being constructed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    #[error("secure random source failed: {0}")]
    Random(String),
    #[error("password hashing failed: {0}")]
    PasswordHash(String),
}
