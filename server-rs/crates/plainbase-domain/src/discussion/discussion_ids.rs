//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionIds.kt`.

use uuid::Uuid;

use crate::kt;
use crate::uuid_id::uuid_id;

const CANONICAL_UUID_LENGTH: usize = 36;
const UUID_VERSION_INDEX: usize = 14;
const UUID_VARIANT_INDEX: usize = 19;

/// A discussion identity encoded as canonical lowercase hyphenated UUIDv7 text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionId {
    uuid: Uuid,
}

uuid_id!(
    DiscussionId,
    DiscussionIdError,
    v7(parse_canonical_v7, has_v7_version_and_variant)
);

/// A comment identity encoded as canonical lowercase hyphenated UUIDv7 text, distinct from [`DiscussionId`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommentId {
    uuid: Uuid,
}

uuid_id!(
    CommentId,
    CommentIdError,
    v7(parse_canonical_v7, has_v7_version_and_variant)
);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscussionIdError {
    #[error("not a valid discussion id: '{0}'")]
    NotValid(String),
    #[error("not a canonical UUIDv7 discussion id: '{0}'")]
    NotCanonicalV7(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommentIdError {
    #[error("not a valid comment id: '{0}'")]
    NotValid(String),
    #[error("not a canonical UUIDv7 comment id: '{0}'")]
    NotCanonicalV7(String),
}

/// Kotlin `parseCanonicalV7`: accepts only the text Kotlin's `toString` would produce.
fn parse_canonical_v7(text: &str) -> Option<Uuid> {
    if !has_v7_version_and_variant(text) || !is_canonical_hex_form(text) {
        return None;
    }
    // hazard 9: `Uuid::parse_str` also takes braced, URN, simple and uppercase text. The hand check above has
    // already rejected those forms, so the parser only ever sees 8-4-4-4-12 lowercase hex.
    let uuid = Uuid::parse_str(text).ok()?;
    (uuid.to_string() == text).then_some(uuid)
}

/// The text shape Kotlin accepts: 36 bytes, hyphens at 8, 13, 18 and 23, lowercase hex elsewhere.
// A byte check, not a port of Kotlin `length`: every accepted byte is ASCII, so 36 bytes are 36 UTF-16 units.
fn is_canonical_hex_form(text: &str) -> bool {
    text.len() == CANONICAL_UUID_LENGTH
        && text.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        })
}

/// Kotlin `hasV7VersionAndVariant`.
// hazard 1: Kotlin `length` and `text[i]` count UTF-16 units. This counts and reads the same units, so it agrees with
// Kotlin on any text and cannot panic. A surrogate unit has no `char` and compares as `None`; Kotlin rejects it too.
fn has_v7_version_and_variant(text: &str) -> bool {
    let unit_at = |index| {
        text.encode_utf16()
            .nth(index)
            .and_then(|unit| char::from_u32(u32::from(unit)))
    };
    kt::utf16_len(text) == CANONICAL_UUID_LENGTH
        && unit_at(UUID_VERSION_INDEX) == Some('7')
        && unit_at(UUID_VARIANT_INDEX).is_some_and(|c| "89ab".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::any::Any;

    const TEXT: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    #[test]
    fn borrowed_uuid_is_the_stored_identity() {
        let id = DiscussionId::require(TEXT).unwrap();
        assert!(std::ptr::eq(id.as_uuid(), &id.uuid));
        assert_eq!(*id.as_uuid(), id.uuid());
        let id = CommentId::require(TEXT).unwrap();
        assert!(std::ptr::eq(id.as_uuid(), &id.uuid));
        assert_eq!(*id.as_uuid(), id.uuid());
    }

    #[test]
    fn a_canonical_v7_id_is_accepted_by_both_factories() {
        let discussion = DiscussionId::of(TEXT).expect("canonical v7 text");
        let comment = CommentId::of(TEXT).expect("canonical v7 text");
        let parsed = Uuid::parse_str(TEXT).expect("valid uuid");
        assert_eq!(DiscussionId::from_uuid(parsed).expect("v7").value(), TEXT);
        assert_eq!(CommentId::from_uuid(parsed).expect("v7").value(), TEXT);
        assert_eq!(discussion.value(), TEXT);
        assert_eq!(comment.value(), TEXT);
    }

    #[test]
    fn a_parsed_uppercase_v7_is_accepted_and_normalized() {
        let parsed = Uuid::parse_str(&TEXT.to_ascii_uppercase()).expect("valid uuid");
        assert_eq!(DiscussionId::from_uuid(parsed).expect("v7").value(), TEXT);
        assert_eq!(CommentId::from_uuid(parsed).expect("v7").value(), TEXT);
    }

    #[test]
    fn non_canonical_text_is_rejected() {
        assert_eq!(DiscussionId::of(&TEXT.to_ascii_uppercase()), None);
        assert_eq!(CommentId::of(&TEXT.to_ascii_uppercase()), None);
        assert_eq!(DiscussionId::of(&TEXT.replace('-', "")), None);
        assert_eq!(CommentId::of(&TEXT.replace('-', "")), None);
    }

    #[test]
    fn wrong_version_or_variant_is_rejected_by_both_factories() {
        let invalid = [
            "0197a3f2-8c4d-4e91-b3a2-4f8e9d1c6b5a",
            "00000000-0000-7000-0000-000000000000",
            "0197a3f2-8c4d-7e91-c3a2-4f8e9d1c6b5a",
        ];
        for value in invalid {
            assert_eq!(DiscussionId::of(value), None);
            assert_eq!(CommentId::of(value), None);
            let parsed = Uuid::parse_str(value).expect("valid uuid");
            let discussion = DiscussionId::from_uuid(parsed).expect_err("not v7 with RFC variant");
            assert_eq!(
                discussion.to_string(),
                format!("not a canonical UUIDv7 discussion id: '{value}'")
            );
            let comment = CommentId::from_uuid(parsed).expect_err("not v7 with RFC variant");
            assert_eq!(
                comment.to_string(),
                format!("not a canonical UUIDv7 comment id: '{value}'")
            );
        }
    }

    #[test]
    fn discussion_and_comment_ids_are_distinct_types() {
        let discussion_id = DiscussionId::require(TEXT).expect("canonical v7 text");
        let comment_id = CommentId::require(TEXT).expect("canonical v7 text");
        assert_eq!(discussion_id.value(), comment_id.value());
        // Kotlin's `shouldNotBe` across the two types is replaced, not ported: Rust rejects that comparison at
        // compile time, so the cross-type inequality is a compile-time guarantee. The downcast below only pins that
        // a discussion id is not a comment id, and proves nothing about equality.
        assert!(
            (&discussion_id as &dyn Any)
                .downcast_ref::<CommentId>()
                .is_none()
        );
    }

    #[test]
    fn text_forms_that_uuid_parse_accepts_are_rejected_before_parsing() {
        let simple = TEXT.replace('-', "");
        let braced = format!("{{{TEXT}}}");
        let urn = format!("urn:uuid:{TEXT}");
        for value in [simple.as_str(), braced.as_str(), urn.as_str()] {
            assert!(
                Uuid::parse_str(value).is_ok(),
                "fixture must be a form uuid accepts: {value}"
            );
            assert_eq!(DiscussionId::of(value), None);
            assert_eq!(CommentId::of(value), None);
        }
    }

    #[test]
    fn version_and_variant_are_read_at_utf16_indexes() {
        // 36 UTF-16 units in 37 bytes, with '7' at unit 14 and 'b' at unit 19, as Kotlin indexes them.
        let accented = format!("é{}", &TEXT[1..]);
        assert!(has_v7_version_and_variant(&accented));
        assert_eq!(DiscussionId::of(&accented), None);
        // One supplementary character is two units.
        let emoji = format!("\u{1F600}{}", &TEXT[2..]);
        assert!(has_v7_version_and_variant(&emoji));
        assert_eq!(CommentId::of(&emoji), None);
        // 36 bytes, '7' at byte 14 and 'b' at byte 19, but only 35 units.
        assert!(!has_v7_version_and_variant(&format!("é{}", &TEXT[2..])));
    }

    #[test]
    fn require_error_message_matches_kotlin() {
        let err = DiscussionId::require("nope").expect_err("not a uuid");
        assert_eq!(err.to_string(), "not a valid discussion id: 'nope'");
        let err = CommentId::require("nope").expect_err("not a uuid");
        assert_eq!(err.to_string(), "not a valid comment id: 'nope'");
    }
}
