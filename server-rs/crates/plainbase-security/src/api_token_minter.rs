//! Mints agent API tokens: a hex public id and a base64url secret stored only as its hash.

use std::sync::Arc;

use plainbase_domain::principal::{
    CredentialError, MintedToken, TOKEN_PREFIX, TokenMinter, TokenSecretHasher, encode_token_id,
    encode_token_secret,
};
use zeroize::Zeroizing;

use crate::random::secure_random;
use crate::{RandomBytes, TokenHasher};

/// Mints fresh agent tokens from OS cryptographic randomness by default. Backoff jitter is deliberately
/// non-cryptographic because it schedules retries rather than protecting secrets.
/// The public id has 64 bits of entropy, encoded as hex so `_` is an unambiguous boundary. The secret has 256
/// bits, encoded base64url for a single-line token. Plaintext is returned once and cannot be recovered from its hash.
pub struct ApiTokenMinter {
    hasher: TokenHasher,
    random: Arc<RandomBytes>,
}

impl ApiTokenMinter {
    /// Uses the operating system's cryptographic random source with the supplied hasher.
    pub fn with_hasher(hasher: TokenHasher) -> Self {
        Self::new(hasher, Arc::new(secure_random))
    }

    pub fn new(hasher: TokenHasher, random: Arc<RandomBytes>) -> Self {
        Self { hasher, random }
    }
}

impl std::fmt::Debug for ApiTokenMinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiTokenMinter").finish_non_exhaustive()
    }
}

impl Default for ApiTokenMinter {
    fn default() -> Self {
        Self::with_hasher(TokenHasher)
    }
}

impl TokenMinter for ApiTokenMinter {
    fn mint(&self) -> Result<MintedToken, CredentialError> {
        let mut id_bytes = Zeroizing::new([0; 8]);
        let mut secret = Zeroizing::new([0; 32]);
        (self.random)(&mut id_bytes[..])?;
        (self.random)(&mut secret[..])?;
        let id = encode_token_id(&id_bytes[..]);
        Ok(MintedToken {
            plaintext: format!("{TOKEN_PREFIX}{id}_{}", encode_token_secret(&secret[..])),
            id,
            secret_hash: self.hasher.hash(&secret[..]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::principal::{
        SessionTokenMinter as SessionMinterPort, SetupTokenMinter as SetupMinterPort, parse_token,
    };
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn mint_emits_a_pb_16_hex_id_43_char_base64url_secret_token() {
        let minted = ApiTokenMinter::default().mint().unwrap();
        assert!(minted.plaintext.starts_with("pb_"));
        let id = &minted.plaintext[3..19];
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_eq!(&minted.plaintext[19..20], "_");
        let secret = &minted.plaintext[20..];
        assert_eq!(secret.len(), 43);
        assert!(
            secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        );
    }

    #[test]
    fn parse_round_trips_the_id_and_a_secret_whose_sha_256_is_the_stored_hash() {
        let minted = ApiTokenMinter::default().mint().unwrap();
        let parsed = parse_token(&minted.plaintext).expect("a minted token parses");
        assert_eq!(parsed.id, minted.id);
        assert!(TokenHasher.verify(&parsed.secret, Some(&minted.secret_hash)));
    }

    #[test]
    fn two_mints_differ_secure_random() {
        let minter = ApiTokenMinter::default();
        assert_ne!(
            minter.mint().unwrap().plaintext,
            minter.mint().unwrap().plaintext
        );
    }

    fn fixed_random(start: u8) -> Arc<RandomBytes> {
        let next = Mutex::new(start);
        Arc::new(move |bytes| {
            let mut next = next.lock().unwrap();
            for byte in bytes {
                *byte = *next;
                *next = next.wrapping_add(1);
            }
            Ok(())
        })
    }

    #[test]
    fn a_failing_random_source_fails_every_minter() {
        let failure = CredentialError::Random("injected".to_owned());
        let failing: Arc<RandomBytes> =
            Arc::new(|_| Err(CredentialError::Random("injected".to_owned())));
        let api = ApiTokenMinter::new(TokenHasher, Arc::clone(&failing)).mint();
        assert_eq!(api.err(), Some(failure.clone()));
        let session = crate::SessionTokenMinter::new(TokenHasher, Arc::clone(&failing)).mint();
        assert_eq!(session.err(), Some(failure.clone()));
        let setup = crate::SetupTokenMinter::new(TokenHasher, failing).mint();
        assert_eq!(setup.err(), Some(failure));
    }

    #[test]
    fn api_and_session_minters_return_a_second_draw_failure() {
        let failure = CredentialError::Random("second draw failed".to_owned());
        let source = || -> Arc<RandomBytes> {
            let drawn = AtomicBool::new(false);
            let failure = failure.clone();
            Arc::new(move |bytes| {
                if drawn.swap(true, Ordering::Relaxed) {
                    return Err(failure.clone());
                }
                bytes.fill(1);
                Ok(())
            })
        };

        let api = ApiTokenMinter::new(TokenHasher, source()).mint();
        assert_eq!(api.err(), Some(failure.clone()), "API secret draw");
        let session = crate::SessionTokenMinter::new(TokenHasher, source()).mint();
        assert_eq!(session.err(), Some(failure), "session CSRF draw");
    }

    #[test]
    fn fixed_random_bytes_match_recorded_token_text_hash_and_csrf() {
        // Recorded from Plainbase 0.7 by tests/fixtures/TokenOracle.java, not from a Rust encoder.
        let vectors = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/token-oracle.tsv"
        ));
        let mut cases = 0;
        for line in vectors.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let start: u8 = fields[1].parse().unwrap();
            let hasher = TokenHasher;
            let random = fixed_random(start);
            let (id, plaintext, hash, csrf) = match fields[0] {
                "api" => {
                    let minted = ApiTokenMinter::new(hasher, random).mint().unwrap();
                    (
                        minted.id,
                        minted.plaintext,
                        minted.secret_hash,
                        String::new(),
                    )
                }
                "session" => {
                    let minted = crate::SessionTokenMinter::new(hasher, random)
                        .mint()
                        .unwrap();
                    (
                        String::new(),
                        minted.plaintext,
                        minted.token_hash,
                        encode_token_id(&minted.csrf_token),
                    )
                }
                "setup" => {
                    let minted = crate::SetupTokenMinter::new(hasher, random).mint().unwrap();
                    (
                        String::new(),
                        minted.plaintext,
                        minted.token_hash,
                        String::new(),
                    )
                }
                kind => panic!("unknown oracle kind: {kind}"),
            };
            assert_eq!(id, fields[2]);
            assert_eq!(plaintext, fields[3]);
            assert_eq!(encode_token_id(&hash), fields[4]);
            assert_eq!(csrf, fields[5]);
            cases += 1;
        }
        assert_eq!(cases, 9, "all three minters and all three byte starts ran");
    }
}
