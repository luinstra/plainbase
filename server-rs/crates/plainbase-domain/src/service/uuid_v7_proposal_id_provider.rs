//! Proposal UUIDv7 identities from the shared production generator.

use super::uuid_v7_id_provider::uuid_generate_v7;
use crate::page::ProposalId;
use crate::service::ProposalIdProvider;

/// The production [`ProposalIdProvider`]: monotonic, time-ordered UUIDv7 ids (RFC 9562) from the uuid crate,
/// sharing [`UuidV7IdProvider`](super::UuidV7IdProvider)'s generator and recorded deviations, minting a [`ProposalId`] rather
/// than a `PageId`. Time-ordered ids sort by creation instant, the right-edge-insert property the BLOB primary
/// key wants.
///
/// Test determinism comes from injecting a fake [`ProposalIdProvider`], not from parameterizing this, so the
/// production path takes no clock or random source.
// uuid::Uuid needs no experimental API opt-in.
#[derive(Debug, Clone, Copy, Default)]
pub struct UuidV7ProposalIdProvider;

impl ProposalIdProvider for UuidV7ProposalIdProvider {
    // Wrap the UUID value directly without parsing text, as the JVM server does.
    fn next(&self) -> ProposalId {
        ProposalId::of_uuid(uuid_generate_v7())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat;
    use std::cmp::Ordering;

    #[test]
    fn mints_canonical_shape_version_7_ids_variant_10() {
        let value: Vec<char> = UuidV7ProposalIdProvider.next().value().chars().collect();
        assert_eq!(value[14], '7');
        assert!(['8', '9', 'a', 'b'].contains(&value[19]));
    }

    #[test]
    fn successive_mints_are_distinct_and_time_ordered() {
        let first = UuidV7ProposalIdProvider.next();
        let second = UuidV7ProposalIdProvider.next();
        assert_ne!(first, second);
        assert_ne!(
            compat::cmp_utf16(&first.value(), &second.value()),
            Ordering::Greater
        );
    }
}
