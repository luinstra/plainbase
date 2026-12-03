//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/BeginImmediateSqliteDriver.kt`.

use crate::sqldelight::rows::store_error;

use std::collections::HashMap;
use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, ThreadId};
use std::time::Duration;

use plainbase_domain::compat::error_chain;
use plainbase_domain::repository::StoreError;
use rusqlite::{Connection, Statement, TransactionBehavior};

type Opener = Box<dyn Fn() -> rusqlite::Result<Connection> + Send + Sync>;

/// Application database with a file connection pool or one exclusive in-memory connection.
///
/// Every transaction takes the write lock at BEGIN. A deferred read-to-write promotion skips SQLite's busy
/// handler, so even a read-only transaction must use IMMEDIATE and may fail after the busy budget. Keep bodies
/// bounded: every read prefix holds the write lock too. A contended bind also holds ContentWriteMonitor,
/// delaying creates and edits. A retirement batch can hold the lock for a corpus-sized loop even when BOTH
/// its proofs and checkpoint advances cause no writes. Checkpoint replacement is already write-first, so its
/// unbounded delete/reinsert cost is unchanged. Splitting apparently read-only arms back to DEFERRED would
/// reopen the promotion bug as soon as a write was added. Keep hashing, blocking crypto, file IO and network
/// outside transactions; cheap per-call crypto needed for a DB result, such as session minting, is permitted.
///
/// The caller selects how to open file-backed SQLite. The in-memory constructor owns one connection because
/// opening another private memory connection would lose the schema and data.
/// Unlike the pinned SQLDelight fork, this uses rusqlite directly; changes to its transaction and busy-handler
/// defaults still need review on dependency upgrades. The timeout is always explicit, even when it equals
/// xerial's current 3000 ms default, so a driver upgrade cannot silently change the budget.
pub struct AppDb {
    opener: Option<Opener>,
    busy_timeout: Duration,
    pool: Mutex<Pool>,
    changed: Condvar,
    close_observer: Option<Box<dyn Fn() + Send + Sync>>,
}

/// Keeps the original failure and any secondary close failures in the order they occurred.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{primary}")]
pub struct AppDbCleanupFailure<E> {
    #[source]
    pub primary: E,
    pub suppressed: Vec<Arc<StoreError>>,
}

type CloseFailure = AppDbCleanupFailure<Arc<StoreError>>;

enum Status {
    Open,
    Closing(ThreadId),
    Closed(Option<CloseFailure>),
}

struct Pool {
    status: Status,
    idle: Vec<Connection>,
    borrowers: HashMap<ThreadId, Borrower>,
    failed_discards: Vec<Arc<StoreError>>,
}

#[derive(Default)]
struct Borrower {
    leases: usize,
    writing: bool,
}

impl std::fmt::Debug for AppDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppDb").finish_non_exhaustive()
    }
}

// The JVM server keeps query listeners in insertion-ordered maps and sets under a monitor.
// There are no Rust query subscribers, so no listener order or lock is needed.

impl AppDb {
    /// Opens pooled connections on demand. Each invocation of the opener must address the same database.
    /// The caller can select read-only flags without changing the driver's transaction or checkout rules.
    pub fn new(
        opener: impl Fn() -> rusqlite::Result<Connection> + Send + Sync + 'static,
        busy_timeout: Duration,
    ) -> Self {
        Self::with_pool(Some(Box::new(opener)), busy_timeout, Vec::new())
    }

    /// Opens one private in-memory database for schema initialization and subsequent exclusive leases.
    pub fn in_memory(busy_timeout: Duration) -> Result<Self, StoreError> {
        let connection = Connection::open_in_memory().map_err(store_error)?;
        let connection = configure(connection, busy_timeout)?;
        Ok(Self::with_pool(None, busy_timeout, vec![connection]))
    }

    fn with_pool(opener: Option<Opener>, busy_timeout: Duration, idle: Vec<Connection>) -> Self {
        Self {
            opener,
            busy_timeout,
            pool: Mutex::new(Pool {
                status: Status::Open,
                idle,
                borrowers: HashMap::new(),
                failed_discards: Vec::new(),
            }),
            changed: Condvar::new(),
            close_observer: None,
        }
    }

    /// Runs schema setup or migration on an acquired database and closes it if initialization fails.
    /// The initialization error keeps its type and message, with the close error available separately.
    pub fn initialize<E: Error + Send + Sync + 'static>(
        self,
        initialize: impl FnOnce(&Self) -> Result<(), E>,
    ) -> Result<Self, AppDbCleanupFailure<E>> {
        self.initialize_with(initialize, Self::close)
    }

    pub(crate) fn initialize_with<E>(
        self,
        initialize: impl FnOnce(&Self) -> Result<(), E>,
        close: impl FnOnce(&Self) -> Result<(), StoreError>,
    ) -> Result<Self, AppDbCleanupFailure<E>> {
        // An unexpected unwind must also release the acquired driver before it leaves the factory.
        match catch_unwind(AssertUnwindSafe(|| initialize(&self))) {
            Ok(Ok(())) => Ok(self),
            Ok(Err(primary)) => Err(with_cleanup(primary, close(&self))),
            Err(panic) => {
                if let Err(cleanup) = close(&self) {
                    let mut chain = error_chain(&cleanup);
                    let close_failure = cleanup
                        .source()
                        .and_then(|error| error.downcast_ref::<CloseFailure>());
                    if let Some(failure) = close_failure {
                        for error in &failure.suppressed {
                            chain.push_str("; suppressed: ");
                            chain.push_str(&error.to_string());
                        }
                    }
                    tracing::warn!(error = %chain, "failed to close the app database after an initialization panic");
                }
                resume_unwind(panic);
            }
        }
    }

    /// Bars new leases, joins active ones and attempts to close every handle.
    /// Repeated or concurrent closes observe the completed result.
    /// A caller holding its own lease receives an error before closing begins.
    pub fn close(&self) -> Result<(), StoreError> {
        if let Some(observe) = &self.close_observer {
            observe();
        }
        self.close_with(close_connection)
    }

    /// Observes each explicit close, including a repeated call the pool would otherwise hide.
    #[doc(hidden)]
    pub fn set_close_observer_for_test(&mut self, observe: impl Fn() + Send + Sync + 'static) {
        self.close_observer = Some(Box::new(observe));
    }

    pub(crate) fn close_with(
        &self,
        mut close_connection: impl FnMut(Connection) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let thread = thread::current().id();
        let mut pool = self.pool.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.borrowers.contains_key(&thread) {
            return Err(StoreError::new("cannot close app database inside a lease"));
        }
        loop {
            match &pool.status {
                Status::Open => break,
                Status::Closing(owner) if *owner == thread => {
                    return Err(StoreError::new("same-thread app database close re-entry"));
                }
                Status::Closing(_) => {
                    pool = self
                        .changed
                        .wait(pool)
                        .unwrap_or_else(PoisonError::into_inner)
                }
                Status::Closed(failure) => return close_result(failure.as_ref()),
            }
        }
        pool.status = Status::Closing(thread);
        self.changed.notify_all();
        // Nothing in the Rust server interrupts threads. A lease returns even if its body unwinds.
        while !pool.borrowers.is_empty() {
            pool = self
                .changed
                .wait(pool)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let connections = std::mem::take(&mut pool.idle);
        let mut failures = std::mem::take(&mut pool.failed_discards);
        drop(pool);

        // A borrowed connection stays on its thread. rusqlite can move returned handles to this
        // thread for close because it owns them exclusively, unlike a JDBC thread-local connection.
        // Close outside the mutex so SQLite cleanup never holds the pool lock.
        // A failure cannot short-circuit closure of the remaining handles.
        for connection in connections {
            if let Err(failure) = close_connection(connection) {
                failures.push(Arc::new(failure));
            }
        }
        let mut failures = failures.into_iter();
        let failure = failures.next().map(|primary| AppDbCleanupFailure {
            primary,
            suppressed: failures.collect(),
        });
        let result = close_result(failure.as_ref());
        self.pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .status = Status::Closed(failure);
        self.changed.notify_all();
        result
    }

    /// Runs ordinary statements in autocommit, without taking the transaction's write lock.
    pub fn autocommit<T, E: From<StoreError>>(
        &self,
        body: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let checked = self.checkout(false)?;
        body(checked.connection())
    }

    /// Commits an `Ok` body, rolls back an `Err` body, and rolls back on unwind before continuing the panic.
    /// A failed rollback replaces the body's error and the connection is discarded, never pooled.
    // Callers handle SQL failures as REST internal_error, MCP internal or an unexpected admin-command failure,
    // as the JVM server does.
    pub fn write<T, E: From<StoreError>>(
        &self,
        body: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        self.writing(body, |_, statement| statement.finalize())
    }

    /// Test seam for a statement-finalization failure after BEGIN succeeds.
    fn writing<T, E: From<StoreError>>(
        &self,
        body: impl FnOnce(&Connection) -> Result<T, E>,
        finish_begin: impl FnOnce(&Connection, Statement<'_>) -> rusqlite::Result<()>,
    ) -> Result<T, E> {
        let mut checked = self.checkout(true)?;

        // BEGIN can succeed before statement close fails. Cleanup must roll back before releasing
        // the lease, preserving the original BEGIN failure even if that best-effort rollback fails.
        // Testing finalization separately preserves the Kotlin JDBC close-failure recovery falsifier.
        let began = (|| {
            let mut statement = checked.connection().prepare("BEGIN IMMEDIATE")?;
            statement.execute([])?;
            finish_begin(checked.connection(), statement)
        })();
        began.map_err(store_error)?;

        let outcome = body(checked.connection());
        let end = if outcome.is_ok() {
            "END TRANSACTION"
        } else {
            "ROLLBACK TRANSACTION"
        };
        if let Err(failure) = checked.connection().execute_batch(end) {
            // Match SQLDelight 2.3.2: an END or ROLLBACK failure replaces the body's error.
            checked.reusable = false;
            return Err(store_error(failure).into());
        }
        outcome
    }

    fn checkout(&self, writing: bool) -> Result<CheckedOut<'_>, StoreError> {
        let thread = thread::current().id();
        let mut pool = self.pool.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if !matches!(pool.status, Status::Open) {
                return Err(StoreError::new("Connection is closed"));
            }
            if let Some(borrower) = pool.borrowers.get(&thread) {
                // The JVM server joins same-thread statements to its open transaction through a
                // thread-local connection. Transaction repositories here borrow the write directly,
                // so refuse unbound reentry during a write to avoid a second connection or a self-wait.
                if borrower.writing {
                    return Err(StoreError::new(
                        "same-thread app database checkout during a write",
                    ));
                }
                if self.opener.is_none() {
                    return Err(StoreError::new("same-thread app database memory checkout"));
                }
            }
            if self.opener.is_some() || !pool.idle.is_empty() {
                break;
            }
            if pool.borrowers.is_empty() {
                // A damaged private connection has no replacement with the same database contents.
                return Err(StoreError::new(
                    "app database memory connection is unavailable",
                ));
            }
            pool = self
                .changed
                .wait(pool)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let borrower = pool.borrowers.entry(thread).or_default();
        borrower.leases += 1;
        borrower.writing = writing;
        let mut lease = CheckedOut {
            db: self,
            thread,
            writing,
            connection: pool.idle.pop(),
            reusable: true,
        };
        drop(pool);
        // Reserve before invoking the opener so close also joins an in-flight acquisition.
        if let Some(open) = &self.opener
            && lease.connection.is_none()
        {
            lease.connection = Some(configure(open().map_err(store_error)?, self.busy_timeout)?);
        }
        Ok(lease)
    }
}

fn with_cleanup<E>(primary: E, cleanup: Result<(), StoreError>) -> AppDbCleanupFailure<E> {
    AppDbCleanupFailure {
        primary,
        suppressed: cleanup.err().map(Arc::new).into_iter().collect(),
    }
}

fn close_result(failure: Option<&CloseFailure>) -> Result<(), StoreError> {
    match failure {
        Some(failure) => Err(store_error(failure.clone())),
        None => Ok(()),
    }
}

fn close_connection(connection: Connection) -> Result<(), StoreError> {
    connection
        .close()
        .map_err(|(_, failure)| store_error(failure))
}

fn configure(mut connection: Connection, busy_timeout: Duration) -> Result<Connection, StoreError> {
    let setup = (|| {
        // rusqlite expects a signed 32-bit millisecond count and panics outside that range.
        i32::try_from(busy_timeout.as_millis())
            .map_err(|_| StoreError::new("SQLite busy timeout exceeds the supported range"))?;
        connection.busy_timeout(busy_timeout).map_err(store_error)?;
        connection.set_transaction_behavior(TransactionBehavior::Immediate);
        // Keep all 91 labeled statements and both coercion queries across transactions.
        connection.set_prepared_statement_cache_capacity(96);
        // xerial leaves foreign_keys off. Never tune journal_mode or other persistent pragmas,
        // which would change the database file.
        connection
            .pragma_update(None, "foreign_keys", false)
            .map_err(store_error)
    })();
    match setup {
        Ok(()) => Ok(connection),
        Err(primary) => match close_connection(connection) {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(store_error(with_cleanup(primary, Err(cleanup)))),
        },
    }
}

struct CheckedOut<'a> {
    db: &'a AppDb,
    thread: ThreadId,
    writing: bool,
    connection: Option<Connection>,
    reusable: bool,
}

impl CheckedOut<'_> {
    fn connection(&self) -> &Connection {
        // Checkout only returns a lease after taking an idle connection or configuring a new one.
        self.connection.as_ref().expect("checked-out connection")
    }
}

impl Drop for CheckedOut<'_> {
    fn drop(&mut self) {
        let mut cleanup_failure = None;
        let mut connection = self.connection.take();
        if let Some(leased) = connection.as_ref() {
            // Clean up before clearing the borrower even on a failed BEGIN or unwind. A failed
            // rollback can leave a live transaction on the JVM server's static connection. Discard
            // the handle here to keep that transaction out of later leases, even though discarding
            // a memory handle loses the database.
            let clean =
                leased.is_autocommit() || leased.execute_batch("ROLLBACK TRANSACTION").is_ok();
            // A failed END or ROLLBACK requires discard even if the handle is back in autocommit.
            if !self.reusable || !clean {
                cleanup_failure = connection.take().and_then(|c| close_connection(c).err());
            }
        }
        let mut pool = self.db.pool.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(connection) = connection {
            pool.idle.push(connection);
        }
        if let Some(failure) = cleanup_failure {
            pool.failed_discards.push(Arc::new(failure));
        }
        if let Some(borrower) = pool.borrowers.get_mut(&self.thread) {
            if self.writing {
                borrower.writing = false;
            }
            borrower.leases -= 1;
            if borrower.leases == 0 {
                pool.borrowers.remove(&self.thread);
            }
        }
        self.db.changed.notify_all();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::error::Error;
    use std::fs;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    use super::*;
    use crate::test_support::Warnings;

    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

    pub(crate) struct DatabaseFile {
        pub(crate) path: PathBuf,
    }

    impl DatabaseFile {
        pub(crate) fn copy_of_schema() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "plainbase-store-test-appdb-{}-{}",
                std::process::id(),
                NEXT_FILE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("plainbase.db");
            fs::copy(
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../server/src/main/sqldelight/schema/18.db"
                ),
                &path,
            )
            .unwrap();
            Self { path }
        }

        fn db(&self, timeout_ms: u64) -> AppDb {
            let path = self.path.clone();
            AppDb::new(
                move || Connection::open(&path),
                Duration::from_millis(timeout_ms),
            )
        }
    }

    impl Drop for DatabaseFile {
        fn drop(&mut self) {
            if let Some(directory) = self.path.parent() {
                let _ = fs::remove_dir_all(directory);
            }
        }
    }

    fn insert(connection: &Connection, path: &str, id: &[u8]) -> Result<(), StoreError> {
        connection.execute(
            crate::sqldelight::query("IdMap", "upsertBinding").unwrap(),
            rusqlite::named_params! { ":root": "main", ":path": path, ":id": id, ":materialized": true },
        ).map_err(store_error)?;
        Ok(())
    }

    #[test]
    fn fixture_drop_tolerates_an_already_removed_directory() {
        let file = DatabaseFile::copy_of_schema();
        fs::remove_dir_all(file.path.parent().unwrap()).unwrap();
        drop(file);
    }

    #[test]
    fn autocommit_keeps_a_successful_statement_even_when_the_body_fails() {
        let file = DatabaseFile::copy_of_schema();
        let db = file.db(1000);
        let failure = db
            .autocommit::<(), StoreError>(|connection| {
                insert(connection, "autocommitted.md", &[7; 16])?;
                Err(StoreError::new("body failed"))
            })
            .unwrap_err();
        assert_eq!(failure.to_string(), "body failed");
        let observer = Connection::open(&file.path).unwrap();
        assert_eq!(count(&observer, "autocommitted.md").unwrap(), 1);
    }

    fn count(connection: &Connection, path: &str) -> Result<i64, StoreError> {
        connection
            .query_row("SELECT count(*) FROM id_map WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .map_err(store_error)
    }

    fn count_id(connection: &Connection, id: &[u8]) -> Result<i64, StoreError> {
        connection
            .query_row("SELECT count(*) FROM id_map WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .map_err(store_error)
    }

    #[test]
    fn a_failed_begin_leaves_the_same_native_worker_transaction_clean() {
        let file = DatabaseFile::copy_of_schema();
        let db = file.db(3000);
        let timeout: i64 = db
            .autocommit::<_, StoreError>(|c| {
                c.query_row("PRAGMA busy_timeout", [], |r| r.get(0))
                    .map_err(store_error)
            })
            .unwrap();
        assert_eq!(timeout, 3000);
        let holder = Connection::open(&file.path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut holder_id = [0; 16];
        holder_id[..4].copy_from_slice(&[1, 0x90, 0, 0]);
        holder_id[6] = 0x70;
        holder_id[8] = 0x80;
        holder_id[15] = 0xf5;
        insert(&holder, "native-recovery-holder.md", &holder_id).unwrap();

        let started = Instant::now();
        let first = db
            .write::<_, StoreError>(|c| {
                c.prepare(crate::sqldelight::query("IdMap", "selectAllBindings")?)
                    .map_err(store_error)?;
                Ok(())
            })
            .unwrap_err();
        assert!(
            first
                .source()
                .unwrap()
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(|e| e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy))
        );
        assert!(started.elapsed() >= Duration::from_millis(2900));
        holder.execute_batch("END TRANSACTION").unwrap();

        let mut recovery_id = holder_id;
        recovery_id[15] = 0xf6;
        let second = db
            .write::<(), StoreError>(|c| {
                insert(c, "native-recovery-probe.md", &recovery_id)?;
                Err(StoreError::new("rollback probe"))
            })
            .unwrap_err();
        assert_eq!(second.to_string(), "rollback probe");
        assert_eq!(db.autocommit(|c| count_id(c, &recovery_id)).unwrap(), 0);
    }

    #[test]
    fn every_connection_has_the_requested_timeout_and_immediate_behavior_without_header_changes() {
        let file = DatabaseFile::copy_of_schema();
        for timeout in [3000, 1000] {
            let db = file.db(timeout);
            db.autocommit::<_, StoreError>(|first| {
                db.autocommit::<_, StoreError>(|second| {
                    for connection in [first, second] {
                        assert_eq!(
                            connection
                                .query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
                                .unwrap(),
                            i64::try_from(timeout).unwrap()
                        );
                        assert_eq!(
                            connection
                                .query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
                                .unwrap(),
                            0
                        );
                        let transaction = connection.unchecked_transaction().unwrap();
                        let contender = Connection::open(&file.path).unwrap();
                        contender.busy_timeout(Duration::ZERO).unwrap();
                        assert_eq!(
                            contender
                                .execute_batch("BEGIN IMMEDIATE")
                                .unwrap_err()
                                .sqlite_error_code(),
                            Some(rusqlite::ErrorCode::DatabaseBusy)
                        );
                        transaction.rollback().unwrap();
                    }
                    Ok(())
                })
            })
            .unwrap();
            db.write(|c| insert(c, "header.md", &[3; 16])).unwrap();
            drop(db);
            let header = fs::read(&file.path).unwrap();
            assert_eq!(&header[18..20], &[1, 1]);
        }
    }

    #[test]
    fn a_second_connection_begin_immediate_waits_out_the_1000_ms_timeout() {
        let file = DatabaseFile::copy_of_schema();
        let holder = Connection::open(&file.path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let db = file.db(1000);
        let mut called = false;
        let started = Instant::now();
        let failure = db
            .write::<_, StoreError>(|_| {
                called = true;
                Ok(())
            })
            .unwrap_err();
        assert!(!called);
        assert!(started.elapsed() >= Duration::from_millis(950));
        assert!(failure.to_string().contains("database is locked"));
        holder.execute_batch("ROLLBACK").unwrap();
        db.write::<_, StoreError>(|_| Ok(())).unwrap();
    }

    #[test]
    fn a_read_only_transaction_waits_at_begin_until_the_writer_releases() {
        let file = DatabaseFile::copy_of_schema();
        let holder = Connection::open(&file.path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (opened_tx, opened_rx) = mpsc::channel();
        let (body_tx, body_rx) = mpsc::channel();
        let path = file.path.clone();
        let contender = AppDb::new(
            move || {
                let connection = Connection::open(&path)?;
                opened_tx.send(()).unwrap();
                Ok(connection)
            },
            Duration::from_millis(3000),
        );
        let worker = thread::spawn(move || {
            contender.write::<_, StoreError>(|c| {
                body_tx.send(()).unwrap();
                count(c, "holder.md")
            })
        });
        opened_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let before_release = body_rx.recv_timeout(Duration::from_millis(200));
        holder.execute_batch("END TRANSACTION").unwrap();
        let outcome = worker.join().unwrap();
        assert!(matches!(
            before_release,
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(outcome.unwrap(), 0);
    }

    #[test]
    fn same_thread_guard_refuses_read_and_write_then_clears_after_error_and_unwind() {
        let file = DatabaseFile::copy_of_schema();
        let db = file.db(1000);
        let other_file = DatabaseFile::copy_of_schema();
        let other = other_file.db(1000);
        db.write::<_, StoreError>(|_| {
            assert!(db.autocommit::<_, StoreError>(|_| Ok(())).is_err());
            assert!(db.write::<_, StoreError>(|_| Ok(())).is_err());
            other.write::<_, StoreError>(|_| Ok(()))?;
            Ok(())
        })
        .unwrap();
        let failure = db
            .write::<(), StoreError>(|c| {
                insert(c, "failed.md", &[1; 16])?;
                Err(StoreError::new("body failed"))
            })
            .unwrap_err();
        assert_eq!(failure.to_string(), "body failed");
        let panic = catch_unwind(AssertUnwindSafe(|| {
            db.write::<(), StoreError>(|c| {
                insert(c, "panic.md", &[2; 16])?;
                panic!("body panic")
            })
        }));
        assert_eq!(
            *panic.unwrap_err().downcast::<&str>().unwrap(),
            "body panic"
        );
        db.write::<_, StoreError>(|c| {
            assert_eq!(count(c, "failed.md")?, 0);
            assert_eq!(count(c, "panic.md")?, 0);
            insert(c, "committed.md", &[3; 16])
        })
        .unwrap();
        assert_eq!(db.autocommit(|c| count(c, "committed.md")).unwrap(), 1);
    }

    const RECOVERY_SCHEMA: &str = "CREATE TABLE id_map(root TEXT, path TEXT, id BLOB, materialized INTEGER, PRIMARY KEY(root,path))";

    fn assert_failed_begin_recovery(db: &AppDb) {
        // Write after BEGIN so a lost rollback is observable even though the body never runs.
        let first = db.writing::<(), StoreError>(|_| panic!("the first transaction body must not run"), |c, statement| {
            {
                let pool = db.pool.lock().unwrap();
                assert!(pool.borrowers[&thread::current().id()].writing);
                assert!(pool.idle.is_empty());
            }
            c.execute_batch("INSERT INTO id_map(root, path, id, materialized) VALUES ('main', 'begin-close.md', X'01010101010101010101010101010101', 1)")?;
            statement.finalize()?;
            Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
                Some("synthetic BEGIN statement close failure".into()),
            ))
        }).unwrap_err();
        assert_eq!(first.to_string(), "synthetic BEGIN statement close failure");
        {
            let pool = db.pool.lock().unwrap();
            assert!(pool.borrowers.is_empty(), "failed BEGIN retained its lease");
            let [connection] = pool.idle.as_slice() else {
                panic!("expected the recovered handle in the pool");
            };
            assert!(connection.is_autocommit(), "returned a live transaction");
            assert_eq!(count_id(connection, &[1; 16]).unwrap(), 0);
        }
        let second = db
            .write::<(), StoreError>(|c| {
                assert!(!c.is_autocommit());
                assert_eq!(count_id(c, &[1; 16])?, 0);
                insert(c, "second-transaction.md", &[2; 16])?;
                Err(StoreError::new("second transaction rollback probe"))
            })
            .unwrap_err();
        assert_eq!(second.to_string(), "second transaction rollback probe");
        assert_eq!(db.autocommit(|c| count_id(c, &[1; 16])).unwrap(), 0);
        assert_eq!(db.autocommit(|c| count_id(c, &[2; 16])).unwrap(), 0);
    }

    #[test]
    fn should_clean_up_when_the_opened_begin_statement_throws_from_close_on_threaded_manager() {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let opens = Arc::new(AtomicUsize::new(0));
        let opened = Arc::clone(&opens);
        let db = AppDb::new(
            move || {
                let connection = Connection::open(&path)?;
                opened.fetch_add(1, Ordering::Relaxed);
                Ok(connection)
            },
            Duration::from_millis(3000),
        );
        assert_eq!(opens.load(Ordering::Relaxed), 0);
        assert_failed_begin_recovery(&db);
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        assert_recovery_closes_file(db, file);
    }

    #[test]
    fn should_clean_up_when_the_opened_begin_statement_throws_from_close_on_static_manager() {
        let timeout = Duration::from_millis(3000);
        let opens = Arc::new(AtomicUsize::new(0));
        let opened = Arc::clone(&opens);
        let memory = AppDb::new(
            move || {
                let connection = Connection::open_in_memory()?;
                opened.fetch_add(1, Ordering::Relaxed);
                connection.execute_batch(RECOVERY_SCHEMA)?;
                Ok(connection)
            },
            timeout,
        );
        assert_failed_begin_recovery(&memory);
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        memory.close().unwrap();

        // The static manager holds one connection for its lifetime even when the backing store is a file.
        let file = DatabaseFile::copy_of_schema();
        let connection = configure(Connection::open(&file.path).unwrap(), timeout).unwrap();
        let db = AppDb::with_pool(None, timeout, vec![connection]);
        assert_failed_begin_recovery(&db);
        assert_recovery_closes_file(db, file);
    }

    fn assert_recovery_closes_file(db: AppDb, file: DatabaseFile) {
        let mut closed = 0;
        db.close_with(|connection| {
            close_connection(connection)?;
            closed += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(closed, 1);
        assert_eq!(
            db.autocommit::<_, StoreError>(|_| Ok(()))
                .unwrap_err()
                .to_string(),
            "Connection is closed"
        );
        let directory = file.path.parent().unwrap().to_owned();
        drop(file);
        assert!(!directory.exists());
    }

    #[test]
    fn failed_begin_finalization_rolls_back_on_the_exclusive_memory_lease() {
        on_worker(|| {
            let db = AppDb::in_memory(Duration::ZERO).unwrap();
            db.autocommit::<_, StoreError>(|c| {
                c.execute_batch(RECOVERY_SCHEMA).map_err(store_error)
            })
            .unwrap();
            assert_failed_begin_recovery(&db);
        });
    }

    #[test]
    fn rollback_error_wins_and_the_failed_connection_is_discarded() {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let opens = Arc::new(AtomicUsize::new(0));
        let opened = Arc::clone(&opens);
        let db = AppDb::new(
            move || {
                opened.fetch_add(1, Ordering::Relaxed);
                Connection::open(&path)
            },
            Duration::from_millis(1000),
        );
        let failure = db
            .write::<(), StoreError>(|c| {
                insert(c, "rolled-back.md", &[1; 16])?;
                c.execute_batch("ROLLBACK").map_err(store_error)?;
                Err(StoreError::new("body error that must be replaced"))
            })
            .unwrap_err();
        assert!(
            failure
                .to_string()
                .contains("cannot rollback - no transaction is active")
        );
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        assert_eq!(db.autocommit(|c| count(c, "rolled-back.md")).unwrap(), 0);
        assert_eq!(opens.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_failed_commit_rolls_back_and_releases_the_guard() {
        let file = DatabaseFile::copy_of_schema();
        let reader = Connection::open(&file.path).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        assert_eq!(count(&reader, "commit-probe.md").unwrap(), 0);
        let db = file.db(50);
        let failure = db
            .write(|c| insert(c, "commit-probe.md", &[4; 16]))
            .unwrap_err();
        assert!(failure.to_string().contains("database is locked"));
        reader.execute_batch("END TRANSACTION").unwrap();
        assert_eq!(db.autocommit(|c| count(c, "commit-probe.md")).unwrap(), 0);
        db.write(|c| insert(c, "commit-probe.md", &[4; 16]))
            .unwrap();
        assert_eq!(db.autocommit(|c| count(c, "commit-probe.md")).unwrap(), 1);
    }

    #[test]
    fn a_bare_read_on_another_thread_does_not_join_the_open_write() {
        let file = DatabaseFile::copy_of_schema();
        let db = Arc::new(file.db(1000));
        db.write::<_, StoreError>(|c| {
            insert(c, "uncommitted.md", &[5; 16])?;
            let other = Arc::clone(&db);
            assert_eq!(
                thread::spawn(move || other.autocommit(|c| count(c, "uncommitted.md")))
                    .join()
                    .unwrap()
                    .unwrap(),
                0
            );
            assert_eq!(count(c, "uncommitted.md")?, 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(db.autocommit(|c| count(c, "uncommitted.md")).unwrap(), 1);
    }

    const WAIT: Duration = Duration::from_secs(10);

    fn on_worker<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
        let (result_tx, result_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _ = result_tx.send(catch_unwind(AssertUnwindSafe(run)));
        });
        let result = result_rx
            .recv_timeout(WAIT)
            .expect("database worker did not finish");
        worker.join().unwrap();
        match result {
            Ok(result) => result,
            Err(panic) => resume_unwind(panic),
        }
    }

    #[test]
    fn discarded_memory_handle_makes_the_database_unavailable() {
        let (result_tx, result_rx) = mpsc::channel();
        thread::spawn(move || {
            let db = AppDb::in_memory(Duration::ZERO).unwrap();
            db.write::<(), StoreError>(|c| {
                c.execute_batch("ROLLBACK").map_err(store_error)?;
                Err(StoreError::new("body failed"))
            })
            .unwrap_err();
            let result = db
                .autocommit::<(), StoreError>(|_| Ok(()))
                .map_err(|error| error.to_string());
            result_tx.send(result).unwrap();
        });
        assert_eq!(
            result_rx.recv_timeout(WAIT),
            Ok(Err("app database memory connection is unavailable".into()))
        );
    }

    fn assert_opener_failure_releases_reservation(
        writing: bool,
        fail_open: fn() -> rusqlite::Result<Connection>,
        expected: Result<String, &str>,
    ) {
        let outcome = on_worker(move || {
            let opened = AtomicUsize::new(0);
            let db = AppDb::new(
                move || {
                    if opened.fetch_add(1, Ordering::Relaxed) == 0 {
                        return fail_open();
                    }
                    Connection::open_in_memory()
                },
                Duration::ZERO,
            );
            let checkout = || {
                if writing {
                    db.write::<(), StoreError>(|_| Ok(()))
                } else {
                    db.autocommit::<(), StoreError>(|_| Ok(()))
                }
            };
            let first = match catch_unwind(AssertUnwindSafe(checkout)) {
                Ok(result) => Ok(result.unwrap_err().to_string()),
                Err(panic) => Err(*panic.downcast::<&str>().unwrap()),
            };
            let reopened = checkout().map_err(|error| error.to_string());
            let closed = db.close().map_err(|error| error.to_string());
            (first, reopened, closed)
        });
        assert_eq!(outcome, (expected, Ok(()), Ok(())));
    }

    #[test]
    fn autocommit_releases_its_reservation_when_the_opener_returns_an_error() {
        assert_opener_failure_releases_reservation(
            false,
            || Err(rusqlite::Error::InvalidQuery),
            Ok(rusqlite::Error::InvalidQuery.to_string()),
        );
    }

    #[test]
    fn write_releases_its_reservation_when_the_opener_returns_an_error() {
        assert_opener_failure_releases_reservation(
            true,
            || Err(rusqlite::Error::InvalidQuery),
            Ok(rusqlite::Error::InvalidQuery.to_string()),
        );
    }

    #[test]
    fn autocommit_releases_its_reservation_when_the_opener_panics() {
        assert_opener_failure_releases_reservation(
            false,
            || panic!("open failed"),
            Err("open failed"),
        );
    }

    #[test]
    fn write_releases_its_reservation_when_the_opener_panics() {
        assert_opener_failure_releases_reservation(
            true,
            || panic!("open failed"),
            Err("open failed"),
        );
    }

    #[test]
    fn oversized_busy_timeout_returns_a_store_error() {
        assert_eq!(
            AppDb::in_memory(Duration::from_millis(i32::MAX as u64 + 1))
                .unwrap_err()
                .to_string(),
            "SQLite busy timeout exceeds the supported range"
        );
    }

    #[test]
    fn memory_leases_keep_the_initialized_schema_and_bytes() {
        let db = AppDb::in_memory(Duration::from_millis(3000))
            .unwrap()
            .initialize(|db| {
                db.write::<_, StoreError>(|c| {
                    c.execute_batch(
                        "CREATE TEMP TABLE initial_state (bytes BLOB);
                         INSERT INTO initial_state VALUES (X'0080FF');",
                    )
                    .map_err(store_error)
                })
            })
            .unwrap();
        assert_eq!(
            db.autocommit::<_, StoreError>(|c| {
                let bytes = c
                    .prepare_cached("SELECT bytes FROM initial_state")
                    .map_err(store_error)?
                    .query_row([], |r| r.get::<_, Vec<u8>>(0))
                    .map_err(store_error)?;
                let timeout = c
                    .pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
                    .map_err(store_error)?;
                let foreign_keys = c
                    .pragma_query_value(None, "foreign_keys", |r| r.get::<_, i64>(0))
                    .map_err(store_error)?;
                Ok((bytes, timeout, foreign_keys))
            })
            .unwrap(),
            (vec![0, 128, 255], 3000, 0)
        );
        db.close().unwrap();
        db.close().unwrap();
    }

    #[test]
    fn memory_leases_wait_for_the_current_borrower_to_return() {
        let db = Arc::new(AppDb::in_memory(Duration::ZERO).unwrap());
        let (started_tx, started_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        db.autocommit::<_, StoreError>(|c| {
            let other = Arc::clone(&db);
            thread::spawn(move || {
                started_tx.send(()).unwrap();
                let result = other.autocommit::<_, StoreError>(|c| {
                    c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                        .map_err(store_error)
                });
                result_tx.send(result).unwrap();
            });
            started_rx.recv_timeout(WAIT).unwrap();
            assert!(matches!(
                result_rx.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            c.pragma_update(None, "user_version", 18)
                .map_err(store_error)
        })
        .unwrap();
        assert_eq!(result_rx.recv_timeout(WAIT).unwrap().unwrap(), 18);
    }

    #[test]
    fn close_bars_new_and_waiting_memory_leases_before_the_lease_returns() {
        let db = Arc::new(AppDb::in_memory(Duration::ZERO).unwrap());
        let (waiting_tx, waiting_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let (closed_tx, closed_rx) = mpsc::channel();
        db.write::<_, StoreError>(|_| {
            let other = Arc::clone(&db);
            thread::spawn(move || {
                waiting_tx.send(()).unwrap();
                let result = other.autocommit::<(), StoreError>(|_| panic!("lease granted"));
                result_tx.send(result).unwrap();
            });
            waiting_rx.recv_timeout(WAIT).unwrap();
            assert!(matches!(
                result_rx.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));

            let closing = Arc::clone(&db);
            thread::spawn(move || {
                closed_tx.send(closing.close()).unwrap();
            });
            let failure = result_rx.recv_timeout(WAIT).unwrap().unwrap_err();
            assert_eq!(failure.to_string(), "Connection is closed");
            assert!(matches!(
                closed_rx.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
            Ok(())
        })
        .unwrap();
        closed_rx.recv_timeout(WAIT).unwrap().unwrap();
        assert!(db.pool.lock().unwrap().idle.is_empty());
        assert!(
            db.autocommit::<(), StoreError>(|_| panic!("lease granted after close"))
                .is_err()
        );
    }

    #[test]
    fn close_keeps_waiting_for_the_borrower_after_the_pool_is_poisoned() {
        let db = Arc::new(AppDb::in_memory(Duration::ZERO).unwrap());
        let (closed_tx, closed_rx) = mpsc::channel();
        db.autocommit::<_, StoreError>(|_| {
            let closing = Arc::clone(&db);
            thread::spawn(move || closed_tx.send(closing.close()).unwrap());
            let pool = db.pool.lock().unwrap();
            let (pool, _) = db
                .changed
                .wait_timeout_while(pool, WAIT, |pool| matches!(pool.status, Status::Open))
                .unwrap();
            let _ = catch_unwind(AssertUnwindSafe(move || {
                let _pool = pool;
                panic!("poison the pool mutex");
            }));
            db.changed.notify_all();
            let before_release = closed_rx.recv_timeout(Duration::from_millis(100));
            assert!(
                matches!(before_release, Err(mpsc::RecvTimeoutError::Timeout)),
                "close returned while the lease was held: {before_release:?}"
            );
            Ok(())
        })
        .unwrap();
        closed_rx.recv_timeout(WAIT).unwrap().unwrap();
    }

    #[test]
    fn same_thread_memory_reentry_and_close_inside_either_kind_of_lease_fail_promptly() {
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let memory = AppDb::in_memory(Duration::ZERO).unwrap();
            memory
                .autocommit::<_, StoreError>(|_| {
                    assert_eq!(
                        memory
                            .autocommit::<_, StoreError>(|_| Ok(()))
                            .unwrap_err()
                            .to_string(),
                        "same-thread app database memory checkout"
                    );
                    assert!(memory.write::<_, StoreError>(|_| Ok(())).is_err());
                    assert!(memory.close().is_err());
                    Ok(())
                })
                .unwrap();
            memory
                .write::<_, StoreError>(|_| {
                    assert!(memory.close().is_err());
                    Ok(())
                })
                .unwrap();
            memory.close().unwrap();

            let file = DatabaseFile::copy_of_schema();
            let pooled = file.db(0);
            pooled
                .autocommit::<_, StoreError>(|_| {
                    pooled.autocommit::<_, StoreError>(|_| Ok(()))?;
                    assert!(pooled.close().is_err());
                    Ok(())
                })
                .unwrap();
            pooled.close().unwrap();
            done_tx.send(()).unwrap();
        });
        done_rx.recv_timeout(WAIT).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn close_also_joins_a_file_lease_whose_opener_has_not_finished() {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let (opening_tx, opening_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let db = Arc::new(AppDb::new(
            move || {
                opening_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv_timeout(WAIT).unwrap();
                Connection::open(&path)
            },
            Duration::ZERO,
        ));
        let held = Arc::clone(&db);
        let borrower = thread::spawn(move || held.autocommit(|c| count(c, "opening.md")));
        opening_rx.recv_timeout(WAIT).unwrap();
        let (closed_tx, closed_rx) = mpsc::channel();
        let closing = Arc::clone(&db);
        let closer = thread::spawn(move || closed_tx.send(closing.close()).unwrap());
        let pool = db.pool.lock().unwrap();
        let (pool, _) = db
            .changed
            .wait_timeout_while(pool, WAIT, |pool| matches!(pool.status, Status::Open))
            .unwrap();
        assert!(matches!(pool.status, Status::Closing(_)));
        drop(pool);
        assert!(matches!(
            closed_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        assert!(db.autocommit::<_, StoreError>(|_| Ok(())).is_err());
        release_tx.send(()).unwrap();
        closed_rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(borrower.join().unwrap().unwrap(), 0);
        assert!(db.pool.lock().unwrap().idle.is_empty());
        closer.join().unwrap();
    }

    #[test]
    fn close_attempts_all_handles_and_keeps_failures_in_close_order() {
        let file = DatabaseFile::copy_of_schema();
        let db = file.db(0);
        db.autocommit::<_, StoreError>(|_| {
            db.autocommit::<_, StoreError>(|_| db.autocommit::<_, StoreError>(|_| Ok(())))
        })
        .unwrap();
        let mut attempts = 0;
        let failure = db
            .close_with(|connection| {
                close_connection(connection)?;
                attempts += 1;
                match attempts {
                    1 => Err(StoreError::new("first close failed")),
                    2 => Err(StoreError::new("second close failed")),
                    _ => Ok(()),
                }
            })
            .unwrap_err();
        assert_eq!(attempts, 3);
        assert_eq!(failure.to_string(), "first close failed");
        let failure = failure
            .source()
            .unwrap()
            .downcast_ref::<CloseFailure>()
            .unwrap();
        assert_eq!(failure.suppressed.len(), 1);
        assert_eq!(failure.suppressed[0].to_string(), "second close failed");
        assert_eq!(db.close().unwrap_err().to_string(), "first close failed");
    }

    #[test]
    fn initialization_keeps_the_typed_failure_and_suppresses_the_close_failure() {
        let db = AppDb::in_memory(Duration::ZERO).unwrap();
        let failure = db
            .initialize_with(
                |db| {
                    db.autocommit::<_, StoreError>(|c| {
                        c.execute_batch("CREATE TEMP TABLE setup (id INTEGER)")
                            .map_err(store_error)
                    })
                    .unwrap();
                    Err(std::io::Error::other("initialization failed"))
                },
                |db| {
                    db.close_with(|connection| {
                        close_connection(connection)?;
                        Err(StoreError::new("close failed"))
                    })
                },
            )
            .unwrap_err();
        assert_eq!(failure.primary.kind(), std::io::ErrorKind::Other);
        assert_eq!(failure.to_string(), "initialization failed");
        assert_eq!(failure.suppressed.len(), 1);
        assert_eq!(failure.suppressed[0].to_string(), "close failed");
    }

    #[test]
    fn initialization_unwind_closes_the_database_before_resuming() {
        let db = AppDb::in_memory(Duration::ZERO).unwrap();
        let mut closed = false;
        let failure = catch_unwind(AssertUnwindSafe(|| {
            db.initialize_with::<StoreError>(
                |_| panic!("initialization panic"),
                |db| {
                    db.close_with(|connection| {
                        close_connection(connection)?;
                        closed = true;
                        Ok(())
                    })
                },
            )
        }));
        assert_eq!(
            *failure.unwrap_err().downcast::<&str>().unwrap(),
            "initialization panic"
        );
        assert!(closed);
    }

    #[test]
    fn initialization_unwind_logs_each_close_failure_once() {
        let db = AppDb::new(Connection::open_in_memory, Duration::ZERO);
        db.autocommit::<_, StoreError>(|_| {
            db.autocommit::<_, StoreError>(|_| db.autocommit::<_, StoreError>(|_| Ok(())))
        })
        .unwrap();
        let warnings = Warnings::default();
        let _interest_guard = tracing::Dispatch::new(warnings.clone());
        let _ = catch_unwind(AssertUnwindSafe(|| {
            tracing::subscriber::with_default(warnings.clone(), || {
                db.initialize_with::<StoreError>(
                    |_| panic!("initialization panic"),
                    |db| {
                        let mut failures = [
                            StoreError::caused_by(
                                "primary close failed",
                                std::io::Error::other("SQLite detail"),
                            ),
                            StoreError::new("second close failed"),
                            StoreError::new("third close failed"),
                        ]
                        .into_iter();
                        db.close_with(|connection| {
                            close_connection(connection)?;
                            Err(failures.next().unwrap())
                        })
                    },
                )
            })
        }));
        assert_eq!(
            warnings.0.lock().unwrap().as_slice(),
            &[(
                tracing::Level::WARN,
                "failed to close the app database after an initialization panic".into(),
                "primary close failed: SQLite detail; suppressed: second close failed; suppressed: third close failed".into(),
            )]
        );
    }
}
