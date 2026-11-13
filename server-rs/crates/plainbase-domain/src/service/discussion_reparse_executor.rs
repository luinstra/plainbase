//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionReparseExecutor.kt`.

use std::any::Any;
use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
// hazard 12: Kotlin's `AtomicLong` (:9) for `closed` and `nextToken`; see the fields.
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Instant;

use indexmap::{IndexMap, IndexSet};

use super::rebuild_scheduler::{panic_message, source_chain};
use crate::discussion::{DiscussionId, DiscussionWatchSink};
use crate::root::{RootAvailability, RootName};
use crate::service::{
    Alarm, AlarmAction, DiscussionReparser, DiscussionSyncState, DiscussionSyncStateError,
    ReparseOutcome, ReparseRootResult, RootSync, ServiceError,
};

/// A hook a recovery runs just before or just after it clears a root's unsynced state, on the recovery's thread.
pub type ClearHook = Box<dyn Fn(&RootName) + Send + Sync>;

/// What [`DiscussionReparseExecutor::new`] wires together: Kotlin's constructor parameters and the Rust-only monotonic
/// clock seam. Kotlin has five with default arguments; [`new`](Self::new) fills them, and a caller overrides one with
/// struct update syntax.
pub struct DiscussionReparseExecutorPorts {
    pub reparser: Arc<DiscussionReparser>,
    pub sync: Arc<DiscussionSyncState>,
    pub availability: Arc<RootAvailability>,
    pub alarm: Arc<dyn Alarm>,
    pub check_delay_millis: i64,
    pub recovery_base_millis: i64,
    pub recovery_max_millis: i64,
    pub before_clear: ClearHook,
    pub after_clear: ClearHook,
    /// Rust-only seam for Kotlin System.nanoTime; signed nanoseconds retain wrapping arithmetic.
    /// Also read under the executor's non-reentrant lock: must not block or re-enter the executor.
    pub nano_time: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl DiscussionReparseExecutorPorts {
    /// Kotlin's defaults: a 3 s delayed check, recovery backoff from 1 s to 5 min, and hooks that do nothing.
    /// The Rust clock seam defaults to the existing real monotonic `nano_time` function.
    pub fn new(
        reparser: Arc<DiscussionReparser>,
        sync: Arc<DiscussionSyncState>,
        availability: Arc<RootAvailability>,
        alarm: Arc<dyn Alarm>,
    ) -> Self {
        Self {
            reparser,
            sync,
            availability,
            alarm,
            check_delay_millis: DiscussionReparseExecutor::DEFAULT_CHECK_DELAY_MILLIS,
            recovery_base_millis: DiscussionReparseExecutor::DEFAULT_RECOVERY_BASE_MILLIS,
            recovery_max_millis: DiscussionReparseExecutor::DEFAULT_RECOVERY_MAX_MILLIS,
            before_clear: Box::new(|_| {}),
            after_clear: Box::new(|_| {}),
            nano_time: Box::new(nano_time),
        }
    }
}

/// Re-parses discussions the watcher reports changed, each soon and once more after a delayed check, re-parses a whole
/// root on a collection change, and recovers an unsynced root with backoff. All work runs on the alarm's thread.
// hazard 12: Kotlin's class (:12) is shared by the watcher's worker, the alarm thread and every thread that calls
// `DiscussionSyncState::enter`. Its mutable state is behind one `Mutex`, its two counters are atomics, and each alarm
// action holds a `Weak`, so a pending action does not keep the executor alive.
pub struct DiscussionReparseExecutor {
    ports: DiscussionReparseExecutorPorts,
    this: Weak<DiscussionReparseExecutor>,
    // hazard 12: Kotlin's `AtomicLong` (:24). `close` sets it without the lock, and it is read both under the lock and
    // outside it.
    closed: AtomicBool,
    // hazard 12: Kotlin's `AtomicLong` (:25). Every increment happens under the lock.
    next_token: AtomicI64,
    state: Mutex<State>,
}

/// Everything Kotlin guards with `synchronized(lock)`.
struct State {
    // hazard 3: Kotlin's `mutableMapOf` is a LinkedHashMap (:26). The inner map's order is the order a drain re-parses
    // in (`take_one_batch`), so it is observable; removals use `shift_remove`, which keeps it. The outer map is only
    // probed.
    pending_ones: IndexMap<RootName, IndexMap<DiscussionId, i64>>,
    // hazard 3: :27, only probed.
    one_drain_tasks: IndexMap<RootName, i64>,
    // hazard 3: :28, `mutableSetOf`, only probed.
    draining_ones: IndexSet<RootName>,
    // hazard 3: :29. The inner map's order is the order `run_checks` re-parses due ids in; kept as for `pending_ones`.
    pending_checks: IndexMap<RootName, IndexMap<DiscussionId, i64>>,
    // hazard 3: :30-32, only probed.
    pending_root_checks: IndexMap<RootName, i64>,
    check_tasks: IndexMap<RootName, i64>,
    roots: IndexMap<RootName, RootTaskState>,
    // hazard 3: :33, `associateWith` over the scope roots, only probed. Its keys never change.
    recovery: IndexMap<RootName, RecoverySlot>,
}

/// Kotlin's `RootTaskState`; the derived default is its initial value.
#[derive(Default)]
struct RootTaskState {
    pending: bool,
    running: bool,
    dirty: bool,
    token: i64,
}

/// Kotlin's `RecoverySlot`; the derived default is its initial value.
#[derive(Default)]
struct RecoverySlot {
    state: RecoveryState,
    failures: i32,
    token: i64,
    fired_while_scheduling: bool,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum RecoveryState {
    #[default]
    Idle,
    Scheduling,
    Pending,
    Running,
}

/// Kotlin's `failure.message ?: ...` fallbacks for a failure without a message (:230, :341, :371, :477). Only a panic
/// without a text payload lacks one here; the `RootUnavailable` arms' fallbacks are unreachable, because that
/// exception always has a message.
const ONE_FAILED: &str = "discussion re-parse failed";
const ROOT_FAILED: &str = "discussion collection re-parse failed";
const RECOVERY_FAILED: &str = "discussion recovery failed";
const NANOS_PER_MILLI: i64 = 1_000_000;

/// One discussion's queued re-parse: its id and the token it was queued with.
type QueuedOne = (DiscussionId, i64);

impl DiscussionReparseExecutor {
    pub const DEFAULT_CHECK_DELAY_MILLIS: i64 = 3_000;
    pub const DEFAULT_RECOVERY_BASE_MILLIS: i64 = 1_000;
    pub const DEFAULT_RECOVERY_MAX_MILLIS: i64 = 300_000;
    pub const MAX_PENDING_ONES: usize = 1_024;

    pub fn new(ports: DiscussionReparseExecutorPorts) -> Arc<Self> {
        let recovery = ports
            .sync
            .scope_roots()
            .iter()
            .map(|root| (root.clone(), RecoverySlot::default()))
            .collect();
        Arc::new_cyclic(|this| Self {
            ports,
            this: Weak::clone(this),
            closed: AtomicBool::new(false),
            next_token: AtomicI64::new(0),
            state: Mutex::new(State {
                pending_ones: IndexMap::new(),
                one_drain_tasks: IndexMap::new(),
                draining_ones: IndexSet::new(),
                pending_checks: IndexMap::new(),
                pending_root_checks: IndexMap::new(),
                check_tasks: IndexMap::new(),
                roots: IndexMap::new(),
                recovery,
            }),
        })
    }

    /// Attaches recovery to the sync state, then schedules it for every root already unsynced and available.
    pub fn start(&self) {
        if self.is_closed() {
            return;
        }
        // Kotlin attaches a bound reference, which holds the executor; a `Weak` avoids the cycle through the sync state.
        // The callback only schedules: it takes this executor's lock briefly and calls `Alarm::after`.
        let this = Weak::clone(&self.this);
        self.ports.sync.attach(move |root| {
            if let Some(this) = this.upgrade() {
                this.schedule_recovery(root);
            }
        });
        for root in self.ports.sync.scope_roots() {
            if self.is_unsynced(root) && self.is_available(root) {
                self.schedule_recovery(root);
            }
        }
    }

    // hazard 11: Kotlin's `requireRoot` throws IllegalArgumentException for a root outside the scope. Its one main caller
    // is the sink below, which `sink_for` checked; the watcher contains a sink call in `runCatching`
    // (DiscussionWatcher.kt:164-169) and logs it.
    pub fn discussion_changed(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<(), DiscussionSyncStateError> {
        self.require_root(root)?;
        self.enqueue_one(root, id);
        self.enqueue_check(root, id);
        Ok(())
    }

    // hazard 11: as `discussion_changed`; the watcher contains the sink's call at DiscussionWatcher.kt:309-312.
    pub fn collection_changed(&self, root: &RootName) -> Result<(), DiscussionSyncStateError> {
        self.require_root(root)?;
        self.enqueue_root(root);
        Ok(())
    }

    // hazard 11: Kotlin throws for a root outside the scope. Its caller builds each sink inside
    // `resources.construct("discussion watcher")` (Application.kt:410-423), so the refusal fails the server start.
    pub fn sink_for(
        self: &Arc<Self>,
        root: &RootName,
    ) -> Result<Box<dyn DiscussionWatchSink>, DiscussionSyncStateError> {
        self.require_root(root)?;
        Ok(Box::new(ReparseSink {
            executor: Arc::clone(self),
            root: root.clone(),
        }))
    }

    /// Stops all later work. Idempotent; a failure to close the alarm is logged, never returned.
    pub fn close(&self) {
        if self
            .closed
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        // hazard 13: Kotlin's `(alarm as? AutoCloseable)?.close()` is a type test; `Alarm::close` defaults to doing
        // nothing. It runs without the lock, as in Kotlin.
        // hazard 11: Kotlin catches any Throwable from it and logs at warn (:64-68); a panic is caught the same way.
        let closing = panic::catch_unwind(AssertUnwindSafe(|| self.ports.alarm.close()))
            .unwrap_or_else(|payload| Err(panic_message(payload)));
        if let Err(failure) = closing {
            tracing::warn!(error = %source_chain(&*failure), "closing the discussion re-parse alarm failed");
        }
    }

    fn enqueue_one(&self, root: &RootName, id: &DiscussionId) {
        let mut collapse = false;
        let mut schedule_token = None;
        {
            // hazard 12: Kotlin `synchronized(lock)` (:74); see `lock`.
            let mut guard = self.lock();
            if self.is_closed() {
                return;
            }
            let state = &mut *guard;
            if let Some(root_task) = state.roots.get_mut(root)
                && (root_task.pending || root_task.running)
            {
                if root_task.running {
                    root_task.dirty = true;
                }
                return;
            }
            // Kotlin evaluates `putIfAbsent`'s value, and so takes a token, even when the id is already queued.
            let token = self.next_token();
            // hazard 3: `getOrPut` (:81) appends a new root at the end, as `entry().or_default()` does, and `putIfAbsent`
            // leaves a queued id where it is.
            let pending = state.pending_ones.entry(root.clone()).or_default();
            pending.entry(id.clone()).or_insert(token);
            if pending.len() > Self::MAX_PENDING_ONES {
                state.pending_ones.shift_remove(root);
                state.one_drain_tasks.shift_remove(root);
                collapse = true;
            } else if !state.draining_ones.contains(root)
                && !state.one_drain_tasks.contains_key(root)
            {
                let token = self.next_token();
                state.one_drain_tasks.insert(root.clone(), token);
                schedule_token = Some(token);
            }
        }
        if collapse {
            self.enqueue_root(root);
        } else if let Some(token) = schedule_token {
            self.schedule_one_drain(root, token);
        }
    }

    fn enqueue_check(&self, root: &RootName, id: &DiscussionId) {
        // hazard 14: `TimeUnit.toNanos` saturates, and the `Long` addition wraps.
        let due_at = (self.ports.nano_time)().wrapping_add(
            self.ports
                .check_delay_millis
                .max(0)
                .saturating_mul(NANOS_PER_MILLI),
        );
        let schedule = {
            // hazard 12: Kotlin `synchronized(lock)` (:103).
            let mut guard = self.lock();
            if self.is_closed() {
                return;
            }
            let state = &mut *guard;
            if let Some(root_due) = state.pending_root_checks.get_mut(root) {
                *root_due = due_at;
            } else {
                // hazard 3: `getOrPut` (:108), as at :81; an id already waiting keeps its place and takes the new time.
                let pending = state.pending_checks.entry(root.clone()).or_default();
                pending.insert(id.clone(), due_at);
                if pending.len() > Self::MAX_PENDING_ONES {
                    // hazard 2: `maxOrNull` (:112) compares the `Long` values as signed numbers, not wrap-aware as `is_due`
                    // does; `max` on `i64` is the same. The map holds over 1,024 entries, so the fallback is unreachable.
                    let latest = pending.values().copied().max().unwrap_or(due_at);
                    state.pending_checks.shift_remove(root);
                    state.pending_root_checks.insert(root.clone(), latest);
                }
            }
            self.arm_check_locked(state, root)
        };
        if let Some((token, delay_millis)) = schedule {
            self.schedule_check(root, token, delay_millis);
        }
    }

    fn enqueue_root(&self, root: &RootName) {
        let token = {
            // hazard 12: Kotlin `synchronized(lock)` (:122).
            let mut guard = self.lock();
            if self.is_closed() {
                return;
            }
            let state = &mut *guard;
            let task = state.roots.entry(root.clone()).or_default();
            if task.running {
                task.dirty = true;
                return;
            }
            if task.pending {
                return;
            }
            task.pending = true;
            let token = self.next_token();
            task.token = token;
            state.pending_ones.shift_remove(root);
            state.one_drain_tasks.shift_remove(root);
            token
        };
        self.schedule_root(root, token);
    }

    fn schedule_one_drain(&self, root: &RootName, token: i64) {
        let drained = root.clone();
        let action = self.action(move |this| this.run_ones(&drained, token));
        // hazard 11: Kotlin's `catch (Throwable)` (:142) releases the drain token, so a later event can schedule again,
        // and logs (:147). A panicking alarm takes the same arm. Kotlin then rethrows a JVM `Error` (:146); a panic stands
        // for a RuntimeException, so it is not rethrown.
        if let Err(failure) = self.schedule_on(0, action) {
            {
                // hazard 12: Kotlin `synchronized(lock)` (:143).
                let mut state = self.lock();
                if state.one_drain_tasks.get(root) == Some(&token) {
                    state.one_drain_tasks.shift_remove(root);
                }
            }
            tracing::error!(error = %source_chain(&*failure), "could not schedule discussion re-parse work");
        }
    }

    fn schedule_root(&self, root: &RootName, token: i64) {
        let rescanned = root.clone();
        let action = self.action(move |this| this.run_root(&rescanned, token));
        // hazard 11: Kotlin's `catch (Throwable)` (:154) releases the pending root, so a later event can schedule again,
        // and logs (:163); as at :142-147, a panicking alarm takes it and nothing is rethrown (:162).
        if let Err(failure) = self.schedule_on(0, action) {
            {
                // hazard 12: Kotlin `synchronized(lock)` (:155).
                let mut state = self.lock();
                if let Some(task) = state.roots.get_mut(root)
                    && task.token == token
                    && task.pending
                {
                    task.pending = false;
                    task.dirty = false;
                }
            }
            tracing::error!(error = %source_chain(&*failure), "could not schedule discussion collection re-parse");
        }
    }

    fn run_ones(&self, root: &RootName, token: i64) {
        if !self.start_one_drain(root, token) {
            return;
        }
        // hazard 11: Kotlin's `finally` (:171) ends the drain after any throw. The drain runs under `catch_unwind`, so the
        // reset below also runs on a panic, which then leaves the run, as Kotlin's exception leaves after its `finally`.
        let drained = panic::catch_unwind(AssertUnwindSafe(|| self.drain_ones(root)));
        self.resume_one_drain(root);
        if let Err(payload) = drained {
            panic::resume_unwind(payload);
        }
    }

    fn start_one_drain(&self, root: &RootName, token: i64) -> bool {
        // hazard 12: Kotlin `synchronized(lock)` (:176).
        let mut state = self.lock();
        if self.is_closed() || state.one_drain_tasks.get(root) != Some(&token) {
            return false;
        }
        state.one_drain_tasks.shift_remove(root);
        state.draining_ones.insert(root.clone())
    }

    fn drain_ones(&self, root: &RootName) {
        loop {
            let Some(batch) = self.take_one_batch(root) else {
                return;
            };
            if batch.is_empty() {
                return;
            }
            if !self.drain_batch(root, &batch) || self.has_root_work(root) {
                return;
            }
        }
    }

    fn take_one_batch(&self, root: &RootName) -> Option<Vec<QueuedOne>> {
        // hazard 12: Kotlin `synchronized(lock)` (:193); each `return@synchronized` (:194, :197) leaves the guarded
        // block, as each `return` here drops the guard.
        let mut state = self.lock();
        if self.is_closed() {
            return None;
        }
        if Self::has_root_work_locked(&state, root) {
            state.pending_ones.shift_remove(root);
            return None;
        }
        Some(
            state
                .pending_ones
                .shift_remove(root)
                .map(|pending| pending.into_iter().collect())
                .unwrap_or_default(),
        )
    }

    fn drain_batch(&self, root: &RootName, batch: &[QueuedOne]) -> bool {
        for index in 0..batch.len() {
            // Kotlin's close interrupt stopped this work at its next permit wait, which can be inside the current
            // discussion; a Rust close stops it between discussions.
            if self.is_closed() {
                return false;
            }
            if self.has_root_work(root) {
                return false;
            }
            if !self.is_available(root) || self.is_unsynced(root) {
                // hazard 1: `drop` (:207) is on a List, so `index` counts elements; `batch[index..]` is the same tail.
                self.restore_ones(root, &batch[index..]);
                return false;
            }
            if !self.apply_one(root, batch, index) {
                return false;
            }
        }
        true
    }

    fn apply_one(&self, root: &RootName, batch: &[QueuedOne], index: usize) -> bool {
        let id = &batch[index].0;
        // hazard 11: the try (:218-221) runs under `catch_unwind` (`contained`), because the drain flag is a liveness flag:
        // a panic stands for a Kotlin RuntimeException, which `catch (Exception)` (:229) takes.
        let settled = contained(ONE_FAILED, || {
            if succeeded(&self.ports.reparser.settle(root, id)?) {
                self.reset_backoff(root);
            }
            Ok(())
        });
        match settled {
            Ok(()) => true,
            // hazard 11: `catch (RootUnavailable)` (:222) and `catch (Exception)` (:229) do the same with the failure's
            // message, which a `RootUnavailable` always has; `ServiceError`'s variants are transparent, so `to_string` is
            // that message (D3 rule 8).
            Err(failure) => {
                self.enter(root, &failure.to_string());
                // hazard 1: `drop` (:224, :231) on a List, as at :207.
                self.restore_ones(root, &batch[index..]);
                false
            }
        }
    }

    fn resume_one_drain(&self, root: &RootName) {
        let token = {
            // hazard 12: Kotlin `synchronized(lock)` (:237).
            let mut state = self.lock();
            state.draining_ones.shift_remove(root);
            self.can_schedule_one_drain_locked(&state, root)
                .then(|| self.reserve_one_drain_locked(&mut state, root))
        };
        if let Some(token) = token {
            self.schedule_one_drain(root, token);
        }
    }

    fn can_schedule_one_drain_locked(&self, state: &State, root: &RootName) -> bool {
        !self.is_closed()
            && state
                .pending_ones
                .get(root)
                .is_some_and(|pending| !pending.is_empty())
            && !Self::has_root_work_locked(state, root)
            && !state.one_drain_tasks.contains_key(root)
            && !state.draining_ones.contains(root)
            && self.is_available(root)
            && !self.is_unsynced(root)
    }

    fn reserve_one_drain_locked(&self, state: &mut State, root: &RootName) -> i64 {
        let token = self.next_token();
        state.one_drain_tasks.insert(root.clone(), token);
        token
    }

    fn has_root_work(&self, root: &RootName) -> bool {
        // hazard 12: Kotlin `synchronized(lock)` (:260).
        Self::has_root_work_locked(&self.lock(), root)
    }

    fn has_root_work_locked(state: &State, root: &RootName) -> bool {
        state
            .roots
            .get(root)
            .is_some_and(|task| task.pending || task.running)
    }

    fn restore_ones(&self, root: &RootName, remaining: &[QueuedOne]) {
        // hazard 12: Kotlin `synchronized(lock)` (:266).
        let mut guard = self.lock();
        if self.is_closed() {
            return;
        }
        let state = &mut *guard;
        if Self::has_root_work_locked(state, root) {
            return;
        }
        // hazard 3: `getOrPut` (:270) as at :81; a restored id goes after the ids queued since, as `putIfAbsent` adds it.
        let pending = state.pending_ones.entry(root.clone()).or_default();
        for (id, token) in remaining {
            pending.entry(id.clone()).or_insert(*token);
        }
    }

    fn schedule_pending_ones(&self, root: &RootName) {
        let token = {
            // hazard 12: Kotlin `synchronized(lock)` (:276).
            let mut state = self.lock();
            self.can_schedule_one_drain_locked(&state, root)
                .then(|| self.reserve_one_drain_locked(&mut state, root))
        };
        if let Some(token) = token {
            self.schedule_one_drain(root, token);
        }
    }

    fn run_checks(&self, root: &RootName, token: i64) {
        let mut run_root = false;
        let mut due_ids = Vec::new();
        let next_schedule = {
            // hazard 12: Kotlin `synchronized(lock)` (:285).
            let mut guard = self.lock();
            if self.is_closed() || guard.check_tasks.get(root) != Some(&token) {
                return;
            }
            let state = &mut *guard;
            state.check_tasks.shift_remove(root);
            let now = (self.ports.nano_time)();
            if let Some(&root_due) = state.pending_root_checks.get(root) {
                if is_due(root_due, now) {
                    state.pending_root_checks.shift_remove(root);
                    run_root = true;
                }
            } else {
                if let Some(pending) = state.pending_checks.get_mut(root) {
                    due_ids = pending
                        .iter()
                        .filter(|&(_, &due_at)| is_due(due_at, now))
                        .map(|(id, _)| id.clone())
                        .collect();
                    pending.retain(|_, due_at| !is_due(*due_at, now));
                }
                if state
                    .pending_checks
                    .get(root)
                    .is_none_or(IndexMap::is_empty)
                {
                    state.pending_checks.shift_remove(root);
                }
            }
            self.arm_check_locked(state, root)
        };
        if let Some((next_token, delay_millis)) = next_schedule {
            self.schedule_check(root, next_token, delay_millis);
        }
        if run_root {
            self.enqueue_root(root);
        } else {
            for id in &due_ids {
                // Kotlin's close interrupt stopped this work at its next permit wait, which can be inside the current
                // discussion; a Rust close stops it between discussions.
                if self.is_closed() {
                    break;
                }
                self.run_one_direct(root, id);
            }
        }
    }

    fn arm_check_locked(&self, state: &mut State, root: &RootName) -> Option<(i64, i64)> {
        if state.check_tasks.contains_key(root) {
            return None;
        }
        // hazard 2: `minOrNull` (:309) compares the `Long` values as signed numbers, as `min` on `i64` does.
        let due_at = state.pending_root_checks.get(root).copied().or_else(|| {
            state
                .pending_checks
                .get(root)
                .and_then(|pending| pending.values().copied().min())
        })?;
        let token = self.next_token();
        state.check_tasks.insert(root.clone(), token);
        // hazard 14: Kotlin `Long` subtraction wraps.
        let remaining = due_at.wrapping_sub((self.ports.nano_time)()).max(0);
        let delay_millis = if remaining == 0 {
            0
        } else {
            1 + (remaining - 1) / NANOS_PER_MILLI
        };
        Some((token, delay_millis))
    }

    fn schedule_check(&self, root: &RootName, token: i64, delay_millis: i64) {
        let checked = root.clone();
        let action = self.action(move |this| this.run_checks(&checked, token));
        // hazard 11: Kotlin's `catch (Throwable)` (:320) releases the check token, so a later event can arm again, and logs
        // (:325); as at :142-147, a panicking alarm takes it and nothing is rethrown (:324).
        if let Err(failure) = self.schedule_on(delay_millis, action) {
            {
                // hazard 12: Kotlin `synchronized(lock)` (:321).
                let mut state = self.lock();
                if state.check_tasks.get(root) == Some(&token) {
                    state.check_tasks.shift_remove(root);
                }
            }
            tracing::error!(error = %source_chain(&*failure), "could not schedule discussion re-parse check");
        }
    }

    fn run_one_direct(&self, root: &RootName, id: &DiscussionId) {
        if !self.is_available(root) {
            return;
        }
        // hazard 11: the try (:333-335) runs under `catch_unwind` (D3: a failure marks the root unsynced); a panic stands
        // for a Kotlin RuntimeException, which `catch (Exception)` (:340) takes.
        let settled = contained(ONE_FAILED, || {
            if succeeded(&self.ports.reparser.settle(root, id)?) {
                self.reset_backoff(root);
            }
            Ok(())
        });
        // hazard 11: `catch (RootUnavailable)` (:336) and `catch (Exception)` (:340) both mark the root unsynced with the
        // failure's message, as at :222-232.
        if let Err(failure) = settled {
            self.enter(root, &failure.to_string());
        }
    }

    fn run_root(&self, root: &RootName, token: i64) {
        {
            // hazard 12: Kotlin `synchronized(lock)` (:346).
            let mut guard = self.lock();
            if self.is_closed() {
                return;
            }
            let state = &mut *guard;
            let Some(task) = state.roots.get_mut(root) else {
                return;
            };
            if !task.pending || task.token != token {
                return;
            }
            task.pending = false;
            state.pending_ones.shift_remove(root);
            state.one_drain_tasks.shift_remove(root);
            if task.running {
                task.dirty = true;
                return;
            }
            task.running = true;
        }
        // hazard 11: the try (:359-365) runs under `catch_unwind` (`contained`), because `running` is a liveness flag (D3
        // section 4): a panic stands for a Kotlin RuntimeException, which `catch (Exception)` (:370) takes.
        let outcome = contained(ROOT_FAILED, || {
            if self.is_available(root) {
                match self.ports.reparser.reparse_root(root, false)? {
                    ReparseRootResult::Complete { applied } => {
                        if applied {
                            self.reset_backoff(root);
                        }
                    }
                    // A refusal from `enter` is Kotlin's IllegalArgumentException inside the try, so it is caught below.
                    ReparseRootResult::Failed { cause } => {
                        self.ports.sync.enter(root, &cause).map_err(refused)?;
                    }
                }
            }
            Ok(())
        });
        // hazard 11: `catch (RootUnavailable)` (:366) and `catch (Exception)` (:370) mark the root unsynced with the
        // failure's message, as at :222-232. Kotlin's `finally` (:372) also runs after a catch arm throws (the sync state's
        // callback), so the arms run under `catch_unwind`; a panic from one is resumed after the reset.
        let arms = panic::catch_unwind(AssertUnwindSafe(|| {
            if let Err(failure) = outcome {
                self.enter(root, &failure.to_string());
            }
        }));
        let rerun = {
            // hazard 12: Kotlin `synchronized(lock)` in the `finally` (:373).
            let mut state = self.lock();
            // `getValue` (:374) throws for a missing key; the lock above found the entry, and no entry is ever removed.
            let task = state
                .roots
                .get_mut(root)
                .unwrap_or_else(|| panic!("Key {} is missing in the map.", root.value()));
            task.running = false;
            if !self.is_closed() && task.dirty {
                task.dirty = false;
                task.pending = true;
                task.token = self.next_token();
                Some(task.token)
            } else {
                None
            }
        };
        if let Some(next) = rerun {
            self.schedule_root(root, next);
        }
        if let Err(payload) = arms {
            panic::resume_unwind(payload);
        }
    }

    fn schedule_recovery(&self, root: &RootName) {
        let (delay, token) = {
            // hazard 12: Kotlin `synchronized(lock)` (:392).
            let mut guard = self.lock();
            if self.is_closed() || !self.is_available(root) {
                return;
            }
            let Some(slot) = guard.recovery.get_mut(root) else {
                return;
            };
            if slot.state != RecoveryState::Idle {
                return;
            }
            slot.state = RecoveryState::Scheduling;
            slot.fired_while_scheduling = false;
            let delay = self.recovery_delay(slot.failures);
            let token = self.next_token();
            slot.token = token;
            (delay, token)
        };
        let recovered = root.clone();
        let action = self.action(move |this| this.run_recovery(&recovered, token));
        // hazard 11: Kotlin's `catch (Throwable)` (:407) keeps the failure, logs it (:409), and the block below returns
        // the slot to idle, so a later `enter` schedules again. A panicking alarm takes the same arm. Kotlin then rethrows
        // a JVM `Error` (:423); a panic stands for a RuntimeException, so it is not rethrown.
        let scheduled = match self.schedule_on(delay, action) {
            Ok(()) => true,
            Err(failure) => {
                tracing::error!(error = %source_chain(&*failure), "could not schedule discussion recovery");
                false
            }
        };
        let run_now = {
            // hazard 12: Kotlin `synchronized(lock)` (:411).
            let mut guard = self.lock();
            let Some(slot) = guard.recovery.get_mut(root) else {
                return;
            };
            if slot.token != token || slot.state != RecoveryState::Scheduling {
                return;
            }
            if !scheduled || self.is_closed() {
                slot.state = RecoveryState::Idle;
                slot.fired_while_scheduling = false;
                false
            } else {
                slot.state = RecoveryState::Pending;
                std::mem::take(&mut slot.fired_while_scheduling)
            }
        };
        if run_now {
            self.post_recovery(root, token);
        }
    }

    fn post_recovery(&self, root: &RootName, token: i64) {
        let recovered = root.clone();
        let action = self.action(move |this| this.run_recovery(&recovered, token));
        // hazard 11: Kotlin's `catch (Throwable)` (:430) returns the pending slot to idle, so a later `enter` schedules
        // again, and logs (:436); as at :142-147, a panicking alarm takes it and nothing is rethrown (:435).
        if let Err(failure) = self.schedule_on(0, action) {
            {
                // hazard 12: Kotlin `synchronized(lock)` (:431).
                let mut state = self.lock();
                if let Some(slot) = state.recovery.get_mut(root)
                    && slot.token == token
                    && slot.state == RecoveryState::Pending
                {
                    slot.state = RecoveryState::Idle;
                }
            }
            tracing::error!(error = %source_chain(&*failure), "could not re-post discussion recovery");
        }
    }

    fn run_recovery(&self, root: &RootName, token: i64) {
        {
            // hazard 12: Kotlin `synchronized(lock)` (:441).
            let mut guard = self.lock();
            if self.is_closed() {
                return;
            }
            let Some(slot) = guard.recovery.get_mut(root) else {
                return;
            };
            if slot.token != token {
                return;
            }
            if slot.state == RecoveryState::Scheduling {
                slot.fired_while_scheduling = true;
                return;
            }
            if slot.state != RecoveryState::Pending {
                return;
            }
            slot.state = RecoveryState::Running;
        }
        let mut cleared = false;
        // hazard 11: the try (:454-470) runs under `catch_unwind` (`contained`), because the recovery slot is a liveness
        // flag: a panic stands for a Kotlin RuntimeException, which `catch (Exception)` (:476) takes.
        let outcome = contained(RECOVERY_FAILED, || self.recover(root, &mut cleared));
        // hazard 11: `catch (RootUnavailable)` (:471) and `catch (Exception)` (:476) mark the root unsynced with the
        // failure's message, as at :222-232. The arms run under `catch_unwind` and `finish_recovery` runs after them on
        // every path: Kotlin calls `finishRecovery` after the try, not in a `finally`, so an arm that throws would leave the
        // slot running. The arms' only throw is the sync state's callback, which this executor attached and which returns
        // at once for a running slot, so the difference cannot be reached with the production wiring; a panic is resumed
        // after the reset.
        let arms = panic::catch_unwind(AssertUnwindSafe(|| {
            if let Err(failure) = outcome {
                self.enter(root, &failure.to_string());
            }
        }));
        if self.finish_recovery(root, cleared) {
            self.schedule_recovery(root);
        }
        if let Err(payload) = arms {
            panic::resume_unwind(payload);
        }
    }

    /// The try body of Kotlin's `runRecovery` (:455-469). `cleared` outlives a failure, as Kotlin's `var` does.
    fn recover(&self, root: &RootName, cleared: &mut bool) -> Result<(), ServiceError> {
        if !self.is_available(root) {
            return Ok(());
        }
        let RootSync::Unsynced { generation, .. } =
            self.ports.sync.current(root).map_err(refused)?
        else {
            return Ok(());
        };
        match self.ports.reparser.reparse_root(root, true)? {
            ReparseRootResult::Complete { .. } => {
                (self.ports.before_clear)(root);
                *cleared = self.ports.reparser.with_rows_write(|_| {
                    self.ports.sync.clear_if(root, generation).map_err(refused)
                })?;
                if *cleared {
                    (self.ports.after_clear)(root);
                    self.schedule_pending_ones(root);
                }
            }
            ReparseRootResult::Failed { .. } => {}
        }
        Ok(())
    }

    fn finish_recovery(&self, root: &RootName, cleared: bool) -> bool {
        // hazard 12: Kotlin `synchronized(lock)` (:482).
        let mut guard = self.lock();
        // `getValue` (:483) throws for a missing key; `run_recovery` found the slot, and the slots never change.
        let slot = guard
            .recovery
            .get_mut(root)
            .unwrap_or_else(|| panic!("Key {} is missing in the map.", root.value()));
        slot.state = RecoveryState::Idle;
        let state = self.sync_state(root);
        if matches!(state, RootSync::Synced { .. }) || cleared {
            slot.failures = 0;
        } else {
            // hazard 14: Kotlin `Int` increment wraps.
            slot.failures = slot.failures.wrapping_add(1);
        }
        // Kotlin's `cancelled` parameter (:482, :487) is set only by its interrupt arm (:473-475); no Rust thread can be
        // interrupted, so it is dropped.
        !self.is_closed() && self.is_available(root) && matches!(state, RootSync::Unsynced { .. })
    }

    fn reset_backoff(&self, root: &RootName) {
        // hazard 12: Kotlin `synchronized(lock)` (:491).
        if let Some(slot) = self.lock().recovery.get_mut(root) {
            slot.failures = 0;
        }
    }

    fn recovery_delay(&self, failures: i32) -> i64 {
        let max = self.ports.recovery_max_millis;
        let mut delay = self.ports.recovery_base_millis.max(1);
        // hazard 14: Kotlin `Long` multiplication wraps; `repeat` runs no times for a negative count, as an empty range
        // does.
        for _ in 0..failures.min(30) {
            delay = delay.wrapping_mul(2).min(max);
        }
        delay.min(max)
    }

    /// An alarm action that runs `work` on this executor while it is alive.
    fn action(&self, work: impl FnOnce(&Self) + Send + 'static) -> AlarmAction {
        let this = Weak::clone(&self.this);
        Box::new(move || {
            if let Some(this) = this.upgrade() {
                work(&this);
            }
        })
    }

    /// `alarm.after`, with a panic treated like the failure Kotlin's `catch (Throwable)` takes.
    fn schedule_on(
        &self,
        delay_millis: i64,
        action: AlarmAction,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        panic::catch_unwind(AssertUnwindSafe(|| {
            self.ports.alarm.after(delay_millis, action)
        }))
        .unwrap_or_else(|payload| Err(panic_message(payload)))
    }

    fn is_available(&self, root: &RootName) -> bool {
        self.ports.availability.current().is_available(root)
    }

    // hazard 11: Kotlin's `sync` calls throw IllegalArgumentException for a root outside the scope. Every root that reaches
    // these three passed `require_root` or comes from the scope, so the refusal marks a bug: a panic with its message.
    fn is_unsynced(&self, root: &RootName) -> bool {
        matches!(self.sync_state(root), RootSync::Unsynced { .. })
    }

    fn sync_state(&self, root: &RootName) -> RootSync {
        self.ports
            .sync
            .current(root)
            .unwrap_or_else(|refused| panic!("{refused}"))
    }

    /// `sync.enter` in a catch arm. Its callback is this executor's `schedule_recovery`, so it runs without the lock.
    fn enter(&self, root: &RootName, cause: &str) {
        if let Err(refused) = self.ports.sync.enter(root, cause) {
            panic!("{refused}");
        }
    }

    fn require_root(&self, root: &RootName) -> Result<(), DiscussionSyncStateError> {
        self.ports.sync.current(root).map(|_| ())
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Kotlin's `nextToken.incrementAndGet()`.
    fn next_token(&self) -> i64 {
        // hazard 14: `AtomicLong` wraps on overflow, as `fetch_add` does.
        self.next_token
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1)
    }

    // hazard 12: Kotlin's `synchronized(lock)` monitor is reentrant; this `Mutex` is not, so nothing may take it twice on
    // one thread. Under it run map and token work, the `nano_time` callback (which must not block or re-enter),
    // `availability.current()` (a read lock that clones an `Arc`) and `sync.current` (a per-root lock that calls out to
    // nothing). `Alarm::after`, every re-parse, `sync.enter`,
    // `with_rows_write` and the clear hooks run with it released. `sync.enter` runs the callback `start` attached,
    // `schedule_recovery`, on the calling thread: it takes this lock afresh and only schedules, so `enter` may be called
    // from a re-parse, a hook or another service. A poisoned lock recovers with `into_inner`, as a Kotlin monitor is
    // released by a throw.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Kotlin's anonymous sink (:56-59). It holds the executor, as the inner object holds `this`.
struct ReparseSink {
    executor: Arc<DiscussionReparseExecutor>,
    root: RootName,
}

// `sink_for` checked the root and the scope never changes, so the refusal Kotlin's `requireRoot` would throw here is
// unreachable; it panics with its message, which the watcher contains (DiscussionWatchSink's doc).
impl DiscussionWatchSink for ReparseSink {
    // hazard 12: called from the discussion watcher's worker thread (:57); the executor is `Sync`.
    fn discussion_changed(&self, id: &DiscussionId) {
        if let Err(refused) = self.executor.discussion_changed(&self.root, id) {
            panic!("{refused}");
        }
    }

    // hazard 12: as above (:58).
    fn collection_changed(&self) {
        if let Err(refused) = self.executor.collection_changed(&self.root) {
            panic!("{refused}");
        }
    }
}

/// A successful apply, which resets the recovery backoff (:220, :335).
fn succeeded(outcome: &ReparseOutcome) -> bool {
    matches!(outcome, ReparseOutcome::Applied { state, .. } if state != "failed")
}

/// A Kotlin try body whose catch-all is `catch (Exception)`. A panic stands for a RuntimeException: it becomes `Internal`
/// with the panic's text, or with `fallback` when it carries none, as Kotlin stores `failure.message ?: fallback`.
fn contained<T>(
    fallback: &str,
    body: impl FnOnce() -> Result<T, ServiceError>,
) -> Result<T, ServiceError> {
    panic::catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|payload| {
        Err(ServiceError::Internal(
            panic_text(&*payload).unwrap_or(fallback).into(),
        ))
    })
}

/// The text of a `panic!` payload.
fn panic_text(payload: &(dyn Any + Send)) -> Option<&str> {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
}

/// A scope refusal inside a try body: Kotlin's IllegalArgumentException, which the body's `catch (Exception)` takes.
fn refused(refusal: DiscussionSyncStateError) -> ServiceError {
    ServiceError::Internal(Box::new(refusal))
}

/// Kotlin's `isDue`: compared by difference, so it holds across a wrap of the clock.
fn is_due(due_at: i64, now: i64) -> bool {
    // hazard 14: Kotlin `Long` subtraction wraps.
    due_at.wrapping_sub(now) <= 0
}

/// Kotlin's `System.nanoTime()`: monotonic nanoseconds from an arbitrary origin, here the first call.
fn nano_time() -> i64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let elapsed = ORIGIN.get_or_init(Instant::now).elapsed().as_nanos();
    i64::try_from(elapsed).expect("a Long of nanoseconds lasts 292 years")
}

// Every Kotlin test of the executor runs over `DiscussionWorld` or the reparse fixture, which are built on the real
// discussion adapters (T2). These Rust-only tests run the same flows over in-crate fakes, plus one per liveness reset and
// D3 site; a comment names the Kotlin test whose flow a test follows.
#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;
    use std::sync::Condvar;
    use std::sync::atomic::AtomicUsize;
    use std::thread;
    use std::time::Duration;

    use time::OffsetDateTime;

    use super::*;
    use crate::content::TreePath;
    use crate::discussion::{
        AnchorMatch, BootTombstone, CachedMatch, CollectionVisit, DiscussionPersistenceFailure,
        DiscussionRow, DiscussionRowWriter, DiscussionRows, DiscussionStore, EntriesRead,
        EntryListing, EntryName, EntryPath, EntryPut, EntryRow, EntryVersion, RowReadError,
        RowUpdate, RowWriterBody, Stamp, StoreWrite, Tombstone,
    };
    use crate::page::PageId;
    use crate::root::UnavailableCause;
    use crate::service::discussion_full_reads::tests::FakeStore;
    use crate::service::{DiscussionFullReads, RootStoreError, RootUnavailable};

    fn root() -> RootName {
        RootName::require("docs").unwrap()
    }

    fn discussion_id(value: u32) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }

    fn vanished() -> RootUnavailable {
        RootUnavailable {
            root: root(),
            reason: UnavailableCause::Vanished,
        }
    }

    /// No entries: the derivation writes an `incomplete` row.
    fn empty_read() -> EntriesRead {
        EntriesRead::Present {
            entries: Vec::new(),
            comment_count: 0,
        }
    }

    fn failed_read(cause: &str) -> EntriesRead {
        EntriesRead::Failed {
            cause: cause.to_owned(),
        }
    }

    fn failed_walk() -> CollectionVisit {
        CollectionVisit::Failed {
            cause: "temporary".to_owned(),
        }
    }

    /// What the fake alarm does with one `after` call.
    #[derive(Clone, Copy)]
    enum Plan {
        Queue,
        Fail,
        Panic,
        /// Runs the action on another thread and waits for it before returning, the threaded-alarm interleaving where
        /// the worker finishes first. Real alarms must never wait for actions. This fake can wait only because the
        /// executor calls `after` outside its own lock.
        Race,
    }

    struct Queued {
        delay: i64,
        due: i64,
        action: AlarmAction,
    }

    /// Rust fake of Kotlin's `ManualDiscussionAlarm`, using shared logical time instead of System.nanoTime and sleep.
    /// Running a queued action advances to its due time with this fake's lock released.
    /// `script` sees each call's delay and index and picks what the call does.
    struct TestAlarm {
        script: Box<dyn Fn(i64, usize) -> Plan + Send + Sync>,
        calls: AtomicUsize,
        queued: Mutex<Vec<Queued>>,
        delays: Mutex<Vec<i64>>,
        closes: AtomicUsize,
        now: Arc<AtomicI64>,
    }

    impl TestAlarm {
        fn new() -> Self {
            Self::scripted(|_, _| Plan::Queue)
        }

        fn scripted(script: impl Fn(i64, usize) -> Plan + Send + Sync + 'static) -> Self {
            Self {
                script: Box::new(script),
                calls: AtomicUsize::new(0),
                queued: Mutex::new(Vec::new()),
                delays: Mutex::new(Vec::new()),
                closes: AtomicUsize::new(0),
                now: Arc::new(AtomicI64::new(0)),
            }
        }

        /// The delay of every queued call, run or not.
        fn delays(&self) -> Vec<i64> {
            self.delays.lock().unwrap().clone()
        }

        /// The delays of the actions still queued.
        fn queued_delays(&self) -> Vec<i64> {
            self.queued
                .lock()
                .unwrap()
                .iter()
                .map(|q| q.delay)
                .collect()
        }

        /// Kotlin's `pendingImmediateCount`.
        fn immediate(&self) -> usize {
            self.queued_delays()
                .into_iter()
                .filter(|&delay| delay == 0)
                .count()
        }

        /// The earliest due action, or the first queued with `delay`.
        fn take(&self, delay: Option<i64>) -> Option<Queued> {
            let mut queued = self.queued.lock().unwrap();
            let index = match delay {
                None => queued
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, q)| q.due)
                    .map(|(index, _)| index),
                Some(delay) => queued.iter().position(|q| q.delay == delay),
            }?;
            Some(queued.remove(index))
        }

        fn run(&self, queued: Queued) {
            self.now.fetch_max(queued.due, Ordering::SeqCst);
            (queued.action)();
        }

        fn run_next(&self, delay: Option<i64>) {
            let queued = self
                .take(delay)
                .unwrap_or_else(|| panic!("no scheduled task for delay {delay:?}"));
            self.run(queued);
        }

        fn run_all(&self, delay: Option<i64>) {
            while let Some(queued) = self.take(delay) {
                self.run(queued);
            }
        }
    }

    impl Alarm for TestAlarm {
        fn after(
            &self,
            delay_millis: i64,
            action: AlarmAction,
        ) -> Result<(), Box<dyn Error + Send + Sync>> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            match (self.script)(delay_millis, call) {
                Plan::Queue => {}
                Plan::Fail => return Err("fixture alarm failure".into()),
                // Raised before either lock is taken, so it poisons nothing of this fake's.
                Plan::Panic => panic!("fixture alarm panic"),
                Plan::Race => {
                    thread::spawn(action).join().unwrap();
                    return Ok(());
                }
            }
            let wait = delay_millis.max(0).saturating_mul(NANOS_PER_MILLI);
            self.delays.lock().unwrap().push(delay_millis);
            self.queued.lock().unwrap().push(Queued {
                delay: delay_millis,
                due: self.now.load(Ordering::SeqCst).wrapping_add(wait),
                action,
            });
            Ok(())
        }

        fn close(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Err("fixture close failure".into())
        }
    }

    type VisitAnswer = Box<
        dyn Fn(
                usize,
                &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
            ) -> Result<CollectionVisit, RootStoreError>
            + Send
            + Sync,
    >;
    type ReadAnswer =
        Box<dyn Fn(&DiscussionId, bool) -> Result<EntriesRead, RootStoreError> + Send + Sync>;

    /// A discussion store scripted per call: `visit` is told its 1-based call number, and `read` whether it is the row
    /// pass's empty-set probe. Every stamp is `None`, so a rescan never reads a row. Full reads are recorded in order.
    struct Store {
        visit: VisitAnswer,
        read: ReadAnswer,
        visits: AtomicUsize,
        reads: Mutex<Vec<DiscussionId>>,
    }

    impl Store {
        /// An empty collection, and a read that finds no directory.
        fn new() -> Self {
            Self {
                visit: Box::new(|_, _| Ok(CollectionVisit::Visited { count: 0 })),
                read: Box::new(|_, _| Ok(EntriesRead::Absent)),
                visits: AtomicUsize::new(0),
                reads: Mutex::new(Vec::new()),
            }
        }

        fn visiting(
            mut self,
            visit: impl Fn(
                usize,
                &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
            ) -> Result<CollectionVisit, RootStoreError>
            + Send
            + Sync
            + 'static,
        ) -> Self {
            self.visit = Box::new(visit);
            self
        }

        fn reading(
            mut self,
            read: impl Fn(&DiscussionId, bool) -> Result<EntriesRead, RootStoreError>
            + Send
            + Sync
            + 'static,
        ) -> Self {
            self.read = Box::new(read);
            self
        }

        fn visits(&self) -> usize {
            self.visits.load(Ordering::SeqCst)
        }

        fn reads(&self) -> Vec<DiscussionId> {
            self.reads.lock().unwrap().clone()
        }

        fn reads_of(&self, id: &DiscussionId) -> usize {
            self.reads().iter().filter(|read| *read == id).count()
        }
    }

    impl DiscussionStore for Store {
        fn visit(
            &self,
            _: &RootName,
            visitor: &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
        ) -> Result<CollectionVisit, RootStoreError> {
            let visit = self.visits.fetch_add(1, Ordering::SeqCst) + 1;
            (self.visit)(visit, visitor)
        }

        fn stamp(&self, _: &RootName, _: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
            Ok(None)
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
            id: &DiscussionId,
            only: Option<&IndexSet<EntryName>>,
        ) -> Result<EntriesRead, RootStoreError> {
            if only.is_none() {
                self.reads.lock().unwrap().push(id.clone());
            }
            (self.read)(id, only.is_some())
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

    /// Stands in for `JdbcDiscussionRows`: `write` holds a lock, `apply` records the state each update writes,
    /// no row is stored, and `ids` lists `saved` on its first page. With `fail_write`, every write fails as a SQL failure
    /// does. An optional sync observer records a clear inside the write lock.
    #[derive(Default)]
    struct Rows {
        saved: Vec<DiscussionId>,
        fail_write: bool,
        applied: Mutex<Vec<(DiscussionId, String)>>,
        write_lock: Mutex<()>,
        observed_sync: Option<Arc<DiscussionSyncState>>,
        cleared_under_write_lock: AtomicBool,
    }

    impl Rows {
        fn applied(&self) -> Vec<(DiscussionId, String)> {
            self.applied.lock().unwrap().clone()
        }
    }

    struct Writer<'a>(&'a Rows);

    impl DiscussionRowWriter for Writer<'_> {
        fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("truncate")
        }

        fn apply(
            &mut self,
            _: &RootName,
            id: &DiscussionId,
            update: &RowUpdate,
            _: Option<&Stamp>,
            _: bool,
        ) -> Result<(), DiscussionPersistenceFailure> {
            let state = update.state().unwrap_or("absent").to_owned();
            self.0.applied.lock().unwrap().push((id.clone(), state));
            Ok(())
        }

        fn store_match(
            &mut self,
            _: &RootName,
            _: &DiscussionId,
            _: &str,
            _: &str,
            _: &AnchorMatch,
        ) -> Result<(), DiscussionPersistenceFailure> {
            unreachable!("store_match")
        }
    }

    impl DiscussionRows for Rows {
        fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
            if self.fail_write {
                return Err(DiscussionPersistenceFailure::new(std::io::Error::other(
                    "database is locked",
                )));
            }
            let _held = self
                .write_lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let was_unsynced = self
                .observed_sync
                .as_ref()
                .is_some_and(|sync| sync.is_unsynced(&root()).unwrap());
            body(&mut Writer(self));
            if let Some(sync) = &self.observed_sync
                && was_unsynced
                && !sync.is_unsynced(&root()).unwrap()
            {
                self.cleared_under_write_lock.store(true, Ordering::SeqCst);
            }
            Ok(())
        }

        fn try_write(&self, _: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
            unreachable!("try_write")
        }

        fn page_count(&self, _: &RootName, _: PageId) -> Result<i32, DiscussionPersistenceFailure> {
            unreachable!("page_count")
        }

        fn row(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<DiscussionRow>, RowReadError> {
            Ok(None)
        }

        fn entry(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: &EntryName,
        ) -> Result<Option<EntryRow>, RowReadError> {
            unreachable!("entry")
        }

        fn on_page_raw(
            &self,
            _: &RootName,
            _: PageId,
            _: &TreePath,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            unreachable!("on_page_raw")
        }

        fn ids(
            &self,
            _: &RootName,
            after: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionId>, RowReadError> {
            Ok(if after.is_none() {
                self.saved.clone()
            } else {
                Vec::new()
            })
        }

        fn rows_after(
            &self,
            _: &RootName,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            unreachable!("rows_after")
        }

        fn cached(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
            unreachable!("cached")
        }
    }

    /// Kotlin's `CountDownLatch(1)`.
    #[derive(Default)]
    struct Latch {
        open: Mutex<bool>,
        opened: Condvar,
    }

    impl Latch {
        fn open(&self) {
            *self.open.lock().unwrap() = true;
            self.opened.notify_all();
        }

        fn wait(&self) {
            let open = self.open.lock().unwrap();
            let (open, _) = self
                .opened
                .wait_timeout_while(open, Duration::from_secs(5), |open| !*open)
                .unwrap();
            assert!(*open, "the latch never opened");
        }
    }

    /// One scope root, `docs`, with the executor's other ports.
    struct World {
        sync: Arc<DiscussionSyncState>,
        availability: Arc<RootAvailability>,
        alarm: Arc<TestAlarm>,
        store: Arc<Store>,
        rows: Arc<Rows>,
        now: Arc<AtomicI64>,
    }

    impl World {
        fn new(store: Store) -> Self {
            Self::with(store, TestAlarm::new(), Rows::default())
        }

        fn with(store: Store, alarm: TestAlarm, rows: Rows) -> Self {
            Self {
                sync: Arc::new(DiscussionSyncState::new([root()])),
                availability: Arc::new(RootAvailability::new(Arc::new(crate::kt::SystemClock))),
                now: Arc::clone(&alarm.now),
                alarm: Arc::new(alarm),
                store: Arc::new(store),
                rows: Arc::new(rows),
            }
        }

        /// The ports with Kotlin's defaults. The reparser takes only the full-read permit, never a full read through the
        /// limiter, so the limiter's own store is never called.
        fn ports(&self) -> DiscussionReparseExecutorPorts {
            let reparser = DiscussionReparser::new(
                IndexSet::from([root()]),
                Arc::clone(&self.rows) as Arc<dyn DiscussionRows>,
                Arc::clone(&self.store) as Arc<dyn DiscussionStore>,
                Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused()))),
            );
            let mut ports = DiscussionReparseExecutorPorts::new(
                Arc::new(reparser),
                Arc::clone(&self.sync),
                Arc::clone(&self.availability),
                Arc::clone(&self.alarm) as Arc<dyn Alarm>,
            );
            let now = Arc::clone(&self.now);
            ports.nano_time = Box::new(move || now.load(Ordering::SeqCst));
            ports
        }

        fn executor(&self) -> Arc<DiscussionReparseExecutor> {
            DiscussionReparseExecutor::new(self.ports())
        }

        /// Kotlin's `recoveryBaseMillis = 50`.
        fn recovering(&self) -> Arc<DiscussionReparseExecutor> {
            DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
                recovery_base_millis: 50,
                ..self.ports()
            })
        }

        /// Kotlin's `checkDelayMillis = delay`.
        fn checking(&self, delay: i64) -> Arc<DiscussionReparseExecutor> {
            DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
                check_delay_millis: delay,
                ..self.ports()
            })
        }

        /// `DiscussionWorld.executor()`: checks after 50 ms and recovery from 50 ms.
        fn world_executor(&self) -> Arc<DiscussionReparseExecutor> {
            DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
                check_delay_millis: 50,
                recovery_base_millis: 50,
                ..self.ports()
            })
        }

        fn enter(&self, cause: &str) {
            self.sync.enter(&root(), cause).unwrap();
        }

        fn unsynced(&self) -> bool {
            self.sync.is_unsynced(&root()).unwrap()
        }

        fn unsynced_cause(&self) -> Option<String> {
            match self.sync.current(&root()).unwrap() {
                RootSync::Unsynced { cause, .. } => Some(cause),
                RootSync::Synced { .. } => None,
            }
        }
    }

    /// How many delayed checks were armed with exactly `check_delay` on the shared logical clock.
    fn check_delays(delays: &[i64], check_delay: i64) -> usize {
        delays.iter().filter(|&&delay| delay == check_delay).count()
    }

    #[test]
    fn a_fractional_millisecond_remaining_rounds_up_to_the_exact_check_delay() {
        let world = World::new(Store::new());
        let now = Arc::clone(&world.now);
        let executor = DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
            // One nanosecond passes between enqueue's due-time read and arming's remaining-time read.
            nano_time: Box::new(move || now.fetch_add(1, Ordering::SeqCst)),
            ..world.ports()
        });
        let id = discussion_id(1);
        executor.discussion_changed(&root(), &id).unwrap();

        assert_eq!(world.now.load(Ordering::SeqCst), 2);
        assert_eq!(world.alarm.delays(), [0, 3_000]);
        world.alarm.run_next(Some(0));
        assert_eq!(world.store.reads_of(&id), 1);
        world.alarm.run_next(Some(3_000));
        assert_eq!(world.store.reads_of(&id), 2);
    }

    #[test]
    fn an_unsynced_drain_replays_restored_ids_immediately_after_recovery() {
        let ids = [discussion_id(1), discussion_id(2)];
        let world = World::new(Store::new().reading(|_, _| Ok(empty_read())));
        let executor = world.recovering();
        executor.start();
        world.enter("temporary failure");
        for id in &ids {
            executor.discussion_changed(&root(), id).unwrap();
        }
        world.alarm.run_next(Some(0));
        assert!(world.store.reads().is_empty());
        assert!(world.rows.applied().is_empty());

        world.alarm.run_next(Some(50));
        assert!(!world.unsynced());
        assert_eq!(world.store.visits(), 1);
        assert!(world.store.reads().is_empty());
        world.alarm.run_all(Some(0));

        assert_eq!(world.now.load(Ordering::SeqCst), 50 * NANOS_PER_MILLI);
        assert_eq!(world.store.reads(), ids);
        assert_eq!(
            world.rows.applied(),
            ids.map(|id| (id, "incomplete".to_owned()))
        );
        assert_eq!(world.alarm.queued_delays(), [3_000]);
    }

    #[test]
    fn enqueue_one_after_close_neither_queues_nor_schedules() {
        let world = World::new(Store::new());
        let executor = world.executor();
        executor.close();

        executor.enqueue_one(&root(), &discussion_id(1));

        assert!(executor.lock().pending_ones.is_empty());
        assert!(executor.lock().one_drain_tasks.is_empty());
        assert!(world.alarm.delays().is_empty());
    }

    #[test]
    fn start_one_drain_after_close_refuses_a_reserved_token() {
        let world = World::new(Store::new());
        let executor = world.executor();
        executor.enqueue_one(&root(), &discussion_id(1));
        let token = executor.lock().one_drain_tasks[&root()];
        executor.close();

        assert!(!executor.start_one_drain(&root(), token));
        assert_eq!(executor.lock().one_drain_tasks.get(&root()), Some(&token));
        assert!(executor.lock().draining_ones.is_empty());
    }

    #[test]
    fn take_one_batch_after_close_keeps_the_pending_batch() {
        let world = World::new(Store::new());
        let executor = world.executor();
        let id = discussion_id(1);
        executor.enqueue_one(&root(), &id);
        let token = executor.lock().one_drain_tasks[&root()];
        assert!(executor.start_one_drain(&root(), token));
        let pending = executor.lock().pending_ones[&root()].clone();
        executor.close();

        assert!(executor.take_one_batch(&root()).is_none());
        assert_eq!(executor.lock().pending_ones[&root()], pending);
    }

    #[test]
    fn start_after_close_keeps_the_existing_sync_callback() {
        let world = World::new(Store::new());
        let executor = world.executor();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        world.sync.attach(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
        });
        executor.close();

        executor.start();
        world.enter("after close");

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(world.alarm.delays().is_empty());
    }

    #[test]
    fn enter_after_close_neither_reserves_recovery_nor_schedules() {
        let world = World::new(Store::new());
        let executor = world.recovering();
        executor.start();
        executor.close();

        world.enter("after close");

        assert!(executor.lock().recovery[&root()].state == RecoveryState::Idle);
        assert_eq!(world.store.visits(), 0);
        assert!(world.alarm.delays().is_empty());
    }

    #[test]
    fn close_before_queued_recovery_skips_the_store_and_later_scheduling() {
        let world = World::new(Store::new());
        let executor = world.recovering();
        executor.start();
        world.enter("before close");
        assert_eq!(world.alarm.queued_delays(), [50]);
        executor.close();

        world.alarm.run_next(None);

        assert_eq!(world.store.visits(), 0);
        assert_eq!(world.alarm.delays(), [50]);
        assert!(world.alarm.queued_delays().is_empty());
        world.enter("after close");
        assert_eq!(world.alarm.delays(), [50]);
    }

    #[test]
    fn close_during_recovery_scheduling_returns_the_slot_to_idle() {
        let (entered, release) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
        let alarm = {
            let (entered, release) = (Arc::clone(&entered), Arc::clone(&release));
            TestAlarm::scripted(move |_, _| {
                entered.open();
                release.wait();
                Plan::Queue
            })
        };
        let world = World::with(Store::new(), alarm, Rows::default());
        let executor = world.recovering();
        executor.start();
        let scheduler = {
            let sync = Arc::clone(&world.sync);
            thread::spawn(move || sync.enter(&root(), "before close").unwrap())
        };
        entered.wait();
        executor.close();
        release.open();
        scheduler.join().unwrap();

        assert!(executor.lock().recovery[&root()].state == RecoveryState::Idle);
        world.alarm.run_next(None);
        assert_eq!(world.store.visits(), 0);
        assert_eq!(world.alarm.delays(), [50]);
    }

    #[test]
    fn close_during_recovery_body_does_not_reschedule() {
        let (entered, release) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
        let store = {
            let (entered, release) = (Arc::clone(&entered), Arc::clone(&release));
            Store::new().visiting(move |_, _| {
                entered.open();
                release.wait();
                Ok(failed_walk())
            })
        };
        let world = World::new(store);
        let executor = world.recovering();
        executor.start();
        world.enter("before close");
        let runner = {
            let alarm = Arc::clone(&world.alarm);
            thread::spawn(move || alarm.run_next(None))
        };
        entered.wait();
        executor.close();
        release.open();
        runner.join().unwrap();

        assert_eq!(world.store.visits(), 1);
        assert!(world.unsynced());
        assert!(executor.lock().recovery[&root()].state == RecoveryState::Idle);
        assert_eq!(world.alarm.delays(), [50]);
        assert!(world.alarm.queued_delays().is_empty());
        // The scheduling guard would mask a wrong finish decision.
        assert!(!executor.finish_recovery(&root(), false));
    }

    #[test]
    fn close_during_drain_batch_finishes_only_the_current_discussion() {
        let ids = [discussion_id(1), discussion_id(2), discussion_id(3)];
        let (entered, release) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
        let store = {
            let (entered, release, first) =
                (Arc::clone(&entered), Arc::clone(&release), ids[0].clone());
            Store::new().reading(move |id, probe| {
                if *id == first && !probe {
                    entered.open();
                    release.wait();
                }
                Ok(EntriesRead::Absent)
            })
        };
        let world = World::new(store);
        let executor = world.checking(50);
        for id in &ids {
            executor.discussion_changed(&root(), id).unwrap();
        }
        let runner = {
            let alarm = Arc::clone(&world.alarm);
            thread::spawn(move || alarm.run_next(Some(0)))
        };
        entered.wait();
        executor.close();
        release.open();
        runner.join().unwrap();

        assert_eq!(world.rows.applied(), [(ids[0].clone(), "absent".into())]);
        assert_eq!(world.store.reads(), [ids[0].clone()]);
    }

    #[test]
    fn close_during_run_checks_finishes_only_the_current_discussion() {
        let ids = [discussion_id(1), discussion_id(2), discussion_id(3)];
        let (entered, release) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
        let store = {
            let (entered, release, first) =
                (Arc::clone(&entered), Arc::clone(&release), ids[0].clone());
            Store::new().reading(move |id, probe| {
                if *id == first && !probe {
                    entered.open();
                    release.wait();
                }
                Ok(EntriesRead::Absent)
            })
        };
        let world = World::new(store);
        let executor = world.checking(50);
        for id in &ids {
            executor.discussion_changed(&root(), id).unwrap();
        }
        let runner = {
            let alarm = Arc::clone(&world.alarm);
            thread::spawn(move || alarm.run_next(Some(50)))
        };
        entered.wait();
        executor.close();
        release.open();
        runner.join().unwrap();

        assert_eq!(world.rows.applied(), [(ids[0].clone(), "absent".into())]);
        assert_eq!(world.store.reads(), [ids[0].clone()]);
    }

    fn fail_first() -> TestAlarm {
        TestAlarm::scripted(|_, call| if call == 0 { Plan::Fail } else { Plan::Queue })
    }

    fn panic_first() -> TestAlarm {
        TestAlarm::scripted(|_, call| if call == 0 { Plan::Panic } else { Plan::Queue })
    }

    // ---- flows of DiscussionReparseInterleavingTest and DiscussionUnsyncedTest ----

    // "root rescans are single flight with one dirty rerun"
    #[test]
    fn root_rescans_are_single_flight_with_one_dirty_rerun() {
        let (entered, release) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
        let store = {
            let (entered, release) = (Arc::clone(&entered), Arc::clone(&release));
            Store::new().visiting(move |visit, _| {
                if visit == 1 {
                    entered.open();
                    release.wait();
                }
                Ok(CollectionVisit::Visited { count: 0 })
            })
        };
        let world = World::new(store);
        let executor = world.executor();
        executor.collection_changed(&root()).unwrap();
        let runner = {
            let alarm = Arc::clone(&world.alarm);
            thread::spawn(move || alarm.run_next(None))
        };
        entered.wait();
        executor.collection_changed(&root()).unwrap();
        executor.collection_changed(&root()).unwrap();
        assert!(world.alarm.queued_delays().is_empty());
        release.open();
        runner.join().unwrap();

        world.alarm.run_next(None);

        assert_eq!(world.store.visits(), 2);
        assert!(world.alarm.queued_delays().is_empty());
    }

    // "events past the id bound leave a bounded alarm queue while the worker is blocked"
    #[test]
    fn events_past_the_id_bound_leave_a_bounded_alarm_queue_while_the_worker_is_blocked() {
        let target = discussion_id(1);
        let (entered, release) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
        let store = {
            let (entered, release, blocked) =
                (Arc::clone(&entered), Arc::clone(&release), target.clone());
            let block_once = AtomicBool::new(true);
            Store::new().reading(move |id, probe| {
                if *id == blocked && !probe && block_once.swap(false, Ordering::SeqCst) {
                    entered.open();
                    release.wait();
                }
                Ok(EntriesRead::Absent)
            })
        };
        let world = World::new(store);
        let executor = world.world_executor();
        executor.discussion_changed(&root(), &target).unwrap();
        let worker = {
            let alarm = Arc::clone(&world.alarm);
            thread::spawn(move || alarm.run_next(Some(0)))
        };
        entered.wait();
        for index in 0..DiscussionReparseExecutor::MAX_PENDING_ONES * 3 {
            let id = discussion_id(u32::try_from(index).unwrap() + 10_000);
            executor.discussion_changed(&root(), &id).unwrap();
        }

        assert!(world.alarm.immediate() < 4);
        release.open();
        worker.join().unwrap();
    }

    // "pending delayed checks past the bound collapse to one root check"
    #[test]
    fn pending_delayed_checks_past_the_bound_collapse_to_one_root_check() {
        let world = World::new(Store::new());
        let executor = world.checking(50);
        for index in 0..=DiscussionReparseExecutor::MAX_PENDING_ONES {
            let id = discussion_id(u32::try_from(index).unwrap() + 10_000);
            executor.discussion_changed(&root(), &id).unwrap();
        }

        // Shared logical time pins the same exact 50 ms delay Kotlin counts. Every other schedule is immediate.
        assert_eq!(check_delays(&world.alarm.delays(), 50), 1);
        world.alarm.run_all(None);
        assert!(world.store.reads().len() < DiscussionReparseExecutor::MAX_PENDING_ONES);
        assert_eq!(world.store.visits(), 2); // the collapsed drain and the collapsed check each rescan the root
    }

    // "an id added late waits for its own delayed check"
    #[test]
    fn an_id_added_late_waits_for_its_own_delayed_check() {
        let (first, late) = (discussion_id(1), discussion_id(902));
        let world = World::new(Store::new());
        let executor = world.checking(200);
        executor.discussion_changed(&root(), &first).unwrap();
        world.alarm.run_next(Some(0));
        world.now.fetch_add(100 * NANOS_PER_MILLI, Ordering::SeqCst);
        executor.discussion_changed(&root(), &late).unwrap();
        world.alarm.run_next(Some(0));

        world.alarm.run_next(Some(200));
        assert_eq!(world.store.reads_of(&late), 1);
        world.alarm.run_next(None);
        assert_eq!(world.store.reads_of(&late), 2);
    }

    // "a repeat event moves that id's delayed check"
    #[test]
    fn a_repeat_event_moves_that_ids_delayed_check() {
        let id = discussion_id(1);
        let world = World::new(Store::new());
        let executor = world.checking(200);
        executor.discussion_changed(&root(), &id).unwrap();
        world.alarm.run_next(Some(0));
        world.now.fetch_add(100 * NANOS_PER_MILLI, Ordering::SeqCst);
        executor.discussion_changed(&root(), &id).unwrap();
        world.alarm.run_next(Some(0));

        world.alarm.run_next(Some(200));
        assert_eq!(world.store.reads().len(), 2);
        world.alarm.run_next(None);
        assert_eq!(world.store.reads().len(), 3);
    }

    // "folder events schedule delayed checks for each discussion id"
    #[test]
    fn folder_events_schedule_delayed_checks_for_each_discussion_id() {
        let (id, other) = (discussion_id(1), discussion_id(903));
        let world = World::new(Store::new());
        let executor = world.checking(50);
        executor.discussion_changed(&root(), &id).unwrap();
        world.alarm.run_next(Some(0));
        world.now.fetch_add(25 * NANOS_PER_MILLI, Ordering::SeqCst);
        executor.discussion_changed(&root(), &id).unwrap();
        world.alarm.run_next(Some(0));
        world.now.fetch_add(25 * NANOS_PER_MILLI, Ordering::SeqCst);
        executor.discussion_changed(&root(), &other).unwrap();
        world.alarm.run_next(Some(0));

        world.alarm.run_all(None);

        assert_eq!(world.store.reads_of(&id), 3);
        assert_eq!(world.store.reads_of(&other), 2);
        assert_eq!(world.store.visits(), 0);
    }

    // "a failed recovery schedule can be armed by a later enter": the D3 site at :404-425.
    #[test]
    fn a_failed_recovery_schedule_can_be_armed_by_a_later_enter() {
        let world = World::with(Store::new(), fail_first(), Rows::default());
        let executor = world.executor();
        executor.start();

        world.enter("first failure");
        world.enter("second failure");

        assert_eq!(world.alarm.queued_delays(), [1_000]);
    }

    // "a failed immediate schedule can be retried for one id and a root": the D3 site at :139-165.
    #[test]
    fn a_failed_immediate_schedule_can_be_retried_for_one_id_and_a_root() {
        let id = discussion_id(1);
        let world = World::with(Store::new(), fail_first(), Rows::default());
        let one = world.checking(50);
        one.discussion_changed(&root(), &id).unwrap();
        one.discussion_changed(&root(), &id).unwrap();
        assert_eq!(world.alarm.immediate(), 1);

        let world = World::with(Store::new(), fail_first(), Rows::default());
        let rescan = world.executor();
        rescan.collection_changed(&root()).unwrap();
        rescan.collection_changed(&root()).unwrap();
        assert_eq!(world.alarm.immediate(), 1);
    }

    // "a recovery timer that fires during scheduling is re-posted"
    #[test]
    fn a_recovery_timer_that_fires_during_scheduling_is_re_posted() {
        let alarm =
            TestAlarm::scripted(|delay, _| if delay == 50 { Plan::Race } else { Plan::Queue });
        let world = World::with(Store::new(), alarm, Rows::default());
        let executor = world.recovering();
        executor.start();
        world.enter("recovery schedule race");

        assert!(world.unsynced());
        assert_eq!(world.alarm.queued_delays(), [0]);
        world.alarm.run_next(None);
        assert!(!world.unsynced());
    }

    // "a recorded failed row does not reset recovery backoff"
    #[test]
    fn a_recorded_failed_row_does_not_reset_recovery_backoff() {
        let id = discussion_id(1);
        let store = Store::new()
            .visiting(|_, _| {
                Ok(CollectionVisit::Failed {
                    cause: "collection still unavailable".to_owned(),
                })
            })
            .reading(|_, _| Ok(failed_read("per id read still unavailable")));
        let world = World::new(store);
        let executor = world.world_executor();
        executor.start();
        world.enter("initial recovery failure");
        world.alarm.run_next(Some(50));

        executor.discussion_changed(&root(), &id).unwrap();
        world.alarm.run_next(Some(50));
        assert_eq!(world.store.reads().len(), 2);
        assert_eq!(world.rows.applied(), [(id, "failed".to_owned())]);
        world.alarm.run_next(Some(100));

        assert_eq!(world.alarm.delays().last(), Some(&200));
    }

    // "a failed recovery retries with backoff then clears"
    #[test]
    fn a_failed_recovery_retries_with_backoff_then_clears() {
        let store = Store::new().visiting(|visit, _| {
            Ok(if visit < 3 {
                failed_walk()
            } else {
                CollectionVisit::Visited { count: 0 }
            })
        });
        let world = World::new(store);
        let executor = world.recovering();
        executor.start();
        world.enter("test failure");

        world.alarm.run_next(None);
        world.alarm.run_next(None);
        world.alarm.run_next(None);

        assert_eq!(world.alarm.delays(), [50, 100, 200]);
        assert!(!world.unsynced());
    }

    // "an enter after a successful clear is never lost". `after_clear` calls `enter`, whose callback takes the executor's
    // lock: a held lock would deadlock here.
    #[test]
    fn an_enter_after_a_successful_clear_is_never_lost() {
        let world = World::new(Store::new());
        let after_calls = Arc::new(AtomicUsize::new(0));
        let executor = DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
            recovery_base_millis: 50,
            after_clear: {
                let (sync, calls) = (Arc::clone(&world.sync), Arc::clone(&after_calls));
                Box::new(move |root| {
                    if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        sync.enter(root, "arrived after clear").unwrap();
                    }
                })
            },
            ..world.ports()
        });
        executor.start();
        world.enter("test failure");

        world.alarm.run_next(None);
        assert!(world.unsynced());
        world.alarm.run_next(None);

        assert!(!world.unsynced());
        assert_eq!(after_calls.load(Ordering::SeqCst), 2);
    }

    // "after recovery clears then becomes unsynced, the next delay is the base delay"
    #[test]
    fn after_recovery_clears_then_becomes_unsynced_the_next_delay_is_the_base_delay() {
        let world = World::new(Store::new().visiting(|visit, _| {
            Ok(if visit < 3 {
                failed_walk()
            } else {
                CollectionVisit::Visited { count: 0 }
            })
        }));
        let after_calls = Arc::new(AtomicUsize::new(0));
        let executor = DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
            after_clear: {
                let (sync, calls) = (Arc::clone(&world.sync), Arc::clone(&after_calls));
                Box::new(move |root| {
                    if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        sync.enter(root, "comment write remains failing").unwrap();
                    }
                })
            },
            ..world.ports()
        });
        executor.start();
        world.enter("test failure");

        world.alarm.run_next(None);
        world.alarm.run_next(None);
        assert_eq!(world.alarm.delays(), [1_000, 2_000, 4_000]);
        world.alarm.run_next(None);

        assert!(world.unsynced());
        assert_eq!(after_calls.load(Ordering::SeqCst), 1);
        assert_eq!(world.alarm.delays(), [1_000, 2_000, 4_000, 1_000]);
    }

    #[test]
    fn recovery_clears_sync_state_under_the_rows_write_lock() {
        let mut world = World::new(Store::new());
        world.rows = Arc::new(Rows {
            observed_sync: Some(Arc::clone(&world.sync)),
            ..Rows::default()
        });
        let executor = world.executor();
        executor.start();
        world.enter("test failure");

        world.alarm.run_next(None);

        assert!(!world.unsynced());
        assert!(world.rows.cleared_under_write_lock.load(Ordering::SeqCst));
    }

    // "afterClear is skipped when a newer generation prevents clear". `before_clear` calls `enter` from inside the run.
    #[test]
    fn after_clear_is_skipped_when_a_newer_generation_prevents_clear() {
        let world = World::new(Store::new());
        let after_calls = Arc::new(AtomicUsize::new(0));
        let executor = DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
            recovery_base_millis: 50,
            before_clear: {
                let sync = Arc::clone(&world.sync);
                Box::new(move |root| sync.enter(root, "newer recovery generation").unwrap())
            },
            after_clear: {
                let calls = Arc::clone(&after_calls);
                Box::new(move |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                })
            },
            ..world.ports()
        });
        executor.start();
        world.enter("initial failure");

        world.alarm.run_next(None);

        assert!(world.unsynced());
        assert_eq!(after_calls.load(Ordering::SeqCst), 0);
    }

    // "a run that finds the root already synced resets the backoff"
    #[test]
    fn a_run_that_finds_the_root_already_synced_resets_the_backoff() {
        let world = World::new(Store::new().visiting(|_, _| Ok(failed_walk())));
        let executor = world.executor();
        executor.start();
        world.enter("test failure");
        world.alarm.run_next(None);
        world.alarm.run_next(None);
        assert_eq!(world.alarm.delays(), [1_000, 2_000, 4_000]);
        assert!(world.sync.clear_if(&root(), 1).unwrap());

        world.alarm.run_next(None);
        assert_eq!(
            world.sync.current(&root()),
            Ok(RootSync::Synced { generation: 1 })
        );
        world.enter("new failure");

        assert_eq!(world.alarm.delays(), [1_000, 2_000, 4_000, 1_000]);
        assert_eq!(world.store.visits(), 2);
    }

    // "an apply during a root rescan resets the backoff"
    #[test]
    fn an_apply_during_a_root_rescan_resets_the_backoff() {
        let id = discussion_id(1);
        let store = {
            let id = id.clone();
            Store::new()
                .visiting(move |visit, visitor| match visit {
                    1 | 3 => Ok(failed_walk()),
                    _ => {
                        let _ = visitor(&id, false);
                        Ok(CollectionVisit::Visited { count: 1 })
                    }
                })
                .reading(|_, _| Ok(empty_read()))
        };
        let world = World::new(store);
        let executor = world.recovering();
        executor.start();
        world.enter("test failure");
        world.alarm.run_next(None);

        executor.collection_changed(&root()).unwrap();
        world.alarm.run_all(Some(0));

        assert_eq!(world.rows.applied(), [(id, "incomplete".to_owned())]);
        world.alarm.run_next(None);

        assert_eq!(world.alarm.delays().last(), Some(&100));
    }

    // "a failed row found during the root visit keeps recovery backoff"
    #[test]
    fn a_failed_row_found_during_the_root_visit_keeps_recovery_backoff() {
        let id = discussion_id(1);
        let store = {
            let id = id.clone();
            Store::new()
                .visiting(move |visit, visitor| match visit {
                    1 | 3 => Ok(failed_walk()),
                    _ => {
                        let _ = visitor(&id, false);
                        Ok(CollectionVisit::Visited { count: 1 })
                    }
                })
                .reading(|_, _| Ok(failed_read("discussion read failed")))
        };
        let world = World::new(store);
        let executor = world.recovering();
        executor.start();
        world.enter("test failure");
        world.alarm.run_next(Some(50));

        executor.collection_changed(&root()).unwrap();
        world.alarm.run_all(Some(0));

        assert_eq!(world.rows.applied(), [(id, "failed".to_owned())]);
        world.alarm.run_next(None);

        assert_eq!(world.alarm.delays().last(), Some(&200));
    }

    // "a failed row found in the saved row pass keeps recovery backoff"
    #[test]
    fn a_failed_row_found_in_the_saved_row_pass_keeps_recovery_backoff() {
        let id = discussion_id(1);
        let store = Store::new()
            .visiting(|visit, _| {
                Ok(match visit {
                    1 | 3 => failed_walk(),
                    _ => CollectionVisit::Visited { count: 0 },
                })
            })
            .reading(|_, _| Ok(failed_read("discussion read failed")));
        let rows = Rows {
            saved: vec![id.clone()],
            ..Rows::default()
        };
        let world = World::with(store, TestAlarm::new(), rows);
        let executor = world.recovering();
        executor.start();
        world.enter("test failure");
        world.alarm.run_next(Some(50));

        executor.collection_changed(&root()).unwrap();
        world.alarm.run_all(Some(0));

        assert_eq!(world.rows.applied(), [(id, "failed".to_owned())]);
        world.alarm.run_next(None);

        assert_eq!(world.alarm.delays().last(), Some(&200));
    }

    // "a root lost during a re-parse changes no row": `reparse_root` passes the lost root on, and the rescan's
    // `RootUnavailable` arm (:366-367) marks the root unsynced with its text.
    #[test]
    fn a_root_lost_during_a_re_parse_changes_no_row() {
        let id = discussion_id(1);
        let store = Store::new()
            .visiting(move |_, visitor| {
                let _ = visitor(&id, false);
                Ok(CollectionVisit::Visited { count: 1 })
            })
            .reading(|_, _| Err(vanished().into()));
        let world = World::new(store);
        let executor = world.executor();

        executor.collection_changed(&root()).unwrap();
        world.alarm.run_next(Some(0));

        assert!(world.rows.applied().is_empty());
        assert_eq!(world.unsynced_cause(), Some(vanished().to_string()));
    }

    // "a symlinked collection enters cause symlink at runtime": a `Failed` rescan result marks the root unsynced with its
    // cause (:363).
    #[test]
    fn a_symlinked_collection_enters_cause_symlink_at_runtime() {
        let world = World::new(Store::new().visiting(|_, _| Ok(CollectionVisit::Symlinked)));
        let executor = world.executor();

        executor.collection_changed(&root()).unwrap();
        world.alarm.run_next(None);

        assert_eq!(world.unsynced_cause().as_deref(), Some("symlink"));
    }

    // "a failed row heals on the next tick", and the failed row of "one unreadable discussion is isolated as failed": a
    // drained re-parse that fails twice records a `failed` row and leaves the root synced; the next rescan rewrites it.
    #[test]
    fn a_failed_row_heals_on_the_next_tick() {
        let id = discussion_id(1);
        let failing = Arc::new(AtomicBool::new(true));
        let store = {
            let (id, failing) = (id.clone(), Arc::clone(&failing));
            Store::new()
                .visiting(move |_, visitor| {
                    let _ = visitor(&id, false);
                    Ok(CollectionVisit::Visited { count: 1 })
                })
                .reading(move |_, _| {
                    Ok(if failing.load(Ordering::SeqCst) {
                        failed_read("temporary read failure")
                    } else {
                        empty_read()
                    })
                })
        };
        let world = World::new(store);
        let executor = world.executor();
        executor.discussion_changed(&root(), &id).unwrap();
        world.alarm.run_next(Some(0));
        assert_eq!(world.rows.applied(), [(id.clone(), "failed".to_owned())]);
        assert_eq!(
            world.sync.current(&root()),
            Ok(RootSync::Synced { generation: 0 })
        );

        failing.store(false, Ordering::SeqCst);
        executor.collection_changed(&root()).unwrap();
        world.alarm.run_next(Some(0));

        assert_eq!(
            world.rows.applied().last(),
            Some(&(id, "incomplete".to_owned()))
        );
    }

    // "a sticky unavailable root is not polled"
    #[test]
    fn a_sticky_unavailable_root_is_not_polled() {
        let world = World::new(Store::new());
        world
            .availability
            .mark_unavailable(&root(), UnavailableCause::Vanished);
        let executor = world.executor();
        executor.start();

        world.enter("root lost");

        assert!(world.alarm.delays().is_empty());
        assert!(world.unsynced());
    }

    // DiscussionUnsyncedTest "enters during a pending timer start one recovery". The callback `enter` runs only schedules:
    // nothing is walked until the alarm fires.
    #[test]
    fn enters_during_a_pending_timer_start_one_recovery() {
        let world = World::new(Store::new());
        let executor = world.recovering();
        executor.start();
        world.enter("first failure");
        world.enter("second failure while timer pending");

        assert_eq!(world.alarm.delays(), [50]);
        assert_eq!(world.store.visits(), 0);
        world.alarm.run_next(Some(50));

        assert_eq!(world.store.visits(), 1);
        assert!(!world.unsynced());
    }

    // DiscussionUnsyncedTest "a successful apply resets the recovery backoff"
    #[test]
    fn a_successful_apply_resets_the_recovery_backoff() {
        let id = discussion_id(1);
        let store = Store::new()
            .visiting(|_, _| {
                Ok(CollectionVisit::Failed {
                    cause: "temporary visit failure".to_owned(),
                })
            })
            .reading(|_, _| Ok(empty_read()));
        let world = World::new(store);
        let executor = world.world_executor();
        executor.start();
        world.enter("initial recovery failure");
        world.alarm.run_next(None);
        world.alarm.run_next(None);
        assert_eq!(world.alarm.delays(), [50, 100, 200]);

        executor.discussion_changed(&root(), &id).unwrap();
        world.alarm.run_next(Some(0));
        world.alarm.run_next(Some(50));
        assert_eq!(world.store.reads().len(), 1);
        assert_eq!(world.rows.applied(), [(id, "incomplete".to_owned())]);

        world.alarm.run_next(Some(200));

        assert_eq!(world.store.visits(), 3);
        assert_eq!(world.alarm.delays().last(), Some(&100));
        assert!(world.unsynced());
    }

    // ---- liveness resets and D3 sites ----

    // A drain re-parses its ids in arrival order (hazard 3).
    #[test]
    fn a_drain_re_parses_queued_ids_in_arrival_order() {
        let ids = [5, 3, 9, 1, 7, 2, 8].map(discussion_id);
        let world = World::new(Store::new());
        let executor = world.checking(50);
        for id in &ids {
            executor.discussion_changed(&root(), id).unwrap();
        }

        world.alarm.run_next(Some(0));

        assert_eq!(world.store.reads(), ids);
    }

    // :139-165 with a panicking alarm: the drain token and the pending root are released as for a failed one.
    #[test]
    fn a_panicking_immediate_schedule_can_be_retried_for_one_id_and_a_root() {
        let id = discussion_id(1);
        let world = World::with(Store::new(), panic_first(), Rows::default());
        let one = world.checking(50);
        one.discussion_changed(&root(), &id).unwrap();
        one.discussion_changed(&root(), &id).unwrap();
        assert_eq!(world.alarm.immediate(), 1);

        let world = World::with(Store::new(), panic_first(), Rows::default());
        let rescan = world.executor();
        rescan.collection_changed(&root()).unwrap();
        rescan.collection_changed(&root()).unwrap();
        assert_eq!(world.alarm.immediate(), 1);
    }

    // :317-327: a failed or panicking check alarm releases the check token, so the next event arms a check again.
    #[test]
    fn a_failed_or_panicking_check_schedule_can_be_armed_by_the_next_event() {
        for plan in [Plan::Fail, Plan::Panic] {
            let id = discussion_id(1);
            let alarm = TestAlarm::scripted(move |delay, call| {
                if delay > 0 && call == 1 {
                    plan
                } else {
                    Plan::Queue
                }
            });
            let world = World::with(Store::new(), alarm, Rows::default());
            let executor = world.checking(50);
            executor.discussion_changed(&root(), &id).unwrap();
            assert_eq!(world.alarm.queued_delays(), [0]);

            executor.discussion_changed(&root(), &id).unwrap();

            let queued = world.alarm.queued_delays();
            assert_eq!(
                (queued.len(), check_delays(&queued, 50)),
                (2, 1),
                "{queued:?}"
            );
        }
    }

    // :404-425 with a panicking alarm.
    #[test]
    fn a_panicking_recovery_schedule_can_be_armed_by_a_later_enter() {
        let world = World::with(Store::new(), panic_first(), Rows::default());
        let executor = world.executor();
        executor.start();

        world.enter("first failure");
        world.enter("second failure");

        assert_eq!(world.alarm.queued_delays(), [1_000]);
    }

    // :427-437: a recovery that fired during scheduling and then cannot be re-posted, by a failed or a panicking alarm,
    // returns its slot to idle.
    #[test]
    fn a_failed_re_post_can_be_armed_by_a_later_enter() {
        for plan in [Plan::Fail, Plan::Panic] {
            let alarm = TestAlarm::scripted(move |delay, call| match (delay, call) {
                (50, _) => Plan::Race,
                (0, 1) => plan,
                _ => Plan::Queue,
            });
            let world = World::with(Store::new(), alarm, Rows::default());
            let executor = world.recovering();
            executor.start();

            world.enter("first failure");
            assert!(world.alarm.queued_delays().is_empty());
            world.enter("second failure");
            assert_eq!(world.alarm.queued_delays(), [0]);
            world.alarm.run_next(None);

            assert!(!world.unsynced());
        }
    }

    // :471-479: Kotlin calls `finishRecovery` after the try, not in a `finally`, so a throwing catch arm would leave the
    // slot running. The port returns the slot to idle on every path: here a replaced sync callback panics inside the arm,
    // and the slot is still reset and rescheduled before the panic leaves the run.
    #[test]
    fn a_panicking_unsynced_callback_still_resets_the_recovery_slot_and_then_leaves_the_run() {
        let world = World::new(Store::new().visiting(|_, _| Err(vanished().into())));
        let executor = world.recovering();
        executor.start();
        world.enter("test failure");
        world
            .sync
            .attach(|_| panic!("fixture recovery callback panic"));

        let escaped = panic::catch_unwind(AssertUnwindSafe(|| world.alarm.run_next(None)));

        assert!(escaped.is_err());
        assert!(executor.lock().recovery[&root()].state == RecoveryState::Pending);
        assert_eq!(world.alarm.delays(), [50, 100]);
    }

    // Rust-only: a panic escapes the reparser and the executor contains it, resetting `running` for the next rescan.
    // Kotlin's reparser contains ordinary failures (D3 section 8 question 2).
    #[test]
    fn a_panic_in_a_root_rescan_unsyncs_the_root_and_releases_running() {
        let store = Store::new().visiting(|visit, _| {
            assert!(visit != 1, "fixture visit panic");
            Ok(CollectionVisit::Visited { count: 0 })
        });
        let world = World::new(store);
        let executor = world.executor();
        executor.collection_changed(&root()).unwrap();

        world.alarm.run_next(None);

        assert_eq!(
            world.unsynced_cause().as_deref(),
            Some("fixture visit panic")
        );
        assert!(!executor.lock().roots[&root()].running);
        executor.collection_changed(&root()).unwrap();
        world.alarm.run_next(None);
        assert_eq!(world.store.visits(), 2);
    }

    // :372: Kotlin's `finally` also runs when a catch arm throws. The sync state's callback panics inside the body and
    // again inside the arm: `running` is still reset, and the panic then leaves the run.
    #[test]
    fn a_panicking_unsynced_callback_still_releases_running_and_then_leaves_the_rescan() {
        let store = Store::new().visiting(|_, _| Ok(failed_walk()));
        let world = World::new(store);
        world
            .sync
            .attach(|_| panic!("fixture recovery callback panic"));
        let executor = world.executor();
        executor.collection_changed(&root()).unwrap();

        let escaped = panic::catch_unwind(AssertUnwindSafe(|| world.alarm.run_next(None)));

        assert!(escaped.is_err());
        assert!(!executor.lock().roots[&root()].running);
        assert_eq!(world.sync.current(&root()).unwrap().generation(), 2);
    }

    // Rust-only: a read panic escapes the reparser; the executor unsyncs, requeues the id and clears the drain flag.
    // Kotlin contains the read failure as a failed row and stays synced (D3 section 8 question 2).
    #[test]
    fn a_panic_in_a_drained_re_parse_unsyncs_the_root_keeps_the_id_and_ends_the_drain() {
        let id = discussion_id(1);
        let world = World::new(Store::new().reading(|_, _| panic!("fixture read panic")));
        let executor = world.checking(50);
        executor.discussion_changed(&root(), &id).unwrap();

        world.alarm.run_next(Some(0));

        assert_eq!(
            world.unsynced_cause().as_deref(),
            Some("fixture read panic")
        );
        let state = executor.lock();
        assert!(state.draining_ones.is_empty());
        assert!(state.pending_ones[&root()].contains_key(&id));
        assert!(!state.one_drain_tasks.contains_key(&root()));
    }

    // :171: the drain flag is cleared even when a catch arm throws (here the sync state's callback), and the panic then
    // leaves the run.
    #[test]
    fn a_panicking_unsynced_callback_still_ends_the_drain_and_then_leaves_it() {
        let id = discussion_id(1);
        let world = World::new(Store::new().reading(|_, _| Err(vanished().into())));
        world
            .sync
            .attach(|_| panic!("fixture recovery callback panic"));
        let executor = world.checking(50);
        executor.discussion_changed(&root(), &id).unwrap();

        let escaped = panic::catch_unwind(AssertUnwindSafe(|| world.alarm.run_next(Some(0))));

        assert!(escaped.is_err());
        assert!(executor.lock().draining_ones.is_empty());
        assert!(world.unsynced());
    }

    // :222-225: a lost root unsyncs the root with the failure's own text and queues the id again.
    #[test]
    fn a_lost_root_during_a_drain_unsyncs_it_with_the_failure_text_and_keeps_the_id() {
        let id = discussion_id(1);
        let world = World::new(Store::new().reading(|_, _| Err(vanished().into())));
        let executor = world.checking(50);
        executor.discussion_changed(&root(), &id).unwrap();

        world.alarm.run_next(Some(0));

        assert_eq!(world.unsynced_cause(), Some(vanished().to_string()));
        assert!(executor.lock().pending_ones[&root()].contains_key(&id));
    }

    // D3 rule 8: the stored cause is the persistence failure's own text.
    #[test]
    fn a_persistence_failure_unsyncs_the_root_with_its_text() {
        let id = discussion_id(1);
        let rows = Rows {
            fail_write: true,
            ..Rows::default()
        };
        let world = World::with(Store::new(), TestAlarm::new(), rows);
        let executor = world.checking(50);
        executor.discussion_changed(&root(), &id).unwrap();

        world.alarm.run_next(Some(0));

        assert_eq!(
            world.unsynced_cause().as_deref(),
            Some("discussion persistence failed")
        );
    }

    // Rust-only: a read panic escapes the reparser and the executor contains it by unsyncing the root.
    // Kotlin contains the read failure as a failed row and stays synced (D3 section 8 question 2).
    #[test]
    fn a_panic_in_a_delayed_check_unsyncs_the_root_with_its_text() {
        let id = discussion_id(1);
        let world = World::new(Store::new().reading(|_, _| panic!("fixture read panic")));
        let executor = world.checking(50);
        executor.discussion_changed(&root(), &id).unwrap();

        world.alarm.run_next(Some(50));

        assert_eq!(
            world.unsynced_cause().as_deref(),
            Some("fixture read panic")
        );
    }

    // Rust-only: a visit panic escapes the reparser; the executor contains it and retries with backoff.
    // Kotlin's reparser contains ordinary failures (D3 section 8 question 2).
    #[test]
    fn a_panic_in_recovery_is_counted_as_a_failure_and_rescheduled() {
        let store = Store::new().visiting(|visit, _| {
            assert!(visit != 1, "fixture visit panic");
            Ok(CollectionVisit::Visited { count: 0 })
        });
        let world = World::new(store);
        let executor = world.recovering();
        executor.start();
        world.enter("test failure");

        world.alarm.run_next(None);

        assert_eq!(
            world.unsynced_cause().as_deref(),
            Some("fixture visit panic")
        );
        assert_eq!(world.alarm.delays(), [50, 100]);
        world.alarm.run_next(None);
        assert!(!world.unsynced());
    }

    // :461-463: `cleared` outlives a throw from `afterClear`, so the backoff resets and the next attempt waits the base
    // delay.
    #[test]
    fn a_panicking_after_clear_hook_keeps_the_clear_and_reschedules_at_the_base_delay() {
        let world = World::new(Store::new());
        let after_calls = Arc::new(AtomicUsize::new(0));
        let executor = DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
            recovery_base_millis: 50,
            after_clear: {
                let calls = Arc::clone(&after_calls);
                Box::new(move |_| {
                    assert!(
                        calls.fetch_add(1, Ordering::SeqCst) != 0,
                        "fixture hook panic"
                    );
                })
            },
            ..world.ports()
        });
        executor.start();
        world.enter("test failure");

        world.alarm.run_next(None);

        assert_eq!(
            world.unsynced_cause().as_deref(),
            Some("fixture hook panic")
        );
        assert_eq!(world.alarm.delays(), [50, 50]);
        world.alarm.run_next(None);
        assert!(!world.unsynced());
        assert_eq!(after_calls.load(Ordering::SeqCst), 2);
    }

    // `close` reaches the alarm once (hazard 13) and contains its failure (:64-68); queued and later work does nothing.
    #[test]
    fn close_closes_the_alarm_once_contains_its_failure_and_drops_later_work() {
        let id = discussion_id(1);
        let world = World::new(Store::new());
        let executor = world.checking(50);
        executor.discussion_changed(&root(), &id).unwrap();

        executor.close();
        executor.close();
        world.alarm.run_all(None);
        executor.discussion_changed(&root(), &id).unwrap();
        executor.collection_changed(&root()).unwrap();
        executor.start();
        world.enter("after close");

        assert_eq!(world.alarm.closes.load(Ordering::SeqCst), 1);
        let delays = world.alarm.delays();
        assert_eq!(
            (delays.len(), check_delays(&delays, 50)),
            (2, 1),
            "{delays:?}"
        );
        assert!(world.store.reads().is_empty());
    }

    // Kotlin's `requireRoot` (:502-504) refuses a root outside the scope at every entry, before any work.
    #[test]
    fn a_root_outside_the_scope_is_refused_by_every_entry() {
        let world = World::new(Store::new());
        let executor = world.executor();
        let archive = RootName::require("archive").unwrap();
        let refused = DiscussionSyncStateError::NotADiscussionRoot(archive.clone());

        assert_eq!(
            executor.discussion_changed(&archive, &discussion_id(1)),
            Err(refused.clone())
        );
        assert_eq!(executor.collection_changed(&archive), Err(refused.clone()));
        assert_eq!(executor.sink_for(&archive).err(), Some(refused.clone()));
        assert_eq!(refused.to_string(), "not a discussion root: archive");
        assert!(world.alarm.delays().is_empty());
    }

    // The sink (:56-59) forwards to its root; the check uses Kotlin's default delay, and a second collection change while
    // the rescan is pending adds nothing (DiscussionWatchFreshnessTest's `pendingImmediateCount shouldBe 1`).
    #[test]
    fn a_sink_forwards_each_event_to_its_root() {
        let world = World::new(Store::new());
        let executor = world.executor();
        let sink = executor.sink_for(&root()).unwrap();

        sink.discussion_changed(&discussion_id(1));
        sink.collection_changed();
        sink.collection_changed();

        let delays = world.alarm.delays();
        assert_eq!(
            (delays[0], delays[2], delays.len()),
            (0, 0, 3),
            "{delays:?}"
        );
        assert_eq!(check_delays(&delays, 3_000), 1, "{delays:?}");
    }

    #[test]
    fn the_recovery_delay_doubles_from_the_base_to_the_cap() {
        let world = World::new(Store::new());
        let executor = world.executor();
        let delays: Vec<i64> = [0, 1, 2, 3, 8, 9, 30, 31, i32::MAX, -1, i32::MIN]
            .into_iter()
            .map(|failures| executor.recovery_delay(failures))
            .collect();
        assert_eq!(
            delays,
            [
                1_000, 2_000, 4_000, 8_000, 256_000, 300_000, 300_000, 300_000, 300_000, 1_000,
                1_000
            ]
        );
        // The base is at least 1 ms, and the cap wins over the base.
        let tiny = DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
            recovery_base_millis: 0,
            ..world.ports()
        });
        assert_eq!((tiny.recovery_delay(0), tiny.recovery_delay(3)), (1, 8));
        let capped = DiscussionReparseExecutor::new(DiscussionReparseExecutorPorts {
            recovery_max_millis: 500,
            ..world.ports()
        });
        assert_eq!(capped.recovery_delay(0), 500);
    }

    // Kotlin stores `failure.message ?: fallback`: a panic's text, or the fallback when it carries none.
    #[test]
    fn contained_keeps_a_panic_text_and_falls_back_when_there_is_none() {
        let text = contained::<()>("fallback", || panic!("fixture panic")).unwrap_err();
        let formatted = contained::<()>("fallback", || panic!("fixture {}", 7)).unwrap_err();
        let other = contained::<()>("fallback", || panic::panic_any(7_u8)).unwrap_err();
        assert_eq!(text.to_string(), "fixture panic");
        assert_eq!(formatted.to_string(), "fixture 7");
        assert_eq!(other.to_string(), "fallback");
        assert!(matches!(other, ServiceError::Internal(_)));
    }

    // Kotlin's `isDue` holds across a wrap of the clock.
    #[test]
    fn is_due_compares_by_difference_across_a_wrap() {
        assert!(is_due(5, 5) && is_due(4, 5) && !is_due(6, 5));
        assert!(is_due(i64::MAX, i64::MIN) && !is_due(i64::MIN, i64::MAX));
    }
}
