//! Port of `server/src/main/kotlin/com/plainbase/domain/principal/ApiToken.kt`.

use base64::Engine as _;
// Encoding has no acceptance set. Kotlin `Base64.UrlSafe.withPadding(ABSENT)` writes the URL-safe alphabet
// (`-` and `_`) with no `=` padding, and so does this engine (pinned by the encode test below).
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::CredentialError;
use crate::compat;

// The `pb_<id>_<secret>` agent-token value types. Pure domain: the wire format and its parse live here, while the
// CSPRNG mint lives in the security adapter, because reading randomness is I/O. The public id (8 random bytes) is the
// lookup prefix, stored verbatim. The secret (32 random bytes) is high-entropy, and only its SHA-256 is persisted, so
// the plaintext is never re-derivable from a row.
//
// The id is lowercase hex and the secret is base64url without padding, deliberately. The secret is the high-entropy
// part, and base64url packs its 256 bits into 43 characters. A hex id keeps the id/secret boundary unambiguous:
// base64url's alphabet includes `_`, so a base64url id could contain the `_` separator and be misparsed. Hex never
// contains `_` or `-`, so the first `_` after the prefix is always the boundary, and the id stays greppable and
// case-insensitive as an encoding (unlike base64url), though the parse accepts only the minter's lowercase. The whole
// token is a single-line string that is safe in a URL or a header.

/// The literal token prefix, for greppability and a fail-fast reject of a non-`pb_` bearer.
pub const TOKEN_PREFIX: &str = "pb_";

/// The public id is 8 random bytes, so its lowercase-hex form is 16 characters.
const ID_HEX_LENGTH: usize = 16;

/// The secret is 32 random bytes, the only length that is hashed or compared.
const SECRET_BYTES: usize = 32;

/// 32 bytes in base64url without padding is exactly 43 characters, the only encoded length that is decoded.
const SECRET_BASE64_LENGTH: usize = 43;

/// A presented bearer split into its public `id` and its decoded 32-byte `secret`.
///
/// Built only by [`parse_token`]. It holds secret bytes, so it derives no `Debug`, and it is one-shot, so it needs
/// no equality either.
pub struct ParsedToken {
    pub id: String,
    pub secret: [u8; SECRET_BYTES],
}

/// A freshly minted token. `plaintext` is shown once and never stored, logged or returned again.
///
/// It holds secret material, so it derives no `Debug`.
pub struct MintedToken {
    /// The public id, the stored lookup prefix.
    pub id: String,
    pub plaintext: String,
    /// The raw SHA-256 of the secret, persisted at rest.
    pub secret_hash: [u8; 32],
}

/// Port for minting a `pb_<id>_<secret>` token from a CSPRNG. Implemented by the security adapter.
pub trait TokenMinter: Send + Sync {
    /// Mints a fresh token. The plaintext is not re-derivable from the hash.
    fn mint(&self) -> Result<MintedToken, CredentialError>;
}

/// Port for the at-rest token-secret scheme: a raw SHA-256 hash and a constant-time verify.
/// Implemented by the security adapter.
pub trait TokenSecretHasher: Send + Sync {
    /// The raw 32-byte SHA-256 of `secret`, the `secret_hash` stored at rest.
    fn hash(&self, secret: &[u8]) -> [u8; 32];

    /// Constant-time verify of `secret` against `stored_hash`. When the id was unknown, the adapter compares
    /// against a fixed dummy hash so the unknown-id path runs the same single compare (anti-enumeration).
    fn verify(&self, secret: &[u8], stored_hash: Option<&[u8]>) -> bool;
}

/// Parses `pb_<id>_<secret>` into a [`ParsedToken`], or returns `None` on any deviation.
///
/// Fail-closed: a non-`pb_` bearer, a missing or empty segment, or an undecodable secret all return `None`, and the
/// caller maps `None` to [`Principal::Anonymous`](super::Principal::Anonymous), never to an error. The id is kept
/// verbatim (it is the stored lookup key); only the secret is decoded. Length and alphabet checks run before
/// decoding, so a hostile oversized bearer does no decode or hash work, while a real token still parses.
pub fn parse_token(raw: &str) -> Option<ParsedToken> {
    let body = raw.strip_prefix(TOKEN_PREFIX)?;
    // Kotlin indexes UTF-16 units here. The boundary is compared only against 0 and the last unit, and
    // `_` is ASCII, so byte offsets give the same answer. The id and secret are sliced, never reported as offsets.
    let at = body.find('_').filter(|&at| at > 0 && at + 1 < body.len())?;
    let (id, encoded) = (&body[..at], &body[at + 1..]);
    // Kotlin `Regex("[0-9a-f]{16}").matches`, a whole-string match. Hand-written instead of a regex.
    if !is_token_id(id) || compat::utf16_len(encoded) != SECRET_BASE64_LENGTH {
        return None;
    }
    // The Kotlin acceptance set is the URL-safe alphabet, no padding, and zero pad bits. The crate
    // matches it on the 64 possible final characters and on padding (see the tests below).
    // Kotlin `runCatching` turns any decode failure into null. `.ok()?` does the same.
    let bytes = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    let secret: [u8; SECRET_BYTES] = bytes.try_into().ok()?;
    Some(ParsedToken {
        id: id.to_owned(),
        secret,
    })
}

/// The minter's lowercase-hex id exactly (no Unicode, overlong or uppercase id), since it is the lookup key.
fn is_token_id(id: &str) -> bool {
    compat::utf16_len(id) == ID_HEX_LENGTH
        && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Encodes the public id bytes as lowercase hex, the `_`-free id alphabet.
pub fn encode_token_id(id_bytes: &[u8]) -> String {
    base16ct::lower::encode_string(id_bytes)
}

/// Encodes the secret bytes as base64url without padding, the high-entropy secret alphabet.
pub fn encode_token_secret(secret: &[u8]) -> String {
    // No acceptance set on the encode side; the alphabet and absent padding match Kotlin (see the `use`).
    URL_SAFE_NO_PAD.encode(secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_ID: &str = "00112233445566ff";
    // 43-char base64url of 32 bytes
    const VALID_SECRET: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

    #[test]
    fn structurally_invalid_bearers_parse_to_null_not_thrown() {
        let bearers = [
            String::new(),
            "pb_".to_owned(),
            "pb_onlyid".to_owned(),
            "notpb_x_y".to_owned(),
            format!("pb_{VALID_ID}_!!notbase64!!"),
            format!("pb__{VALID_SECRET}"),
            format!("pb_{VALID_ID}_"),
        ];
        for bearer in &bearers {
            assert!(parse_token(bearer).is_none(), "{bearer}");
        }
    }

    #[test]
    fn the_documented_format_is_enforced_non_hex_overlong_id_wrong_secret_length_oversized_bearer_reject()
     {
        let short_secret = &VALID_SECRET[..VALID_SECRET.len() - 4];
        let bearers = [
            format!("pb_00112233445566fg_{VALID_SECRET}"),
            format!("pb_00112233445566FF_{VALID_SECRET}"),
            format!("pb_00112233445566_{VALID_SECRET}"),
            format!("pb_00112233445566ff00_{VALID_SECRET}"),
            format!("pb_00112233445566fé_{VALID_SECRET}"),
            format!("pb_{VALID_ID}_{VALID_SECRET}AB"),
            format!("pb_{VALID_ID}_{short_secret}"),
            format!("pb_{VALID_ID}_{VALID_SECRET}{}", "A".repeat(100_000)),
        ];
        for bearer in &bearers {
            assert!(parse_token(bearer).is_none(), "{bearer}");
        }
    }

    #[test]
    fn a_legit_minted_token_incl_a_secret_containing_still_parses_to_a_32_byte_secret() {
        // The secret alphabet includes `_`; the FIRST `_` after the prefix is the id boundary.
        let parsed = parse_token("pb_00112233445566ff_-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_s")
            .expect("a well-formed token parses");
        // Kotlin also checks `secret.size == 32`; here the `[u8; 32]` type enforces it.
        assert_eq!(parsed.id, "00112233445566ff");
    }

    #[test]
    fn final_character_pad_bits_padding_and_foreign_symbols_follow_kotlin_strict_decoding() {
        // Kotlin `Base64.UrlSafe.withPadding(ABSENT)` on 43 characters: the last character's low two bits
        // must be zero (accepted: A E I M Q U Y c g k o s w 0 4 8), and `=`, `+`, `/` are rejected.
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let head = &VALID_SECRET[..42];
        for (index, &symbol) in ALPHABET.iter().enumerate() {
            let bearer = format!("pb_{VALID_ID}_{head}{}", symbol as char);
            assert_eq!(
                parse_token(&bearer).is_some(),
                index % 4 == 0,
                "symbol {}",
                symbol as char
            );
        }
        // The first five tails are ASCII outside the alphabet or padding. The last is non-ASCII and keeps the
        // length at 43 UTF-16 units, so the length check passes and the decoder must reject it.
        for tail in ["=", "+", "/", " ", "\n", "é"] {
            let bearer = format!("pb_{VALID_ID}_{head}{tail}");
            assert!(parse_token(&bearer).is_none(), "tail {tail:?}");
        }
    }

    #[test]
    fn secret_with_equals_plus_or_slash_in_the_middle_does_not_parse() {
        // Only the middle character changes, so the length and the rest of the alphabet are valid.
        assert!(parse_token(&format!("pb_{VALID_ID}_{VALID_SECRET}")).is_some());
        for symbol in ["=", "+", "/"] {
            let secret = format!("{}{symbol}{}", &VALID_SECRET[..20], &VALID_SECRET[21..]);
            assert_eq!(secret.len(), 43);
            let bearer = format!("pb_{VALID_ID}_{secret}");
            assert!(parse_token(&bearer).is_none(), "middle {symbol}");
        }
    }

    #[test]
    fn encode_token_id_is_lowercase_zero_padded_hex() {
        // Expected value from kotlin-stdlib 2.4.20 `ByteArray.toHexString()` on JDK 25.0.2.
        assert_eq!(encode_token_id(&[0x00, 0xff, 0x0a, 0x80]), "00ff0a80");
    }

    #[test]
    fn encode_token_id_covers_every_byte_as_two_lowercase_digits() {
        const EXPECTED: &str = concat!(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            "202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f",
            "404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f",
            "606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f",
            "808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f",
            "a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf",
            "c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7d8d9dadbdcdddedf",
            "e0e1e2e3e4e5e6e7e8e9eaebecedeeeff0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
        );
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(encode_token_id(&bytes), EXPECTED);
        for (index, byte) in bytes.iter().enumerate() {
            assert_eq!(
                encode_token_id(&[*byte]),
                &EXPECTED[index * 2..index * 2 + 2],
                "byte {byte}"
            );
        }
        assert_eq!(encode_token_id(&[]), "");
    }

    #[test]
    fn encode_token_secret_is_base64url_without_padding() {
        // Expected values from kotlin-stdlib 2.4.20 `Base64.UrlSafe.withPadding(ABSENT).encode` on JDK 25.0.2. Bytes
        // 0 to 31 omit the final `=`; FB FF pins `-` and `_`, where the standard alphabet writes `+` and `/`.
        let secret: Vec<u8> = (0..32).collect();
        assert_eq!(encode_token_secret(&secret), VALID_SECRET);
        assert_eq!(encode_token_secret(&[0xfb, 0xff]), "-_8");
    }
}
