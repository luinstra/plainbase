//! Offline command fixtures and process assertions.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use plainbase_cli::cli::{
    CommandEventSink, CommandOutput, CommandOutputError, CommandStream, PathsByteOutput,
    PlainCommandEventSink, StreamCommandOutput, WriteIntent,
};
use plainbase_cli::runtime::{OfflineStoreOperations, OpenObject};
use plainbase_config::{InvocationInputs, PlainbaseConfig};
use plainbase_domain::compat::{self, SystemClock};
use plainbase_domain::principal::PasswordHasher;
use plainbase_domain::repository::StoreError;
use plainbase_domain::service::{
    SessionService, SetupService, SetupServicePorts, UuidV7IdProvider,
};
use plainbase_fs::{DataDirLock, IgnoreRules, Marker, close_file};
use plainbase_objectstore::{
    FetchedObject, Listing, ObjectContentStore, ObjectContentStoreFactory, ObjectDirtyCheck,
    ObjectFuture, ObjectStat, ObjectStoreBuildError, ObjectStoreClient, PutCondition, PutOutcome,
    RowsAtStartProvider, S3ObjectClient,
};
use plainbase_security::{Argon2PasswordHasher, SessionTokenMinter, SetupTokenMinter, TokenHasher};
use plainbase_store::search::{SearchDb, SearchDbConnection};
use plainbase_store::sqldelight::{
    AppDb, SqlDelightSessionRepository, SqlDelightSetupTokenRepository, SqlDelightUserRepository,
};
use rusqlite::Connection;
use rustix::process::{Pid, Signal, kill_process};

#[path = "source_scan.rs"]
pub mod source_scan;

#[must_use]
pub fn references_token(text: &str, token: &str) -> bool {
    let code = source_scan::strip_comments(text);
    if token.ends_with('(') {
        return code.contains(token);
    }
    let identifier_byte = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    let bytes = code.as_bytes();
    code.match_indices(token).any(|(start, matched)| {
        !start
            .checked_sub(1)
            .and_then(|before| bytes.get(before))
            .is_some_and(identifier_byte)
            && !bytes
                .get(start + matched.len())
                .is_some_and(identifier_byte)
    })
}

#[derive(Debug, Clone, Default)]
struct CapturedBytes(Arc<Mutex<Vec<u8>>>);

impl CapturedBytes {
    fn text(&self) -> String {
        compat::decode_to_string(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Write for CapturedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
pub struct CommandOutputFixture {
    pub output: StreamCommandOutput,
    stdout: CapturedBytes,
    stderr: CapturedBytes,
}

impl Default for CommandOutputFixture {
    fn default() -> Self {
        Self::with_event_sink(|_: &WriteIntent| Ok(()))
    }
}

impl CommandOutputFixture {
    pub fn with_event_sink(event_sink: impl CommandEventSink + 'static) -> Self {
        let stdout = CapturedBytes::default();
        let stderr = CapturedBytes::default();
        let output = StreamCommandOutput::new(
            CommandStream::new(stdout.clone()),
            CommandStream::new(stderr.clone()),
            event_sink,
        );
        Self {
            output,
            stdout,
            stderr,
        }
    }

    pub fn stdout(&self) -> String {
        self.stdout.text()
    }

    pub fn stderr(&self) -> String {
        self.stderr.text()
    }
}

/// A nested capture replaces just one stream. Passing that scope to a command keeps process
/// streams untouched and restores the outer scope even if the command unwinds.
#[derive(Debug)]
pub struct CommandOutputCapture {
    stdout: CommandStream,
    stderr: CommandStream,
}

impl Default for CommandOutputCapture {
    fn default() -> Self {
        Self {
            stdout: CommandStream::new(io::sink()),
            stderr: CommandStream::new(io::sink()),
        }
    }
}

impl CommandOutputCapture {
    pub fn current(&self) -> StreamCommandOutput {
        StreamCommandOutput::new(
            self.stdout.clone(),
            self.stderr.clone(),
            PlainCommandEventSink::new(self.stdout.clone()),
        )
    }

    pub fn capture_stdout(&self, run: impl FnOnce(&Self)) -> String {
        self.capture(true, run)
    }

    pub fn capture_stderr(&self, run: impl FnOnce(&Self)) -> String {
        self.capture(false, run)
    }

    fn capture(&self, stdout: bool, run: impl FnOnce(&Self)) -> String {
        let bytes = CapturedBytes::default();
        let stream = CommandStream::new(bytes.clone());
        let scope = if stdout {
            Self {
                stdout: stream,
                stderr: self.stderr.clone(),
            }
        } else {
            Self {
                stdout: self.stdout.clone(),
                stderr: stream,
            }
        };
        run(&scope);
        bytes.text()
    }
}

pub type NativeCommandOutputCapture = CommandOutputCapture;

pub type FixtureFailure = Arc<dyn Error + Send + Sync>;

/// Keeps the first failure and each distinct secondary in report order, with their sources intact.
#[derive(Debug, Default)]
pub struct IdentitySafeFailureAccumulator {
    entries: Vec<FixtureFailure>,
}

impl IdentitySafeFailureAccumulator {
    pub fn add(&mut self, candidate: Option<FixtureFailure>) {
        if let Some(candidate) = candidate
            && !self
                .entries
                .iter()
                .any(|entry| Arc::ptr_eq(entry, &candidate))
        {
            self.entries.push(candidate);
        }
    }

    pub fn failure(&self) -> Option<&FixtureFailure> {
        self.entries.first()
    }

    pub fn into_entries(self) -> Vec<FixtureFailure> {
        self.entries
    }
}

#[derive(Debug, Default)]
pub struct AdmissionOutput(CommandOutputFixture);

impl AdmissionOutput {
    pub fn errors(&self) -> String {
        self.0.stderr()
    }

    pub fn results(&self) -> String {
        self.0.stdout()
    }
}

impl CommandOutput for AdmissionOutput {
    fn result(&self, text: &str, newline: bool) -> Result<(), CommandOutputError> {
        self.0.output.result(text, newline)
    }

    fn error(&self, text: &str) -> Result<(), CommandOutputError> {
        self.0.output.error(text)
    }

    fn intent(&self, _: &WriteIntent) -> Result<(), CommandOutputError> {
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct ProvisionTestOutput {
    fail: bool,
    out: Mutex<String>,
    err: Mutex<String>,
}

impl ProvisionTestOutput {
    pub fn new(fail: bool) -> Self {
        Self {
            fail,
            ..Self::default()
        }
    }

    pub fn out(&self) -> String {
        self.out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn err(&self) -> String {
        self.err
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl PathsByteOutput for ProvisionTestOutput {
    fn result(&self, frame: &[u8]) -> bool {
        if self.fail {
            return false;
        }
        self.out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_str(&compat::decode_to_string(frame));
        true
    }

    fn error(&self, frame: &[u8]) -> bool {
        self.err
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_str(&compat::decode_to_string(frame));
        true
    }
}

/// Direct-config fixtures supply their disposable state and content explicitly.
pub fn fixture_invocation(config: &PlainbaseConfig) -> io::Result<InvocationInputs> {
    let path_text = |path: &Path| compat::decode_to_string(path.as_os_str().as_encoded_bytes());
    let mut environment = IndexMap::from([
        ("DATA_DIR".into(), path_text(&config.data_dir)),
        ("CONTENT_DIR".into(), path_text(&config.content_dir)),
        (
            "PLAINBASE_AUTH_MODE".into(),
            config.auth.mode.name().to_ascii_lowercase(),
        ),
        ("PLAINBASE_HOST".into(), config.host.clone()),
        ("PLAINBASE_PORT".into(), config.port.to_string()),
    ]);
    if let Some(enabled) = config.git.enabled {
        environment.insert("PLAINBASE_GIT_ENABLED".into(), enabled.to_string());
    }
    environment.insert(
        "PLAINBASE_STORAGE_BACKEND".into(),
        config.storage.backend.name().to_ascii_lowercase(),
    );
    for (key, value) in [
        ("PLAINBASE_S3_ENDPOINT", &config.storage.endpoint),
        ("PLAINBASE_S3_BUCKET", &config.storage.bucket),
        ("PLAINBASE_S3_ACCESS_KEY_ID", &config.storage.access_key_id),
        (
            "PLAINBASE_S3_SECRET_ACCESS_KEY",
            &config.storage.secret_access_key,
        ),
    ] {
        if let Some(value) = value {
            environment.insert(key.into(), value.clone());
        }
    }
    InvocationInputs::capture_for(environment)
}

pub use fixture_invocation as native_fixture_invocation;

/// Wires both auth services over a single app database and uses fast, real Argon2 for tests.
pub fn setup_service_fixture(db: &Arc<AppDb>) -> (SetupService, Arc<SessionService>) {
    setup_service_fixture_with_password_hasher(
        db,
        Arc::new(
            Argon2PasswordHasher::with_params(256, 1, 1, 16, 32)
                .expect("valid test Argon2 parameters"),
        ),
    )
}

pub fn setup_service_fixture_with_password_hasher(
    db: &Arc<AppDb>,
    password_hasher: Arc<dyn PasswordHasher>,
) -> (SetupService, Arc<SessionService>) {
    let hasher = Arc::new(TokenHasher);
    let clock = Arc::new(SystemClock);
    let sessions = Arc::new(SessionService::new(
        Arc::new(SessionTokenMinter::default()),
        hasher.clone(),
        Arc::new(SqlDelightSessionRepository::new(Arc::clone(db))),
        clock.clone(),
    ));
    let setup = SetupService::new(SetupServicePorts {
        minter: Arc::new(SetupTokenMinter::default()),
        hasher,
        setup_tokens: Arc::new(SqlDelightSetupTokenRepository::new(Arc::clone(db))),
        users: Arc::new(SqlDelightUserRepository::new(Arc::clone(db))),
        sessions: Arc::clone(&sessions),
        password_hasher,
        id_provider: Arc::new(UuidV7IdProvider),
        transactions: db.clone(),
        clock,
    });
    (setup, sessions)
}

pub type CommandFixtureError = Box<dyn Error + Send + Sync>;
pub type OfflineObjectStore = ObjectContentStore<dyn ObjectStoreClient>;
pub type CloseObservation = dyn Fn() -> Result<(), FixtureFailure> + Send + Sync;

/// Real resource openers and pre-rescue observations for offline command tests.
#[derive(Debug, Default)]
pub struct OfflineStoreFixture {
    state: Arc<OfflineStoreState>,
    closed: bool,
}

#[derive(Debug, Default)]
struct OfflineStoreState {
    observers: Arc<CloseObservers>,
    writable_opens: AtomicUsize,
    read_only_opens: AtomicUsize,
    drivers: Mutex<Vec<Arc<DriverCloseObservation>>>,
    connections: Mutex<Vec<Arc<SearchConnectionObservation>>>,
    clients: Mutex<Vec<Arc<TrackingRealClient>>>,
    stores: Mutex<Vec<Arc<OfflineObjectStore>>>,
    default_stores: Mutex<Vec<Arc<OfflineObjectStore>>>,
}

#[derive(Default)]
struct CloseObservers {
    client: Mutex<Option<Arc<CloseObservation>>>,
    connection: Mutex<Option<Arc<CloseObservation>>>,
    driver: Mutex<Option<Arc<CloseObservation>>>,
    failures: Mutex<IdentitySafeFailureAccumulator>,
}

impl fmt::Debug for CloseObservers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloseObservers").finish_non_exhaustive()
    }
}

impl CloseObservers {
    fn observe(&self, hook: &Mutex<Option<Arc<CloseObservation>>>) {
        let hook = fixture_lock(hook).clone();
        if let Some(hook) = hook {
            self.attempt(|| hook());
        }
    }

    fn attempt(&self, action: impl FnOnce() -> Result<(), FixtureFailure>) {
        let failure = match panic::catch_unwind(AssertUnwindSafe(action)) {
            Ok(result) => result.err(),
            Err(payload) => {
                Some(Arc::new(io::Error::other(panic_text(&*payload))) as FixtureFailure)
            }
        };
        fixture_lock(&self.failures).add(failure);
    }
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("panic with a non-text payload")
        .to_owned()
}

fn fixture_lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl OfflineStoreFixture {
    pub fn on_client_close(
        &self,
        hook: impl Fn() -> Result<(), FixtureFailure> + Send + Sync + 'static,
    ) {
        *fixture_lock(&self.state.observers.client) = Some(Arc::new(hook));
    }

    pub fn on_connection_close(
        &self,
        hook: impl Fn() -> Result<(), FixtureFailure> + Send + Sync + 'static,
    ) {
        *fixture_lock(&self.state.observers.connection) = Some(Arc::new(hook));
    }

    pub fn on_driver_close(
        &self,
        hook: impl Fn() -> Result<(), FixtureFailure> + Send + Sync + 'static,
    ) {
        *fixture_lock(&self.state.observers.driver) = Some(Arc::new(hook));
    }

    pub fn writable_opens(&self) -> usize {
        self.state.writable_opens.load(Ordering::Relaxed)
    }

    pub fn read_only_opens(&self) -> usize {
        self.state.read_only_opens.load(Ordering::Relaxed)
    }

    pub fn clients(&self) -> Vec<Arc<TrackingRealClient>> {
        fixture_lock(&self.state.clients).clone()
    }

    pub fn stores(&self) -> Vec<Arc<OfflineObjectStore>> {
        fixture_lock(&self.state.stores).clone()
    }

    pub fn connections(&self) -> Vec<Arc<SearchConnectionObservation>> {
        fixture_lock(&self.state.connections).clone()
    }

    pub fn drivers(&self) -> Vec<Arc<DriverCloseObservation>> {
        fixture_lock(&self.state.drivers).clone()
    }

    /// Callers can replace individual operations on the returned value.
    pub fn operations(&self) -> OfflineStoreOperations {
        self.operations_over(self.open_real_object())
    }

    /// Uses the production OBJECT constructor while retaining its returned store for rescue.
    pub fn production_operations(&self) -> OfflineStoreOperations {
        let default = OfflineStoreOperations::new().open_object;
        let state = Arc::clone(&self.state);
        self.operations_over(Arc::new(
            move |config, ignore_rules, is_dirty, rows_at_start| {
                let store = default(config, ignore_rules, is_dirty, rows_at_start)?;
                fixture_lock(&state.stores).push(Arc::clone(&store));
                fixture_lock(&state.default_stores).push(Arc::clone(&store));
                Ok(store)
            },
        ))
    }

    fn operations_over(&self, open_object: Arc<OpenObject>) -> OfflineStoreOperations {
        let mut operations = OfflineStoreOperations::new();
        let state = Arc::clone(&self.state);
        let open_driver = operations.open_driver;
        operations.open_driver = Arc::new(move |path| {
            state.writable_opens.fetch_add(1, Ordering::Relaxed);
            Ok(state.track_driver(open_driver(path)?))
        });
        let state = Arc::clone(&self.state);
        let open_read_only_driver = operations.open_read_only_driver;
        operations.open_read_only_driver = Arc::new(move |path| {
            state.read_only_opens.fetch_add(1, Ordering::Relaxed);
            Ok(state.track_driver(open_read_only_driver(path)?))
        });
        let state = Arc::clone(&self.state);
        operations.open_search = Arc::new(move |path| {
            SearchDb::with_connection_opener(path, |path| {
                let connection = Connection::open(path)
                    .map_err(|error| Arc::new(StoreError::caused_by(error.to_string(), error)))?;
                let observation = Arc::new(SearchConnectionObservation::default());
                fixture_lock(&state.connections).push(Arc::clone(&observation));
                Ok(Box::new(TrackingConnection {
                    connection,
                    observation,
                    observers: Arc::clone(&state.observers),
                }))
            })
        });
        operations.open_object = open_object;
        operations
    }

    pub fn open_real_object(&self) -> Arc<OpenObject> {
        let state = Arc::clone(&self.state);
        Arc::new(move |config, ignore_rules, is_dirty, rows_at_start| {
            state.open_object(config, ignore_rules, is_dirty, rows_at_start, || Ok(()))
        })
    }

    /// Fails after the real store is assembled, while the factory still owns client cleanup.
    pub fn open_object_then_fail(
        &self,
        failure: impl Fn() -> CommandFixtureError + Send + Sync + 'static,
    ) -> Arc<OpenObject> {
        let state = Arc::clone(&self.state);
        Arc::new(move |config, ignore_rules, is_dirty, rows_at_start| {
            state.open_object(config, ignore_rules, is_dirty, rows_at_start, || {
                Err(failure())
            })
        })
    }

    pub fn close(&mut self) -> Result<(), Stage0cProbeFailure> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }
        let observers = &self.state.observers;
        for store in std::mem::take(&mut *fixture_lock(&self.state.default_stores)) {
            observers.attempt(|| {
                if !store
                    .transport_state_for_test()
                    .is_some_and(|(closed, _)| closed)
                {
                    store.close();
                }
                Ok(())
            });
        }
        for client in self.clients() {
            if !client.delegate.is_closed_for_test() {
                observers.attempt(|| {
                    client.delegate.close();
                    Ok(())
                });
            }
        }
        Stage0cProbeFailure::finish(std::mem::take(&mut *fixture_lock(&observers.failures)))
    }
}

impl Drop for OfflineStoreFixture {
    fn drop(&mut self) {
        if let Err(failure) = self.close() {
            let _ = writeln!(
                io::stderr().lock(),
                "offline store fixture cleanup: {failure}"
            );
        }
    }
}

impl OfflineStoreState {
    fn track_driver(&self, mut driver: AppDb) -> AppDb {
        let observation = Arc::new(DriverCloseObservation::default());
        let observed = Arc::clone(&observation);
        let observers = Arc::clone(&self.observers);
        driver.set_close_observer_for_test(move || {
            observed.0.fetch_add(1, Ordering::SeqCst);
            observers.observe(&observers.driver);
        });
        fixture_lock(&self.drivers).push(observation);
        driver
    }

    fn open_object(
        &self,
        config: &PlainbaseConfig,
        ignore_rules: IgnoreRules,
        is_dirty: Arc<ObjectDirtyCheck>,
        rows_at_start: Arc<RowsAtStartProvider>,
        after_assembly: impl FnOnce() -> Result<(), CommandFixtureError>,
    ) -> Result<Arc<OfflineObjectStore>, ObjectStoreBuildError> {
        let store = ObjectContentStoreFactory::build_with_client(
            config,
            |config, io| {
                let client = Arc::new(TrackingRealClient {
                    delegate: S3ObjectClient::new(config, io)?,
                    close_count: AtomicUsize::new(0),
                    observers: Arc::clone(&self.observers),
                });
                fixture_lock(&self.clients).push(Arc::clone(&client));
                Ok(client as Arc<dyn ObjectStoreClient>)
            },
            |client, io| {
                let store = ObjectContentStoreFactory::build_store(
                    client,
                    io,
                    config,
                    ignore_rules,
                    is_dirty,
                    rows_at_start,
                )?;
                match after_assembly() {
                    Ok(()) => Ok(store),
                    Err(failure) => {
                        fixture_lock(&self.stores).push(Arc::new(store));
                        Err(failure)
                    }
                }
            },
        )?;
        let store = Arc::new(store);
        fixture_lock(&self.stores).push(Arc::clone(&store));
        Ok(store)
    }
}

#[derive(Debug, Default)]
pub struct DriverCloseObservation(AtomicUsize);

impl DriverCloseObservation {
    pub fn close_count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Default)]
pub struct SearchConnectionObservation {
    close_count: AtomicUsize,
    closed: AtomicBool,
}

impl SearchConnectionObservation {
    pub fn close_count(&self) -> usize {
        self.close_count.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

struct TrackingConnection {
    connection: Connection,
    observation: Arc<SearchConnectionObservation>,
    observers: Arc<CloseObservers>,
}

impl SearchDbConnection for TrackingConnection {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
        self.observation.close_count.fetch_add(1, Ordering::SeqCst);
        self.observers.observe(&self.observers.connection);
        SearchDbConnection::close(Box::new(self.connection))?;
        self.observation.closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Debug)]
pub struct TrackingRealClient {
    delegate: S3ObjectClient,
    close_count: AtomicUsize,
    observers: Arc<CloseObservers>,
}

impl TrackingRealClient {
    pub fn close_count(&self) -> usize {
        self.close_count.load(Ordering::SeqCst)
    }

    pub(super) fn record_close(&self) {
        self.close_count.fetch_add(1, Ordering::SeqCst);
        self.observers.observe(&self.observers.client);
    }

    #[must_use]
    pub fn transport_active(&self) -> bool {
        self.delegate.transport_active_for_test()
    }

    pub fn assert_transport_closed(&self) {
        assert!(
            self.delegate.is_closed_for_test(),
            "object transport is still open"
        );
        // Observe completion before fixture rescue, including any request still winding down.
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.transport_active() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!self.transport_active(), "object transport is still active");
    }
}

impl ObjectStoreClient for TrackingRealClient {
    fn head<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
        self.delegate.head(key)
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        max_bytes: Option<i64>,
    ) -> ObjectFuture<'a, Option<FetchedObject>> {
        self.delegate.get(key, max_bytes)
    }

    fn get_to_file<'a>(
        &'a self,
        key: &'a str,
        target: &'a Path,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, bool> {
        self.delegate
            .get_to_file(key, target, request_timeout_millis)
    }

    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
        condition: PutCondition,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        self.delegate
            .put(key, bytes, condition, content_type, request_timeout_millis)
    }

    fn put_from_file<'a>(
        &'a self,
        key: &'a str,
        source: &'a Path,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        self.delegate
            .put_from_file(key, source, content_type, request_timeout_millis)
    }

    fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()> {
        self.delegate.delete(key)
    }

    fn list<'a>(
        &'a self,
        prefix: &'a str,
        token: Option<&'a str>,
        max_keys: Option<i32>,
    ) -> ObjectFuture<'a, Listing> {
        self.delegate.list(prefix, token, max_keys)
    }

    fn close(&self) {
        self.record_close();
        self.delegate.close();
    }
}

/// Deletes fixture trees only after a successful run. Pass persistent paths, such as `TempDir::keep()`.
pub fn with_retained_directories<T>(
    directories: &[&Path],
    block: impl FnOnce() -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let result = block()?;
    for directory in directories {
        match fs::remove_dir_all(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(result)
}

pub fn with_empty_list_endpoint<T>(
    block: impl FnOnce(&str) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    with_endpoint(
        "200 OK",
        "application/xml",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ListBucketResult>\n    <IsTruncated>false</IsTruncated>\n</ListBucketResult>",
        &AtomicUsize::new(0),
        block,
    )
}

pub fn with_list_refusal_endpoint<T>(
    block: impl FnOnce(&str, &AtomicUsize) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let requests = AtomicUsize::new(0);
    with_endpoint(
        "503 Service Unavailable",
        "text/plain",
        "LIST refused",
        &requests,
        |endpoint| block(endpoint, &requests),
    )
}

fn with_endpoint<T>(
    status: &str,
    content_type: &str,
    body: &str,
    requests: &AtomicUsize,
    block: impl FnOnce(&str) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    listener.set_nonblocking(true)?;
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let stop = AtomicBool::new(false);
    let (run, cleanup) = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        reply_to_endpoint_request(stream, &response, requests, &stop)?
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        });
        let run = panic::catch_unwind(AssertUnwindSafe(|| block(&endpoint)));
        stop.store(true, Ordering::Relaxed);
        let cleanup = worker
            .join()
            .unwrap_or_else(|payload| Err(io::Error::other(panic_text(&*payload))));
        (run, cleanup)
    });
    match (run, cleanup) {
        (Ok(run), Ok(())) => run,
        (Ok(Ok(_)), Err(cleanup)) => Err(cleanup.into()),
        (Ok(Err(primary)), Err(cleanup)) => Err(Box::new(Stage0cProbeFailure(vec![
            primary.into(),
            Arc::new(cleanup),
        ]))),
        (Err(payload), cleanup) => {
            let cleanup = cleanup
                .err()
                .map(|error| Stage0cProbeFailure(vec![Arc::new(error)]));
            resume_with_cleanup(payload, cleanup.as_ref(), io::stderr().lock());
        }
    }
}

fn reply_to_endpoint_request(
    stream: TcpStream,
    response: &str,
    requests: &AtomicUsize,
    stop: &AtomicBool,
) -> io::Result<()> {
    let timeout = Duration::from_millis(100);
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = BufReader::new(stream);
    let mut last = [0; 4];
    let mut received = 0;
    while received < 16_384 {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "fixture HTTP request headers timed out",
            ));
        }
        let mut byte = [0];
        match stream.read_exact(&mut byte) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        }
        received += 1;
        last.rotate_left(1);
        last[3] = byte[0];
        if last == *b"\r\n\r\n" {
            requests.fetch_add(1, Ordering::SeqCst);
            return stream.get_mut().write_all(response.as_bytes());
        }
    }
    Err(io::Error::other(
        "fixture HTTP request headers exceeded 16 KiB",
    ))
}

const WATCHDOG_POLL: Duration = Duration::from_millis(100);
const LOCK_PROBE_DATA: &str = "PLAINBASE_LOCK_PROBE_DATA";
const LOCK_PROBE_LABEL: &str = "plainbase-stage0c-w1-lock-probe";
const PROBE_OUTPUT_CAPACITY: usize = 16;

#[derive(Debug, Default)]
pub struct Stage0cReadiness {
    signalled: Mutex<bool>,
    changed: Condvar,
}

impl Stage0cReadiness {
    pub fn signal(&self) {
        *self
            .signalled
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }
}

/// One monotonic deadline shared by a control's setup, assertions, and cleanup.
#[derive(Debug, Clone, Copy)]
pub struct Stage0cParentDeadline {
    pub deadline: Instant,
}

impl Stage0cParentDeadline {
    pub fn new(timeout: Duration) -> io::Result<Self> {
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "parent timeout is too large")
        })?;
        Ok(Self { deadline })
    }

    pub fn remaining(&self, max: Duration) -> Duration {
        self.deadline
            .saturating_duration_since(Instant::now())
            .min(max)
    }

    pub fn check(&self, description: &str) -> io::Result<()> {
        if self.remaining(Duration::MAX).is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{description} exceeded its absolute parent deadline"),
            ));
        }
        Ok(())
    }

    pub fn await_latch(
        &self,
        readiness: &Stage0cReadiness,
        description: &str,
        max: Duration,
    ) -> io::Result<bool> {
        self.check(description)?;
        let signalled = readiness
            .signalled
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let remaining = self.remaining(max);
        if remaining.is_zero() {
            return Ok(false);
        }
        let (signalled, _) = readiness
            .changed
            .wait_timeout_while(signalled, remaining, |signalled| !*signalled)
            .unwrap_or_else(PoisonError::into_inner);
        Ok(*signalled)
    }

    /// Waits for completion, leaving the caller in charge of joining and handling any panic.
    #[must_use]
    pub fn join<T>(&self, worker: &JoinHandle<T>, max: Duration) -> bool {
        let started = Instant::now();
        while !worker.is_finished() {
            let remaining = self.remaining(max.saturating_sub(started.elapsed()));
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(remaining.min(WATCHDOG_POLL));
        }
        true
    }

    pub fn wait_until_elapsed(
        &self,
        started: Instant,
        target: Duration,
        description: &str,
    ) -> io::Result<()> {
        loop {
            let pending = target.saturating_sub(started.elapsed());
            if pending.is_zero() {
                return Ok(());
            }
            self.check(description)?;
            thread::sleep(self.remaining(pending.min(WATCHDOG_POLL)));
        }
    }
}

#[derive(Debug)]
struct ProbeOutput {
    lines: Vec<String>,
    overflowed: bool,
}

impl ProbeOutput {
    fn read(mut reader: impl BufRead) -> io::Result<Self> {
        let mut output = Self {
            lines: Vec::new(),
            overflowed: false,
        };
        let mut chunk = Vec::new();
        while reader.read_until(b'\n', &mut chunk)? != 0 {
            let text = compat::decode_to_string(&chunk);
            let mut lines = compat::lines(&text).peekable();
            while let Some(line) = lines.next() {
                // CR, LF and CRLF terminate lines. A trailing separator adds no empty line.
                if line.is_empty() && lines.peek().is_none() && text.ends_with(['\r', '\n']) {
                    break;
                }
                if output.lines.len() == PROBE_OUTPUT_CAPACITY {
                    output.overflowed = true;
                    break;
                }
                output.lines.push(line.to_owned());
            }
            chunk.clear();
        }
        Ok(output)
    }
}

/// Owns both the probe process and the drain of its combined stdout and stderr.
#[derive(Debug)]
pub struct Stage0cOwnedChild {
    child: Mutex<Child>,
    drain: Mutex<Option<JoinHandle<io::Result<ProbeOutput>>>>,
    parent: Stage0cParentDeadline,
    label: &'static str,
}

impl Stage0cOwnedChild {
    pub fn spawn(
        mut command: Command,
        parent: Stage0cParentDeadline,
        label: &'static str,
    ) -> io::Result<Self> {
        parent.check(label)?;
        let (reader, writer) = io::pipe()?;
        command
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer);
        let drain = thread::Builder::new()
            .name(format!("{label}-output"))
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                let output = ProbeOutput::read(&mut reader);
                let closed = close_file(reader.into_inner());
                output.and_then(|output| closed.map(|()| output))
            })?;
        let child = command.spawn();
        // The parent must release its writer copies so the drain can see the child's EOF.
        drop(command);
        Ok(Self {
            child: Mutex::new(child?),
            drain: Mutex::new(Some(drain)),
            parent,
            label,
        })
    }

    pub(super) fn status(&self) -> io::Result<Option<ExitStatus>> {
        self.child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_wait()
    }

    /// Waits for the process, then consumes its captured output once.
    pub fn await_protocol(&self) -> io::Result<&'static str> {
        let status = loop {
            if let Some(status) = self.status()? {
                break status;
            }
            self.parent.check(&format!("{} process", self.label))?;
            thread::sleep(self.parent.remaining(WATCHDOG_POLL));
        };
        let output = self
            .join_drain(Duration::from_secs(2), "its bound")?
            .ok_or_else(|| {
                io::Error::other(format!(
                    "{} output drain had already been joined",
                    self.label
                ))
            })?;
        if output.overflowed {
            return Err(io::Error::other(format!(
                "{} output exceeded {PROBE_OUTPUT_CAPACITY} lines: {:?}",
                self.label, output.lines
            )));
        }
        if !status.success() {
            return Err(io::Error::other(format!(
                "{} exited {status}: {:?}",
                self.label, output.lines
            )));
        }
        let mut protocol = output.lines.iter().filter_map(|line| match line.as_str() {
            "HELD" => Some("HELD"),
            "AVAILABLE" => Some("AVAILABLE"),
            _ => None,
        });
        match (protocol.next(), protocol.next()) {
            (Some(value), None) => Ok(value),
            _ => Err(io::Error::other(format!(
                "{} protocol was not exact: {:?}",
                self.label, output.lines
            ))),
        }
    }

    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.status().is_ok_and(|status| status.is_some())
            && self
                .drain
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
    }

    pub fn close(&self) -> Result<(), Stage0cProbeFailure> {
        let mut failures = IdentitySafeFailureAccumulator::default();
        {
            let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
            match child.try_wait() {
                Ok(Some(_)) => {}
                status => {
                    if let Err(error) = status {
                        failures.add(Some(Arc::new(error)));
                    }
                    self.terminate(&mut child, &mut failures);
                }
            }
        }
        if let Err(error) = self.join_drain(Duration::from_secs(1), "cleanup") {
            failures.add(Some(Arc::new(error)));
        }
        Stage0cProbeFailure::finish(failures)
    }

    fn terminate(&self, child: &mut Child, failures: &mut IdentitySafeFailureAccumulator) {
        // Keep the Child locked through signalling so no other waiter can reap and release its PID.
        if let Err(error) = kill_process(Pid::from_child(child), Signal::TERM) {
            if child.try_wait().is_ok_and(|status| status.is_some()) {
                return;
            }
            failures.add(Some(Arc::new(io::Error::from(error))));
        }
        match Self::wait_for_exit(child, self.parent.remaining(Duration::from_secs(1))) {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => failures.add(Some(Arc::new(error))),
        }
        if let Err(error) = child.kill()
            && !child.try_wait().is_ok_and(|status| status.is_some())
        {
            failures.add(Some(Arc::new(error)));
        }
        // Reap briefly even after an expired watchdog so a killed child can finish exiting.
        let reap_bound = self
            .parent
            .remaining(Duration::from_secs(1))
            .max(Duration::from_millis(1));
        match Self::wait_for_exit(child, reap_bound) {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => failures.add(Some(Arc::new(error))),
        }
        failures.add(Some(Arc::new(io::Error::other(format!(
            "{} process survived termination",
            self.label
        )))));
    }

    fn wait_for_exit(child: &mut Child, timeout: Duration) -> io::Result<bool> {
        let started = Instant::now();
        loop {
            if child.try_wait()?.is_some() {
                return Ok(true);
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Ok(false);
            }
            thread::sleep(remaining.min(Duration::from_millis(1)));
        }
    }

    fn join_drain(&self, max: Duration, stage: &str) -> io::Result<Option<ProbeOutput>> {
        let mut drain = self.drain.lock().unwrap_or_else(PoisonError::into_inner);
        if drain
            .as_ref()
            .is_some_and(|worker| !self.parent.join(worker, max))
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} output drain survived {stage}", self.label),
            ));
        }
        drain
            .take()
            .map(|worker| {
                worker.join().map_err(|_| {
                    io::Error::other(format!("{} output drain panicked", self.label))
                })?
            })
            .transpose()
    }
}

impl Drop for Stage0cOwnedChild {
    fn drop(&mut self) {
        if !self.is_complete() {
            let _ = self.close();
        }
    }
}

/// Primary failure first, followed by cleanup failures with their original source chains.
#[derive(Debug)]
pub struct Stage0cProbeFailure(Vec<FixtureFailure>);

impl Stage0cProbeFailure {
    pub(super) fn finish(failures: IdentitySafeFailureAccumulator) -> Result<(), Self> {
        if failures.failure().is_none() {
            return Ok(());
        }
        Err(Self(failures.into_entries()))
    }

    pub fn entries(&self) -> &[FixtureFailure] {
        &self.0
    }
}

impl fmt::Display for Stage0cProbeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (primary, cleanup) = self.0.split_first().ok_or(fmt::Error)?;
        write!(f, "{primary}")?;
        for error in cleanup {
            write!(f, "\ncleanup: {error}")?;
        }
        Ok(())
    }
}

impl Error for Stage0cProbeFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.first().map(|error| error.as_ref() as &dyn Error)
    }
}

pub type TrackLockProbe<'a> = dyn Fn(&str, Arc<Stage0cOwnedChild>) -> io::Result<()> + 'a;

/// Observes DATA_DIR from a fresh process, so a same-process lock record cannot answer for the OS.
pub fn probe_data_dir_lock(
    data_dir: &Path,
    parent: Stage0cParentDeadline,
    track: Option<&TrackLockProbe<'_>>,
) -> Result<&'static str, Stage0cProbeFailure> {
    let mut command = Command::new(
        std::env::current_exe().map_err(|error| Stage0cProbeFailure(vec![Arc::new(error)]))?,
    );
    let module = module_path!()
        .split_once("::")
        .map_or("", |(_, module)| module);
    command
        .arg("--exact")
        .arg(if module.is_empty() {
            "data_dir_lock_probe_child".to_owned()
        } else {
            format!("{module}::data_dir_lock_probe_child")
        })
        .args(["--nocapture", "--format", "terse", "--test-threads=1"])
        .env(LOCK_PROBE_DATA, data_dir)
        .env("PLAINBASE_LOG_LEVEL", "ERROR");
    let child = Arc::new(
        Stage0cOwnedChild::spawn(command, parent, LOCK_PROBE_LABEL)
            .map_err(|error| Stage0cProbeFailure(vec![Arc::new(error)]))?,
    );
    let protocol = panic::catch_unwind(AssertUnwindSafe(|| {
        if let Some(track) = track {
            track("alarm shutdown lock probe", Arc::clone(&child))?;
        }
        child.await_protocol()
    }));
    let cleanup = child.close();
    let protocol = protocol.unwrap_or_else(|payload| {
        resume_with_cleanup(payload, cleanup.as_ref().err(), io::stderr().lock())
    });
    match (protocol, cleanup) {
        (Ok(protocol), Ok(())) => Ok(protocol),
        (Ok(_), Err(cleanup)) => Err(cleanup),
        (Err(error), cleanup) => {
            let mut failures = IdentitySafeFailureAccumulator::default();
            failures.add(Some(Arc::new(error)));
            if let Err(cleanup) = cleanup {
                for error in cleanup.0 {
                    failures.add(Some(error));
                }
            }
            Err(Stage0cProbeFailure(failures.into_entries()))
        }
    }
}

pub(super) fn resume_with_cleanup(
    payload: Box<dyn Any + Send>,
    cleanup: Option<&Stage0cProbeFailure>,
    mut diagnostics: impl Write,
) -> ! {
    // The original panic hook already reported the primary. Keep the payload intact for callers
    // that catch it, and report the cleanup entries in order before resuming the unwind.
    if let Some(cleanup) = cleanup {
        for failure in cleanup.entries() {
            let _ = writeln!(diagnostics, "cleanup: {failure}");
        }
    }
    panic::resume_unwind(payload);
}

#[test]
fn data_dir_lock_probe_child() -> io::Result<()> {
    let Some(data_dir) = std::env::var_os(LOCK_PROBE_DATA).map(PathBuf::from) else {
        return Ok(());
    };
    if let Some(lock) = DataDirLock::try_acquire(&data_dir, Marker::DataDir)? {
        lock.release()?;
        println!("AVAILABLE");
    } else {
        println!("HELD");
    }
    Ok(())
}
