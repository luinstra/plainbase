//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/SessionTokenHasher.kt`.

/// Names the session scheme at wiring sites: the same raw SHA-256 as agent secrets, since both have high
/// CSPRNG entropy and a slow KDF buys nothing. The cookie-string-to-PK convention belongs to domain `HashCookie`;
/// this alias only labels the hasher composed by the minter and service through `TokenSecretHasher`.
pub type SessionTokenHasher = crate::TokenHasher;
