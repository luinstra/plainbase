//! The unsigned UTF-8 byte order used to sort names deterministically.

use std::cmp::Ordering;

/// Lexicographic UNSIGNED-byte order over a name's UTF-8 bytes: the single deterministic, platform-stable
/// winner rule. "The entry whose raw on-disk name bytes sort first" means exactly this order in both
/// places the spec says it: the NFC path-collision policy (`LocalContentStore`) and the same-parent
/// slug-collision policy (`CanonicalUrlBuilder`).
///
/// Unsigned matters: a multi-byte UTF-8 lead byte (e.g. `0xC3` in NFC `é`) must sort AFTER every ASCII
/// byte, which a signed comparison would invert.
///
/// Use it as `sort_by(|a, b| RawByteOrder::compare(a, b))`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RawByteOrder;

impl RawByteOrder {
    // Unsigned UTF-8 byte order: a proper prefix sorts first. UTF-16 order (`compat::cmp_utf16`) would
    // differ once a supplementary character meets U+E000 to U+FFFF.
    pub fn compare(a: &str, b: &str) -> Ordering {
        a.as_bytes().cmp(b.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_byte_order_compares_filename_bytes_as_unsigned_so_nfd_reunion_md_sorts_before_nfc() {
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
