//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/DeferredObjectHistory.kt`.

use std::error::Error;
use std::fmt;
use std::sync::{Arc, OnceLock};

use plainbase_domain::content::TreePath;

type BoxError = Box<dyn Error + Send + Sync>;

/// Resolves a content path to the repository path Git records for it.
pub type ObjectRepoPath = dyn Fn(&TreePath) -> Result<String, BoxError> + Send + Sync;

/// Ships history after a commit.
pub type ObjectCommitHook = dyn Fn() -> Result<(), BoxError> + Send + Sync;

/// The object mirror's repository-path resolver and the history ship hook, armed together.
#[derive(Clone)]
pub struct ObjectHistoryCallbacks {
    pub repo_path: Arc<ObjectRepoPath>,
    pub on_commit: Arc<ObjectCommitHook>,
}

impl fmt::Debug for ObjectHistoryCallbacks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectHistoryCallbacks")
            .finish_non_exhaustive()
    }
}

/// History was used before the object graph armed its callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectHistoryNotReady;

impl fmt::Display for ObjectHistoryNotReady {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("object history callbacks are not armed")
    }
}

impl Error for ObjectHistoryNotReady {}

/// A second callback pair was offered after the first was armed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectHistoryAlreadyArmed;

impl fmt::Display for ObjectHistoryAlreadyArmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("object history callbacks already armed")
    }
}

impl Error for ObjectHistoryAlreadyArmed {}

/// Holds the object history path and ship callbacks until the post-lock OBJECT graph is complete.
#[derive(Debug, Default)]
pub struct DeferredObjectHistory {
    callbacks: OnceLock<ObjectHistoryCallbacks>,
}

impl DeferredObjectHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// The first pair stays armed for the life of the run; any later pair is refused.
    pub fn arm(&self, callbacks: ObjectHistoryCallbacks) -> Result<(), ObjectHistoryAlreadyArmed> {
        self.callbacks
            .set(callbacks)
            .map_err(|_| ObjectHistoryAlreadyArmed)
    }

    pub fn require_ready(&self) -> Result<&ObjectHistoryCallbacks, ObjectHistoryNotReady> {
        self.callbacks.get().ok_or(ObjectHistoryNotReady)
    }

    /// An armed resolver's failure reaches the caller as it is.
    pub fn repo_path(&self, path: &TreePath) -> Result<String, BoxError> {
        (self.require_ready()?.repo_path)(path)
    }

    /// An armed ship hook's failure reaches the caller as it is.
    pub fn on_commit(&self) -> Result<(), BoxError> {
        (self.require_ready()?.on_commit)()
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn sentinel(failure: &BoxError) -> &Arc<io::Error> {
        failure.downcast_ref::<Arc<io::Error>>().unwrap()
    }

    #[test]
    fn deferred_object_history_exposes_one_immutable_callback_pair() {
        let deferred = DeferredObjectHistory::new();
        let path = TreePath::require("café.md").unwrap();
        assert_eq!(
            deferred.require_ready().unwrap_err().to_string(),
            "object history callbacks are not armed"
        );

        let commits = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&commits);
        let callbacks = ObjectHistoryCallbacks {
            repo_path: Arc::new(|path| Ok(format!("raw/{}", path.value()))),
            on_commit: Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        };
        let armed = callbacks.clone();
        deferred.arm(callbacks).unwrap();

        let ready = deferred.require_ready().unwrap();
        assert!(Arc::ptr_eq(&ready.repo_path, &armed.repo_path));
        assert!(Arc::ptr_eq(&ready.on_commit, &armed.on_commit));
        assert_eq!(deferred.repo_path(&path).unwrap(), "raw/café.md");
        deferred.on_commit().unwrap();
        assert_eq!(commits.load(Ordering::SeqCst), 1);
        let replacement = deferred
            .arm(ObjectHistoryCallbacks {
                repo_path: Arc::new(|_| Ok("replacement".to_owned())),
                on_commit: Arc::new(|| Ok(())),
            })
            .unwrap_err();
        assert_eq!(
            replacement.to_string(),
            "object history callbacks already armed"
        );
        assert_eq!(deferred.repo_path(&path).unwrap(), "raw/café.md");
    }

    // Each callback returns a clone of one shared sentinel, so pointer equality shows the caller gets back that same
    // value, not a wrapper or a copy.
    #[test]
    fn deferred_path_and_ship_callbacks_preserve_their_original_throwable_identities() {
        let deferred = DeferredObjectHistory::new();
        let path_failure = Arc::new(io::Error::other("path sentinel"));
        let ship_failure = Arc::new(io::Error::other("ship sentinel"));
        let path_thrown = Arc::clone(&path_failure);
        let ship_thrown = Arc::clone(&ship_failure);
        deferred
            .arm(ObjectHistoryCallbacks {
                repo_path: Arc::new(move |_| Err(Box::new(Arc::clone(&path_thrown)))),
                on_commit: Arc::new(move || Err(Box::new(Arc::clone(&ship_thrown)))),
            })
            .unwrap();

        let path_actual = deferred
            .repo_path(&TreePath::require("café.md").unwrap())
            .unwrap_err();
        assert!(Arc::ptr_eq(sentinel(&path_actual), &path_failure));
        let ship_actual = deferred.on_commit().unwrap_err();
        assert!(Arc::ptr_eq(sentinel(&ship_actual), &ship_failure));
    }
}
