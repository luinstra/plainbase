//! Filesystem watch backend.

use plainbase_domain::service::RootStoreError;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchChangeKind {
    Created,
    Removed,
    Changed,
}

/// Backends preserve arrival order, including fences and observation breaks.
#[derive(Debug)]
pub enum WatchEvent {
    Change {
        path: PathBuf,
        kind: WatchChangeKind,
        directory: bool,
    },
    Overflow(Option<PathBuf>),
    KeyCancelled(Option<PathBuf>),
    Coverage(Vec<PathBuf>),
    Barrier(mpsc::Sender<()>),
    Wake,
    Died(RootStoreError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WatchFlushError {
    #[error("a watch flush is already in progress")]
    Busy,
    #[error("the watch flush did not complete before its deadline")]
    TimedOut,
    #[error("the watch stream is closed")]
    Closed,
}

/// Only the consumer calls `poll`. A fence must drain earlier native events before acknowledging.
/// Native callbacks only copy events into the queue; they never call application code.
pub trait WatchBackend: Send + Sync + std::fmt::Debug {
    fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError>;
    fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError>;
    fn wake(&self);
    fn flush(&self, deadline: Instant) -> Result<(), WatchFlushError>;
    fn sentinel_dir(&self) -> Option<&Path>;
    /// Directory registrations represented by the startup log, even for recursive native streams.
    fn directory_count(&self) -> usize;
    /// Re-registers the entire tree, returning only directories that remain uncovered.
    fn refresh(&self) -> Result<Vec<PathBuf>, RootStoreError>;
    /// Registers a new branch without claiming that unrelated branches recovered coverage.
    fn register_subtree(&self, path: &Path) -> Result<Vec<PathBuf>, RootStoreError>;
    fn close(&self) -> Result<(), RootStoreError>;
}

/// FSEvents flags are retained even when the wrapper does not know their meaning.
/// Unknown bits revoke observation rather than silently granting deletion authority.
pub fn fsevents_events(root: &Path, path: PathBuf, flags: u32) -> Vec<WatchEvent> {
    const MUST_SCAN: u32 = 0x1;
    const DROPPED: u32 = 0x2 | 0x4 | 0x8;
    const ROOT_CHANGED: u32 = 0x20;
    const MOUNT: u32 = 0x40 | 0x80;
    const REMOVED: u32 = 0x200;
    const RENAMED: u32 = 0x800;
    const KNOWN: u32 = 0x7f_ffff;
    // Zero flags describe an unspecified directory change, including at the root where no TreePath exists.
    let mut events = Vec::new();
    if flags == 0 || flags & (MUST_SCAN | DROPPED) != 0 || flags & !KNOWN != 0 {
        // Breaks precede convergence callbacks so no observer can act using the old authority.
        events.push(WatchEvent::Overflow(Some(path.clone())));
    } else if flags & (ROOT_CHANGED | MOUNT) != 0
        || (path == root && flags & (REMOVED | RENAMED) != 0)
    {
        // Off-root invalidation, including the sentinel's own root change, must not impersonate the content root.
        return vec![WatchEvent::KeyCancelled(Some(path))];
    }
    if flags & 0x7f_ff00 != 0 {
        events.push(WatchEvent::Change {
            path,
            kind: if flags & (REMOVED | RENAMED) != 0 {
                WatchChangeKind::Removed
            } else if flags & 0x100 != 0 {
                WatchChangeKind::Created
            } else {
                WatchChangeKind::Changed
            },
            directory: flags & 0x20000 != 0,
        });
    }
    events
}

/// Authority is deliberately restricted to local APFS until other macOS filesystems are qualified.
#[cfg(target_os = "macos")]
#[must_use]
pub fn epoch_eligible(root: &Path) -> bool {
    rustix::fs::statfs(root).is_ok_and(|stat| {
        stat.f_flags & libc::MNT_LOCAL as u32 != 0
            && stat
                .f_fstypename
                .iter()
                .take_while(|byte| **byte != 0)
                .copied()
                .eq(b"apfs".iter().map(|byte| *byte as std::ffi::c_char))
    })
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn epoch_eligible(root: &Path) -> bool {
    // Docker Desktop host shares have silently missed events, so they cannot authorize absence.
    rustix::fs::statfs(root).is_ok_and(|stat| stat.f_type != 0x6a656a63)
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::FileWatcherOptions;
    use plainbase_domain::content::TreePath;
    use plainbase_fsevents::{EventStream, FlushError, StreamEvent};
    use plainbase_lifecycle::{CleanupWarningState, CompletionWait};
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
    use std::thread::{self, JoinHandle};

    #[derive(Debug)]
    pub struct MacWatchBackend {
        sentinel: PathBuf,
        directory_count: usize,
        #[cfg(test)]
        stream_paths: Vec<PathBuf>,
        stream: Arc<Mutex<Option<EventStream>>>,
        sender: mpsc::Sender<WatchEvent>,
        receiver: Mutex<mpsc::Receiver<WatchEvent>>,
        relay: Mutex<Option<JoinHandle<()>>>,
        closing: Arc<AtomicBool>,
    }

    impl MacWatchBackend {
        /// `sentinel_dir` must be a private per-root directory under the application's data directory.
        /// It is watched by the same stream as the root, including when they are on different volumes.
        pub fn new(
            root: &Path,
            sentinel_dir: &Path,
            options: &FileWatcherOptions,
        ) -> Result<Self, RootStoreError> {
            let declared_root = crate::absolute_normalized(root).map_err(RootStoreError::Io)?;
            let declared_sentinel =
                crate::absolute_normalized(sentinel_dir).map_err(RootStoreError::Io)?;
            let inside = crate::effective_excluded_directories(
                root,
                std::slice::from_ref(&declared_sentinel),
            )
            .map_err(RootStoreError::Io)?;
            let outside = crate::effective_excluded_directories(
                sentinel_dir,
                std::slice::from_ref(&declared_root),
            )
            .map_err(RootStoreError::Io)?;
            let same = root
                .canonicalize()
                .ok()
                .zip(sentinel_dir.canonicalize().ok())
                .is_some_and(|(root, sentinel)| root == sentinel);
            let exclusions = crate::effective_excluded_directories(root, &options.excluded)
                .map_err(RootStoreError::Io)?;
            let nested_excluded = inside.iter().any(|sentinel| {
                exclusions
                    .iter()
                    .any(|excluded| sentinel.starts_with(excluded))
            });
            // Overlapping paths would either write into content or suppress every content event as a sentinel.
            if (!inside.is_empty() && !nested_excluded)
                || !outside.is_empty()
                || declared_root == declared_sentinel
                || same
            {
                return Err(RootStoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "watch sentinels must be outside the content root or under an excluded directory",
                )));
            }
            let directory_count =
                registration_directory_count(&declared_root, &exclusions, options)?;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(sentinel_dir)
                .map_err(RootStoreError::Io)?;
            let sentinel = sentinel_dir.canonicalize().map_err(RootStoreError::Io)?;
            if !nested_excluded
                && root
                    .canonicalize()
                    .is_ok_and(|root| sentinel.starts_with(root))
            {
                return Err(RootStoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "watch sentinels must be outside the content root or under an excluded directory",
                )));
            }
            for entry in std::fs::read_dir(&sentinel).map_err(RootStoreError::Io)? {
                let entry = entry.map_err(RootStoreError::Io)?;
                if entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"barrier-")
                    && !entry.file_type().map_err(RootStoreError::Io)?.is_dir()
                {
                    match std::fs::remove_file(entry.path()) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(RootStoreError::Io(error)),
                    }
                }
            }
            let (sender, receiver) = mpsc::channel();
            let closing = Arc::new(AtomicBool::new(false));
            // A root deleted before construction is reported by the liveness tick, not as a failed worker.
            // The recursive root stream already includes an excluded sentinel; do not watch it twice.
            let paths = if nested_excluded {
                vec![root]
            } else {
                vec![root, &sentinel]
            };
            #[cfg(test)]
            let stream_paths = paths.iter().map(|path| (*path).to_owned()).collect();
            let native = match EventStream::new_paths(&paths) {
                Ok(native) => Some(native),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    None
                }
                Err(error) => return Err(RootStoreError::Io(error)),
            };
            let (stream, relay) = if let Some((stream, events)) = native {
                let root = stream.root().to_owned();
                let output = sender.clone();
                let stopped = Arc::clone(&closing);
                let relay = thread::Builder::new()
                    .name("plainbase-watch-events".into())
                    .spawn(move || {
                        while let Ok(event) = events.recv() {
                            match event {
                                StreamEvent::Events(batch) => {
                                    for event in batch {
                                        for event in fsevents_events(&root, event.path, event.flags)
                                        {
                                            if output.send(event).is_err() {
                                                return;
                                            }
                                        }
                                    }
                                }
                                StreamEvent::Died => break,
                            }
                        }
                        if !stopped.load(Ordering::Acquire) {
                            let _ = output.send(WatchEvent::Died(RootStoreError::Io(
                                std::io::Error::other("the FSEvents stream died"),
                            )));
                        }
                    })
                    .map_err(RootStoreError::Io)?;
                (Some(stream), Some(relay))
            } else {
                (None, None)
            };
            Ok(Self {
                sentinel,
                directory_count,
                #[cfg(test)]
                stream_paths,
                stream: Arc::new(Mutex::new(stream)),
                sender,
                receiver: Mutex::new(receiver),
                relay: Mutex::new(relay),
                closing,
            })
        }
    }

    impl WatchBackend for MacWatchBackend {
        fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
            match lock(&self.receiver).recv_timeout(timeout) {
                Ok(event) => Ok(Some(event)),
                Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(RootStoreError::Io(
                    std::io::Error::other("the watch event channel disconnected"),
                )),
            }
        }
        fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
            self.sender.send(WatchEvent::Barrier(reply)).map_err(|_| {
                RootStoreError::Io(std::io::Error::other(
                    "the watch event channel disconnected",
                ))
            })
        }
        fn wake(&self) {
            let _ = self.sender.send(WatchEvent::Wake);
        }
        fn flush(&self, deadline: Instant) -> Result<(), WatchFlushError> {
            // Concurrent scans fail closed instead of waiting behind another scan's flush.
            let stream = match self.stream.try_lock() {
                Ok(stream) => stream,
                Err(std::sync::TryLockError::WouldBlock) => return Err(WatchFlushError::Busy),
                Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            };
            stream
                .as_ref()
                .ok_or(WatchFlushError::Closed)?
                .flush_sync(deadline)
                .map_err(|error| match error {
                    FlushError::Busy => WatchFlushError::Busy,
                    FlushError::TimedOut => WatchFlushError::TimedOut,
                    FlushError::Closed => WatchFlushError::Closed,
                })
        }
        fn sentinel_dir(&self) -> Option<&Path> {
            Some(&self.sentinel)
        }
        fn directory_count(&self) -> usize {
            self.directory_count
        }
        // Native recursive streams have no per-directory registration or partial-coverage retry.
        fn refresh(&self) -> Result<Vec<PathBuf>, RootStoreError> {
            Ok(Vec::new())
        }
        fn register_subtree(&self, _: &Path) -> Result<Vec<PathBuf>, RootStoreError> {
            Ok(Vec::new())
        }
        fn close(&self) -> Result<(), RootStoreError> {
            self.closing.store(true, Ordering::Release);
            let stream = Arc::clone(&self.stream);
            // Taking ownership can wait for a concurrent flush; include that wait in shutdown diagnostics.
            let closer = thread::Builder::new()
                .name("plainbase-watch-close".into())
                .spawn(move || {
                    if let Some(stream) = lock(&stream).take() {
                        let closing = stream.close();
                        wait_for(|| closing.is_finished());
                        let _ = closing.join();
                    }
                })
                .map_err(RootStoreError::Io)?;
            wait_for(|| closer.is_finished());
            let _ = closer.join();
            if let Some(relay) = lock(&self.relay).take() {
                wait_for(|| relay.is_finished());
                let _ = relay.join();
            }
            Ok(())
        }
    }

    fn wait_for(done: impl Fn() -> bool) {
        let warnings = CleanupWarningState::new();
        warnings.enter_phase("content watcher close", 10_000);
        // Nothing in the Rust server interrupts threads; shutdown always finishes joining resources.
        CompletionWait::await_forever(
            &Mutex::new(()),
            &Condvar::new(),
            |_| done(),
            || warnings.poll(),
        );
    }
    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn registration_directory_count(
        root: &Path,
        excluded: &[PathBuf],
        options: &FileWatcherOptions,
    ) -> Result<usize, RootStoreError> {
        use std::os::unix::ffi::OsStrExt;
        let mut pending = vec![root.to_owned()];
        let mut count = 0;
        while let Some(dir) = pending.pop() {
            if excluded.iter().any(|excluded| dir.starts_with(excluded))
                || !std::fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.is_dir())
            {
                continue;
            }
            if dir != root {
                let relative = plainbase_domain::kt::decode_to_string(
                    dir.strip_prefix(root)
                        .map_err(|error| RootStoreError::Other(Box::new(error)))?
                        .as_os_str()
                        .as_bytes(),
                );
                let tree = TreePath::of(&relative);
                if tree
                    .as_ref()
                    .is_none_or(|tree| !options.policy.may_traverse(Some(tree)))
                    || options
                        .ignore_rules
                        .is_glob_ignored(&relative)
                        .map_err(|error| RootStoreError::Other(Box::new(error)))?
                {
                    continue;
                }
            }
            // Kotlin calls preVisitDirectory only after opening the directory; unreadable branches are not registered.
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            count += 1;
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    pending.push(entry.path());
                }
            }
        }
        Ok(count)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use plainbase_domain::content::WatchCallbacks;
        use std::os::unix::fs::PermissionsExt;

        #[test]
        fn nested_excluded_sentinel_uses_only_the_root_stream_path() {
            let root = tempfile::tempdir().unwrap();
            let data = root.path().join("data");
            let sentinel = data.join("runtime/sentinel");
            let mut options =
                FileWatcherOptions::new(root.path(), WatchCallbacks::new(|_| Ok(()))).unwrap();
            options.excluded.push(data);
            let backend = MacWatchBackend::new(root.path(), &sentinel, &options).unwrap();
            let paths = backend.stream_paths.clone();
            backend.close().unwrap();
            assert_eq!(paths, vec![root.path().to_owned()]);
        }

        #[test]
        fn unreadable_directories_and_their_children_are_not_registered() {
            if rustix::process::geteuid().is_root() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let blocked = root.path().join("blocked");
            std::fs::create_dir_all(blocked.join("child")).unwrap();
            std::fs::create_dir_all(root.path().join("readable/child")).unwrap();
            let options =
                FileWatcherOptions::new(root.path(), WatchCallbacks::new(|_| Ok(()))).unwrap();
            std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let unreadable = std::fs::read_dir(&blocked).err().map(|error| error.kind());
            let count = registration_directory_count(root.path(), &[], &options);
            std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(unreadable, Some(std::io::ErrorKind::PermissionDenied));
            // JDK walkFileTree calls visitFileFailed here, without preVisitDirectory or a registered key.
            assert_eq!(count.unwrap(), 3);
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::MacWatchBackend;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_flags_request_conservative_convergence_even_at_the_root() {
        let root = Path::new("/content");
        for path in [root.to_owned(), root.join("subdir")] {
            assert!(matches!(
                fsevents_events(root, path.clone(), 0).as_slice(),
                [WatchEvent::Overflow(Some(dir))] if *dir == path
            ));
        }
    }

    #[test]
    fn every_native_gap_and_unknown_flag_breaks_before_content_delivery() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/watcher/flags.tsv"
        ));
        let root = Path::new("/content");
        let mut count = 0;
        for row in cases.lines().filter(|row| !row.starts_with('#')) {
            let fields = row.split('\t').collect::<Vec<_>>();
            let path = if fields[0] == "root" {
                root.to_owned()
            } else {
                root.join(fields[0])
            };
            let events = fsevents_events(
                root,
                path.clone(),
                u32::from_str_radix(fields[1], 16).unwrap(),
            );
            match events.first() {
                Some(WatchEvent::Overflow(Some(dir))) => {
                    assert_eq!(dir, &path, "{row}");
                    assert_eq!(fields[2], "OVERFLOW", "{row}");
                }
                Some(WatchEvent::KeyCancelled(Some(dir))) => {
                    assert_eq!(dir, &path, "{row}");
                    assert_eq!(fields[2], "WATCH_KEY_CANCELLED", "{row}");
                }
                _ => assert_eq!(fields[2], "none", "{row}"),
            }
            count += 1;
        }
        assert_eq!(count, 16);
    }

    #[test]
    fn missing_roots_are_never_eligible_for_observation_authority() {
        let base = tempfile::tempdir().unwrap();
        assert!(!epoch_eligible(&base.path().join("missing")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_local_apfs_temp_directory_is_eligible_for_observation_authority() {
        let base = tempfile::tempdir().unwrap();
        let stat = rustix::fs::statfs(base.path()).unwrap();
        assert_ne!(stat.f_flags & libc::MNT_LOCAL as u32, 0);
        let kind = stat
            .f_fstypename
            .iter()
            .copied()
            .take_while(|byte| *byte != 0)
            .collect::<Vec<_>>();
        assert_eq!(
            kind,
            b"apfs"
                .iter()
                .map(|byte| *byte as std::ffi::c_char)
                .collect::<Vec<_>>()
        );
        assert!(epoch_eligible(base.path()));
    }
}
