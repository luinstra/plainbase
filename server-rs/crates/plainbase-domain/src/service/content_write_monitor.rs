//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ContentWriteMonitor.kt`.

use std::sync::{Mutex, PoisonError};

/// One process-wide monitor shared by page saves and discussion writes across all roots, so their read/update steps
/// cannot interleave. The lock is private so cooperating code uses [`ContentWriteMonitor::with_lock`], keeping lock
/// acquisition behind this boundary.
///
/// The calling thread holds it for the whole block, file IO, git and SQL included, so callers run on a blocking
/// thread, never inside an async task.
#[derive(Default)]
pub struct ContentWriteMonitor {
    /// Shared synchronization identity across roots; production callers coordinate through `with_lock`.
    lock: Mutex<()>,
}

impl ContentWriteMonitor {
    // hazard 12: Kotlin's `synchronized` monitor is reentrant and a std `Mutex` is not, so a nested `with_lock` on one
    // thread would hang. Kotlin's callers take it once, at their entry, and never again inside the block:
    // DiscussionWriter.kt:143 (traced on `DiscussionWriter::write`), WritePipeline.kt:83, :182, :382 and
    // DiscussionBoot.kt:148. A panic inside `block` poisons the lock; the next caller recovers it with `into_inner`,
    // as a Kotlin monitor is simply released when its block throws.
    pub fn with_lock<T>(&self, block: impl FnOnce() -> T) -> T {
        let _held = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        block()
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    use super::*;

    // Not in the Kotlin suite: the block's value comes back, and blocks on different threads never overlap.
    #[test]
    fn with_lock_returns_the_block_value_and_serializes_threads() {
        let monitor = Arc::new(ContentWriteMonitor::default());
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let (monitor, active, peak) =
                    (Arc::clone(&monitor), Arc::clone(&active), Arc::clone(&peak));
                thread::spawn(move || {
                    monitor.with_lock(|| {
                        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(5));
                        active.fetch_sub(1, Ordering::SeqCst);
                        n
                    })
                })
            })
            .collect();
        let values: Vec<usize> = threads.into_iter().map(|t| t.join().unwrap()).collect();

        assert_eq!(values, (0..8).collect::<Vec<_>>());
        assert_eq!(peak.load(Ordering::SeqCst), 1);
    }

    // Not in the Kotlin suite: a panic inside the block releases the monitor, as a throw releases a Kotlin monitor.
    #[test]
    fn a_panic_inside_the_block_leaves_the_monitor_usable() {
        let monitor = ContentWriteMonitor::default();

        let panicked = panic::catch_unwind(AssertUnwindSafe(|| {
            monitor.with_lock(|| panic!("write failed under the monitor"))
        }));

        assert!(panicked.is_err());
        assert_eq!(monitor.with_lock(|| 7), 7);
    }
}
