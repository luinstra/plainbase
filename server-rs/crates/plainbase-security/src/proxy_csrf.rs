//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/ProxyCsrf.kt`.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use plainbase_domain::compat;
use plainbase_domain::principal::CredentialError;
use sha2::Sha256;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::RandomBytes;
use crate::random::secure_random;

const NONCE_BYTES: usize = 16;
const MAC_BYTES: usize = 32; // HMAC-SHA256 output.

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Empty key")]
pub struct ProxyCsrfError;

/// Stateless proxy-mode double-submit CSRF: base64url(nonce16 || HMAC-SHA256(serverKey, nonce16)).
/// Proxy identity is reasserted on each request, so there is no app session to bind a synchronizer token to.
/// Store no session row: set the token as the readable (HttpOnly=false) pb_proxy_csrf cookie and echo it
/// as X-CSRF-Token. Same-origin policy prevents another origin reading the cookie to echo it; the HMAC
/// prevents shared-domain siblings from forging a cookie. Both protections are required.
/// The key is secure random persisted in app_meta by the server-key loader and must never be logged.
/// Kotlin uses the native-safe JDK HMAC primitive; Rust uses the `hmac` and `sha2` crates.
pub struct ProxyCsrf {
    key: Zeroizing<Vec<u8>>,
    random: Arc<RandomBytes>,
}

impl std::fmt::Debug for ProxyCsrf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyCsrf").finish_non_exhaustive()
    }
}

impl ProxyCsrf {
    pub fn new(key: Vec<u8>) -> Result<Self, ProxyCsrfError> {
        let key = Zeroizing::new(key);
        if key.is_empty() {
            return Err(ProxyCsrfError);
        }
        Ok(Self {
            key,
            random: Arc::new(secure_random),
        })
    }

    /// Supplies the constructor's SecureRandom equivalent; the default uses the OS CSPRNG.
    pub fn with_random(
        mut self,
        random: impl Fn(&mut [u8]) -> Result<(), CredentialError> + Send + Sync + 'static,
    ) -> Self {
        self.random = Arc::new(random);
        self
    }

    pub fn issue(&self) -> Result<String, CredentialError> {
        let mut bytes = [0; NONCE_BYTES + MAC_BYTES];
        (self.random)(&mut bytes[..NONCE_BYTES])?;
        let tail = self.hmac(&bytes[..NONCE_BYTES]);
        bytes[NONCE_BYTES..].copy_from_slice(&tail);
        Ok(URL_SAFE_NO_PAD.encode(bytes))
    }

    /// A missing, blank, malformed or wrong-length token is a 403, never an unhandled decode error.
    ///
    /// ```compile_fail
    /// #![deny(unused_must_use)]
    /// plainbase_security::ProxyCsrf::new(vec![1; 32]).unwrap().validate(None, None);
    /// ```
    #[must_use]
    pub fn validate(&self, presented_cookie: Option<&str>, presented_header: Option<&str>) -> bool {
        let Some(cookie) = decode(presented_cookie) else {
            return false;
        };
        let Some(header) = decode(presented_header) else {
            return false;
        };
        if !bool::from(cookie.ct_eq(&header)) || cookie.len() != NONCE_BYTES + MAC_BYTES {
            return false;
        }
        // Double-submit equality alone is insufficient: rederive the HMAC to prove server minting.
        // The equal cookie and header allow deriving from either; use the cookie.
        bool::from(
            self.hmac(&cookie[..NONCE_BYTES])
                .ct_eq(&cookie[NONCE_BYTES..]),
        )
    }

    fn hmac(&self, nonce: &[u8]) -> [u8; MAC_BYTES] {
        // HMAC-SHA256 accepts every key length; construction also rejects empty server keys.
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC accepts any nonempty key");
        mac.update(nonce);
        mac.finalize().into_bytes().into()
    }
}

#[must_use]
fn decode(raw: Option<&str>) -> Option<Vec<u8>> {
    let raw = raw?;
    // Blank uses the JVM server's whitespace set: U+001C to U+001F count, U+0085 does not.
    if compat::is_blank(raw) {
        return None;
    }
    // Match the JVM server's rejection of padding, standard-alphabet symbols and nonzero trailing bits.
    // A decode error means the token is invalid, never an error response.
    URL_SAFE_NO_PAD.decode(raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_a() -> Vec<u8> {
        (0..32).collect()
    }

    fn csrf() -> ProxyCsrf {
        ProxyCsrf::new(key_a()).unwrap()
    }

    #[test]
    fn an_issued_token_validates_against_itself_cookie_header_hmac_re_derives() {
        let csrf = csrf();
        let token = csrf.issue().unwrap();
        assert!(csrf.validate(Some(&token), Some(&token)));
    }

    #[test]
    fn cookie_header_false_double_submit_equality() {
        let csrf = csrf();
        assert!(!csrf.validate(Some(&csrf.issue().unwrap()), Some(&csrf.issue().unwrap())));
    }

    #[test]
    fn a_missing_cookie_or_a_missing_header_false() {
        let csrf = csrf();
        let token = csrf.issue().unwrap();
        assert!(!csrf.validate(None, Some(&token)));
        assert!(!csrf.validate(Some(&token), None));
        assert!(!csrf.validate(None, None));
    }

    #[test]
    fn a_blank_cookie_header_false() {
        let csrf = csrf();
        let token = csrf.issue().unwrap();
        assert!(!csrf.validate(Some(""), Some(&token)));
        assert!(!csrf.validate(Some(&token), Some("   ")));
    }

    #[test]
    fn a_malformed_base64_value_false_never_an_unhandled_exception_minor_fold_in() {
        let csrf = csrf();
        assert!(!csrf.validate(Some("not valid base64 !!!"), Some("not valid base64 !!!")));
        // Valid base64 of the wrong decoded length must fail cleanly too.
        assert!(!csrf.validate(Some("AAAA"), Some("AAAA")));
    }

    #[test]
    fn a_tampered_token_flipped_nonce_char_false_hmac_tail_no_longer_re_derives() {
        let csrf = csrf();
        let token = csrf.issue().unwrap();
        // Flip a nonce character, with equal cookie/header, so only HMAC rederivation can reject it.
        let flipped = if token.starts_with('A') { "B" } else { "A" };
        let tampered = format!("{flipped}{}", &token[1..]);
        assert!(!csrf.validate(Some(&tampered), Some(&tampered)));
    }

    #[test]
    fn a_token_issued_under_key_a_fails_under_key_b_unforgeable_without_the_server_key() {
        let token = csrf().issue().unwrap();
        let key_b = (1..=32).collect();
        assert!(
            !ProxyCsrf::new(key_b)
                .unwrap()
                .validate(Some(&token), Some(&token))
        );
    }

    #[test]
    fn deterministic_issue_matches_kotlin_hmac_and_base64url_golden() {
        // Minted by the actual Kotlin ProxyCsrf with key 0..31 and nonce 0..15.
        let csrf = csrf().with_random(|bytes| {
            for (index, byte) in bytes.iter_mut().enumerate() {
                *byte = index as u8;
            }
            Ok(())
        });
        let golden = "AAECAwQFBgcICQoLDA0OD9i5nycJo8p0Fyy-k4JMHymyOgwenCG9hR_y0sOdvvFO";
        assert_eq!(csrf.issue().unwrap(), golden);
        assert!(csrf.validate(Some(golden), Some(golden)));
        assert!(!csrf.validate(Some(golden), Some(&format!("{golden}="))));
        assert!(!csrf.validate(Some(golden), Some(&golden.replace('-', "+"))));
    }

    #[test]
    fn validation_rejects_changed_mac_and_every_wrong_decoded_length() {
        let csrf = csrf();
        let token = csrf.issue().unwrap();
        let mut bytes = URL_SAFE_NO_PAD.decode(&token).unwrap();
        bytes[NONCE_BYTES] ^= 1;
        let changed = URL_SAFE_NO_PAD.encode(&bytes);
        assert!(!csrf.validate(Some(&changed), Some(&changed)));
        for length in [0, 1, 15, 16, 31, 32, 47, 49, 64] {
            let wrong = URL_SAFE_NO_PAD.encode(vec![0; length]);
            assert!(!csrf.validate(Some(&wrong), Some(&wrong)), "{length}");
        }
        assert_ne!(csrf.issue().unwrap(), csrf.issue().unwrap());
    }

    #[test]
    fn decoder_preserves_kotlin_blank_alphabet_padding_and_trailing_bits_rules() {
        assert!(decode(Some("\u{1c}\u{1f}")).is_none());
        assert!(decode(Some("\u{85}")).is_none());
        for (raw, accepted) in [
            ("AQ", true),
            ("AR", false),
            ("AQ=", false),
            ("AQ==", false),
            ("-_8", true),
            ("+/8", false),
            ("AQ\n", false),
        ] {
            assert_eq!(decode(Some(raw)).is_some(), accepted, "{raw}");
        }
    }

    #[test]
    fn issue_returns_the_random_source_failure() {
        let csrf = csrf().with_random(|_| Err(CredentialError::Random("injected".to_owned())));
        assert_eq!(
            csrf.issue(),
            Err(CredentialError::Random("injected".to_owned()))
        );
    }

    #[test]
    fn empty_key_is_rejected_at_construction() {
        let error = ProxyCsrf::new(vec![]).unwrap_err();
        assert_eq!(error, ProxyCsrfError);
        assert_eq!(error.to_string(), "Empty key");
    }
}
