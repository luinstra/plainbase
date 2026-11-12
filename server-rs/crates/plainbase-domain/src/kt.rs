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

/// Kotlin `String.toIntOrNull()`.
// shortcut: ASCII digits only. Kotlin also accepts other Unicode decimal digits. Replace with the Kotlin
// digit table before any caller parses untrusted text that could carry them.
pub fn to_int_or_null(s: &str) -> Option<i32> {
    s.parse().ok()
}

/// Kotlin `String.toLongOrNull()`.
// shortcut: ASCII digits only, as `to_int_or_null`.
pub fn to_long_or_null(s: &str) -> Option<i64> {
    s.parse().ok()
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
        assert_eq!(to_int_or_null("2147483648"), None);
        assert_eq!(to_int_or_null(" 1"), None);
        assert_eq!(to_int_or_null(""), None);
        assert_eq!(to_long_or_null("9223372036854775807"), Some(i64::MAX));
    }
}
