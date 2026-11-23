//! Port of `server/src/main/kotlin/com/plainbase/frameworks/search/SearchDb.kt`.

use crate::sqldelight::rows::store_error;

use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use plainbase_domain::repository::StoreError;
use rusqlite::{Connection, OptionalExtension};

/// Test seam for metadata reads, connection setup and cleanup failures. Access blocks receive the SQLite connection;
/// setup and close remain interceptable so acquisition failures can exercise real resource cleanup.
/// Shared failures preserve Kotlin throwable identity when setup and cleanup fail with the same object.
pub trait SearchDbConnection: Send {
    fn connection(&self) -> &Connection;

    fn execute(&self, sql: &str) -> Result<(), Arc<StoreError>> {
        self.connection()
            .execute_batch(sql)
            .map_err(|failure| Arc::new(store_error(failure)))
    }

    fn read_schema_version(&self) -> Result<Option<String>, rusqlite::Error> {
        query_value(
            self.connection(),
            "SELECT value FROM search_meta WHERE key='schema_version'",
        )
    }

    fn close(self: Box<Self>) -> Result<(), Arc<StoreError>>;
}

impl SearchDbConnection for Connection {
    fn connection(&self) -> &Connection {
        self
    }

    fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
        Connection::close(*self).map_err(|(_, failure)| Arc::new(store_error(failure)))
    }
}

/// Rust's error source chain retains the primary failure and the ordered JDBC suppressed failures.
/// The outer StoreError keeps the primary message, without an early conversion to ServiceError.
#[derive(Debug, thiserror::Error)]
#[error("{primary}")]
pub struct SearchDbCleanupFailure {
    #[source]
    pub primary: Arc<StoreError>,
    pub suppressed: Vec<Arc<StoreError>>,
}

impl SearchDbCleanupFailure {
    fn new(primary: Arc<StoreError>) -> Self {
        Self {
            primary,
            suppressed: Vec::new(),
        }
    }

    fn suppress(&mut self, failure: Arc<StoreError>) {
        // Compare shared failure identity to prevent self-suppression, as the JVM server does.
        if !Arc::ptr_eq(&self.primary, &failure) {
            self.suppressed.push(failure);
        }
    }

    fn into_store_error(self) -> StoreError {
        store_error(self)
    }
}

impl From<StoreError> for SearchDbCleanupFailure {
    fn from(failure: StoreError) -> Self {
        Self::new(Arc::new(failure))
    }
}

struct AcquiredConnection(Option<Box<dyn SearchDbConnection>>);

impl AcquiredConnection {
    fn get(&self) -> &dyn SearchDbConnection {
        // open_connection is the only constructor and always stores Some; only consuming close and Drop take it.
        self.0.as_deref().expect("connection has not been closed")
    }

    fn close(mut self) -> Result<(), Arc<StoreError>> {
        // Consuming self means neither close nor Drop has run yet, so the handle is still present.
        self.0
            .take()
            .expect("connection has not been closed")
            .close()
    }
}

impl Drop for AcquiredConnection {
    fn drop(&mut self) {
        // Unwinding construction or dropping an unclosed owner must still release real handles.
        if let Some(connection) = self.0.take() {
            match catch_unwind(AssertUnwindSafe(|| connection.close())) {
                Ok(Err(failure)) => log_cleanup(
                    &failure,
                    "closing a partially constructed search.db connection failed",
                ),
                Err(_) => {
                    tracing::warn!("closing a search.db connection panicked during unwinding")
                }
                Ok(Ok(())) => {}
            }
        }
    }
}

/// Raw SQLite access to derived search state. SQLDelight is deliberately absent: there are no
/// domain types to map here. There are no migrations: a schema-version mismatch
/// drops and recreates every user table, then the next index sync repopulates from engine truth.
/// Deleting search.db is therefore self-healing, without making it an authority for page content.
///
/// One serialized writer and four borrowed readers bound query concurrency. WAL and a per-connection
/// busy timeout let readers see complete snapshots during writes. Blocks run on the calling thread;
/// the serving layer must dispatch blocking search work before entering this synchronous boundary.
pub struct SearchDb {
    writer: Mutex<Option<AcquiredConnection>>,
    readers: Mutex<ReaderPool>,
    reader_returned: Condvar,
}

struct ReaderPool {
    connections: VecDeque<AcquiredConnection>,
    borrowers: HashMap<std::thread::ThreadId, usize>,
    closed: bool,
}

impl std::fmt::Debug for SearchDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchDb").finish_non_exhaustive()
    }
}

impl SearchDb {
    /// Section text and heading IDs are renderer output, so renderer changes also invalidate the index.
    /// Bump on schema or indexing-semantics changes: derived state is dropped and recreated, never migrated.
    pub const SCHEMA_VERSION: i32 = 4;
    pub const READER_POOL_SIZE: usize = 4;
    pub const BUSY_TIMEOUT_MS: u64 = 5_000;

    pub fn new(path: &Path) -> Result<Self, StoreError> {
        Self::with_connection_opener(path, |path| {
            Connection::open(path)
                .map(|connection| Box::new(connection) as Box<dyn SearchDbConnection>)
                .map_err(|failure| Arc::new(store_error(failure)))
        })
    }

    /// Test seam for injecting connection acquisition, setup and cleanup failures.
    pub fn with_connection_opener(
        path: &Path,
        mut connection_opener: impl FnMut(&Path) -> Result<Box<dyn SearchDbConnection>, Arc<StoreError>>,
    ) -> Result<Self, StoreError> {
        // Create only the parent directories; native Path preserves filesystem names.
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)
                .map_err(|failure| StoreError::caused_by(failure.to_string(), failure))?;
        }
        let mut acquired = VecDeque::new();
        let construction = (|| {
            acquired.push_back(open_connection(path, &mut connection_opener)?);
            ensure_schema(acquired[0].get())?;
            for _ in 0..Self::READER_POOL_SIZE {
                acquired.push_back(open_connection(path, &mut connection_opener)?);
            }
            Ok::<_, SearchDbCleanupFailure>(())
        })();
        if let Err(mut failure) = construction {
            // Close each earlier acquisition once, in acquisition order, and keep the
            // construction failure primary even when cleanup also fails.
            for connection in acquired {
                if let Err(cleanup) = connection.close() {
                    log_cleanup(
                        &cleanup,
                        "closing a partially constructed search.db connection failed",
                    );
                    failure.suppress(cleanup);
                }
            }
            return Err(failure.into_store_error());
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

    /// Runs the block on the single serialized writer connection.
    // The engine takes the writer lock only at entry, never recursively. Recover poisoned locks
    // to match the JVM server's monitor, which is released without poisoning when a block throws.
    pub fn write<T, E: From<StoreError>>(
        &self,
        block: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let writer = writer
            .as_ref()
            .ok_or_else(|| E::from(StoreError::new("Connection is closed")))?;
        block(writer.get().connection())
    }

    /// Borrows a reader, waiting without a timeout while all four are in use.
    /// Returns an error when shutdown has begun.
    pub fn read<T, E: From<StoreError>>(
        &self,
        block: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let loan = ReaderLoan {
            db: self,
            connection: Some(self.take_reader()?),
        };
        // The loan returns the reader on both Err and unwinding, as the JVM server's finally cleanup does.
        // It is built with Some just above, and only Drop removes it, after this borrow ends.
        block(
            loan.connection
                .as_ref()
                .expect("borrowed reader")
                .get()
                .connection(),
        )
    }

    fn take_reader(&self) -> Result<AcquiredConnection, StoreError> {
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if readers.closed {
                return Err(StoreError::new("Connection is closed"));
            }
            if let Some(connection) = readers.connections.pop_front() {
                *readers
                    .borrowers
                    .entry(std::thread::current().id())
                    .or_default() += 1;
                return Ok(connection);
            }
            readers = self
                .reader_returned
                .wait(readers)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Joins every borrowed reader, then closes the writer under its serialization lock.
    pub fn close(&self) -> Result<(), StoreError> {
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        if readers.borrowers.contains_key(&std::thread::current().id()) {
            return Err(StoreError::new(
                "cannot close search database inside a read",
            ));
        }
        if readers.closed {
            return Err(StoreError::new("Connection is closed"));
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
        // A failed reader close must not skip later readers or the writer; the first
        // failure remains primary and later distinct failures are retained in close order.
        match primary {
            None => Ok(()),
            Some(failure) => Err(failure.into_store_error()),
        }
    }
}

struct ReaderLoan<'a> {
    db: &'a SearchDb,
    connection: Option<AcquiredConnection>,
}

impl Drop for ReaderLoan<'_> {
    fn drop(&mut self) {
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

fn collect_close_failure(
    primary: &mut Option<SearchDbCleanupFailure>,
    result: Result<(), Arc<StoreError>>,
) {
    if let Err(failure) = result {
        match primary {
            Some(primary) => primary.suppress(failure),
            None => *primary = Some(SearchDbCleanupFailure::new(failure)),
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

fn open_connection(
    path: &Path,
    opener: &mut impl FnMut(&Path) -> Result<Box<dyn SearchDbConnection>, Arc<StoreError>>,
) -> Result<AcquiredConnection, SearchDbCleanupFailure> {
    let connection = AcquiredConnection(Some(opener(path).map_err(SearchDbCleanupFailure::new)?));
    // A rebuild prepares 19 distinct statements, exceeding rusqlite's default cache of 16.
    connection
        .get()
        .connection()
        .set_prepared_statement_cache_capacity(19);
    let setup = (|| {
        connection.get().execute("PRAGMA journal_mode=WAL")?;
        connection.get().execute(&format!(
            "PRAGMA busy_timeout={}",
            SearchDb::BUSY_TIMEOUT_MS
        ))?;
        // The bundled SQLite build turns foreign keys on; xerial leaves them off.
        connection.get().execute("PRAGMA foreign_keys=OFF")
    })();
    match setup {
        Ok(()) => Ok(connection),
        Err(primary) => {
            let mut failure = SearchDbCleanupFailure::new(primary);
            if let Err(cleanup) = connection.close() {
                log_cleanup(
                    &cleanup,
                    "closing a failed search.db connection setup failed",
                );
                failure.suppress(cleanup);
            }
            Err(failure)
        }
    }
}

fn ensure_schema(connection: &dyn SearchDbConnection) -> Result<(), SearchDbCleanupFailure> {
    let recorded = match connection.read_schema_version() {
        Ok(recorded) => recorded,
        Err(failure)
            if matches!(
                failure.sqlite_error_code(),
                Some(
                    rusqlite::ErrorCode::DatabaseBusy
                        | rusqlite::ErrorCode::DatabaseLocked
                        | rusqlite::ErrorCode::SystemIoFailure
                        | rusqlite::ErrorCode::DatabaseCorrupt
                        | rusqlite::ErrorCode::NotADatabase
                )
            ) =>
        {
            return Err(store_error(failure).into());
        }
        Err(_) => None,
    };
    if recorded.as_deref() == Some(&SearchDb::SCHEMA_VERSION.to_string()) {
        return Ok(());
    }
    if let Some(recorded) = recorded {
        tracing::info!(
            "search.db schema_version {recorded} != {} - dropping and recreating (derived state never migrates)",
            SearchDb::SCHEMA_VERSION
        );
    }
    drop_all_tables(connection)?;
    create_schema(connection)
}

/// FTS5 shadow tables can refuse direct DROP but vanish with their virtual table. Keep making
/// passes until every user table is gone, refusing a reset that cannot make progress.
fn drop_all_tables(connection: &dyn SearchDbConnection) -> Result<(), SearchDbCleanupFailure> {
    loop {
        // Retain SQLite's query order without adding an ORDER BY; shadow tables may need
        // another pass after their owning virtual table has been dropped.
        let tables = connection
            .connection()
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(store_error)?;
        if tables.is_empty() {
            return Ok(());
        }
        let dropped = tables
            .iter()
            .filter(|table| {
                connection
                    .execute(&format!("DROP TABLE \"{}\"", table.replace('"', "\"\"")))
                    .is_ok()
            })
            .count();
        if dropped == 0 {
            return Err(StoreError::new(format!(
                "search.db schema reset made no progress; remaining tables: [{}]",
                tables.join(", ")
            ))
            .into());
        }
    }
}

fn create_schema(connection: &dyn SearchDbConnection) -> Result<(), SearchDbCleanupFailure> {
    transaction(connection.connection(), || {
        let statements = [
            "CREATE TABLE search_meta(key TEXT PRIMARY KEY, value TEXT)",
            "CREATE TABLE search_page(generation INTEGER NOT NULL, page_id BLOB NOT NULL,
                                     content_hash TEXT NOT NULL, root TEXT NOT NULL, path TEXT NOT NULL,
                                     PRIMARY KEY(generation, root, page_id))",
            // root belongs only on metadata tables: indexing it in FTS would make root names
            // matchable. Search reads section_doc.root and rejects stale-root hits during assembly.
            "CREATE TABLE section_doc(doc_id INTEGER PRIMARY KEY, generation INTEGER NOT NULL,
                                     page_id BLOB NOT NULL, root TEXT NOT NULL, heading_id TEXT, status TEXT NOT NULL)",
            "CREATE INDEX section_doc_gen_page ON section_doc(generation, root, page_id)",
            // heading is the section's own heading text, never its breadcrumb.
            "CREATE VIRTUAL TABLE section_fts USING fts5(
                title, heading, body, tags, aliases, owner,
                tokenize = 'unicode61 remove_diacritics 1'
            )",
            // Trigram substring rescue covers CJK runs unicode61 cannot match; the provider
            // consults it only when the primary MATCH has no hits.
            "CREATE VIRTUAL TABLE section_trigram USING fts5(title, body, tokenize = 'trigram')",
        ];
        for statement in statements {
            connection
                .execute(statement)
                .map_err(SearchDbCleanupFailure::new)?;
        }
        connection
            .execute(&format!(
                "INSERT INTO search_meta(key, value) VALUES ('schema_version', '{}')",
                SearchDb::SCHEMA_VERSION
            ))
            .map_err(SearchDbCleanupFailure::new)?;
        connection
            .execute("INSERT INTO search_meta(key, value) VALUES ('active_generation', '0')")
            .map_err(SearchDbCleanupFailure::new)
    })
}

fn query_value(connection: &Connection, sql: &str) -> Result<Option<String>, rusqlite::Error> {
    connection
        .query_row(sql, [], |row| {
            // Metadata uses the same JDBC storage-class conversion as repository columns.
            crate::sqldelight::rows::optional_text(connection, row, row.as_ref().column_name(0)?)
        })
        .optional()
        .map(Option::flatten)
}

/// A DEFERRED transaction establishes its WAL snapshot at the first statement. Commits on success
/// and rolls back on failure. Rollback or autocommit-restoration failures replace the original failure.
pub fn transaction<T, E: From<StoreError>>(
    connection: &Connection,
    block: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    connection
        .execute_batch("BEGIN DEFERRED")
        .map_err(store_error)?;
    // Match the JVM server's cleanup: restore autoCommit even after a failed body, commit or rollback;
    // a failed rollback replaces the body failure, and a failed restoration replaces either.
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let result = block().and_then(|value| {
            connection.execute_batch("COMMIT").map_err(store_error)?;
            Ok(value)
        });
        match result {
            Ok(value) => Ok(value),
            Err(failure) => {
                connection.execute_batch("ROLLBACK").map_err(store_error)?;
                Err(failure)
            }
        }
    }));
    let outcome = match outcome {
        Ok(result) => Ok(result),
        Err(panic) => match connection.execute_batch("ROLLBACK").map_err(store_error) {
            Ok(()) => Err(panic),
            Err(failure) => Ok(Err(E::from(failure))),
        },
    };
    // xerial setAutoCommit(true) commits a transaction still open after a failed rollback.
    if !connection.is_autocommit() {
        connection.execute_batch("COMMIT").map_err(store_error)?;
    }
    match outcome {
        Ok(result) => result,
        Err(panic) => resume_unwind(panic),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn wrong_shaped_metadata_is_rebuilt_at_startup() {
        let fixture = Fixture::new();
        let connection = Connection::open(fixture.path()).unwrap();
        connection.execute_batch("CREATE TABLE search_meta(wrong TEXT); CREATE TABLE retained(value TEXT); INSERT INTO retained VALUES ('keep')").unwrap();
        let db = SearchDb::new(&fixture.path()).unwrap();
        assert_eq!(
            query_value(
                &connection,
                "SELECT value FROM search_meta WHERE key='schema_version'"
            )
            .unwrap(),
            Some(SearchDb::SCHEMA_VERSION.to_string())
        );
        connection
            .prepare("SELECT page_id FROM search_page")
            .unwrap();
        assert!(
            connection
                .query_row(
                    "SELECT name FROM sqlite_master WHERE name='retained'",
                    [],
                    |row| row.get::<_, String>(0)
                )
                .optional()
                .unwrap()
                .is_none()
        );
        db.close().unwrap();
    }

    #[test]
    fn metadata_read_failures_propagate_without_attempting_drops() {
        struct MetadataReadFailure {
            real: Connection,
            code: i32,
            drops: AtomicUsize,
        }

        impl SearchDbConnection for MetadataReadFailure {
            fn connection(&self) -> &Connection {
                &self.real
            }

            fn read_schema_version(&self) -> Result<Option<String>, rusqlite::Error> {
                Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(self.code),
                    None,
                ))
            }

            fn execute(&self, sql: &str) -> Result<(), Arc<StoreError>> {
                if sql.starts_with("DROP TABLE") {
                    self.drops.fetch_add(1, Ordering::SeqCst);
                }
                self.real
                    .execute_batch(sql)
                    .map_err(|failure| Arc::new(store_error(failure)))
            }

            fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
                Box::new(self.real).close()
            }
        }

        for code in [
            rusqlite::ffi::SQLITE_BUSY,
            rusqlite::ffi::SQLITE_LOCKED,
            rusqlite::ffi::SQLITE_IOERR_READ,
            rusqlite::ffi::SQLITE_CORRUPT,
            rusqlite::ffi::SQLITE_NOTADB,
        ] {
            let connection = MetadataReadFailure {
                real: Connection::open_in_memory().unwrap(),
                code,
                drops: AtomicUsize::new(0),
            };
            connection
                .real
                .execute_batch("CREATE TABLE retained(value TEXT)")
                .unwrap();
            let result = ensure_schema(&connection);
            assert_eq!(connection.drops.load(Ordering::SeqCst), 0, "code {code}");
            let failure = result.unwrap_err();
            let actual = failure
                .primary
                .source()
                .unwrap()
                .downcast_ref::<rusqlite::Error>()
                .unwrap();
            assert_eq!(actual.sqlite_error().unwrap().extended_code, code);
            connection.real.prepare("SELECT * FROM retained").unwrap();
        }
    }

    #[test]
    fn read_after_close_returns_an_error_without_waiting() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        db.close().unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || tx.send(db.read::<_, StoreError>(|_| Ok(()))).unwrap());
        let result = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("read after close blocked");
        worker.join().unwrap();
        assert_eq!(result.unwrap_err().to_string(), "Connection is closed");
    }

    #[test]
    fn close_inside_read_returns_an_error_and_keeps_the_database_open() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let result = db.read::<_, StoreError>(|_| db.close());
            tx.send(result).unwrap();
            db.read::<_, StoreError>(|_| Ok(())).unwrap();
            db.close().unwrap();
        });
        let result = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("close inside read blocked");
        worker.join().unwrap();
        assert_eq!(
            result.unwrap_err().to_string(),
            "cannot close search database inside a read"
        );
    }

    #[test]
    fn real_metadata_retains_fraction_and_exponent_formatting() {
        let connection = Connection::open_in_memory().unwrap();
        // SQLite's own text, which JDBC getString returns to the JVM server.
        for (literal, expected) in [("3.0", "3.0"), ("1e20", "1.0e+20"), ("1e-7", "1.0e-07")] {
            assert_eq!(
                query_value(&connection, &format!("SELECT {literal} AS value"))
                    .unwrap()
                    .as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn search_connections_keep_nineteen_statements_cached() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        let check = |c: &Connection| -> Result<(), StoreError> {
            for n in 0..19 {
                c.prepare_cached(&format!("SELECT {n}"))
                    .unwrap()
                    .query_row([], |_| Ok(()))
                    .unwrap();
            }
            for n in 0..19 {
                assert_eq!(
                    c.prepare_cached(&format!("SELECT {n}"))
                        .unwrap()
                        .get_status(rusqlite::StatementStatus::Run),
                    1,
                    "cached statement {n}"
                );
            }
            Ok(())
        };
        db.write(check).unwrap();
        for _ in 0..SearchDb::READER_POOL_SIZE {
            db.read(check).unwrap();
        }
        db.close().unwrap();
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let directory = std::env::temp_dir().join(format!(
                "plainbase-searchdb-construction-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn path(&self) -> PathBuf {
            self.0.join("search.db")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct Faults {
        statement: Option<(&'static str, Arc<StoreError>)>,
        close: Option<Arc<StoreError>>,
    }

    #[derive(Default)]
    struct CloseRecord {
        count: AtomicUsize,
        closed: AtomicBool,
    }

    struct RecordingConnection {
        real: Connection,
        record: Arc<CloseRecord>,
        faults: Faults,
    }

    impl SearchDbConnection for RecordingConnection {
        fn connection(&self) -> &Connection {
            &self.real
        }

        fn execute(&self, sql: &str) -> Result<(), Arc<StoreError>> {
            if let Some((prefix, failure)) = &self.faults.statement
                && sql.starts_with(prefix)
            {
                return Err(Arc::clone(failure));
            }
            self.real
                .execute_batch(sql)
                .map_err(|failure| Arc::new(store_error(failure)))
        }

        fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
            self.record.count.fetch_add(1, Ordering::SeqCst);
            self.real
                .close()
                .map_err(|(_, failure)| Arc::new(store_error(failure)))?;
            self.record.closed.store(true, Ordering::SeqCst);
            match self.faults.close {
                None => Ok(()),
                Some(failure) => Err(failure),
            }
        }
    }

    fn failure(message: &str) -> Arc<StoreError> {
        Arc::new(StoreError::new(message))
    }

    fn recording_db(
        path: &Path,
        faults: Vec<Faults>,
    ) -> (Result<SearchDb, StoreError>, Vec<Arc<CloseRecord>>) {
        let mut records = Vec::new();
        let mut connections = VecDeque::new();
        for faults in faults {
            let record = Arc::new(CloseRecord::default());
            connections.push_back(Box::new(RecordingConnection {
                real: Connection::open(path).unwrap(),
                record: Arc::clone(&record),
                faults,
            }) as Box<dyn SearchDbConnection>);
            records.push(record);
        }
        let result = SearchDb::with_connection_opener(path, |_| {
            Ok(connections
                .pop_front()
                .expect("one injected connection per open"))
        });
        (result, records)
    }

    fn construction_error(result: Result<SearchDb, StoreError>) -> StoreError {
        match result {
            Ok(_) => panic!("expected construction to fail"),
            Err(failure) => failure,
        }
    }

    fn cleanup_failure(failure: &StoreError) -> &SearchDbCleanupFailure {
        failure
            .source()
            .unwrap()
            .downcast_ref::<SearchDbCleanupFailure>()
            .unwrap()
    }

    fn assert_closed_once(records: &[Arc<CloseRecord>]) {
        for record in records {
            assert_eq!(record.count.load(Ordering::SeqCst), 1);
            assert!(record.closed.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn should_preserve_a_create_table_failure_and_close_the_acquired_writer_exactly_once() {
        let fixture = Fixture::new();
        let primary = failure("create search_meta failed");
        let cleanup = failure("writer close failed");
        let (result, records) = recording_db(
            &fixture.path(),
            vec![Faults {
                statement: Some(("CREATE TABLE search_meta", Arc::clone(&primary))),
                close: Some(Arc::clone(&cleanup)),
            }],
        );
        let actual = construction_error(result);
        let actual = cleanup_failure(&actual);
        assert!(Arc::ptr_eq(&actual.primary, &primary));
        assert_closed_once(&records);
        assert_eq!(actual.suppressed.len(), 1);
        assert!(Arc::ptr_eq(&actual.suppressed[0], &cleanup));
    }

    #[test]
    fn outer_cleanup_preserves_its_primary_close_failure_and_closes_later_readers() {
        let fixture = Fixture::new();
        let primary = failure("reader PRAGMA failed");
        let (result, records) = recording_db(
            &fixture.path(),
            vec![
                Faults {
                    close: Some(Arc::clone(&primary)),
                    ..Faults::default()
                },
                Faults::default(),
                Faults {
                    statement: Some(("PRAGMA journal_mode=WAL", Arc::clone(&primary))),
                    ..Faults::default()
                },
            ],
        );
        let actual = construction_error(result);
        let actual = cleanup_failure(&actual);
        assert!(Arc::ptr_eq(&actual.primary, &primary));
        assert_closed_once(&records);
        assert!(actual.suppressed.is_empty());
    }

    #[test]
    fn failed_reader_cleanup_preserves_its_primary_when_its_real_close_throws_the_same_instance() {
        let fixture = Fixture::new();
        let primary = failure("reader PRAGMA failed");
        let (result, records) = recording_db(
            &fixture.path(),
            vec![
                Faults::default(),
                Faults::default(),
                Faults {
                    statement: Some(("PRAGMA journal_mode=WAL", Arc::clone(&primary))),
                    close: Some(Arc::clone(&primary)),
                },
            ],
        );
        let actual = construction_error(result);
        let actual = cleanup_failure(&actual);
        assert!(Arc::ptr_eq(&actual.primary, &primary));
        assert_closed_once(&records);
        assert!(actual.suppressed.is_empty());
    }

    #[test]
    fn should_close_a_real_connection_when_pragma_setup_fails_immediately_after_acquisition() {
        let fixture = Fixture::new();
        let primary = failure("journal mode failed");
        let cleanup = failure("connection close failed");
        let (result, records) = recording_db(
            &fixture.path(),
            vec![Faults {
                statement: Some(("PRAGMA journal_mode=WAL", Arc::clone(&primary))),
                close: Some(Arc::clone(&cleanup)),
            }],
        );
        let actual = construction_error(result);
        let actual = cleanup_failure(&actual);
        assert!(Arc::ptr_eq(&actual.primary, &primary));
        assert_closed_once(&records);
        assert_eq!(actual.suppressed.len(), 1);
        assert!(Arc::ptr_eq(&actual.suppressed[0], &cleanup));
    }

    fn check_full_close(primary_text: &str, second_text: &str, writer_text: &str) {
        let fixture = Fixture::new();
        let primary = failure(primary_text);
        let second = failure(second_text);
        let writer = failure(writer_text);
        let (result, records) = recording_db(
            &fixture.path(),
            vec![
                Faults {
                    close: Some(Arc::clone(&writer)),
                    ..Faults::default()
                },
                Faults {
                    close: Some(Arc::clone(&primary)),
                    ..Faults::default()
                },
                Faults {
                    close: Some(Arc::clone(&second)),
                    ..Faults::default()
                },
                Faults::default(),
                Faults::default(),
            ],
        );
        let db = result.unwrap();
        let actual = db.close().unwrap_err();
        let actual = cleanup_failure(&actual);
        assert!(Arc::ptr_eq(&actual.primary, &primary));
        assert_closed_once(&records);
        assert_eq!(actual.suppressed.len(), 2);
        assert!(Arc::ptr_eq(&actual.suppressed[0], &second));
        assert!(Arc::ptr_eq(&actual.suppressed[1], &writer));
    }

    #[test]
    fn should_close_every_fully_constructed_connection_when_one_reader_close_fails() {
        check_full_close(
            "first reader close failed",
            "second reader close failed",
            "writer close failed",
        );
    }

    #[test]
    fn a_later_reader_setup_failure_closes_every_acquired_connection_exactly_once_in_the_native_image()
     {
        let fixture = Fixture::new();
        let primary = failure("native reader PRAGMA failed");
        let (result, records) = recording_db(
            &fixture.path(),
            vec![
                Faults::default(),
                Faults::default(),
                Faults {
                    statement: Some(("PRAGMA journal_mode=WAL", Arc::clone(&primary))),
                    ..Faults::default()
                },
            ],
        );
        let actual = construction_error(result);
        assert!(Arc::ptr_eq(&cleanup_failure(&actual).primary, &primary));
        assert_closed_once(&records);
    }

    #[test]
    fn a_fully_constructed_close_failure_does_not_skip_later_jdbc_connections_in_the_native_image()
    {
        check_full_close(
            "native reader close failed",
            "native second reader close failed",
            "native writer close failed",
        );
    }

    #[test]
    fn close_blocks_until_a_borrowed_reader_returns() {
        let fixture = Fixture::new();
        let (result, records) = recording_db(
            &fixture.path(),
            (0..=SearchDb::READER_POOL_SIZE)
                .map(|_| Faults::default())
                .collect(),
        );
        let db = result.unwrap();
        let (borrowed_tx, borrowed_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (closed_tx, closed_rx) = mpsc::channel();
        thread::scope(|scope| {
            let borrowed_db = &db;
            let reader = scope.spawn(move || {
                borrowed_db
                    .read(|_| {
                        borrowed_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        Ok::<_, StoreError>(())
                    })
                    .unwrap();
            });
            borrowed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let closer = scope.spawn(|| closed_tx.send(db.close()).unwrap());
            // The three idle readers have actually closed before testing the outstanding loan.
            let deadline = Instant::now() + Duration::from_secs(5);
            while records[4].count.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
                thread::yield_now();
            }
            let idle_closed = records[4].count.load(Ordering::SeqCst) == 1;
            let before_release = closed_rx.recv_timeout(Duration::from_millis(100));
            let writer_still_open = !records[0].closed.load(Ordering::SeqCst);
            // Always release before assertions, so a failing mutation cannot hang the worker.
            release_tx.send(()).unwrap();
            reader.join().unwrap();
            closer.join().unwrap();
            assert!(idle_closed, "close never reached the borrowed reader wait");
            assert!(
                matches!(before_release, Err(mpsc::RecvTimeoutError::Timeout)),
                "close skipped a borrowed reader"
            );
            assert!(
                writer_still_open,
                "writer closed before the borrowed reader returned"
            );
            closed_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
        });
        assert_closed_once(&records);
    }

    fn read_string(connection: &Connection, sql: &str) -> Result<String, StoreError> {
        query_value(connection, sql)
            .map_err(store_error)
            .map(Option::unwrap)
    }

    #[test]
    fn every_connection_uses_wal_and_the_5000_ms_busy_timeout() {
        let fixture = Fixture::new();
        let db = SearchDb::with_connection_opener(&fixture.path(), |path| {
            let connection = Connection::open(path).unwrap();
            connection.busy_timeout(Duration::from_millis(1)).unwrap();
            Ok(Box::new(connection))
        })
        .unwrap();
        let check = |connection: &Connection| -> Result<(), StoreError> {
            assert_eq!(read_string(connection, "PRAGMA journal_mode")?, "wal");
            assert_eq!(read_string(connection, "PRAGMA busy_timeout")?, "5000");
            Ok(())
        };
        db.write(check).unwrap();
        for _ in 0..SearchDb::READER_POOL_SIZE {
            db.read(check).unwrap();
        }
        db.close().unwrap();
    }

    #[test]
    fn every_connection_has_foreign_keys_disabled_including_injected_connections() {
        for injected in [false, true] {
            let fixture = Fixture::new();
            let db = if injected {
                SearchDb::with_connection_opener(&fixture.path(), |path| {
                    let connection = Connection::open(path).unwrap();
                    connection.execute_batch("PRAGMA foreign_keys=ON").unwrap();
                    Ok(Box::new(connection))
                })
            } else {
                SearchDb::new(&fixture.path())
            }
            .unwrap();
            let check = |connection: &Connection| -> Result<(), StoreError> {
                assert_eq!(read_string(connection, "PRAGMA foreign_keys")?, "0");
                Ok(())
            };
            db.write(check).unwrap();
            for _ in 0..SearchDb::READER_POOL_SIZE {
                db.read(check).unwrap();
            }
            db.close().unwrap();
        }
    }

    #[test]
    fn construction_rebuilds_a_foreign_file_with_cyclic_references() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "PRAGMA foreign_keys=OFF;
                 CREATE TABLE a(id INTEGER PRIMARY KEY, b_id REFERENCES b(id));
                 CREATE TABLE b(id INTEGER PRIMARY KEY, a_id REFERENCES a(id));
                 INSERT INTO a VALUES(1, 1);
                 INSERT INTO b VALUES(1, 1);",
            )
            .unwrap();
        connection.close().unwrap();

        let db = SearchDb::new(&path).unwrap();
        db.read(|connection| -> Result<(), StoreError> {
            assert_eq!(
                read_string(
                    connection,
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('a', 'b')"
                )?,
                "0"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN
                     ('search_meta', 'search_page', 'section_doc', 'section_fts', 'section_trigram')"
                )?,
                "5"
            );
            Ok(())
        })
        .unwrap();
        db.close().unwrap();
    }

    fn populated_search_db(path: &Path) -> SearchDb {
        let db = SearchDb::new(path).unwrap();
        db.write(|connection| {
            connection.execute_batch(
                "CREATE TABLE \"foreign\"\"table\"(value TEXT);
                 INSERT INTO search_page VALUES(0, X'01', 'hash', 'main', 'page.md');
                 INSERT INTO section_doc(doc_id, generation, page_id, root, heading_id, status)
                 VALUES(1, 0, X'01', 'main', 'own-heading', 'active');
                 INSERT INTO section_fts(title, heading, body) VALUES('Café', 'Own heading', '中文搜索');
                 INSERT INTO section_trigram(title, body) VALUES('Café', '中文搜索');"
            ).map_err(store_error)
        }).unwrap();
        db
    }

    #[test]
    fn schema_reset_drops_foreign_quoted_and_fts_shadow_tables_and_matching_version_preserves_data()
    {
        let fixture = Fixture::new();
        let path = fixture.path();
        let db = populated_search_db(&path);
        db.close().unwrap();
        let db = SearchDb::new(&path).unwrap();
        db.read(|connection| -> Result<(), StoreError> {
            assert_eq!(
                read_string(connection, "SELECT count(*) FROM search_page")?,
                "1"
            );
            assert_eq!(
                read_string(connection, "SELECT count(*) FROM section_doc")?,
                "1"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT heading_id FROM section_doc WHERE doc_id=1"
                )?,
                "own-heading"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT count(*) FROM section_fts WHERE section_fts MATCH 'cafe'"
                )?,
                "1"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT count(*) FROM section_trigram WHERE section_trigram MATCH '文搜索'"
                )?,
                "1"
            );
            Ok(())
        })
        .unwrap();
        db.write(|connection| {
            connection
                .execute_batch("UPDATE search_meta SET value='999' WHERE key='schema_version'")
                .map_err(store_error)
        })
        .unwrap();
        db.close().unwrap();
        let db = SearchDb::new(&path).unwrap();
        db.read(|connection| -> Result<(), StoreError> {
            assert_eq!(
                read_string(connection, "SELECT count(*) FROM search_page")?,
                "0"
            );
            assert_eq!(
                read_string(connection, "SELECT count(*) FROM section_doc")?,
                "0"
            );
            assert_eq!(
                read_string(connection, "SELECT count(*) FROM section_fts")?,
                "0"
            );
            assert_eq!(
                read_string(connection, "SELECT count(*) FROM section_trigram")?,
                "0"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT value FROM search_meta WHERE key='schema_version'"
                )?,
                "4"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT value FROM search_meta WHERE key='active_generation'"
                )?,
                "0"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT count(*) FROM sqlite_master WHERE name='foreign\"table'"
                )?,
                "0"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT count(*) FROM pragma_table_info('section_fts') WHERE name='root'"
                )?,
                "0"
            );
            Ok(())
        })
        .unwrap();
        db.close().unwrap();
    }

    #[test]
    fn version_three_renderer_state_is_recreated_on_reopen() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let db = populated_search_db(&path);
        db.write(|connection| {
            connection
                .execute_batch(
                    "UPDATE search_meta SET value='3' WHERE key='schema_version';
                     UPDATE search_meta SET value='1' WHERE key='active_generation';
                     UPDATE search_page SET generation=1;
                     UPDATE section_doc SET generation=1;",
                )
                .map_err(store_error)
        })
        .unwrap();
        db.close().unwrap();

        let connection = Connection::open(&path).unwrap();
        for table in [
            "section_doc",
            "search_page",
            "section_fts",
            "section_trigram",
        ] {
            assert_eq!(
                read_string(&connection, &format!("SELECT count(*) FROM {table}")).unwrap(),
                "1",
                "populated version-3 {table}"
            );
        }
        assert_eq!(
            read_string(
                &connection,
                "SELECT value FROM search_meta WHERE key='schema_version'"
            )
            .unwrap(),
            "3"
        );
        assert_eq!(
            read_string(
                &connection,
                "SELECT value FROM search_meta WHERE key='active_generation'"
            )
            .unwrap(),
            "1"
        );
        connection.close().unwrap();

        let db = SearchDb::new(&path).unwrap();
        db.read(|connection| -> Result<(), StoreError> {
            for table in [
                "section_doc",
                "search_page",
                "section_fts",
                "section_trigram",
            ] {
                assert_eq!(
                    read_string(connection, &format!("SELECT count(*) FROM {table}"))?,
                    "0",
                    "recreated {table}"
                );
            }
            assert_eq!(
                read_string(
                    connection,
                    "SELECT value FROM search_meta WHERE key='active_generation'"
                )?,
                "0"
            );
            assert_eq!(
                read_string(
                    connection,
                    "SELECT value FROM search_meta WHERE key='schema_version'"
                )?,
                "4"
            );
            Ok(())
        })
        .unwrap();
        db.close().unwrap();
    }

    #[test]
    fn renderer_schema_version_differs_from_the_kotlin_declaration() {
        let kotlin =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(
                "../../../server/src/main/kotlin/com/plainbase/frameworks/search/SearchDb.kt",
            ))
            .expect("Remove this test when the Kotlin server is removed; its source is required for schema comparison");
        let declarations: Vec<_> = kotlin
            .lines()
            .filter_map(|line| line.trim().strip_prefix("const val SCHEMA_VERSION: Int = "))
            .collect();
        assert_eq!(
            declarations.len(),
            1,
            "one Kotlin schema-version declaration"
        );
        let kotlin_version: i32 = declarations[0]
            .trim()
            .parse()
            .expect("Kotlin SCHEMA_VERSION is an integer literal");
        assert_ne!(SearchDb::SCHEMA_VERSION, kotlin_version);
    }

    #[test]
    fn transaction_commits_success_rolls_back_error_and_panic_and_restores_autocommit() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE probe(value)")
            .unwrap();
        transaction(&connection, || {
            connection
                .execute_batch("INSERT INTO probe VALUES(1)")
                .map_err(store_error)?;
            Ok::<_, StoreError>(7)
        })
        .map(|value| assert_eq!(value, 7))
        .unwrap();
        let actual = transaction(&connection, || {
            connection
                .execute_batch("INSERT INTO probe VALUES(2)")
                .map_err(store_error)?;
            Err::<(), _>(StoreError::new("body failed"))
        })
        .unwrap_err();
        assert_eq!(actual.to_string(), "body failed");
        let panic = catch_unwind(AssertUnwindSafe(|| {
            transaction(&connection, || -> Result<(), StoreError> {
                connection
                    .execute_batch("INSERT INTO probe VALUES(3)")
                    .unwrap();
                panic!("transaction body panicked")
            })
        }))
        .unwrap_err();
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"transaction body panicked")
        );
        assert!(connection.is_autocommit());
        assert_eq!(
            read_string(&connection, "SELECT group_concat(value) FROM probe").unwrap(),
            "1"
        );
    }

    #[test]
    fn reader_returns_after_error_and_panic_and_writer_recovers_after_panic() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        assert_eq!(
            db.read(|_| Err::<(), _>(StoreError::new("reader failed")))
                .unwrap_err()
                .to_string(),
            "reader failed"
        );
        assert!(
            catch_unwind(AssertUnwindSafe(
                || db.read::<(), StoreError>(|_| panic!("reader panic"))
            ))
            .is_err()
        );
        assert_eq!(
            db.readers.lock().unwrap().connections.len(),
            SearchDb::READER_POOL_SIZE
        );
        assert!(
            catch_unwind(AssertUnwindSafe(
                || db.write::<(), StoreError>(|_| panic!("writer panic"))
            ))
            .is_err()
        );
        assert_eq!(db.write(|_| Ok::<_, StoreError>(7)).unwrap(), 7);
        db.close().unwrap();
    }

    #[test]
    fn a_late_schema_creation_failure_rolls_back_and_closes_the_writer() {
        let fixture = Fixture::new();
        let primary = failure("create trigram failed");
        let (result, records) = recording_db(
            &fixture.path(),
            vec![Faults {
                statement: Some(("CREATE VIRTUAL TABLE section_trigram", Arc::clone(&primary))),
                ..Faults::default()
            }],
        );
        let actual = construction_error(result);
        assert!(Arc::ptr_eq(&cleanup_failure(&actual).primary, &primary));
        assert_closed_once(&records);
        let connection = Connection::open(fixture.path()).unwrap();
        assert_eq!(
            read_string(
                &connection,
                "SELECT count(*) FROM sqlite_master WHERE type='table'"
            )
            .unwrap(),
            "0"
        );
    }
}
