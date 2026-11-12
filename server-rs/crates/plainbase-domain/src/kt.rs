//! Kotlin-compatible text helpers.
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
}
