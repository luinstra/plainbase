//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/CanonicalIds.kt`.

/// Shared strict boundary shape for the two canonical hyphenated UUID consumers.
#[derive(Debug)]
pub struct CanonicalIdPattern;

impl CanonicalIdPattern {
    // hazard 7: Kotlin Regex.matches consumes the whole string, with ASCII hex ranges only.
    // hazard 9: Do not use the more permissive domain UUID parser at this boundary.
    // hazard 1: Kotlin counts UTF-16 units; every accepted unit is ASCII, so byte length
    // and byte positions agree.
    pub fn matches(&self, raw: &str) -> bool {
        raw.len() == 36
            && raw.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
    }
}

static CANONICAL_UUID: CanonicalIdPattern = CanonicalIdPattern;

// hazard 13: Kotlin aliases the same Regex instance for page and proposal identity checks.
pub const CANONICAL_PAGE_ID: &CanonicalIdPattern = &CANONICAL_UUID;
pub const CANONICAL_PROPOSAL_ID: &CanonicalIdPattern = &CANONICAL_UUID;

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::page::{PageId, ProposalId};

    #[test]
    fn canonical_id_grammar_accepts_uppercase_hyphenated_and_rejects_compact_malformed_forms() {
        let uppercase = "0197A3F2-8C4D-7E91-B3A2-4F8E9D1C6B5A";
        let compact = "0197a3f28c4d7e91b3a24f8e9d1c6b5a";
        assert!(CANONICAL_PAGE_ID.matches(uppercase));
        assert!(CANONICAL_PROPOSAL_ID.matches(uppercase));
        for value in [compact, "1-1-1-1-1", "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5z"] {
            assert!(!CANONICAL_PAGE_ID.matches(value));
            assert!(!CANONICAL_PROPOSAL_ID.matches(value));
        }
        assert!(std::ptr::eq(CANONICAL_PAGE_ID, CANONICAL_PROPOSAL_ID));
    }

    #[test]
    fn canonical_shape_is_ascii_whole_string_and_version_agnostic() {
        for valid in [
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "a3bb189e-8bf9-4888-9912-ace4e6543002",
            "00000000-0000-0000-0000-000000000000",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
        ] {
            assert!(CANONICAL_PAGE_ID.matches(valid));
            assert!(CANONICAL_PROPOSAL_ID.matches(valid));
            assert!(PageId::of(valid).is_some());
            assert!(ProposalId::of(valid).is_some());
            for invalid in [
                format!(" {valid}"),
                format!("{valid}\n"),
                format!("x{valid}x"),
            ] {
                assert!(!CANONICAL_PAGE_ID.matches(&invalid));
            }
        }
        for invalid in [
            "",
            "0197a3f2_8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "０197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5é",
            "{0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a}",
            "urn:uuid:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
        ] {
            assert!(!CANONICAL_PAGE_ID.matches(invalid));
            assert!(!CANONICAL_PROPOSAL_ID.matches(invalid));
        }
    }

    #[test]
    fn canonical_ascii_mutations_match_the_jvm_regex() {
        let valid = b"0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
        let mut accepted = 0;
        for index in 0..valid.len() {
            for byte in 0..128 {
                let mut candidate = *valid;
                candidate[index] = byte;
                let candidate = std::str::from_utf8(&candidate).unwrap();
                let expected = match index {
                    8 | 13 | 18 | 23 => byte == b'-',
                    _ => b"0123456789abcdefABCDEF".contains(&byte),
                };
                assert_eq!(
                    CANONICAL_PAGE_ID.matches(candidate),
                    expected,
                    "{candidate:?}"
                );
                assert_eq!(
                    CANONICAL_PROPOSAL_ID.matches(candidate),
                    expected,
                    "{candidate:?}"
                );
                accepted += usize::from(expected);
            }
        }
        // The compiled Kotlin regex accepted these same 708 of 4,608 mutations.
        assert_eq!(accepted, 708);
    }

    #[test]
    fn canonical_id_is_exactly_thirty_six_bytes() {
        let valid = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
        assert!(CANONICAL_PAGE_ID.matches(valid));
        for extended in [format!("{valid}0"), format!("0{valid}")] {
            assert!(!CANONICAL_PAGE_ID.matches(&extended));
            assert!(!CANONICAL_PROPOSAL_ID.matches(&extended));
        }
    }
}
