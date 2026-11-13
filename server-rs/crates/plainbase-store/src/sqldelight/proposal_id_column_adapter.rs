//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/ProposalIdColumnAdapter.kt`.

use plainbase_domain::page::{ProposalId, ProposalIdError};

/// The repository boundary's single ProposalId-to-BLOB mapping, following PageIdColumnAdapter:
/// proposals.id is 16 bytes, msb then lsb, big-endian. Domain and API code keep typed ids or canonical
/// lowercase text. Delegating to ProposalId keeps the storage policy in one place without reflection.
pub struct ProposalIdColumnAdapter;

impl ProposalIdColumnAdapter {
    // hazard 9: ProposalId owns Kotlin's exact 16-byte UUID acceptance and big-endian byte layout.
    // hazard 11: Kotlin throws on corrupt BLOBs; proposal repository reads let it reach the request
    // catch-all in KtorServer.kt:605-614 as internal_error, or, from MCP list_changes and get_change,
    // toolResult (PlainbaseMcpServer.kt:330-333) and mcpFailureResult (:346-356) as MCP internal.
    // Keep the domain error until the repository.
    pub fn decode(database_value: &[u8]) -> Result<ProposalId, ProposalIdError> {
        ProposalId::from_byte_array(database_value)
    }

    pub fn encode(value: ProposalId) -> [u8; 16] {
        value.to_byte_array()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposal_ids_use_big_endian_blobs_and_reject_corrupt_lengths() {
        let id = ProposalId::require("00112233-4455-6677-8899-aabbccddeeff").unwrap();
        let bytes = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        assert_eq!(ProposalIdColumnAdapter::encode(id), bytes);
        assert_eq!(ProposalIdColumnAdapter::decode(&bytes).unwrap(), id);
        for length in [0, 15, 17] {
            assert!(ProposalIdColumnAdapter::decode(&vec![0; length]).is_err());
        }
    }
}
