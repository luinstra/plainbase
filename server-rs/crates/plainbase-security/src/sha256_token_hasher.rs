//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/Sha256TokenHasher.kt`.

/// Names the raw-SHA-256 and constant-time-verify scheme at wiring and test sites without opening the adapter.
/// The port is `plainbase_domain::principal::TokenSecretHasher`.
pub type Sha256TokenHasher = crate::TokenHasher;
