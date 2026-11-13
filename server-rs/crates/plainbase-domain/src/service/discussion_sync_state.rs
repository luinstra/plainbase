//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionSyncState.kt`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use indexmap::IndexSet;

use crate::root::RootName;

/// Whether a root's derived discussion index can be trusted, with the generation that names the latest change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootSync {
    Synced { generation: i64 },
    Unsynced { generation: i64, cause: String },
}

impl RootSync {
    pub fn generation(&self) -> i64 {
        match self {
            RootSync::Synced { generation } | RootSync::Unsynced { generation, .. } => *generation,
        }
    }
}

/// Why a [`DiscussionSyncState`] call was refused. Kotlin throws `IllegalArgumentException` with this message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscussionSyncStateError {
    #[error("not a discussion root: {}", .0.value())]
    NotADiscussionRoot(RootName),
}

type Schedule = Arc<dyn Fn(&RootName) + Send + Sync>;

/// The per-root synced flag of the discussion index, shared by the request, write, precompute and re-parse threads.
pub struct DiscussionSyncState {
    // hazard 3: Kotlin `associateWith` builds a LinkedHashMap, so `scopeRoots` iterates in the order given, and
    // DiscussionReparseExecutor.kt:33 and :38 walk it. `IndexSet` keeps that order and, like `associateWith`, keeps a
    // repeated root at its first position.
    scope_roots: IndexSet<RootName>,
    // One entry per scope root, at the root's index in `scope_roots`.
    // hazard 12: Kotlin holds one `AtomicReference<RootSync>` per root: `get` is a volatile read and each transition
    // is a compare-and-set loop. One lock acquisition here reads and replaces the value with nothing able to come
    // between, which is the same linearizable transition; roots still never contend with each other. Every section of
    // one root, reads included, is totally ordered and each unlock happens-before the next lock, which `attach` relies
    // on.
    states: Vec<Mutex<RootSync>>,
    // hazard 12: Kotlin `AtomicReference<((RootName) -> Unit)?>`. `enter` clones the `Arc` out and releases the lock
    // before calling it, so no lock of this object is held across the callback.
    schedule: RwLock<Option<Schedule>>,
}

impl std::fmt::Debug for DiscussionSyncState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscussionSyncState")
            .field("scope_roots", &self.scope_roots)
            .finish_non_exhaustive()
    }
}

impl DiscussionSyncState {
    /// Every root starts synced at generation 0.
    pub fn new(scope_roots: impl IntoIterator<Item = RootName>) -> Self {
        let scope_roots: IndexSet<RootName> = scope_roots.into_iter().collect();
        let states = scope_roots
            .iter()
            .map(|_| Mutex::new(RootSync::Synced { generation: 0 }))
            .collect();
        DiscussionSyncState {
            scope_roots,
            states,
            schedule: RwLock::new(None),
        }
    }

    pub fn scope_roots(&self) -> &IndexSet<RootName> {
        &self.scope_roots
    }

    /// Installs the callback every later [`enter`](Self::enter) runs, replacing any earlier one.
    ///
    /// The re-parse executor attaches and then scans every root for one already unsynced. A concurrent `enter`
    /// publishes its state and then reads the callback, so with Kotlin's sequentially consistent atomics either the
    /// scan sees the new state or `enter` sees the callback. The locks keep that: if the scan's read of a root comes
    /// first, its unlock happens-before `enter`'s lock of the same root, and so does this store.
    pub fn attach(&self, schedule: impl Fn(&RootName) + Send + Sync + 'static) {
        *self
            .schedule
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(schedule));
    }

    // hazard 11: Kotlin's `state` throws IllegalArgumentException for a root outside the scope, from all four public
    // methods. SyncedDiscussionIndex.publishFailed (SyncedDiscussionIndex.kt:46-50) catches any Throwable from `enter`
    // on purpose, so publication failure reporting never obscures the write result. These calls make `current` only
    // for the refusal: SyncedDiscussionIndex.kt:21, DiscussionReads.kt:89, 158, 183, 198, DiscussionPageResolver.kt:28,
    // AnchorMatches.kt:46 and DiscussionReparseExecutor.requireRoot (DiscussionReparseExecutor.kt:502-504). Their
    // callers were not traced to the HTTP edge, where Ktor's StatusPages catch-all (KtorServer.kt:605) answers any
    // uncaught Throwable with a 500 `internal_error`. AnchorPrecompute (AnchorPrecompute.kt:72, 83, 206, 212) and the
    // executor's start-up scan (DiscussionReparseExecutor.kt:33-39) pass only roots checked against or taken from
    // `scope_roots`.
    pub fn current(&self, root: &RootName) -> Result<RootSync, DiscussionSyncStateError> {
        Ok(Self::lock(self.state(root)?).clone())
    }

    /// Refuses roots outside the scope, just like `current`.
    pub fn is_unsynced(&self, root: &RootName) -> Result<bool, DiscussionSyncStateError> {
        Ok(matches!(
            &*Self::lock(self.state(root)?),
            RootSync::Unsynced { .. }
        ))
    }

    /// Marks `root` unsynced with the next generation and `cause`, logs the first step away from synced, then runs
    /// the attached callback on every call, on the calling thread, before returning.
    // hazard 11: Kotlin throws for a root outside the scope; containment as on `current`. A Kotlin exception from the
    // callback also escapes `enter`, after the state is published. The Rust callback returns `()`, so a failure inside
    // it is the callback's to handle, or a panic.
    pub fn enter(&self, root: &RootName, cause: &str) -> Result<(), DiscussionSyncStateError> {
        let entered_from_synced = {
            let mut seen = Self::lock(self.state(root)?);
            let entered_from_synced = matches!(*seen, RootSync::Synced { .. });
            // hazard 13: Kotlin's `compareAndSet(seen, next)` compares identity and retries when another thread
            // replaced `seen`; under the lock nothing can replace it, so the first attempt always succeeds.
            *seen = RootSync::Unsynced {
                // hazard 14: Kotlin `Long` addition wraps on overflow.
                generation: seen.generation().wrapping_add(1),
                cause: cause.to_owned(),
            };
            entered_from_synced
        };
        if entered_from_synced {
            tracing::error!(
                "discussion index for root '{}' became unsynced: {cause}",
                root.value()
            );
        }
        let schedule = self
            .schedule
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(schedule) = schedule {
            schedule(root);
        }
        Ok(())
    }

    /// Marks `root` synced at `generation` only if it is still unsynced at exactly that generation, so a recovery
    /// never clears a failure that arrived after it read the state.
    // hazard 11: Kotlin throws for a root outside the scope; containment as on `current`.
    pub fn clear_if(
        &self,
        root: &RootName,
        generation: i64,
    ) -> Result<bool, DiscussionSyncStateError> {
        let mut seen = Self::lock(self.state(root)?);
        if !matches!(*seen, RootSync::Unsynced { generation: current, .. } if current == generation)
        {
            return Ok(false);
        }
        // hazard 13: the identity compare-and-set of Kotlin cannot fail under the lock (see `enter`).
        *seen = RootSync::Synced { generation };
        Ok(true)
    }

    fn state(&self, root: &RootName) -> Result<&Mutex<RootSync>, DiscussionSyncStateError> {
        self.scope_roots
            .get_index_of(root)
            .map(|index| &self.states[index])
            .ok_or_else(|| DiscussionSyncStateError::NotADiscussionRoot(root.clone()))
    }

    // Nothing panics while a state lock is held, so a poisoned lock still holds a whole value.
    fn lock(state: &Mutex<RootSync>) -> MutexGuard<'_, RootSync> {
        super::support::lock_unpoisoned(state)
    }
}

// No Kotlin test has `DiscussionSyncState` as its subject. These pin the Kotlin source's behavior; the cross-package
// tests that read it are rows in `ledger/domain/service.md`.
#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Barrier, Weak};

    use super::*;

    fn root(name: &str) -> RootName {
        RootName::require(name).unwrap()
    }

    #[test]
    fn every_scope_root_starts_synced_at_generation_zero_in_the_given_order() {
        let state = DiscussionSyncState::new([root("docs"), root("extra"), root("docs")]);
        assert_eq!(
            state.scope_roots().iter().collect::<Vec<_>>(),
            [&root("docs"), &root("extra")]
        );
        for name in ["docs", "extra"] {
            assert_eq!(
                state.current(&root(name)),
                Ok(RootSync::Synced { generation: 0 })
            );
            assert_eq!(state.is_unsynced(&root(name)), Ok(false));
        }
        assert!(DiscussionSyncState::new([]).scope_roots().is_empty());
    }

    #[test]
    fn enter_moves_to_the_next_generation_and_keeps_the_latest_cause() {
        let state = DiscussionSyncState::new([root("docs")]);
        state.enter(&root("docs"), "first failure").unwrap();
        assert_eq!(
            state.current(&root("docs")),
            Ok(RootSync::Unsynced {
                generation: 1,
                cause: "first failure".to_owned()
            })
        );
        state.enter(&root("docs"), "second failure").unwrap();
        assert_eq!(
            state.current(&root("docs")),
            Ok(RootSync::Unsynced {
                generation: 2,
                cause: "second failure".to_owned()
            })
        );
        assert_eq!(state.is_unsynced(&root("docs")), Ok(true));
    }

    #[test]
    fn clear_if_clears_only_the_unsynced_generation_it_names() {
        let docs = root("docs");
        let state = DiscussionSyncState::new([docs.clone()]);
        assert_eq!(state.clear_if(&docs, 0), Ok(false)); // already synced
        state.enter(&docs, "test failure").unwrap();
        assert_eq!(state.clear_if(&docs, 0), Ok(false)); // stale generation
        assert_eq!(state.clear_if(&docs, 2), Ok(false));
        assert_eq!(state.clear_if(&docs, 1), Ok(true));
        assert_eq!(state.current(&docs), Ok(RootSync::Synced { generation: 1 }));
        assert_eq!(state.clear_if(&docs, 1), Ok(false)); // synced at that generation now
        state.enter(&docs, "new failure").unwrap();
        assert_eq!(state.current(&docs).map(|sync| sync.generation()), Ok(2));
    }

    #[test]
    fn the_generation_wraps_like_a_kotlin_long() {
        let docs = root("docs");
        let state = DiscussionSyncState::new([docs.clone()]);
        *DiscussionSyncState::lock(&state.states[0]) = RootSync::Synced {
            generation: i64::MAX,
        };
        state.enter(&docs, "overflow").unwrap();
        assert_eq!(
            state.current(&docs).map(|sync| sync.generation()),
            Ok(i64::MIN)
        );
    }

    #[test]
    fn a_root_outside_the_scope_is_refused_by_every_call() {
        let state = DiscussionSyncState::new([root("docs")]);
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        state.attach(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let archive = root("archive");
        let refused = DiscussionSyncStateError::NotADiscussionRoot(archive.clone());
        assert_eq!(state.current(&archive), Err(refused.clone()));
        assert_eq!(state.is_unsynced(&archive), Err(refused.clone()));
        assert_eq!(state.enter(&archive, "failure"), Err(refused.clone()));
        assert_eq!(state.clear_if(&archive, 1), Err(refused));
        assert_eq!(
            state.current(&archive).unwrap_err().to_string(),
            "not a discussion root: archive"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            state.current(&root("docs")),
            Ok(RootSync::Synced { generation: 0 })
        );
    }

    #[test]
    fn enter_runs_the_callback_after_publishing_and_outside_every_lock() {
        let docs = root("docs");
        let state = Arc::new(DiscussionSyncState::new([docs.clone()]));
        let seen: Arc<Mutex<Vec<RootSync>>> = Arc::default();
        let (weak, record) = (Arc::downgrade(&state), Arc::clone(&seen));
        state.attach(move |entered: &RootName| {
            let state: Arc<DiscussionSyncState> = Weak::upgrade(&weak).unwrap();
            // Re-entering this object proves no lock is held: a held std lock would deadlock or panic here.
            record.lock().unwrap().push(state.current(entered).unwrap());
            // Replacing the callback from inside it is safe: `enter` holds its own `Arc` to the running one.
            state.attach({
                let weak = Weak::clone(&weak);
                let record = Arc::clone(&record);
                move |entered: &RootName| {
                    let state = Weak::upgrade(&weak).unwrap();
                    record.lock().unwrap().push(state.current(entered).unwrap());
                }
            });
        });
        state.enter(&docs, "first").unwrap();
        state.enter(&docs, "second").unwrap(); // the callback runs from unsynced too, and the replacement runs
        assert_eq!(
            *seen.lock().unwrap(),
            [
                RootSync::Unsynced {
                    generation: 1,
                    cause: "first".to_owned()
                },
                RootSync::Unsynced {
                    generation: 2,
                    cause: "second".to_owned()
                },
            ]
        );
    }

    #[test]
    fn concurrent_enters_lose_no_generation() {
        const THREADS: usize = 8;
        const ENTERS: usize = 500;
        let docs = root("docs");
        let state = Arc::new(DiscussionSyncState::new([docs.clone(), root("extra")]));
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        state.attach(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let barrier = Arc::new(Barrier::new(THREADS));
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                let (state, docs, barrier) =
                    (Arc::clone(&state), docs.clone(), Arc::clone(&barrier));
                std::thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..ENTERS {
                        state.enter(&docs, "failure").unwrap();
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let expected = i64::try_from(THREADS * ENTERS).unwrap();
        assert_eq!(
            state.current(&docs).map(|sync| sync.generation()),
            Ok(expected)
        );
        assert_eq!(calls.load(Ordering::SeqCst), THREADS * ENTERS);
        assert_eq!(
            state.current(&root("extra")),
            Ok(RootSync::Synced { generation: 0 })
        );
    }

    #[test]
    fn attach_then_scan_never_misses_a_concurrent_enter() {
        for _ in 0..500 {
            let docs = root("docs");
            let state = Arc::new(DiscussionSyncState::new([docs.clone()]));
            let scheduled = Arc::new(AtomicBool::new(false));
            let barrier = Arc::new(Barrier::new(2));
            let scanner = {
                let (state, docs, scheduled, barrier) = (
                    Arc::clone(&state),
                    docs.clone(),
                    Arc::clone(&scheduled),
                    Arc::clone(&barrier),
                );
                std::thread::spawn(move || {
                    barrier.wait();
                    state.attach(move |_| scheduled.store(true, Ordering::SeqCst));
                    state.is_unsynced(&docs).unwrap()
                })
            };
            barrier.wait();
            state.enter(&docs, "failure").unwrap();
            let scan_saw_unsynced = scanner.join().unwrap();
            assert!(scan_saw_unsynced || scheduled.load(Ordering::SeqCst));
        }
    }
}
