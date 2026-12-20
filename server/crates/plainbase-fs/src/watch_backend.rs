//! Filesystem watch backend.

use crate::FileWatcherOptions;
use plainbase_domain::service::RootStoreError;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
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

/// An abandoned walk retains discovered gaps but cannot establish whole-tree coverage.
#[derive(Debug, PartialEq, Eq)]
pub struct WatchRegistration {
    pub uncovered: Vec<PathBuf>,
    pub complete: bool,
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
    /// Re-registers the entire tree, distinguishing completion from abandonment on close.
    fn refresh(&self) -> Result<WatchRegistration, RootStoreError>;
    /// Registers a new branch without claiming that unrelated branches recovered coverage.
    fn register_subtree(&self, path: &Path) -> Result<WatchRegistration, RootStoreError>;
    fn close(&self) -> Result<(), RootStoreError>;
}

/// Opens a backend for a watched root and its private sentinel directory.
pub type WatchBackendFactory = dyn Fn(&Path, &Path, &FileWatcherOptions) -> Result<Arc<dyn WatchBackend>, RootStoreError>
    + Send
    + Sync;

/// The platform's native backend.
pub fn native_watch_backend(
    root: &Path,
    sentinel: &Path,
    options: &FileWatcherOptions,
) -> Result<Arc<dyn WatchBackend>, RootStoreError> {
    #[cfg(target_os = "macos")]
    {
        Ok(Arc::new(crate::MacWatchBackend::new(
            root, sentinel, options,
        )?))
    }
    #[cfg(target_os = "linux")]
    {
        let _ = sentinel;
        Ok(Arc::new(crate::LinuxWatchBackend::new(root, options)?))
    }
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

/// FSEvents can lose events without any dropped-events flag, so watcher continuity cannot prove a page gone.
#[cfg(target_os = "macos")]
#[must_use]
pub fn epoch_eligible(_root: &Path) -> bool {
    false
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn epoch_eligible(root: &Path) -> bool {
    // Docker Desktop host shares have silently missed events, so they cannot authorize absence.
    // A failed filesystem probe cannot establish reliable observation, so it cannot authorize absence either.
    rustix::fs::statfs(root).is_ok_and(|stat| linux_epoch_eligible_type(stat.f_type as u64))
}

/// CREATE, DELETE, MODIFY, ATTRIB, MOVED_FROM, MOVED_TO, DELETE_SELF and MOVE_SELF.
/// OPEN and CLOSE would let the server's own scans fill the event queue.
pub const LINUX_WATCH_MASK: u32 = 0x100 | 0x200 | 0x2 | 0x4 | 0x40 | 0x80 | 0x400 | 0x800;

/// Host shares can silently omit events even though inotify accepted their registrations.
#[must_use]
pub fn linux_epoch_eligible_type(filesystem_type: u64) -> bool {
    filesystem_type != 0x6a656a63
}

#[cfg(any(target_os = "linux", test))]
fn inotify_init_error(error: std::io::Error) -> std::io::Error {
    if error.raw_os_error() == Some(libc::EMFILE) {
        std::io::Error::new(
            error.kind(),
            "User limit of inotify instances reached or too many open files",
        )
    } else {
        error
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn inotify_add_watch_error(error: std::io::Error) -> std::io::Error {
    if error.raw_os_error() == Some(libc::ENOSPC) {
        std::io::Error::new(error.kind(), "User limit of inotify watches reached")
    } else {
        error
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::{FileWatcher, FileWatcherOptions, IgnoreRules, WatchMode};
    use indexmap::IndexMap;
    use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask};
    use plainbase_domain::content::{ContentPathPolicy, TreePath};
    use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
    use std::collections::{HashSet, VecDeque};
    use std::io;
    use std::os::fd::AsFd;
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    #[derive(Debug)]
    struct State {
        native: Option<Inotify>,
        poll_fd: Option<Arc<OwnedFd>>,
        keys: IndexMap<WatchDescriptor, PathBuf>,
        // Removing a moved root also queues IGNORED; that acknowledgement is not another unknown-key gap.
        retired: HashSet<WatchDescriptor>,
        pending: VecDeque<WatchEvent>,
    }

    /// The consumer alone reads inotify. An eventfd wakes its poll for fences and shutdown.
    pub struct LinuxWatchBackend {
        root: PathBuf,
        excluded: Vec<PathBuf>,
        ignore_rules: IgnoreRules,
        policy: Arc<ContentPathPolicy>,
        mode: WatchMode,
        state: Mutex<State>,
        controls: Mutex<VecDeque<WatchEvent>>,
        wake_fd: OwnedFd,
        closed: AtomicBool,
    }

    impl std::fmt::Debug for LinuxWatchBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("LinuxWatchBackend")
                .field("root", &self.root)
                .field("mode", &self.mode)
                .finish_non_exhaustive()
        }
    }

    impl LinuxWatchBackend {
        pub fn new(root: &Path, options: &FileWatcherOptions) -> Result<Self, RootStoreError> {
            let declared = crate::absolute_normalized(root).map_err(RootStoreError::Io)?;
            let root = declared.canonicalize().unwrap_or_else(|_| declared.clone());
            let excluded = crate::effective_excluded_directories(&declared, &options.excluded)
                .map_err(RootStoreError::Io)?
                .into_iter()
                .map(|path| match path.strip_prefix(&declared) {
                    Ok(tail) => root.join(tail),
                    Err(_) => path,
                })
                .collect();
            let native =
                Inotify::init().map_err(|error| RootStoreError::Io(inotify_init_error(error)))?;
            let poll_fd = native
                .as_fd()
                .try_clone_to_owned()
                .map_err(RootStoreError::Io)?;
            Ok(Self {
                root,
                excluded,
                ignore_rules: options.ignore_rules.clone(),
                policy: Arc::clone(&options.policy),
                mode: options.mode,
                state: Mutex::new(State {
                    native: Some(native),
                    poll_fd: Some(Arc::new(poll_fd)),
                    keys: IndexMap::new(),
                    retired: HashSet::new(),
                    pending: VecDeque::new(),
                }),
                controls: Mutex::new(VecDeque::new()),
                wake_fd: eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)
                    .map_err(|error| RootStoreError::Io(error.into()))?,
                closed: AtomicBool::new(false),
            })
        }

        fn signal(&self) -> Result<(), RootStoreError> {
            match rustix::io::write(&self.wake_fd, &1_u64.to_ne_bytes()) {
                Ok(_) | Err(rustix::io::Errno::AGAIN) => Ok(()),
                Err(error) => Err(RootStoreError::Io(error.into())),
            }
        }

        fn register(&self, start: &Path) -> Result<WatchRegistration, RootStoreError> {
            let mut pending = vec![start.to_owned()];
            let mut uncovered = Vec::new();
            while let Some(dir) = pending.pop() {
                if self.closed.load(Ordering::Acquire) {
                    return Ok(WatchRegistration {
                        uncovered,
                        complete: false,
                    });
                }
                let Ok(relative) = dir.strip_prefix(&self.root) else {
                    continue;
                };
                let depth = relative.components().count();
                if self.excluded.iter().any(|path| dir.starts_with(path)) {
                    continue;
                }
                if self.mode == WatchMode::TwoLevels {
                    if depth > 1 {
                        continue;
                    }
                } else if dir != self.root {
                    // Match globs against raw names decoded with replacement characters; TreePath
                    // normalizes only the policy input.
                    let relative =
                        plainbase_domain::compat::decode_to_string(relative.as_os_str().as_bytes());
                    let tree = TreePath::of(&relative);
                    if tree
                        .as_ref()
                        .is_none_or(|path| !self.policy.may_traverse(Some(path)))
                        || self
                            .ignore_rules
                            .is_glob_ignored(&relative)
                            .map_err(|error| RootStoreError::Other(Box::new(error)))?
                    {
                        continue;
                    }
                }
                if self.closed.load(Ordering::Acquire) {
                    return Ok(WatchRegistration {
                        uncovered,
                        complete: false,
                    });
                }
                match std::fs::symlink_metadata(&dir) {
                    Ok(metadata) if metadata.is_dir() => {}
                    Ok(_) => continue,
                    Err(error) => {
                        if FileWatcher::log_registration_failure(&dir, &error) {
                            uncovered.push(dir);
                        }
                        continue;
                    }
                }
                // The walk opens a directory before registering it. An unreadable branch has no key.
                let entries = match std::fs::read_dir(&dir) {
                    Ok(entries) => entries,
                    Err(error) => {
                        if FileWatcher::log_registration_failure(&dir, &error) {
                            uncovered.push(dir);
                        }
                        continue;
                    }
                };
                // Traversal and policy callbacks must not hold the lock needed to close the native fd.
                let mut state = lock(&self.state);
                if self.closed.load(Ordering::Acquire) {
                    return Ok(WatchRegistration {
                        uncovered,
                        complete: false,
                    });
                }
                let native = state.native.as_ref().ok_or_else(closed_error)?;
                // Do not follow a symlink substituted between the metadata probe and registration.
                match native.watches().add(
                    &dir,
                    WatchMask::from_bits_retain(LINUX_WATCH_MASK)
                        | WatchMask::ONLYDIR
                        | WatchMask::DONT_FOLLOW,
                ) {
                    Ok(key) => {
                        // An inode already watched keeps its descriptor, so re-walking the tree is idempotent.
                        state.keys.insert(key, dir.clone());
                    }
                    Err(error) => {
                        let error = inotify_add_watch_error(error);
                        if FileWatcher::log_registration_failure(&dir, &error) {
                            uncovered.push(dir.clone());
                        }
                    }
                }
                drop(state);
                let mut children = Vec::new();
                for entry in entries {
                    if self.closed.load(Ordering::Acquire) {
                        return Ok(WatchRegistration {
                            uncovered,
                            complete: false,
                        });
                    }
                    match entry {
                        Ok(entry) => {
                            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                                children.push(entry.path());
                            }
                        }
                        Err(error) => {
                            // A failed enumeration can hide whole directories, unlike a failed plain-file visit.
                            if FileWatcher::log_registration_failure(&dir, &error)
                                && !uncovered.contains(&dir)
                            {
                                uncovered.push(dir.clone());
                            }
                        }
                    }
                }
                // Keep the walk's encounter order in registration failures and the bounded operator warning.
                pending.extend(children.into_iter().rev());
            }
            Ok(WatchRegistration {
                uncovered,
                complete: true,
            })
        }

        fn drain(&self, state: &mut State) -> Result<(), RootStoreError> {
            let mut buffer = [0_u8; 64 * 1024];
            while !self.closed.load(Ordering::Acquire) {
                let events = match state
                    .native
                    .as_mut()
                    .ok_or_else(closed_error)?
                    .read_events(&mut buffer)
                {
                    Ok(events) => events,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(RootStoreError::Io(error)),
                };
                let mut any = false;
                for event in events {
                    any = true;
                    if event.mask.contains(EventMask::IGNORED) && state.retired.remove(&event.wd) {
                        continue;
                    }
                    let dir = state.keys.get(&event.wd).cloned();
                    let cancelled = event
                        .mask
                        .intersects(EventMask::IGNORED | EventMask::UNMOUNT)
                        || (dir.as_deref() == Some(&self.root)
                            && event
                                .mask
                                .intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF));
                    if cancelled {
                        state.keys.swap_remove(&event.wd);
                        if !event.mask.contains(EventMask::IGNORED) {
                            if let Some(native) = &state.native {
                                let _ = native.watches().remove(event.wd.clone());
                            }
                            state.retired.insert(event.wd.clone());
                        }
                    }
                    state
                        .pending
                        .extend(inotify_events(&self.root, dir, event.mask, event.name));
                }
                if !any {
                    return Ok(());
                }
            }
            Ok(())
        }
    }

    impl WatchBackend for LinuxWatchBackend {
        fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
            let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
                RootStoreError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "watch deadline is out of range",
                ))
            })?;
            loop {
                let mut state = lock(&self.state);
                if self.closed.load(Ordering::Acquire) {
                    return Ok(None);
                }
                if let Some(event) = state.pending.pop_front() {
                    return Ok(Some(event));
                }
                // Take controls before draining so every fence is behind all native events already queued.
                let controls = std::mem::take(&mut *lock(&self.controls));
                self.drain(&mut state)?;
                state.pending.extend(controls);
                if let Some(event) = state.pending.pop_front() {
                    return Ok(Some(event));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok(None);
                }
                let poll_fd = Arc::clone(state.poll_fd.as_ref().ok_or_else(closed_error)?);
                // A blocking kernel wait must not hold up registration counts, diagnostics or shutdown cleanup.
                // The duplicate keeps the descriptor valid until this wait responds to the close wake.
                drop(state);
                let mut fds = [
                    PollFd::new(poll_fd.as_ref(), PollFlags::IN),
                    PollFd::new(&self.wake_fd, PollFlags::IN),
                ];
                let timeout = Timespec::try_from(remaining)
                    .map_err(|error| RootStoreError::Other(Box::new(error)))?;
                match poll(&mut fds, Some(&timeout)) {
                    Ok(_) => {}
                    // No server thread is interrupted for cancellation; retry an OS signal against the same deadline.
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(error) => return Err(RootStoreError::Io(error.into())),
                }
                if fds.iter().any(|fd| {
                    fd.revents()
                        .intersects(PollFlags::ERR | PollFlags::HUP | PollFlags::NVAL)
                }) {
                    return Err(RootStoreError::Io(io::Error::other(
                        "the watch descriptor disconnected",
                    )));
                }
                if fds[1].revents().contains(PollFlags::IN) {
                    match rustix::io::read(&self.wake_fd, &mut [0_u8; 8]) {
                        Ok(_) | Err(rustix::io::Errno::AGAIN) => {}
                        Err(error) => return Err(RootStoreError::Io(error.into())),
                    }
                }
            }
        }
        fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
            if self.closed.load(Ordering::Acquire) {
                return Err(closed_error());
            }
            lock(&self.controls).push_back(WatchEvent::Barrier(reply));
            self.signal()
        }
        fn wake(&self) {
            lock(&self.controls).push_back(WatchEvent::Wake);
            let _ = self.signal();
        }
        fn flush(&self, _: Instant) -> Result<(), WatchFlushError> {
            if self.closed.load(Ordering::Acquire) {
                Err(WatchFlushError::Closed)
            } else {
                Ok(())
            }
        }
        // inotify queues events during the modifying syscall; draining it needs no sentinel writes.
        fn sentinel_dir(&self) -> Option<&Path> {
            None
        }
        fn directory_count(&self) -> usize {
            lock(&self.state).keys.len()
        }
        fn refresh(&self) -> Result<WatchRegistration, RootStoreError> {
            self.register(&self.root)
        }
        fn register_subtree(&self, path: &Path) -> Result<WatchRegistration, RootStoreError> {
            self.register(path)
        }
        fn close(&self) -> Result<(), RootStoreError> {
            self.closed.store(true, Ordering::Release);
            self.signal()?;
            let mut state = lock(&self.state);
            state.keys.clear();
            state.pending.clear();
            // Drop closes the native fd without a panic, including after partial construction.
            state.native.take();
            state.poll_fd.take();
            lock(&self.controls).clear();
            Ok(())
        }
    }

    fn closed_error() -> RootStoreError {
        RootStoreError::Io(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "the watch stream is closed",
        ))
    }
    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn inotify_events(
        root: &Path,
        dir: Option<PathBuf>,
        mask: EventMask,
        name: Option<&std::ffi::OsStr>,
    ) -> Vec<WatchEvent> {
        if mask.contains(EventMask::Q_OVERFLOW) || dir.is_none() {
            return vec![WatchEvent::Overflow(dir)];
        }
        if mask.intersects(EventMask::IGNORED | EventMask::UNMOUNT)
            || (dir.as_deref() == Some(root)
                && mask.intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF))
        {
            return vec![WatchEvent::KeyCancelled(dir)];
        }
        let (Some(dir), Some(name)) = (dir, name) else {
            return Vec::new();
        };
        vec![WatchEvent::Change {
            path: dir.join(name),
            kind: if mask.intersects(EventMask::CREATE | EventMask::MOVED_TO) {
                WatchChangeKind::Created
            } else if mask.intersects(EventMask::DELETE | EventMask::MOVED_FROM) {
                WatchChangeKind::Removed
            } else {
                WatchChangeKind::Changed
            },
            directory: mask.contains(EventMask::ISDIR),
        }]
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use plainbase_domain::content::{WatchCallbacks, WatchHandle};
        use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
        use std::os::unix::fs::PermissionsExt;

        fn tree(group: &str, phase: &str, root: &Path) {
            let data = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/watcher-linux/trees.tsv"
            ));
            let mut count = 0;
            for row in data.lines().filter(|row| !row.starts_with('#')) {
                let fields = row.split('\t').collect::<Vec<_>>();
                count += 1;
                if fields[0] != group || fields[1] != phase {
                    continue;
                }
                let path = root.join(fields[2]);
                if fields[3] == "-" {
                    std::fs::create_dir_all(path).unwrap();
                } else {
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, fields[3].replace("\\n", "\n")).unwrap();
                }
            }
            assert_eq!(count, 29);
        }

        fn options(root: &Path) -> (FileWatcherOptions, mpsc::Receiver<String>) {
            let (tx, rx) = mpsc::channel();
            let options = FileWatcherOptions::new(
                root,
                WatchCallbacks::new(move |path| {
                    tx.send(path.value()).unwrap();
                    Ok(())
                }),
            )
            .unwrap();
            (options, rx)
        }

        fn configured(
            root: &Path,
            options: &mut FileWatcherOptions,
            includes: &[&str],
            excludes: &[&str],
        ) {
            let mut config = Root::new(
                RootName::PRIMARY,
                RootBackend::Local {
                    path: root.to_owned(),
                },
                true,
                HistoryMode::Off,
            );
            config.includes = Some(includes.iter().map(|value| (*value).to_owned()).collect());
            config.excludes = excludes.iter().map(|value| (*value).to_owned()).collect();
            options.policy = Arc::new(
                crate::local_content_path_policy(&config, root, &options.ignore_rules, &[])
                    .unwrap(),
            );
        }

        fn registrations(backend: &LinuxWatchBackend) -> Vec<PathBuf> {
            let mut paths = lock(&backend.state)
                .keys
                .values()
                .cloned()
                .collect::<Vec<_>>();
            paths.sort();
            paths
        }

        fn native_watch_descriptors(backend: &LinuxWatchBackend) -> HashSet<u32> {
            use std::os::fd::AsRawFd;

            // fdinfo lists the effective kernel watches for this instance, independent of the path map.
            let state = lock(&backend.state);
            let fd = state.native.as_ref().unwrap().as_raw_fd();
            std::fs::read_to_string(format!("/proc/self/fdinfo/{fd}"))
                .unwrap()
                .lines()
                .filter_map(|line| line.strip_prefix("inotify wd:"))
                .map(|fields| {
                    u32::from_str_radix(fields.split_ascii_whitespace().next().unwrap(), 16)
                        .unwrap()
                })
                .collect()
        }

        fn await_path(rx: &mpsc::Receiver<String>, expected: &str) {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let path = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                if path == expected {
                    return;
                }
            }
        }

        #[test]
        fn a_legacy_ignore_glob_matching_the_empty_relative_path_does_not_skip_the_root_registration()
         {
            let root = tempfile::tempdir().unwrap();
            tree("emptyglob", "seed", root.path());
            let (mut opts, _) = options(root.path());
            opts.ignore_rules = IgnoreRules::new(vec!["*".into()]).unwrap();
            let backend = LinuxWatchBackend::new(root.path(), &opts).unwrap();
            assert_eq!(
                backend.refresh().unwrap(),
                WatchRegistration {
                    uncovered: Vec::new(),
                    complete: true
                }
            );
            assert_eq!(registrations(&backend), vec![root.path().to_owned()]);
            assert_eq!(backend.directory_count(), 1);
            backend.close().unwrap();
        }

        #[test]
        fn a_directory_created_after_watch_start_is_registered_on_sight_a_later_edit_inside_it_is_seen()
         {
            let root = tempfile::tempdir().unwrap();
            tree("new", "seed", root.path());
            let (opts, rx) = options(root.path());
            let backend = Arc::new(LinuxWatchBackend::new(root.path(), &opts).unwrap());
            let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
            tree("new", "create", root.path());
            // The callback runs after registration, so this edit must come from the new directory's own key.
            await_path(&rx, "newdir");
            while rx.try_recv().is_ok() {}
            tree("new", "edit", root.path());
            await_path(&rx, "newdir/nested.md");
            assert!(registrations(&backend).contains(&root.path().join("newdir")));
            watcher.close().unwrap();
        }

        #[test]
        fn configured_traversal_watches_admitted_directories_and_ignores_excluded_churn() {
            let root = tempfile::tempdir().unwrap();
            tree("configured", "seed", root.path());
            let (mut opts, rx) = options(root.path());
            configured(
                root.path(),
                &mut opts,
                &["docs/**", ".crew/**"],
                &[".crew/reviews/**"],
            );
            let backend = Arc::new(LinuxWatchBackend::new(root.path(), &opts).unwrap());
            let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
            assert_eq!(
                registrations(&backend),
                vec![
                    root.path().to_owned(),
                    root.path().join(".crew"),
                    root.path().join("docs"),
                    root.path().join("docs/remove")
                ]
            );
            tree("configured", "edit", root.path());
            std::fs::remove_file(root.path().join("docs/remove/page.md")).unwrap();
            std::fs::remove_dir(root.path().join("docs/remove")).unwrap();
            assert!(watcher.barrier());
            watcher.close().unwrap();
            let paths = rx.try_iter().collect::<Vec<_>>();
            for expected in ["docs/sentinel.md", ".crew/keep.md", "docs", "docs/remove"] {
                assert!(
                    paths.iter().any(|path| path == expected),
                    "{expected}: {paths:?}"
                );
            }
            assert!(
                !paths
                    .iter()
                    .any(|path| path.starts_with(".crew/reviews") || path.starts_with("outside"))
            );
        }

        #[test]
        fn bounded_wildcard_registration_keeps_only_the_root_and_admitted_subtrees() {
            let root = tempfile::tempdir().unwrap();
            tree("wildcard", "seed", root.path());
            let (mut opts, rx) = options(root.path());
            configured(
                root.path(),
                &mut opts,
                &["*.md", "docs/**", ".crew/**"],
                &[],
            );
            let backend = Arc::new(LinuxWatchBackend::new(root.path(), &opts).unwrap());
            let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
            assert_eq!(
                registrations(&backend),
                vec![
                    root.path().to_owned(),
                    root.path().join(".crew"),
                    root.path().join("docs")
                ]
            );
            tree("wildcard", "edit", root.path());
            assert!(watcher.barrier());
            watcher.close().unwrap();
            let paths = rx.try_iter().collect::<Vec<_>>();
            assert!(paths.iter().any(|path| path == "README.md"));
            assert!(paths.iter().any(|path| path == "docs/page.md"));
        }

        #[test]
        fn bounded_wildcard_registers_new_depth_one_directories_but_not_depth_two_directories() {
            let root = tempfile::tempdir().unwrap();
            let staged = tempfile::tempdir().unwrap();
            // Seed a/sub before startup so the initial registration assertion proves the depth bound.
            tree("bounded", "seed", root.path());
            tree("bounded", "staged", staged.path());
            let (mut opts, rx) = options(root.path());
            configured(root.path(), &mut opts, &["*/README.md"], &[]);
            let backend = Arc::new(LinuxWatchBackend::new(root.path(), &opts).unwrap());
            let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
            assert_eq!(
                registrations(&backend),
                vec![root.path().to_owned(), root.path().join("a")]
            );
            let initial = native_watch_descriptors(&backend);
            assert_eq!(initial.len(), 2);
            tree("bounded", "edit", root.path());
            await_path(&rx, "a/README.md");
            assert_eq!(native_watch_descriptors(&backend), initial);
            // deliver() registers b's admitted subtree before publishing the b callback.
            std::fs::rename(staged.path().join("b"), root.path().join("b")).unwrap();
            await_path(&rx, "b");
            assert_eq!(
                registrations(&backend),
                vec![
                    root.path().to_owned(),
                    root.path().join("a"),
                    root.path().join("b")
                ]
            );
            let final_watches = native_watch_descriptors(&backend);
            assert!(initial.is_subset(&final_watches));
            assert_eq!(final_watches.difference(&initial).count(), 1);
            watcher.close().unwrap();
        }

        #[test]
        fn scanning_a_watched_tree_generates_no_events() {
            let root = tempfile::tempdir().unwrap();
            tree("quiet", "seed", root.path());
            let (opts, _) = options(root.path());
            let backend = LinuxWatchBackend::new(root.path(), &opts).unwrap();
            assert_eq!(
                backend.refresh().unwrap(),
                WatchRegistration {
                    uncovered: Vec::new(),
                    complete: true
                }
            );
            let mut pending = vec![root.path().to_owned()];
            while let Some(dir) = pending.pop() {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let entry = entry.unwrap();
                    if entry.file_type().unwrap().is_dir() {
                        pending.push(entry.path());
                    } else {
                        assert!(!std::fs::read(entry.path()).unwrap().is_empty());
                    }
                }
            }
            assert!(backend.poll(Duration::from_millis(20)).unwrap().is_none());
            backend.close().unwrap();
        }

        #[test]
        fn a_fence_drains_native_events_before_its_acknowledgement() {
            let root = tempfile::tempdir().unwrap();
            let (opts, _) = options(root.path());
            let backend = LinuxWatchBackend::new(root.path(), &opts).unwrap();
            backend.refresh().unwrap();
            let page = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/watcher/page.md"
            ));
            for index in 0..3000 {
                std::fs::write(root.path().join(format!("{index}.md")), page).unwrap();
            }
            let (tx, rx) = mpsc::channel();
            backend.fence(tx).unwrap();
            let mut created = 0;
            loop {
                match backend.poll(Duration::from_secs(5)).unwrap().unwrap() {
                    WatchEvent::Change {
                        kind: WatchChangeKind::Created,
                        ..
                    } => created += 1,
                    WatchEvent::Barrier(reply) => {
                        reply.send(()).unwrap();
                        break;
                    }
                    WatchEvent::Change { .. } => {}
                    event => panic!("unexpected event: {event:?}"),
                }
            }
            rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(created, 3000);
            backend.close().unwrap();
        }

        #[test]
        fn fences_and_close_wake_a_blocked_poll() {
            let root = tempfile::tempdir().unwrap();
            let (opts, _) = options(root.path());
            let backend = Arc::new(LinuxWatchBackend::new(root.path(), &opts).unwrap());
            backend.refresh().unwrap();
            for close in [false, true] {
                let (done, result) = mpsc::channel();
                let polling = Arc::clone(&backend);
                let worker = std::thread::spawn(move || {
                    done.send(polling.poll(Duration::from_secs(60))).unwrap();
                });
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    // The duplicate is retained only after controls are taken and the blocking wait is prepared.
                    let waiting = lock(&backend.state)
                        .poll_fd
                        .as_ref()
                        .is_some_and(|fd| Arc::strong_count(fd) > 1);
                    if waiting {
                        break;
                    }
                    assert!(Instant::now() < deadline, "consumer did not enter its wait");
                    std::thread::yield_now();
                }
                assert_eq!(backend.directory_count(), 1);
                if close {
                    backend.close().unwrap();
                } else {
                    let (tx, _) = mpsc::channel();
                    backend.fence(tx).unwrap();
                }
                let event = result
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                worker.join().unwrap();
                if close {
                    assert!(event.is_none());
                } else {
                    assert!(matches!(event, Some(WatchEvent::Barrier(_))));
                }
            }
        }

        #[test]
        fn ignored_unmount_overflow_unknown_keys_and_root_self_events_revoke_observation() {
            let root = Path::new("/content");
            let data = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/watcher-linux/events.tsv"
            ));
            let mut count = 0;
            for row in data.lines().filter(|row| !row.starts_with('#')) {
                let fields = row.split('\t').collect::<Vec<_>>();
                let dir = match fields[0] {
                    "root" => Some(root.to_owned()),
                    "sub" => Some(root.join("submount")),
                    _ => None,
                };
                let mask = EventMask::from_bits_retain(u32::from_str_radix(fields[1], 16).unwrap());
                let name = (fields[2] != "-").then(|| std::ffi::OsStr::new(fields[2]));
                let events = inotify_events(root, dir.clone(), mask, name);
                let outcome = match events.as_slice() {
                    [WatchEvent::KeyCancelled(path)] => {
                        assert_eq!(path, &dir, "{row}");
                        "cancel"
                    }
                    [WatchEvent::Overflow(path)] => {
                        assert_eq!(path, &dir, "{row}");
                        "overflow"
                    }
                    [
                        WatchEvent::Change {
                            path,
                            kind,
                            directory,
                        },
                    ] => {
                        assert_eq!(*path, root.join(fields[2]), "{row}");
                        assert_eq!(*directory, fields[4] == "true", "{row}");
                        match kind {
                            WatchChangeKind::Created => "create",
                            WatchChangeKind::Removed => "remove",
                            WatchChangeKind::Changed => "change",
                        }
                    }
                    [] => "none",
                    _ => panic!("unexpected events: {events:?}"),
                };
                assert_eq!(outcome, fields[3], "{row}");
                count += 1;
            }
            assert_eq!(count, 17);
        }

        #[test]
        fn unmount_followed_by_ignored_cancels_once_without_an_unknown_key_break() {
            use std::io::Write;
            use std::os::unix::net::UnixStream;

            let root = tempfile::tempdir().unwrap();
            let (opts, _) = options(root.path());
            let backend = LinuxWatchBackend::new(root.path(), &opts).unwrap();
            let (reader, mut writer) = UnixStream::pair().unwrap();
            reader.set_nonblocking(true).unwrap();
            // Feed native inotify records through the real decoder and drain state machine.
            let record = |mask: EventMask| {
                [1_u32, mask.bits(), 0, 0]
                    .into_iter()
                    .flat_map(u32::to_ne_bytes)
                    .collect::<Vec<_>>()
            };
            let mut native = Inotify::from(OwnedFd::from(reader));
            writer.write_all(&record(EventMask::ATTRIB)).unwrap();
            let mut buffer = [0_u8; 64];
            let key = native.read_events(&mut buffer).unwrap().next().unwrap().wd;
            let mut state = lock(&backend.state);
            state.native = Some(native);
            state.keys.insert(key, root.path().to_owned());
            writer.write_all(&record(EventMask::UNMOUNT)).unwrap();
            writer.write_all(&record(EventMask::IGNORED)).unwrap();
            backend.drain(&mut state).unwrap();
            assert!(matches!(
                state.pending.pop_front(),
                Some(WatchEvent::KeyCancelled(Some(dir))) if dir == root.path()
            ));
            assert!(
                state.pending.is_empty(),
                "spurious break: {:?}",
                state.pending
            );
            assert!(state.keys.is_empty());
            assert!(state.retired.is_empty());
            drop(state);
            backend.close().unwrap();
        }

        #[test]
        fn real_key_removal_names_the_directory_and_forgets_the_registration() {
            let root = tempfile::tempdir().unwrap();
            let (opts, _) = options(root.path());
            let backend = LinuxWatchBackend::new(root.path(), &opts).unwrap();
            backend.refresh().unwrap();
            {
                let state = lock(&backend.state);
                let key = state
                    .keys
                    .iter()
                    .find(|(_, dir)| dir.as_path() == root.path())
                    .unwrap()
                    .0
                    .clone();
                state
                    .native
                    .as_ref()
                    .unwrap()
                    .watches()
                    .remove(key)
                    .unwrap();
            }
            assert!(
                matches!(backend.poll(Duration::from_secs(5)).unwrap(), Some(WatchEvent::KeyCancelled(Some(dir))) if dir == root.path())
            );
            assert_eq!(backend.directory_count(), 0);
            assert_eq!(
                backend.refresh().unwrap(),
                WatchRegistration {
                    uncovered: Vec::new(),
                    complete: true
                }
            );
            assert_eq!(backend.directory_count(), 1);
            backend.close().unwrap();
        }

        #[test]
        fn close_abandons_registration_while_a_traversal_policy_is_held() {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(root.path().join("branch/child/grandchild")).unwrap();
            let (mut opts, _) = options(root.path());
            let (entered_tx, entered_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let release_rx = Mutex::new(release_rx);
            let visits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let policy_visits = Arc::clone(&visits);
            opts.policy = Arc::new(ContentPathPolicy::create(
                |_| true,
                move |path| {
                    policy_visits.fetch_add(1, Ordering::Relaxed);
                    if path.is_some_and(|path| path.value() == "branch") {
                        entered_tx.send(()).unwrap();
                        lock(&release_rx)
                            .recv_timeout(Duration::from_secs(5))
                            .unwrap();
                    }
                    true
                },
                |_| true,
            ));
            let backend = Arc::new(LinuxWatchBackend::new(root.path(), &opts).unwrap());
            let walking = Arc::clone(&backend);
            let walk = std::thread::spawn(move || walking.refresh());
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

            let (closed_tx, closed_rx) = mpsc::channel();
            let closing = Arc::clone(&backend);
            let close = std::thread::spawn(move || closed_tx.send(closing.close()).unwrap());
            let closed = closed_rx.recv_timeout(Duration::from_secs(1));
            let walk_still_held = !walk.is_finished();
            // Release before assertions so a failed shutdown bound cannot strand either worker.
            release_tx.send(()).unwrap();
            let walked = walk.join().unwrap();
            close.join().unwrap();

            closed
                .expect("close waited for the held traversal policy")
                .unwrap();
            assert!(walk_still_held);
            assert_eq!(
                walked.unwrap(),
                WatchRegistration {
                    uncovered: Vec::new(),
                    complete: false
                }
            );
            assert_eq!(visits.load(Ordering::Relaxed), 1);
            assert_eq!(backend.directory_count(), 0);
            assert!(lock(&backend.state).native.is_none());
        }

        #[test]
        fn unreadable_directories_are_partial_and_not_counted_then_recover() {
            if rustix::process::geteuid().is_root() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let blocked = root.path().join("blocked");
            std::fs::create_dir_all(blocked.join("child")).unwrap();
            std::fs::create_dir_all(root.path().join("readable/child")).unwrap();
            let (opts, _) = options(root.path());
            let backend = LinuxWatchBackend::new(root.path(), &opts).unwrap();
            std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let uncovered = backend.refresh();
            let count = backend.directory_count();
            std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(
                uncovered.unwrap(),
                WatchRegistration {
                    uncovered: vec![blocked],
                    complete: true
                }
            );
            assert_eq!(count, 3);
            assert_eq!(
                backend.refresh().unwrap(),
                WatchRegistration {
                    uncovered: Vec::new(),
                    complete: true
                }
            );
            assert_eq!(backend.directory_count(), 5);
            backend.close().unwrap();
        }

        #[test]
        fn exclusions_and_symlinks_are_pruned_before_registration() {
            let root = tempfile::tempdir().unwrap();
            tree("excluded", "seed", root.path());
            std::os::unix::fs::symlink(root.path().join("docs"), root.path().join("alias"))
                .unwrap();
            let (mut opts, _) = options(root.path());
            opts.excluded.push(root.path().join("data"));
            let backend = LinuxWatchBackend::new(root.path(), &opts).unwrap();
            assert_eq!(
                backend.refresh().unwrap(),
                WatchRegistration {
                    uncovered: Vec::new(),
                    complete: true
                }
            );
            assert_eq!(
                registrations(&backend),
                vec![root.path().to_owned(), root.path().join("docs")]
            );
            backend.close().unwrap();
        }

        #[test]
        fn two_level_mode_registers_only_the_app_and_immediate_directories_including_new_ones() {
            let root = tempfile::tempdir().unwrap();
            tree("twolevels", "seed", root.path());
            let (mut opts, rx) = options(root.path());
            opts.mode = WatchMode::TwoLevels;
            let backend = Arc::new(LinuxWatchBackend::new(root.path(), &opts).unwrap());
            let watcher = FileWatcher::with_backend(root.path(), opts, backend.clone()).unwrap();
            assert_eq!(
                registrations(&backend),
                vec![root.path().to_owned(), root.path().join("discussions")]
            );
            std::fs::create_dir_all(root.path().join("newcollection/entry/deeper")).unwrap();
            await_path(&rx, "newcollection");
            assert_eq!(backend.directory_count(), 3);
            watcher.close().unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{LinuxWatchBackend, inotify_events};

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::FileWatcherOptions;
    use crate::file_watcher::WatchLogProfile;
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
        log_profile: WatchLogProfile,
        #[cfg(test)]
        stream_paths: Vec<PathBuf>,
        #[cfg(test)]
        close_delay: Duration,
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
                log_profile: options.log_profile.clone(),
                #[cfg(test)]
                stream_paths,
                #[cfg(test)]
                close_delay: Duration::ZERO,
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
        fn refresh(&self) -> Result<WatchRegistration, RootStoreError> {
            Ok(WatchRegistration {
                uncovered: Vec::new(),
                complete: true,
            })
        }
        fn register_subtree(&self, _: &Path) -> Result<WatchRegistration, RootStoreError> {
            Ok(WatchRegistration {
                uncovered: Vec::new(),
                complete: true,
            })
        }
        fn close(&self) -> Result<(), RootStoreError> {
            self.closing.store(true, Ordering::Release);
            let stream = Arc::clone(&self.stream);
            let profile = self.log_profile.clone();
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            #[cfg(test)]
            let close_delay = self.close_delay;
            // Taking ownership can wait for a concurrent flush; include that wait in shutdown diagnostics.
            let closer = thread::Builder::new()
                .name("plainbase-watch-close".into())
                .spawn(move || {
                    tracing::dispatcher::with_default(&dispatch, || {
                        if let Some(stream) = lock(&stream).take() {
                            let closing = stream.close();
                            #[cfg(test)]
                            let close_started = Instant::now();
                            wait_for(&profile, || {
                                #[cfg(test)]
                                if close_started.elapsed() < close_delay {
                                    return false;
                                }
                                closing.is_finished()
                            });
                            let _ = closing.join();
                        }
                    });
                })
                .map_err(RootStoreError::Io)?;
            wait_for(&self.log_profile, || closer.is_finished());
            let _ = closer.join();
            if let Some(relay) = lock(&self.relay).take() {
                wait_for(&self.log_profile, || relay.is_finished());
                let _ = relay.join();
            }
            Ok(())
        }
    }

    fn wait_for(profile: &WatchLogProfile, done: impl Fn() -> bool) {
        let warnings = CleanupWarningState::new();
        warnings.enter_phase("content watcher close", 10_000);
        // Nothing in the server interrupts threads; shutdown always finishes joining resources.
        CompletionWait::await_forever(
            &Mutex::new(()),
            &Condvar::new(),
            |_| done(),
            || profile.content(|| warnings.poll()),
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
                let relative = plainbase_domain::compat::decode_to_string(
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
            // A directory counts only after it opens; unreadable branches are not registered.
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
        use crate::file_watcher::tests::capture;
        use crate::{DiscussionWatcher, FileWatcher};
        use plainbase_domain::content::{WatchCallbacks, WatchHandle};
        use plainbase_domain::discussion::{DiscussionId, DiscussionWatchSink};
        use std::os::unix::fs::PermissionsExt;

        fn slow_close_backend(
            root: &Path,
            sentinel: &Path,
            options: &FileWatcherOptions,
        ) -> Result<Arc<dyn WatchBackend>, RootStoreError> {
            let mut backend = MacWatchBackend::new(root, sentinel, options)?;
            backend.close_delay = Duration::from_millis(8_200);
            Ok(Arc::new(backend))
        }

        #[test]
        fn discussion_watcher_slow_backend_close_is_silent() {
            struct Sink;
            impl DiscussionWatchSink for Sink {
                fn discussion_changed(&self, _: &DiscussionId) {}
                fn collection_changed(&self) {}
            }
            let root = tempfile::tempdir().unwrap();
            let sentinel = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(root.path().join(".plainbase/discussions")).unwrap();
            let logs = capture(|| {
                let watcher = DiscussionWatcher::start_with_backend_factory(
                    &[root.path().to_owned()],
                    sentinel.path(),
                    |_| Arc::new(Sink),
                    Duration::from_secs(60),
                    Arc::new(slow_close_backend),
                )
                .unwrap();
                watcher.close().unwrap();
            });
            assert!(logs.is_empty(), "{logs:?}");
        }

        #[test]
        fn content_watcher_slow_backend_close_keeps_both_warning_polls() {
            let root = tempfile::tempdir().unwrap();
            let sentinel = tempfile::tempdir().unwrap();
            let options =
                FileWatcherOptions::new(root.path(), WatchCallbacks::new(|_| Ok(()))).unwrap();
            let backend = slow_close_backend(root.path(), sentinel.path(), &options).unwrap();
            let watcher = FileWatcher::with_backend(root.path(), options, backend).unwrap();
            let logs = capture(|| watcher.close().unwrap());
            // The helper and its caller each poll once at the existing eight-second threshold.
            assert_eq!(logs.len(), 2, "{logs:?}");
            assert!(logs.iter().all(|(level, text)| *level == tracing::Level::WARN
                && text.starts_with("shutdown wait: 8000 ms warning while phase 'content watcher close' has been pending for ")
                && text.ends_with("ms")), "{logs:?}");
        }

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
            // The unreadable directory fails its visit without being counted or getting a registered key.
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
    fn inotify_watch_limit_error_names_the_resource_and_keeps_the_error_kind() {
        let error = std::io::Error::from_raw_os_error(libc::ENOSPC);
        let kind = error.kind();
        let mapped = inotify_add_watch_error(error);
        assert_eq!(mapped.kind(), kind);
        assert_eq!(mapped.to_string(), "User limit of inotify watches reached");
    }

    #[test]
    fn inotify_instance_limit_error_names_the_resource_and_keeps_the_error_kind() {
        let error = std::io::Error::from_raw_os_error(libc::EMFILE);
        let kind = error.kind();
        let mapped = inotify_init_error(error);
        assert_eq!(mapped.kind(), kind);
        assert_eq!(
            mapped.to_string(),
            "User limit of inotify instances reached or too many open files"
        );
    }

    #[test]
    fn other_inotify_errors_keep_their_os_details() {
        for errno in [libc::EACCES, libc::ENOENT, libc::ENFILE, libc::ENOSPC] {
            assert_eq!(
                inotify_init_error(std::io::Error::from_raw_os_error(errno)).raw_os_error(),
                Some(errno)
            );
        }
        for errno in [libc::EACCES, libc::ENOENT, libc::EMFILE] {
            assert_eq!(
                inotify_add_watch_error(std::io::Error::from_raw_os_error(errno)).raw_os_error(),
                Some(errno)
            );
        }
    }

    #[test]
    fn scan_activity_is_not_in_the_linux_watch_mask() {
        assert_eq!(LINUX_WATCH_MASK & (0x1 | 0x8 | 0x10 | 0x20), 0);
        assert_eq!(LINUX_WATCH_MASK, 0xfc6);
    }

    #[test]
    // /tmp is container-local overlayfs; the worktree can be a refused Docker Desktop host share.
    #[cfg(target_os = "linux")]
    fn a_directory_on_the_tmp_filesystem_is_eligible_for_observation_authority() {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let filesystem = rustix::fs::statfs(root.path()).unwrap();
        assert_ne!(
            filesystem.f_type as u64, 0x6a656a63,
            "/tmp must be container-local"
        );
        assert!(epoch_eligible(root.path()));
    }

    #[test]
    fn linux_observation_authority_excludes_docker_desktop_host_shares() {
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/watcher-linux/filesystems.tsv"
        ));
        let mut count = 0;
        for row in data.lines().filter(|row| !row.starts_with('#')) {
            let fields = row.split('\t').collect::<Vec<_>>();
            assert_eq!(
                linux_epoch_eligible_type(u64::from_str_radix(fields[1], 16).unwrap()),
                fields[2] == "true",
                "{}",
                fields[0]
            );
            count += 1;
        }
        assert_eq!(count, 3);
    }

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
    fn item_flags_carry_the_change_kind_and_the_directory_bit() {
        let root = Path::new("/content");
        let path = root.join("docs/page.md");
        for (flags, kind, directory) in [
            (0x1_0100, WatchChangeKind::Created, false),
            (0x2_0100, WatchChangeKind::Created, true),
            (0x1_0200, WatchChangeKind::Removed, false),
            // A rename names one end of the move, so the path may no longer exist.
            (0x2_0800, WatchChangeKind::Removed, true),
            (0x1_1000, WatchChangeKind::Changed, false),
        ] {
            let events = fsevents_events(root, path.clone(), flags);
            assert!(
                matches!(
                    events.as_slice(),
                    [WatchEvent::Change { path: changed, kind: seen, directory: is_directory }]
                        if *changed == path && *seen == kind && *is_directory == directory
                ),
                "{flags:#x}: {events:?}"
            );
        }
    }

    #[test]
    fn missing_roots_are_never_eligible_for_observation_authority() {
        let base = tempfile::tempdir().unwrap();
        assert!(!epoch_eligible(&base.path().join("missing")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_local_apfs_directory_watched_through_fsevents_is_never_eligible_for_observation_authority()
    {
        let base = tempfile::tempdir().unwrap();
        // The most favourable macOS root, local APFS, is still refused.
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
        assert!(!epoch_eligible(base.path()));
    }
}
