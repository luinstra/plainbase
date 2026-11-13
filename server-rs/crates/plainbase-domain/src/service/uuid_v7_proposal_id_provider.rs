//! Port of `server/src/main/kotlin/com/plainbase/domain/service/UuidV7ProposalIdProvider.kt`.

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
// hazard 13: Kotlin's `@file:OptIn(ExperimentalUuidApi::class)` has no counterpart; `uuid::Uuid` is stable API.
#[derive(Debug, Clone, Copy, Default)]
pub struct UuidV7ProposalIdProvider;

impl ProposalIdProvider for UuidV7ProposalIdProvider {
    // hazard 9: Kotlin calls the `ProposalId.of(uuid: Uuid)` overload, which wraps the value and parses no text,
    // as `of_uuid` does.
    fn next(&self) -> ProposalId {
        ProposalId::of_uuid(uuid_generate_v7())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kt;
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
            kt::cmp_utf16(&first.value(), &second.value()),
            Ordering::Greater
        );
    }
}
