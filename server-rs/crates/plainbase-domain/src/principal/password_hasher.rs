//! Port of `server/src/main/kotlin/com/plainbase/domain/principal/PasswordHasher.kt`.

use super::CredentialError;

/// Port for password hashing. Implemented by the security adapter (Argon2 PHC strings).
pub trait PasswordHasher: Send + Sync {
    /// Hashes `plain` and returns a self-describing encoded string (PHC format).
    ///
    /// `plain` is a `CharArray` in Kotlin, which holds UTF-16 code units. A unit can be a lone surrogate, which a
    /// Rust `char` cannot hold, so the port takes units. The caller owns the buffer and clears it.
    fn hash(&self, plain: &[u16]) -> Result<String, CredentialError>;

    /// Verifies `plain` against a previously [`hash`](Self::hash)-produced encoded string. An `Err` means the hasher
    /// could not run; it never stands for a wrong password.
    fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError>;
}
