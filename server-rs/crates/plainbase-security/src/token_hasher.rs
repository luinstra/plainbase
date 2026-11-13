//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/TokenHasher.kt`.

use plainbase_domain::principal::TokenSecretHasher;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// The at-rest agent-token scheme: raw SHA-256, a 32-byte BLOB, rather than a `sha256:` citation string.
/// A slow KDF buys nothing for a high-entropy CSPRNG secret. Verification never logs secret material.
#[derive(Debug, Default)]
pub struct TokenHasher;

impl TokenSecretHasher for TokenHasher {
    fn hash(&self, secret: &[u8]) -> [u8; 32] {
        Sha256::digest(secret).into()
    }

    fn verify(&self, secret: &[u8], stored_hash: Option<&[u8]>) -> bool {
        self.verify(secret, stored_hash)
    }
}

impl TokenHasher {
    /// ```compile_fail
    /// #![deny(unused_must_use)]
    /// plainbase_security::TokenHasher.verify(b"secret", None);
    /// ```
    #[must_use]
    pub fn verify(&self, secret: &[u8], stored_hash: Option<&[u8]>) -> bool {
        // The schema cannot constrain BLOB length. Normalize absent and malformed rows to the dummy so
        // unknown ids and wrong secrets both hash once and compare exactly 32 bytes without a length oracle.
        let comparison: &[u8; 32] = stored_hash
            .and_then(|hash| hash.try_into().ok())
            .unwrap_or(&DUMMY_HASH);
        bool::from(self.hash(secret).ct_eq(comparison))
    }
}

// Comparison never mutates its inputs, so a shared zero array avoids a hot-path allocation.
const DUMMY_HASH: [u8; 32] = [0; 32];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha_256_of_a_known_secret_matches_the_frozen_golden_digest() {
        let digest = TokenHasher.hash(b"plainbase-token-secret");
        assert_eq!(digest.len(), 32);
        assert_eq!(
            plainbase_domain::principal::encode_token_id(&digest),
            "1ee8191c8a9ff6132401074a4dca761781665beebdae057548c4b0be4d50898a"
        );
    }

    #[test]
    fn verify_accepts_the_correct_secret_and_rejects_a_wrong_one() {
        let stored = TokenHasher.hash(b"the-secret");
        assert!(TokenHasher.verify(b"the-secret", Some(&stored)));
        assert!(!TokenHasher.verify(b"wrong", Some(&stored)));
    }

    #[test]
    fn domain_trait_verify_accepts_the_correct_secret_and_rejects_a_wrong_one() {
        let hasher: &dyn TokenSecretHasher = &TokenHasher;
        let stored = hasher.hash(b"the-secret");
        assert!(hasher.verify(b"the-secret", Some(&stored)));
        assert!(!hasher.verify(b"wrong", Some(&stored)));
    }

    #[test]
    fn verify_against_a_null_stored_hash_unknown_id_returns_false_and_still_executes_the_dummy_compare()
     {
        assert!(!TokenHasher.verify(b"anything", None));
    }

    #[test]
    fn a_stored_hash_of_the_wrong_length_verifies_false_via_the_dummy_compare_no_length_oracle() {
        assert!(!TokenHasher.verify(b"anything", Some(&[0; 16])));
        assert!(!TokenHasher.verify(b"anything", Some(&[0; 64])));
        let real = TokenHasher.hash(b"the-secret");
        assert!(!TokenHasher.verify(b"the-secret", Some(&real[..16])));
    }
}
