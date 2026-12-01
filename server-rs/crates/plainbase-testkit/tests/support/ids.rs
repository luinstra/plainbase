//! Deterministic page IDs for integration test fixtures.

use std::sync::atomic::{AtomicU32, Ordering};

use plainbase_domain::{page::PageId, service::IdProvider};

/// Supplies known UUIDv7-shaped page IDs without mocking the clock or RNG.
#[derive(Debug)]
pub struct TestIdProvider {
    counter: AtomicU32,
}

impl TestIdProvider {
    pub fn new(counter: u32) -> Self {
        Self {
            counter: AtomicU32::new(counter),
        }
    }
}

impl Default for TestIdProvider {
    fn default() -> Self {
        Self::new(1)
    }
}

impl IdProvider for TestIdProvider {
    fn next(&self) -> PageId {
        let counter = self.counter.fetch_add(1, Ordering::Relaxed);
        // Decimal digits in the UUID suffix keep the generated IDs aligned with the fixture IDs.
        PageId::require(&format!("01900000-0000-7000-8000-{counter:012}"))
            .expect("every u32 fits the 12-digit UUID suffix")
    }
}
