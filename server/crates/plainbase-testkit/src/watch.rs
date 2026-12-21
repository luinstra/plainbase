//! In-process watch backends that report only the changes a test names.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use plainbase_domain::service::RootStoreError;
use plainbase_fs::{
    WatchBackend, WatchBackendFactory, WatchChangeKind, WatchEvent, WatchFlushError,
    WatchRegistration, absolute_normalized,
};

/// Records the fake backend of every watch opened through `factory`, so a test can report its own disk writes.
#[derive(Debug, Clone, Default)]
pub struct FakeWatches {
    backends: Arc<Mutex<Vec<Arc<FakeWatchBackend>>>>,
}

impl FakeWatches {
    /// Opens a recorded fake for each watched root, in place of the native backend.
    pub fn factory(&self) -> Arc<WatchBackendFactory> {
        let backends = Arc::clone(&self.backends);
        Arc::new(move |root, _, _| {
            let backend = Arc::new(FakeWatchBackend::new(root)?);
            lock(&backends).push(Arc::clone(&backend));
            Ok(backend)
        })
    }

    /// Reports a changed file to every watch whose root contains `path`, in either spelling of that root.
    /// Fails when no watch contains it, so a misspelled path cannot pass as a delivered change.
    pub fn changed(&self, path: &Path) -> io::Result<()> {
        let mut delivered = false;
        for backend in lock(&self.backends).iter() {
            delivered |= backend.changed(path);
        }
        if delivered {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no fake watch contains {}", path.display()),
            ))
        }
    }
}

/// Answers fences in order on the same queue as reported changes, so a scan's barrier sees every earlier report.
#[derive(Debug)]
struct FakeWatchBackend {
    declared: PathBuf,
    // The watcher resolves its root once and drops events under any other spelling.
    canonical: PathBuf,
    sender: Sender<WatchEvent>,
    receiver: Mutex<Receiver<WatchEvent>>,
}

impl FakeWatchBackend {
    fn new(root: &Path) -> Result<Self, RootStoreError> {
        let declared = absolute_normalized(root).map_err(RootStoreError::Io)?;
        let canonical = declared.canonicalize().unwrap_or_else(|_| declared.clone());
        let (sender, receiver) = mpsc::channel();
        Ok(Self {
            declared,
            canonical,
            sender,
            receiver: Mutex::new(receiver),
        })
    }

    fn changed(&self, path: &Path) -> bool {
        let Ok(tail) = path
            .strip_prefix(&self.declared)
            .or_else(|_| path.strip_prefix(&self.canonical))
        else {
            return false;
        };
        self.sender
            .send(WatchEvent::Change {
                path: self.canonical.join(tail),
                kind: WatchChangeKind::Changed,
                directory: false,
            })
            .is_ok()
    }
}

impl WatchBackend for FakeWatchBackend {
    fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
        Ok(lock(&self.receiver).recv_timeout(timeout).ok())
    }
    fn fence(&self, reply: Sender<()>) -> Result<(), RootStoreError> {
        self.sender
            .send(WatchEvent::Barrier(reply))
            .map_err(|error| RootStoreError::Other(Box::new(error)))
    }
    fn wake(&self) {
        let _ = self.sender.send(WatchEvent::Wake);
    }
    fn flush(&self, _: Instant) -> Result<(), WatchFlushError> {
        Ok(())
    }
    fn sentinel_dir(&self) -> Option<&Path> {
        None
    }
    fn directory_count(&self) -> usize {
        1
    }
    fn refresh(&self) -> Result<WatchRegistration, RootStoreError> {
        Ok(WatchRegistration {
            uncovered: Vec::new(),
            complete: true,
        })
    }
    fn register_subtree(&self, _: &Path) -> Result<WatchRegistration, RootStoreError> {
        self.refresh()
    }
    fn close(&self) -> Result<(), RootStoreError> {
        self.wake();
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::os::unix::fs::symlink;

    use plainbase_domain::content::WatchCallbacks;
    use plainbase_fs::LocalContentStore;

    use super::*;

    #[test]
    fn a_change_reported_under_either_spelling_of_the_root_reaches_the_store_watch()
    -> Result<(), Box<dyn Error + Send + Sync>> {
        let base = tempfile::tempdir()?;
        let real = base.path().join("real");
        let alias = base.path().join("alias");
        fs::create_dir(&real)?;
        symlink(&real, &alias)?;
        let watches = FakeWatches::default();
        let store = LocalContentStore::new(alias.clone())?
            .with_watch_data_dir(base.path().join("state"))
            .with_watch_backend(watches.factory());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        let watch = store.watch(WatchCallbacks::new(move |path| {
            lock(&record).push(path.value());
            Ok(())
        }))?;

        watches.changed(&alias.join("through-alias.md"))?;
        watches.changed(&real.canonicalize()?.join("through-target.md"))?;
        // The scan's barrier queues behind both reports, so their callbacks have run when it returns.
        store.scan()?;
        watch.close()?;

        assert_eq!(*lock(&seen), ["through-alias.md", "through-target.md"]);
        assert!(watches.changed(&base.path().join("outside.md")).is_err());
        Ok(())
    }
}
