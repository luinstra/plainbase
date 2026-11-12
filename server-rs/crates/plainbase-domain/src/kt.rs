//! Kotlin standard library behavior the port relies on: text helpers, UUID parsing and the clock.
//!
//! Kotlin strings are UTF-16 and its text functions follow the JDK character tables. The Rust standard
//! library differs on every point below without failing to compile. Ported code calls these instead of the
//! `str` methods of the same name. See "Translation hazards" in `.crew/plans/rust-port/00-conventions.md`.

use std::cmp::Ordering;

/// Kotlin `Char.isWhitespace()`: the JDK's `isWhitespace` or `isSpaceChar`.
///
/// Unlike `char::is_whitespace`, U+001C to U+001F count and U+0085 does not.
pub fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{001C}'..='\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Kotlin `String.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_whitespace)
}

/// Kotlin `String.trimStart()`.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_whitespace)
}

/// Kotlin `String.trimEnd()`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_whitespace)
}

/// Kotlin `String.isBlank()`.
pub fn is_blank(s: &str) -> bool {
    s.chars().all(is_whitespace)
}

/// Kotlin `String.lines()` and `lineSequence()`: splits on CRLF, LF or a bare CR.
///
/// Unlike `str::lines`, a bare CR ends a line and a trailing terminator yields a final empty line.
pub fn lines(s: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(s);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(at) = text.find(['\r', '\n']) else {
            rest = None;
            return Some(text);
        };
        let width = if text[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = Some(&text[at + width..]);
        Some(&text[..at])
    })
}

/// Kotlin `String.length`: the count of UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Kotlin `String.compareTo`: order by UTF-16 code unit.
///
/// `str` orders by byte, which differs once a supplementary character meets U+E000 to U+FFFF.
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Kotlin `ByteArray.decodeToString()`: UTF-8 with malformed input replaced by U+FFFD, as the JDK does it.
///
/// Matches `String::from_utf8_lossy` except on a UTF-16 surrogate written as UTF-8 (`ED A0..BF`, as CESU-8
/// stores supplementary characters): the JDK replaces that whole sequence with one U+FFFD, where std emits one
/// per byte.
pub fn decode_to_string(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                return out;
            }
            Err(error) => {
                let (valid, bad) = rest.split_at(error.valid_up_to());
                out.push_str(std::str::from_utf8(valid).expect("std validated this prefix"));
                out.push('\u{FFFD}');
                let skip = match bad {
                    [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..] => 3,
                    [0xED, 0xA0..=0xBF, ..] => 2,
                    _ => error.error_len().map_or(bad.len(), usize::from),
                };
                rest = &bad[skip..];
            }
        }
    }
}

/// Kotlin `String.toIntOrNull()`: an optional `+` or `-`, then one or more decimal digits, in `i32` range.
pub fn to_int_or_null(s: &str) -> Option<i32> {
    i32::try_from(to_signed_or_null(s, i64::from(i32::MAX))?).ok()
}

/// Kotlin `String.toLongOrNull()`, with the same digit rule as `to_int_or_null`.
pub fn to_long_or_null(s: &str) -> Option<i64> {
    i64::try_from(to_signed_or_null(s, i128::from(i64::MAX))?).ok()
}

fn to_signed_or_null<T: Into<i128>>(s: &str, max: T) -> Option<i128> {
    let limit = max.into() + 1;
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut magnitude: i128 = 0;
    for c in digits.chars() {
        magnitude = magnitude * 10 + i128::from(jdk_decimal_digit(c)?);
        if magnitude > limit {
            return None;
        }
    }
    let value = if negative { -magnitude } else { magnitude };
    (value < limit).then_some(value)
}

/// The first code point of each run of ten BMP decimal digits that JDK 25's `Character.digit(c, 10)` accepts,
/// read from the JDK itself. Kotlin parses UTF-16 units, so a supplementary-plane digit is two surrogates, neither
/// a digit, and only BMP runs apply.
// hazard 8: tied to the JDK's Unicode 16 tables; revisit with decision D7.
const JDK_DIGIT_ZEROS: [u32; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

fn jdk_decimal_digit(c: char) -> Option<u8> {
    let c = u32::from(c);
    JDK_DIGIT_ZEROS
        .iter()
        .find_map(|&zero| c.checked_sub(zero).filter(|&digit| digit < 10))
        .and_then(|digit| u8::try_from(digit).ok())
}

/// Kotlin `Uuid.parseOrNull(text)`: the 36-character hyphenated form, with ASCII `-` at 8, 13, 18 and 23,
/// or the 32-character hex form, hex digits in either case, and nothing else: no braces, no `urn:uuid:`
/// prefix, no surrounding whitespace, no sign, no non-ASCII digits. Established against kotlin-stdlib
/// 2.4.20.
// hazard 9: hand-written because `uuid::Uuid::parse_str` also accepts the braced and URN forms.
// The byte-length gate stands in for Kotlin's UTF-16 length gate: every accepted character is ASCII, so
// non-ASCII input fails either the length check or the digit check.
pub fn uuid_parse_or_null(text: &str) -> Option<uuid::Uuid> {
    let hyphens: &[usize] = match text.len() {
        36 => &[8, 13, 18, 23],
        32 => &[],
        _ => return None,
    };
    let mut value = 0u128;
    for (index, byte) in text.bytes().enumerate() {
        if hyphens.contains(&index) {
            if byte != b'-' {
                return None;
            }
        } else {
            // hazard 8: one digit at a time, because `u128::from_str_radix` would accept a leading `+`.
            value = value << 4 | u128::from(char::from(byte).to_digit(16)?);
        }
    }
    Some(uuid::Uuid::from_u128(value))
}

/// Kotlin `Uuid.fromByteArray(bytes)`: exactly 16 bytes, most significant first. Any other length is the
/// stdlib's `IllegalArgumentException`, returned here as its message, which lists the bytes as signed
/// decimals, at most 32 of them, then `...` when there are more. Established against kotlin-stdlib 2.4.20.
pub fn uuid_from_byte_array(bytes: &[u8]) -> Result<uuid::Uuid, String> {
    const LISTED: usize = 32;
    let exact = <[u8; 16]>::try_from(bytes).map_err(|_| {
        let mut listed: Vec<String> = bytes
            .iter()
            .take(LISTED)
            .map(|&b| i8::from_ne_bytes([b]).to_string())
            .collect();
        if bytes.len() > LISTED {
            listed.push("...".to_owned());
        }
        format!(
            "Expected exactly 16 bytes, but was [{}] of size {}",
            listed.join(", "),
            bytes.len()
        )
    })?;
    Ok(uuid::Uuid::from_bytes(exact))
}

/// Kotlin `decodeToString(throwOnInvalidSequence = true)`: the JDK UTF-8 decoder in REPORT mode, which accepts what
/// `std::str::from_utf8` accepts. `Err` carries the JDK's malformed length, the `N` of `MalformedInputException`'s
/// "Input length = N": std's `error_len`, or the rest of the input when it ends inside a sequence, except that the JDK
/// takes `ED A0..BF` (a UTF-16 surrogate written as UTF-8) as one malformed sequence of up to three bytes. Checked
/// against the JDK 25.0.2 REPORT decoder on 200,000 random byte strings with no difference.
pub fn decode_to_string_strict(bytes: &[u8]) -> Result<String, usize> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|error| {
            let bad = &bytes[error.valid_up_to()..];
            match bad {
                [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..] => 3,
                [0xED, 0xA0..=0xBF, ..] => 2,
                _ => error.error_len().map_or(bad.len(), usize::from),
            }
        })
}

/// Kotlin `kotlin.time.Clock`, the injectable time source. Services hold `Arc<dyn Clock>` where Kotlin takes a
/// `Clock`, so tests can fix the time.
pub trait Clock: Send + Sync {
    fn now(&self) -> time::OffsetDateTime;
}

/// Kotlin `Clock.System`: the wall clock, in UTC.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> time::OffsetDateTime {
        time::OffsetDateTime::now_utc()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_follows_the_jdk_set_not_the_unicode_property() {
        for c in ['\u{001C}', '\u{001D}', '\u{001E}', '\u{001F}'] {
            assert!(is_whitespace(c) && !c.is_whitespace());
        }
        assert!(!is_whitespace('\u{0085}') && '\u{0085}'.is_whitespace());
        assert!(
            is_whitespace('\u{00A0}') && is_whitespace('\u{3000}') && !is_whitespace('\u{200B}')
        );
    }

    #[test]
    fn trim_and_blank_use_the_kotlin_set() {
        assert_eq!(trim("\u{001F} a \u{0085}\u{001C}"), "a \u{0085}");
        assert_eq!(trim_start(" a "), "a ");
        assert_eq!(trim_end(" a "), " a");
        assert!(is_blank("") && is_blank(" \t\u{001E}") && !is_blank("\u{0085}"));
    }

    #[test]
    fn lines_split_on_bare_cr_and_keep_the_trailing_empty_line() {
        assert_eq!(
            lines("a\rb\r\nc\nd").collect::<Vec<_>>(),
            ["a", "b", "c", "d"]
        );
        assert_eq!(lines("a\n").collect::<Vec<_>>(), ["a", ""]);
        assert_eq!(lines("").collect::<Vec<_>>(), [""]);
        assert_eq!(lines("\n\r").collect::<Vec<_>>(), ["", "", ""]);
    }

    #[test]
    fn length_and_order_count_utf16_units() {
        assert_eq!(utf16_len("a\u{10000}"), 3);
        assert_eq!(cmp_utf16("\u{10000}", "\u{FFFF}"), Ordering::Less);
        assert_eq!("\u{10000}".cmp("\u{FFFF}"), Ordering::Greater);
    }

    #[test]
    fn decode_to_string_replaces_like_the_jdk() {
        // Expected values from kotlin-stdlib 2.4.20 `decodeToString` on JDK 25.0.2.
        let cases: &[(&[u8], &str)] = &[
            (b"\xED\xA0\x80", "\u{FFFD}"),
            (b"\xED\xB0\x80", "\u{FFFD}"),
            (b"\xED\xBF\xBF", "\u{FFFD}"),
            (b"\xED\xA0\xBD\xED\xB8\x80", "\u{FFFD}\u{FFFD}"),
            (b"\xED\xA0", "\u{FFFD}"),
            (b"\xED\xA0A", "\u{FFFD}A"),
            (b"\xE2\x82", "\u{FFFD}"),
            (b"\xF0\x9F\x98", "\u{FFFD}"),
            (b"\xF0\x9F\x98A", "\u{FFFD}A"),
            (b"\xC0\x80", "\u{FFFD}\u{FFFD}"),
            (b"\xE0\x80\x80", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            (b"\xF4\x90\x80\x80", "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
            (b"\xFF", "\u{FFFD}"),
            (b"\x80", "\u{FFFD}"),
            (b"\xEF\xBB\xBFA", "\u{FEFF}A"),
            (b"a\xFF\xFEb", "a\u{FFFD}\u{FFFD}b"),
        ];
        for (bytes, expected) in cases {
            assert_eq!(decode_to_string(bytes), *expected, "{bytes:02X?}");
        }
    }

    #[test]
    fn number_parsing_accepts_one_sign_and_rejects_overflow() {
        assert_eq!(to_int_or_null("+7"), Some(7));
        assert_eq!(to_int_or_null("-2147483648"), Some(i32::MIN));
        assert_eq!(
            to_int_or_null("000000000000000000002147483647"),
            Some(i32::MAX)
        );
        assert_eq!(to_int_or_null("2147483648"), None);
        assert_eq!(to_int_or_null("-2147483649"), None);
        assert_eq!(to_int_or_null(" 1"), None);
        assert_eq!(to_int_or_null(""), None);
        assert_eq!(to_long_or_null("9223372036854775807"), Some(i64::MAX));
        assert_eq!(to_long_or_null("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(to_long_or_null("9223372036854775808"), None);
    }

    #[test]
    fn number_parsing_accepts_the_jdk_decimal_digits() {
        // Expected values from Kotlin 2.4.20 `toIntOrNull` on JDK 25.0.2: across the whole BMP it accepts exactly
        // 370 single units, the 37 runs of ten in `JDK_DIGIT_ZEROS`.
        let accepted = (0..=0xFFFFu32)
            .filter_map(char::from_u32)
            .filter(|c| to_int_or_null(c.encode_utf8(&mut [0; 4])).is_some())
            .count();
        assert_eq!(accepted, 370);
        assert_eq!(to_int_or_null("\u{0663}\u{0664}"), Some(34));
        assert_eq!(to_int_or_null("1\u{0663}"), Some(13));
        assert_eq!(to_int_or_null("\u{FF11}\u{FF12}"), Some(12));
        for refused in [
            "+",
            "-",
            "+-1",
            "\u{FF0B}1",
            "\u{2212}1",
            "\u{00B2}",
            "\u{2460}",
            "\u{19DA}",
            "\u{1D7CE}",
        ] {
            assert_eq!(to_int_or_null(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn uuid_parse_or_null_accepts_what_kotlin_accepts() {
        // Expected values from kotlin-stdlib 2.4.20 `Uuid.parseOrNull` and `Uuid.toString`.
        let lower = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
        let accepted = [
            ("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a", lower),
            ("0197A3F2-8C4D-7E91-B3A2-4F8E9D1C6B5A", lower),
            ("0197A3f2-8C4d-7e91-B3a2-4f8E9d1c6B5a", lower),
            ("0197a3f28c4d7e91b3a24f8e9d1c6b5a", lower),
            ("0197A3F28C4D7E91B3A24F8E9D1C6B5A", lower),
            (
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            ),
            (
                "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF",
                "ffffffff-ffff-ffff-ffff-ffffffffffff",
            ),
            (
                "00000000-0000-0000-0000-000000000000",
                "00000000-0000-0000-0000-000000000000",
            ),
        ];
        for (text, expected) in accepted {
            assert_eq!(
                uuid_parse_or_null(text).map(|u| u.to_string()).as_deref(),
                Some(expected),
                "{text:?}"
            );
        }
        let rejected = [
            "",
            "not-a-uuid",
            "1-1-1-1-1",
            "{0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a}",
            "urn:uuid:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "URN:UUID:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5az",
            " 0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a ",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a\n",
            "0197a3f28-c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2_8c4d_7e91_b3a2_4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2+4f8e9d1c6b5a",
            "+197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "-197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-+c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-+f8e9d1c6b5a",
            "+197a3f28c4d7e91b3a24f8e9d1c6b5a",
            "0197a3f2-8c4d7e91-b3a2-4f8e9d1c6b5a-",
            "0197a3f28c4d7e91b3a24f8e9d1c6b5",
            "0197a3f28c4d7e91b3a24f8e9d1c6b5a0",
            "0197a3f2-8c4d-7e91-b3a24f8e9d1c6b5a",
            "g197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "g197a3f28c4d7e91b3a24f8e9d1c6b5a",
            "\u{FF10}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "\u{0660}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "\u{FF21}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "\u{FF10}197a3f28c4d7e91b3a24f8e9d1c6b5a",
            "0197a3f2\u{2010}8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5\u{0130}",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5\u{212A}",
            "\u{0000}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b\u{1F600}",
            "0x97a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0x97a3f28c4d7e91b3a24f8e9d1c6b5a",
        ];
        for text in rejected {
            assert_eq!(uuid_parse_or_null(text), None, "{text:?}");
        }
        // The `uuid` crate's own parser takes the braced and URN forms this parser refuses.
        assert!(uuid::Uuid::parse_str("{0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a}").is_ok());
        assert!(uuid::Uuid::parse_str("urn:uuid:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").is_ok());
    }

    proptest::proptest! {
        /// Restates the rule the Kotlin runs showed: hex digits in either case at every position, except
        /// ASCII `-` at 8, 13, 18 and 23 in the 36-character form.
        #[test]
        fn uuid_parse_or_null_takes_a_one_character_substitution_iff_it_keeps_the_shape(
            bits: u128,
            hyphenated: bool,
            index in 0usize..36,
            replacement in proptest::prop_oneof![
                proptest::char::range('\0', '\x7f'),
                proptest::arbitrary::any::<char>(),
            ],
        ) {
            let uuid = uuid::Uuid::from_u128(bits);
            let mut text = if hyphenated { uuid.hyphenated().to_string() } else { uuid.simple().to_string() };
            let index = index % text.len();
            text.replace_range(index..=index, replacement.encode_utf8(&mut [0; 4]));
            let keeps_shape = if hyphenated && [8, 13, 18, 23].contains(&index) {
                replacement == '-'
            } else {
                replacement.is_ascii_hexdigit()
            };
            proptest::prop_assert_eq!(uuid_parse_or_null(&text).is_some(), keeps_shape, "{:?}", text);
        }
    }

    #[test]
    fn uuid_from_byte_array_takes_16_bytes_and_carries_the_kotlin_message() {
        // Expected messages from kotlin-stdlib 2.4.20 `Uuid.fromByteArray`.
        let pattern = |n: u8| {
            (0..n)
                .map(|i| i.wrapping_mul(13).wrapping_add(5))
                .collect::<Vec<u8>>()
        };
        let listed32 = "5, 18, 31, 44, 57, 70, 83, 96, 109, 122, -121, -108, -95, -82, -69, -56, -43, -30, -17, \
                        -4, 9, 22, 35, 48, 61, 74, 87, 100, 113, 126, -117, -104";
        let zeros32 = "0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0";
        let cases: [(Vec<u8>, String); 5] = [
            (
                vec![],
                "Expected exactly 16 bytes, but was [] of size 0".to_owned(),
            ),
            (
                vec![0xff, 0x7f, 0x80, 1],
                "Expected exactly 16 bytes, but was [-1, 127, -128, 1] of size 4".to_owned(),
            ),
            (
                pattern(32),
                format!("Expected exactly 16 bytes, but was [{listed32}] of size 32"),
            ),
            (
                vec![0; 33],
                format!("Expected exactly 16 bytes, but was [{zeros32}, ...] of size 33"),
            ),
            (
                pattern(40),
                format!("Expected exactly 16 bytes, but was [{listed32}, ...] of size 40"),
            ),
        ];
        for (bytes, expected) in cases {
            assert_eq!(uuid_from_byte_array(&bytes), Err(expected));
        }
        let sixteen = pattern(16);
        assert_eq!(
            uuid_from_byte_array(&sixteen).map(|u| *u.as_bytes()),
            Ok(<[u8; 16]>::try_from(sixteen.as_slice()).unwrap())
        );
    }
}
