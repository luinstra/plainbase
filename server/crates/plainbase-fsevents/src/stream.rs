//! One FSEvents stream over canonical roots, with ordered event copies and deadline-bounded flush requests.

use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::fmt;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2_core_foundation::{CFArray, CFString};
use objc2_core_services::*;

/// An owned event. Flags and IDs retain all native bits, including flags unknown to this wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub path: PathBuf,
    pub flags: u32,
    pub id: u64,
}

/// Batches keep native arrival order. `Died` is terminal and invalidates observation continuity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    Events(Vec<Event>),
    Died,
}

/// No flush result establishes that earlier events were delivered; success only triggers delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushError {
    Busy,
    TimedOut,
    Closed,
}

impl fmt::Display for FlushError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Busy => "an FSEvents flush is already in progress",
            Self::TimedOut => "the FSEvents flush did not complete before its deadline",
            Self::Closed => "the FSEvents stream is closed",
        })
    }
}

impl std::error::Error for FlushError {}

/// A stream is created once and never restarted, because restarting would lose observation continuity.
pub struct EventStream {
    roots: Vec<PathBuf>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl fmt::Debug for EventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("roots", &self.roots)
            .finish_non_exhaustive()
    }
}

impl EventStream {
    pub fn new(root: &Path) -> io::Result<(Self, mpsc::Receiver<StreamEvent>)> {
        Self::new_paths(&[root])
    }

    /// Watches all supplied directories with one native stream, canonicalizing each path once.
    /// An empty list or any invalid directory is rejected before creating the stream.
    pub fn new_paths(roots: &[&Path]) -> io::Result<(Self, mpsc::Receiver<StreamEvent>)> {
        Self::start(roots, 0.1, true)
    }

    fn start(
        roots: &[&Path],
        latency: f64,
        no_defer: bool,
    ) -> io::Result<(Self, mpsc::Receiver<StreamEvent>)> {
        if roots.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "at least one watch root is required",
            ));
        }
        // Native events use canonical paths, including /private/tmp for /tmp. Resolve roots once,
        // not each event: removed and renamed paths no longer necessarily exist.
        let roots = roots
            .iter()
            .map(|root| {
                let root = root.canonicalize()?;
                if !root.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotADirectory,
                        "watch root is not a directory",
                    ));
                }
                Ok(root)
            })
            .collect::<io::Result<Vec<_>>>()?;
        let paths = roots
            .iter()
            .map(|root| {
                let bytes = CString::new(root.as_os_str().as_bytes())?;
                // SAFETY: bytes is a live NUL-terminated path; None selects the default allocator.
                unsafe { CFString::with_file_system_representation(None, bytes.as_ptr()) }
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "watch root cannot be represented as a CFString",
                        )
                    })
            })
            .collect::<io::Result<Vec<_>>>()?;
        let path_refs: Vec<_> = paths.iter().map(|path| &**path).collect();
        let paths = CFArray::from_objects(&path_refs);
        let (events, receiver) = mpsc::channel();
        let context = Box::into_raw(Box::new(CallbackContext {
            events,
            closed: AtomicBool::new(false),
            died: AtomicBool::new(false),
            #[cfg(test)]
            panic_next: AtomicBool::new(false),
        }));
        let mut native_context = FSEventStreamContext {
            version: 0,
            info: context.cast(),
            retain: None,
            release: None,
            copyDescription: None,
        };
        let flags = kFSEventStreamCreateFlagFileEvents
            | kFSEventStreamCreateFlagWatchRoot
            | if no_defer {
                kFSEventStreamCreateFlagNoDefer
            } else {
                0
            };
        // SAFETY: paths contains CFStrings, the context's stable allocation outlives all callbacks,
        // and callback copies the borrowed native arrays without unwinding into the framework.
        let stream = unsafe {
            FSEventStreamCreate(
                None,
                Some(callback),
                &mut native_context,
                paths.as_ref(),
                kFSEventStreamEventIdSinceNow,
                latency,
                flags,
            )
        };
        let Some(stream) = NonNull::new(stream) else {
            // SAFETY: creation failed, so no stream retains this Box::into_raw allocation.
            drop(unsafe { Box::from_raw(context) });
            return Err(io::Error::other("could not create FSEvents stream"));
        };
        let queue = DispatchQueue::new("com.plainbase.fsevents", None);
        // SAFETY: this newly created stream is not scheduled elsewhere; queue lives until shutdown drains it.
        unsafe { FSEventStreamSetDispatchQueue(stream.as_ptr(), Some(&queue)) };
        let mut native = NativeStream {
            stream: stream.as_ptr(),
            queue,
            context,
            started: false,
            active: AtomicBool::new(true),
        };
        // SAFETY: the stream has its callback, stable context and serial dispatch queue installed.
        native.started = unsafe { FSEventStreamStart(native.stream) };
        if !native.started {
            return Err(io::Error::other("could not start FSEvents stream"));
        }
        let shared = Arc::new(Shared {
            native,
            control: Mutex::new(Control {
                closing: false,
                busy: false,
                request: None,
            }),
            wake: Condvar::new(),
            #[cfg(test)]
            before_flush: Mutex::new(None),
        });
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("fsevents-flusher".into())
            .spawn(move || worker_shared.run())?;
        Ok((
            Self {
                roots,
                shared,
                worker: Some(worker),
            },
            receiver,
        ))
    }

    /// The first canonical watched directory, including for a stream created with multiple paths.
    pub fn root(&self) -> &Path {
        &self.roots[0]
    }

    /// Canonical watched directories in the order supplied at construction.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Waits only until the supplied absolute deadline. A timed-out native flush keeps the worker busy
    /// until it actually returns; another caller never queues behind that potentially stuck flush.
    /// Success only triggers delivery. Already-ingested events may still be absent from the channel
    /// at return, and a just-completed kernel write may not have reached fseventsd yet.
    pub fn flush_sync(&self, deadline: Instant) -> Result<(), FlushError> {
        if Instant::now() >= deadline {
            return Err(FlushError::TimedOut);
        }
        let (reply, answer) = mpsc::channel();
        {
            let mut control = lock(&self.shared.control);
            if control.closing || self.shared.native.context().died.load(Ordering::Acquire) {
                return Err(FlushError::Closed);
            }
            if control.busy {
                return Err(FlushError::Busy);
            }
            control.busy = true;
            control.request = Some(reply);
            self.shared.wake.notify_one();
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        answer
            .recv_timeout(remaining)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => FlushError::TimedOut,
                mpsc::RecvTimeoutError::Disconnected => FlushError::Closed,
            })?
    }

    /// Starts shutdown without waiting for a native flush. The caller polls and joins the returned
    /// handle so a stuck flush can be reported by its lifecycle warning policy.
    pub fn close(mut self) -> Closing {
        self.shared.request_close();
        Closing {
            worker: self.worker.take(),
        }
    }
}

impl Drop for EventStream {
    fn drop(&mut self) {
        self.shared.request_close();
        if let Some(worker) = self.worker.take() {
            // A stalled native flush must not block Drop. The worker's Arc retains the stream and
            // callback allocation until it can stop, invalidate and drain the queue itself.
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

/// Ownership of a shutdown already requested. Dropping the handle detaches the worker, which still
/// owns the native stream until its flush returns and cleanup finishes.
#[derive(Debug)]
pub struct Closing {
    worker: Option<JoinHandle<()>>,
}

impl Closing {
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn join(mut self) -> thread::Result<()> {
        self.worker.take().map_or(Ok(()), JoinHandle::join)
    }
}

struct CallbackContext {
    events: mpsc::Sender<StreamEvent>,
    closed: AtomicBool,
    died: AtomicBool,
    #[cfg(test)]
    panic_next: AtomicBool,
}

impl CallbackContext {
    fn died(&self) {
        if !self.closed.load(Ordering::Acquire) && !self.died.swap(true, Ordering::AcqRel) {
            let _ = self.events.send(StreamEvent::Died);
        }
    }
}

unsafe extern "C-unwind" fn callback(
    _stream: ConstFSEventStreamRef,
    info: *mut c_void,
    count: usize,
    paths: NonNull<c_void>,
    flags: NonNull<FSEventStreamEventFlags>,
    ids: NonNull<FSEventStreamEventId>,
) {
    // SAFETY: only our constructor installs this callback, with a stable context retained through queue drain.
    let context = unsafe { &*info.cast::<CallbackContext>() };
    if context.closed.load(Ordering::Acquire) || context.died.load(Ordering::Acquire) || count == 0
    {
        return;
    }
    if catch_unwind(AssertUnwindSafe(|| {
        // Test builds only: a test arms this flag to drive the unwind path below.
        #[cfg(test)]
        if context.panic_next.swap(false, Ordering::AcqRel) {
            panic!("injected event copy failure");
        }
        // SAFETY: UseCFTypes is never set. FSEvents supplies count live C string pointers, flags and IDs,
        // valid through this callback. Only the owned copies leave the callback.
        let (paths, flags, ids) = unsafe {
            (
                std::slice::from_raw_parts(paths.as_ptr().cast::<*const c_char>(), count),
                std::slice::from_raw_parts(flags.as_ptr(), count),
                std::slice::from_raw_parts(ids.as_ptr(), count),
            )
        };
        let mut events = Vec::with_capacity(count);
        for ((path, flags), id) in paths.iter().zip(flags).zip(ids) {
            // SAFETY: each element is a NUL-terminated native path valid for this callback.
            let bytes = unsafe { CStr::from_ptr(*path) }.to_bytes();
            // Keep filesystem bytes rather than replacing non-UTF-8 names, and preserve native event order.
            events.push(Event {
                path: PathBuf::from(OsStr::from_bytes(bytes)),
                flags: *flags,
                id: *id,
            });
        }
        // An unbounded channel only copies into the consumer queue; it never waits for application work.
        let _ = context.events.send(StreamEvent::Events(events));
    }))
    .is_err()
    {
        context.died();
    }
}

struct NativeStream {
    stream: FSEventStreamRef,
    queue: DispatchRetained<DispatchQueue>,
    context: *mut CallbackContext,
    started: bool,
    active: AtomicBool,
}

// SAFETY: after construction, the worker owns an Arc through its last native call. Dropping the last
// Arc on any thread orders release after those calls, stop, invalidation and serial callback drain.
unsafe impl Send for NativeStream {}
// SAFETY: shared readers access only atomics and the channel. Native flush and shutdown are serialized
// by the single worker; the last-owner destructor cannot run concurrently with that worker.
unsafe impl Sync for NativeStream {}

impl NativeStream {
    fn context(&self) -> &CallbackContext {
        // SAFETY: the Box::into_raw allocation remains live until release in this owner's destructor.
        unsafe { &*self.context }
    }

    fn shutdown(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            // SAFETY: the worker has finished every flush, or startup failed before any worker ran. The stream
            // is scheduled, and no future flush can be admitted after this shutdown.
            unsafe {
                if self.started {
                    FSEventStreamStop(self.stream);
                }
                FSEventStreamInvalidate(self.stream);
            }
            // Invalidation prevents new callbacks; drain already queued ones before freeing their context.
            // This never runs on the callback queue, whose only operation is copying events.
            self.queue.exec_sync(|| {});
        }
    }
}

impl Drop for NativeStream {
    fn drop(&mut self) {
        self.shutdown();
        // SAFETY: this is the final owner of the create reference, after all callbacks and flushes ended.
        unsafe { FSEventStreamRelease(self.stream) };
        // SAFETY: release and queue drain ended C's access; reclaim the Box::into_raw allocation once.
        drop(unsafe { Box::from_raw(self.context) });
    }
}

struct Control {
    closing: bool,
    busy: bool,
    request: Option<mpsc::Sender<Result<(), FlushError>>>,
}

struct Shared {
    native: NativeStream,
    control: Mutex<Control>,
    wake: Condvar,
    #[cfg(test)]
    before_flush: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Shared {
    fn request_close(&self) {
        let mut control = lock(&self.control);
        control.closing = true;
        self.native.context().closed.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    fn run(&self) {
        let result = catch_unwind(AssertUnwindSafe(|| self.flush_requests()));
        if result.is_err() {
            self.native.context().died();
            self.request_close();
        }
        self.native.shutdown();
    }

    fn flush_requests(&self) {
        loop {
            let reply = {
                let mut control = lock(&self.control);
                while control.request.is_none() && !control.closing {
                    control = self
                        .wake
                        .wait(control)
                        .unwrap_or_else(|error| error.into_inner());
                }
                if control.closing {
                    if let Some(reply) = control.request.take() {
                        let _ = reply.send(Err(FlushError::Closed));
                    }
                    return;
                }
                control.request.take()
            };
            let Some(reply) = reply else { continue };
            #[cfg(test)]
            {
                let hook = lock(&self.before_flush).take();
                if let Some(hook) = hook {
                    hook();
                }
            }
            // SAFETY: the request was admitted under the same lock as closing. Only this worker stops
            // the stream, after the in-flight flush returns; FlushSync is never called on a stopped stream.
            unsafe { FSEventStreamFlushSync(self.native.stream) };
            lock(&self.control).busy = false;
            let result = if self.native.context().died.load(Ordering::Acquire) {
                Err(FlushError::Closed)
            } else {
                Ok(())
            };
            let _ = reply.send(result);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    const PAYLOAD: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/events/page.md"
    ));
    const OPERATIONS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/events/operations.tsv"
    ));
    const COPIES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/events/copies.tsv"
    ));
    const WAIT: Duration = Duration::from_secs(10);

    struct Root(PathBuf);

    impl Root {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("tests")
                    .join(format!(
                        ".native-{}-{}",
                        std::process::id(),
                        NEXT.fetch_add(1, Ordering::Relaxed)
                    ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("could not create disposable root: {error}"),
                }
            }
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn event(
        receiver: &mpsc::Receiver<StreamEvent>,
        path: &Path,
        flag: u32,
        deadline: Instant,
    ) -> Event {
        loop {
            match receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the file event must arrive before the deadline")
            {
                StreamEvent::Events(events) => {
                    if let Some(event) = events
                        .into_iter()
                        .find(|event| event.path == path && event.flags & flag != 0)
                    {
                        return event;
                    }
                }
                StreamEvent::Died => panic!("the native callback died"),
            }
        }
    }

    fn flush_until_event(
        stream: &EventStream,
        receiver: &mpsc::Receiver<StreamEvent>,
        path: &Path,
        flag: u32,
        deadline: Instant,
    ) -> Vec<Event> {
        let mut received = Vec::new();
        loop {
            assert!(
                Instant::now() < deadline,
                "the file event missed its deadline"
            );
            match stream.flush_sync(deadline) {
                Ok(()) | Err(FlushError::Busy | FlushError::TimedOut) => {}
                Err(error) => panic!("could not flush the stream: {error}"),
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(StreamEvent::Events(events)) => {
                    let found = events
                        .iter()
                        .any(|event| event.path == path && event.flags & flag != 0);
                    received.extend(events);
                    if found {
                        assert!(
                            Instant::now() < deadline,
                            "the file event missed its deadline"
                        );
                        return received;
                    }
                }
                Ok(StreamEvent::Died) => panic!("the native callback died"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("the event channel disconnected: {error}"),
            }
        }
    }

    #[test]
    #[ignore = "waits on live FSEvents delivery"]
    fn create_rename_and_remove_are_delivered_with_canonical_paths() {
        let parent = Root::new();
        let actual = parent.0.join("actual");
        let alias = parent.0.join("alias");
        fs::create_dir(&actual).unwrap();
        symlink(&actual, &alias).unwrap();
        let (stream, receiver) = EventStream::new(&alias).unwrap();
        assert_eq!(stream.root(), actual.canonicalize().unwrap());
        let operations: Vec<_> = OPERATIONS.lines().collect();
        assert_eq!(operations.len(), 3);
        let mut previous = None;
        for row in operations {
            let mut columns = row.split('\t');
            let operation = columns.next().unwrap();
            let name = columns.next().unwrap();
            let flag: u32 = columns.next().unwrap().parse().unwrap();
            assert_eq!(columns.next(), None);
            let path = alias.join(name);
            match operation {
                "create" => fs::write(&path, PAYLOAD).unwrap(),
                "rename" => fs::rename(previous.as_ref().unwrap(), &path).unwrap(),
                "remove" => fs::remove_file(&path).unwrap(),
                _ => panic!("unknown fixture operation"),
            }
            let deadline = Instant::now() + WAIT;
            stream.flush_sync(deadline).unwrap();
            let received = event(&receiver, &stream.root().join(name), flag, deadline);
            assert!(received.id > 0);
            previous = Some(path);
        }
        stream.close().join().unwrap();
    }

    #[test]
    #[ignore = "waits on live FSEvents delivery"]
    fn flush_sync_delivers_a_just_written_file_before_the_five_second_latency() {
        let root = Root::new();
        // NoDefer would deliver the first event after idle immediately, hiding a broken synchronous flush.
        let (stream, receiver) = EventStream::start(&[&root.0], 5.0, false).unwrap();
        stream.flush_sync(Instant::now() + WAIT).unwrap();
        let path = stream.root().join("flush.md");
        fs::write(&path, PAYLOAD).unwrap();
        let began = Instant::now();
        // Four seconds tolerates slow flushes while staying below the unflushed five-second latency.
        let deadline = began + Duration::from_secs(4);
        flush_until_event(
            &stream,
            &receiver,
            &path,
            kFSEventStreamEventFlagItemCreated,
            deadline,
        );
        stream.close().join().unwrap();
    }

    #[test]
    #[ignore = "waits on live FSEvents delivery"]
    fn two_roots_deliver_canonical_paths_before_a_later_sentinel_in_callback_order() {
        let first = Root::new();
        let second = Root::new();
        let aliases = [first.0.join("alias"), second.0.join("alias")];
        let actual = [first.0.join("actual"), second.0.join("actual")];
        for (actual, alias) in actual.iter().zip(&aliases) {
            fs::create_dir(actual).unwrap();
            symlink(actual, alias).unwrap();
        }
        let (stream, receiver) = EventStream::new_paths(&[&aliases[0], &aliases[1]]).unwrap();
        let canonical = actual.map(|path| path.canonicalize().unwrap());
        assert_eq!(stream.roots(), canonical);
        assert_eq!(stream.root(), canonical[0]);
        let paths: Vec<_> = (0..5)
            .map(|index| {
                let name = format!("page-{index}.md");
                fs::write(aliases[0].join(&name), PAYLOAD).unwrap();
                canonical[0].join(name)
            })
            .collect();
        fs::write(aliases[1].join("sentinel"), b"").unwrap();
        let sentinel = canonical[1].join("sentinel");
        let received = flush_until_event(
            &stream,
            &receiver,
            &sentinel,
            kFSEventStreamEventFlagItemCreated,
            Instant::now() + WAIT,
        );
        let position = |path: &Path| {
            received
                .iter()
                .position(|event| {
                    event.path == path && event.flags & kFSEventStreamEventFlagItemCreated != 0
                })
                .unwrap_or_else(|| panic!("no creation event for {}", path.display()))
        };
        let sentinel_position = position(&sentinel);
        for path in paths {
            assert!(
                position(&path) < sentinel_position,
                "{} must arrive before the sentinel",
                path.display()
            );
        }
        stream.close().join().unwrap();
    }

    struct Release(Option<mpsc::Sender<()>>);

    impl Release {
        fn release(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }

    impl Drop for Release {
        fn drop(&mut self) {
            self.release();
        }
    }

    #[test]
    fn a_stalled_flush_times_out_refuses_another_request_and_closes_after_release() {
        let root = Root::new();
        let (stream, _receiver) = EventStream::new(&root.0).unwrap();
        let (entered, entry) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        // Release even on a failed assertion so the detached worker can finish cleanup.
        let mut release = Release(Some(release));
        *lock(&stream.shared.before_flush) = Some(Box::new(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(WAIT).unwrap();
        }));
        let began = Instant::now();
        assert_eq!(
            stream.flush_sync(began + Duration::from_millis(100)),
            Err(FlushError::TimedOut)
        );
        assert!(began.elapsed() < Duration::from_secs(1));
        entry.recv_timeout(WAIT).unwrap();
        let began = Instant::now();
        assert_eq!(stream.flush_sync(began + WAIT), Err(FlushError::Busy));
        assert!(began.elapsed() < Duration::from_secs(1));
        let began = Instant::now();
        let closing = stream.close();
        assert!(began.elapsed() < Duration::from_secs(1));
        assert!(!closing.is_finished());
        release.release();
        closing.join().unwrap();
    }

    #[test]
    fn drop_does_not_wait_for_a_stalled_native_flush() {
        let root = Root::new();
        let (stream, receiver) = EventStream::new(&root.0).unwrap();
        let (entered, entry) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let mut release = Release(Some(release));
        *lock(&stream.shared.before_flush) = Some(Box::new(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(WAIT).unwrap();
        }));
        assert_eq!(
            stream.flush_sync(Instant::now() + Duration::from_millis(100)),
            Err(FlushError::TimedOut)
        );
        entry.recv_timeout(WAIT).unwrap();
        let (dropped, observed) = mpsc::channel();
        let worker = thread::spawn(move || {
            drop(stream);
            dropped.send(()).unwrap();
        });
        let result = observed.recv_timeout(Duration::from_millis(300));
        release.release();
        worker.join().unwrap();
        assert!(result.is_ok(), "Drop waited for the stalled flush");
        // The root directory's own creation can be reported before the drop.
        let end = loop {
            if let Err(end) = receiver.recv_timeout(WAIT) {
                break end;
            }
        };
        assert_eq!(end, mpsc::RecvTimeoutError::Disconnected);
    }

    #[test]
    fn an_expired_deadline_does_not_submit_a_flush() {
        let root = Root::new();
        let (stream, _) = EventStream::new(&root.0).unwrap();
        assert_eq!(stream.flush_sync(Instant::now()), Err(FlushError::TimedOut));
        assert!(!lock(&stream.shared.control).busy);
        stream.close().join().unwrap();
    }

    #[test]
    #[ignore = "waits on live FSEvents delivery"]
    fn drop_stops_delivery_and_releases_the_callback_channel() {
        let root = Root::new();
        let (stream, receiver) = EventStream::new(&root.0).unwrap();
        let path = stream.root().join("drop.md");
        fs::write(&path, PAYLOAD).unwrap();
        let deadline = Instant::now() + WAIT;
        stream.flush_sync(deadline).unwrap();
        event(
            &receiver,
            &path,
            kFSEventStreamEventFlagItemCreated,
            deadline,
        );
        drop(stream);
        receiver.try_iter().for_each(drop);
        fs::write(&path, PAYLOAD).unwrap();
        assert_eq!(
            receiver.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    #[ignore = "waits on live FSEvents delivery"]
    fn a_panicking_native_callback_yields_one_terminal_died() {
        let root = Root::new();
        let (stream, receiver) = EventStream::new(&root.0).unwrap();
        stream.flush_sync(Instant::now() + WAIT).unwrap();
        receiver.try_iter().for_each(drop);
        stream
            .shared
            .native
            .context()
            .panic_next
            .store(true, Ordering::Release);
        fs::write(stream.root().join("panic.md"), PAYLOAD).unwrap();
        // The file event may reach fseventsd after this request; the terminal event, not its timing
        // relative to a flush reply, establishes callback failure.
        let _ = stream.flush_sync(Instant::now() + WAIT);
        assert_eq!(receiver.recv_timeout(WAIT).unwrap(), StreamEvent::Died);
        fs::write(stream.root().join("after-panic.md"), PAYLOAD).unwrap();
        assert_eq!(
            stream.flush_sync(Instant::now() + WAIT),
            Err(FlushError::Closed)
        );
        stream.close().join().unwrap();
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn callback_copies_keep_path_bytes_unknown_flags_full_ids_and_native_order() {
        let mut paths = Vec::new();
        let mut flags = Vec::new();
        let mut ids = Vec::new();
        for row in COPIES.lines() {
            let mut columns = row.split('\t');
            let bytes = columns
                .next()
                .unwrap()
                .as_bytes()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            paths.push(CString::new(bytes).unwrap());
            flags.push(columns.next().unwrap().parse::<u32>().unwrap());
            ids.push(columns.next().unwrap().parse::<u64>().unwrap());
            assert_eq!(columns.next(), None);
        }
        assert_eq!(paths.len(), 3);
        let expected: Vec<_> = paths
            .iter()
            .zip(&flags)
            .zip(&ids)
            .map(|((path, flags), id)| Event {
                path: PathBuf::from(OsStr::from_bytes(path.as_bytes())),
                flags: *flags,
                id: *id,
            })
            .collect();
        let mut pointers: Vec<_> = paths.iter().map(|path| path.as_ptr()).collect();
        let (events, receiver) = mpsc::channel();
        let mut context = CallbackContext {
            events,
            closed: AtomicBool::new(false),
            died: AtomicBool::new(false),
            panic_next: AtomicBool::new(false),
        };
        // SAFETY: all three arrays have the same nonzero length, the CStrings and context remain live
        // throughout the call, and the unused stream argument is never dereferenced.
        unsafe {
            callback(
                std::ptr::null(),
                (&mut context as *mut CallbackContext).cast(),
                paths.len(),
                NonNull::new(pointers.as_mut_ptr().cast()).unwrap(),
                NonNull::new(flags.as_mut_ptr()).unwrap(),
                NonNull::new(ids.as_mut_ptr()).unwrap(),
            );
        }
        drop(paths);
        drop(pointers);
        drop(flags);
        drop(ids);
        assert_eq!(receiver.recv().unwrap(), StreamEvent::Events(expected));
    }

    #[test]
    fn construction_refuses_missing_roots_and_regular_files() {
        let root = Root::new();
        assert_eq!(
            EventStream::new_paths(&[]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            EventStream::new(&root.0.join("missing"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        let path = root.0.join("file.md");
        fs::write(&path, PAYLOAD).unwrap();
        assert_eq!(
            EventStream::new(&path).unwrap_err().kind(),
            io::ErrorKind::NotADirectory
        );
        assert_eq!(
            EventStream::new_paths(&[&root.0, &root.0.join("missing")])
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            EventStream::new_paths(&[&root.0, &path])
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotADirectory
        );
    }

    #[test]
    fn stream_and_closing_are_safe_to_transfer_between_threads() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<EventStream>();
        send_sync::<Closing>();
        send_sync::<StreamEvent>();
    }
}
