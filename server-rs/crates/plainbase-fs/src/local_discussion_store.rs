//! Port of `server/src/main/kotlin/com/plainbase/frameworks/filesystem/LocalDiscussionStore.kt`.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_domain::root::{RootName, UnavailableCause};
use plainbase_domain::service::{RootStoreError, RootUnavailable};

use crate::{absolute_normalized, root_is_traversable};

type RootProbe = Box<dyn Fn(&Path) -> bool + Send + Sync>;
type RootLossCallback = Box<dyn Fn(&RootName) + Send + Sync>;

/// Local filesystem adapter for the reserved per-root discussion collection.
pub struct LocalDiscussionStore {
    roots: IndexMap<RootName, PathBuf>,
    probe_root: RootProbe,
    on_root_unavailable: RootLossCallback,
}

impl fmt::Debug for LocalDiscussionStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalDiscussionStore")
            .field("roots", &self.roots)
            .finish_non_exhaustive()
    }
}

/// The discussion store was asked to use a root absent from its configuration.
/// This non-IO failure leaves roots unprobed and unmarked. Callers handle it like other store failures.
#[derive(Debug, thiserror::Error)]
#[error("unknown root: {root}")]
pub struct UnknownDiscussionRoot {
    /// The requested root name.
    pub root: RootName,
}

impl LocalDiscussionStore {
    /// Records root paths as absolute lexical paths, retaining symlinks and absent directories.
    /// Returns `Err` if resolving a relative path requires a working directory that cannot be read.
    /// This error aborts server startup.
    pub fn new(roots: IndexMap<RootName, PathBuf>) -> io::Result<Self> {
        let roots = roots
            .into_iter()
            .map(|(root, path)| {
                // The JVM treats an empty path as the working directory when making it absolute.
                let path = if path.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    &path
                };
                absolute_normalized(path).map(|base| (root, base))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            roots,
            probe_root: Box::new(root_is_traversable),
            on_root_unavailable: Box::new(|_| {}),
        })
    }

    /// Supplies the liveness check for a normalized root path.
    pub fn with_probe_root(
        mut self,
        probe: impl Fn(&Path) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.probe_root = Box::new(probe);
        self
    }

    /// Supplies the callback that marks a vanished root in shared availability.
    pub fn with_on_root_unavailable(
        mut self,
        callback: impl Fn(&RootName) + Send + Sync + 'static,
    ) -> Self {
        self.on_root_unavailable = Box::new(callback);
        self
    }

    /// Runs a collection operation on a live root and rechecks IO failures and ambiguous outcomes.
    pub fn rooted<T>(
        &self,
        root: &RootName,
        ambiguous: impl FnOnce(&T) -> bool,
        operation: impl FnOnce(&Path) -> Result<T, RootStoreError>,
    ) -> Result<T, RootStoreError> {
        let base = self.roots.get(root).ok_or_else(|| {
            RootStoreError::Other(Box::new(UnknownDiscussionRoot { root: root.clone() }))
        })?;
        if !(self.probe_root)(base) {
            return Err(self.root_gone(root));
        }

        let outcome = operation(base);
        // IO failures and ambiguous outcomes can look the same as a root disappearing mid-operation.
        let recheck = match &outcome {
            Ok(value) => ambiguous(value),
            Err(RootStoreError::Io(_)) => true,
            Err(_) => false,
        };
        if recheck && !(self.probe_root)(base) {
            return Err(self.root_gone(root));
        }
        outcome
    }

    fn root_gone(&self, root: &RootName) -> RootStoreError {
        // Publish loss before returning it so readers and recovery polls see the unavailable root.
        (self.on_root_unavailable)(root);
        RootUnavailable {
            root: root.clone(),
            reason: UnavailableCause::Vanished,
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use plainbase_domain::kt::SystemClock;
    use plainbase_domain::root::RootAvailability;

    use super::*;

    #[test]
    fn publishes_root_unavailability_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let published = Arc::clone(&availability);
        let store = LocalDiscussionStore::new(IndexMap::from([(root.clone(), dir.path().into())]))
            .unwrap()
            .with_probe_root(|_| false)
            .with_on_root_unavailable(move |root| {
                published.mark_unavailable(root, UnavailableCause::Vanished);
            });

        let result = store.rooted::<()>(&root, |_| false, |_| panic!("ran on an unavailable root"));

        let snapshot = availability.current();
        let mark = snapshot
            .unavailable()
            .get(&root)
            .expect("callback must publish before return");
        assert_eq!(mark.cause, UnavailableCause::Vanished);
        assert!(matches!(result, Err(RootStoreError::Unavailable(error))
            if error.root == root && error.reason == UnavailableCause::Vanished));
    }

    #[test]
    fn unknown_root_returns_a_typed_error_before_probing() {
        let store = LocalDiscussionStore::new(IndexMap::new())
            .unwrap()
            .with_probe_root(|_| panic!("probed an unknown root"))
            .with_on_root_unavailable(|_| panic!("marked an unknown root"));
        let root = RootName::PRIMARY;

        let error = store
            .rooted::<()>(&root, |_| false, |_| panic!("ran on an unknown root"))
            .unwrap_err();

        let RootStoreError::Other(error) = error else {
            panic!("expected a registration error, got {error:?}");
        };
        let error = error.downcast::<UnknownDiscussionRoot>().unwrap();
        assert_eq!(error.root, root);
        assert_eq!(error.to_string(), "unknown root: docs");
    }

    #[test]
    fn ambiguous_outcome_rechecks_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let (store, probes, marks) = observed_store(&root, dir.path());
        assert_eq!(
            store
                .rooted(&root, Option::is_none, |_| Ok(None::<()>))
                .unwrap(),
            None
        );
        assert_eq!(probes.load(Ordering::Relaxed), 2);
        assert_eq!(marks.try_recv(), Err(mpsc::TryRecvError::Empty));

        let result = store.rooted(&root, Option::is_none, |base| {
            fs::remove_dir(base).unwrap();
            Ok(None::<()>)
        });
        assert!(matches!(result, Err(RootStoreError::Unavailable(error))
            if error.root == root && error.reason == UnavailableCause::Vanished));
        assert_eq!(probes.load(Ordering::Relaxed), 4);
        assert_eq!(marks.try_iter().collect::<Vec<_>>(), [root]);
    }

    #[test]
    fn io_failure_rechecks_the_root_and_preserves_io_if_its_still_live() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let (store, probes, marks) = observed_store(&root, dir.path());
        let operation = |base: &Path| fs::read(base.join("missing")).map_err(RootStoreError::Io);
        let unexpected_ambiguity_check = |_: &Vec<u8>| panic!("an IO failure is not an outcome");
        let live = store.rooted(&root, unexpected_ambiguity_check, operation);
        assert!(matches!(live, Err(RootStoreError::Io(error))
            if error.kind() == io::ErrorKind::NotFound));
        assert_eq!(probes.load(Ordering::Relaxed), 2);
        assert_eq!(marks.try_recv(), Err(mpsc::TryRecvError::Empty));

        let vanished = store.rooted(&root, unexpected_ambiguity_check, |base| {
            fs::remove_dir(base).unwrap();
            operation(base)
        });
        assert!(matches!(vanished, Err(RootStoreError::Unavailable(error))
            if error.root == root && error.reason == UnavailableCause::Vanished));
        assert_eq!(probes.load(Ordering::Relaxed), 4);
        assert_eq!(marks.try_iter().collect::<Vec<_>>(), [root]);
    }

    fn observed_store(
        root: &RootName,
        path: &Path,
    ) -> (
        LocalDiscussionStore,
        Arc<AtomicUsize>,
        mpsc::Receiver<RootName>,
    ) {
        let probes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&probes);
        let (publish, marks) = mpsc::channel();
        let store = LocalDiscussionStore::new(IndexMap::from([(root.clone(), path.into())]))
            .unwrap()
            .with_probe_root(move |base| {
                observed.fetch_add(1, Ordering::Relaxed);
                root_is_traversable(base)
            })
            .with_on_root_unavailable(move |root| publish.send(root.clone()).unwrap());
        (store, probes, marks)
    }

    #[test]
    fn unambiguous_success_and_non_io_failures_do_not_recheck() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let probe_count = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&probe_count);
        let store = LocalDiscussionStore::new(IndexMap::from([(root.clone(), dir.path().into())]))
            .unwrap()
            .with_probe_root(move |_| {
                observed.fetch_add(1, Ordering::Relaxed);
                true
            })
            .with_on_root_unavailable(|_| panic!("marked the root for a non-IO failure"));
        let success = store.rooted(&root, |_| false, |_| Ok(7));
        assert_eq!(success.unwrap(), 7);
        assert_eq!(probe_count.load(Ordering::Relaxed), 1);

        let error = store.rooted::<()>(
            &root,
            |_| panic!("checked a non-IO failure"),
            |_| Err(RootStoreError::Other("operation refused".into())),
        );
        assert!(matches!(error, Err(RootStoreError::Other(error))
            if error.to_string() == "operation refused"));
        assert_eq!(probe_count.load(Ordering::Relaxed), 2);

        let unavailable = RootUnavailable {
            root: RootName::require("other").unwrap(),
            reason: UnavailableCause::MissingAtBoot,
        };
        let error = store.rooted::<()>(
            &root,
            |_| panic!("checked a non-IO failure"),
            |_| Err(unavailable.clone().into()),
        );
        assert!(matches!(error, Err(RootStoreError::Unavailable(error))
            if error.root == unavailable.root && error.reason == unavailable.reason));
        assert_eq!(probe_count.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn lexical_normalization_keeps_a_configured_root_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        fs::create_dir(&target).unwrap();
        let link = dir.path().join("link");
        symlink(&target, &link).unwrap();
        let root = RootName::PRIMARY;
        let store = LocalDiscussionStore::new(IndexMap::from([(
            root.clone(),
            link.join("missing").join(".."),
        )]))
        .unwrap();
        let base = store.rooted(&root, |_| false, |base| Ok(base.to_owned()));
        assert_eq!(base.unwrap(), link);
    }

    #[test]
    fn an_empty_configured_path_resolves_to_the_working_directory() {
        let root = RootName::PRIMARY;
        let store =
            LocalDiscussionStore::new(IndexMap::from([(root.clone(), PathBuf::new())])).unwrap();
        let base = store.rooted(&root, |_| false, |base| Ok(base.to_owned()));
        assert_eq!(base.unwrap(), std::env::current_dir().unwrap());
    }
}
