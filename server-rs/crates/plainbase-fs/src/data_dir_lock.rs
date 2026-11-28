//! Port of `server/src/main/kotlin/com/plainbase/frameworks/filesystem/DataDirLock.kt`.

use crate::file_atomics::close_file;
use rustix::fs::{FlockOperation, fcntl_lock};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// Classic record locks belong to the process. Closing ANY descriptor of a held inode
// releases its lock, so duplicate opens must stay parked until the owner releases it.
// No other code may open these markers, including walkers, readers and backup routines.
// Spawn children through Command (fork followed by exec), never fork without exec.
static HELD: Mutex<BTreeMap<(u64, u64), Vec<File>>> = Mutex::new(BTreeMap::new());

/// Independent coordination markers within the application's state directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    /// Excludes concurrent server and offline database/index writers.
    DataDir,
    /// Serializes roots configuration read-modify-write operations. Legacy root commands
    /// take only this lock and publish no database/index changes. Inspection may still
    /// refuse an active writer's journal, so concurrent staging is not guaranteed.
    Roots,
}

impl Marker {
    /// The on-disk name, also used in callers' refusal messages.
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::DataDir => "plainbase.lock",
            Self::Roots => "roots.lock",
        }
    }
}

/// A cross-process advisory lock enforcing one writer per state directory.
/// SQLite's WAL and busy timeout prevent corruption, but cannot stop an offline reindex
/// from publishing an older generation over one the live server just synced.
///
/// The server retains this for its lifetime; offline commands acquire before writing.
/// The marker is separate from SQLite's files and may linger after release: the OS lock,
/// not the marker's presence, excludes contenders. DATA_DIR must use a filesystem that
/// enforces record locks; Docker Desktop host shares do not, and NFS/SMB are unverified.
///
/// Acquire database authority before roots authority and release in reverse order.
/// Locals drop in reverse declaration order; a holder struct must declare roots before
/// database authority. Do not collect locks in a Vec, which drops them front first.
#[derive(Debug)]
pub struct DataDirLock {
    file: Option<File>,
    key: (u64, u64),
    path: PathBuf,
}

#[derive(Debug, thiserror::Error)]
struct LockIoError {
    path: PathBuf,
    source: io::Error,
}

impl fmt::Display for LockIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path.display())?;
        // The JDK's named-path exceptions carry only the path as their message.
        if !matches!(
            self.source.kind(),
            io::ErrorKind::PermissionDenied
                | io::ErrorKind::NotFound
                | io::ErrorKind::AlreadyExists
        ) {
            write!(f, ": {}", self.source)?;
        }
        Ok(())
    }
}

fn lock_io_error(path: &Path, source: io::Error) -> io::Error {
    io::Error::new(
        source.kind(),
        LockIoError {
            path: path.to_owned(),
            source,
        },
    )
}

fn unlock_file(file: &File) -> io::Result<()> {
    fcntl_lock(file, FlockOperation::Unlock).map_err(io::Error::from)
}

impl DataDirLock {
    /// Creates the directory and opens the marker for writing, following symlinks without
    /// truncating, replacing or unlinking it. OpenOptions sets close-on-exec implicitly.
    /// Returns None on contention, including another holder in this process.
    /// Retry deadlines and the meaning of contention belong to the caller.
    ///
    /// Filesystem and locking failures remain I/O errors for the caller's error handler.
    pub fn try_acquire(data_dir: &Path, marker: Marker) -> io::Result<Option<Self>> {
        Self::try_acquire_with(
            data_dir,
            marker,
            |file| fcntl_lock(file, FlockOperation::NonBlockingLockExclusive),
            close_file,
        )
    }

    fn try_acquire_with(
        data_dir: &Path,
        marker: Marker,
        try_lock: impl FnOnce(&File) -> rustix::io::Result<()>,
        close: impl FnOnce(File) -> io::Result<()>,
    ) -> io::Result<Option<Self>> {
        fs::create_dir_all(data_dir).map_err(|error| lock_io_error(data_dir, error))?;
        let path = data_dir.join(marker.file_name());
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|error| lock_io_error(&path, error))?;
        // File::metadata uses fstat: key the opened inode, including a symlink's target,
        // rather than a path observation that can describe a different inode.
        let metadata = file
            .metadata()
            .map_err(|error| lock_io_error(&path, error))?;
        let key = (metadata.dev(), metadata.ino());
        let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(parked) = held.get_mut(&key) {
            parked.push(file);
            // Preserve the historical diagnostic text for operators of mixed fleets.
            tracing::debug!(
                "DATA_DIR lock {} is already held in this JVM",
                path.display()
            );
            return Ok(None);
        }
        match try_lock(&file) {
            Ok(()) => {
                held.insert(key, Vec::new());
                Ok(Some(Self {
                    file: Some(file),
                    key,
                    path,
                }))
            }
            Err(error)
                if error == rustix::io::Errno::AGAIN
                    || error == rustix::io::Errno::ACCESS
                    || error == rustix::io::Errno::WOULDBLOCK =>
            {
                close(file).map_err(|error| lock_io_error(&path, error))?;
                tracing::debug!(
                    "DATA_DIR lock {} is held by another process",
                    path.display()
                );
                Ok(None)
            }
            Err(error) => {
                let _ = close(file);
                Err(lock_io_error(&path, error.into()))
            }
        }
    }

    /// Releases authority and closes all retained descriptors, returning an unlock or close error.
    /// Consuming ownership replaces the JVM's idempotent close guard: shutdown and final
    /// cleanup cannot release the same owner twice, and Drop after release does nothing.
    pub fn release(mut self) -> io::Result<()> {
        self.release_inner(unlock_file, close_file)
    }

    fn release_inner(
        &mut self,
        unlock: impl FnOnce(&File) -> io::Result<()>,
        mut close: impl FnMut(File) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let parked = held.remove(&self.key);
            let unlocked = unlock(&file);
            // Keep the mutex through every close. Otherwise a contender could acquire
            // after unlock and lose its new lock when an old parked descriptor closes.
            let closed = close(file);
            let mut parked_result = Ok(());
            for file in parked.into_iter().flatten() {
                parked_result = parked_result.and(close(file));
            }
            // As in the JVM's finally block, the owner's close error takes precedence over unlock.
            return closed
                .and(unlocked)
                .and(parked_result)
                .map_err(|error| lock_io_error(&self.path, error));
        }
        Ok(())
    }
}

impl Drop for DataDirLock {
    fn drop(&mut self) {
        let _ = self.release_inner(unlock_file, close_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::{FlockOperation, fcntl_lock};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{self, Receiver};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    const MARKERS: [Marker; 2] = [Marker::DataDir, Marker::Roots];
    const CHILD_TEST: &str = "data_dir_lock::tests::data_dir_lock_child";
    const TIMEOUT: Duration = Duration::from_secs(30);

    struct LockChild {
        child: Child,
        lines: Receiver<String>,
        reader: Option<JoinHandle<()>>,
    }

    impl LockChild {
        fn spawn(command: &mut Command) -> Self {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            let stdout = child.stdout.take().unwrap();
            let (sender, lines) = mpsc::channel();
            let reader = thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            });
            Self {
                child,
                lines,
                reader: Some(reader),
            }
        }

        fn outcome(&self) -> String {
            let deadline = Instant::now() + TIMEOUT;
            loop {
                let line = self
                    .lines
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("lock child did not report before the deadline");
                if line.starts_with("HELD")
                    || line.starts_with("REFUSED")
                    || line.starts_with("ACQUIRED")
                {
                    return line;
                }
            }
        }

        fn finish(mut self) {
            drop(self.child.stdin.take());
            let deadline = Instant::now() + TIMEOUT;
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    assert!(status.success(), "lock child failed: {status}");
                    break;
                }
                assert!(Instant::now() < deadline, "lock child failed to exit");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for LockChild {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
        }
    }

    fn rust_child(data: &Path, marker: Marker, mode: &str) -> LockChild {
        LockChild::spawn(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD_TEST, "--nocapture"])
                .env("PLAINBASE_LOCK_CHILD", mode)
                .env("PLAINBASE_LOCK_DATA", data)
                .env("PLAINBASE_LOCK_MARKER", marker.file_name()),
        )
    }

    fn probe(data: &Path, marker: Marker, mode: &str, expected: &str) {
        let child = rust_child(data, marker, mode);
        assert_eq!(child.outcome(), expected, "{marker:?}, {mode}");
        child.finish();
    }

    #[test]
    fn data_dir_lock_child() {
        let Ok(mode) = std::env::var("PLAINBASE_LOCK_CHILD") else {
            return;
        };
        let data = PathBuf::from(std::env::var_os("PLAINBASE_LOCK_DATA").unwrap());
        let name = std::env::var("PLAINBASE_LOCK_MARKER").unwrap();
        let marker = MARKERS
            .into_iter()
            .find(|marker| marker.file_name() == name)
            .unwrap();
        let module;
        let primitive;
        let held = if mode.starts_with("module-") {
            module = DataDirLock::try_acquire(&data, marker).unwrap();
            module.is_some()
        } else {
            assert!(mode.starts_with("fcntl-"));
            primitive = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(data.join(marker.file_name()))
                .unwrap();
            match fcntl_lock(&primitive, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => true,
                Err(error)
                    if error == rustix::io::Errno::AGAIN
                        || error == rustix::io::Errno::ACCESS
                        || error == rustix::io::Errno::WOULDBLOCK =>
                {
                    false
                }
                Err(error) => panic!("independent fcntl probe failed: {error}"),
            }
        };
        println!("{}", if held { "HELD" } else { "REFUSED" });
        io::stdout().flush().unwrap();
        if held && mode.ends_with("-hold") {
            let mut line = String::new();
            io::stdin().read_line(&mut line).unwrap();
        }
    }

    #[test]
    fn close_is_idempotent_and_the_lock_is_genuinely_released_a_re_acquire_still_succeeds() {
        let data = tempfile::tempdir().unwrap();
        let lock = DataDirLock::try_acquire(data.path(), Marker::DataDir)
            .unwrap()
            .unwrap();
        assert!(
            DataDirLock::try_acquire(data.path(), Marker::DataDir)
                .unwrap()
                .is_none()
        );
        // Consuming release makes a second release unrepresentable; Drop after release is a no-op.
        lock.release().unwrap();
        DataDirLock::try_acquire(data.path(), Marker::DataDir)
            .unwrap()
            .unwrap()
            .release()
            .unwrap();
    }

    #[test]
    fn data_dir_lock_same_process_and_symlinked_marker_are_refused_until_release() {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let alias = tempfile::tempdir().unwrap();
            let lock = DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap();
            symlink(
                data.path().join(marker.file_name()),
                alias.path().join(marker.file_name()),
            )
            .unwrap();
            assert!(
                DataDirLock::try_acquire(data.path(), marker)
                    .unwrap()
                    .is_none()
            );
            assert!(
                DataDirLock::try_acquire(alias.path(), marker)
                    .unwrap()
                    .is_none()
            );
            lock.release().unwrap();
            DataDirLock::try_acquire(alias.path(), marker)
                .unwrap()
                .unwrap()
                .release()
                .unwrap();
        }
    }

    #[test]
    fn data_dir_lock_second_acquire_does_not_release_the_first_process_lock() {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let alias = tempfile::tempdir().unwrap();
            let lock = DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap();
            symlink(
                data.path().join(marker.file_name()),
                alias.path().join(marker.file_name()),
            )
            .unwrap();
            assert!(
                DataDirLock::try_acquire(data.path(), marker)
                    .unwrap()
                    .is_none()
            );
            assert!(
                DataDirLock::try_acquire(alias.path(), marker)
                    .unwrap()
                    .is_none()
            );
            probe(data.path(), marker, "fcntl-probe", "REFUSED");
            lock.release().unwrap();
            probe(data.path(), marker, "fcntl-probe", "HELD");
        }
    }

    fn assert_cross_process_exclusion(peer: &str) {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let lock = DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap();
            probe(data.path(), marker, &format!("{peer}-probe"), "REFUSED");
            lock.release().unwrap();
            let child = rust_child(data.path(), marker, &format!("{peer}-hold"));
            assert_eq!(child.outcome(), "HELD");
            assert!(
                DataDirLock::try_acquire(data.path(), marker)
                    .unwrap()
                    .is_none()
            );
            child.finish();
            let lock = DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap();
            drop(lock);
            probe(data.path(), marker, &format!("{peer}-probe"), "HELD");
        }
    }

    #[test]
    fn data_dir_lock_rust_processes_exclude_each_other_in_both_directions() {
        assert_cross_process_exclusion("module");
    }

    #[test]
    fn data_dir_lock_independent_fcntl_excludes_in_both_directions() {
        assert_cross_process_exclusion("fcntl");
    }

    #[test]
    fn data_dir_lock_preserves_existing_marker_bytes_and_inode_and_creates_parents() {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let nested = data.path().join("absent").join("state");
            let lock = DataDirLock::try_acquire(&nested, marker).unwrap().unwrap();
            let path = nested.join(marker.file_name());
            let metadata = fs::metadata(&path).unwrap();
            assert_eq!(metadata.len(), 0);
            lock.release().unwrap();
            let bytes = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/lock/marker-content.txt"
            ));
            fs::write(&path, bytes).unwrap();
            let lock = DataDirLock::try_acquire(&nested, marker).unwrap().unwrap();
            assert!(DataDirLock::try_acquire(&nested, marker).unwrap().is_none());
            lock.release().unwrap();
            assert_eq!(fs::metadata(&path).unwrap().ino(), metadata.ino());
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn data_dir_lock_wrapped_syscall_errors_keep_marker_path_kind_and_cause() {
        let rows: Vec<_> = include_str!("../tests/fixtures/lock/wrapped-errors.tsv")
            .lines()
            .collect();
        assert_eq!(rows.len(), 6);
        assert_eq!(MARKERS.len(), 2);
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let path = data.path().join(marker.file_name());
            for row in &rows {
                let (operation, errno) = row.split_once('\t').unwrap();
                let errno = errno.parse().unwrap();
                let source = io::Error::from_raw_os_error(errno);
                let expected = if matches!(operation, "permission" | "missing" | "exists") {
                    path.display().to_string()
                } else {
                    format!("{}: {source}", path.display())
                };
                let kind = source.kind();
                let error = lock_io_error(&path, source);
                assert_eq!(error.to_string(), expected, "{operation}");
                assert_eq!(error.kind(), kind, "{operation}");
                let cause = error
                    .get_ref()
                    .unwrap()
                    .downcast_ref::<LockIoError>()
                    .unwrap();
                assert_eq!(cause.source.raw_os_error(), Some(errno), "{operation}");
            }
        }
    }

    #[test]
    fn data_dir_lock_io_failures_are_errors_rather_than_contention() {
        let cases: Vec<_> = include_str!("../tests/fixtures/lock/errors.tsv")
            .lines()
            .collect();
        assert_eq!(cases.len(), 2);
        assert_eq!(MARKERS.len(), 2);
        for marker in MARKERS {
            for row in &cases {
                let (case, relative) = row.split_once('\t').unwrap();
                let data = tempfile::tempdir().unwrap();
                let directory = if case == "directory" {
                    fs::write(data.path().join("file"), "").unwrap();
                    data.path().join(relative)
                } else {
                    fs::create_dir(data.path().join(marker.file_name())).unwrap();
                    data.path().to_owned()
                };
                let expected = if case == "directory" {
                    directory.clone()
                } else {
                    directory.join(marker.file_name())
                };
                let error = DataDirLock::try_acquire(&directory, marker).unwrap_err();
                assert!(
                    error
                        .to_string()
                        .starts_with(&format!("{}: ", expected.display())),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn data_dir_lock_concurrent_duplicate_opens_remain_parked_until_owner_drops() {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let lock = DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap();
            thread::scope(|scope| {
                for _ in 0..16 {
                    let data = data.path();
                    scope.spawn(move || {
                        assert!(DataDirLock::try_acquire(data, marker).unwrap().is_none());
                    });
                }
            });
            probe(data.path(), marker, "fcntl-probe", "REFUSED");
            drop(lock);
            probe(data.path(), marker, "fcntl-probe", "HELD");
        }
    }

    #[test]
    fn data_dir_lock_distinct_markers_are_independent_and_nested_owners_release_roots_first() {
        let data = tempfile::tempdir().unwrap();
        let database = DataDirLock::try_acquire(data.path(), Marker::DataDir)
            .unwrap()
            .unwrap();
        {
            let _roots = DataDirLock::try_acquire(data.path(), Marker::Roots)
                .unwrap()
                .unwrap();
            probe(data.path(), Marker::DataDir, "fcntl-probe", "REFUSED");
            probe(data.path(), Marker::Roots, "fcntl-probe", "REFUSED");
        }
        probe(data.path(), Marker::Roots, "fcntl-probe", "HELD");
        probe(data.path(), Marker::DataDir, "fcntl-probe", "REFUSED");
        database.release().unwrap();
        probe(data.path(), Marker::DataDir, "fcntl-probe", "HELD");
    }

    #[test]
    #[ignore = "needs a JDK: set PLAINBASE_TEST_JAVA, run with: cargo test -p plainbase-fs data_dir_lock -- --ignored"]
    fn data_dir_lock_jdk_file_channel_excludes_in_both_directions() {
        let java = std::env::var_os("PLAINBASE_TEST_JAVA")
            .expect("set PLAINBASE_TEST_JAVA to a JDK java executable");
        let fixture = tempfile::tempdir().unwrap();
        let source = fixture.path().join("LockProbe.java");
        fs::write(
            &source,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/lock/LockProbe.java"
            )),
        )
        .unwrap();
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let path = data.path().join(marker.file_name());
            let lock = DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap();
            let child = LockChild::spawn(Command::new(&java).arg(&source).arg("try").arg(&path));
            assert!(child.outcome().starts_with("REFUSED jvm"));
            child.finish();
            lock.release().unwrap();
            let child = LockChild::spawn(Command::new(&java).arg(&source).arg("hold").arg(&path));
            assert!(child.outcome().starts_with("HELD jvm"));
            assert!(
                DataDirLock::try_acquire(data.path(), marker)
                    .unwrap()
                    .is_none()
            );
            child.finish();
            DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap()
                .release()
                .unwrap();
            let child = LockChild::spawn(Command::new(&java).arg(&source).arg("try").arg(&path));
            assert!(child.outcome().starts_with("ACQUIRED jvm"));
            child.finish();
        }
    }

    // Production code only: tests and comments may name the files, but no other module may build a lock path.
    fn marker_sources(directory: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                if path.file_name().is_some_and(|name| name != "tests") {
                    marker_sources(&path, found);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let source = fs::read_to_string(&path).unwrap();
                let names_a_marker = source
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .any(|line| {
                        MARKERS
                            .into_iter()
                            .any(|marker| line.contains(marker.file_name()))
                    });
                if names_a_marker {
                    found.push(path);
                }
            }
        }
    }

    #[test]
    fn data_dir_lock_markers_keep_their_on_disk_names() {
        // Existing data directories hold these files, so a rename would orphan the lock a running server holds.
        assert_eq!(Marker::DataDir.file_name(), "plainbase.lock");
        assert_eq!(Marker::Roots.file_name(), "roots.lock");
    }

    #[test]
    fn data_dir_lock_marker_names_only_occur_in_the_lock_module_with_positive_control() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut found = Vec::new();
        marker_sources(crates, &mut found);
        assert_eq!(
            found,
            vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src/data_dir_lock.rs")]
        );
    }

    fn assert_lock_errno(error: io::Error, path: &Path, errno: rustix::io::Errno) {
        let expected = io::Error::from(errno);
        assert_eq!(error.kind(), expected.kind());
        assert_eq!(error.to_string(), format!("{}: {expected}", path.display()));
        let cause = error
            .get_ref()
            .unwrap()
            .downcast_ref::<LockIoError>()
            .unwrap();
        assert_eq!(cause.source.raw_os_error(), expected.raw_os_error());
    }

    #[test]
    fn data_dir_lock_contention_close_failure_is_reported() {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let path = data.path().join(marker.file_name());
            fs::write(&path, b"marker").unwrap();
            let inode = fs::metadata(&path).unwrap().ino();
            let child = rust_child(data.path(), marker, "fcntl-hold");
            assert_eq!(child.outcome(), "HELD");

            let error = DataDirLock::try_acquire_with(
                data.path(),
                marker,
                |file| fcntl_lock(file, FlockOperation::NonBlockingLockExclusive),
                |file| {
                    close_file(file)?;
                    Err(rustix::io::Errno::IO.into())
                },
            )
            .unwrap_err();

            assert_lock_errno(error, &path, rustix::io::Errno::IO);
            probe(data.path(), marker, "fcntl-probe", "REFUSED");
            child.finish();
            assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
            assert_eq!(fs::read(&path).unwrap(), b"marker");
        }
    }

    #[test]
    fn data_dir_lock_acquisition_error_wins_over_close_failure() {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let path = data.path().join(marker.file_name());
            let mut close_attempted = false;

            let error = DataDirLock::try_acquire_with(
                data.path(),
                marker,
                |_| Err(rustix::io::Errno::NOLCK),
                |file| {
                    close_attempted = true;
                    close_file(file)?;
                    Err(rustix::io::Errno::IO.into())
                },
            )
            .unwrap_err();

            assert_lock_errno(error, &path, rustix::io::Errno::NOLCK);
            assert!(close_attempted, "failed acquisition skipped checked close");
            assert_eq!(fs::read(&path).unwrap(), b"");
            probe(data.path(), marker, "fcntl-probe", "HELD");
        }
    }

    #[test]
    fn data_dir_lock_release_reports_close_failure_and_closes_all_parked_descriptors() {
        use std::os::fd::AsRawFd;
        use std::sync::TryLockError;

        for marker in MARKERS {
            for fail_owner in [true, false] {
                let data = tempfile::tempdir().unwrap();
                let path = data.path().join(marker.file_name());
                fs::write(&path, b"marker").unwrap();
                let inode = fs::metadata(&path).unwrap().ino();
                let mut lock = DataDirLock::try_acquire(data.path(), marker)
                    .unwrap()
                    .unwrap();
                for _ in 0..2 {
                    assert!(
                        DataDirLock::try_acquire_with(
                            data.path(),
                            marker,
                            |_| panic!("same-process contention tried to take the OS lock"),
                            |_| panic!("same-process contention closed a parked descriptor"),
                        )
                        .unwrap()
                        .is_none()
                    );
                }
                probe(data.path(), marker, "fcntl-probe", "REFUSED");

                let owner_fd = lock.file.as_ref().unwrap().as_raw_fd();
                let parked_fds: Vec<_> = HELD.lock().unwrap()[&lock.key]
                    .iter()
                    .map(AsRawFd::as_raw_fd)
                    .collect();
                assert_eq!(parked_fds.len(), 2);
                let mut closed = Vec::new();
                let error = lock
                    .release_inner(unlock_file, |file| {
                        assert!(matches!(HELD.try_lock(), Err(TryLockError::WouldBlock)));
                        let fd = file.as_raw_fd();
                        close_file(file)?;
                        closed.push(fd);
                        if fd == owner_fd && fail_owner {
                            Err(rustix::io::Errno::IO.into())
                        } else if fd == parked_fds[0] {
                            Err(rustix::io::Errno::NOSPC.into())
                        } else {
                            Ok(())
                        }
                    })
                    .unwrap_err();

                let expected = if fail_owner {
                    rustix::io::Errno::IO
                } else {
                    rustix::io::Errno::NOSPC
                };
                assert_lock_errno(error, &path, expected);
                assert_eq!(closed, [owner_fd, parked_fds[0], parked_fds[1]]);
                drop(lock);
                assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
                assert_eq!(fs::read(&path).unwrap(), b"marker");
                probe(data.path(), marker, "fcntl-probe", "HELD");
                DataDirLock::try_acquire(data.path(), marker)
                    .unwrap()
                    .unwrap()
                    .release()
                    .unwrap();
            }
        }
    }

    #[test]
    fn data_dir_lock_owner_close_error_wins_over_unlock_error() {
        for marker in MARKERS {
            let data = tempfile::tempdir().unwrap();
            let path = data.path().join(marker.file_name());
            let mut lock = DataDirLock::try_acquire(data.path(), marker)
                .unwrap()
                .unwrap();

            let error = lock
                .release_inner(
                    |file| {
                        unlock_file(file)?;
                        Err(rustix::io::Errno::NOLCK.into())
                    },
                    |file| {
                        close_file(file)?;
                        Err(rustix::io::Errno::IO.into())
                    },
                )
                .unwrap_err();

            assert_lock_errno(error, &path, rustix::io::Errno::IO);
        }
    }
}
