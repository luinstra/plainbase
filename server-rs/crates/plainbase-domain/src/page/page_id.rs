//! A page's stable UUID identity.

use uuid::Uuid;

use crate::uuid_id::uuid_id;

/// A page's stable identity: a [`Uuid`] carried as canonical lowercase hyphenated text and 16 raw bytes.
///
/// Version-agnostic by owner ruling: identity is the UUID value itself; the version nibble is mere
/// provenance (an imported tree may legitimately carry v4 or v5 ids). Uniqueness is the contract.
///
/// Parsing accepts the standard 36-character hyphenated form and the 32-character hex form and returns
/// `None` for anything else. Non-UUID text is therefore `None` here and surfaces as page_not_found (not
/// a parse error) when absent from the index. [`PageId::value`] is always lowercase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageId {
    uuid: Uuid,
}

uuid_id!(PageId, PageIdError);

/// Why text or bytes are not a [`PageId`]. The messages keep Plainbase 0.7's wording.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PageIdError {
    /// `require` was given text that [`PageId::of`] rejects.
    #[error("not a valid UUID: '{0}'")]
    InvalidUuid(String),
    /// `from_byte_array` was given other than 16 bytes. The payload is the message from
    /// `compat::uuid_from_byte_array`.
    #[error("{0}")]
    WrongByteCount(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const CANONICAL: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    #[test]
    fn borrowed_uuid_is_the_stored_identity() {
        let id = PageId::require(CANONICAL).unwrap();
        assert!(std::ptr::eq(id.as_uuid(), &id.uuid));
        assert_eq!(*id.as_uuid(), id.uuid());
    }

    #[test]
    fn canonical_shape_v7_id_parses_and_round_trips_lowercase() {
        let id = PageId::of(CANONICAL).unwrap();
        assert_eq!(id.value(), CANONICAL);
        assert_eq!(id.to_string(), CANONICAL);
    }

    #[test]
    fn uppercase_input_parses_to_the_same_id_and_emits_lowercase_a4() {
        let upper = CANONICAL.to_ascii_uppercase();
        let id = PageId::of(&upper).unwrap();
        assert_eq!(id.value(), CANONICAL);
        assert_eq!(id, PageId::require(CANONICAL).unwrap());
    }

    #[test]
    fn a_well_formed_v4_id_is_accepted_as_valid_identity_version_agnostic_owner_ruling() {
        let v4 = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
        let id = PageId::of(v4).unwrap();
        // The version nibble is 4: accepted regardless; uniqueness is the contract, version is provenance.
        assert_eq!(id.value().as_bytes()[14], b'4');
    }

    #[test]
    fn a_value_lenient_uuid_parsers_accept_but_the_canonical_shape_rejects_is_treated_as_absent() {
        // `1-1-1-1-1` is accepted by lenient UUID parsers but is not canonical 8-4-4-4-12.
        assert_eq!(PageId::of("1-1-1-1-1"), None);
    }

    #[test]
    fn non_canonical_shapes_are_rejected() {
        assert_eq!(PageId::of(""), None);
        assert_eq!(PageId::of("not-a-uuid"), None);
        assert_eq!(PageId::of("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5"), None); // 11-char tail
        assert_eq!(PageId::of("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5az"), None); // trailing junk
        assert_eq!(PageId::of(" 0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a"), None); // leading space
    }

    // A Rust identifier cannot start with a digit, hence the leading underscore before "16".
    #[test]
    fn _16_byte_blob_round_trip_is_the_identity_msb_lsb_big_endian() {
        let id = PageId::require(CANONICAL).unwrap();
        let bytes = id.to_byte_array();
        assert_eq!(bytes.len(), 16);
        // First 8 bytes are the most-significant bits big-endian, last 8 the least-significant.
        assert_eq!(bytes[0], 0x01);
        assert_eq!(bytes[1], 0x97);
        assert_eq!(bytes[15], 0x5a);
        assert_eq!(PageId::from_byte_array(&bytes).unwrap(), id);
    }

    #[test]
    fn from_byte_array_rejects_a_non_16_byte_input() {
        assert!(PageId::from_byte_array(&[0; 15]).is_err());
    }

    // The acceptance set and the byte-count messages are tested where they are implemented, in `compat`;
    // these pin that `PageId` passes them through.

    #[test]
    fn errors_carry_the_recorded_messages() {
        // Expected messages recorded from Plainbase 0.7.
        assert_eq!(
            PageId::require("nope").unwrap_err().to_string(),
            "not a valid UUID: 'nope'"
        );
        assert_eq!(
            PageId::from_byte_array(&[0xff, 0x7f, 0x80, 1])
                .unwrap_err()
                .to_string(),
            "Expected exactly 16 bytes, but was [-1, 127, -128, 1] of size 4"
        );
        assert_eq!(
            PageId::from_byte_array(&[0; 33]).unwrap_err().to_string(),
            "Expected exactly 16 bytes, but was [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, \
             0, 0, 0, 0, 0, 0, 0, 0, 0, 0, ...] of size 33"
        );
    }

    /// A known UUID encodes to exactly its msb||lsb big-endian 16 bytes, the stored BLOB form.
    #[test]
    fn a_known_uuid_is_exactly_its_msb_lsb_big_endian_16_bytes() {
        let id = PageId::require("00112233-4455-6677-8899-aabbccddeeff").unwrap();
        assert_eq!(
            id.to_byte_array(),
            [
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
                0xee, 0xff
            ]
        );
    }

    /// The deterministic 32-hex overlap witness is a page id, which is why the root-name guard rejects it.
    #[test]
    fn the_32_hex_overlap_witness_is_a_page_id() {
        assert_eq!(
            PageId::of(&"a".repeat(32)).map(PageId::value).as_deref(),
            Some("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")
        );
    }

    proptest! {
        /// Every 32-hex shape (`[0-9a-f]{32}`) is a page id, which is why the root-name guard rejects them all.
        #[test]
        fn every_generated_32_hex_string_is_a_page_id(hex32 in "[0-9a-f]{32}") {
            prop_assert!(PageId::of(&hex32).is_some());
        }

        /// The bytes are msb||lsb for arbitrary UUIDs (two arbitrary `i64` halves), and decoding them gives the
        /// id back.
        #[test]
        fn bytes_equal_msb_lsb_for_arbitrary_uuids_and_decode_is_the_inverse(msb: i64, lsb: i64) {
            let id = PageId::of_uuid(Uuid::from_u64_pair(msb as u64, lsb as u64));
            let bytes = id.to_byte_array();
            let expected = [msb.to_be_bytes(), lsb.to_be_bytes()].concat();
            prop_assert_eq!(bytes.as_slice(), expected.as_slice());
            prop_assert_eq!(PageId::from_byte_array(&bytes), Ok(id));
        }

        #[test]
        fn every_uuid_round_trips_through_both_text_forms_in_either_case(bits: u128) {
            let uuid = Uuid::from_u128(bits);
            let id = PageId::of_uuid(uuid);
            let hyphenated = uuid.hyphenated().to_string();
            let simple = uuid.simple().to_string();
            prop_assert_eq!(id.value(), hyphenated.clone());
            for text in [hyphenated.clone(), hyphenated.to_ascii_uppercase(), simple.clone(), simple.to_ascii_uppercase()] {
                prop_assert_eq!(PageId::of(&text), Some(id));
            }
        }
    }
}
