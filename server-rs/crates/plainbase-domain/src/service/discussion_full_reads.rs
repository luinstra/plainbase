//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionFullReads.kt`.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use crate::discussion::{DiscussionId, DiscussionStore, EntriesRead};
use crate::root::RootName;
use crate::service::RootStoreError;

/// The permits that bound discussion reads holding raw entries: one full read at a time, eight narrowed reads.
pub struct DiscussionFullReads {
    store: Arc<dyn DiscussionStore>,
    // hazard 12: Kotlin's `java.util.concurrent.Semaphore(1, true)` and `Semaphore(8, true)` (DiscussionFullReads.kt:7,
    // :10, :11) are fair: permits go to waiting threads in the order their acquires arrived, and a newcomer never takes
    // a free permit ahead of a waiter. std has no semaphore; `FairSemaphore` keeps that order with tickets.
    full: FairSemaphore,
    narrowed: FairSemaphore,
}

impl std::fmt::Debug for DiscussionFullReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscussionFullReads")
            .finish_non_exhaustive()
    }
}

impl DiscussionFullReads {
    pub fn new(store: Arc<dyn DiscussionStore>) -> Self {
        Self {
            store,
            full: FairSemaphore::new(1),
            narrowed: FairSemaphore::new(8),
        }
    }

    /// Reads every entry of `id` and hands the read to `block`, both under the full-read permit.
    // hazard 11: Kotlin throws the store's failure out of the permit, after releasing it, and `block` never runs. Here
    // it is `Err` through `From`. DiscussionReads.kt:527-533 contains it (rethrows `RootUnavailable`, answers a failed
    // summary for the rest) and DiscussionBoot.kt:66-73 marks the root unsynced with its message.
    pub fn with_full_read<T, E: From<RootStoreError>>(
        &self,
        root: &RootName,
        id: &DiscussionId,
        block: impl FnOnce(EntriesRead) -> Result<T, E>,
    ) -> Result<T, E> {
        self.with_permit(|| block(self.store.read(root, id, None)?))
    }

    pub fn with_permit<T>(&self, block: impl FnOnce() -> T) -> T {
        self.full.with_permit(block)
    }

    pub fn with_narrowed<T>(&self, block: impl FnOnce() -> T) -> T {
        self.narrowed.with_permit(block)
    }
}

/// A counting semaphore that grants its permits in arrival order.
struct FairSemaphore {
    tickets: Mutex<Tickets>,
    turn: Condvar,
}

struct Tickets {
    available: usize,
    /// The ticket the next `acquire` takes.
    next: u64,
    /// The ticket whose holder takes the next permit.
    serving: u64,
}

impl FairSemaphore {
    fn new(permits: usize) -> Self {
        Self {
            tickets: Mutex::new(Tickets {
                available: permits,
                next: 0,
                serving: 0,
            }),
            turn: Condvar::new(),
        }
    }

    // hazard 12: Kotlin's private inline `Semaphore.withPermit` (DiscussionFullReads.kt:20) acquires outside its `try`
    // and releases in `finally`. Here the `Permit` exists only once `acquire` returns, and its `Drop` is the release.
    fn with_permit<T>(&self, block: impl FnOnce() -> T) -> T {
        let _permit = self.acquire();
        block()
    }

    fn acquire(&self) -> Permit<'_> {
        // Permit waits are uninterruptible because Rust threads have no interrupt flag.
        let mut tickets = self.lock();
        let ticket = tickets.next;
        tickets.next = tickets.next.wrapping_add(1);
        let mut tickets = self
            .turn
            .wait_while(tickets, |tickets| {
                tickets.serving != ticket || tickets.available == 0
            })
            .unwrap_or_else(PoisonError::into_inner);
        tickets.available -= 1;
        tickets.serving = tickets.serving.wrapping_add(1);
        drop(tickets);
        // The next ticket may be waiting for a permit that is still free.
        self.turn.notify_all();
        Permit(self)
    }

    // Nothing panics while `tickets` is held, so a poisoned lock still holds whole counts.
    fn lock(&self) -> MutexGuard<'_, Tickets> {
        super::support::lock_unpoisoned(&self.tickets)
    }
}

/// One held permit. Its `Drop` is the port of Kotlin's `finally { release() }`, not teardown: the permit comes back on
/// return, on `Err` and while a panic unwinds.
// hazard 11: Kotlin releases in `finally` (DiscussionFullReads.kt:24), which runs on any Throwable and cannot replace the
// block's result because `release` does not throw. This release cannot fail either.
struct Permit<'a>(&'a FairSemaphore);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.lock().available += 1;
        self.0.turn.notify_all();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::ops::ControlFlow;
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use indexmap::IndexSet;
    use time::OffsetDateTime;

    use super::*;
    use crate::discussion::{
        BootTombstone, CollectionVisit, EntryListing, EntryName, EntryPath, EntryPut, EntryVersion,
        Stamp, StoreWrite, Tombstone,
    };
    use crate::root::UnavailableCause;
    use crate::service::RootUnavailable;

    type ReadAnswer = Box<dyn Fn() -> Result<EntriesRead, RootStoreError> + Send + Sync>;
    type StampAnswer = Box<dyn Fn() -> Result<Option<Stamp>, RootStoreError> + Send + Sync>;

    /// A discussion store that answers `read` and `stamp` from closures and counts them. Any other call fails the test.
    pub(crate) struct FakeStore {
        read: ReadAnswer,
        stamp: StampAnswer,
        /// Reads of every entry (`only` is `None`), Kotlin's `if (only == null) fileReads++`.
        pub(crate) full_reads: AtomicUsize,
        pub(crate) stamps: AtomicUsize,
    }

    impl FakeStore {
        pub(crate) fn new(
            read: impl Fn() -> Result<EntriesRead, RootStoreError> + Send + Sync + 'static,
            stamp: impl Fn() -> Result<Option<Stamp>, RootStoreError> + Send + Sync + 'static,
        ) -> Self {
            Self {
                read: Box::new(read),
                stamp: Box::new(stamp),
                full_reads: AtomicUsize::new(0),
                stamps: AtomicUsize::new(0),
            }
        }

        /// Kotlin's bare `mockk<DiscussionStore>()`: no call is expected.
        pub(crate) fn unused() -> Self {
            Self::new(
                || unreachable!("unexpected store read"),
                || unreachable!("unexpected store stamp"),
            )
        }
    }

    impl DiscussionStore for FakeStore {
        fn visit(
            &self,
            _: &RootName,
            _: &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
        ) -> Result<CollectionVisit, RootStoreError> {
            unreachable!("visit")
        }

        fn stamp(&self, _: &RootName, _: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
            self.stamps.fetch_add(1, Ordering::SeqCst);
            (self.stamp)()
        }

        fn sweep_boot_residue(
            &self,
            _: &RootName,
            _: OffsetDateTime,
            _: Duration,
        ) -> Result<Vec<BootTombstone>, RootStoreError> {
            unreachable!("sweep_boot_residue")
        }

        fn read(
            &self,
            _: &RootName,
            _: &DiscussionId,
            only: Option<&IndexSet<EntryName>>,
        ) -> Result<EntriesRead, RootStoreError> {
            if only.is_none() {
                self.full_reads.fetch_add(1, Ordering::SeqCst);
            }
            (self.read)()
        }

        fn list_entries(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<EntryListing, RootStoreError> {
            unreachable!("list_entries")
        }

        fn create_files(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: Vec<EntryPut>,
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("create_files")
        }

        fn replace(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
            _: &[u8],
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("replace")
        }

        fn purge(
            &self,
            _: &RootName,
            _: &EntryPath,
            _: &EntryVersion,
        ) -> Result<StoreWrite, RootStoreError> {
            unreachable!("purge")
        }

        fn restore(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            unreachable!("restore")
        }

        fn discard(&self, _: &RootName, _: &Tombstone) -> Result<StoreWrite, RootStoreError> {
            unreachable!("discard")
        }
    }

    /// The free permits of the full-read semaphore, for tests of the callers.
    pub(crate) fn full_permits_available(reads: &DiscussionFullReads) -> usize {
        reads.full.lock().available
    }

    /// Kotlin's `CountDownLatch`, as far as these tests use it.
    struct Latch {
        count: Mutex<usize>,
        zero: Condvar,
    }

    impl Latch {
        fn new(count: usize) -> Arc<Self> {
            Arc::new(Self {
                count: Mutex::new(count),
                zero: Condvar::new(),
            })
        }

        fn count_down(&self) {
            let mut count = self.count.lock().unwrap();
            if *count > 0 {
                *count -= 1;
                if *count == 0 {
                    self.zero.notify_all();
                }
            }
        }

        /// Kotlin's `await(timeout)`: whether the count reached zero in time.
        fn wait(&self, timeout: Duration) -> bool {
            let count = self.count.lock().unwrap();
            let (count, _) = self
                .zero
                .wait_timeout_while(count, timeout, |count| *count > 0)
                .unwrap();
            *count == 0
        }
    }

    const FIVE_SECONDS: Duration = Duration::from_secs(5);

    fn root() -> RootName {
        RootName::require("docs").unwrap()
    }

    fn id() -> DiscussionId {
        DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap()
    }

    /// Waits until `semaphore` has handed out `count` tickets, so a thread started before is queued.
    fn wait_for_tickets(semaphore: &FairSemaphore, count: u64) {
        let deadline = Instant::now() + FIVE_SECONDS;
        while semaphore.lock().next != count {
            assert!(Instant::now() < deadline, "ticket {count} was never taken");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn full_reads_never_overlap() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let entered = Latch::new(1);
        let release = Latch::new(1);
        let store = {
            let (active, peak, entered, release) = (
                Arc::clone(&active),
                Arc::clone(&peak),
                Arc::clone(&entered),
                Arc::clone(&release),
            );
            FakeStore::new(
                move || {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(current, Ordering::SeqCst);
                    entered.count_down();
                    assert!(release.wait(FIVE_SECONDS));
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(EntriesRead::Absent)
                },
                || unreachable!("unexpected store stamp"),
            )
        };
        let reads = Arc::new(DiscussionFullReads::new(Arc::new(store)));
        let start = Latch::new(1);
        let tasks: Vec<_> = (0..2)
            .map(|_| {
                let (reads, start) = (Arc::clone(&reads), Arc::clone(&start));
                thread::spawn(move || {
                    assert!(start.wait(FIVE_SECONDS));
                    reads
                        .with_full_read(&root(), &id(), Ok::<_, RootStoreError>)
                        .unwrap();
                })
            })
            .collect();

        start.count_down();
        let entered_in_time = entered.wait(FIVE_SECONDS);
        // Kotlin's `finally`: release the readers and collect them before asserting.
        release.count_down();
        for task in tasks {
            task.join().unwrap();
        }

        assert!(entered_in_time);
        assert_eq!(peak.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn narrowed_reads_never_exceed_eight() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let all_attempted = Latch::new(10);
        let all_entered = Latch::new(10);
        let release = Latch::new(1);
        let reads = Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused())));
        let start = Latch::new(1);
        let tasks: Vec<_> = (0..10)
            .map(|_| {
                let (reads, start, all_attempted, all_entered, release, active, peak) = (
                    Arc::clone(&reads),
                    Arc::clone(&start),
                    Arc::clone(&all_attempted),
                    Arc::clone(&all_entered),
                    Arc::clone(&release),
                    Arc::clone(&active),
                    Arc::clone(&peak),
                );
                thread::spawn(move || {
                    assert!(start.wait(FIVE_SECONDS));
                    all_attempted.count_down();
                    reads.with_narrowed(|| {
                        let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(current, Ordering::SeqCst);
                        all_entered.count_down();
                        assert!(release.wait(FIVE_SECONDS));
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                })
            })
            .collect();

        start.count_down();
        let attempted_in_time = all_attempted.wait(FIVE_SECONDS);
        let all_entered_early = all_entered.wait(Duration::from_millis(200));
        let peak_while_held = peak.load(Ordering::SeqCst);
        // Kotlin's `finally`: release the readers and collect them before asserting.
        release.count_down();
        for task in tasks {
            task.join().unwrap();
        }

        assert!(attempted_in_time);
        assert!(!all_entered_early);
        assert_eq!(peak_while_held, 8);
    }

    // Not in the Kotlin suite: the fairness of `Semaphore(1, true)`.
    #[test]
    fn waiting_readers_take_the_permit_in_arrival_order() {
        let reads = Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused())));
        let held = Latch::new(1);
        let release = Latch::new(1);
        let holder = {
            let (reads, held, release) =
                (Arc::clone(&reads), Arc::clone(&held), Arc::clone(&release));
            thread::spawn(move || {
                reads.with_permit(|| {
                    held.count_down();
                    assert!(release.wait(FIVE_SECONDS));
                })
            })
        };
        assert!(held.wait(FIVE_SECONDS));
        let order = Arc::new(Mutex::new(Vec::new()));
        let waiters: Vec<_> = (0..4)
            .map(|position| {
                let (waiting, order) = (Arc::clone(&reads), Arc::clone(&order));
                let waiter = thread::spawn(move || {
                    waiting.with_permit(|| order.lock().unwrap().push(position));
                });
                // The holder took ticket 0, so this waiter has queued once ticket `position + 1` is taken.
                wait_for_tickets(&reads.full, position + 2);
                waiter
            })
            .collect();

        release.count_down();
        holder.join().unwrap();
        for waiter in waiters {
            waiter.join().unwrap();
        }

        assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3]);
        assert_eq!(full_permits_available(&reads), 1);
    }

    // Not in the Kotlin suite: a fair `Semaphore` never hands a free permit to a newcomer while an earlier acquire waits.
    // White-box, through the private ticket fields: ticket 0 goes to an acquire that never runs, so the permit is free
    // but owed to it.
    #[test]
    fn a_newcomer_never_takes_a_free_permit_owed_to_an_earlier_ticket() {
        let reads = Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused())));
        reads.full.lock().next = 1;
        let entered = Latch::new(1);
        let newcomer = {
            let (reads, entered) = (Arc::clone(&reads), Arc::clone(&entered));
            thread::spawn(move || reads.with_permit(|| entered.count_down()))
        };
        wait_for_tickets(&reads.full, 2);

        let entered_early = entered.wait(Duration::from_millis(200));
        // Ticket 0 passes its turn on without taking the permit.
        reads.full.lock().serving += 1;
        reads.full.turn.notify_all();
        let entered_on_its_turn = entered.wait(FIVE_SECONDS);
        newcomer.join().unwrap();

        assert!(!entered_early);
        assert!(entered_on_its_turn);
        assert_eq!(full_permits_available(&reads), 1);
    }

    // Not in the Kotlin suite: an acquire that passes the turn to a queued acquire while a permit is still free wakes it,
    // so it does not wait for the next release. White-box, through the private ticket fields: ticket 0 is held back
    // while the waiter queues on ticket 1, then handed to the holder, whose acquire alone can wake the waiter.
    #[test]
    fn an_acquire_wakes_the_next_ticket_while_a_narrowed_permit_is_still_free() {
        let reads = Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused())));
        reads.narrowed.lock().next = 1;
        let waiter_entered = Latch::new(1);
        let waiter = {
            let (reads, waiter_entered) = (Arc::clone(&reads), Arc::clone(&waiter_entered));
            thread::spawn(move || reads.with_narrowed(|| waiter_entered.count_down()))
        };
        wait_for_tickets(&reads.narrowed, 2);
        reads.narrowed.lock().next = 0;
        let (held, release) = (Latch::new(1), Latch::new(1));
        let holder = {
            let (reads, held, release) =
                (Arc::clone(&reads), Arc::clone(&held), Arc::clone(&release));
            thread::spawn(move || {
                reads.with_narrowed(|| {
                    held.count_down();
                    // Outlasts both waits below: the release would wake the waiter too.
                    assert!(release.wait(FIVE_SECONDS * 3));
                })
            })
        };

        let held_in_time = held.wait(FIVE_SECONDS);
        let waiter_entered_while_held = waiter_entered.wait(FIVE_SECONDS);
        release.count_down();
        holder.join().unwrap();
        waiter.join().unwrap();

        assert!(held_in_time);
        assert!(waiter_entered_while_held);
        assert_eq!(reads.narrowed.lock().available, 8);
    }

    // Not in the Kotlin suite: `finally` releases on an exception, here an `Err` or a panic.
    #[test]
    fn a_permit_comes_back_after_an_err_and_after_a_panic() {
        let reads = DiscussionFullReads::new(Arc::new(FakeStore::unused()));

        let failed: Result<(), &str> = reads.with_permit(|| Err("failed inside the permit"));
        assert_eq!(failed, Err("failed inside the permit"));
        assert_eq!(full_permits_available(&reads), 1);

        let panicked = panic::catch_unwind(AssertUnwindSafe(|| {
            reads.with_narrowed(|| panic!("panicked inside the permit"))
        }));
        assert!(panicked.is_err());
        assert_eq!(reads.narrowed.lock().available, 8);

        assert_eq!(reads.with_permit(|| 7), 7);
        assert_eq!(reads.with_narrowed(|| 8), 8);
    }

    // Not in the Kotlin suite: the store failure of `withFullRead`, which Kotlin throws before `block`.
    #[test]
    fn a_failed_full_read_returns_the_store_failure_without_running_the_block() {
        let store = FakeStore::new(
            || {
                Err(RootStoreError::Unavailable(RootUnavailable {
                    root: root(),
                    reason: UnavailableCause::Vanished,
                }))
            },
            || unreachable!("unexpected store stamp"),
        );
        let reads = DiscussionFullReads::new(Arc::new(store));
        let mut ran = false;

        let result: Result<(), RootStoreError> = reads.with_full_read(&root(), &id(), |_| {
            ran = true;
            Ok(())
        });

        assert!(matches!(result, Err(RootStoreError::Unavailable(_))));
        assert!(!ran);
        assert_eq!(full_permits_available(&reads), 1);
    }
}
