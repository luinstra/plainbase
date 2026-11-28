//! Child process ownership and cleanup for server tests.
//! Port of the shared helpers from `LocalLaunchConfigCommandTest.kt`, `ServerBoundPortMarker.kt`,
//! `ServerLifecycleLauncher.kt`, `ServerRunOwnershipTest.kt` and `ServerRunTest.kt`.

use std::any::Any;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use axum::{Router, response::IntoResponse};
use indexmap::IndexMap;
use plainbase_cli::ServingObjectStore;
use plainbase_cli::cli::{CommandOutput, CommandOutputError, WriteIntent};
use plainbase_cli::runtime::ServerOpeners;
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_domain::kt;
use plainbase_domain::repository::StoreError;
use plainbase_domain::service::{Alarm, AlarmAction};
use plainbase_fs::close_file;
use plainbase_http::HttpServer;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_lifecycle::{StopCause, StopLatch};
use plainbase_store::search::{SearchDb, SearchDbCleanupFailure, SearchDbConnection};
use plainbase_store::sqldelight::{AppDb, DatabaseFactory};
use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::instrument::WithSubscriber;

use super::command::{
    CommandFixtureError, FixtureFailure, IdentitySafeFailureAccumulator, Stage0cParentDeadline,
    Stage0cProbeFailure, Stage0cReadiness, resume_with_cleanup,
};
use super::mcp::serve_mcp_connection;

pub const DEFAULT_OBJECT_ENDPOINT: &str = "https://127.0.0.1:1";

const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_ownership/readme.md"
));
const EMPTY_LIST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_ownership/empty-list.xml"
));

pub fn seed_approval_bindings(state: &Path, roots: &[&str]) -> rusqlite::Result<()> {
    let connection = Connection::open(state.join("plainbase.db"))?;
    let seeded = (|| {
        connection.execute("DELETE FROM id_map", [])?;
        let mut insert = connection.prepare(
            "INSERT INTO id_map(root,path,id,materialized) VALUES (?, 'retained.md', X'019a0000000070008000000000000001', 1)",
        )?;
        for root in roots {
            insert.execute([root])?;
        }
        Ok(())
    })();
    seeded.and(connection.close().map_err(|(_, error)| error))
}

/// Call from the ready callback. The run owner receives any write failure.
pub fn publish_bound_port_on_ready(server: &HttpServer, marker: &Path) -> io::Result<()> {
    let port = server.bound_address().map_or(0, |bound| bound.port());
    if port == 0 {
        return Err(io::Error::other(
            "HTTP listener did not resolve a positive bound port: 0",
        ));
    }
    write_marker(marker, &format!("port={port}\n"), false)
}

pub fn write_marker(path: &Path, text: &str, append: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "marker requires a parent"))?;
    fs::create_dir_all(parent)?;
    if append {
        return write_text(OpenOptions::new().create(true).append(true), path, text);
    }

    let name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "marker requires a file name")
    })?;
    let mut temporary = OsString::from(".");
    temporary.push(name);
    temporary.push(".tmp");
    let temporary = parent.join(temporary);
    write_text(
        OpenOptions::new().write(true).create(true).truncate(true),
        &temporary,
        text,
    )?;
    // The sibling rename publishes the complete marker at once and replaces the last value.
    fs::rename(temporary, path)
}

fn write_text(options: &OpenOptions, path: &Path, text: &str) -> io::Result<()> {
    let mut file = options.open(path)?;
    let written = file.write_all(text.as_bytes());
    written.and(close_file(file))
}

#[derive(Debug, Default)]
pub struct OwnershipOutput {
    pub errors: Mutex<Vec<String>>,
}

impl CommandOutput for OwnershipOutput {
    fn result(&self, _: &str, _: bool) -> Result<(), CommandOutputError> {
        Ok(())
    }

    fn error(&self, text: &str) -> Result<(), CommandOutputError> {
        lock(&self.errors).push(text.to_owned());
        Ok(())
    }

    fn intent(&self, _: &WriteIntent) -> Result<(), CommandOutputError> {
        Ok(())
    }
}

pub struct RecordingAlarm {
    pub delegate: ExecutorAlarm,
    pub close_count: AtomicUsize,
    pub close_returned: AtomicUsize,
    pub close_entered: Stage0cReadiness,
    pub close_started_at: OnceLock<Instant>,
    pub close_completed_at: OnceLock<Instant>,
    events: Option<Arc<Mutex<Vec<String>>>>,
    before_close: Box<dyn Fn() + Send + Sync>,
}

impl fmt::Debug for RecordingAlarm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecordingAlarm")
            .field("delegate", &self.delegate)
            .field("close_count", &self.close_count)
            .field("close_returned", &self.close_returned)
            .finish_non_exhaustive()
    }
}

impl RecordingAlarm {
    pub fn new(
        delegate: ExecutorAlarm,
        events: Option<Arc<Mutex<Vec<String>>>>,
        before_close: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            delegate,
            close_count: AtomicUsize::new(0),
            close_returned: AtomicUsize::new(0),
            close_entered: Stage0cReadiness::default(),
            close_started_at: OnceLock::new(),
            close_completed_at: OnceLock::new(),
            events,
            before_close: Box::new(before_close),
        }
    }

    #[must_use]
    pub fn is_closed_for_test(&self) -> bool {
        self.close_count.load(Ordering::SeqCst) == 1 && self.delegate.is_terminated_for_test()
    }
}

impl Alarm for RecordingAlarm {
    fn after(&self, delay_millis: i64, action: AlarmAction) -> Result<(), CommandFixtureError> {
        self.delegate.after(delay_millis, action)
    }

    fn close(&self) -> Result<(), CommandFixtureError> {
        if self
            .close_count
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }
        let _ = self.close_started_at.set(Instant::now());
        self.close_entered.signal();
        (self.before_close)();
        self.delegate.close()?;
        let _ = self.close_completed_at.set(Instant::now());
        self.close_returned.fetch_add(1, Ordering::SeqCst);
        if let Some(events) = &self.events {
            lock(events).push("scheduler".to_owned());
        }
        Ok(())
    }
}

/// A rescue call must never execute a closer again, even if the first call failed.
#[derive(Debug)]
pub struct OnceCloser<E> {
    pub invocation_count: AtomicUsize,
    pub returned_count: AtomicUsize,
    pub failure: OnceLock<E>,
    pub panic: OnceLock<FixtureFailure>,
}

impl<E> Default for OnceCloser<E> {
    fn default() -> Self {
        Self {
            invocation_count: AtomicUsize::new(0),
            returned_count: AtomicUsize::new(0),
            failure: OnceLock::new(),
            panic: OnceLock::new(),
        }
    }
}

impl<E: Clone> OnceCloser<E> {
    pub fn invoke(&self, close: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
        if self
            .invocation_count
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }
        match panic::catch_unwind(AssertUnwindSafe(close)) {
            Ok(Ok(())) => {
                self.returned_count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            Ok(Err(failure)) => {
                let _ = self.failure.set(failure.clone());
                Err(failure)
            }
            Err(payload) => {
                let _ = self.panic.set(panic_failure(&*payload));
                panic::resume_unwind(payload);
            }
        }
    }

    #[must_use]
    pub fn completed(&self, complete: impl FnOnce() -> bool) -> bool {
        self.returned_count.load(Ordering::SeqCst) == 1 && complete()
    }
}

type SearchClose = dyn Fn(&SearchDb) -> Result<(), StoreError> + Send + Sync;
type DatabaseClose = OnceCloser<Arc<StoreError>>;

pub struct OwnedResourceCapture {
    defaults: ServerOpeners,
    search_close_delegate: Box<SearchClose>,
    pub driver_opened: AtomicBool,
    pub driver_close_entries: Arc<AtomicUsize>,
    driver_connections: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
    driver_connections_closed_at_close: AtomicBool,
    pub search_opened: AtomicBool,
    pub driver_close: Arc<DatabaseClose>,
    pub search_close: Arc<DatabaseClose>,
    pub object_close: Arc<OnceCloser<FixtureFailure>>,
    pub object_store: Mutex<Option<Arc<ServingObjectStore>>>,
    search_connections: Mutex<Vec<Arc<AtomicBool>>>,
    normal_search_connections_closed: Arc<Mutex<Option<bool>>>,
    search_fallback_connections_closed: Mutex<Option<bool>>,
}

impl fmt::Debug for OwnedResourceCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnedResourceCapture")
            .field("driver_opened", &self.driver_opened)
            .field("search_opened", &self.search_opened)
            .field("driver_close", &self.driver_close)
            .field("search_close", &self.search_close)
            .field("object_close", &self.object_close)
            .finish_non_exhaustive()
    }
}

impl Default for OwnedResourceCapture {
    fn default() -> Self {
        Self::new(ServerOpeners::default(), SearchDb::close)
    }
}

impl OwnedResourceCapture {
    fn new(
        defaults: ServerOpeners,
        search_close_delegate: impl Fn(&SearchDb) -> Result<(), StoreError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            defaults,
            search_close_delegate: Box::new(search_close_delegate),
            driver_opened: AtomicBool::new(false),
            driver_close_entries: Arc::new(AtomicUsize::new(0)),
            driver_connections: Arc::default(),
            driver_connections_closed_at_close: AtomicBool::new(false),
            search_opened: AtomicBool::new(false),
            driver_close: Arc::default(),
            search_close: Arc::default(),
            object_close: Arc::default(),
            object_store: Mutex::default(),
            search_connections: Mutex::default(),
            normal_search_connections_closed: Arc::default(),
            search_fallback_connections_closed: Mutex::default(),
        }
    }

    pub fn openers(self: &Arc<Self>, fixture: &Arc<OwnershipFixtureRecord>) -> ServerOpeners {
        self.openers_with_driver_trace(fixture, TraceEventCodes::empty(), |_, _| {})
    }

    pub fn openers_with_driver_trace(
        self: &Arc<Self>,
        fixture: &Arc<OwnershipFixtureRecord>,
        events: TraceEventCodes,
        observe: impl Fn(TraceEvent<'_>, &Arc<AtomicBool>) + Clone + Send + Sync + 'static,
    ) -> ServerOpeners {
        let driver = Arc::clone(self);
        let search = Arc::clone(self);
        let object = Arc::clone(self);
        let driver_fixture = Arc::clone(fixture);
        let search_fixture = Arc::clone(fixture);
        let object_fixture = Arc::clone(fixture);
        ServerOpeners {
            open_driver: Arc::new(move |path| {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| StoreError::caused_by(error.to_string(), error))?;
                }
                let path = path.to_owned();
                let connections = Arc::clone(&driver.driver_connections);
                let observe = observe.clone();
                let mut opened = DatabaseFactory::migrate_or_close(AppDb::new(
                    move || {
                        let mut connection = Connection::open(&path)?;
                        let closed = Arc::new(AtomicBool::new(false));
                        let closed_by_sqlite = Arc::clone(&closed);
                        let observe = observe.clone();
                        connection.trace_v2(
                            events | TraceEventCodes::SQLITE_TRACE_CLOSE,
                            Some(move |event: TraceEvent<'_>| {
                                if matches!(event, TraceEvent::Close(_)) {
                                    closed_by_sqlite.store(true, Ordering::SeqCst);
                                } else {
                                    observe(event, &closed_by_sqlite);
                                }
                            }),
                        )?;
                        lock(&connections).push(closed);
                        Ok(connection)
                    },
                    Duration::from_millis(3000),
                ))
                .map_err(|error| StoreError::caused_by(error.to_string(), error))?;
                let entries = Arc::clone(&driver.driver_close_entries);
                opened.set_close_observer_for_test(move || {
                    entries.fetch_add(1, Ordering::SeqCst);
                });
                driver.driver_opened.store(true, Ordering::SeqCst);
                let captured = Arc::clone(&driver);
                driver_fixture.track(
                    "driver",
                    || Ok(()),
                    move || captured.driver_close_completed(),
                );
                Ok(opened)
            }),
            open_local: Arc::clone(&self.defaults.open_local),
            open_object: Arc::new(move |config, ignore_rules, is_dirty, rows_at_start| {
                let opened =
                    (object.defaults.open_object)(config, ignore_rules, is_dirty, rows_at_start)?;
                *lock(&object.object_store) = Some(Arc::clone(&opened));
                let close = Arc::clone(&object.object_close);
                let observed = Arc::clone(&opened);
                let tracked = Arc::clone(&opened);
                let completion = Arc::clone(&close);
                object_fixture.track(
                    "object",
                    move || {
                        close.invoke(|| {
                            let outcome =
                                panic::catch_unwind(AssertUnwindSafe(|| observed.close()));
                            observed.shutdown_io();
                            if let Err(payload) = outcome {
                                panic::resume_unwind(payload);
                            }
                            Ok(())
                        })
                    },
                    move || completion.completed(|| object_closed(&tracked)),
                );
                Ok(opened)
            }),
            open_search: Arc::new(move |path| {
                let opened = search.open_search(path)?;
                let close = Arc::clone(&search.search_close);
                let normal = Arc::clone(&search.normal_search_connections_closed);
                search_fixture.track(
                    "search",
                    || Ok(()),
                    move || close.completed(|| *lock(&normal) == Some(true)),
                );
                Ok(opened)
            }),
        }
    }

    pub fn open_search(&self, path: &Path) -> Result<SearchDb, StoreError> {
        *lock(&self.normal_search_connections_closed) = None;
        *lock(&self.search_fallback_connections_closed) = None;
        let opened = SearchDb::with_connection_opener(path, |path| {
            let connection = Connection::open(path)
                .map_err(|error| Arc::new(StoreError::caused_by(error.to_string(), error)))?;
            let closed = Arc::new(AtomicBool::new(false));
            lock(&self.search_connections).push(Arc::clone(&closed));
            Ok(Box::new(RecordedSearchConnection { connection, closed }))
        })?;
        self.search_opened.store(true, Ordering::SeqCst);
        Ok(opened)
    }

    pub fn close_driver(&self, value: &AppDb) -> Result<(), StoreError> {
        self.driver_close
            .invoke(|| {
                value.close().map_err(Arc::new)?;
                let connections = lock(&self.driver_connections);
                self.driver_connections_closed_at_close.store(
                    !connections.is_empty()
                        && connections
                            .iter()
                            .all(|closed| closed.load(Ordering::SeqCst)),
                    Ordering::SeqCst,
                );
                Ok(())
            })
            .map_err(|failure| StoreError::caused_by(failure.to_string(), failure))
    }

    #[must_use]
    pub fn driver_close_completed(&self) -> bool {
        self.driver_close.completed(|| {
            self.driver_connections_closed_at_close
                .load(Ordering::SeqCst)
        })
    }

    pub fn close_object(&self, value: &ServingObjectStore) -> Result<(), CommandFixtureError> {
        self.object_close.invoke(|| {
            value.close();
            Ok(())
        })?;
        Ok(())
    }

    pub fn close_search(&self, value: &SearchDb) -> Result<(), StoreError> {
        self.search_close
            .invoke(|| self.close_search_and_remaining(value).map_err(Arc::new))
            .map_err(|failure| StoreError::caused_by(failure.to_string(), failure))
    }

    #[must_use]
    pub fn search_connections_closed_for_test(&self) -> bool {
        let connections = lock(&self.search_connections);
        !connections.is_empty()
            && connections
                .iter()
                .all(|closed| closed.load(Ordering::SeqCst))
    }

    #[must_use]
    pub fn normal_search_connections_closed_for_test(&self) -> bool {
        *lock(&self.normal_search_connections_closed) == Some(true)
    }

    #[must_use]
    pub fn search_fallback_connections_closed_for_test(&self) -> bool {
        *lock(&self.search_fallback_connections_closed) == Some(true)
    }

    #[must_use]
    pub fn object_close_completed(&self, store: &ServingObjectStore) -> bool {
        self.object_close.completed(|| object_closed(store))
    }

    fn close_search_and_remaining(&self, value: &SearchDb) -> Result<(), StoreError> {
        let delegated =
            panic::catch_unwind(AssertUnwindSafe(|| (self.search_close_delegate)(value)));
        let normal = self.search_connections_closed_for_test();
        *lock(&self.normal_search_connections_closed) = Some(normal);
        // SearchDb owns the connections and closes every retained handle, including after an omitted delegate.
        let fallback = if normal { Ok(()) } else { value.close() };
        let all_closed = self.search_connections_closed_for_test();
        *lock(&self.search_fallback_connections_closed) = Some(all_closed);
        let fallback = fallback.and_then(|()| {
            if all_closed {
                Ok(())
            } else {
                Err(StoreError::new(
                    "retained search.db connection remained open",
                ))
            }
        });
        match (delegated, fallback) {
            (Ok(Ok(())), result) | (Ok(result), Ok(())) => result,
            (Ok(Err(primary)), Err(second)) => Err(StoreError::caused_by(
                primary.to_string(),
                SearchDbCleanupFailure {
                    primary: Arc::new(primary),
                    suppressed: vec![Arc::new(second)],
                },
            )),
            (Err(payload), cleanup) => {
                let mut failures = IdentitySafeFailureAccumulator::default();
                failures.add(cleanup.err().map(|error| Arc::new(error) as FixtureFailure));
                resume_with_cleanup(
                    payload,
                    Stage0cProbeFailure::finish(failures).err().as_ref(),
                    io::stderr().lock(),
                );
            }
        }
    }
}

struct RecordedSearchConnection {
    connection: Connection,
    closed: Arc<AtomicBool>,
}

impl SearchDbConnection for RecordedSearchConnection {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
        SearchDbConnection::close(Box::new(self.connection))?;
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn object_closed(store: &ServingObjectStore) -> bool {
    store.transport_state_for_test() == Some((true, true))
}

pub fn object_config_for_ownership(
    content: &Path,
    data: &Path,
    endpoint: &str,
    git_enabled: bool,
) -> Result<PlainbaseConfig, CommandFixtureError> {
    let path_value = |path: &Path| {
        path.to_str().map(str::to_owned).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "fixture path must be UTF-8")
        })
    };
    let env = IndexMap::from([
        ("CONTENT_DIR".to_owned(), path_value(content)?),
        ("DATA_DIR".to_owned(), path_value(data)?),
        ("PLAINBASE_STORAGE_BACKEND".to_owned(), "object".to_owned()),
        ("PLAINBASE_S3_ENDPOINT".to_owned(), endpoint.to_owned()),
        ("PLAINBASE_S3_BUCKET".to_owned(), "docs".to_owned()),
        ("PLAINBASE_S3_ACCESS_KEY_ID".to_owned(), "key".to_owned()),
        (
            "PLAINBASE_S3_SECRET_ACCESS_KEY".to_owned(),
            "secret".to_owned(),
        ),
        (
            "PLAINBASE_INSECURE_HTTP".to_owned(),
            if endpoint.starts_with("http://") {
                "1"
            } else {
                "0"
            }
            .to_owned(),
        ),
        ("PLAINBASE_GIT_ENABLED".to_owned(), git_enabled.to_string()),
        ("PLAINBASE_HOST".to_owned(), "127.0.0.1".to_owned()),
        ("PLAINBASE_PORT".to_owned(), "0".to_owned()),
    ]);
    Ok(ConfigLoader::from_env(&env, &std::env::current_dir()?)?)
}

pub fn with_empty_list_endpoint<T>(
    on_request: impl Fn() + Send + Sync + 'static,
    block: impl FnOnce(&str) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stop, mut stopped) = tokio::sync::oneshot::channel();
    let on_request = Arc::new(on_request);
    let router = Router::new().fallback(move || async move {
        on_request();
        (
            [(http::header::CONTENT_TYPE, "application/xml")],
            EMPTY_LIST.trim_end_matches('\n'),
        )
            .into_response()
    });
    let worker = spawn_owned("plainbase-ownership-list", move || {
        runtime.block_on(async {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let mut connections = JoinSet::new();
        let result: Result<(), CommandFixtureError> = loop {
            tokio::select! {
                _ = &mut stopped => break Ok(()),
                accepted = listener.accept() => {
                    let (stream, peer) = accepted?;
                    connections.spawn(serve_mcp_connection(router.clone(), peer.ip(), stream).with_current_subscriber());
                }
                Some(joined) = connections.join_next() => match joined {
                    Ok(Err(error)) => tracing::debug!(%error, "serving empty object listing"),
                    Err(error) => break Err(error.into()),
                    Ok(Ok(())) => {}
                },
            }
        };
        drop(listener);
        // Give a reply already in progress a chance to finish before aborting stalled connections.
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            while connections.join_next().await.is_some() {}
        }).await;
        connections.shutdown().await;
        result
    })
    })?;
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| block(&endpoint)));
    let _ = stop.send(());
    let cleanup = worker
        .join()
        .unwrap_or_else(|payload| Err(panic_failure(&*payload).into()));
    let mut failures = IdentitySafeFailureAccumulator::default();
    failures.add(cleanup.err().map(Into::into));
    finish_fixture(outcome, failures)
}

#[derive(Debug, Clone, Copy)]
pub struct OwnershipFixtureOptions {
    pub run_timeout: Duration,
    pub join_timeout: Duration,
    pub parent: Option<Stage0cParentDeadline>,
}

impl Default for OwnershipFixtureOptions {
    fn default() -> Self {
        Self {
            run_timeout: Duration::from_secs(45),
            join_timeout: Duration::from_secs(10),
            parent: None,
        }
    }
}

pub fn with_ownership_fixture<T>(
    options: OwnershipFixtureOptions,
    block: impl FnOnce(&Arc<OwnershipFixtureRecord>, &Path, &Path) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let directory = tempfile::Builder::new()
        .prefix("plainbase-ownership")
        .tempdir()?;
    let content = directory.path().join("content");
    let data = directory.path().join("data");
    fs::create_dir(&content)?;
    fs::create_dir(&data)?;
    write_text(
        OpenOptions::new().write(true).create_new(true),
        &content.join("readme.md"),
        README,
    )?;
    // From here on files may be used by a worker. Only proved completion permits deletion.
    let fixture = Arc::new(OwnershipFixtureRecord::new(directory.keep(), options));
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| block(&fixture, &content, &data)));
    let mut failures = fixture.cleanup_failures();
    if fixture.can_delete() {
        failures.add(
            fs::remove_dir_all(&fixture.base)
                .err()
                .map(|error| Arc::new(error) as FixtureFailure),
        );
    } else {
        failures.add(Some(fixture_failure(format!(
            "ownership fixture retained path because owned work did not complete: {}",
            fixture.base.display()
        ))));
    }
    finish_fixture(outcome, failures)
}

struct OwnershipHandle {
    label: String,
    rescue: Box<dyn Fn() -> Result<(), FixtureFailure> + Send + Sync>,
    complete: Box<dyn Fn() -> bool + Send + Sync>,
    attempted: AtomicBool,
    failure: OnceLock<FixtureFailure>,
}

impl OwnershipHandle {
    fn is_complete(&self) -> bool {
        panic::catch_unwind(AssertUnwindSafe(|| (self.complete)())).unwrap_or(false)
    }
}

/// Owns watchdogs and teardown observations for one fixture tree. Pass it explicitly to workers.
pub struct OwnershipFixtureRecord {
    pub base: PathBuf,
    run_timeout: Duration,
    join_timeout: Duration,
    parent: Option<Stage0cParentDeadline>,
    handles: Mutex<Vec<Arc<OwnershipHandle>>>,
    run_worker: Mutex<Option<JoinHandle<()>>>,
    run_completion_deadline: OnceLock<Instant>,
    run_complete: AtomicBool,
    run_succeeded: AtomicBool,
    stop: FixtureStop,
    cleanup: Mutex<OwnershipCleanup>,
}

#[derive(Default)]
struct OwnershipCleanup {
    worker: Option<JoinHandle<IdentitySafeFailureAccumulator>>,
    failures: Vec<FixtureFailure>,
}

impl fmt::Debug for OwnershipFixtureRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnershipFixtureRecord")
            .field("base", &self.base)
            .field("run_timeout", &self.run_timeout)
            .field("join_timeout", &self.join_timeout)
            .finish_non_exhaustive()
    }
}

impl OwnershipFixtureRecord {
    pub fn new(base: PathBuf, options: OwnershipFixtureOptions) -> Self {
        let OwnershipFixtureOptions {
            run_timeout,
            join_timeout,
            parent,
        } = options;
        Self {
            base,
            run_timeout,
            join_timeout,
            parent,
            handles: Mutex::default(),
            run_worker: Mutex::default(),
            run_completion_deadline: OnceLock::new(),
            run_complete: AtomicBool::new(false),
            run_succeeded: AtomicBool::new(false),
            stop: FixtureStop::default(),
            cleanup: Mutex::default(),
        }
    }

    pub fn track(
        &self,
        label: impl Into<String>,
        rescue: impl Fn() -> Result<(), FixtureFailure> + Send + Sync + 'static,
        complete: impl Fn() -> bool + Send + Sync + 'static,
    ) {
        lock(&self.handles).push(Arc::new(OwnershipHandle {
            label: label.into(),
            rescue: Box::new(rescue),
            complete: Box::new(complete),
            attempted: AtomicBool::new(false),
            failure: OnceLock::new(),
        }));
    }

    pub fn arm(&self, latch: Arc<StopLatch>) {
        self.stop.arm(latch);
    }

    /// Lets a synthetic worker cooperate with the same watchdog as a real serving run.
    pub fn watchdog_stop(&self) -> CancellationToken {
        self.stop.cancellation()
    }

    pub fn run<T: Send + 'static>(
        self: &Arc<Self>,
        block: impl FnOnce() -> Result<T, CommandFixtureError> + Send + 'static,
    ) -> Result<T, CommandFixtureError> {
        let (result, received) = mpsc::sync_channel(1);
        let mut slot = lock(&self.run_worker);
        if slot.is_some() || self.run_complete.load(Ordering::SeqCst) {
            return Err(io::Error::other("ownership fixture already has a run").into());
        }
        let fixture = Arc::clone(self);
        *slot = Some(spawn_owned("plainbase-ownership-run", move || {
            let outcome = panic::catch_unwind(AssertUnwindSafe(block));
            fixture
                .run_succeeded
                .store(matches!(outcome, Ok(Ok(_))), Ordering::SeqCst);
            let _ = result.send(outcome);
            fixture.run_complete.store(true, Ordering::SeqCst);
        })?);
        drop(slot);

        let run_deadline = self.deadline(self.run_timeout);
        if !self.join_run_until(|| Stage0cParentDeadline {
            deadline: self
                .run_completion_deadline
                .get()
                .map_or(run_deadline.deadline, |deadline| {
                    run_deadline.deadline.min(*deadline)
                }),
        }) {
            self.stop.request();
            let deadline = self.deadline(self.join_timeout);
            let _ = self.join_run_until(|| deadline);
            return Err(
                io::Error::new(io::ErrorKind::TimedOut, "ownership run watchdog expired").into(),
            );
        }
        match received
            .try_recv()
            .map_err(|_| io::Error::other("ownership run completed without a result"))?
        {
            Ok(result) => result,
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    pub fn bound_run_completion(&self, deadline: Instant) {
        let _ = self.run_completion_deadline.set(deadline);
    }

    #[must_use]
    pub fn completed_successfully(&self) -> bool {
        self.run_complete.load(Ordering::SeqCst) && self.run_succeeded.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn join_run_for_test(&self, bound: Duration) -> bool {
        // The caller may release a worker after the parent deadline has already expired.
        Stage0cParentDeadline::new(bound).is_ok_and(|deadline| self.join_run_until(|| deadline))
    }

    fn join_run_until(&self, deadline: impl Fn() -> Stage0cParentDeadline) -> bool {
        loop {
            {
                let mut worker = lock(&self.run_worker);
                if worker.as_ref().is_none_or(JoinHandle::is_finished) {
                    if let Some(worker) = worker.take() {
                        let _ = worker.join();
                    }
                    return true;
                }
            }
            let remaining = deadline().remaining(Duration::from_millis(10));
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(remaining);
        }
    }

    pub fn cleanup(self: &Arc<Self>) -> Result<(), Stage0cProbeFailure> {
        Stage0cProbeFailure::finish(self.cleanup_failures())
    }

    fn cleanup_failures(self: &Arc<Self>) -> IdentitySafeFailureAccumulator {
        let mut failures = IdentitySafeFailureAccumulator::default();
        let needs_rescue =
            self.run_alive() || !self.handles().iter().all(|handle| handle.is_complete());
        let mut cleanup = lock(&self.cleanup);
        for failure in &cleanup.failures {
            failures.add(Some(Arc::clone(failure)));
        }
        if cleanup.worker.is_none() && needs_rescue {
            let fixture = Arc::clone(self);
            match spawn_owned("plainbase-ownership-cleanup", move || {
                fixture.rescue_handles()
            }) {
                Ok(worker) => cleanup.worker = Some(worker),
                Err(error) => failures.add(Some(Arc::new(error))),
            }
        }
        if let Some(worker) = cleanup.worker.as_ref() {
            if self
                .deadline(self.join_timeout)
                .join(worker, self.join_timeout)
            {
                if let Some(worker) = cleanup.worker.take() {
                    let joined = match worker.join() {
                        Ok(outcome) => outcome.into_entries(),
                        Err(payload) => vec![panic_failure(&*payload)],
                    };
                    for failure in joined {
                        failures.add(Some(Arc::clone(&failure)));
                        cleanup.failures.push(failure);
                    }
                }
            } else {
                failures.add(Some(fixture_failure(
                    "ownership fixture cleanup worker survived its bound",
                )));
            }
        }
        drop(cleanup);
        if self.run_alive() {
            failures.add(Some(fixture_failure(
                "ownership fixture worker survived bounded cleanup",
            )));
        }
        for handle in self.handles() {
            failures.add(handle.failure.get().cloned());
            if !handle.is_complete() {
                failures.add(Some(incomplete_handle(&handle)));
            }
        }
        failures
    }

    #[must_use]
    pub fn can_delete(&self) -> bool {
        let cleanup_finished = lock(&self.cleanup)
            .worker
            .as_ref()
            .is_none_or(JoinHandle::is_finished);
        self.run_complete.load(Ordering::SeqCst)
            && !self.run_alive()
            && cleanup_finished
            && self
                .handles()
                .iter()
                .all(|handle| handle.failure.get().is_none() && handle.is_complete())
    }

    pub fn remaining_parent(&self, max: Duration) -> Duration {
        self.parent.map_or(max, |parent| parent.remaining(max))
    }

    fn rescue_handles(&self) -> IdentitySafeFailureAccumulator {
        let mut failures = IdentitySafeFailureAccumulator::default();
        if self.run_alive() {
            self.stop.request();
        }
        let deadline = self.deadline(self.join_timeout);
        if !self.join_run_until(|| deadline) {
            failures.add(Some(fixture_failure(
                "ownership fixture worker survived bounded cleanup",
            )));
            return failures;
        }
        let mut handles = self.handles();
        handles.sort_by_key(|handle| cleanup_rank(&handle.label));
        for handle in handles {
            if handle.is_complete() {
                continue;
            }
            if handle.attempted.swap(true, Ordering::SeqCst) {
                failures.add(Some(fixture_failure(format!(
                    "owned {} close did not prove completion",
                    handle.label
                ))));
                break;
            }
            let failure = match panic::catch_unwind(AssertUnwindSafe(|| (handle.rescue)())) {
                Ok(result) => result.err(),
                Err(payload) => Some(panic_failure(&*payload)),
            };
            if let Some(failure) = failure {
                let _ = handle.failure.set(failure.clone());
                failures.add(Some(failure));
            }
            // A dependent closer may run only once its predecessor has actually stopped.
            if !handle.is_complete() {
                failures.add(Some(incomplete_handle(&handle)));
                break;
            }
        }
        failures
    }

    fn run_alive(&self) -> bool {
        lock(&self.run_worker)
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    fn handles(&self) -> Vec<Arc<OwnershipHandle>> {
        lock(&self.handles).clone()
    }

    fn deadline(&self, bound: Duration) -> Stage0cParentDeadline {
        let now = Instant::now();
        let local = now.checked_add(bound).unwrap_or(now);
        Stage0cParentDeadline {
            deadline: self
                .parent
                .map_or(local, |parent| parent.deadline.min(local)),
        }
    }
}

fn cleanup_rank(label: &str) -> u8 {
    match kt::lowercase(label).as_str() {
        "http" | "occupied port" => 0,
        "watcher" | "watchers" => 1,
        "scheduler" => 2,
        "maintenance" => 3,
        "dr" => 4,
        "object" => 5,
        "search" => 6,
        "driver" => 7,
        "context" => 8,
        "lock" => 9,
        _ => 10,
    }
}

/// Delivers a watchdog stop even if the server has yet to arm its latch.
#[derive(Debug, Default)]
pub struct FixtureStop {
    latch: OnceLock<Arc<StopLatch>>,
    cancelled: CancellationToken,
}

impl FixtureStop {
    pub fn arm(&self, latch: Arc<StopLatch>) {
        if self.latch.set(Arc::clone(&latch)).is_ok() && self.cancelled.is_cancelled() {
            let _ = latch.request(StopCause::StdinClosed);
        }
    }

    pub fn cancellation(&self) -> CancellationToken {
        self.cancelled.clone()
    }

    fn request(&self) {
        self.cancelled.cancel();
        if let Some(latch) = self.latch.get() {
            let _ = latch.request(StopCause::StdinClosed);
        }
    }
}

pub const NATURAL_RETURN_TEST_DEADLINE: Duration = Duration::from_secs(10);
pub const IN_PROCESS_RUN_DEADLINE: Duration = Duration::from_secs(30);
pub const IN_PROCESS_CALLER_CLEANUP: Duration = Duration::from_secs(10);

type SurvivorProbe = Arc<dyn Fn() -> Result<bool, CommandFixtureError> + Send + Sync>;

/// Tracks callers and resources that must release a fixture tree before it can be removed.
#[derive(Default)]
pub struct FixtureWorkers {
    active: Mutex<Vec<Weak<str>>>,
    observed: Mutex<IndexMap<String, SurvivorProbe>>,
}

impl fmt::Debug for FixtureWorkers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixtureWorkers").finish_non_exhaustive()
    }
}

impl FixtureWorkers {
    pub fn start<T: Send + 'static>(
        &self,
        name: &str,
        block: impl FnOnce() -> T + Send + 'static,
    ) -> io::Result<JoinHandle<T>> {
        let registration: Arc<str> = Arc::from(name);
        let mut active = lock(&self.active);
        active.retain(|worker| worker.strong_count() != 0);
        active.push(Arc::downgrade(&registration));
        drop(active);
        spawn_owned(name, move || {
            // The worker owns its registration through return or unwind, even if the caller drops its join handle.
            let _registration = registration;
            block()
        })
    }

    pub fn register_survivor(
        &self,
        name: impl Into<String>,
        probe: impl Fn() -> Result<bool, CommandFixtureError> + Send + Sync + 'static,
    ) {
        lock(&self.observed).insert(name.into(), Arc::new(probe));
    }

    #[must_use]
    pub fn await_quiescence(&self, deadline: Stage0cParentDeadline) -> bool {
        while self.has_survivors() {
            let remaining = deadline.remaining(Duration::from_millis(10));
            if remaining.is_zero() {
                return !self.has_survivors();
            }
            thread::sleep(remaining);
        }
        true
    }

    pub fn survivors(&self) -> String {
        let mut survivors: Vec<_> = lock(&self.active)
            .iter()
            .filter_map(Weak::upgrade)
            .map(|name| format!("{name}(running)"))
            .collect();
        for (name, probe) in self.observers() {
            match panic::catch_unwind(AssertUnwindSafe(|| {
                probe().map_err(|error| error.to_string())
            })) {
                Ok(Ok(false)) => {}
                Ok(Ok(true)) => survivors.push(name),
                Ok(Err(error)) => survivors.push(format!("{name}(observation failed: {error})")),
                Err(payload) => {
                    let error = panic_failure(&*payload);
                    survivors.push(format!("{name}(observation failed: {error})"));
                }
            }
        }
        survivors.join(", ")
    }

    fn has_survivors(&self) -> bool {
        let active = lock(&self.active)
            .iter()
            .any(|worker| worker.strong_count() != 0);
        active
            || self.observers().values().any(|probe| {
                !matches!(
                    panic::catch_unwind(AssertUnwindSafe(|| probe())),
                    Ok(Ok(false))
                )
            })
    }

    fn observers(&self) -> IndexMap<String, SurvivorProbe> {
        // Probes may inspect another resource. Run them outside the registry mutex.
        lock(&self.observed).clone()
    }
}

pub fn run_server_bounded<T: Send + 'static>(
    workers: &FixtureWorkers,
    timeout: Duration,
    block: impl FnOnce(Arc<FixtureStop>) -> Result<T, CommandFixtureError> + Send + 'static,
) -> Result<T, CommandFixtureError> {
    run_fixture_bounded(
        workers,
        timeout,
        "plainbase-server-bounded",
        "bounded server run",
        "caller",
        block,
    )
}

pub fn run_fixture_bounded<T: Send + 'static>(
    workers: &FixtureWorkers,
    timeout: Duration,
    worker_name: &str,
    run_name: &str,
    worker_role: &str,
    block: impl FnOnce(Arc<FixtureStop>) -> Result<T, CommandFixtureError> + Send + 'static,
) -> Result<T, CommandFixtureError> {
    let deadline = Stage0cParentDeadline::new(timeout)?;
    let stop = Arc::new(FixtureStop::default());
    let worker_stop = Arc::clone(&stop);
    let worker = workers.start(worker_name, move || block(worker_stop))?;
    if deadline.join(&worker, Duration::MAX) {
        return match worker.join() {
            Ok(result) => result,
            Err(payload) => panic::resume_unwind(payload),
        };
    }

    // A blocked worker must stop cooperatively. Its eventual result cannot undo the watchdog expiry.
    stop.request();
    let mut secondary = IdentitySafeFailureAccumulator::default();
    if Stage0cParentDeadline::new(IN_PROCESS_CALLER_CLEANUP)?.join(&worker, Duration::MAX) {
        secondary.add(match worker.join() {
            Ok(result) => result.err().map(Into::into),
            Err(payload) => Some(panic_failure(&*payload)),
        });
    } else {
        secondary.add(Some(fixture_failure(format!(
            "{run_name} left a surviving {worker_role}: {worker_name}(running)"
        ))));
    }
    let timeout = io::Error::new(
        io::ErrorKind::TimedOut,
        format!("{run_name} exceeded {}ms", timeout.as_millis()),
    );
    finish_fixture(Ok(Err(timeout.into())), secondary)
}

pub fn with_fixture_scope<T>(
    directory: tempfile::TempDir,
    block: impl FnOnce(&Path, &FixtureWorkers) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let base = directory.keep();
    let workers = FixtureWorkers::default();
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| block(&base, &workers)));
    let mut cleanup = IdentitySafeFailureAccumulator::default();
    if Stage0cParentDeadline::new(IN_PROCESS_CALLER_CLEANUP)
        .is_ok_and(|deadline| workers.await_quiescence(deadline))
    {
        let _ = fs::remove_dir_all(&base);
    } else {
        cleanup.add(Some(fixture_failure(format!(
            "fixture cleanup skipped while test callers remain: {}",
            workers.survivors()
        ))));
    }
    finish_fixture(outcome, cleanup)
}

fn incomplete_handle(handle: &OwnershipHandle) -> FixtureFailure {
    fixture_failure(format!("owned {} did not prove completion", handle.label))
}

fn spawn_owned<T: Send + 'static>(
    name: &str,
    body: impl FnOnce() -> T + Send + 'static,
) -> io::Result<JoinHandle<T>> {
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || tracing::dispatcher::with_default(&dispatch, body))
}

fn fixture_failure(message: impl Into<String>) -> FixtureFailure {
    Arc::new(io::Error::other(message.into()))
}

pub fn panic_failure(payload: &(dyn Any + Send)) -> FixtureFailure {
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("fixture worker panicked");
    fixture_failure(message)
}

pub fn finish_fixture<T>(
    outcome: thread::Result<Result<T, CommandFixtureError>>,
    cleanup: IdentitySafeFailureAccumulator,
) -> Result<T, CommandFixtureError> {
    match outcome {
        Ok(Ok(value)) => {
            Stage0cProbeFailure::finish(cleanup)?;
            Ok(value)
        }
        Ok(Err(primary)) if cleanup.failure().is_none() => Err(primary),
        Ok(Err(primary)) => {
            let mut failures = IdentitySafeFailureAccumulator::default();
            let primary: FixtureFailure = primary.into();
            failures.add(Some(Arc::clone(&primary)));
            for failure in cleanup.into_entries() {
                failures.add(Some(failure));
            }
            Stage0cProbeFailure::finish(failures)?;
            Err(primary.into())
        }
        Err(payload) => {
            resume_with_cleanup(
                payload,
                Stage0cProbeFailure::finish(cleanup).err().as_ref(),
                io::stderr().lock(),
            );
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
