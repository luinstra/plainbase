//! The agent-token name for the shared raw SHA-256 token hasher.

/// Names the raw-SHA-256 and constant-time-verify scheme at wiring and test sites without opening the adapter.
/// The port is `plainbase_domain::principal::TokenSecretHasher`.
pub type Sha256TokenHasher = crate::TokenHasher;
