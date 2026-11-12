//! Port of `server/src/main/kotlin/com/plainbase/domain/content/RawByteOrder.kt`.

use std::cmp::Ordering;

/// Lexicographic UNSIGNED-byte order over a name's UTF-8 bytes: the single deterministic, platform-stable
/// winner rule. "The entry whose raw on-disk name bytes sort first" means exactly this order in both
/// places the spec says it: the NFC path-collision policy (`LocalContentStore`) and the same-parent
/// slug-collision policy (`CanonicalUrlBuilder`).
///
/// Unsigned matters: a multi-byte UTF-8 lead byte (e.g. `0xC3` in NFC `é`) must sort AFTER every ASCII
/// byte, which a signed comparison would invert.
///
/// Kotlin passes the object itself as a `Comparator<String>`; here the comparison is the associated
/// function, used as `sort_by(|a, b| RawByteOrder::compare(a, b))`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RawByteOrder;

impl RawByteOrder {
    // hazard 2: deliberately NOT Kotlin `String.compareTo` (UTF-16 units, `kt::cmp_utf16`). Kotlin uses
    // `Arrays.compareUnsigned` over UTF-8 bytes, which is byte-slice order: unsigned, and a proper prefix
    // sorts first. hazard 9: Kotlin's `toByteArray(UTF_8)` would turn an unpaired surrogate into `?`;
    // `&str` cannot hold one, so `as_bytes` is the exact UTF-8.
    pub fn compare(a: &str, b: &str) -> Ordering {
        a.as_bytes().cmp(b.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_byte_order_compares_filename_bytes_as_unsigned_the_b3_a4_winner_rule() {
        // NFC 'é' = 0xC3 0xA9; NFD 'e' + combining = 0x65 0xCC 0x81. At the first differing byte unsigned
        // 0x65 < 0xC3, so NFD sorts FIRST. A signed comparison would flip it.
        let nfc = "r\u{00e9}union.md";
        let nfd = "re\u{0301}union.md";
        assert_eq!(RawByteOrder::compare(nfd, nfc), Ordering::Less);
        assert_eq!(RawByteOrder::compare(nfc, nfd), Ordering::Greater);
    }

    #[test]
    fn a_proper_prefix_sorts_first_and_supplementary_characters_sort_by_bytes() {
        assert_eq!(RawByteOrder::compare("a", "ab"), Ordering::Less);
        assert_eq!(RawByteOrder::compare("ab", "ab"), Ordering::Equal);
        // U+10000 is F0 90 80 80 and U+FFFF is EF BF BF: bytes put U+10000 last, UTF-16 units first.
        assert_eq!(
            RawByteOrder::compare("\u{10000}", "\u{FFFF}"),
            Ordering::Greater
        );
    }
}
