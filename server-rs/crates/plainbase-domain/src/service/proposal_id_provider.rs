//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ProposalIdProvider.kt`.

use crate::page::ProposalId;

/// Mints fresh, unique proposal identities. A SEPARATE port from [`IdProvider`](super::IdProvider), which is
/// typed to [`PageId`](crate::page::PageId) (`next() -> PageId`): wiring it to mint a [`ProposalId`] would not
/// type-check. Both ports sit over the SAME UUIDv7 generator; this is a thin sibling, not a new id
/// mechanism. The production impl ([`UuidV7ProposalIdProvider`](super::UuidV7ProposalIdProvider)) runs that
/// generator; tests inject a deterministic fake.
pub trait ProposalIdProvider: Send + Sync {
    /// A freshly minted [`ProposalId`]. Successive calls return distinct ids.
    fn next(&self) -> ProposalId;
}

/// Kotlin declares this port a `fun interface`, so a closure can stand in for a provider.
impl<F: Fn() -> ProposalId + Send + Sync> ProposalIdProvider for F {
    fn next(&self) -> ProposalId {
        self()
    }
}
