//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/BeginImmediateSqliteDriver.kt`.

use crate::sqldelight::rows::store_error;

use std::cell::RefCell;
use std::sync::Mutex;
use std::time::Duration;

use plainbase_domain::repository::StoreError;
use rusqlite::{Connection, Statement, TransactionBehavior};

thread_local! {
    // hazard 12: Kotlin's ThreadLocal connection joins every statement on the thread to its open transaction
    // (BeginImmediateSqliteDriver.kt:197-221); this records the open write and refuses a same-thread checkout.
    static WRITING: RefCell<Vec<*const AppDb>> = const { RefCell::new(Vec::new()) };
}

/// Application database connections, opened by the caller and held in an idle pool.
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
/// The opener owns path/URL selection (including temporary and shared-memory lifetimes). It must open the
/// same database every time. Query listeners are intentionally dropped; there are no Rust subscribers.
/// Unlike the pinned SQLDelight fork, this uses rusqlite directly; changes to its transaction and busy-handler
/// defaults still need review on dependency upgrades. The timeout is always explicit, even when it equals
/// xerial's current 3000 ms default, so a driver upgrade cannot silently change the budget.
pub struct AppDb {
    opener: Box<dyn Fn() -> rusqlite::Result<Connection> + Send + Sync>,
    busy_timeout: Duration,
    idle: Mutex<Vec<Connection>>,
}

impl std::fmt::Debug for AppDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppDb").finish_non_exhaustive()
    }
}

// hazard 3, hazard 12: Kotlin keeps query listeners in insertion-ordered maps and sets under a monitor
// (BeginImmediateSqliteDriver.kt:83-107); nothing in Rust subscribes to queries, so there is no order or lock to keep.

impl AppDb {
    pub fn new(
        opener: impl Fn() -> rusqlite::Result<Connection> + Send + Sync + 'static,
        busy_timeout: Duration,
    ) -> Self {
        Self {
            opener: Box::new(opener),
            busy_timeout,
            idle: Mutex::new(Vec::new()),
        }
    }

    /// Runs ordinary statements in autocommit, without taking the transaction's write lock.
    pub fn autocommit<T, E: From<StoreError>>(
        &self,
        body: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let checked = self.checkout()?;
        body(checked.connection())
    }

    /// Commits an `Ok` body, rolls back an `Err` body, and rolls back on unwind before continuing the panic.
    /// A failed rollback replaces the body's error and the connection is discarded, never pooled.
    // hazard 11: Kotlin throws; KtorServer.kt:605-614 contains SQL failures as REST internal_error,
    // PlainbaseMcpServer.kt:346-356 as MCP internal, and AdminCommand.kt:86-97 as unexpected failure.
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
        let mut checked = self.checkout()?;
        WRITING.with(|writing| writing.borrow_mut().push(self));
        checked.guard = Some(WriteGuard(self));

        // hazard 11: BEGIN can succeed before statement close fails. Cleanup must roll back BEFORE releasing
        // the guard/connection, preserving the original BEGIN failure even if that best-effort rollback fails.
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
            // hazard 11: SQLDelight 2.3.2 runs END or ROLLBACK outside its catch; that failure replaces the body's.
            checked.reusable = false;
            return Err(store_error(failure).into());
        }
        outcome
    }

    fn checkout(&self) -> Result<CheckedOut<'_>, StoreError> {
        // hazard 11: Kotlin's close-time `check` (BeginImmediateSqliteDriver.kt:216) throws for a connection closed
        // off its opening thread; a checkout here is a local returned by its own Drop, so that failure cannot occur.
        // hazard 13: Kotlin's ThreadLocals belong to one driver instance; this guard keys on the AppDb's identity.
        if WRITING.with(|writing| writing.borrow().contains(&(self as *const Self))) {
            return Err(StoreError::new(
                "same-thread app database checkout during a write",
            ));
        }
        let pooled = self.idle.lock().unwrap_or_else(|p| p.into_inner()).pop();
        let connection = match pooled {
            Some(connection) => connection,
            None => {
                let mut connection = (self.opener)().map_err(store_error)?;
                connection
                    .busy_timeout(self.busy_timeout)
                    .map_err(store_error)?;
                connection.set_transaction_behavior(TransactionBehavior::Immediate);
                // Keep all 91 labeled statements and both coercion queries across transactions.
                connection.set_prepared_statement_cache_capacity(96);
                // xerial leaves foreign_keys off; never tune journal_mode or other persistent pragmas.
                connection
                    .pragma_update(None, "foreign_keys", false)
                    .map_err(store_error)?;
                connection
            }
        };
        Ok(CheckedOut {
            db: self,
            connection: Some(connection),
            reusable: true,
            guard: None,
        })
    }
}

struct WriteGuard<'a>(&'a AppDb);

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        WRITING.with(|writing| writing.borrow_mut().retain(|db| !std::ptr::eq(*db, self.0)));
    }
}

struct CheckedOut<'a> {
    db: &'a AppDb,
    connection: Option<Connection>,
    reusable: bool,
    guard: Option<WriteGuard<'a>>,
}

impl CheckedOut<'_> {
    fn connection(&self) -> &Connection {
        self.connection.as_ref().expect("checked-out connection")
    }
}

impl Drop for CheckedOut<'_> {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        // hazard 11: Rust unwinding must perform Kotlin's finally cleanup too. A failed rollback can leave
        // a live transaction, so discard it even for memory openers (Kotlin's static connection could retain it).
        // guard drops AFTER this rollback and pool/connection cleanup, on every exit including a failed BEGIN.
        let clean =
            connection.is_autocommit() || connection.execute_batch("ROLLBACK TRANSACTION").is_ok();
        if self.reusable && clean {
            self.db
                .idle
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(connection);
        }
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

    fn recovery_scenario(memory: bool) {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let opens = Arc::new(AtomicUsize::new(0));
        let opened = Arc::clone(&opens);
        let db = AppDb::new(
            move || {
                opened.fetch_add(1, Ordering::Relaxed);
                if memory {
                    let connection = Connection::open_in_memory()?;
                    connection.execute_batch("CREATE TABLE id_map(root TEXT, path TEXT, id BLOB, materialized INTEGER, PRIMARY KEY(root,path))")?;
                    Ok(connection)
                } else {
                    Connection::open(&path)
                }
            },
            Duration::from_millis(3000),
        );
        // The BODY must not run: inject a write immediately after BEGIN and fail finalization, as the JDBC proxy does.
        let first = db.writing::<(), StoreError>(|_| panic!("the first transaction body must not run"), |c, statement| {
            c.execute_batch("INSERT INTO id_map(root, path, id, materialized) VALUES ('main', 'begin-close.md', X'01010101010101010101010101010101', 1)")?;
            statement.finalize()?;
            Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
                Some("synthetic BEGIN statement close failure".into()),
            ))
        }).unwrap_err();
        assert_eq!(first.to_string(), "synthetic BEGIN statement close failure");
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
        assert_eq!(opens.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn should_clean_up_when_the_opened_begin_statement_throws_from_close_on_threaded_manager() {
        recovery_scenario(false);
    }

    #[test]
    fn should_clean_up_when_the_opened_begin_statement_throws_from_close_on_static_manager() {
        recovery_scenario(true);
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
}
