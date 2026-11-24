//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/GitRepoLocks.kt`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The shared object-mode locks, supplied by the prepared root-history selection so the git history provider
/// and the bundle DR share the SAME instances (a clone shares both locks):
///
/// - `repo_write` excludes a commit's ref-mutating span (stage, write-tree, commit-tree, update-ref, wrapped in
///   the provider's commit) from the bundle DR's `bundle create` and boot-reconcile ref mutation, so
///   `bundle create --all` (which reads refs) can never observe a torn ref update.
/// - `ship` serializes the whole bundle-ship operation (build the bundle bytes under `repo_write`, then PUT
///   OUTSIDE any lock) so a slow, older ship can never land after a newer one, and a graceful-shutdown flush
///   racing an in-flight cadence ship is likewise serialized.
///
/// Materialized only for object+git-enabled history; LOCAL and git-disabled object boots leave it unconstructed.
// Neither lock is re-entrant, unlike the JVM monitors they replace: a ship takes `ship` and then `repo_write`,
// a commit takes `repo_write` alone, and no holder takes either lock again.
#[derive(Debug, Clone, Default)]
pub struct GitRepoLocks {
    pub repo_write: Arc<Mutex<()>>,
    pub ship: Arc<Mutex<()>>,
}

impl GitRepoLocks {
    pub fn lock_repo_write(&self) -> MutexGuard<'_, ()> {
        recover(&self.repo_write)
    }

    pub fn lock_ship(&self) -> MutexGuard<'_, ()> {
        recover(&self.ship)
    }
}

// The locks guard no data, only the order of git processes, so a holder that panicked leaves nothing torn.
fn recover(lock: &Mutex<()>) -> MutexGuard<'_, ()> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite: the provider and the bundle DR hold clones, and a panicking holder must not
    // turn every later commit or ship into a panic.
    #[test]
    fn clones_share_both_locks_and_a_panicking_holder_does_not_poison_them() {
        let locks = GitRepoLocks::default();
        let shared = locks.clone();
        let poisoner = shared.clone();
        let panicked = std::thread::spawn(move || {
            let _repo_write = poisoner.lock_repo_write();
            let _ship = poisoner.lock_ship();
            panic!("holder panicked");
        })
        .join();
        assert!(panicked.is_err());
        assert!(locks.repo_write.is_poisoned() && locks.ship.is_poisoned());

        let _repo_write = locks.lock_repo_write();
        let _ship = locks.lock_ship();
        assert!(shared.repo_write.try_lock().is_err());
        assert!(shared.ship.try_lock().is_err());
        assert!(GitRepoLocks::default().repo_write.try_lock().is_ok());
    }
}
