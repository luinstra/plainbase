//! Port of `server/src/test/kotlin/com/plainbase/domain/service/TestIdProvider.kt`.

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
        // Keep decimal digits in the UUID suffix so known fixture IDs agree with the Kotlin fake.
        PageId::require(&format!("01900000-0000-7000-8000-{counter:012}"))
            .expect("every u32 fits the 12-digit UUID suffix")
    }
}
