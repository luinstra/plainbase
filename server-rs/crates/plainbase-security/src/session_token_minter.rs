//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/SessionTokenMinter.kt`.

use std::sync::Arc;

use plainbase_domain::principal::{
    HashCookie, MintedSession, SessionTokenMinter as SessionMinterPort, encode_token_secret,
};
use zeroize::Zeroizing;

use crate::random::secure_random;
use crate::{RandomBytes, TokenHasher};

/// Mints a session cookie and its independent CSRF token from OS cryptographic randomness by default.
/// This is the server's cryptographic source; backoff jitter uses non-crypto randomness because it only schedules.
/// The 256-bit cookie is base64url, and its STRING's raw SHA-256 is the sessions PK, matching service reads.
/// Plaintext cannot be recovered from a row. CSRF is a separate 256-bit value persisted RAW so it can round-trip
/// through the client and be echoed for the constant-time synchronizer-token check.
pub struct SessionTokenMinter {
    hasher: TokenHasher,
    random: Arc<RandomBytes>,
}

impl SessionTokenMinter {
    /// Uses the operating system's cryptographic random source with the supplied hasher.
    pub fn with_hasher(hasher: TokenHasher) -> Self {
        Self::new(
            hasher,
            Arc::new(|bytes| secure_random(bytes, "cryptographic random source failed")),
        )
    }

    pub fn new(hasher: TokenHasher, random: Arc<RandomBytes>) -> Self {
        Self { hasher, random }
    }
}

impl std::fmt::Debug for SessionTokenMinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionTokenMinter").finish_non_exhaustive()
    }
}

impl Default for SessionTokenMinter {
    fn default() -> Self {
        Self::with_hasher(TokenHasher)
    }
}

impl SessionMinterPort for SessionTokenMinter {
    fn mint(&self) -> MintedSession {
        let mut token = Zeroizing::new([0; 32]);
        let mut csrf = Zeroizing::new([0; 32]);
        (self.random)(&mut token[..]);
        (self.random)(&mut csrf[..]);
        let plaintext = encode_token_secret(&token[..]);
        MintedSession {
            token_hash: self.hasher.hash_cookie(&plaintext),
            plaintext,
            csrf_token: *csrf,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mints_distinct_cookies_and_independent_raw_csrf_tokens() {
        let minter = SessionTokenMinter::default();
        let first = minter.mint();
        let second = minter.mint();
        assert_eq!(first.plaintext.len(), 43);
        assert_eq!(first.token_hash, TokenHasher.hash_cookie(&first.plaintext));
        assert_ne!(first.plaintext, second.plaintext);
        assert_ne!(first.csrf_token, second.csrf_token);
        assert_ne!(first.plaintext, encode_token_secret(&first.csrf_token));
    }
}
