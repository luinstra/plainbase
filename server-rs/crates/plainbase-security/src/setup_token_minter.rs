//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/SetupTokenMinter.kt`.

use std::sync::Arc;

use plainbase_domain::principal::{
    HashCookie, MintedSetupToken, SetupTokenMinter as SetupMinterPort, TokenSecretHasher,
    encode_token_secret,
};

use crate::api_token_minter::secure_random;
use crate::{RandomBytes, TokenHasher};

/// Mints one-time setup/reset tokens from OS cryptographic randomness by default. The server's other random
/// source, backoff jitter, is deliberately non-cryptographic. A token has 256 bits encoded base64url; its STRING's
/// raw SHA-256 is the setup_tokens PK, using the same convention as session cookies so consume matches mint.
/// Plaintext cannot be recovered from a persisted row.
pub struct SetupTokenMinter {
    hasher: Arc<dyn TokenSecretHasher>,
    random: Arc<RandomBytes>,
}

impl SetupTokenMinter {
    pub fn new(hasher: Arc<dyn TokenSecretHasher>, random: Arc<RandomBytes>) -> Self {
        Self { hasher, random }
    }
}

impl Default for SetupTokenMinter {
    fn default() -> Self {
        Self::new(Arc::new(TokenHasher), Arc::new(secure_random))
    }
}

impl SetupMinterPort for SetupTokenMinter {
    fn mint(&self) -> MintedSetupToken {
        let mut token = [0; 32];
        (self.random)(&mut token);
        // hazard 9: domain's encoder preserves Kotlin's URL-safe alphabet and absent padding.
        let plaintext = encode_token_secret(&token);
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
