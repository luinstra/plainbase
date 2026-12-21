//! In-process coverage of serving gates, resource ownership, cleanup, and primary failures.

use std::collections::BTreeSet;
use std::error::Error;
use std::fs::{self, File};
use std::future::{Future, pending};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, symlink};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use axum::body::Body;
use http::{Request, header};
use indexmap::IndexMap;
use plainbase_cli::cli::{CommandOutput, CommandOutputError, WriteIntent};
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::{LocalStoreInputs, ServerOpeners};
use plainbase_cli::{RunFailureSource, RunOutcome, ServingObjectStore, exit_code, run_server};
use plainbase_config::{
    AuthMode, ConfigLoader, ManagedRootsFile, PlainbaseConfig, RootsConfig, RootsOrigin,
};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::{PageId, PageIndex, ProposalId};
use plainbase_domain::principal::{Agent, MintedToken, Principal};
use plainbase_domain::repository::{
    AgentMode, IdMapRepository, ProposalOperation, ProposalRepository, ProposalRow, ProposalStatus,
    StoreError, Supersession,
};
use plainbase_domain::root::{
    HistoryMode, Root, RootAvailability, RootBackend, RootName, RootedPath, UnavailableCause,
};
use plainbase_domain::service::{
    ApplyOutcome, AssetWriteOutcome, CitationFactory, CreateIntent, CreateOutcome, MutatingFacade,
    ProposalFacade, ProposalService, ProposalSummaryView, ProposalView, ProposeCommand,
    ProposeOutcome, RebaseOutcome, ReindexResult, RejectOutcome, SaveRequest, SaveResult,
    ServiceError, WriteOrigin, WritePipeline,
};
use plainbase_fs::{DataDirLock, LocalContentStore, Marker, RealFileAtomics, close_file};
use plainbase_http::mcp::MCP_PATH;
use plainbase_http::{HttpAdmission, RouteState};
use plainbase_lifecycle::{
    CleanupDomain, LifecycleFailure, StopCause, StopLatch, TerminationSignal,
};
use plainbase_store::app_db::{
    AppDb, AppDbCleanupFailure, DatabaseFactory, DatabaseVersionError, SqliteIdMapRepository,
    SqliteProposalRepository, query,
};
use plainbase_store::search::SearchDb;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use rusqlite::{Connection, OpenFlags, OptionalExtension, named_params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tracing::span::{Attributes, Record};
use tracing::subscriber::Interest;
use tracing::{Dispatch, Event, Id, Level, Metadata, Subscriber};

use support::child::{
    FixtureWorkers, IN_PROCESS_RUN_DEADLINE, object_config_for_ownership, run_server_bounded,
    with_fixture_scope,
};
use support::command::{CommandFixtureError, Stage0cParentDeadline};
use support::fake_watch::with_fake_watches;
use support::mcp::{McpResponse, mcp_http1_request};
use support::{LogCapture, LogEvent};

pub mod support;

pub const OVER_CAP_BODY_FRAMINGS: [&str; 2] = ["content-length", "chunked"];
pub const H1_CHUNKED_CASES: [bool; 2] = [false, true];

pub type Timeline = Arc<Mutex<Vec<String>>>;

#[derive(Debug, Default)]
pub struct RecordingOutput {
    pub errors: Mutex<Vec<String>>,
    timeline: Timeline,
}

impl RecordingOutput {
    pub fn new(timeline: Timeline) -> Self {
        Self {
            errors: Mutex::default(),
            timeline,
        }
    }
}

impl CommandOutput for RecordingOutput {
    fn result(&self, _: &str, _: bool) -> Result<(), CommandOutputError> {
        Ok(())
    }

    fn error(&self, text: &str) -> Result<(), CommandOutputError> {
        let mut errors = self.errors.lock().unwrap_or_else(PoisonError::into_inner);
        errors.push(text.to_owned());
        self.timeline
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("error:{text}"));
        Ok(())
    }

    fn intent(&self, _: &WriteIntent) -> Result<(), CommandOutputError> {
        Ok(())
    }
}

struct LogTimeline {
    capture: LogCapture,
    timeline: Timeline,
}

impl Subscriber for LogTimeline {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.capture.enabled(metadata)
    }

    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        self.capture.register_callsite(metadata)
    }

    fn new_span(&self, attributes: &Attributes<'_>) -> Id {
        self.capture.new_span(attributes)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut log = LogEvent::default();
        event.record(&mut log);
        let level = event.metadata().level().as_str().to_ascii_lowercase();
        // Write at emission so command output and log events share one ordering.
        self.timeline
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{level}:{}", log.message));
        self.capture.event(event);
    }
}

/// Scope this dispatcher around the run, including workers that inherit the caller's dispatcher.
pub fn log_timeline(timeline: Timeline) -> (Dispatch, LogCapture) {
    let capture = LogCapture::new(None, Some("::application"));
    let dispatch = Dispatch::new(LogTimeline {
        capture: capture.clone(),
        timeline,
    });
    (dispatch, capture)
}

pub const START_CONTROL_WAIT: Duration = Duration::from_secs(10);
pub const HOOK_OPERATION_WAIT: Duration = Duration::from_secs(15);
pub const RUN_COMPLETION_WAIT: Duration = Duration::from_secs(15);
pub const H1_PARENT_CEILING: Duration = Duration::from_secs(60);
pub const H1_WARNING_OVERRUN: Duration = Duration::from_millis(8_500);
pub const H1_POLL: Duration = Duration::from_millis(100);
pub const H1_CLEANUP: Duration = Duration::from_secs(10);
pub const H2_PARENT_CEILING: Duration = Duration::from_secs(60);
pub const H2_ENGINE_CANCEL_WAIT: Duration = Duration::from_secs(5);
pub const H2_WARNING_OVERRUN: Duration = Duration::from_millis(8_500);
pub const H2_POLL: Duration = Duration::from_millis(100);
pub const H2_CLEANUP: Duration = Duration::from_secs(10);

pub fn remaining_millis(deadline: &Stage0cParentDeadline) -> io::Result<Duration> {
    let remaining = deadline.remaining(Duration::MAX);
    let whole_millis = remaining.saturating_sub(Duration::from_nanos(u64::from(
        remaining.subsec_nanos() % 1_000_000,
    )));
    if whole_millis.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "bounded H1 parent deadline expired",
        ));
    }
    Ok(whole_millis)
}

/// An explicit port of zero leaves port selection to the server's bind.
pub fn local_config(content: &Path, data: &Path, port: Option<u16>) -> io::Result<PlainbaseConfig> {
    let port = match port {
        Some(port) => port,
        None => free_port()?,
    };
    let mut config = PlainbaseConfig::new(
        content.to_owned(),
        data.to_owned(),
        Ipv4Addr::LOCALHOST.to_string(),
        i32::from(port),
    );
    config.git.enabled = Some(false);
    Ok(config)
}

pub fn object_config_from_env(
    content: &Path,
    data: &Path,
    endpoint_port: u16,
    port: Option<u16>,
    git_enabled: bool,
) -> FixtureResult<PlainbaseConfig> {
    let port = match port {
        Some(port) => port,
        None => free_port()?,
    };
    let endpoint = format!("https://127.0.0.1:{endpoint_port}");
    let mut config = object_config_for_ownership(content, data, &endpoint, git_enabled)?;
    config.port = i32::from(port);
    Ok(config)
}

pub fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?
        .local_addr()?
        .port())
}

#[must_use = "a bind failure other than an occupied port must be handled"]
pub fn is_port_bound(port: u16) -> io::Result<bool> {
    match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => Ok(true),
        Err(error) => Err(error),
    }
}

#[derive(Debug)]
pub struct RawHttpResponse {
    pub status_code: i32,
    pub headers: IndexMap<String, String>,
    pub body: String,
}

pub fn open_raw_http_socket(port: u16) -> io::Result<BufReader<TcpStream>> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let socket = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    // Keep any read-ahead available to the next response on this connection.
    Ok(BufReader::new(socket))
}

pub fn raw_http_get(socket: &mut BufReader<TcpStream>) -> io::Result<RawHttpResponse> {
    socket
        .get_mut()
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n")?;
    socket.get_mut().flush()?;
    read_raw_http_response(socket)
}

pub fn raw_http_discussion_post(
    socket: &mut BufReader<TcpStream>,
    page_id: &str,
    token: &str,
) -> io::Result<RawHttpResponse> {
    let body = "{}";
    let request = format!(
        "POST /api/v1/pages/{page_id}/discussions HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    write_ascii(socket.get_mut(), &request)?;
    socket.get_mut().flush()?;
    read_raw_http_response(socket)
}

pub fn write_incomplete_put(
    socket: &mut BufReader<TcpStream>,
    page_id: &str,
    token: &str,
    etag: &str,
    chunked: bool,
) -> io::Result<()> {
    let framing = if chunked {
        "Transfer-Encoding: chunked"
    } else {
        "Content-Length: 4096"
    };
    let headers = format!(
        "PUT /api/v1/pages/{page_id} HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Authorization: Bearer {token}\r\n\
         If-Match: {etag}\r\n\
         Content-Type: text/markdown\r\n\
         {framing}\r\n\
         Connection: close\r\n\r\n"
    );
    let socket = socket.get_mut();
    write_ascii(socket, &headers)?;
    // Both framings promise 4096 bytes while leaving the body unfinished.
    if chunked {
        socket.write_all(b"1000\r\n")?;
    }
    write!(socket, "---\nid: {page_id}\ntitle: Held\n---\n\n# Held\n")?;
    socket.flush()
}

fn write_ascii(writer: &mut impl Write, text: &str) -> io::Result<()> {
    let bytes: Vec<u8> = text
        .chars()
        .map(|character| {
            if character.is_ascii() {
                character as u8
            } else {
                b'?'
            }
        })
        .collect();
    writer.write_all(&bytes)
}

pub fn read_raw_http_response(reader: &mut impl BufRead) -> io::Result<RawHttpResponse> {
    let mut skip_lf = false;
    let status = read_latin1_line(reader, &mut skip_lf)?
        .ok_or_else(|| unexpected_eof("raw HTTP response ended before status line"))?;
    let mut headers = IndexMap::new();
    loop {
        let line = read_latin1_line(reader, &mut skip_lf)?
            .ok_or_else(|| unexpected_eof("raw HTTP response ended before headers"))?;
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .filter(|(name, _)| !name.is_empty())
            .ok_or_else(|| invalid_data(format!("malformed raw HTTP header: {line}")))?;
        headers.insert(compat::lowercase(name), compat::trim(value).to_owned());
    }
    let length = headers
        .get("content-length")
        .and_then(|value| compat::to_int_or_null(value))
        .ok_or_else(|| invalid_data("raw HTTP response has no Content-Length"))?;
    let length = usize::try_from(length)
        .map_err(|_| invalid_data("raw HTTP response has a negative Content-Length"))?;
    let mut body = Vec::new();
    // Consume the header terminator even for an empty body on a reused connection.
    skip_optional_lf(reader, &mut skip_lf)?;
    reader.take(length as u64).read_to_end(&mut body)?;
    if body.len() != length {
        return Err(unexpected_eof(
            "raw HTTP response ended before its Content-Length",
        ));
    }
    let code = status
        .split_once(' ')
        .map_or(status.as_str(), |(_, code)| code);
    let code = code.split_once(' ').map_or(code, |(code, _)| code);
    let status_code = compat::to_int_or_null(code)
        .ok_or_else(|| invalid_data(format!("invalid HTTP status: {status}")))?;
    Ok(RawHttpResponse {
        status_code,
        headers,
        body: body.into_iter().map(char::from).collect(),
    })
}

fn read_latin1_line(reader: &mut impl BufRead, skip_lf: &mut bool) -> io::Result<Option<String>> {
    skip_optional_lf(reader, skip_lf)?;
    let mut text = String::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok((!text.is_empty()).then_some(text));
        }
        if let Some(end) = available
            .iter()
            .position(|byte| matches!(byte, b'\r' | b'\n'))
        {
            text.extend(available[..end].iter().copied().map(char::from));
            *skip_lf = available[end] == b'\r';
            reader.consume(end + 1);
            return Ok(Some(text));
        }
        text.extend(available.iter().copied().map(char::from));
        let count = available.len();
        reader.consume(count);
    }
}

fn skip_optional_lf(reader: &mut impl BufRead, skip_lf: &mut bool) -> io::Result<()> {
    if std::mem::take(skip_lf) && reader.fill_buf()?.first() == Some(&b'\n') {
        reader.consume(1);
    }
    Ok(())
}

fn unexpected_eof(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, message)
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub type FixtureResult<T> = Result<T, CommandFixtureError>;
type SaveObserver = dyn Fn(&dyn MutatingFacade, &Principal, SaveRequest) -> Result<SaveResult, ServiceError>
    + Send
    + Sync;
type ProposeObserver = dyn Fn(&dyn ProposalFacade, &Principal, ProposeCommand) -> Result<ProposeOutcome, ServiceError>
    + Send
    + Sync;

struct ObservedMutations {
    delegate: Arc<dyn MutatingFacade>,
    save: Arc<SaveObserver>,
}

impl MutatingFacade for ObservedMutations {
    fn shares_write_pipeline_for_tests(&self, pipeline: &WritePipeline) -> bool {
        self.delegate.shares_write_pipeline_for_tests(pipeline)
    }

    fn save(
        &self,
        principal: &Principal,
        request: SaveRequest,
    ) -> Result<SaveResult, ServiceError> {
        (self.save)(self.delegate.as_ref(), principal, request)
    }

    fn create(
        &self,
        principal: &Principal,
        intent: CreateIntent,
        origin: WriteOrigin,
    ) -> Result<CreateOutcome, ServiceError> {
        self.delegate.create(principal, intent, origin)
    }

    fn write_asset(
        &self,
        principal: &Principal,
        page_id: PageId,
        filename: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        expected_root: Option<&RootName>,
    ) -> Result<AssetWriteOutcome, ServiceError> {
        self.delegate
            .write_asset(principal, page_id, filename, bytes, hasher, expected_root)
    }

    fn rescan(&self, principal: &Principal) -> Result<Arc<PageIndex>, ServiceError> {
        self.delegate.rescan(principal)
    }

    fn reindex(&self, principal: &Principal) -> Result<ReindexResult, ServiceError> {
        self.delegate.reindex(principal)
    }
}

struct ObservedProposals {
    delegate: Arc<dyn ProposalFacade>,
    propose: Arc<ProposeObserver>,
}

impl ProposalFacade for ObservedProposals {
    fn shares_proposal_service_for_tests(&self, proposals: &ProposalService) -> bool {
        self.delegate.shares_proposal_service_for_tests(proposals)
    }

    fn propose(
        &self,
        principal: &Principal,
        command: ProposeCommand,
    ) -> Result<ProposeOutcome, ServiceError> {
        (self.propose)(self.delegate.as_ref(), principal, command)
    }

    fn reject(
        &self,
        principal: &Principal,
        id: ProposalId,
        comment: Option<&str>,
    ) -> Result<RejectOutcome, ServiceError> {
        self.delegate.reject(principal, id, comment)
    }

    fn approve(&self, principal: &Principal, id: ProposalId) -> Result<ApplyOutcome, ServiceError> {
        self.delegate.approve(principal, id)
    }

    fn rebase(&self, principal: &Principal, id: ProposalId) -> Result<RebaseOutcome, ServiceError> {
        self.delegate.rebase(principal, id)
    }

    fn list(&self, principal: &Principal) -> Result<Vec<ProposalSummaryView>, ServiceError> {
        self.delegate.list(principal)
    }

    fn get(
        &self,
        principal: &Principal,
        id: ProposalId,
    ) -> Result<Option<ProposalView>, ServiceError> {
        self.delegate.get(principal, id)
    }
}

fn observe_saves(control: &mut ServerRunControl, save: Arc<SaveObserver>) {
    control.build_route_parts = Box::new(move |build| {
        let save = Arc::clone(&save);
        Ok(build()?.with_mutating(move |delegate| Arc::new(ObservedMutations { delegate, save })))
    });
}

fn observe_proposals(
    control: &mut ServerRunControl,
    builds: Arc<AtomicUsize>,
    propose: Arc<ProposeObserver>,
) {
    control.build_route_parts = Box::new(move |build| {
        builds.fetch_add(1, Ordering::SeqCst);
        let propose = Arc::clone(&propose);
        Ok(build()?
            .with_proposals(move |delegate| Arc::new(ObservedProposals { delegate, propose })))
    });
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keep the directory until every tracked caller has released it, including after an assertion fails.
pub fn with_local_fixture<T>(
    body: impl FnOnce(&Path, &Path, &FixtureWorkers) -> FixtureResult<T>,
) -> FixtureResult<T> {
    const README: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run_ownership/readme.md"
    ));
    let directory = tempfile::Builder::new()
        .prefix("plainbase-server-run")
        .tempdir()?;
    with_fixture_scope(directory, |base, workers| {
        let content = base.join("content");
        let data = base.join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        write_fixture(&content.join("readme.md"), README.as_bytes())?;
        body(&content, &data, workers)
    })
}

#[must_use = "cleanup must check lock ownership"]
pub fn data_dir_lock_held(data: &Path) -> io::Result<bool> {
    let Some(lock) = DataDirLock::try_acquire(data, Marker::DataDir)? else {
        return Ok(true);
    };
    lock.release()?;
    Ok(false)
}

pub fn require_lock_held(data: &Path) -> io::Result<()> {
    if !data_dir_lock_held(data)? {
        return Err(io::Error::other(
            "DATA_DIR lock was released before resource cleanup",
        ));
    }
    Ok(())
}

pub fn require_lock_available(data: &Path) -> io::Result<()> {
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .ok_or_else(|| io::Error::other("DATA_DIR lock was not released"))?
        .release()
}

#[derive(Clone, Copy, Debug)]
pub enum RunResource<'a> {
    Driver(&'a AppDb),
    Search(&'a SearchDb),
    Object(&'a ServingObjectStore),
}

#[derive(Debug)]
pub enum RunObservation<'a> {
    LockHeld {
        resource: RunResource<'a>,
        held: bool,
    },
    AfterClose(RunResource<'a>),
}

/// Runs the real dependent closes and samples the data lock at their entry.
pub fn observing_control(
    data: &Path,
    observer: impl Fn(RunObservation<'_>) + Send + Sync + 'static,
) -> ServerRunControl {
    let data = data.to_owned();
    let driver_data = data.clone();
    let search_data = data.clone();
    let observer = Arc::new(observer);
    let driver_observer = Arc::clone(&observer);
    let search_observer = Arc::clone(&observer);
    ServerRunControl {
        start_server: Box::new(|_, _| Ok(())),
        close_driver: Box::new(move |driver| {
            observe_close(
                &driver_data,
                RunResource::Driver(driver),
                &*driver_observer,
                || driver.close(),
            )
            .map_err(store_error)?
        }),
        close_search: Box::new(move |search| {
            observe_close(
                &search_data,
                RunResource::Search(search),
                &*search_observer,
                || search.close(),
            )
            .map_err(store_error)?
        }),
        close_object: Box::new(move |object| {
            observe_close(&data, RunResource::Object(object), &*observer, || {
                object.close();
                Ok(())
            })?
        }),
        ..ServerRunControl::default()
    }
}

fn observe_close<T>(
    data: &Path,
    resource: RunResource<'_>,
    observer: &impl Fn(RunObservation<'_>),
    close: impl FnOnce() -> T,
) -> io::Result<T> {
    let held = data_dir_lock_held(data)?;
    observer(RunObservation::LockHeld { resource, held });
    // Record the attempted close even when the delegate fails or unwinds.
    let outcome = catch_unwind(AssertUnwindSafe(close));
    observer(RunObservation::AfterClose(resource));
    match outcome {
        Ok(result) => Ok(result),
        Err(payload) => resume_unwind(payload),
    }
}

#[must_use = "the fingerprint distinguishes a missing tree from an empty one"]
pub fn tree_fingerprint(root: &Path) -> io::Result<Option<String>> {
    if !root.try_exists()? {
        return Ok(None);
    }
    let mut paths = Vec::new();
    let mut directories = Vec::new();
    if fs::symlink_metadata(root)?.is_dir() {
        directories.push(root.to_owned());
    }
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                directories.push(entry.path());
            }
            paths.push(entry.path());
        }
    }
    // The walk does not descend symlinks, but each entry's type and bytes follow its target.
    paths.sort_unstable_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
    let mut digest = Sha256::new();
    for path in paths {
        let relative = path
            .strip_prefix(root)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        digest.update(compat::decode_to_string(
            relative.as_os_str().as_encoded_bytes(),
        ));
        digest.update([u8::from(!path.is_dir())]);
        if path.is_file() {
            digest.update(fs::read(path)?);
        }
    }
    Ok(Some(
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    ))
}

pub fn seed_current_database(path: &Path) -> FixtureResult<()> {
    seed_observation(path, 100)
}

pub fn seed_observation(path: &Path, observation_id: i64) -> FixtureResult<()> {
    let upsert = query("RootObservation", "upsertObservation")?;
    let db = DatabaseFactory::create_driver(path)?.initialize(|db| {
        db.autocommit(|connection| {
            connection
                .execute(
                    upsert,
                    named_params! {
                        ":root": RootName::PRIMARY.value(), ":observationId": observation_id,
                    },
                )
                .map_err(store_error)?;
            Ok::<(), StoreError>(())
        })
    })?;
    Ok(db.close()?)
}

pub fn seed_binding(
    path: &Path,
    root: RootName,
    path_in_root: TreePath,
    id: PageId,
    materialized: bool,
) -> FixtureResult<()> {
    let db = Arc::new(DatabaseFactory::create_driver(path)?);
    let bound = SqliteIdMapRepository::new(Arc::clone(&db))
        .bind(
            &RootedPath {
                root,
                path: path_in_root,
            },
            id,
            materialized,
            &Supersession::none(),
        )
        .map(|_| ());
    let closed = db.close();
    match (bound, closed) {
        (Err(primary), Err(secondary)) => Err(AppDbCleanupFailure {
            primary,
            suppressed: vec![Arc::new(secondary)],
        }
        .into()),
        (bound, closed) => Ok(bound.and(closed)?),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RootObservationWrite {
    pub root: RootName,
    pub observation_id: i64,
    pub thread: ThreadId,
}

#[derive(Debug, Default)]
pub struct ProductionOracleDriver {
    observation_writes: Mutex<Vec<Result<RootObservationWrite, Arc<StoreError>>>>,
    detached_observation_tokens: Mutex<Vec<Result<Option<i64>, Arc<StoreError>>>>,
}

impl ProductionOracleDriver {
    /// Traces the guard's query entry and the observation writes on every pooled connection.
    pub fn open(
        self: &Arc<Self>,
        path: &Path,
        detached_root: RootName,
    ) -> Result<AppDb, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(store_error)?;
        }
        let path = path.to_owned();
        let oracle = Arc::clone(self);
        DatabaseFactory::migrate_or_close(AppDb::new(
            move || {
                let mut connection = Connection::open(&path)?;
                let oracle = Arc::clone(&oracle);
                let path = path.clone();
                let detached_root = detached_root.clone();
                connection.trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
                    Some(move |event: TraceEvent<'_>| match event {
                        TraceEvent::Stmt(_, sql)
                            if normalize_sql(sql) == "SELECT DISTINCT ROOT FROM ID_MAP" =>
                        {
                            // The boot guard reads after the signal drain commits. Use a separate read-only
                            // connection so the trace cannot recursively invoke itself or borrow the serving pool.
                            let token = read_observation(&path, &detached_root).map_err(Arc::new);
                            lock(&oracle.detached_observation_tokens).push(token);
                        }
                        TraceEvent::Profile(statement, _)
                            if normalize_sql(&statement.sql())
                                .starts_with("INSERT INTO ROOT_OBSERVATION") =>
                        {
                            let write = observation_write(statement.expanded_sql().as_deref());
                            lock(&oracle.observation_writes).push(write.map_err(Arc::new));
                        }
                        _ => {}
                    }),
                )?;
                Ok(connection)
            },
            Duration::from_millis(3000),
        ))
        .map_err(store_error)
    }

    pub fn detached_root_queries(&self) -> usize {
        lock(&self.detached_observation_tokens).len()
    }

    pub fn detached_observation_tokens(&self) -> FixtureResult<Vec<Option<i64>>> {
        Ok(lock(&self.detached_observation_tokens)
            .iter()
            .cloned()
            .collect::<Result<_, _>>()?)
    }

    pub fn observation_writes(&self) -> FixtureResult<Vec<RootObservationWrite>> {
        Ok(lock(&self.observation_writes)
            .iter()
            .cloned()
            .collect::<Result<_, _>>()?)
    }
}

fn observation_write(expanded_sql: Option<&str>) -> Result<RootObservationWrite, StoreError> {
    let (root, observation_id) = expanded_sql
        .and_then(|sql| sql.split_once("VALUES ("))
        .and_then(|(_, sql)| sql.split_once(')'))
        .and_then(|(values, _)| values.split_once(','))
        .ok_or_else(|| {
            StoreError::new("root_observation write did not bind root and observation")
        })?;
    // The validated root slug cannot contain quotes or commas in SQLite's expanded parameters.
    let root = root
        .trim()
        .strip_prefix('\'')
        .and_then(|root| root.strip_suffix('\''))
        .ok_or_else(|| StoreError::new("root_observation write did not bind root"))?;
    Ok(RootObservationWrite {
        root: RootName::require(root).map_err(store_error)?,
        observation_id: observation_id.trim().parse().map_err(store_error)?,
        thread: thread::current().id(),
    })
}

fn read_observation(path: &Path, root: &RootName) -> Result<Option<i64>, StoreError> {
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(store_error)?;
    let select = query("RootObservation", "selectObservation")?;
    let observed = connection
        .query_row(select, [root.value()], |row| row.get(0))
        .optional()
        .map_err(store_error);
    let closed = connection.close().map_err(|(_, error)| store_error(error));
    observed.and_then(|observation| closed.map(|()| observation))
}

fn normalize_sql(sql: &str) -> String {
    sql.trim()
        .trim_end_matches(';')
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase()
}

fn store_error(error: impl std::error::Error + Send + Sync + 'static) -> StoreError {
    StoreError::caused_by(error.to_string(), error)
}

fn write_fixture(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(bytes);
    let closed = close_file(file);
    written.and(closed)
}

#[derive(Debug)]
struct RunningFixture {
    address: SocketAddr,
    admission: Arc<HttpAdmission>,
    route_state: RouteState,
    stop: Option<mpsc::Sender<()>>,
    runner: JoinHandle<RunOutcome>,
}

impl RunningFixture {
    fn start(
        workers: &FixtureWorkers,
        name: &str,
        config: PlainbaseConfig,
        openers: ServerOpeners,
        mut control: ServerRunControl,
        deadline: Stage0cParentDeadline,
    ) -> FixtureResult<Self> {
        let latch = Arc::new(OnceLock::<Arc<StopLatch>>::new());
        let (ready, bound) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let stopped = Mutex::new(stopped);
        let route_state = Arc::new(OnceLock::new());
        let create_http = control.create_http_server;
        control.create_http_server = Box::new({
            let route_state = Arc::clone(&route_state);
            move |config, state, frontend, failures, latch, http| {
                let _ = route_state.set(state.clone());
                create_http(config, state, frontend, failures, latch, http)
            }
        });
        control.arm = Some(Box::new({
            let latch = latch.clone();
            move |armed| {
                let _ = latch.set(armed);
            }
        }));
        control.on_ready = Some(Box::new(move |server, address| {
            let route_state = route_state
                .get()
                .ok_or_else(|| invalid_data("no serving route state"))?;
            ready.send((address, server.admission().clone(), route_state.clone()))?;
            // A dropped controller also releases the run when its test unwinds.
            let stopped = lock(&stopped).recv_timeout(deadline.remaining(Duration::MAX));
            let latch = latch
                .get()
                .ok_or_else(|| io::Error::other("the serving stop latch was not armed"))?;
            let _ = latch.request(StopCause::Signal(TerminationSignal::Terminate.number()));
            match stopped {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
                Err(error) => Err(error.into()),
            }
        }));
        let runner = workers.start(name, move || {
            run_server(
                &config,
                &RecordingOutput::default(),
                &with_fake_watches(openers),
                control,
            )
        })?;
        let (address, admission, route_state) = match bound
            .recv_timeout(deadline.remaining(Duration::MAX))
        {
            Ok(bound) => bound,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let outcome = join_worker(runner, deadline, name)?;
                return Err(io::Error::other(format!("{name} did not start: {outcome:?}")).into());
            }
            Err(error) => {
                return Err(io::Error::other(format!("{name} did not start: {error}")).into());
            }
        };
        Ok(Self {
            address,
            admission,
            route_state,
            stop: Some(stop),
            runner,
        })
    }

    fn mint_agent(&self, label: &'static str, mode: AgentMode) -> FixtureResult<MintedToken> {
        let admitted = self
            .admission
            .try_admit()
            .map_err(|refusal| io::Error::other(refusal.message()))?;
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let mint = self.route_state.blocking().run(&admitted, move |services| {
            services.tokens().mint(label, mode, None)
        });
        Ok(runtime.block_on(mint)??)
    }

    fn request_stop(&mut self) {
        drop(self.stop.take());
    }

    fn finish(mut self, deadline: Stage0cParentDeadline) -> FixtureResult<RunOutcome> {
        self.request_stop();
        Ok(join_worker(self.runner, deadline, "serving owner")?)
    }
}

pub fn join_worker<T>(
    worker: JoinHandle<T>,
    deadline: Stage0cParentDeadline,
    label: &str,
) -> io::Result<T> {
    if !deadline.join(&worker, Duration::MAX) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{label} survived its deadline"),
        ));
    }
    match worker.join() {
        Ok(result) => Ok(result),
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// Joins finished callers while retaining any survivors for a later cleanup attempt.
pub fn join_fixture_workers<T>(
    callers: &mut Vec<JoinHandle<T>>,
    deadline: Stage0cParentDeadline,
) -> io::Result<Vec<thread::Result<T>>> {
    for caller in callers.iter() {
        let _ = deadline.join(caller, Duration::MAX);
    }
    let joined = callers
        .extract_if(.., |caller| caller.is_finished())
        .map(JoinHandle::join)
        .collect();
    if callers.is_empty() {
        return Ok(joined);
    }
    let survivors = callers
        .iter()
        .map(|worker| format!("{}(running)", worker.thread().name().unwrap_or("unnamed")))
        .collect::<Vec<_>>()
        .join(", ");
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!("surviving in-process caller(s) before fixture cleanup: {survivors}"),
    ))
}

fn wait_for(
    deadline: Stage0cParentDeadline,
    interval: Duration,
    label: &str,
    condition: impl Fn() -> bool,
) -> io::Result<()> {
    while !condition() {
        deadline.check(label)?;
        thread::sleep(deadline.remaining(interval));
    }
    Ok(())
}

fn wire_request(
    address: SocketAddr,
    request: Request<Body>,
    deadline: Stage0cParentDeadline,
) -> FixtureResult<McpResponse> {
    wire_request_until(address, request, deadline, pending())
}

fn wire_request_until(
    address: SocketAddr,
    request: Request<Body>,
    deadline: Stage0cParentDeadline,
    cancelled: impl Future<Output = ()>,
) -> FixtureResult<McpResponse> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let request = tokio::time::timeout(deadline.remaining(Duration::MAX), async {
            let stream = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::TcpStream::connect(address),
            )
            .await??;
            mcp_http1_request(stream, request).await
        });
        tokio::select! {
            result = request => result?,
            () = cancelled => Err(io::Error::other("wire client cancelled during cleanup").into()),
        }
    })
}

fn page_request(method: &str, page_id: &str, token: &str) -> http::request::Builder {
    Request::builder()
        .method(method)
        .uri(format!("/api/v1/pages/{page_id}"))
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONNECTION, "close")
}

#[test]
fn disabled_ordinary_serve_never_constructs_a_companion_worker_after_real_readiness()
-> FixtureResult<()> {
    ordinary_serve_bound_port()?;
    Ok(())
}

#[test]
fn ordinary_serve_releases_its_ephemeral_tcp_port_on_return() -> FixtureResult<()> {
    ordinary_serve_releases_bound_port()
}

#[test]
fn ordinary_serve_allows_rebinding_its_tcp_port_after_stop() -> FixtureResult<()> {
    ordinary_serve_releases_bound_port()
}

fn ordinary_serve_releases_bound_port() -> FixtureResult<()> {
    let port = ordinary_serve_bound_port()?;
    assert!(port > 0);
    let _listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    Ok(())
}

fn ordinary_serve_bound_port() -> FixtureResult<u16> {
    with_local_fixture(|content, data, workers| {
        let deadline = Stage0cParentDeadline::new(Duration::from_secs(60))?;
        let server = RunningFixture::start(
            workers,
            "ordinary serve",
            local_config(content, data, Some(0))?,
            ServerOpeners::new(),
            ServerRunControl::default(),
            deadline,
        )?;
        let port = server.address.port();
        let outcome = server.finish(deadline)?;
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        Ok(port)
    })
}

#[test]
fn accepted_relative_alias_target_outage_serves_healthy_root_without_pending_approval()
-> FixtureResult<()> {
    accepted_alias_target_outage(false)
}

#[test]
fn accepted_absolute_alias_target_outage_serves_healthy_root_without_pending_approval()
-> FixtureResult<()> {
    accepted_alias_target_outage(true)
}

const HEALTHY_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run/healthy.md"
));
const AFFECTED_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run/affected.md"
));
const ALIAS_CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run/alias.toml"
));

fn fixture_config_env(content: &Path, data: &Path) -> IndexMap<String, String> {
    IndexMap::from([
        ("CONTENT_DIR".to_owned(), content.display().to_string()),
        ("DATA_DIR".to_owned(), data.display().to_string()),
    ])
}

type BindingRow = (String, String, String, i64);

fn binding_rows(db: &Path) -> FixtureResult<Vec<BindingRow>> {
    let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut query = connection
        .prepare("SELECT root,path,hex(id),materialized FROM id_map ORDER BY root,path")?;
    let rows = query.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn bound_root_names(rows: &[BindingRow]) -> BTreeSet<&str> {
    rows.iter().map(|row| row.0.as_str()).collect()
}

fn file_key(path: &Path) -> io::Result<(u64, u64)> {
    // Following the alias here would snapshot the mounted directory instead of the link.
    let metadata = fs::symlink_metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

fn accepted_alias_target_outage(absolute_target: bool) -> FixtureResult<()> {
    with_local_fixture(|content, data, workers| {
        let base = content.join("..").canonicalize()?;
        let mount = base.join("mount");
        let target = mount.join("extra");
        fs::create_dir(&mount)?;
        fs::create_dir(&target)?;
        let alias = base.join("accepted-alias");
        let link_target = if absolute_target {
            target.clone()
        } else {
            PathBuf::from("mount/extra")
        };
        symlink(&link_target, &alias)?;
        write_fixture(&content.join("readme.md"), HEALTHY_PAGE.as_bytes())?;
        write_fixture(&target.join("note.md"), AFFECTED_PAGE.as_bytes())?;

        let operator = data.join("plainbase.toml");
        let roots = data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
        write_fixture(&operator, ALIAS_CONFIG.as_bytes())?;
        ManagedRootsFile::write_atomically(
            &roots,
            ManagedRootsFile::serialize(&[Root::new(
                RootName::require("extra")?,
                RootBackend::Local {
                    path: alias.clone(),
                },
                true,
                HistoryMode::Off,
            )])?
            .as_bytes(),
            &RealFileAtomics,
        )?;
        let env = fixture_config_env(content, data);
        let serve = |affected_status| -> FixtureResult<()> {
            let config = ConfigLoader::from_env_and_file(&env, &base, &base)?;
            let deadline = Stage0cParentDeadline::new(IN_PROCESS_RUN_DEADLINE)?;
            let server = RunningFixture::start(
                workers,
                "ordinary serve with an accepted alias",
                config,
                ServerOpeners::new(),
                ServerRunControl::default(),
                deadline,
            )?;
            let token = server.mint_agent("accepted-alias", AgentMode::ReadOnly)?;
            for (id, status, text) in [
                ("019a0000-0000-7000-8000-000000000001", 200, "Healthy"),
                (
                    "019a0000-0000-7000-8000-000000000002",
                    affected_status,
                    if affected_status == 503 {
                        "root_unavailable"
                    } else {
                        "Affected"
                    },
                ),
            ] {
                let request = page_request("GET", id, &token.plaintext).body(Body::empty())?;
                let response = wire_request(
                    server.address,
                    request,
                    Stage0cParentDeadline::new(deadline.remaining(Duration::from_secs(5)))?,
                )?;
                assert_eq!(response.status.as_u16(), status, "{}", response.body);
                assert!(response.body.contains(text), "{}", response.body);
            }
            let outcome = server.finish(deadline)?;
            assert_eq!(
                exit_code(&outcome),
                0,
                "affected={affected_status}; {outcome:?}"
            );
            Ok(())
        };

        // Snapshot real bindings after serving with the mount present so the outage cannot look like deletion.
        serve(200)?;
        let control_file_key = |path: &Path| -> io::Result<_> {
            let metadata = fs::symlink_metadata(path)?;
            if !metadata.is_file() {
                return Err(io::Error::other("unsafe control file"));
            }
            if metadata.nlink() != 1 {
                return Err(io::Error::other("unsafe control file links"));
            }
            Ok((metadata.dev(), metadata.ino()))
        };
        let retained = [&operator, &roots]
            .into_iter()
            .map(|path| Ok::<_, io::Error>((path, fs::read(path)?, control_file_key(path)?)))
            .collect::<Result<Vec<_>, _>>()?;
        let alias_identity = file_key(&alias)?;
        let db = data.join("plainbase.db");
        let bindings = binding_rows(&db)?;
        assert_eq!(
            bound_root_names(&bindings),
            BTreeSet::from(["docs", "extra"])
        );
        fs::remove_dir_all(&mount)?;
        assert_eq!(fs::read_link(&alias)?, link_target);
        assert_eq!(file_key(&alias)?, alias_identity);

        serve(503)?;
        for (path, bytes, identity) in retained {
            assert_eq!(fs::read(path)?, bytes, "{}", path.display());
            assert_eq!(control_file_key(path)?, identity, "{}", path.display());
        }
        assert_eq!(binding_rows(&db)?, bindings);
        assert!(!mount.try_exists()?);
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn a_permitted_partially_detached_populated_approval_reaches_real_readiness_and_retains_dormant_bindings()
-> FixtureResult<()> {
    const RETAINED_PAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/retained.md"
    ));
    const CONFIG: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/detached.toml"
    ));
    const BINDINGS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/detached_bindings.sql"
    ));

    with_local_fixture(|content, data, workers| {
        write_fixture(&content.join("retained.md"), RETAINED_PAGE.as_bytes())?;
        write_fixture(&data.join("plainbase.toml"), CONFIG.as_bytes())?;
        let db = data.join("plainbase.db");
        DatabaseFactory::create_driver(&db)?.close()?;
        Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_WRITE)?
            .execute_batch(BINDINGS)?;
        let config =
            ConfigLoader::from_env_and_file(&fixture_config_env(content, data), data, data)?;
        let messages = LogCapture::new(None, Some("::application"));
        let dispatch = Dispatch::new(messages.clone());
        let deadline = Stage0cParentDeadline::new(IN_PROCESS_RUN_DEADLINE)?;
        let (port, outcome) = tracing::dispatcher::with_default(&dispatch, || {
            let server = RunningFixture::start(
                workers,
                "ordinary serve with dormant bindings",
                config,
                ServerOpeners::new(),
                ServerRunControl::default(),
                deadline,
            )?;
            Ok::<_, CommandFixtureError>((server.address.port(), server.finish(deadline)?))
        })?;
        assert!(port > 0);
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        assert!(messages.events().iter().any(|event| {
            event.message.contains("id_map holds page bindings") && event.message.contains("extra")
        }));
        assert_eq!(
            bound_root_names(&binding_rows(&db)?),
            BTreeSet::from(["docs", "extra"])
        );
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn config_warnings_are_emitted_before_a_bind_refusal_and_refusal_cleanup_closes_the_isolated_context()
-> FixtureResult<()> {
    config_warnings_before_bind_refusal(false)
}

#[test]
fn config_warnings_are_emitted_before_a_bind_refusal_and_refusal_cleanup_closes_the_isolated_context_with_explicit_roots()
-> FixtureResult<()> {
    config_warnings_before_bind_refusal(true)
}

fn config_warnings_before_bind_refusal(explicit: bool) -> FixtureResult<()> {
    const README: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run_ownership/readme.md"
    ));
    const SETTINGS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/warnings.toml"
    ));
    const EXPLICIT_ROOTS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/warnings_explicit_roots.toml"
    ));
    const REFUSAL: &str = concat!(
        "serve: binds 0.0.0.0 with auth.mode=off but no TLS/trusted-proxy and no insecure override. ",
        "Remedies: (1) front with a TLS proxy and set PLAINBASE_TRUSTED_PROXY CIDRs; ",
        "(2) bind loopback (PLAINBASE_HOST=127.0.0.1) behind the proxy; ",
        "(3) set PLAINBASE_INSECURE_HTTP=1 to knowingly serve plaintext."
    );

    with_local_fixture(|content, data, workers| {
        let nested = data.join("content");
        fs::create_dir(&nested)?;
        write_fixture(&nested.join("readme.md"), README.as_bytes())?;
        let zeta = data.join("zeta");
        let alpha = data.join("alpha");
        write_fixture(
            &data.join(PlainbaseConfig::MANAGED_ROOTS_FILE),
            b"[roots]\n",
        )?;
        let mut settings = SETTINGS.to_owned();
        if explicit {
            settings.push_str(
                &EXPLICIT_ROOTS
                    .replace("@ZETA@", &serde_json::to_string(&zeta)?)
                    .replace("@DOCS@", &serde_json::to_string(&nested)?)
                    .replace("@ALPHA@", &serde_json::to_string(&alpha)?),
            );
        }
        write_fixture(&data.join("plainbase.toml"), settings.as_bytes())?;
        let mut env = fixture_config_env(if explicit { content } else { &nested }, data);
        env.insert("PLAINBASE_HOST".to_owned(), "0.0.0.0".to_owned());
        env.insert("PLAINBASE_GIT_ENABLED".to_owned(), "false".to_owned());
        let config = ConfigLoader::from_env_and_file(&env, data, data)?;
        assert_eq!(
            config.roots.origin,
            if explicit {
                RootsOrigin::Explicit
            } else {
                RootsOrigin::Synthesized
            }
        );

        let timeline = Timeline::default();
        let (dispatch, _) = log_timeline(timeline.clone());
        let (outcome, errors, opens) = tracing::dispatcher::with_default(&dispatch, || {
            let timeline = timeline.clone();
            run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
                let opens = Arc::new(AtomicUsize::new(0));
                let defaults = ServerOpeners::new();
                let openers = ServerOpeners {
                    open_driver: Arc::new({
                        let opens = opens.clone();
                        move |path| {
                            opens.fetch_add(1, Ordering::Relaxed);
                            (defaults.open_driver)(path)
                        }
                    }),
                    open_local: Arc::new({
                        let opens = opens.clone();
                        move |inputs| {
                            opens.fetch_add(1, Ordering::Relaxed);
                            (defaults.open_local)(inputs)
                        }
                    }),
                    open_object: Arc::new({
                        let opens = opens.clone();
                        move |config, ignore, dirty, rows| {
                            opens.fetch_add(1, Ordering::Relaxed);
                            (defaults.open_object)(config, ignore, dirty, rows)
                        }
                    }),
                    open_search: Arc::new({
                        let opens = opens.clone();
                        move |path| {
                            opens.fetch_add(1, Ordering::Relaxed);
                            (defaults.open_search)(path)
                        }
                    }),
                    open_discussion_backend: defaults.open_discussion_backend,
                };
                let output = RecordingOutput::new(timeline);
                let outcome = run_server(
                    &config,
                    &output,
                    &with_fake_watches(openers),
                    ServerRunControl::default(),
                );
                Ok((
                    outcome,
                    output.errors.into_inner()?,
                    opens.load(Ordering::Relaxed),
                ))
            })
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        assert_eq!(errors, [REFUSAL]);
        assert_eq!(opens, 0);
        let (expected, warning_count) = if explicit {
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/server_run/warnings_explicit.txt"
                )),
                10,
            )
        } else {
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/server_run/warnings_synthesized.txt"
                )),
                2,
            )
        };
        let expected = expected
            .replace("@REAL_DATA@", &data.canonicalize()?.to_string_lossy())
            .replace("@DATA@", &data.to_string_lossy());
        let mut expected: Vec<_> = expected.lines().collect();
        assert_eq!(expected.len(), warning_count);
        let refusal_entry = format!("error:{REFUSAL}");
        expected.push(&refusal_entry);
        let timeline = lock(&timeline);
        let actual: Vec<_> = timeline
            .iter()
            .map(String::as_str)
            .filter(|entry| entry.starts_with("warn:") || entry.starts_with("error:"))
            .collect();
        assert_eq!(actual, expected);
        Ok(())
    })
}

#[test]
fn a_rejected_theme_warns_once_before_the_bind_refusal_without_echoing_its_value()
-> FixtureResult<()> {
    const SETTINGS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/rejected_theme.toml"
    ));
    const WARNING: &str = concat!(
        "warn:theme.light is not a DATA_DIR theme name: optionally themes/, then 1 to 64 ASCII letters, ",
        "digits, '_' or '-' starting with a letter or digit, then .css, .yaml or .yml; serving the bundled light theme"
    );

    with_local_fixture(|content, data, workers| {
        write_fixture(&data.join("plainbase.toml"), SETTINGS.as_bytes())?;
        let mut env = fixture_config_env(content, data);
        env.insert("PLAINBASE_HOST".to_owned(), "0.0.0.0".to_owned());
        env.insert("PLAINBASE_GIT_ENABLED".to_owned(), "false".to_owned());
        let config = ConfigLoader::from_env_and_file(&env, data, data)?;
        let timeline = Timeline::default();
        let (dispatch, _) = log_timeline(Arc::clone(&timeline));
        let output = RecordingOutput::new(Arc::clone(&timeline));
        let outcome = tracing::dispatcher::with_default(&dispatch, || {
            run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
                Ok(run_server(
                    &config,
                    &output,
                    &with_fake_watches(ServerOpeners::new()),
                    ServerRunControl::default(),
                ))
            })
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        let timeline = lock(&timeline);
        assert_eq!(timeline.iter().filter(|entry| *entry == WARNING).count(), 1);
        let warning = timeline.iter().position(|entry| entry == WARNING);
        let refusal = timeline
            .iter()
            .position(|entry| entry.starts_with("error:serve: binds 0.0.0.0"));
        assert!(
            warning
                .zip(refusal)
                .is_some_and(|(warning, refusal)| warning < refusal)
        );
        assert!(timeline.iter().all(|entry| !entry.contains("zz-sentinel")));
        Ok(())
    })
}

#[test]
fn a_local_run_returns_naturally_observes_the_real_hook_thread_and_closes_each_resource_once()
-> FixtureResult<()> {
    const DEADLINE: Duration = Duration::from_secs(10);

    with_local_fixture(|content, data, workers| {
        let boot_holder = Arc::new(AtomicPtr::default());
        let same_holder = Arc::new(AtomicBool::new(false));
        let watcher_roots = Arc::new(Mutex::new(Vec::new()));
        let armed = Arc::new(OnceLock::new());
        let driver_closes = Arc::new(AtomicUsize::new(0));
        let search_closes = Arc::new(AtomicUsize::new(0));
        let create_http = ServerRunControl::default().create_http_server;
        let control = ServerRunControl {
            start_server: Box::new(|_, _| Ok(())),
            arm: Some(Box::new({
                let armed = Arc::clone(&armed);
                move |latch| {
                    let _ = armed.set(latch);
                }
            })),
            on_boot_availability: Box::new({
                let boot_holder = Arc::clone(&boot_holder);
                move |holder| {
                    boot_holder.store(std::ptr::from_ref(holder).cast_mut(), Ordering::Relaxed)
                }
            }),
            create_http_server: Box::new({
                let same_holder = Arc::clone(&same_holder);
                move |config, state, frontend, failures, latch, http| {
                    // The boot owner still holds its Arc when it hands the route state to HTTP.
                    let same = std::ptr::eq(
                        boot_holder.load(Ordering::Relaxed).cast_const(),
                        Arc::as_ptr(&state.inputs().availability),
                    );
                    same_holder.store(same, Ordering::Relaxed);
                    create_http(config, state, frontend, failures, latch, http)
                }
            }),
            on_watcher_registration: Box::new({
                let watcher_roots = Arc::clone(&watcher_roots);
                move |root| lock(&watcher_roots).push(root.clone())
            }),
            close_driver: Box::new({
                let data = data.to_owned();
                let driver_closes = Arc::clone(&driver_closes);
                move |driver| {
                    require_lock_held(&data).map_err(store_error)?;
                    driver.close()?;
                    driver_closes.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }
            }),
            close_search: Box::new({
                let data = data.to_owned();
                let search_closes = Arc::clone(&search_closes);
                move |search| {
                    require_lock_held(&data).map_err(store_error)?;
                    search.close()?;
                    search_closes.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }
            }),
            ..ServerRunControl::default()
        };
        let port = free_port()?;
        let capture = LogCapture::new(None, None);
        let dispatch = Dispatch::new(capture.clone());
        let started = Instant::now();
        let config = local_config(content, data, Some(port))?;
        let outcome = tracing::dispatcher::with_default(&dispatch, || {
            run_server_bounded(workers, DEADLINE, move |_| {
                Ok(run_server(
                    &config,
                    &RecordingOutput::default(),
                    &with_fake_watches(ServerOpeners::new()),
                    control,
                ))
            })
        })?;
        let elapsed = started.elapsed();

        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        assert!(same_holder.load(Ordering::Relaxed));
        assert_eq!(*lock(&watcher_roots), [RootName::PRIMARY]);
        assert!(armed.get().is_some());
        assert_eq!(driver_closes.load(Ordering::Relaxed), 1);
        assert_eq!(search_closes.load(Ordering::Relaxed), 1);
        assert!(!is_port_bound(port)?);
        assert!(
            elapsed.as_millis() <= DEADLINE.as_millis(),
            "return took {elapsed:?}"
        );
        assert!(capture.events().iter().all(|event| {
            !(event.message.starts_with("closing ")
                && (event.message.contains(" failed:")
                    || event.message.contains(" failed; continuing cleanup:")))
        }));
        require_lock_available(data)?;
        Ok(())
    })
}

const BODY_CAP: usize = 128;
const FAR_BODY_SIZE: usize = 4 * 1024 * 1024;
const FAR_CHUNK_SIZE: usize = 64 * 1024;

#[test]
fn over_cap_held_chunked_put_returns_prompt_413_then_drains_before_next_request_without_mutation()
-> FixtureResult<()> {
    over_cap_put("0199aaaa-bbbb-7ccc-8ddd-0000000000a3", true, false)
}

#[test]
fn far_over_cap_put_framings_return_prompt_413_then_drain_a_multi_mib_remainder_before_the_next_request()
-> FixtureResult<()> {
    for framing in OVER_CAP_BODY_FRAMINGS {
        over_cap_put(
            "0199aaaa-bbbb-7ccc-8ddd-0000000000a4",
            framing == "chunked",
            true,
        )?;
    }
    Ok(())
}

fn over_cap_put(page_id: &str, chunked: bool, far: bool) -> FixtureResult<()> {
    const PAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/cap_page.md"
    ));

    with_local_fixture(|content, data, workers| {
        let original = PAGE.replace("@PAGE_ID@", page_id);
        let path = content.join("cap.md");
        write_fixture(&path, original.as_bytes())?;
        let mut config = local_config(content, data, Some(0))?;
        config.max_write_body_bytes = BODY_CAP as i64;
        let writes = Arc::new(AtomicUsize::new(0));
        let mut control = ServerRunControl::default();
        observe_saves(
            &mut control,
            Arc::new({
                let writes = writes.clone();
                move |delegate: &dyn MutatingFacade, principal: &Principal, request: SaveRequest| {
                    writes.fetch_add(1, Ordering::SeqCst);
                    delegate.save(principal, request)
                }
            }),
        );
        let deadline = Stage0cParentDeadline::new(if far {
            Duration::from_secs(60)
        } else {
            support::child::IN_PROCESS_RUN_DEADLINE
        })?;
        let run = RunningFixture::start(
            workers,
            "plainbase-over-cap-production-run",
            config,
            ServerOpeners::new(),
            control,
            deadline,
        )?;
        let token = run.mint_agent("cap-control", AgentMode::Commit)?;
        let hash = CitationFactory.content_hash(original.as_bytes());
        let framing = if chunked {
            "Transfer-Encoding: chunked".to_owned()
        } else {
            format!("Content-Length: {FAR_BODY_SIZE}")
        };
        let mut socket = open_raw_http_socket(run.address.port())?;
        write!(
            socket.get_mut(),
            "PUT /api/v1/pages/{page_id} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\n\
             If-Match: \"{hash}\"\r\nContent-Type: text/markdown\r\n{framing}\r\nConnection: keep-alive\r\n\r\n",
            token.plaintext
        )?;
        let chunk_size = if far { FAR_CHUNK_SIZE } else { 256 };
        let chunk = vec![b'x'; chunk_size];
        let chunk_header = format!("{chunk_size:x}\r\n");
        if chunked {
            socket.get_mut().write_all(chunk_header.as_bytes())?;
        }
        // The client waits for the whole refusal before sending the rest of the body.
        socket.get_mut().write_all(&chunk[..BODY_CAP + 1])?;
        socket.get_mut().flush()?;
        let response = read_raw_http_response(&mut socket)?;
        assert_eq!(response.status_code, 413);
        assert!(
            response.body.contains("body_too_large"),
            "{}",
            response.body
        );
        assert!(
            response.body.contains("\"max_bytes\":128"),
            "{}",
            response.body
        );
        assert_eq!(fs::read_to_string(&path)?, original);
        assert_eq!(writes.load(Ordering::SeqCst), 0);

        if far {
            let mut output = socket.get_ref().try_clone()?;
            let writer = workers.start("plainbase-over-cap-remainder", move || {
                output.set_write_timeout(Some(Duration::from_secs(20)))?;
                output.write_all(&chunk[BODY_CAP + 1..])?;
                if chunked {
                    output.write_all(b"\r\n")?;
                }
                for _ in 1..FAR_BODY_SIZE / chunk_size {
                    if chunked {
                        output.write_all(chunk_header.as_bytes())?;
                    }
                    output.write_all(&chunk)?;
                    if chunked {
                        output.write_all(b"\r\n")?;
                    }
                }
                if chunked {
                    output.write_all(b"0\r\n\r\n")?;
                }
                output.flush()
            })?;
            if !deadline.join(&writer, Duration::from_secs(20)) {
                let _ = socket.get_ref().shutdown(std::net::Shutdown::Both);
                let cleanup = join_worker(
                    writer,
                    Stage0cParentDeadline::new(Duration::from_secs(5))?,
                    "remainder writer after socket close",
                );
                let detail = cleanup.err().map_or_else(
                    || "remainder not drained by the engine".to_owned(),
                    |error| format!("remainder not drained by the engine\ncleanup: {error}"),
                );
                return Err(io::Error::new(io::ErrorKind::TimedOut, detail).into());
            }
            join_worker(writer, deadline, "remainder writer")?.expect("remainder write failed");
        } else {
            socket.get_mut().write_all(&chunk[BODY_CAP + 1..])?;
            socket.get_mut().write_all(b"\r\n0\r\n\r\n")?;
            socket.get_mut().flush()?;
        }

        assert_eq!(raw_http_get(&mut socket)?.status_code, 200);
        assert_eq!(fs::read_to_string(&path)?, original);
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        drop(socket);
        let outcome = run.finish(deadline)?;
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        require_lock_available(data)?;
        Ok(())
    })
}

#[derive(Debug)]
struct CloseReceipts<T> {
    driver: Mutex<Vec<T>>,
    search: Mutex<Vec<T>>,
    driver_returned: AtomicUsize,
    search_returned: AtomicUsize,
}

impl<T> Default for CloseReceipts<T> {
    fn default() -> Self {
        Self {
            driver: Mutex::default(),
            search: Mutex::default(),
            driver_returned: AtomicUsize::default(),
            search_returned: AtomicUsize::default(),
        }
    }
}

impl<T> CloseReceipts<T> {
    fn assert_no_entry(&self) {
        assert!(lock(&self.driver).is_empty(), "app database close entered");
        assert!(
            lock(&self.search).is_empty(),
            "search database close entered"
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PutCloseReceipt {
    admitted: usize,
    save_returned: bool,
    durable_bytes: bool,
}

const H1_STOP_FAILURE: &str = "H1 same-stop sentinel";
const H1_PAGE_ID: &str = "0199aaaa-bbbb-7ccc-8ddd-0000000000a1";
const H1_ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run/h1_original.md"
));
const H1_UPDATED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run/h1_updated.md"
));

#[derive(Debug)]
struct HeldRestPutFixture {
    run: RunningFixture,
    path: PathBuf,
    deadline: Stage0cParentDeadline,
    save_entered: mpsc::Receiver<()>,
    release_save: mpsc::Sender<()>,
    body_entered: mpsc::Receiver<()>,
    stop_gap_entered: mpsc::Receiver<()>,
    release_stop_gap: mpsc::Sender<()>,
    receipts: Arc<CloseReceipts<PutCloseReceipt>>,
}

impl HeldRestPutFixture {
    fn start(content: &Path, data: &Path, workers: &FixtureWorkers) -> FixtureResult<Self> {
        let path = content.join("docs/held.md");
        fs::create_dir(content.join("docs"))?;
        write_fixture(&path, H1_ORIGINAL.as_bytes())?;

        let deadline = Stage0cParentDeadline::new(H1_PARENT_CEILING)?;
        let (saved, save_entered) = mpsc::channel();
        let (release_save, save_release) = mpsc::channel();
        let (body_entry, body_entered) = mpsc::channel();
        let (stop_gap, stop_gap_entered) = mpsc::channel();
        let (release_stop_gap, stop_gap_release) = mpsc::channel();
        let receipts: Arc<CloseReceipts<PutCloseReceipt>> = Arc::default();
        let admission = Arc::new(OnceLock::<Arc<HttpAdmission>>::new());
        let save_returned = Arc::new(AtomicBool::new(false));
        let mut openers = ServerOpeners::new();
        openers.open_driver = Arc::new({
            let open = openers.open_driver.clone();
            let admission = admission.clone();
            let receipts = receipts.clone();
            let save_returned = save_returned.clone();
            let path = path.clone();
            move |database| {
                let mut db = open(database)?;
                let admission = admission.clone();
                let receipts = receipts.clone();
                let save_returned = save_returned.clone();
                let path = path.clone();
                // Sample at the actual close entry so a durable save cannot hide an early close.
                db.set_close_observer_for_test(move || {
                    if let Some(admission) = admission.get() {
                        lock(&receipts.driver).push(put_close_receipt(
                            admission,
                            &save_returned,
                            &path,
                        ));
                    }
                });
                Ok(db)
            }
        });
        let mut control = ServerRunControl {
            on_http_acquired: Box::new({
                let admission = admission.clone();
                move |server| {
                    let _ = admission.set(server.admission().clone());
                }
            }),
            body_entry_observer: Some(Arc::new(move || {
                let _ = body_entry.send(());
            })),
            close_driver: Box::new({
                let receipts = receipts.clone();
                move |db| {
                    let result = db.close();
                    receipts.driver_returned.fetch_add(1, Ordering::SeqCst);
                    result
                }
            }),
            close_search: Box::new({
                let receipts = receipts.clone();
                let path = path.clone();
                let save_returned = save_returned.clone();
                move |db| {
                    if let Some(admission) = admission.get() {
                        lock(&receipts.search).push(put_close_receipt(
                            admission,
                            &save_returned,
                            &path,
                        ));
                    }
                    let result = db.close();
                    receipts.search_returned.fetch_add(1, Ordering::SeqCst);
                    result
                }
            }),
            ..ServerRunControl::default()
        };
        let stop_gap_release = Mutex::new(stop_gap_release);
        control.http.before_engine_stop = Some(Arc::new(move || {
            stop_gap.send(())?;
            lock(&stop_gap_release).recv_timeout(remaining_millis(&deadline)?)?;
            Err(io::Error::other(H1_STOP_FAILURE).into())
        }));
        let save_release = Mutex::new(save_release);
        observe_saves(
            &mut control,
            Arc::new(
                move |delegate: &dyn MutatingFacade,
                      principal: &Principal,
                      request: SaveRequest| {
                    let result = delegate.save(principal, request);
                    saved
                        .send(())
                        .map_err(|error| ServiceError::Internal(error.into()))?;
                    // The blocking hop still owns the PUT ticket after the durable write returns.
                    let released = lock(&save_release).recv_timeout(
                        remaining_millis(&deadline)
                            .map_err(|error| ServiceError::Internal(error.into()))?,
                    );
                    save_returned.store(true, Ordering::SeqCst);
                    released.map_err(|error| ServiceError::Internal(error.into()))?;
                    result
                },
            ),
        );

        let mut config = local_config(content, data, None)?;
        config.auth.mode = AuthMode::Builtin;
        config.auth.agent_direct_commit_globs = vec!["docs/**".to_owned()];
        let run = RunningFixture::start(
            workers,
            "plainbase-h1-production-run",
            config,
            openers,
            control,
            deadline,
        )?;
        // Keep the fixture directory if a request outlives its client or the serving owner.
        workers.register_survivor("H1 admitted HTTP calls", {
            let admission = run.admission.clone();
            move || Ok(admission.admitted_count() != 0)
        });
        Ok(Self {
            run,
            path,
            deadline,
            save_entered,
            release_save,
            body_entered,
            stop_gap_entered,
            release_stop_gap,
            receipts,
        })
    }
}

mod rust_only {
    use super::*;

    #[test]
    fn rest_put_fixture_starts_and_observes_database_closes_on_stop() -> FixtureResult<()> {
        with_local_fixture(|content, data, workers| {
            let mut fixture = HeldRestPutFixture::start(content, data, workers)?;
            fixture.run.request_stop();
            fixture
                .stop_gap_entered
                .recv_timeout(remaining_millis(&fixture.deadline)?)?;
            fixture.receipts.assert_no_entry();
            fixture.release_stop_gap.send(())?;
            let outcome = fixture.run.finish(fixture.deadline)?;
            let expected = PutCloseReceipt {
                admitted: 0,
                save_returned: false,
                durable_bytes: false,
            };
            assert_eq!(*lock(&fixture.receipts.driver), [expected]);
            assert_eq!(*lock(&fixture.receipts.search), [expected]);
            assert_eq!(fixture.receipts.driver_returned.load(Ordering::SeqCst), 1);
            assert_eq!(fixture.receipts.search_returned.load(Ordering::SeqCst), 1);
            assert_eq!(
                outcome.report.failures(),
                [(
                    plainbase_lifecycle::CleanupDomain::Resource,
                    H1_STOP_FAILURE.to_owned()
                )]
            );
            require_lock_available(data)?;
            Ok(())
        })
    }

    #[test]
    fn mcp_proposal_fixture_starts_and_observes_database_closes_on_stop() -> FixtureResult<()> {
        with_local_fixture(|content, data, workers| {
            let fixture = HeldMcpProposalFixture::start(content, data, workers)?;
            let outcome = fixture.run.finish(fixture.deadline)?;
            assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
            for closer in [&fixture.search_close, &fixture.driver_close] {
                let receipt = closer.receipt()?;
                assert_eq!(receipt.admitted, 0);
                assert!(receipt.row?.is_none());
                assert!(closer.returned.load(Ordering::SeqCst));
            }
            require_lock_available(data)?;
            Ok(())
        })
    }
}

#[test]
fn real_rest_put_remains_admitted_through_engine_stop_and_final_call_completion_chunked()
-> FixtureResult<()> {
    for chunked in H1_CHUNKED_CASES {
        held_rest_put(chunked)?;
    }
    Ok(())
}

fn held_rest_put(chunked: bool) -> FixtureResult<()> {
    with_local_fixture(|content, data, workers| {
        let HeldRestPutFixture {
            mut run,
            path,
            deadline,
            save_entered,
            release_save,
            body_entered,
            stop_gap_entered,
            release_stop_gap,
            receipts,
        } = HeldRestPutFixture::start(content, data, workers)?;
        let id = H1_PAGE_ID;
        let token = run.mint_agent("h1", AgentMode::Commit)?.plaintext;
        let get = wire_request(
            run.address,
            page_request("GET", id, &token).body(Body::empty())?,
            deadline,
        )?;
        assert_eq!(get.status.as_u16(), 200);
        let etag = get
            .headers
            .get(header::ETAG)
            .ok_or_else(|| invalid_data("missing ETag"))?
            .to_str()?;

        let mut established = open_raw_http_socket(run.address.port())?;
        assert_eq!(raw_http_get(&mut established)?.status_code, 200);
        let mut incomplete = open_raw_http_socket(run.address.port())?;
        write_incomplete_put(&mut incomplete, id, &token, etag, chunked)?;
        body_entered.recv_timeout(remaining_millis(&deadline)?)?;
        // Abort the socket while the handler is still waiting for the advertised request body.
        let incomplete = tokio::net::TcpSocket::from_std_stream(incomplete.into_inner());
        incomplete.set_zero_linger()?;
        drop(incomplete);
        wait_for(deadline, H1_POLL, "incomplete PUT admission", || {
            run.admission.admitted_count() == 0
        })?;
        assert!(matches!(
            save_entered.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        assert_eq!(fs::read(&path)?, H1_ORIGINAL.as_bytes());

        let request = page_request("PUT", id, &token)
            .header(header::IF_MATCH, etag)
            .header(header::CONTENT_TYPE, "text/markdown")
            .body(Body::from(H1_UPDATED))?;
        let address = run.address;
        // Dropping the sender on unwind closes a pending client without interrupting the save hop.
        let (_put_lifetime, put_closed) = tokio::sync::oneshot::channel::<()>();
        let put = workers.start("plainbase-h1-put", move || {
            wire_request_until(address, request, deadline, async {
                let _ = put_closed.await;
            })
        })?;
        save_entered.recv_timeout(remaining_millis(&deadline)?)?;
        body_entered.recv_timeout(remaining_millis(&deadline)?)?;
        assert_eq!(run.admission.admitted_count(), 1);
        assert!(run.admission.is_accepting());
        assert!(data_dir_lock_held(data)?);
        assert!(data.join("plainbase.db").exists());
        receipts.assert_no_entry();

        run.request_stop();
        stop_gap_entered.recv_timeout(remaining_millis(&deadline)?)?;
        assert!(!run.admission.is_accepting());
        assert!(!run.runner.is_finished());
        assert!(data_dir_lock_held(data)?);
        receipts.assert_no_entry();
        let closed = raw_http_get(&mut established)?;
        assert_eq!(closed.status_code, 503);
        assert_eq!(
            closed
                .headers
                .get("connection")
                .map(|value| value.to_ascii_lowercase())
                .as_deref(),
            Some("close")
        );
        assert!(
            closed
                .headers
                .get("content-type")
                .is_some_and(|value| value.starts_with("application/json"))
        );
        assert_eq!(
            closed.body,
            r#"{"error":{"code":"server_shutting_down","message":"Server is shutting down"}}"#
        );
        let mut discussion = open_raw_http_socket(run.address.port())?;
        let rejected = raw_http_discussion_post(&mut discussion, id, &token)?;
        assert_eq!(rejected.status_code, 503);
        assert_eq!(rejected.body, closed.body);
        assert!(matches!(
            body_entered.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        assert!(!content.join(".plainbase/discussions").exists());
        drop((established, discussion));

        release_stop_gap.send(())?;
        let hold = Stage0cParentDeadline::new(H1_WARNING_OVERRUN)?;
        while !hold.remaining(Duration::MAX).is_zero() {
            assert!(data_dir_lock_held(data)?);
            assert!(data.join("plainbase.db").exists());
            receipts.assert_no_entry();
            deadline.check("H1 shutdown overrun")?;
            thread::sleep(hold.remaining(H1_POLL));
        }
        assert_eq!(run.admission.admitted_count(), 1);
        release_save.send(())?;
        if let Ok(response) = join_worker(put, deadline, "H1 PUT client")? {
            assert_eq!(response.status.as_u16(), 200, "{}", response.body);
        }
        wait_for(deadline, H1_POLL, "held PUT admission", || {
            run.admission.admitted_count() == 0
        })?;
        let outcome = run.finish(deadline)?;
        let (_, primary) = outcome
            .primary
            .as_ref()
            .ok_or_else(|| invalid_data("missing H1 stop failure"))?;
        assert_eq!(primary.render(), H1_STOP_FAILURE);
        assert_eq!(
            outcome.report.failures(),
            [(CleanupDomain::Resource, H1_STOP_FAILURE.to_owned())],
        );
        let receipt = PutCloseReceipt {
            admitted: 0,
            save_returned: true,
            durable_bytes: true,
        };
        assert_eq!(*lock(&receipts.driver), [receipt]);
        assert_eq!(*lock(&receipts.search), [receipt]);
        assert_eq!(receipts.driver_returned.load(Ordering::SeqCst), 1);
        assert_eq!(receipts.search_returned.load(Ordering::SeqCst), 1);
        assert_eq!(fs::read(&path)?, H1_UPDATED.as_bytes());
        require_lock_available(data)?;
        Ok(())
    })
}

fn put_close_receipt(
    admission: &HttpAdmission,
    save_returned: &AtomicBool,
    path: &Path,
) -> PutCloseReceipt {
    PutCloseReceipt {
        admitted: admission.admitted_count(),
        save_returned: save_returned.load(Ordering::SeqCst),
        durable_bytes: fs::read(path).is_ok_and(|bytes| bytes == H1_UPDATED.as_bytes()),
    }
}

#[derive(Debug)]
struct ProposalCloseReceipt {
    admitted: usize,
    row: Result<Option<ProposalRow>, StoreError>,
}

#[derive(Debug, Default)]
struct ProposalCloseObserver {
    entered: AtomicBool,
    returned: AtomicBool,
    receipt: Mutex<Option<ProposalCloseReceipt>>,
}

impl ProposalCloseObserver {
    fn observe(
        &self,
        receipt: impl FnOnce() -> Option<ProposalCloseReceipt>,
        close: impl FnOnce() -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.entered.store(true, Ordering::SeqCst);
        *lock(&self.receipt) = receipt();
        let result = catch_unwind(AssertUnwindSafe(close));
        self.returned.store(true, Ordering::SeqCst);
        match result {
            Ok(result) => result,
            Err(panic) => resume_unwind(panic),
        }
    }

    fn receipt(&self) -> io::Result<ProposalCloseReceipt> {
        lock(&self.receipt)
            .take()
            .ok_or_else(|| invalid_data("H2 database close did not record a receipt"))
    }
}

fn mcp_request(token: &str, message: &Value) -> Result<Request<Body>, http::Error> {
    Request::post(MCP_PATH)
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONNECTION, "close")
        .body(Body::from(message.to_string()))
}

const H2_PAGE_ID: &str = "0199aaaa-bbbb-7ccc-8ddd-0000000000b2";
const H2_ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run/h2_original.md"
));
const H2_PROPOSED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run/h2_proposed.md"
));

#[derive(Debug)]
struct HeldMcpProposalFixture {
    run: RunningFixture,
    path: PathBuf,
    target: TreePath,
    deadline: Stage0cParentDeadline,
    proposal_entered: mpsc::Receiver<(Principal, ProposeCommand)>,
    release_proposal: mpsc::Sender<()>,
    proposal_returned: mpsc::Receiver<()>,
    created: Arc<OnceLock<ProposalId>>,
    database: Arc<OnceLock<Arc<AppDb>>>,
    primary_root: Arc<OnceLock<RootName>>,
    builds: Arc<AtomicUsize>,
    driver_close: Arc<ProposalCloseObserver>,
    search_close: Arc<ProposalCloseObserver>,
}

impl HeldMcpProposalFixture {
    fn start(content: &Path, data: &Path, workers: &FixtureWorkers) -> FixtureResult<Self> {
        let target = TreePath::require("docs/h2.md")?;
        let path = content.join(target.value());
        fs::create_dir(content.join("docs"))?;
        write_fixture(&path, H2_ORIGINAL.as_bytes())?;

        let deadline = Stage0cParentDeadline::new(H2_PARENT_CEILING)?;
        let (proposing, proposal_entered) = mpsc::channel();
        let (release_proposal, proposal_release) = mpsc::channel();
        let (proposed_done, proposal_returned) = mpsc::channel();
        let created = Arc::new(OnceLock::new());
        let driver_close: Arc<ProposalCloseObserver> = Arc::default();
        let search_close: Arc<ProposalCloseObserver> = Arc::default();
        let database = Arc::new(OnceLock::<Arc<AppDb>>::new());
        let admission = Arc::new(OnceLock::<Arc<HttpAdmission>>::new());
        let primary_root = Arc::new(OnceLock::new());
        let builds = Arc::new(AtomicUsize::new(0));
        let search_acquired = Arc::new(AtomicBool::new(false));
        let mut openers = ServerOpeners::new();
        openers.open_search = Arc::new({
            let open = openers.open_search.clone();
            let search_acquired = search_acquired.clone();
            move |path| {
                let search = open(path)?;
                search_acquired.store(true, Ordering::SeqCst);
                Ok(search)
            }
        });
        let close_receipt = {
            let admission = admission.clone();
            let created = created.clone();
            let database = database.clone();
            move || {
                // Read before the closer runs so an early driver close cannot masquerade as durability.
                let admitted = admission.get()?.admitted_count();
                let row = database
                    .get()
                    .ok_or_else(|| StoreError::new("H2 serving database was not acquired"))
                    .and_then(|db| {
                        let repository = SqliteProposalRepository::new(db.clone());
                        match created.get() {
                            Some(&id) => repository.find_by_id(id),
                            None => repository.all().map(|_| None),
                        }
                    });
                Some(ProposalCloseReceipt { admitted, row })
            }
        };
        let create_http = ServerRunControl::default().create_http_server;
        let mut control = ServerRunControl {
            on_app_database_acquired: Some(Box::new({
                let database = database.clone();
                move |db| {
                    let _ = database.set(db.clone());
                }
            })),
            on_http_acquired: Box::new({
                let admission = admission.clone();
                move |server| {
                    let _ = admission.set(server.admission().clone());
                }
            }),
            create_http_server: Box::new({
                let primary_root = primary_root.clone();
                move |config, state, frontend, sink, latch, http| {
                    let _ = primary_root.set(state.inputs().primary().clone());
                    create_http(config, state, frontend, sink, latch, http)
                }
            }),
            close_driver: Box::new({
                let driver_close = driver_close.clone();
                let close_receipt = close_receipt.clone();
                move |driver| driver_close.observe(&close_receipt, || driver.close())
            }),
            close_search: Box::new({
                let search_close = search_close.clone();
                move |search| search_close.observe(&close_receipt, || search.close())
            }),
            ..ServerRunControl::default()
        };
        let proposal_release = Mutex::new(proposal_release);
        observe_proposals(
            &mut control,
            builds.clone(),
            Arc::new({
                let created = created.clone();
                move |delegate, principal, command| {
                    let _ = proposing.send((principal.clone(), command.clone()));
                    // Unwinding the client must also release a proposal already admitted by the server.
                    let released = match lock(&proposal_release)
                        .recv_timeout(deadline.remaining(Duration::MAX))
                    {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
                        Err(error) => Err(ServiceError::Internal(error.into())),
                    };
                    let outcome = catch_unwind(AssertUnwindSafe(|| {
                        released.and_then(|()| delegate.propose(principal, command))
                    }));
                    if let Ok(Ok(ProposeOutcome::Created { id, .. })) = &outcome {
                        let _ = created.set(*id);
                    }
                    let _ = proposed_done.send(());
                    match outcome {
                        Ok(outcome) => outcome,
                        Err(panic) => resume_unwind(panic),
                    }
                }
            }),
        );
        let mut config = local_config(content, data, None)?;
        config.auth.mode = AuthMode::Builtin;
        workers.register_survivor("H2 proposal POST", move || {
            Ok(admission.get().is_some_and(|a| a.admitted_count() != 0))
        });
        workers.register_survivor("H2 driver close", {
            let database = database.clone();
            let driver_close = driver_close.clone();
            move || Ok(database.get().is_some() && !driver_close.returned.load(Ordering::SeqCst))
        });
        workers.register_survivor("H2 search close", {
            let search_close = search_close.clone();
            move || {
                Ok(search_acquired.load(Ordering::SeqCst)
                    && !search_close.returned.load(Ordering::SeqCst))
            }
        });
        let run = RunningFixture::start(
            workers,
            "plainbase-h2-production-run",
            config,
            openers,
            control,
            deadline,
        )?;
        Ok(Self {
            run,
            path,
            target,
            deadline,
            proposal_entered,
            release_proposal,
            proposal_returned,
            created,
            database,
            primary_root,
            builds,
            driver_close,
            search_close,
        })
    }
}

#[test]
fn real_mcp_proposal_keeps_the_sse_get_and_post_ordered_through_engine_cancellation()
-> FixtureResult<()> {
    with_local_fixture(|content, data, workers| {
        let HeldMcpProposalFixture {
            mut run,
            path,
            target,
            deadline,
            proposal_entered,
            release_proposal,
            proposal_returned,
            created,
            database,
            primary_root,
            builds,
            driver_close,
            search_close,
        } = HeldMcpProposalFixture::start(content, data, workers)?;
        let id = PageId::require(H2_PAGE_ID)?;
        let original = H2_ORIGINAL;
        let proposed = H2_PROPOSED;
        let db = database
            .get()
            .ok_or_else(|| invalid_data("H2 app database was not acquired"))?;
        let minted = run.mint_agent("h2", AgentMode::Propose)?;
        let base_hash = CitationFactory.content_hash(original.as_bytes());
        let init = mcp_request(
            &minted.plaintext,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "plainbase-h2", "version": "0.0.1"}
                }
            }),
        )?;
        let _ = wire_request(run.address, init, deadline)?.rpc_result(1)?;
        let call = mcp_request(
            &minted.plaintext,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "propose_change",
                    "arguments": {
                        "operation": "edit",
                        "page_id": id.value(),
                        "base_hash": base_hash,
                        "proposed_content": proposed,
                        "rationale": "H2 shutdown proposal"
                    }
                }
            }),
        )?;
        let address = run.address;
        let (_client_lifetime, client_closed) = tokio::sync::oneshot::channel::<()>();
        let client = workers.start("plainbase-h2-proposal-client", move || {
            wire_request_until(address, call, deadline, async {
                let _ = client_closed.await;
            })
        })?;

        let (principal, command) =
            proposal_entered.recv_timeout(deadline.remaining(Duration::MAX))?;
        assert_eq!(
            principal,
            Principal::Agent(Agent {
                token_id: minted.id.clone()
            })
        );
        let ProposeCommand::Edit(edit) = command else {
            return Err(invalid_data("H2 propose_change did not reach the edit delegate").into());
        };
        assert_eq!(edit.page_id, id);
        assert_eq!(edit.base_hash, base_hash);
        assert_eq!(edit.client_target_path, None);
        assert_eq!(edit.root, None);
        assert_eq!(edit.proposed_content, proposed.as_bytes());
        assert_eq!(edit.rationale, "H2 shutdown proposal");
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert!(SqliteProposalRepository::new(db.clone()).all()?.is_empty());
        assert!(data_dir_lock_held(data)?);
        assert_eq!(fs::read(&path)?, original.as_bytes());

        run.request_stop();
        let force_deadline = Stage0cParentDeadline::new(deadline.remaining(H2_ENGINE_CANCEL_WAIT))?;
        wait_for(force_deadline, H2_POLL, "H2 forced admission close", || {
            run.admission.is_forced()
        })?;
        let hold = Stage0cParentDeadline::new(H2_WARNING_OVERRUN)?;
        // The forced connection close must leave the accepted proposal blocking database teardown.
        while !hold.remaining(Duration::MAX).is_zero() {
            assert_eq!(run.admission.admitted_count(), 1, "held proposal retired");
            assert!(data_dir_lock_held(data)?);
            assert!(
                !driver_close.entered.load(Ordering::SeqCst),
                "app database close entered while the proposal was held"
            );
            assert!(
                !search_close.entered.load(Ordering::SeqCst),
                "search database close entered while the proposal was held"
            );
            deadline.check("H2 shutdown overrun")?;
            thread::sleep(hold.remaining(H2_POLL));
        }

        drop(release_proposal);
        proposal_returned.recv_timeout(deadline.remaining(Duration::MAX))?;
        wait_for(deadline, H2_POLL, "H2 proposal POST completion", || {
            run.admission.admitted_count() == 0
        })?;
        // Forced shutdown may close the socket before the tool result reaches the client.
        let _ = join_worker(client, deadline, "H2 proposal worker")?;
        let outcome = run.finish(deadline)?;
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        let driver_receipt = driver_close.receipt()?;
        let search_receipt = search_close.receipt()?;
        assert_eq!(driver_receipt.admitted, 0);
        assert_eq!(search_receipt.admitted, 0);
        assert!(driver_close.returned.load(Ordering::SeqCst));
        assert!(search_close.returned.load(Ordering::SeqCst));
        let row = driver_receipt
            .row?
            .ok_or_else(|| invalid_data("no proposal at driver close"))?;
        let search_row = search_receipt
            .row?
            .ok_or_else(|| invalid_data("no proposal at search close"))?;
        assert_eq!(search_row.id, row.id);
        assert_eq!(search_row.proposed_content, row.proposed_content);
        assert_eq!(Some(&row.id), created.get());
        assert_eq!(row.operation, ProposalOperation::Edit);
        assert_eq!(row.page_id, Some(id));
        assert_eq!(Some(&row.root), primary_root.get());
        assert_eq!(row.base_hash.as_deref(), Some(base_hash.as_str()));
        assert_eq!(row.target_path, target);
        assert_eq!(row.proposed_content, proposed.as_bytes());
        assert_eq!(row.rationale, "H2 shutdown proposal");
        assert_eq!(row.status, ProposalStatus::Pending);
        assert_eq!(row.author_issuer, "agent");
        assert_eq!(row.author_external_id, minted.id);
        assert_eq!(row.author_label, "h2");
        assert_eq!(fs::read(&path)?, original.as_bytes());
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn two_sequential_local_runs_own_distinct_contexts_stores_databases_and_search_instances()
-> FixtureResult<()> {
    if reexecute_current_test("PLAINBASE_TEST_SERVER_RUN_SEQUENTIAL_LOCAL_CHILD")? {
        return Ok(());
    }
    let constructions_before = ServingObjectStore::CONSTRUCTIONS.load(Ordering::Relaxed);
    let local_run = || {
        with_local_fixture(|content, data, workers| {
            let driver = Arc::new(OnceLock::<Arc<AppDb>>::new());
            let search = Arc::new(OnceLock::<Arc<SearchDb>>::new());
            let local = Arc::new(OnceLock::<Arc<LocalContentStore>>::new());
            let lock_facts = Arc::new(Mutex::new(Vec::new()));
            let mut openers = ServerOpeners::new();
            let open_local = openers.open_local;
            openers.open_local = Arc::new({
                let local = local.clone();
                move |inputs| {
                    let store = open_local(inputs)?;
                    let _ = local.set(Arc::clone(&store));
                    Ok(store)
                }
            });
            let mut control = observing_control(data, {
                let lock_facts = lock_facts.clone();
                move |observation| {
                    if let RunObservation::LockHeld { held, .. } = observation {
                        lock(&lock_facts).push(held);
                    }
                }
            });
            control.on_app_database_acquired = Some(Box::new({
                let driver = driver.clone();
                move |database| {
                    let _ = driver.set(Arc::clone(database));
                }
            }));
            control.on_search_database_acquired = Some(Box::new({
                let search = search.clone();
                move |database| {
                    let _ = search.set(Arc::clone(database));
                }
            }));
            let config = local_config(content, data, Some(0))?;
            let outcome = run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
                Ok(run_server(
                    &config,
                    &RecordingOutput::default(),
                    &with_fake_watches(openers),
                    control,
                ))
            })?;

            assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
            assert_eq!(*lock(&lock_facts), [true, true]);
            require_lock_available(data)?;
            let driver = driver
                .get()
                .ok_or_else(|| invalid_data("no app database"))?;
            let search = search
                .get()
                .ok_or_else(|| invalid_data("no search database"))?;
            let local = local.get().ok_or_else(|| invalid_data("no local store"))?;
            Ok((driver.clone(), search.clone(), local.clone()))
        })
    };

    // Keep the first run's allocations alive so the second run cannot reuse their addresses.
    let (first_driver, first_search, first_store) = local_run()?;
    let (second_driver, second_search, second_store) = local_run()?;
    assert!(!Arc::ptr_eq(&first_driver, &second_driver));
    assert!(!Arc::ptr_eq(&first_search, &second_search));
    assert!(!Arc::ptr_eq(&first_store, &second_store));
    assert_eq!(
        ServingObjectStore::CONSTRUCTIONS.load(Ordering::Relaxed),
        constructions_before
    );
    Ok(())
}

#[test]
fn the_observed_cleanup_thread_converges_with_normal_return_and_removes_its_hook()
-> FixtureResult<()> {
    const START_WAIT: Duration = Duration::from_secs(10);
    const RUN_COMPLETION_WAIT: Duration = Duration::from_secs(15);

    with_local_fixture(|content, data, workers| {
        let port = free_port()?;
        let config = local_config(content, data, Some(port))?;
        let (start_entered, started) = mpsc::channel();
        let (allow_return, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let (arm, armed) = mpsc::channel();
        let driver_closes = Arc::new(AtomicUsize::new(0));
        let search_closes = Arc::new(AtomicUsize::new(0));
        let control = ServerRunControl {
            arm: Some(Box::new(move |latch| {
                let _ = arm.send(latch);
            })),
            start_server: Box::new(move |_, _| {
                start_entered.send(())?;
                // Dropping the release sender also unblocks the owner on an early test failure.
                match lock(&released).recv_timeout(START_WAIT) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
                    Err(error) => Err(error.into()),
                }
            }),
            close_driver: Box::new({
                let data = data.to_owned();
                let driver_closes = driver_closes.clone();
                move |driver| {
                    require_lock_held(&data).map_err(store_error)?;
                    driver.close()?;
                    driver_closes.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }
            }),
            close_search: Box::new({
                let data = data.to_owned();
                let search_closes = search_closes.clone();
                move |search| {
                    require_lock_held(&data).map_err(store_error)?;
                    search.close()?;
                    search_closes.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }
            }),
            ..ServerRunControl::default()
        };
        let capture = LogCapture::new(None, None);
        let dispatch = Dispatch::new(capture.clone());
        let runner = tracing::dispatcher::with_default(&dispatch, || {
            workers.start("plainbase-server-runner", move || {
                run_server(
                    &config,
                    &RecordingOutput::default(),
                    &with_fake_watches(ServerOpeners::new()),
                    control,
                )
            })
        })?;
        started
            .recv_timeout(START_WAIT)
            .map_err(|error| io::Error::other(format!("start control was not entered: {error}")))?;
        let latch = armed.try_recv()?;
        assert!(latch.request(StopCause::Signal(TerminationSignal::Terminate.number())));
        drop(allow_return);
        // Only the owner runs teardown. Completion is observed by joining that owner.
        let outcome = join_worker(
            runner,
            Stage0cParentDeadline::new(RUN_COMPLETION_WAIT)?,
            "serving owner",
        )?;

        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        assert_eq!(driver_closes.load(Ordering::Relaxed), 1);
        assert_eq!(search_closes.load(Ordering::Relaxed), 1);
        assert!(!is_port_bound(port)?);
        let messages = capture.events();
        assert!(messages.iter().all(|event| {
            !event.message.contains("failed; continuing cleanup")
                && !(event.message.starts_with("closing ") && event.message.contains(" failed:"))
        }));
        assert!(
            messages
                .iter()
                .any(|event| event.message.starts_with("shutdown complete in "))
        );
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn a_detached_root_refusal_closes_acquired_resources_under_the_lock_and_then_releases_it()
-> FixtureResult<()> {
    const EXPECTED_DIAGNOSTIC: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/detached_root_refusal.txt"
    ));

    with_local_fixture(|content, data, workers| {
        seed_binding(
            &data.join("plainbase.db"),
            RootName::require("ghost")?,
            TreePath::require("lost.md")?,
            PageId::require("01900000-0000-7000-8000-0000000000d1")?,
            true,
        )?;
        let search_opens = Arc::new(AtomicUsize::new(0));
        let object_opens = Arc::new(AtomicUsize::new(0));
        let mut openers = ServerOpeners::new();
        let open_search = openers.open_search;
        openers.open_search = Arc::new({
            let search_opens = search_opens.clone();
            move |path| {
                search_opens.fetch_add(1, Ordering::Relaxed);
                open_search(path)
            }
        });
        let open_object = openers.open_object;
        openers.open_object = Arc::new({
            let object_opens = object_opens.clone();
            move |config, ignore, dirty, rows| {
                object_opens.fetch_add(1, Ordering::Relaxed);
                open_object(config, ignore, dirty, rows)
            }
        });
        let (mut control, closed, _) = observe_run_closes(data);
        control.close_driver = Box::new({
            let data = data.to_owned();
            let closed = closed.clone();
            move |driver| {
                require_lock_held(&data).map_err(store_error)?;
                driver.close()?;
                lock(&closed).push("driver");
                Ok(())
            }
        });
        // The root refusal precedes HTTP startup, so the eventual bind port can be OS-assigned.
        let config = local_config(content, data, Some(0))?;
        let (outcome, output) = run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
            let output = RecordingOutput::default();
            Ok((
                run_server(&config, &output, &with_fake_watches(openers), control),
                output,
            ))
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        assert_eq!(
            lock(&output.errors).as_slice(),
            [EXPECTED_DIAGNOSTIC.trim_end_matches('\n')]
        );
        assert_eq!(*lock(&closed), ["driver"]);
        assert_eq!(search_opens.load(Ordering::Relaxed), 0);
        assert_eq!(object_opens.load(Ordering::Relaxed), 0);
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn object_hydrate_refusal_maps_the_closed_endpoint_to_the_stable_boot_diagnostic()
-> FixtureResult<()> {
    const UNREACHABLE: &str = "object storage endpoint is unreachable";
    const HYDRATE_FAILED: &str = "serve object hydrate or bundle restore failed";

    with_local_fixture(|content, data, workers| {
        let config = object_config_from_env(content, data, free_port()?, None, false)?;
        let (control, closed, close_locks) = observe_run_closes(data);
        let capture = LogCapture::new(Level::ERROR, None);
        let dispatch = Dispatch::new(capture.clone());
        let (outcome, output) = tracing::dispatcher::with_default(&dispatch, || {
            run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
                let output = RecordingOutput::default();
                let outcome = run_server(
                    &config,
                    &output,
                    &with_fake_watches(ServerOpeners::new()),
                    control,
                );
                Ok((outcome, output))
            })
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        let errors = lock(&output.errors);
        let [error] = errors.as_slice() else {
            return Err(
                invalid_data(format!("expected one boot diagnostic, got {errors:?}")).into(),
            );
        };
        assert!(error.contains(UNREACHABLE), "{error}");
        let closed = lock(&closed);
        assert_eq!(closed.iter().filter(|&&name| name == "driver").count(), 1);
        assert_eq!(closed.iter().filter(|&&name| name == "object").count(), 1);
        assert_eq!(*lock(&close_locks), [("object", true), ("driver", true)]);
        let events = capture.events();
        assert!(events.iter().any(|event| event.message == HYDRATE_FAILED));
        assert!(events.iter().any(|event| event.error.contains(UNREACHABLE)));
        require_lock_available(data)?;
        Ok(())
    })
}

type CloseEvents = Arc<Mutex<Vec<&'static str>>>;
type CloseLockFacts = Arc<Mutex<Vec<(&'static str, bool)>>>;

fn observe_run_closes(data: &Path) -> (ServerRunControl, CloseEvents, CloseLockFacts) {
    fn label(resource: RunResource<'_>) -> &'static str {
        match resource {
            RunResource::Driver(_) => "driver",
            RunResource::Search(_) => "search",
            RunResource::Object(_) => "object",
        }
    }

    let closed = CloseEvents::default();
    let lock_facts = CloseLockFacts::default();
    let mut control = observing_control(data, {
        let closed = closed.clone();
        let lock_facts = lock_facts.clone();
        move |observation| match observation {
            RunObservation::LockHeld { resource, held } => {
                lock(&lock_facts).push((label(resource), held));
            }
            RunObservation::AfterClose(resource) => lock(&closed).push(label(resource)),
        }
    });
    control.start_server = ServerRunControl::default().start_server;
    (control, closed, lock_facts)
}

#[test]
fn prepare_refusal_preserves_its_diagnostic_and_closes_the_lock_owned_resources()
-> FixtureResult<()> {
    const GIT_HOME_FILE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/git_home_file.txt"
    ));

    with_local_fixture(|content, data, workers| {
        write_fixture(&data.join("git-home"), GIT_HOME_FILE.as_bytes())?;
        let mut config = local_config(content, data, Some(0))?;
        config.git.enabled = Some(true);
        let search_opens = Arc::new(AtomicUsize::new(0));
        let object_opens = Arc::new(AtomicUsize::new(0));
        let mut openers = ServerOpeners::new();
        let open_search = openers.open_search;
        openers.open_search = Arc::new({
            let search_opens = search_opens.clone();
            move |path| {
                search_opens.fetch_add(1, Ordering::Relaxed);
                open_search(path)
            }
        });
        let open_object = openers.open_object;
        openers.open_object = Arc::new({
            let object_opens = object_opens.clone();
            move |config, ignore, dirty, rows| {
                object_opens.fetch_add(1, Ordering::Relaxed);
                open_object(config, ignore, dirty, rows)
            }
        });

        let (mut control, closed, close_locks) = observe_run_closes(data);
        let driver_closes = Arc::new(AtomicUsize::new(0));
        let close_driver = control.close_driver;
        control.close_driver = Box::new({
            let driver_closes = driver_closes.clone();
            move |driver| {
                close_driver(driver)?;
                driver_closes.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        });

        let capture = LogCapture::new(None, None);
        let dispatch = Dispatch::new(capture.clone());
        let (outcome, output) = tracing::dispatcher::with_default(&dispatch, || {
            let closed = closed.clone();
            run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
                let output = RecordingOutput::default();
                let outcome = run_server(&config, &output, &with_fake_watches(openers), control);
                lock(&closed).push("returned");
                Ok((outcome, output))
            })
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        let errors = lock(&output.errors);
        let [error] = errors.as_slice() else {
            return Err(
                invalid_data(format!("expected one boot diagnostic, got {errors:?}")).into(),
            );
        };
        assert!(
            capture
                .events()
                .iter()
                .any(|event| event.message == "serve history preparation failed")
        );
        assert_eq!(driver_closes.load(Ordering::Relaxed), 1);
        assert_eq!(*lock(&close_locks), [("driver", true)]);
        assert_eq!(search_opens.load(Ordering::Relaxed), 0);
        assert_eq!(object_opens.load(Ordering::Relaxed), 0);
        assert_eq!(*lock(&closed), ["driver", "returned"]);
        require_lock_available(data)?;
        assert!(error.contains("git-home"), "{error}");
        Ok(())
    })
}

#[test]
fn a_migration_refusal_escapes_as_the_original_failure_and_does_not_become_an_entry_owned_close()
-> FixtureResult<()> {
    with_local_fixture(|content, data, workers| {
        DatabaseFactory::create_driver(&data.join("plainbase.db"))?.close()?;
        let migration_failure = Arc::new(Mutex::new(None));
        let driver_closes = Arc::new(AtomicUsize::new(0));
        let openers = ServerOpeners {
            open_driver: Arc::new({
                let migration_failure = migration_failure.clone();
                move |path| {
                    // Keep the admitted state valid until the writable factory runs under the lock.
                    let connection = Connection::open(path).map_err(store_error)?;
                    connection
                        .pragma_update(None, "user_version", 999)
                        .map_err(store_error)?;
                    connection
                        .close()
                        .map_err(|(_, error)| store_error(error))?;
                    DatabaseFactory::create_driver(path).inspect_err(|error| {
                        *lock(&migration_failure) = Some(compat::error_chain(error));
                    })
                }
            }),
            ..ServerOpeners::new()
        };
        let control = ServerRunControl {
            close_driver: Box::new({
                let driver_closes = driver_closes.clone();
                move |driver| {
                    driver_closes.fetch_add(1, Ordering::Relaxed);
                    driver.close()
                }
            }),
            ..ServerRunControl::default()
        };
        let config = local_config(content, data, Some(0))?;
        let outcome = run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
            Ok(run_server(
                &config,
                &RecordingOutput::default(),
                &with_fake_watches(openers),
                control,
            ))
        })?;

        let Some((RunFailureSource::Boot, LifecycleFailure::Error(failure))) = &outcome.primary
        else {
            return Err(
                invalid_data(format!("expected the migration failure, got {outcome:?}")).into(),
            );
        };
        let factory_failure = failure
            .downcast_ref::<StoreError>()
            .and_then(Error::source)
            .and_then(|source| source.downcast_ref::<AppDbCleanupFailure<StoreError>>());
        assert!(
            matches!(
                factory_failure
                    .and_then(|error| error.primary.source())
                    .and_then(|source| source.downcast_ref::<DatabaseVersionError>()),
                Some(DatabaseVersionError::Newer { .. })
            ),
            "{failure:?}"
        );
        assert_eq!(
            *lock(&migration_failure),
            Some(compat::error_chain(failure.as_ref()))
        );
        assert!(
            failure
                .to_string()
                .contains("NEWER than this binary understands"),
            "{failure}"
        );
        assert_eq!(driver_closes.load(Ordering::Relaxed), 0);
        require_lock_available(data)?;
        Ok(())
    })
}

// Other cases open real object stores, so sample the process-wide counter in isolation.
// The current test thread name supplies the exact filter for each child relaunch.
fn reexecute_current_test(marker: &str) -> FixtureResult<bool> {
    if std::env::var_os(marker).is_some() {
        return Ok(false);
    }
    let harness = thread::current();
    let name = harness
        .name()
        .ok_or_else(|| invalid_data("libtest did not name the test thread"))?;
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", name])
        .env(marker, "1")
        .output()?;
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(true)
}

#[test]
fn an_object_run_defers_resource_construction_and_refuses_a_held_data_dir_lock_without_hydration()
-> FixtureResult<()> {
    const SENTINEL: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/held_lock_mirror_sentinel.md"
    ));

    if reexecute_current_test("PLAINBASE_TEST_SERVER_RUN_HELD_LOCK_CHILD")? {
        return Ok(());
    }

    let directory = tempfile::Builder::new()
        .prefix("plainbase-server-run-object")
        .tempdir()?;
    with_fixture_scope(directory, |base, workers| {
        let data = base.join("data");
        let content = base.join("unused-content");
        let mirror = data.join("mirror");
        fs::create_dir_all(&mirror)?;
        write_fixture(&mirror.join("sentinel.md"), SENTINEL.as_bytes())?;
        let mirror_before = tree_fingerprint(&mirror)?;
        let config = object_config_from_env(&content, &data, free_port()?, Some(0), false)?;
        let constructions_before = ServingObjectStore::CONSTRUCTIONS.load(Ordering::Relaxed);

        let opened = CloseEvents::default();
        let mut openers = ServerOpeners::new();
        let open_driver = openers.open_driver;
        openers.open_driver = Arc::new({
            let opened = opened.clone();
            move |path| {
                lock(&opened).push("driver");
                open_driver(path)
            }
        });
        let open_search = openers.open_search;
        openers.open_search = Arc::new({
            let opened = opened.clone();
            move |path| {
                lock(&opened).push("search");
                open_search(path)
            }
        });
        let open_object = openers.open_object;
        openers.open_object = Arc::new({
            let opened = opened.clone();
            move |config, ignore, dirty, rows| {
                lock(&opened).push("object");
                open_object(config, ignore, dirty, rows)
            }
        });
        let (control, closed, _) = observe_run_closes(&data);
        let held = DataDirLock::try_acquire(&data, Marker::DataDir)?
            .ok_or_else(|| io::Error::other("could not acquire fixture DATA_DIR lock"))?;
        let outcome = run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
            Ok(run_server(
                &config,
                &RecordingOutput::default(),
                &with_fake_watches(openers),
                control,
            ))
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        assert!(lock(&opened).is_empty(), "opened: {opened:?}");
        assert!(lock(&closed).is_empty(), "closed: {closed:?}");
        assert_eq!(
            ServingObjectStore::CONSTRUCTIONS.load(Ordering::Relaxed),
            constructions_before
        );
        assert!(!data.join("plainbase.db").exists());
        assert_eq!(tree_fingerprint(&mirror)?, mirror_before);
        held.release()?;
        require_lock_available(&data)?;
        Ok(())
    })
}

#[test]
fn an_opener_error_reaches_the_run_owner_with_its_type_and_message() -> FixtureResult<()> {
    const FAILURE: &str = "sentinel driver opener failure";

    with_local_fixture(|content, data, workers| {
        let config = local_config(content, data, Some(0))?;
        let openers = ServerOpeners {
            open_driver: Arc::new(|_| Err(StoreError::new(FAILURE))),
            ..ServerOpeners::new()
        };
        let outcome = run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
            Ok(run_server(
                &config,
                &RecordingOutput::default(),
                &with_fake_watches(openers),
                ServerRunControl::default(),
            ))
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        let Some((RunFailureSource::Boot, LifecycleFailure::Error(failure))) = &outcome.primary
        else {
            return Err(
                invalid_data(format!("expected the opener failure, got {outcome:?}")).into(),
            );
        };
        assert!(failure.is::<StoreError>(), "{failure:?}");
        assert_eq!(compat::error_chain(failure.as_ref()), FAILURE);
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn a_server_start_failure_remains_primary_while_shared_cleanup_still_runs() -> FixtureResult<()> {
    const START_FAILURE: &str = "sentinel server start failure";
    const CLOSE_FAILURE: &str = "sentinel search close failure";

    with_local_fixture(|content, data, workers| {
        let config = local_config(content, data, Some(0))?;
        let events = Timeline::default();
        let output = RecordingOutput::new(events.clone());
        let search_close_actions = Arc::new(AtomicUsize::new(0));
        let control = ServerRunControl {
            start_server: Box::new(|_, _| Err(io::Error::other(START_FAILURE).into())),
            close_driver: Box::new({
                let data = data.to_owned();
                let events = events.clone();
                move |driver| {
                    require_lock_held(&data).map_err(store_error)?;
                    lock(&events).push("driver".to_owned());
                    driver.close()
                }
            }),
            close_search: Box::new({
                let data = data.to_owned();
                let events = events.clone();
                let search_close_actions = search_close_actions.clone();
                move |search| {
                    require_lock_held(&data).map_err(store_error)?;
                    search.close()?;
                    search_close_actions.fetch_add(1, Ordering::Relaxed);
                    lock(&events).push("search".to_owned());
                    Err(StoreError::new(CLOSE_FAILURE))
                }
            }),
            ..ServerRunControl::default()
        };
        let capture = LogCapture::new(Level::WARN, Some("::server_resource_owner"));
        let dispatch = Dispatch::new(capture.clone());
        let outcome = tracing::dispatcher::with_default(&dispatch, || {
            run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
                Ok(run_server(
                    &config,
                    &output,
                    &with_fake_watches(ServerOpeners::new()),
                    control,
                ))
            })
        })?;

        let Some((RunFailureSource::Boot, LifecycleFailure::Error(failure))) = &outcome.primary
        else {
            return Err(
                invalid_data(format!("expected the start failure, got {outcome:?}")).into(),
            );
        };
        assert!(failure.is::<io::Error>(), "{failure:?}");
        assert_eq!(compat::error_chain(failure.as_ref()), START_FAILURE);
        let events = lock(&events);
        assert_eq!(events.iter().filter(|event| *event == "driver").count(), 1);
        assert_eq!(events.iter().filter(|event| *event == "search").count(), 1);
        assert_eq!(search_close_actions.load(Ordering::Relaxed), 1);
        let warning = format!("closing search database failed: {CLOSE_FAILURE}");
        assert!(
            capture
                .events()
                .iter()
                .any(|event| event.message == warning),
            "missing WARN: {warning}"
        );
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn a_bounded_run_timeout_stays_primary_when_interruption_lets_its_worker_return()
-> FixtureResult<()> {
    with_local_fixture(|_, _, workers| {
        let (enter, entered) = mpsc::sync_channel(1);
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let result = run_server_bounded(workers, Duration::from_millis(100), move |stop| {
            enter.send(())?;
            // The late success follows the watchdog's cooperative release of the held worker.
            runtime.block_on(stop.cancellation().cancelled_owned());
            Ok("late success")
        });

        entered.recv_timeout(Duration::from_secs(1))?;
        let timeout = result.expect_err("expected a bounded run timeout");
        assert_eq!(
            timeout.downcast_ref::<io::Error>().map(io::Error::kind),
            Some(io::ErrorKind::TimedOut)
        );
        assert!(timeout.to_string().contains("100ms"), "{timeout}");
        Ok(())
    })
}

#[derive(Debug, Default)]
struct AvailabilityHandoff {
    boot: AtomicPtr<RootAvailability>,
    runtime: OnceLock<RouteState>,
}

impl AvailabilityHandoff {
    fn observe(self: &Arc<Self>, control: &mut ServerRunControl) {
        control.on_boot_availability = Box::new({
            let handoff = Arc::clone(self);
            move |holder| {
                handoff
                    .boot
                    .store(std::ptr::from_ref(holder).cast_mut(), Ordering::Relaxed);
            }
        });
        let create_http = ServerRunControl::default().create_http_server;
        control.create_http_server = Box::new({
            let handoff = Arc::clone(self);
            move |config, state, frontend, failures, latch, http| {
                let _ = handoff.runtime.set(state.clone());
                create_http(config, state, frontend, failures, latch, http)
            }
        });
    }

    fn runtime(&self) -> io::Result<&RouteState> {
        self.runtime
            .get()
            .ok_or_else(|| invalid_data("no runtime route state"))
    }

    fn require_same_holder(&self, runtime: &RootAvailability) {
        // The boot owner still holds the original allocation during these observations.
        assert!(std::ptr::eq(
            self.boot.load(Ordering::Relaxed).cast_const(),
            runtime,
        ));
    }
}

#[test]
fn local_signals_drain_before_detached_guard() -> FixtureResult<()> {
    const REPLACEMENT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/server_run/replacement.md"
    ));

    with_local_fixture(|content, data, workers| {
        let database = data.join("plainbase.db");
        seed_current_database(&database)?;
        seed_observation(&database, 100)?;
        let base = content
            .parent()
            .ok_or_else(|| invalid_data("fixture content has no parent"))?;
        let replacement = base.join("replacement");
        fs::create_dir(&replacement)?;
        write_fixture(&replacement.join("index.md"), REPLACEMENT.as_bytes())?;
        let retained_key = file_key(content)?;
        let original = base.join("original-retained");
        let replacement_key = Arc::new(OnceLock::new());
        let local_inputs = Arc::new(OnceLock::<LocalStoreInputs>::new());
        let oracle = Arc::new(ProductionOracleDriver::default());
        let defaults = ServerOpeners::new();
        let open_local = defaults.open_local;
        let openers = ServerOpeners {
            open_driver: Arc::new({
                let oracle = Arc::clone(&oracle);
                move |path| oracle.open(path, RootName::PRIMARY)
            }),
            open_local: Arc::new({
                let local_inputs = Arc::clone(&local_inputs);
                let replacement_key = Arc::clone(&replacement_key);
                move |inputs| {
                    let root = inputs.root.clone();
                    let _ = local_inputs.set(inputs.clone());
                    let store = open_local(inputs)?;
                    // The fixture owns both empty destinations when the moves take place.
                    fs::rename(&root, &original)?;
                    fs::rename(&replacement, &root)?;
                    let _ = replacement_key.set(file_key(&root)?);
                    Ok(store)
                }
            }),
            ..defaults
        };
        let (mut control, _, close_locks) = observe_run_closes(data);
        let handoff = Arc::new(AvailabilityHandoff::default());
        handoff.observe(&mut control);
        control.start_server = Box::new({
            let oracle = Arc::clone(&oracle);
            move |_, start| {
                assert_eq!(oracle.detached_root_queries(), 1);
                assert_eq!(oracle.detached_observation_tokens()?, [Some(101)]);
                assert_ne!(Some(&retained_key), replacement_key.get());
                let availability = &handoff.runtime()?.inputs().availability;
                handoff.require_same_holder(availability);
                assert!(availability.current().is_available(&RootName::PRIMARY));

                let before = oracle.observation_writes()?.len();
                let invoking_thread = thread::current().id();
                let inputs = local_inputs
                    .get()
                    .ok_or_else(|| invalid_data("no retained local inputs"))?;
                (inputs.on_identity_rebind)()?;
                let writes = oracle.observation_writes()?;
                let matching: Vec<_> = writes
                    .iter()
                    .skip(before)
                    .filter(|write| {
                        write.root == RootName::PRIMARY && write.thread == invoking_thread
                    })
                    .collect();
                let [write] = matching.as_slice() else {
                    return Err(invalid_data(format!(
                        "expected one synchronous write, got {matching:?}"
                    ))
                    .into());
                };
                assert_eq!(write.root, RootName::PRIMARY);
                assert_eq!(write.thread, invoking_thread);
                assert!(availability.current().is_available(&RootName::PRIMARY));
                start()
            }
        });
        let deadline = Stage0cParentDeadline::new(IN_PROCESS_RUN_DEADLINE)?;
        let server = RunningFixture::start(
            workers,
            "local signals serving owner",
            local_config(content, data, Some(0))?,
            openers,
            control,
            deadline,
        )?;
        let outcome = server.finish(deadline)?;
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        assert_eq!(oracle.detached_root_queries(), 1);
        for (resource, held) in &*lock(&close_locks) {
            assert!(held, "DATA_DIR lock was released before closing {resource}");
        }
        Ok(())
    })
}

#[test]
fn missing_extra_retains_availability_across_handoff() -> FixtureResult<()> {
    with_local_fixture(|content, data, workers| {
        let extra = RootName::require("extra")?;
        let page = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c")?;
        let database = data.join("plainbase.db");
        seed_current_database(&database)?;
        seed_binding(
            &database,
            extra.clone(),
            TreePath::require("notes/rollback.md")?,
            page,
            false,
        )?;
        let base = content
            .parent()
            .ok_or_else(|| invalid_data("fixture content has no parent"))?;
        let local_root =
            |name, path| Root::new(name, RootBackend::Local { path }, true, HistoryMode::Off);
        let mut config = local_config(content, data, Some(0))?;
        config.auth.mode = AuthMode::Builtin;
        config.roots = Arc::new(RootsConfig::of(
            vec![
                local_root(RootName::PRIMARY, content.to_owned()),
                local_root(extra.clone(), base.join("missing-extra")),
            ],
            RootsOrigin::Explicit,
            true,
            Default::default(),
        )?);

        let inputs_by_root = Arc::new(Mutex::new(IndexMap::new()));
        let defaults = ServerOpeners::new();
        let open_local = defaults.open_local;
        let openers = ServerOpeners {
            open_local: Arc::new({
                let inputs_by_root = Arc::clone(&inputs_by_root);
                move |inputs| {
                    lock(&inputs_by_root).insert(inputs.root_name.clone(), inputs.clone());
                    open_local(inputs)
                }
            }),
            ..defaults
        };
        let watched = Arc::new(Mutex::new(Vec::new()));
        let handoff = Arc::new(AvailabilityHandoff::default());
        let (mut control, _, close_locks) = observe_run_closes(data);
        handoff.observe(&mut control);
        control.on_watcher_registration = Box::new({
            let watched = Arc::clone(&watched);
            move |root| lock(&watched).push(root.clone())
        });
        control.start_server = Box::new({
            let handoff = Arc::clone(&handoff);
            let extra = extra.clone();
            move |_, start| {
                let availability = &handoff.runtime()?.inputs().availability;
                handoff.require_same_holder(availability);
                assert_eq!(
                    availability.current().unavailable()[&extra].cause,
                    UnavailableCause::MissingAtBoot,
                );
                assert_eq!(*lock(&watched), [RootName::PRIMARY]);
                start()
            }
        });
        let deadline = Stage0cParentDeadline::new(IN_PROCESS_RUN_DEADLINE)?;
        let server = RunningFixture::start(
            workers,
            "missing extra serving owner",
            config,
            openers,
            control,
            deadline,
        )?;
        let runtime_state = handoff.runtime()?;
        let token = server.mint_agent("missing-extra", AgentMode::ReadOnly)?;
        let response = wire_request(
            server.address,
            page_request("GET", &page.value(), &token.plaintext).body(Body::empty())?,
            deadline,
        )?;
        assert_eq!(response.status.as_u16(), 503);
        assert!(
            response.body.contains("root_unavailable"),
            "{}",
            response.body
        );

        let availability = &runtime_state.inputs().availability;
        let callback = |root: &RootName| {
            lock(&inputs_by_root)
                .get(root)
                .map(|inputs| Arc::clone(&inputs.on_root_unavailable))
                .ok_or_else(|| invalid_data(format!("no local inputs for {root}")))
        };
        callback(&RootName::PRIMARY)?();
        assert_eq!(
            availability.current().unavailable()[&RootName::PRIMARY].cause,
            UnavailableCause::Vanished,
        );
        callback(&extra)?();
        assert_eq!(
            availability.current().unavailable()[&extra].cause,
            UnavailableCause::MissingAtBoot,
        );
        handoff.require_same_holder(availability);

        let outcome = server.finish(deadline)?;
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        for (resource, held) in &*lock(&close_locks) {
            assert!(held, "DATA_DIR lock was released before closing {resource}");
        }
        Ok(())
    })
}

#[test]
fn object_history_callbacks_ready_before_restore() -> FixtureResult<()> {
    with_local_fixture(|content, data, workers| {
        seed_current_database(&data.join("plainbase.db"))?;
        let mirror = data.join("mirror");
        fs::create_dir_all(&mirror)?;
        assert!(!mirror.join(".git").try_exists()?);

        let driver_locks = Arc::new(Mutex::new(Vec::new()));
        let object_locks = Arc::new(Mutex::new(Vec::new()));
        let defaults = ServerOpeners::new();
        let open_driver = defaults.open_driver;
        let open_object = defaults.open_object;
        let openers = ServerOpeners {
            open_driver: Arc::new({
                let data = data.to_owned();
                let driver_locks = Arc::clone(&driver_locks);
                move |path| {
                    lock(&driver_locks).push(data_dir_lock_held(&data).map_err(store_error)?);
                    open_driver(path)
                }
            }),
            open_object: Arc::new({
                let data = data.to_owned();
                let object_locks = Arc::clone(&object_locks);
                move |config, ignore, dirty, rows| {
                    lock(&object_locks).push(data_dir_lock_held(&data));
                    open_object(config, ignore, dirty, rows)
                }
            }),
            ..defaults
        };
        let (mut control, closed, close_locks) = observe_run_closes(data);
        let acquired_dr = Arc::new(OnceLock::new());
        control.on_dr_acquired = Box::new({
            let acquired_dr = Arc::clone(&acquired_dr);
            move |dr| {
                assert!(!dr.is_closed_for_test());
                assert!(acquired_dr.set(Arc::clone(dr)).is_ok());
                Ok(())
            }
        });
        let config = object_config_from_env(content, data, free_port()?, Some(0), true)?;
        let (outcome, output) = run_server_bounded(workers, IN_PROCESS_RUN_DEADLINE, move |_| {
            let output = RecordingOutput::default();
            let outcome = run_server(&config, &output, &with_fake_watches(openers), control);
            Ok((outcome, output))
        })?;

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        assert!(acquired_dr.get().is_some_and(|dr| dr.is_closed_for_test()));
        assert_eq!(*lock(&driver_locks), [true]);
        let object_locks = lock(&object_locks)
            .drain(..)
            .collect::<io::Result<Vec<_>>>()?;
        assert_eq!(object_locks, [true]);
        let closed = lock(&closed);
        assert_eq!(closed.iter().filter(|&&name| name == "driver").count(), 1);
        assert_eq!(closed.iter().filter(|&&name| name == "object").count(), 1);
        for (resource, held) in &*lock(&close_locks) {
            assert!(held, "DATA_DIR lock was released before closing {resource}");
        }
        let diagnostics = lock(&output.errors);
        let [diagnostic] = diagnostics.as_slice() else {
            return Err(
                invalid_data(format!("expected one boot diagnostic, got {diagnostics:?}")).into(),
            );
        };
        assert!(
            diagnostic.contains("object storage endpoint is unreachable"),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("object history callbacks are not armed"),
            "{diagnostic}"
        );
        Ok(())
    })
}
