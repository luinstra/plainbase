//! Port of `server/src/main/kotlin/com/plainbase/frameworks/discussion/DiscussionDb.kt`.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError, TryLockError};

use plainbase_domain::discussion::DiscussionPersistenceFailure;
use plainbase_domain::repository::StoreError;
use rusqlite::Connection;

// Both derived databases use the same injectable connection lifecycle and ordered cleanup errors.
use crate::search::transaction;
pub use crate::search::{
    SearchDbCleanupFailure as DiscussionDbCleanupFailure,
    SearchDbConnection as DiscussionDbConnection,
};
use crate::sqldelight::rows::{store_error, xerial_required_text, xerial_text};

thread_local! {
    static WRITING: RefCell<Vec<*const DiscussionDb>> = const { RefCell::new(Vec::new()) };
}

/// One serialized writer and four readers over rebuildable discussion state.
/// Discussion files remain authoritative; a schema mismatch recreates these tables atomically.
pub struct DiscussionDb {
    writer: Mutex<Option<AcquiredConnection>>,
    readers: Mutex<ReaderPool>,
    reader_returned: Condvar,
}

impl std::fmt::Debug for DiscussionDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscussionDb").finish_non_exhaustive()
    }
}

struct ReaderPool {
    connections: VecDeque<AcquiredConnection>,
    borrowers: HashMap<std::thread::ThreadId, usize>,
    closed: bool,
}

impl DiscussionDb {
    pub const SCHEMA_VERSION: i32 = 2;
    pub const READER_POOL_SIZE: usize = 4;
    pub const BUSY_TIMEOUT_MS: u64 = 5_000;

    pub fn new(path: &Path) -> Result<Self, StoreError> {
        Self::with_connection_opener(path, |path| {
            Connection::open(path)
                .map(|c| Box::new(c) as Box<dyn DiscussionDbConnection>)
                .map_err(|e| Arc::new(store_error(e)))
        })
    }

    /// Injects acquisition, setup and cleanup failures without replacing SQLite access.
    pub fn with_connection_opener(
        path: &Path,
        mut opener: impl FnMut(&Path) -> Result<Box<dyn DiscussionDbConnection>, Arc<StoreError>>,
    ) -> Result<Self, StoreError> {
        // Native paths retain filesystem names; an empty parent denotes the current directory.
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(store_error)?;
        }
        let mut acquired = VecDeque::new();
        let construction = (|| {
            acquired.push_back(open_connection(path, &mut opener)?);
            ensure_schema(acquired[0].get())?;
            for _ in 0..Self::READER_POOL_SIZE {
                acquired.push_back(open_connection(path, &mut opener)?);
            }
            Ok::<_, DiscussionDbCleanupFailure>(())
        })();
        if let Err(mut failure) = construction {
            // Preserve the construction failure and close earlier acquisitions in acquisition order.
            for connection in acquired {
                if let Err(cleanup) = connection.close() {
                    log_cleanup(
                        &cleanup,
                        "closing a partially constructed discussions.db connection failed",
                    );
                    suppress(&mut failure, cleanup);
                }
            }
            return Err(store_error(failure));
        }
        for connection in &mut acquired {
            connection.constructed = true;
        }
        Ok(Self {
            writer: Mutex::new(acquired.pop_front()),
            readers: Mutex::new(ReaderPool {
                connections: acquired,
                borrowers: HashMap::new(),
                closed: false,
            }),
            reader_returned: Condvar::new(),
        })
    }

    /// Observes ownership without exposing the connection or permitting recursive locking.
    #[must_use]
    pub fn is_write_locked_by_current_thread(&self) -> bool {
        WRITING.with(|writing| writing.borrow().contains(&(self as *const Self)))
    }

    /// Runs a block under the writer lock, without implicitly opening a transaction.
    /// SQL errors must be mapped with `DiscussionPersistenceFailure::new` in the block;
    /// its other errors pass through unchanged to the caller's catch boundary.
    pub fn writing<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        self.check_writer_entry()?;
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let connection = writer.as_ref().ok_or_else(closed_connection)?;
        let _guard = WritingGuard::new(self);
        block(connection.get().connection())
    }

    /// Returns `None` without calling the block while another writer owns the lock.
    pub fn try_writing<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        self.check_writer_entry()?;
        let writer = match self.writer.try_lock() {
            Ok(writer) => writer,
            Err(TryLockError::Poisoned(poison)) => poison.into_inner(),
            Err(TryLockError::WouldBlock) => return Ok(None),
        };
        let connection = writer.as_ref().ok_or_else(closed_connection)?;
        let _guard = WritingGuard::new(self);
        block(connection.get().connection()).map(Some)
    }

    fn check_writer_entry(&self) -> Result<(), DiscussionPersistenceFailure> {
        // No caller recursively acquires the JVM server's fair, reentrant lock. Rust mutexes are
        // not fair or reentrant; refuse recursive connection access instead of deadlocking.
        if self.is_write_locked_by_current_thread() {
            return Err(connection_misuse(
                "same-thread discussion database writer re-entry",
            ));
        }
        Ok(())
    }

    /// Borrows a reader, waiting while all four are in use. Shutdown refuses new loans.
    pub fn read<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if readers.closed {
                return Err(closed_connection().into());
            }
            if let Some(connection) = readers.connections.pop_front() {
                *readers
                    .borrowers
                    .entry(std::thread::current().id())
                    .or_default() += 1;
                drop(readers);
                let loan = ReaderLoan {
                    db: self,
                    connection: Some(connection),
                };
                // The loan is built with Some just above, and only Drop removes it, after this borrow ends.
                return block(
                    loan.connection
                        .as_ref()
                        .expect("live reader loan")
                        .get()
                        .connection(),
                );
            }
            // Nothing in the Rust server interrupts threads; waiting has no interruption arm.
            readers = self
                .reader_returned
                .wait(readers)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Joins every borrowed reader, then closes the writer. Later close failures are suppressed.
    pub fn close(&self) -> Result<(), StoreError> {
        if self.is_write_locked_by_current_thread() {
            return Err(store_error(connection_misuse(
                "cannot close discussion database inside a write",
            )));
        }
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        if readers.borrowers.contains_key(&std::thread::current().id()) {
            return Err(store_error(connection_misuse(
                "cannot close discussion database inside a read",
            )));
        }
        if readers.closed {
            return Err(store_error(closed_connection()));
        }
        readers.closed = true;
        self.reader_returned.notify_all();
        drop(readers);
        let mut primary = None;
        for _ in 0..Self::READER_POOL_SIZE {
            let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
            let connection = loop {
                if let Some(connection) = readers.connections.pop_front() {
                    break connection;
                }
                readers = self
                    .reader_returned
                    .wait(readers)
                    .unwrap_or_else(PoisonError::into_inner);
            };
            drop(readers);
            collect_close_failure(&mut primary, connection.close());
        }
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(writer) = writer.take() {
            collect_close_failure(&mut primary, writer.close());
        }
        primary.map_or(Ok(()), |failure| Err(store_error(failure)))
    }
}

struct WritingGuard<'a>(&'a DiscussionDb);

impl<'a> WritingGuard<'a> {
    fn new(db: &'a DiscussionDb) -> Self {
        WRITING.with(|writing| writing.borrow_mut().push(db));
        Self(db)
    }
}

impl Drop for WritingGuard<'_> {
    fn drop(&mut self) {
        WRITING.with(|writing| writing.borrow_mut().retain(|db| !std::ptr::eq(*db, self.0)));
    }
}

struct ReaderLoan<'a> {
    db: &'a DiscussionDb,
    connection: Option<AcquiredConnection>,
}

impl Drop for ReaderLoan<'_> {
    fn drop(&mut self) {
        // Return the loan on errors and unwinding too, so close can always join it.
        let mut readers = self
            .db
            .readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(connection) = self.connection.take() {
            readers.connections.push_back(connection);
        }
        let thread = std::thread::current().id();
        if let Some(count) = readers.borrowers.get_mut(&thread) {
            *count -= 1;
            if *count == 0 {
                readers.borrowers.remove(&thread);
            }
        }
        self.db.reader_returned.notify_all();
    }
}

struct AcquiredConnection {
    connection: Option<Box<dyn DiscussionDbConnection>>,
    constructed: bool,
}

impl AcquiredConnection {
    fn get(&self) -> &dyn DiscussionDbConnection {
        // Only consuming close and Drop remove the handle, so a borrowed owner always has one.
        self.connection.as_deref().expect("live connection owner")
    }

    fn close(mut self) -> Result<(), Arc<StoreError>> {
        // The private owner starts with a handle and can only be closed by consuming it.
        self.connection
            .take()
            .expect("live connection owner")
            .close()
    }
}

impl Drop for AcquiredConnection {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            // A cleanup failure must never replace an unwind or make Drop panic.
            match catch_unwind(AssertUnwindSafe(|| connection.close())) {
                Ok(Err(failure)) => log_cleanup(
                    &failure,
                    if self.constructed {
                        "closing an unclosed discussions.db connection failed"
                    } else {
                        "closing a partially constructed discussions.db connection failed"
                    },
                ),
                Err(_) => {
                    tracing::warn!("closing a discussions.db connection panicked during drop")
                }
                Ok(Ok(())) => {}
            }
        }
    }
}

fn cleanup_failure(primary: Arc<StoreError>) -> DiscussionDbCleanupFailure {
    DiscussionDbCleanupFailure {
        primary,
        suppressed: Vec::new(),
    }
}

fn suppress(primary: &mut DiscussionDbCleanupFailure, failure: Arc<StoreError>) {
    // The JVM server does not suppress a throwable onto itself.
    if !Arc::ptr_eq(&primary.primary, &failure) {
        primary.suppressed.push(failure);
    }
}

fn collect_close_failure(
    primary: &mut Option<DiscussionDbCleanupFailure>,
    result: Result<(), Arc<StoreError>>,
) {
    if let Err(failure) = result {
        match primary {
            Some(primary) => suppress(primary, failure),
            None => *primary = Some(cleanup_failure(failure)),
        }
    }
}

fn log_cleanup(failure: &StoreError, message: &str) {
    let mut chain = failure.to_string();
    let mut source = failure.source();
    while let Some(failure) = source {
        chain.push_str(": ");
        chain.push_str(&failure.to_string());
        source = failure.source();
    }
    tracing::warn!(error = %chain, "{message}");
}

fn connection_misuse(message: &str) -> DiscussionPersistenceFailure {
    // Recursive or closed access is SQLite API misuse, distinct from lock contention.
    DiscussionPersistenceFailure::new(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISUSE),
        Some(message.into()),
    ))
}

fn closed_connection() -> DiscussionPersistenceFailure {
    connection_misuse("Connection is closed")
}

fn open_connection(
    path: &Path,
    opener: &mut impl FnMut(&Path) -> Result<Box<dyn DiscussionDbConnection>, Arc<StoreError>>,
) -> Result<AcquiredConnection, DiscussionDbCleanupFailure> {
    let connection = AcquiredConnection {
        connection: Some(opener(path).map_err(cleanup_failure)?),
        constructed: false,
    };
    let setup = (|| {
        connection.get().execute("PRAGMA journal_mode=WAL")?;
        connection.get().execute(&format!(
            "PRAGMA busy_timeout={}",
            DiscussionDb::BUSY_TIMEOUT_MS
        ))?;
        // Bundled SQLite enables foreign keys by default; the JVM driver leaves them disabled.
        connection.get().execute("PRAGMA foreign_keys=OFF")
    })();
    if let Err(primary) = setup {
        let mut failure = cleanup_failure(primary);
        if let Err(cleanup) = connection.close() {
            log_cleanup(
                &cleanup,
                "closing a failed discussions.db connection setup failed",
            );
            suppress(&mut failure, cleanup);
        }
        return Err(failure);
    }
    Ok(connection)
}

fn ensure_schema(
    connection: &dyn DiscussionDbConnection,
) -> Result<(), DiscussionDbCleanupFailure> {
    let c = connection.connection();
    let has_meta = c
        .prepare_cached("SELECT 1 FROM sqlite_master WHERE type='table' AND name='discussion_meta'")
        .and_then(|mut s| s.exists([]))
        .map_err(store_error)?;
    let recorded = if has_meta {
        let mut s = c
            .prepare_cached("SELECT value FROM discussion_meta WHERE key='schema_version'")
            .map_err(store_error)?;
        let mut rows = s.query([]).map_err(store_error)?;
        match rows.next().map_err(store_error)? {
            Some(row) => xerial_text(c, row, "value")?,
            None => None,
        }
    } else {
        None
    };
    if recorded.as_deref() == Some(&DiscussionDb::SCHEMA_VERSION.to_string()) {
        return Ok(());
    }
    if let Some(recorded) = recorded {
        tracing::info!(
            "discussions.db schema version {recorded} differs from {}; rebuilding derived rows",
            DiscussionDb::SCHEMA_VERSION
        );
    }
    transaction(c, || {
        // Preserve SQLite's discovery order; there is no sorting in the JVM server.
        let mut s = c
            .prepare_cached(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )
            .map_err(store_error)?;
        let mut rows = s.query([]).map_err(store_error)?;
        let mut tables = Vec::new();
        while let Some(row) = rows.next().map_err(store_error)? {
            tables.push(xerial_required_text(c, row, "name")?);
        }
        drop(rows);
        drop(s);
        for table in tables {
            connection
                .execute(&format!("DROP TABLE \"{}\"", table.replace('"', "\"\"")))
                .map_err(cleanup_failure)?;
        }
        create_schema(connection)
    })
}

fn create_schema(
    connection: &dyn DiscussionDbConnection,
) -> Result<(), DiscussionDbCleanupFailure> {
    for sql in [
        "CREATE TABLE discussion_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        "CREATE TABLE discussion(
          root TEXT NOT NULL, id TEXT NOT NULL, state TEXT NOT NULL, reason TEXT, stamp TEXT,
          page_id TEXT, page_path TEXT, status TEXT, anchor_kind TEXT, anchor_hash TEXT, starter_key TEXT,
          starter_kind TEXT, starter_label TEXT, quote_preview TEXT,
          created INTEGER, updated INTEGER, comment_count INTEGER NOT NULL, PRIMARY KEY(root, id)
        )",
        "CREATE INDEX discussion_by_page ON discussion(root, page_id, id)",
        "CREATE INDEX discussion_by_path ON discussion(root, page_path, id)",
        "CREATE TABLE discussion_entry(
          root TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL, sha256 TEXT NOT NULL,
          version TEXT NOT NULL, author_key TEXT NOT NULL, PRIMARY KEY(root, id, name)
        )",
        "CREATE TABLE anchor_match(
          root TEXT NOT NULL, id TEXT NOT NULL, anchor_hash TEXT NOT NULL, page_hash TEXT NOT NULL,
          match TEXT NOT NULL, placement TEXT, PRIMARY KEY(root, id)
        )",
    ] {
        connection.execute(sql).map_err(cleanup_failure)?;
    }
    connection
        .execute(&format!(
            "INSERT INTO discussion_meta(key, value) VALUES ('schema_version', '{}')",
            DiscussionDb::SCHEMA_VERSION
        ))
        .map_err(cleanup_failure)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    const LEGACY: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/discussion-db/legacy.sql"
    ));
    const METADATA: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/discussion-db/metadata.tsv"
    ));
    const WAIT: Duration = Duration::from_secs(5);
    const BLOCKED: Duration = Duration::from_millis(100);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let directory =
                std::env::temp_dir().join(format!("pb-discussion-db-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn path(&self) -> PathBuf {
            self.0.join("nested/discussions.db")
        }

        fn seed(&self) -> Connection {
            std::fs::create_dir_all(self.path().parent().unwrap()).unwrap();
            let c = Connection::open(self.path()).unwrap();
            c.execute_batch(LEGACY).unwrap();
            c
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // Releasing on unwind keeps a failed assertion from stranding a worker.
    struct Release(mpsc::Sender<()>);

    impl Drop for Release {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[derive(Debug)]
    struct Tracked {
        connection: Connection,
        id: usize,
        closed: Arc<Mutex<Vec<usize>>>,
        notice: Option<mpsc::Sender<usize>>,
        fail_setup: Option<Arc<StoreError>>,
        fail_close: Option<Arc<StoreError>>,
        fail_schema: bool,
    }

    impl DiscussionDbConnection for Tracked {
        fn connection(&self) -> &Connection {
            &self.connection
        }

        fn execute(&self, sql: &str) -> Result<(), Arc<StoreError>> {
            if sql == "PRAGMA busy_timeout=5000"
                && let Some(failure) = &self.fail_setup
            {
                return Err(failure.clone());
            }
            if self.fail_schema && sql.starts_with("CREATE TABLE discussion_entry") {
                return Err(Arc::new(StoreError::new("schema creation failed")));
            }
            self.connection
                .execute_batch(sql)
                .map_err(|e| Arc::new(store_error(e)))
        }

        fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
            self.closed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(self.id);
            if let Some(notice) = &self.notice {
                let _ = notice.send(self.id);
            }
            let result = self
                .connection
                .close()
                .map_err(|(_, e)| Arc::new(store_error(e)));
            result?;
            self.fail_close.map_or(Ok(()), Err)
        }
    }

    fn tracked(path: &Path, id: usize, closed: &Arc<Mutex<Vec<usize>>>) -> Tracked {
        Tracked {
            connection: Connection::open(path).unwrap(),
            id,
            closed: closed.clone(),
            notice: None,
            fail_setup: None,
            fail_close: None,
            fail_schema: false,
        }
    }

    fn scalar(c: &Connection, sql: &str) -> i64 {
        c.prepare_cached(sql)
            .unwrap()
            .query_row([], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn creates_the_schema_and_configures_every_connection() {
        let fixture = Fixture::new();
        let db = DiscussionDb::new(&fixture.path()).unwrap();
        db.writing(|c| {
            assert_eq!(scalar(c, "PRAGMA busy_timeout"), 5000);
            assert_eq!(scalar(c, "PRAGMA foreign_keys"), 0);
            Ok::<_, DiscussionPersistenceFailure>(())
        })
        .unwrap();
        thread::scope(|scope| {
            let (entered, entries) = mpsc::channel();
            let mut releases = Vec::new();
            for _ in 0..DiscussionDb::READER_POOL_SIZE {
                let (release, wait) = mpsc::channel();
                releases.push(Release(release));
                let entered = entered.clone();
                let db = &db;
                scope.spawn(move || db.read(|c| {
                    assert_eq!(scalar(c, "PRAGMA busy_timeout"), 5000);
                    assert_eq!(scalar(c, "PRAGMA foreign_keys"), 0);
                    let journal: String = c.prepare_cached("PRAGMA journal_mode").unwrap().query_row([], |r| r.get(0)).unwrap();
                    assert_eq!(journal, "wal");
                    assert_eq!(scalar(c, "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('discussion_meta', 'discussion', 'discussion_entry', 'anchor_match')"), 4);
                    assert_eq!(scalar(c, "SELECT count(*) FROM sqlite_master WHERE type='index' AND name IN ('discussion_by_page', 'discussion_by_path')"), 2);
                    entered.send(c as *const Connection as usize).unwrap();
                    wait.recv_timeout(WAIT).unwrap();
                    Ok::<_, DiscussionPersistenceFailure>(())
                }).unwrap());
            }
            let mut addresses = Vec::new();
            for _ in 0..DiscussionDb::READER_POOL_SIZE {
                addresses.push(entries.recv_timeout(WAIT).unwrap());
            }
            addresses.sort_unstable();
            addresses.dedup();
            assert_eq!(addresses.len(), 4);
            drop(releases);
        });
        db.close().unwrap();
    }

    #[test]
    fn metadata_storage_classes_use_jdbc_text_coercion() {
        let cases: Vec<_> = METADATA.lines().collect();
        assert_eq!(cases.len(), 6);
        for case in cases {
            let fields: Vec<_> = case.split('\t').collect();
            assert_eq!(fields.len(), 3);
            let fixture = Fixture::new();
            let c = fixture.seed();
            if fields[1] == "NULL" {
                c.execute_batch("DELETE FROM discussion_meta").unwrap();
            } else {
                // Remove affinity to exercise INTEGER and BLOB metadata, as JDBC accepts both.
                c.execute_batch(
                    "DROP TABLE discussion_meta; CREATE TABLE discussion_meta(key, value)",
                )
                .unwrap();
                c.execute_batch(&format!(
                    "INSERT INTO discussion_meta VALUES ('schema_version', {})",
                    fields[1]
                ))
                .unwrap();
            }
            let db = DiscussionDb::new(&fixture.path()).unwrap();
            assert_eq!(
                scalar(
                    &c,
                    "SELECT count(*) FROM sqlite_master WHERE name='old\"table'"
                ),
                i64::from(fields[2] == "true"),
                "{}",
                fields[0]
            );
            db.close().unwrap();
        }
    }

    #[test]
    fn a_failed_schema_rebuild_rolls_back_drops_and_closes_the_writer() {
        let fixture = Fixture::new();
        let c = fixture.seed();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let failure = DiscussionDb::with_connection_opener(&fixture.path(), |path| {
            let mut connection = tracked(path, 0, &closed);
            connection.fail_schema = true;
            Ok(Box::new(connection))
        })
        .unwrap_err();
        assert_eq!(failure.to_string(), "schema creation failed");
        assert_eq!(scalar(&c, "SELECT count(*) FROM \"old\"\"table\""), 1);
        assert_eq!(*closed.lock().unwrap(), vec![0]);
    }

    #[test]
    fn malformed_metadata_fails_instead_of_rebuilding() {
        let fixture = Fixture::new();
        let c = fixture.seed();
        c.execute_batch("ALTER TABLE discussion_meta RENAME COLUMN value TO wrong")
            .unwrap();
        assert!(DiscussionDb::new(&fixture.path()).is_err());
        assert_eq!(scalar(&c, "SELECT count(*) FROM \"old\"\"table\""), 1);
    }

    #[test]
    fn acquisition_failure_closes_every_earlier_connection_in_order() {
        for fail_at in 0..=DiscussionDb::READER_POOL_SIZE {
            let fixture = Fixture::new();
            let closed = Arc::new(Mutex::new(Vec::new()));
            let mut next = 0;
            let primary = Arc::new(StoreError::caused_by(
                "database open denied",
                std::io::Error::other("database open denied"),
            ));
            let failure = DiscussionDb::with_connection_opener(&fixture.path(), |path| {
                let id = next;
                next += 1;
                if id == fail_at {
                    return Err(primary.clone());
                }
                Ok(Box::new(tracked(path, id, &closed)))
            })
            .unwrap_err();
            let failure = failure
                .source()
                .unwrap()
                .downcast_ref::<DiscussionDbCleanupFailure>()
                .unwrap();
            assert!(Arc::ptr_eq(&failure.primary, &primary));
            assert_eq!(*closed.lock().unwrap(), (0..fail_at).collect::<Vec<_>>());
        }
    }

    #[test]
    fn setup_failure_closes_itself_then_earlier_connections_and_keeps_cleanup_failures() {
        let fixture = Fixture::new();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let primary = Arc::new(StoreError::new("setup failed"));
        let cleanup: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-db/close-failures.tsv"
        ))
        .lines()
        .map(|message| Arc::new(StoreError::new(message)))
        .collect();
        assert_eq!(cleanup.len(), 3);
        let mut next = 0;
        let failure = DiscussionDb::with_connection_opener(&fixture.path(), |path| {
            let id = next;
            next += 1;
            let mut c = tracked(path, id, &closed);
            if id == 2 {
                c.fail_setup = Some(primary.clone());
            }
            c.fail_close = Some(cleanup[id].clone());
            Ok(Box::new(c))
        })
        .unwrap_err();
        let failure = failure
            .source()
            .unwrap()
            .downcast_ref::<DiscussionDbCleanupFailure>()
            .unwrap();
        assert!(Arc::ptr_eq(&failure.primary, &primary));
        assert_eq!(failure.suppressed.len(), 3);
        for (actual, id) in failure.suppressed.iter().zip([2, 0, 1]) {
            assert_eq!(actual.to_string(), cleanup[id].to_string());
            assert!(Arc::ptr_eq(actual, &cleanup[id]));
        }
        assert_eq!(*closed.lock().unwrap(), vec![2, 0, 1]);
    }

    #[test]
    fn drop_backstop_distinguishes_partial_construction_from_an_unclosed_database() {
        use crate::test_support::Warnings;
        let cases: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-db/drop-messages.tsv"
        ))
        .lines()
        .map(|line| line.split_once('\t').unwrap())
        .collect();
        assert_eq!(cases.len(), 2);
        for (case, message) in cases {
            let fixture = Fixture::new();
            let closed = Arc::new(Mutex::new(Vec::new()));
            let warnings = Warnings::default();
            let _interest_guard = tracing::Dispatch::new(warnings.clone());
            tracing::subscriber::with_default(warnings.clone(), || {
                let mut next = 0;
                let result = catch_unwind(AssertUnwindSafe(|| {
                    DiscussionDb::with_connection_opener(&fixture.path(), |path| {
                        let id = next;
                        next += 1;
                        if case == "partial" && id == 2 {
                            panic!("opener panic");
                        }
                        let mut c = tracked(path, id, &closed);
                        c.fail_close = Some(Arc::new(StoreError::new("close failed")));
                        Ok(Box::new(c))
                    })
                    .unwrap()
                }));
                if case == "partial" {
                    assert!(result.is_err());
                } else {
                    drop(result.unwrap());
                }
            });
            let events = warnings.0.lock().unwrap();
            assert_eq!(events.len(), if case == "partial" { 2 } else { 5 });
            assert!(
                events.iter().all(|event| event.1 == message),
                "{case}: {events:?}"
            );
        }
    }

    #[test]
    fn cleanup_does_not_suppress_the_primary_onto_itself() {
        let fixture = Fixture::new();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let primary = Arc::new(StoreError::new("same failure"));
        let failure = DiscussionDb::with_connection_opener(&fixture.path(), |path| {
            let mut c = tracked(path, 0, &closed);
            c.fail_setup = Some(primary.clone());
            c.fail_close = Some(primary.clone());
            Ok(Box::new(c))
        })
        .unwrap_err();
        let failure = failure
            .source()
            .unwrap()
            .downcast_ref::<DiscussionDbCleanupFailure>()
            .unwrap();
        assert!(failure.suppressed.is_empty());
        assert_eq!(*closed.lock().unwrap(), vec![0]);
    }

    #[test]
    fn close_joins_a_borrowed_reader_before_closing_the_writer() {
        let fixture = Fixture::new();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let (notice, notices) = mpsc::channel();
        let mut next = 0;
        let db = DiscussionDb::with_connection_opener(&fixture.path(), |path| {
            let mut c = tracked(path, next, &closed);
            next += 1;
            c.notice = Some(notice.clone());
            Ok(Box::new(c))
        })
        .unwrap();
        thread::scope(|scope| {
            let (entered, entries) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let release = Release(release);
            let db = &db;
            let reader = scope.spawn(move || {
                db.read(|_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(WAIT).unwrap();
                    Ok::<_, DiscussionPersistenceFailure>(())
                })
            });
            entries.recv_timeout(WAIT).unwrap();
            let (done, completed) = mpsc::channel();
            let closer = scope.spawn(move || {
                let result = db.close();
                done.send(()).unwrap();
                result
            });
            for id in 2..=4 {
                assert_eq!(notices.recv_timeout(WAIT).unwrap(), id);
            }
            let early = completed.recv_timeout(BLOCKED);
            drop(release);
            reader.join().unwrap().unwrap();
            closer.join().unwrap().unwrap();
            assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
        });
        assert_eq!(*closed.lock().unwrap(), vec![2, 3, 4, 1, 0]);
    }

    #[test]
    fn close_joins_the_active_writer_after_all_readers() {
        let fixture = Fixture::new();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let (notice, notices) = mpsc::channel();
        let mut next = 0;
        let db = DiscussionDb::with_connection_opener(&fixture.path(), |path| {
            let mut c = tracked(path, next, &closed);
            next += 1;
            c.notice = Some(notice.clone());
            Ok(Box::new(c))
        })
        .unwrap();
        thread::scope(|scope| {
            let (entered, entries) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let release = Release(release);
            let db = &db;
            let writer = scope.spawn(move || {
                db.writing(|_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(WAIT).unwrap();
                    Ok::<_, DiscussionPersistenceFailure>(())
                })
            });
            entries.recv_timeout(WAIT).unwrap();
            let (done, completed) = mpsc::channel();
            let closer = scope.spawn(move || {
                let result = db.close();
                done.send(()).unwrap();
                result
            });
            for id in 1..=4 {
                assert_eq!(notices.recv_timeout(WAIT).unwrap(), id);
            }
            let early = completed.recv_timeout(BLOCKED);
            drop(release);
            writer.join().unwrap().unwrap();
            closer.join().unwrap().unwrap();
            assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
        });
        assert_eq!(*closed.lock().unwrap(), vec![1, 2, 3, 4, 0]);
    }

    #[test]
    fn close_keeps_the_first_failure_and_attempts_every_connection() {
        let fixture = Fixture::new();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let mut next = 0;
        let db = DiscussionDb::with_connection_opener(&fixture.path(), |path| {
            let mut c = tracked(path, next, &closed);
            c.fail_close = Some(Arc::new(StoreError::new(format!("close {next}"))));
            next += 1;
            Ok(Box::new(c))
        })
        .unwrap();
        let failure = db.close().unwrap_err();
        let failure = failure
            .source()
            .unwrap()
            .downcast_ref::<DiscussionDbCleanupFailure>()
            .unwrap();
        assert_eq!(failure.primary.to_string(), "close 1");
        assert_eq!(
            failure
                .suppressed
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec!["close 2", "close 3", "close 4", "close 0"]
        );
        assert_eq!(*closed.lock().unwrap(), vec![1, 2, 3, 4, 0]);
    }

    #[test]
    fn the_fifth_reader_waits_for_a_returned_connection() {
        let fixture = Fixture::new();
        let db = DiscussionDb::new(&fixture.path()).unwrap();
        thread::scope(|scope| {
            let (entered, entries) = mpsc::channel();
            let mut releases = Vec::new();
            for _ in 0..4 {
                let (release, wait) = mpsc::channel();
                releases.push(Release(release));
                let entered = entered.clone();
                let db = &db;
                scope.spawn(move || {
                    db.read(|_| {
                        entered.send(()).unwrap();
                        wait.recv_timeout(WAIT).unwrap();
                        Ok::<_, DiscussionPersistenceFailure>(())
                    })
                    .unwrap()
                });
            }
            for _ in 0..4 {
                entries.recv_timeout(WAIT).unwrap();
            }
            let (started, starts) = mpsc::channel();
            let (fifth, fifth_entry) = mpsc::channel();
            let db = &db;
            scope.spawn(move || {
                started.send(()).unwrap();
                db.read(|_| {
                    fifth.send(()).unwrap();
                    Ok::<_, DiscussionPersistenceFailure>(())
                })
                .unwrap();
            });
            starts.recv_timeout(WAIT).unwrap();
            assert_eq!(
                fifth_entry.recv_timeout(BLOCKED),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            drop(releases.pop());
            fifth_entry.recv_timeout(WAIT).unwrap();
            drop(releases);
        });
        db.close().unwrap();
    }

    #[test]
    fn try_writing_refuses_contention_without_calling_the_block() {
        let fixture = Fixture::new();
        let db = DiscussionDb::new(&fixture.path()).unwrap();
        thread::scope(|scope| {
            let (entered, entries) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let release = Release(release);
            let db = &db;
            scope.spawn(move || {
                db.writing(|_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(WAIT).unwrap();
                    Ok::<_, DiscussionPersistenceFailure>(())
                })
                .unwrap()
            });
            entries.recv_timeout(WAIT).unwrap();
            assert_eq!(
                db.try_writing(|_| -> Result<(), DiscussionPersistenceFailure> {
                    panic!("contended writer ran")
                })
                .unwrap(),
                None
            );
            drop(release);
        });
        assert_eq!(
            db.try_writing(|_| Ok::<_, DiscussionPersistenceFailure>(7))
                .unwrap(),
            Some(7)
        );
        db.close().unwrap();
    }

    #[test]
    fn writer_reentry_and_close_inside_access_return_errors_without_deadlocking() {
        let (done, finished) = mpsc::channel();
        let worker = thread::spawn(move || {
            let fixture = Fixture::new();
            let db = DiscussionDb::new(&fixture.path()).unwrap();
            db.writing(|_| {
                assert!(db.is_write_locked_by_current_thread());
                let failure = db
                    .writing(|_| Ok::<_, DiscussionPersistenceFailure>(()))
                    .unwrap_err();
                assert!(failure.source().unwrap().is::<rusqlite::Error>());
                assert!(
                    db.try_writing(|_| Ok::<_, DiscussionPersistenceFailure>(()))
                        .is_err()
                );
                assert!(db.close().is_err());
                Ok::<_, DiscussionPersistenceFailure>(())
            })
            .unwrap();
            db.read(|_| {
                assert!(db.close().is_err());
                Ok::<_, DiscussionPersistenceFailure>(())
            })
            .unwrap();
            assert!(!db.is_write_locked_by_current_thread());
            db.close().unwrap();
            assert!(
                db.read(|_| Ok::<_, DiscussionPersistenceFailure>(()))
                    .is_err()
            );
            assert!(
                db.writing(|_| Ok::<_, DiscussionPersistenceFailure>(()))
                    .is_err()
            );
            assert!(
                db.try_writing(|_| Ok::<_, DiscussionPersistenceFailure>(()))
                    .is_err()
            );
            assert!(db.close().is_err());
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(Duration::from_secs(10))
            .expect("recursive access did not return within 10 s");
        worker.join().unwrap();
    }

    #[test]
    fn block_errors_and_unwinding_return_loans_and_release_writer_ownership() {
        let fixture = Fixture::new();
        let db = DiscussionDb::new(&fixture.path()).unwrap();
        for _ in 0..8 {
            let failure = db
                .read(|c| {
                    c.prepare_cached("SELECT missing FROM discussion")
                        .map(|_| ())
                        .map_err(DiscussionPersistenceFailure::new)
                })
                .unwrap_err();
            assert_eq!(failure.to_string(), "discussion persistence failed");
            assert!(failure.source().unwrap().is::<rusqlite::Error>());
            let panic = catch_unwind(AssertUnwindSafe(|| {
                db.read(|_| -> Result<(), DiscussionPersistenceFailure> { panic!("reader panic") })
            }));
            assert!(panic.is_err());
        }
        let panic = catch_unwind(AssertUnwindSafe(|| {
            db.writing(|_| -> Result<(), DiscussionPersistenceFailure> { panic!("writer panic") })
        }));
        assert!(panic.is_err());
        assert!(!db.is_write_locked_by_current_thread());
        db.writing(|_| Ok::<_, DiscussionPersistenceFailure>(()))
            .unwrap();
        db.close().unwrap();
    }

    #[test]
    fn non_sql_block_errors_pass_through_unchanged() {
        #[derive(Debug, thiserror::Error)]
        enum Failure {
            #[error(transparent)]
            Persistence(#[from] DiscussionPersistenceFailure),
            #[error("bad row")]
            Decode,
        }
        let fixture = Fixture::new();
        let db = DiscussionDb::new(&fixture.path()).unwrap();
        assert!(matches!(
            db.writing(|_| Err::<(), _>(Failure::Decode)),
            Err(Failure::Decode)
        ));
        assert!(matches!(
            db.try_writing(|_| Err::<(), _>(Failure::Decode)),
            Err(Failure::Decode)
        ));
        assert!(matches!(
            db.read(|_| Err::<(), _>(Failure::Decode)),
            Err(Failure::Decode)
        ));
        db.close().unwrap();
    }
}
