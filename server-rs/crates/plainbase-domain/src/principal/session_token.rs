//! Port of `server/src/main/kotlin/com/plainbase/domain/principal/SessionToken.kt`.

use super::{CredentialError, TokenSecretHasher};

// The session-cookie and CSRF value types. Pure domain: the CSPRNG mint lives in the security adapter, because reading
// randomness is I/O, exactly as the `pb_` token mint does.

/// A freshly minted session. `plaintext` is the one-time cookie value, never stored, logged or returned again.
///
/// A session has one opaque token, not an id and secret pair: the raw SHA-256 of the cookie value is the `sessions`
/// primary key, with no public id prefix. The indexed primary-key lookup is the credential match, so the session
/// path has no constant-time verify, and a missing row means no session. The CSRF token is different: its consumer
/// compares it in constant time, since that is a raw-byte equality of two known-length arrays.
///
/// Holds secret material, so it derives no `Debug`, `Clone` or `PartialEq`.
pub struct MintedSession {
    pub plaintext: String,
    /// The raw SHA-256 of the cookie value: the `sessions` primary key at rest.
    pub token_hash: [u8; 32],
    /// The per-session CSRF synchronizer, persisted and returned to the client.
    pub csrf_token: [u8; 32],
}

/// Port for minting a session token and its CSRF token from a CSPRNG. Implemented by the security adapter.
///
/// The mint is the only randomness on the session path; the hashing reuses the raw-SHA-256 [`TokenSecretHasher`].
pub trait SessionTokenMinter: Send + Sync {
    /// Mints a fresh session. The plaintext is not re-derivable from the hash.
    fn mint(&self) -> Result<MintedSession, CredentialError>;
}

/// Kotlin extension `TokenSecretHasher.hashCookie`: the one place a cookie string becomes its `sessions` key.
///
/// The raw SHA-256 is used, not a slow KDF: the session token is high-entropy from SecureRandom, so a KDF buys
/// nothing. The minter stores this hash at mint, and `SessionService.authenticate` hashes the raw cookie on read,
/// so both keys are computed identically. The function lives in the domain because the framework-free service
/// calls it.
pub trait HashCookie: TokenSecretHasher {
    /// The raw SHA-256 of the cookie's UTF-8 bytes. A `&str` is always valid UTF-8, so the Kotlin
    /// `encodeToByteArray` replacement of a lone surrogate with `?` cannot arise here.
    fn hash_cookie(&self, cookie: &str) -> [u8; 32] {
        self.hash(cookie.as_bytes())
    }
}

impl<T: TokenSecretHasher + ?Sized> HashCookie for T {}
