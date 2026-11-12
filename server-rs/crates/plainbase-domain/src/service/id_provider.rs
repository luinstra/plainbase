//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IdProvider.kt`.

use crate::page::PageId;

/// Mints fresh, unique page identities. Isolating id generation behind this port keeps the generator
/// swappable and keeps tests free of clock and RNG mocking: the production impl
/// ([`UuidV7IdProvider`](super::UuidV7IdProvider)) runs the UUIDv7 generator, while tests inject a
/// deterministic fake that hands back known ids.
pub trait IdProvider: Send + Sync {
    /// A freshly minted [`PageId`]. Successive calls return distinct ids.
    fn next(&self) -> PageId;
}

/// Kotlin declares this port a `fun interface`, so a closure can stand in for a provider.
impl<F: Fn() -> PageId + Send + Sync> IdProvider for F {
    fn next(&self) -> PageId {
        self()
    }
}
