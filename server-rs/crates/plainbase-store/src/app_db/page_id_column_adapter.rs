//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/PageIdColumnAdapter.kt`.

use plainbase_domain::page::{PageId, PageIdError};

/// The repository boundary's single PageId-to-BLOB mapping: 16 bytes, msb then lsb, big-endian.
/// Domain and API code keep typed ids or canonical lowercase text. Delegating to PageId keeps the
/// storage policy in one place without reflection.
pub struct PageIdColumnAdapter;

impl PageIdColumnAdapter {
    // PageId preserves the JVM server's exact 16-byte UUID acceptance and big-endian byte layout.
    // The checkpoint repository handles corrupt BLOBs with a warning and empty checkpoint.
    // An uncaught request-path decode failure becomes REST internal_error or MCP internal;
    // keep the typed error for callers to handle. Other callers' handling has not been verified.
    pub fn decode(database_value: &[u8]) -> Result<PageId, PageIdError> {
        PageId::from_byte_array(database_value)
    }

    pub fn encode(value: PageId) -> [u8; 16] {
        value.to_byte_array()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use uuid::Uuid;

    fn long_edges() -> Vec<i64> {
        let edges: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/page-id/i64-edges.tsv"
        ))
        .lines()
        .map(|line| line.parse::<i64>().unwrap())
        .collect();
        assert_eq!(edges.len(), 5);
        edges
    }

    fn arb_long() -> impl Strategy<Value = i64> {
        prop_oneof![proptest::sample::select(long_edges()), any::<i64>()]
    }

    #[test]
    fn every_pair_of_long_edges_keeps_its_big_endian_bits() {
        let edges = long_edges();
        let mut count = 0;
        for msb in &edges {
            for lsb in &edges {
                let expected: Vec<_> = msb
                    .to_be_bytes()
                    .into_iter()
                    .chain(lsb.to_be_bytes())
                    .collect();
                let id = PageId::of_uuid(Uuid::from_u64_pair(*msb as u64, *lsb as u64));
                assert_eq!(PageIdColumnAdapter::encode(id).as_slice(), expected);
                assert_eq!(PageIdColumnAdapter::decode(&expected).unwrap(), id);
                count += 1;
            }
        }
        assert_eq!(count, 25);
    }

    #[test]
    fn a_known_uuid_encodes_to_exactly_its_msb_lsb_big_endian_16_bytes() {
        let id = PageId::require("00112233-4455-6677-8899-aabbccddeeff").unwrap();
        assert_eq!(
            PageIdColumnAdapter::encode(id),
            [
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
                0xee, 0xff,
            ]
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn encode_equals_msb_lsb_for_arbitrary_uuids_and_decode_encode_is_the_identity(
            msb in arb_long(), lsb in arb_long(),
        ) {
            let id = PageId::of_uuid(Uuid::from_u128(
                (u128::from(msb as u64) << 64) | u128::from(lsb as u64),
            ));
            let bytes = PageIdColumnAdapter::encode(id);
            let expected: Vec<u8> = msb.to_be_bytes().into_iter().chain(lsb.to_be_bytes()).collect();
            prop_assert_eq!(bytes.as_slice(), expected);
            prop_assert_eq!(PageIdColumnAdapter::decode(&bytes).unwrap(), id);
        }
    }

    #[test]
    fn decoding_rejects_every_wrong_blob_length_with_the_domain_error() {
        for length in [0, 1, 15, 17, 32] {
            let bytes = vec![0; length];
            assert_eq!(
                PageIdColumnAdapter::decode(&bytes),
                PageId::from_byte_array(&bytes),
            );
            assert!(PageIdColumnAdapter::decode(&bytes).is_err());
        }
    }
}
