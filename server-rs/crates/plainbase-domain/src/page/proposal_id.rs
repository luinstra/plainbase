//! Port of `server/src/main/kotlin/com/plainbase/domain/page/ProposalId.kt`.

use std::fmt;

use uuid::Uuid;

use crate::kt;

/// A proposal's stable identity: a [`Uuid`] carried as canonical lowercase hyphenated text and 16 raw
/// bytes. The [`PageId`](super::PageId) shape, but a distinct type so a [`ProposalId`] can never be
/// passed where a page id is expected (and vice versa). Minted by the proposal id provider over a UUIDv7
/// generator; stored as the 16-byte `msb||lsb` BLOB form.
///
/// Like a page id it is version-agnostic: uniqueness is the contract.
// hazard 13: Kotlin's `@file:OptIn(ExperimentalUuidApi::class)` has no counterpart, and its hand-written
// equals/hashCode over `uuid` become these derives.
// hazard 14: Kotlin's hashCode is `uuid.hashCode()`, an Int. Its value is never observable, so the
// derived Hash replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProposalId {
    uuid: Uuid,
}

impl ProposalId {
    /// Parses `text` as a [`ProposalId`], or returns `None` when it is not a recognizable UUID string.
    // hazard 9: Kotlin `Uuid.parseOrNull` acceptance is preserved by `kt::uuid_parse_or_null`.
    pub fn of(text: &str) -> Option<Self> {
        kt::uuid_parse_or_null(text).map(Self::of_uuid)
    }

    /// Like [`ProposalId::of`] but fails on unparseable input.
    // hazard 11: Kotlin throws IllegalArgumentException. Its one caller, PlainbaseMcpServer.kt:167, runs only
    // after CANONICAL_PROPOSAL_ID matched at :162, and inside `toolResult`'s runCatching (:330-333), which
    // maps any failure to MCP `internal` (:346-354).
    pub fn require(text: &str) -> Result<Self, ProposalIdError> {
        Self::of(text).ok_or_else(|| ProposalIdError::InvalidUuid(text.to_owned()))
    }

    /// Wraps an already-constructed `uuid` (for example a UUIDv7 proposal id provider's output). Kotlin's
    /// `ProposalId.of(uuid)` overload.
    pub fn of_uuid(uuid: Uuid) -> Self {
        Self { uuid }
    }

    /// Decodes 16 raw `msb||lsb` big-endian `bytes` (the at-rest BLOB form) into a [`ProposalId`].
    // hazard 9: Kotlin `Uuid.fromByteArray`, reproduced with its message in `kt::uuid_from_byte_array`.
    // hazard 11: Kotlin throws IllegalArgumentException for a stored BLOB that is not 16 bytes. Its one
    // caller, ProposalIdColumnAdapter.kt:14 (the SQLDelight decode), does not catch it, so it leaves the
    // repository read. Not traced past the repository call; a request path without its own catch ends at
    // KtorServer.kt:605's catch-all (a 500 `internal_error`) or PlainbaseMcpServer.kt:346-354 (MCP
    // `internal`).
    pub fn from_byte_array(bytes: &[u8]) -> Result<Self, ProposalIdError> {
        kt::uuid_from_byte_array(bytes)
            .map(Self::of_uuid)
            .map_err(ProposalIdError::WrongByteCount)
    }

    /// The underlying UUID; the canonical lowercase text is [`ProposalId::value`], the 16 raw bytes are
    /// [`ProposalId::to_byte_array`].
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

/// Kotlin `toString()`: the canonical lowercase hyphenated text, as [`ProposalId::value`].
impl fmt::Display for ProposalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `Uuid`'s Display is the lowercase hyphenated form, Kotlin `Uuid.toString()` (checked against
        // kotlin-stdlib 2.4.20).
        fmt::Display::fmt(&self.uuid, f)
    }
}

/// Why text or bytes are not a [`ProposalId`]. Each message is the Kotlin exception message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProposalIdError {
    /// `require` was given text that [`ProposalId::of`] rejects.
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

    const CANONICAL: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    #[test]
    fn canonical_v7_id_parses_and_round_trips_lowercase() {
        let id = ProposalId::of(CANONICAL).unwrap();
        assert_eq!(id.value(), CANONICAL);
        assert_eq!(id.to_string(), CANONICAL);
        assert_eq!(ProposalId::require(CANONICAL).unwrap(), id);
    }

    #[test]
    fn uppercase_input_parses_to_the_same_id_and_emits_lowercase() {
        let upper = CANONICAL.to_ascii_uppercase();
        assert_eq!(ProposalId::of(&upper).unwrap().value(), CANONICAL);
    }

    #[test]
    fn non_uuid_text_is_null_require_throws() {
        assert_eq!(ProposalId::of(""), None);
        assert_eq!(ProposalId::of("not-a-uuid"), None);
        assert!(ProposalId::require("nope").is_err());
    }

    // A Rust identifier cannot start with a digit, hence the leading underscore before "16".
    #[test]
    fn _16_byte_blob_round_trip_is_the_identity_msb_lsb_big_endian() {
        let id = ProposalId::require(CANONICAL).unwrap();
        let bytes = id.to_byte_array();
        assert_eq!(bytes.len(), 16);
        assert_eq!(bytes[0], 0x01);
        assert_eq!(bytes[15], 0x5a);
        assert_eq!(ProposalId::from_byte_array(&bytes).unwrap(), id);
    }

    #[test]
    fn from_byte_array_rejects_a_non_16_byte_input() {
        assert!(ProposalId::from_byte_array(&[0; 15]).is_err());
    }

    // Not in the Kotlin suite. The acceptance set and the stdlib messages are tested in `kt`; these pin that
    // this type uses them.

    #[test]
    fn shares_the_page_id_acceptance_set() {
        assert!(ProposalId::of("0197A3F28C4D7E91B3A24F8E9D1C6B5A").is_some());
        assert_eq!(
            ProposalId::of("{0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a}"),
            None
        );
        assert_eq!(
            ProposalId::of("urn:uuid:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a"),
            None
        );
        assert_eq!(ProposalId::of("+197a3f28c4d7e91b3a24f8e9d1c6b5a"), None);
    }

    #[test]
    fn errors_carry_the_kotlin_messages() {
        // Expected messages from kotlin-stdlib 2.4.20 `Uuid.fromByteArray` and the Kotlin `require` text.
        assert_eq!(
            ProposalId::require("nope").unwrap_err().to_string(),
            "not a valid UUID: 'nope'"
        );
        assert_eq!(
            ProposalId::from_byte_array(&[0xff, 0x7f, 0x80, 1])
                .unwrap_err()
                .to_string(),
            "Expected exactly 16 bytes, but was [-1, 127, -128, 1] of size 4"
        );
        assert_eq!(
            ProposalId::from_byte_array(&[0; 33])
                .unwrap_err()
                .to_string(),
            "Expected exactly 16 bytes, but was [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, \
             0, 0, 0, 0, 0, 0, 0, 0, 0, 0, ...] of size 33"
        );
    }
}
