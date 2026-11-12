//! Port of `server/src/main/kotlin/com/plainbase/domain/content/PercentCoding.kt`.

use std::fmt;

/// Strict RFC 3986 percent-coding for path and segment data: the SINGLE percent decoder and encoder for
/// all path code (no second decoder anywhere).
///
/// This is the frozen home of PB-LINK-1's "decode-once" decoding rules. Decoding is byte-level and
/// happens **exactly once**:
///
///  - Each `%XX` escape decodes to one raw byte; the resulting byte sequence is then decoded as
///    **strict UTF-8**. Any invalid sequence (e.g. a lone `%E9`) is rejected.
///  - Decoded characters are literal data and are **never re-scanned**: `%252e` decodes once to the three
///    literal characters `%2e` and stops. Double-encoded traversal cannot exist by construction.
///  - Encoded slash `%2F`/`%2f` is **rejected**: an encoded slash is segment data per RFC 3986, but `/`
///    is impossible in a filename and letting encoding change path structure is unsafe. The one
///    documented exception is [`PercentCoding::decode_once`]'s opt-in `allow_encoded_slash` for decoding
///    a WHOLE S3 `encoding-type=url` key, where the wire itself percent-encodes the `/` separators.
///  - Malformed escape syntax (`%G1`, a trailing `%`, `%A`) is rejected.
///  - There is **no** `+` to space translation; `+` is a literal byte.
///
/// hazard 9: this decoder is hand-written on purpose. Crate decoders pass malformed escapes through or
/// translate `+`, which would widen the accepted set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PercentCoding;

/// Why a percent-decode failed. All cases map to PB-LINK-1 `broken_malformed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecodeError {
    /// Malformed `%XX` escape syntax: a `%` not followed by two hex digits.
    MalformedEscape,
    /// An encoded slash (`%2F`/`%2f`), rejected by frozen policy.
    EncodedSlash,
    /// Not valid strict UTF-8: a lone `%E9` in escaped bytes.
    InvalidUtf8,
}

// hazard 13: Kotlin interpolates the enum constant's name into messages (the S3 key refusal does), so
// Display prints the Kotlin names.
impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MalformedEscape => "MALFORMED_ESCAPE",
            Self::EncodedSlash => "ENCODED_SLASH",
            Self::InvalidUtf8 => "INVALID_UTF8",
        })
    }
}

/// Outcome of [`PercentCoding::decode_once`]: either the decoded string or a [`DecodeError`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DecodeResult {
    Success(String),
    Failure(DecodeError),
}

impl PercentCoding {
    const UNRESERVED: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    const PERCENT_ESCAPE_LENGTH: usize = 3;
    const BITS_PER_HEX_DIGIT: u32 = 4;
    const HEX_ALPHA_OFFSET: u8 = 10;
    const HEX: &[u8; 16] = b"0123456789ABCDEF";

    /// Decodes `input` EXACTLY ONCE per the frozen rules above.
    ///
    /// Bytes are accumulated (literal characters as their UTF-8 encoding, `%XX` as the raw byte), then
    /// decoded as strict UTF-8 in a single pass. The decoded output is never re-scanned for further
    /// escapes.
    ///
    /// `allow_encoded_slash` is the ONE documented relaxation: false keeps the frozen per-segment
    /// PB-LINK-1 rejection of `%2F` (Kotlin's default); true decodes `%2F`/`%2f` to `/` for decoding a
    /// WHOLE S3 `encoding-type=url` LIST key. Every other rule is unchanged either way.
    pub fn decode_once(input: &str, allow_encoded_slash: bool) -> DecodeResult {
        // hazard 1: Kotlin walks UTF-16 units; this walks bytes. `%` and the hex digits are ASCII, so every
        // escape boundary and every literal run splits at the same characters in both, and a non-ASCII
        // character after `%` is a non-hex byte here as it is a non-hex unit there.
        let input = input.as_bytes();
        let mut bytes = Vec::with_capacity(input.len());
        let mut i = 0;
        while i < input.len() {
            if input[i] == b'%' {
                let hi = input.get(i + 1).copied().and_then(Self::hex_value);
                let lo = input.get(i + 2).copied().and_then(Self::hex_value);
                // hazard 14: both digits are at most 15, so the byte fits in u8 as it fit Kotlin's Int.
                let Some(byte) = hi
                    .zip(lo)
                    .map(|(high, low)| (high << Self::BITS_PER_HEX_DIGIT) | low)
                else {
                    return DecodeResult::Failure(DecodeError::MalformedEscape);
                };
                if byte == b'/' && !allow_encoded_slash {
                    return DecodeResult::Failure(DecodeError::EncodedSlash);
                }
                bytes.push(byte);
                i += Self::PERCENT_ESCAPE_LENGTH;
            } else {
                // A literal run up to the next `%`. Kotlin re-encodes the run with a strict UTF-8 encoder
                // that refuses an unpaired surrogate; `&str` cannot hold one, so the run's bytes are exact.
                let start = i;
                i += 1;
                while i < input.len() && input[i] != b'%' {
                    i += 1;
                }
                bytes.extend_from_slice(&input[start..i]);
            }
        }
        // hazard 9 and 11: Kotlin's REPORT-mode JDK decoder turns malformed input into a caught exception
        // and INVALID_UTF8, never a replacement character. `String::from_utf8` accepts exactly the same
        // byte sequences (checked against the JDK 25 decoder over every 1- to 3-byte sequence and a
        // 4-byte sample).
        match String::from_utf8(bytes) {
            Ok(value) => DecodeResult::Success(value),
            Err(_) => DecodeResult::Failure(DecodeError::InvalidUtf8),
        }
    }

    /// Encodes `value` per RFC 3986 for a single path segment: bytes outside the unreserved set are
    /// percent-encoded as uppercase `%XX`; `/` is encoded too (the caller joins already-encoded
    /// segments). UTF-8 byte basis; never emits `+`.
    pub fn encode_segment(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        // hazard 9: Kotlin's `toByteArray(UTF_8)` would turn an unpaired surrogate into `?`; `&str` cannot
        // hold one, so its bytes are the exact UTF-8. hazard 8: a Rust byte is unsigned, as Kotlin's
        // `and 0xFF` makes it.
        for &byte in value.as_bytes() {
            if Self::UNRESERVED.contains(&byte) {
                out.push(char::from(byte));
            } else {
                out.push('%');
                // hazard 14: Kotlin's `ushr` on the masked 0..=255 value is this unsigned shift; no overflow.
                out.push(char::from(
                    Self::HEX[usize::from(byte >> Self::BITS_PER_HEX_DIGIT)],
                ));
                out.push(char::from(Self::HEX[usize::from(byte & 0x0F)]));
            }
        }
        out
    }

    /// Encodes `value` as a `/`-separated path: each segment is [`PercentCoding::encode_segment`]ed and
    /// the separators are preserved. The leading, trailing and empty-segment structure is kept.
    pub fn encode_path(value: &str) -> String {
        value
            .split('/')
            .map(Self::encode_segment)
            .collect::<Vec<_>>()
            .join("/")
    }

    fn hex_value(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + Self::HEX_ALPHA_OFFSET),
            b'A'..=b'F' => Some(c - b'A' + Self::HEX_ALPHA_OFFSET),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::Nfc;

    // Non-ASCII expectations use \u escapes: a source literal cannot be relied on to stay un-normalized on
    // disk. The NFD-side input is fed as %CC%81 (the UTF-8 of U+0301), which is plain ASCII on disk.

    fn decode_once(input: &str, allow_encoded_slash: bool) -> DecodeResult {
        PercentCoding::decode_once(input, allow_encoded_slash)
    }

    fn encode_segment(value: &str) -> String {
        PercentCoding::encode_segment(value)
    }

    fn encode_path(value: &str) -> String {
        PercentCoding::encode_path(value)
    }

    fn decoded(input: &str) -> String {
        match decode_once(input, false) {
            DecodeResult::Success(value) => value,
            DecodeResult::Failure(error) => {
                panic!("expected success, got failure: {error} for '{input}'")
            }
        }
    }

    fn failure(input: &str) -> DecodeError {
        match decode_once(input, false) {
            DecodeResult::Success(value) => {
                panic!("expected failure, got success: '{value}' for '{input}'")
            }
            DecodeResult::Failure(error) => error,
        }
    }

    // ---- decode-once / double-encoding ----

    #[test]
    fn decode_happens_exactly_once_double_encoded_dot_stays_literal() {
        // %252e: %25 -> '%', then literal '2e' => the three characters "%2e", NOT re-decoded to '.'.
        assert_eq!(decoded("%252e"), "%2e");
    }

    #[test]
    fn row_26_double_encoded_traversal_decodes_to_a_literal_directory_name_never_re_decoded() {
        assert_eq!(decoded("%252e%252e/secret.md"), "%2e%2e/secret.md");
    }

    #[test]
    fn row_27_single_encoded_traversal_decodes_to_literal_dot_dot_segments() {
        // Containment is ContentRoot's job.
        assert_eq!(decoded("%2e%2e/%2e%2e/outside.txt"), "../../outside.txt");
    }

    // ---- encoded slash rejection (row 25) ----

    #[test]
    fn row_25_encoded_slash_uppercase_is_rejected() {
        assert_eq!(failure("setup%2Fextra.md"), DecodeError::EncodedSlash);
    }

    #[test]
    fn encoded_slash_lowercase_is_rejected() {
        assert_eq!(failure("setup%2fextra.md"), DecodeError::EncodedSlash);
    }

    // ---- invalid UTF-8 (row 29) ----

    #[test]
    fn row_29_lone_high_byte_is_invalid_strict_utf8() {
        // 0xE9 is a lead byte expecting continuation bytes -> invalid.
        assert_eq!(failure("caf%E9-notes.md"), DecodeError::InvalidUtf8);
    }

    #[test]
    fn valid_two_byte_utf8_decodes() {
        assert_eq!(decoded("caf%C3%A9"), "caf\u{00e9}");
    }

    #[test]
    fn truncated_multibyte_sequence_is_invalid_utf8() {
        assert_eq!(failure("%C3"), DecodeError::InvalidUtf8);
    }

    // ---- malformed escapes ----

    #[test]
    fn non_hex_escape_is_malformed() {
        assert_eq!(failure("%G1"), DecodeError::MalformedEscape);
    }

    #[test]
    fn trailing_percent_is_malformed() {
        assert_eq!(failure("abc%"), DecodeError::MalformedEscape);
    }

    #[test]
    fn one_char_after_percent_is_malformed() {
        assert_eq!(failure("%A"), DecodeError::MalformedEscape);
    }

    // ---- no plus-to-space ----

    #[test]
    fn plus_is_a_literal_byte_never_a_space() {
        assert_eq!(decoded("a+b"), "a+b");
    }

    #[test]
    fn encoded_space_decodes_to_a_space() {
        assert_eq!(
            decoded("release%20notes%202026.md"),
            "release notes 2026.md"
        );
    }

    // ---- fragment-as-data (row 28, decode level) ----

    #[test]
    fn row_28_encoded_hash_decodes_to_a_literal_hash_in_the_path() {
        assert_eq!(
            decoded("setup.md%23prerequisites"),
            "setup.md#prerequisites"
        );
    }

    // ---- decode-then-NFC ordering ----

    #[test]
    fn decode_strictly_precedes_nfc_normalization() {
        let nfd = "re\u{0301}union";
        let nfc = "r\u{00e9}union";

        let decoded_nfd = decoded("re%CC%81union");
        assert_eq!(decoded_nfd, nfd);
        assert_eq!(Nfc::normalize(&decoded_nfd), nfc);
        // NFC-ing the encoded string first leaves %CC%81 untouched (it is plain ASCII).
        assert_eq!(Nfc::normalize("re%CC%81union"), "re%CC%81union");
    }

    // ---- encode round-trip ----

    #[test]
    fn encode_segment_percent_encodes_unicode_and_reserved_bytes() {
        assert_eq!(encode_segment("r\u{00e9}union"), "r%C3%A9union");
    }

    #[test]
    fn encode_segment_leaves_unreserved_characters_alone() {
        assert_eq!(encode_segment("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn encode_segment_encodes_a_slash() {
        assert_eq!(encode_segment("a/b"), "a%2Fb");
    }

    #[test]
    fn encode_path_preserves_separators_and_encodes_segments() {
        assert_eq!(encode_path("notes/r\u{00e9}union"), "notes/r%C3%A9union");
    }

    #[test]
    fn encode_then_decode_round_trips_a_unicode_segment() {
        let encoded = encode_segment("r\u{00e9}union");
        assert_eq!(decoded(&encoded), "r\u{00e9}union");
    }

    // ---- supplementary characters: U+1F355 SLICE OF PIZZA, UTF-8 F0 9F 8D 95 ----

    #[test]
    fn a_raw_supplementary_character_decodes_intact_surrogate_pair_is_not_split() {
        assert_eq!(decoded("a\u{1f355}b"), "a\u{1f355}b");
    }

    #[test]
    fn percent_encoded_and_raw_forms_of_a_supplementary_character_decode_identically() {
        assert_eq!(decoded("%F0%9F%8D%95"), "\u{1f355}");
        assert_eq!(decoded("\u{1f355}"), "\u{1f355}");
    }

    #[test]
    fn encode_segment_encodes_a_supplementary_character_as_its_four_utf8_bytes() {
        assert_eq!(encode_segment("\u{1f355}"), "%F0%9F%8D%95");
    }

    #[test]
    fn encode_then_decode_round_trips_a_supplementary_character() {
        assert_eq!(decoded(&encode_segment("\u{1f355}")), "\u{1f355}");
    }

    // ---- behavior the Kotlin tests leave implicit, pinned from the Kotlin source ----

    #[test]
    fn the_first_failure_in_scan_order_wins_and_utf8_is_checked_last() {
        assert_eq!(failure("%2F%G1"), DecodeError::EncodedSlash);
        assert_eq!(failure("%G1%2F"), DecodeError::MalformedEscape);
        // Escaped bytes are only judged as UTF-8 after the whole scan, so a later bad escape wins.
        assert_eq!(failure("%E9%G1"), DecodeError::MalformedEscape);
        assert_eq!(failure("%E9%2F"), DecodeError::EncodedSlash);
        // A non-ASCII character after `%` is not a hex digit.
        assert_eq!(failure("%\u{00e9}1"), DecodeError::MalformedEscape);
        assert_eq!(failure("%1\u{00e9}"), DecodeError::MalformedEscape);
    }

    #[test]
    fn allow_encoded_slash_decodes_slashes_and_keeps_every_other_rule() {
        assert_eq!(
            decode_once("a%2Fb%2fc", true),
            DecodeResult::Success("a/b/c".to_owned())
        );
        assert_eq!(
            decode_once("a+b%G1", true),
            DecodeResult::Failure(DecodeError::MalformedEscape)
        );
        assert_eq!(
            decode_once("%E9", true),
            DecodeResult::Failure(DecodeError::InvalidUtf8)
        );
    }

    #[test]
    fn decode_errors_display_as_the_kotlin_enum_names() {
        assert_eq!(DecodeError::MalformedEscape.to_string(), "MALFORMED_ESCAPE");
        assert_eq!(DecodeError::EncodedSlash.to_string(), "ENCODED_SLASH");
        assert_eq!(DecodeError::InvalidUtf8.to_string(), "INVALID_UTF8");
    }

    #[test]
    fn encode_path_keeps_empty_segments() {
        assert_eq!(encode_path(""), "");
        assert_eq!(encode_path("/a//b/"), "/a//b/");
    }
}
