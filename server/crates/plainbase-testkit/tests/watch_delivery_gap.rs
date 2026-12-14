//! A watcher whose native events stop arriving, with no drop flag, must not leave the observation epoch able to prove
//! a deletion it never saw.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use plainbase_domain::content::{WatchCallbacks, WatchHandle};
use plainbase_domain::root::BreakCause;
use plainbase_domain::service::RootStoreError;
use plainbase_fs::{
    FileWatcher, FileWatcherOptions, WatchBackend, WatchEvent, WatchFlushError, WatchRegistration,
};
use plainbase_testkit::{IndexHarness, write_page};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

/// Delivers no native event at all, as FSEvents did while fseventsd was saturated.
#[derive(Debug)]
struct DeafBackend {
    sentinel: PathBuf,
    sender: mpsc::Sender<WatchEvent>,
    receiver: Mutex<mpsc::Receiver<WatchEvent>>,
}

impl DeafBackend {
    fn new(sentinel: &Path) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sentinel: sentinel.to_owned(),
            sender,
            receiver: Mutex::new(receiver),
        }
    }
}

impl WatchBackend for DeafBackend {
    fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(receiver.recv_timeout(timeout).ok())
    }
    fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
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
        Some(&self.sentinel)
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

#[test]
fn a_silent_delivery_gap_breaks_the_epoch_so_a_page_deleted_in_the_gap_is_not_proven_gone()
-> TestResult {
    let root = tempfile::tempdir()?;
    let sentinel = tempfile::tempdir()?;
    write_page(root.path(), "keep.md", "# Keep\n")?;
    write_page(root.path(), "gone.md", "# Gone\n")?;
    let harness = IndexHarness::new(root.path())?;
    let name = harness.root_registry.primary().name.clone();
    harness.observe(&name)?;
    // The opening pass witnesses both pages; it proves nothing yet.
    let gone = harness
        .builder
        .rebuild()?
        .pages()
        .iter()
        .find(|page| page.path.name() == "gone.md")
        .ok_or("gone.md was not published")?
        .rooted();
    assert!(harness.epochs.is_open(&name)?);

    let (broke, breaks) = mpsc::channel();
    let epochs = Arc::clone(&harness.epochs);
    let root_name = name.clone();
    let mut callbacks = WatchCallbacks::new(|_| Ok(()));
    callbacks.on_break = Box::new(move |cause| {
        epochs.broke(&root_name, cause)?;
        let _ = broke.send(cause);
        Ok(())
    });
    let mut options = FileWatcherOptions::new(root.path(), callbacks)?;
    options.liveness_interval = Duration::from_millis(20);
    options.heartbeat_timeout = Duration::from_millis(100);
    let watcher = FileWatcher::with_backend(
        root.path(),
        options,
        Arc::new(DeafBackend::new(sentinel.path())),
    )?;
    // This delete raises no event.
    fs::remove_file(root.path().join("gone.md"))?;
    let first_break = breaks.recv_timeout(Duration::from_secs(2));
    // The harness store has no registered watcher, so this scan completes as a scan after the gap would: its barrier
    // has nothing left to wait for.
    harness.builder.rebuild()?;
    watcher.close()?;

    assert!(
        !harness.id_map.is_retired_unbound(&gone)?,
        "a page deleted while events were lost was proven gone"
    );
    assert_eq!(first_break.ok(), Some(BreakCause::Overflow));
    harness.close()
}
