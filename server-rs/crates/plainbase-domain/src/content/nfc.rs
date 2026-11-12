//! Port of `server/src/main/kotlin/com/plainbase/domain/content/Nfc.kt`.
//!
//! The single NFC (Normalization Form C) helper that ALL path code calls.
//!
//! Plainbase's boundary rule is "decode strictly precedes normalization" and "everything humans, files,
//! URLs, and agents see is NFC". To keep that rule honest there is exactly one normalization call site for
//! paths: this file. No other code may call `unicode_normalization` directly, so the Unicode data source can
//! be swapped here alone.
//!
//! NFC is idempotent: `Nfc::normalize(&Nfc::normalize(x)) == Nfc::normalize(x)`.

// hazard 4: provisional until D7. Kotlin uses `java.text.Normalizer`, whose tables come from the JDK's
// Unicode version. `unicode-normalization` 0.1.26 carries its own tables (it reports Unicode 18.0.0), so
// the two can differ on code points one side treats as unassigned. Every call goes through this file.
use unicode_normalization::UnicodeNormalization;

/// The Kotlin `object Nfc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Nfc;

impl Nfc {
    /// Returns `value` in Unicode Normalization Form C.
    pub fn normalize(value: &str) -> String {
        value.nfc().collect() // hazard 4: provisional until D7 (crate tables, not the JDK's)
    }

    /// True when `value` is already in NFC (normalization would be a no-op).
    pub fn is_normalized(value: &str) -> bool {
        // hazard 4: provisional until D7. `is_nfc` is the exact check, as `Normalizer.isNormalized` is.
        unicode_normalization::is_nfc(value)
    }

    /// Returns `value` in Unicode Normalization Form D (canonical decomposition). Path code stores and
    /// reads NFC; this exists only so the mirror's targeted stale-sibling sweep can name the ONE NFD-encoded
    /// raw file a canonically-equivalent re-upload can leave behind, without scanning the whole directory.
    /// Kept here so the normalizer still has exactly one call site.
    pub fn decompose(value: &str) -> String {
        value.nfd().collect() // hazard 4: provisional until D7 (crate tables, not the JDK's)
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
}
