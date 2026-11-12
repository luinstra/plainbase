//! Port of `server/src/main/kotlin/com/plainbase/domain/content/Nfc.kt`.
//!
//! The single NFC (Normalization Form C) helper that ALL path code calls.
//!
//! Plainbase's boundary rule is "decode strictly precedes normalization" and "everything humans, files,
//! URLs, and agents see is NFC". To keep that rule honest there is exactly one normalization call site for
//! paths: this file. No other code may call `icu_normalizer` directly, so the Unicode data source can be
//! swapped here alone.
//!
//! NFC is idempotent: `Nfc::normalize(&Nfc::normalize(x)) == Nfc::normalize(x)`.

// hazard 4: Kotlin uses `java.text.Normalizer`, whose tables are the JDK's (Unicode 16.0 on JDK 25).
// `icu_normalizer` 2.0.x carries compiled Unicode 16.0 data and matches the JDK on every scalar value and on
// NormalizationTest 16.0. API and data crates are pinned exactly in Cargo.toml. A newer ICU4X carries newer data
// and moves NFC for sequences that hold newly assigned marks, so moving the pin changes stored paths.
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

/// The Kotlin `object Nfc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Nfc;

impl Nfc {
    /// Returns `value` in Unicode Normalization Form C.
    pub fn normalize(value: &str) -> String {
        // hazard 4: `Normalizer.normalize(NFC)` on the JDK's Unicode 16.0; the pinned ICU4X data is the same version.
        ComposingNormalizerBorrowed::new_nfc()
            .normalize(value)
            .into_owned()
    }

    /// True when `value` is already in NFC (normalization would be a no-op).
    pub fn is_normalized(value: &str) -> bool {
        // hazard 4: the exact check on Unicode 16.0, as `Normalizer.isNormalized` is, not a quick-check "maybe".
        ComposingNormalizerBorrowed::new_nfc().is_normalized(value)
    }

    /// Returns `value` in Unicode Normalization Form D (canonical decomposition). Path code stores and
    /// reads NFC; this exists only so the mirror's targeted stale-sibling sweep can name the ONE NFD-encoded
    /// raw file a canonically-equivalent re-upload can leave behind, without scanning the whole directory.
    /// Kept here so the normalizer still has exactly one call site.
    pub fn decompose(value: &str) -> String {
        // hazard 4: `Normalizer.normalize(NFD)` on the JDK's Unicode 16.0; the pinned ICU4X data is the same version.
        DecomposingNormalizerBorrowed::new_nfd()
            .normalize(value)
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Non-ASCII inputs use \u escapes so an editor cannot silently re-normalize them.
    const NFD: &str = "re\u{0301}union";
    const NFC: &str = "r\u{00e9}union";

    #[test]
    fn nfd_maps_to_nfc() {
        assert_eq!(Nfc::normalize(NFD), NFC);
    }

    #[test]
    fn normalize_is_idempotent() {
        let once = Nfc::normalize(NFD);
        let twice = Nfc::normalize(&once);
        assert_eq!(twice, once);
        assert_eq!(twice, NFC);
    }

    #[test]
    fn already_nfc_text_is_unchanged() {
        assert_eq!(Nfc::normalize(NFC), NFC);
    }

    #[test]
    fn is_normalized_distinguishes_nfc_from_nfd() {
        assert!(Nfc::is_normalized(NFC));
        assert!(!Nfc::is_normalized(NFD));
    }

    #[test]
    fn combining_mark_with_no_precomposed_form_is_nfc_stable() {
        // q + U+0303 COMBINING TILDE: no precomposed form exists.
        let q_tilde = "q\u{0303}";
        assert_eq!(Nfc::normalize(q_tilde), q_tilde);
        assert!(Nfc::is_normalized(q_tilde));
    }

    #[test]
    fn ascii_is_untouched() {
        assert_eq!(Nfc::normalize("guides/setup"), "guides/setup");
    }

    #[test]
    fn decompose_inverts_a_precomposed_character() {
        assert_eq!(Nfc::decompose(NFC), NFD);
    }

    #[test]
    fn normalization_matches_the_jdk_on_unicode_16() {
        // Expected values from `java.text.Normalizer` on GraalVM CE 25.3.4.1 (JDK 25.0.4.1, Unicode 16.0),
        // through the server's own `Nfc` object. Columns: input, NFC, NFD, isNormalized(NFC).
        let cases: &[(&str, &str, &str, bool)] = &[
            // Hangul: a syllable decomposes to L V T jamo and an L V T sequence composes back.
            ("\u{AC01}", "\u{AC01}", "\u{1100}\u{1161}\u{11A8}", true),
            (
                "\u{1100}\u{1161}\u{11A8}",
                "\u{AC01}",
                "\u{1100}\u{1161}\u{11A8}",
                false,
            ),
            // Composition exclusion: U+0958 decomposes and never recomposes.
            ("\u{0958}", "\u{0915}\u{093C}", "\u{0915}\u{093C}", false),
            // Singletons: ANGSTROM SIGN and OHM SIGN map to the letters.
            ("\u{212B}", "\u{00C5}", "A\u{030A}", false),
            ("\u{2126}", "\u{03A9}", "\u{03A9}", false),
            // Canonical reordering: ccc 230 then ccc 220 swaps, and the dot below composes first.
            (
                "a\u{0301}\u{0323}",
                "\u{1EA1}\u{0301}",
                "a\u{0323}\u{0301}",
                false,
            ),
            // Two marks of one class keep their order; only the first composes.
            (
                "e\u{0301}\u{0300}",
                "\u{00E9}\u{0300}",
                "e\u{0301}\u{0300}",
                false,
            ),
            // A supplementary decomposition (Kaithi) and its composition.
            ("\u{1109A}", "\u{1109A}", "\u{11099}\u{110BA}", true),
            (
                "\u{11099}\u{110BA}",
                "\u{1109A}",
                "\u{11099}\u{110BA}",
                false,
            ),
            // U+0344 decomposes to two marks.
            ("\u{0344}", "\u{0308}\u{0301}", "\u{0308}\u{0301}", false),
            // Marks new in Unicode 17 and 18 are unassigned to the JDK, so they get class 0 and stay put.
            (
                "\u{1AEA}\u{05C8}",
                "\u{1AEA}\u{05C8}",
                "\u{1AEA}\u{05C8}",
                true,
            ),
            (
                "a\u{1ACF}\u{0301}",
                "a\u{1ACF}\u{0301}",
                "a\u{1ACF}\u{0301}",
                true,
            ),
        ];
        for (input, nfc, nfd, is_nfc) in cases {
            assert_eq!(Nfc::normalize(input), *nfc, "NFC of {input:?}");
            assert_eq!(Nfc::decompose(input), *nfd, "NFD of {input:?}");
            assert_eq!(
                Nfc::is_normalized(input),
                *is_nfc,
                "isNormalized of {input:?}"
            );
        }
    }
}
