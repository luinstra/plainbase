//! Port of `server/src/main/kotlin/com/plainbase/frameworks/objectstore/S3WireKey.kt`.

use plainbase_domain::content::{DecodeResult, PercentCoding};

use crate::ObjectStoreException;

/// Whole LIST keys encode separators too, unlike per-segment links. Decode only: the downstream
/// TreePath funnel owns traversal and containment checks. `+` stays literal and UTF-8 is strict.
#[derive(Debug)]
pub struct S3WireKey;

impl S3WireKey {
    const MAX_REFUSAL_CHARS: usize = 80;

    // hazard 11: Kotlin throws; ObjectContentStore.kt:548-554 contains it as a failed poll with no
    // mutation, and :664-666 wraps it as a boot refusal. Keep the capability error until those catches.
    pub fn decode(encoded: &str) -> Result<String, ObjectStoreException> {
        // hazard 9: reuse the domain's strict decode-once acceptance set, opting into encoded slashes.
        match PercentCoding::decode_once(encoded, true) {
            DecodeResult::Success(value) => Ok(value),
            DecodeResult::Failure(error) => {
                // Cap hostile response text so it cannot bloat logs.
                // hazard 1: Kotlin take(80) counts UTF-16 units, not bytes or Unicode scalar values.
                // Rust text replaces a lone surrogate if this cap splits a supplementary character.
                let prefix = String::from_utf16_lossy(
                    &encoded
                        .encode_utf16()
                        .take(Self::MAX_REFUSAL_CHARS)
                        .collect::<Vec<_>>(),
                );
                Err(ObjectStoreException::new(format!(
                    "undecodable ListObjectsV2 key '{prefix}' ({error})"
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_whole_key_whose_separators_and_hostile_bytes_are_percent_encoded_2f() {
        assert_eq!(
            S3WireKey::decode("dir%2Funicode%20%26%24key.md").unwrap(),
            "dir/unicode &$key.md"
        );
    }

    #[test]
    fn a_literal_stays_never_a_space_s3_emits_20_never() {
        assert_eq!(S3WireKey::decode("a+b%20c.md").unwrap(), "a+b c.md");
    }

    #[test]
    fn a_percent_encoded_multibyte_utf_8_sequence_round_trips() {
        assert_eq!(
            S3WireKey::decode("notes%2F%E3%82%AC.md").unwrap(),
            "notes/ガ.md"
        );
    }

    #[test]
    fn an_unescaped_key_with_no_percent_escapes_is_returned_verbatim() {
        assert_eq!(S3WireKey::decode("plain/key.md").unwrap(), "plain/key.md");
    }

    #[test]
    fn a_malformed_escape_refuses_with_object_store_exception_a_malformed_list_response() {
        assert!(S3WireKey::decode("bad%2").is_err());
    }

    #[test]
    fn a_lone_non_utf_8_escape_refuses_strict_utf_8_never_u_fffd() {
        assert!(S3WireKey::decode("bad%E9key").is_err());
    }

    #[test]
    fn never_a_plus_for_space_a_literal_plus_decodes_to_a_literal_plus_never_a_space() {
        assert_eq!(S3WireKey::decode("a+b.md").unwrap(), "a+b.md");
    }

    #[test]
    fn a_malformed_percent_escape_throws_object_store_exception_rather_than_admitting_a_guess() {
        assert!(S3WireKey::decode("bad%2.md").is_err());
    }

    #[test]
    fn refusal_text_keeps_the_decode_reason_and_caps_the_echo_in_utf16_units() {
        for (encoded, reason) in [("bad%2", "MALFORMED_ESCAPE"), ("bad%E9key", "INVALID_UTF8")] {
            assert_eq!(
                S3WireKey::decode(encoded).unwrap_err().to_string(),
                format!("undecodable ListObjectsV2 key '{encoded}' ({reason})")
            );
        }
        let prefix = "😀".repeat(40);
        let error = S3WireKey::decode(&format!("{prefix}SECRET%G1")).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("undecodable ListObjectsV2 key '{prefix}' (MALFORMED_ESCAPE)")
        );
        let prefix = format!("{}�", "x".repeat(79));
        let error = S3WireKey::decode(&format!("{}😀%G1", "x".repeat(79))).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("undecodable ListObjectsV2 key '{prefix}' (MALFORMED_ESCAPE)")
        );
    }
}
