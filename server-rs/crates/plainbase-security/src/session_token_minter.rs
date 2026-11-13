//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/SessionTokenMinter.kt`.

use std::sync::Arc;

use plainbase_domain::principal::{
    HashCookie, MintedSession, SessionTokenMinter as SessionMinterPort, TokenSecretHasher,
    encode_token_secret,
};

use crate::api_token_minter::secure_random;
use crate::{RandomBytes, TokenHasher};

/// Mints a session cookie and its independent CSRF token from OS cryptographic randomness by default.
/// This is the server's cryptographic source; backoff jitter uses non-crypto randomness because it only schedules.
/// The 256-bit cookie is base64url, and its STRING's raw SHA-256 is the sessions PK, matching service reads.
/// Plaintext cannot be recovered from a row. CSRF is a separate 256-bit value persisted RAW so it can round-trip
/// through the client and be echoed for the constant-time synchronizer-token check.
pub struct SessionTokenMinter {
    hasher: Arc<dyn TokenSecretHasher>,
    random: Arc<RandomBytes>,
}

impl SessionTokenMinter {
    pub fn new(hasher: Arc<dyn TokenSecretHasher>, random: Arc<RandomBytes>) -> Self {
        Self { hasher, random }
    }
}

impl Default for SessionTokenMinter {
    fn default() -> Self {
        Self::new(Arc::new(TokenHasher), Arc::new(secure_random))
    }
}

impl SessionMinterPort for SessionTokenMinter {
    fn mint(&self) -> MintedSession {
        let mut token = [0; 32];
        let mut csrf = [0; 32];
        (self.random)(&mut token);
        (self.random)(&mut csrf);
        // hazard 9: domain's encoder preserves Kotlin's URL-safe alphabet and absent padding.
        let plaintext = encode_token_secret(&token);
        MintedSession {
            token_hash: self.hasher.hash_cookie(&plaintext),
            plaintext,
            csrf_token: csrf,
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
