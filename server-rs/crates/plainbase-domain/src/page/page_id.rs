//! Port of `server/src/main/kotlin/com/plainbase/domain/page/PageId.kt`.

use std::fmt;

use uuid::Uuid;

use crate::kt;

/// A page's stable identity: a [`Uuid`] carried as canonical lowercase hyphenated text and 16 raw bytes.
///
/// Version-agnostic by owner ruling: identity is the UUID value itself; the version nibble is mere
/// provenance (an imported tree may legitimately carry v4 or v5 ids). Uniqueness is the contract.
///
/// Parsing accepts the standard 36-character hyphenated form and the 32-character hex form and returns
/// `None` for anything else. Non-UUID text is therefore `None` here and surfaces as page_not_found (not
/// a parse error) when absent from the index. [`PageId::value`] is always lowercase.
// hazard 13: Kotlin's `@file:OptIn(ExperimentalUuidApi::class)` has no counterpart, and its hand-written
// equals/hashCode over `uuid` become these derives.
// hazard 14: Kotlin's hashCode is `uuid.hashCode()`, an Int. Its value is never observable (page ids key
// lookup-only hash maps), so the derived Hash replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageId {
    uuid: Uuid,
}

impl PageId {
    /// Parses `text` as a [`PageId`], or returns `None` when it is not a recognizable UUID string.
    // hazard 9: Kotlin `Uuid.parseOrNull` acceptance is preserved by `kt::uuid_parse_or_null`.
    pub fn of(text: &str) -> Option<Self> {
        kt::uuid_parse_or_null(text).map(Self::of_uuid)
    }

    /// Like [`PageId::of`] but fails on unparseable input.
    // hazard 11: Kotlin throws IllegalArgumentException. Its one request caller, PlainbaseMcpServer.kt:273,
    // calls it only after CANONICAL_PAGE_ID (CanonicalIds.kt:4, the 36-character form) matched, so it cannot
    // throw there; NativeSpike.kt:363 passes constant ids.
    pub fn require(text: &str) -> Result<Self, PageIdError> {
        Self::of(text).ok_or_else(|| PageIdError::InvalidUuid(text.to_owned()))
    }

    /// Wraps an already-constructed `uuid` (for example a UUIDv7 id provider's output). Kotlin's
    /// `PageId.of(uuid)` overload.
    pub fn of_uuid(uuid: Uuid) -> Self {
        Self { uuid }
    }

    /// Decodes 16 raw `msb||lsb` big-endian `bytes` (the at-rest BLOB form) into a [`PageId`].
    // hazard 9: Kotlin `Uuid.fromByteArray`, reproduced with its message in `kt::uuid_from_byte_array`.
    // hazard 11: Kotlin throws IllegalArgumentException for a stored BLOB that is not 16 bytes, and no
    // caller catches it locally: PageIdColumnAdapter.kt:14 (the SQLDelight decode) and
    // Fts5SearchProvider.kt:135 and :201 let it out of the query. A search hit (:201) reaches
    // KtorServer.kt:605's catch-all as a 500 `internal_error`, or PlainbaseMcpServer.kt:346-354 as MCP
    // `internal`. `indexedState` (:135) under search sync is contained by IndexBuilder.kt:663-671, which logs
    // it and keeps the published snapshot; under the admin reindex (IndexBuilder.kt:588-592 from
    // GuardedMutatingFacade.kt:630, which frees its single-flight flag in a finally) it reaches
    // KtorServer.kt:605. Not traced further: the CLI reindex (ReindexCommand.kt:212) and the callers of the
    // repository reads that decode through the column adapter.
    pub fn from_byte_array(bytes: &[u8]) -> Result<Self, PageIdError> {
        kt::uuid_from_byte_array(bytes)
            .map(Self::of_uuid)
            .map_err(PageIdError::WrongByteCount)
    }

    /// The underlying UUID; the canonical lowercase text is [`PageId::value`], the 16 raw bytes are
    /// [`PageId::to_byte_array`].
    pub fn uuid(self) -> Uuid {
        self.uuid
    }

    /// The canonical lowercase hyphenated text form.
    pub fn value(self) -> String {
        self.to_string()
    }

    /// The 16 raw bytes, `msb||lsb` big-endian: the at-rest BLOB form.
    // hazard 9: `Uuid::as_bytes` is RFC byte order, which is Kotlin's `toByteArray` msb||lsb big-endian.
    pub fn to_byte_array(self) -> [u8; 16] {
        *self.uuid.as_bytes()
    }
}

/// Kotlin `toString()`: the canonical lowercase hyphenated text, as [`PageId::value`].
impl fmt::Display for PageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `Uuid`'s Display is the lowercase hyphenated form, Kotlin `Uuid.toString()` (checked against
        // kotlin-stdlib 2.4.20).
        fmt::Display::fmt(&self.uuid, f)
    }
}

/// Why text or bytes are not a [`PageId`]. Each message is the Kotlin exception message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PageIdError {
    /// `require` was given text that [`PageId::of`] rejects.
    #[error("not a valid UUID: '{0}'")]
    InvalidUuid(String),
    /// `from_byte_array` was given other than 16 bytes. The payload is the Kotlin stdlib's message, from
    /// `kt::uuid_from_byte_array`.
    #[error("{0}")]
    WrongByteCount(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const CANONICAL: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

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
    fn a_value_uuid_from_string_accepts_but_the_canonical_shape_rejects_is_treated_as_absent_a4() {
        // `1-1-1-1-1` is accepted by the JDK's lenient `UUID.fromString` but is not canonical 8-4-4-4-12.
        // The Kotlin test's JDK leniency probe has no Rust counterpart.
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

    // The tests below are not in the Kotlin suite. The acceptance set and the stdlib messages are tested
    // where they are implemented, in `kt`; these pin that `PageId` passes them through.

    #[test]
    fn errors_carry_the_kotlin_messages() {
        // Expected messages from kotlin-stdlib 2.4.20 `Uuid.fromByteArray` and the Kotlin `require` text.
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

    /// The `PageId` half of PageIdColumnAdapterTest's "a known UUID encodes to exactly its msb||lsb
    /// big-endian 16 bytes", with its input. The adapter itself is not ported yet.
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

    /// The `PageId` half of RootNameIdOverlapTest's "the deterministic 32-hex overlap witness is rejected":
    /// the root-name guard rejects this witness because it is a page id. `RootName` is not ported yet.
    #[test]
    fn the_32_hex_overlap_witness_is_a_page_id() {
        assert_eq!(
            PageId::of(&"a".repeat(32)).map(PageId::value).as_deref(),
            Some("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")
        );
    }

    proptest! {
        /// The `PageId` half of RootNameIdOverlapTest's "every generated 32-hex page-id shape is rejected as a
        /// root name", with its generator (`[0-9a-f]{32}`).
        #[test]
        fn every_generated_32_hex_string_is_a_page_id(hex32 in "[0-9a-f]{32}") {
            prop_assert!(PageId::of(&hex32).is_some());
        }

        /// The `PageId` half of PageIdColumnAdapterTest's "encode equals msb||lsb for arbitrary UUIDs and
        /// decode(encode) is the identity", with its generators (two arbitrary longs).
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
