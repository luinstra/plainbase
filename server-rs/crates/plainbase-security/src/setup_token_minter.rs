//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/SetupTokenMinter.kt`.

use std::sync::Arc;

use plainbase_domain::principal::{
    HashCookie, MintedSetupToken, SetupTokenMinter as SetupMinterPort, encode_token_secret,
};
use zeroize::Zeroizing;

use crate::random::secure_random;
use crate::{RandomBytes, TokenHasher};

/// Mints one-time setup/reset tokens from OS cryptographic randomness by default. The server's other random
/// source, backoff jitter, is deliberately non-cryptographic. A token has 256 bits encoded base64url; its STRING's
/// raw SHA-256 is the setup_tokens PK, using the same convention as session cookies so consume matches mint.
/// Plaintext cannot be recovered from a persisted row.
pub struct SetupTokenMinter {
    hasher: TokenHasher,
    random: Arc<RandomBytes>,
}

impl SetupTokenMinter {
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

impl std::fmt::Debug for SetupTokenMinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetupTokenMinter").finish_non_exhaustive()
    }
}

impl Default for SetupTokenMinter {
    fn default() -> Self {
        Self::with_hasher(TokenHasher)
    }
}

impl SetupMinterPort for SetupTokenMinter {
    fn mint(&self) -> MintedSetupToken {
        let mut token = Zeroizing::new([0; 32]);
        (self.random)(&mut token[..]);
        let plaintext = encode_token_secret(&token[..]);
        MintedSetupToken {
            token_hash: self.hasher.hash_cookie(&plaintext),
            plaintext,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mints_distinct_setup_tokens_and_hashes_the_token_string() {
        let minter = SetupTokenMinter::default();
        let first = minter.mint();
        let second = minter.mint();
        assert_eq!(first.plaintext.len(), 43);
        assert_eq!(first.token_hash, TokenHasher.hash_cookie(&first.plaintext));
        assert_ne!(first.plaintext, second.plaintext);
    }
}
