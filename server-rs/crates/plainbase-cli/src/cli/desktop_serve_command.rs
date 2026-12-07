//! The desktop-managed `serve`: a pipe-owned server lifetime with a private ready handshake.

use std::error::Error;
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};

use plainbase_config::{
    AuthMode, ConfigLoader, InvocationInputs, PlainbaseConfig, RootsConfig, RootsOrigin,
    StorageBackend,
};
use plainbase_domain::compat;
use plainbase_http::{EngineFailureOwner, HttpServer, HttpServerControl, ManagedHttpPolicy};
use plainbase_lifecycle::{CleanupDomain, LifecycleFailure, SignalIntake, StopCause, StopLatch};
use plainbase_protocol::{JsonText, JsonTree};
use plainbase_sys::StandardOutput;
use serde::Serialize;

use super::{CommandOutput, CommandStream, JsonCommandEventSink, StreamCommandOutput};
use crate::lifecycle::ServerRunControl;
use crate::{RunOutcome, exit_code, run_server_process};

type BoxError = Box<dyn Error + Send + Sync>;

pub const MANAGED_LINE_BYTES: usize = 16_384;
const INSTANCE_ID_BYTES: usize = 32;

/// Keeps results, diagnostics and command events off the dedicated ready stream.
pub fn managed_command_output(stderr: CommandStream) -> StreamCommandOutput {
    StreamCommandOutput::new(
        stderr.clone(),
        stderr.clone(),
        JsonCommandEventSink::new(stderr),
    )
}

/// Pipe-owned desktop lifetime over the ordinary server composition and cleanup owner.
#[derive(Debug)]
pub struct DesktopServeCommand;

impl DesktopServeCommand {
    pub fn run_process(args: &[OsString], intake: SignalIntake) -> i32 {
        let output = managed_command_output(CommandStream::new(StandardOutput::Stderr));
        let outcome = match prepare(args, io::stdin(), InvocationInputs::capture) {
            Ok(prepared) => prepared.serve(
                CommandStream::new(StandardOutput::Stdout),
                &output,
                |config, output, control, _| run_server_process(config, output, intake, control),
                HttpServerControl::default(),
            ),
            Err(outcome) => {
                let _ = intake.close();
                outcome
            }
        };
        outcome.finish_process(&output, io::stderr())
    }

    /// Runs one command invocation and delivers a retained panic at the command owner.
    pub fn run_as_main(
        args: &[OsString],
        input: impl Read + Send + 'static,
        stdout: CommandStream,
        output: &dyn CommandOutput,
        capture_inputs: impl FnOnce() -> io::Result<InvocationInputs>,
        serve: impl FnOnce(
            &PlainbaseConfig,
            &dyn CommandOutput,
            ServerRunControl,
            &InvocationInputs,
        ) -> RunOutcome,
        http: HttpServerControl,
    ) -> i32 {
        Self::run(args, input, stdout, output, capture_inputs, serve, http)
            .finish(output, io::sink())
    }

    /// Runs through owned teardown, retaining the outcome for the process or command boundary.
    pub fn run(
        args: &[OsString],
        input: impl Read + Send + 'static,
        stdout: CommandStream,
        output: &dyn CommandOutput,
        capture_inputs: impl FnOnce() -> io::Result<InvocationInputs>,
        serve: impl FnOnce(
            &PlainbaseConfig,
            &dyn CommandOutput,
            ServerRunControl,
            &InvocationInputs,
        ) -> RunOutcome,
        http: HttpServerControl,
    ) -> DesktopServeOutcome {
        match prepare(args, input, capture_inputs) {
            Ok(prepared) => prepared.serve(stdout, output, serve, http),
            Err(outcome) => outcome,
        }
    }
}

/// Startup or input failure, or the owner outcome with an independently retained reader failure.
#[derive(Debug, Default)]
pub struct DesktopServeOutcome {
    run: Option<RunOutcome>,
    failure: Option<LifecycleFailure>,
    reader_failure: Option<LifecycleFailure>,
}

impl DesktopServeOutcome {
    #[must_use]
    pub fn status(&self) -> i32 {
        self.run.as_ref().map_or(0, exit_code).max(i32::from(
            self.failure.is_some() || self.reader_failure.is_some(),
        ))
    }

    /// Delivers the primary after cleanup and records any secondary reader failure in the report.
    pub fn finish(self, output: &dyn CommandOutput, report: impl Write) -> i32 {
        let status = self.status();
        let run_failure = self.run.and_then(|run| {
            if run.primary.is_some()
                && let Some(reader) = &self.reader_failure
            {
                run.report
                    .record(CleanupDomain::Finalization, reader.render());
            }
            let _ = catch_unwind(AssertUnwindSafe(|| run.report.write_to(report)));
            run.primary.map(|(_, failure)| failure)
        });
        if let Some(primary) = run_failure.or(self.failure) {
            if let Some(reader) = self.reader_failure {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    output.error(&format!("desktop-serve: {}", reader_message(&reader)))
                }));
            }
            deliver(primary, output, false);
        } else if let Some(reader) = self.reader_failure {
            deliver(reader, output, true);
        }
        status
    }

    /// Keeps the drained signal status when delivery resumes a panic at the process boundary.
    pub fn finish_process(self, output: &dyn CommandOutput, report: impl Write) -> i32 {
        let status = self.status();
        catch_unwind(AssertUnwindSafe(|| self.finish(output, report))).unwrap_or(status.max(1))
    }
}

fn deliver(failure: LifecycleFailure, output: &dyn CommandOutput, reader: bool) {
    match failure {
        LifecycleFailure::Panic(payload) => resume_unwind(payload),
        failure => {
            let message = if reader {
                reader_message(&failure)
            } else {
                failure.render()
            };
            let _ = output.error(&format!("desktop-serve: {message}"));
        }
    }
}

#[derive(Debug)]
struct ReaderMessage(Arc<dyn Error + Send + Sync>);

impl fmt::Display for ReaderMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Error for ReaderMessage {}

fn reader_message(failure: &LifecycleFailure) -> String {
    match failure {
        // Input diagnostics expose the read operation's message and keep its source with the owner.
        LifecycleFailure::Error(error) => {
            LifecycleFailure::error(ReaderMessage(Arc::clone(error))).render()
        }
        LifecycleFailure::Panic(payload) => payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("managed stdin failed")
            .to_owned(),
    }
}

struct PreparedDesktop {
    lifetime: ManagedDesktopInput,
    inputs: InvocationInputs,
    config: PlainbaseConfig,
    request: DesktopRequest,
    policy: Arc<ManagedHttpPolicy>,
}

fn prepare(
    args: &[OsString],
    input: impl Read + Send + 'static,
    capture_inputs: impl FnOnce() -> io::Result<InvocationInputs>,
) -> Result<PreparedDesktop, DesktopServeOutcome> {
    if !args.is_empty() {
        return Err(startup_failure(DesktopServeError::Arguments));
    }
    let mut lifetime = ManagedDesktopInput::new(input).map_err(startup_failure)?;
    let request = lifetime.request().map_err(|failure| DesktopServeOutcome {
        reader_failure: Some(failure),
        ..DesktopServeOutcome::default()
    })?;
    let inputs = capture_inputs().map_err(startup_failure)?;
    let config = managed_config(&inputs).map_err(startup_failure)?;
    let policy = Arc::new(ManagedHttpPolicy::new(
        random_instance_id().map_err(startup_failure)?,
    ));
    Ok(PreparedDesktop {
        lifetime,
        inputs,
        config,
        request,
        policy,
    })
}

fn startup_failure(error: impl Into<BoxError>) -> DesktopServeOutcome {
    DesktopServeOutcome {
        failure: Some(LifecycleFailure::error(error)),
        ..DesktopServeOutcome::default()
    }
}

impl PreparedDesktop {
    fn serve(
        self,
        stdout: CommandStream,
        output: &dyn CommandOutput,
        serve: impl FnOnce(
            &PlainbaseConfig,
            &dyn CommandOutput,
            ServerRunControl,
            &InvocationInputs,
        ) -> RunOutcome,
        http: HttpServerControl,
    ) -> DesktopServeOutcome {
        let Self {
            lifetime,
            inputs,
            config,
            request,
            policy,
        } = self;
        let factory_policy = Arc::clone(&policy);
        let reader = Arc::clone(&lifetime.state);
        let readiness = Arc::clone(&reader);
        let root = path_text(config.main_content_root());
        let data_dir = path_text(&config.data_dir);
        let control = ServerRunControl {
            http,
            create_http_server: Box::new(move |_, state, frontend, sink, latch, http| {
                Ok(Arc::new(
                    HttpServer::new(
                        state,
                        frontend,
                        Some(Arc::clone(&factory_policy)),
                        sink,
                        latch,
                        http,
                    )?
                    .with_engine_failure_owner(EngineFailureOwner::Closer),
                ))
            }),
            arm: Some(Box::new(move |latch| reader.arm(latch))),
            on_ready: Some(Box::new(move |_, connector| {
                let origin =
                    policy.bind(&connector.ip().to_string(), i32::from(connector.port()))?;
                // The serving owner publishes readiness and performs teardown, so they cannot overlap.
                if !readiness.is_stopped() {
                    write_ready(
                        &stdout,
                        &DesktopReady {
                            r#type: "ready",
                            protocol: 1,
                            nonce: request.nonce.clone(),
                            pid: std::process::id(),
                            version: PlainbaseConfig::VERSION,
                            origin,
                            port: connector.port(),
                            root: root.clone(),
                            data_dir: data_dir.clone(),
                            instance_id: policy.instance_id().to_owned(),
                        },
                    )?;
                }
                Ok(())
            })),
            ..ServerRunControl::default()
        };
        let served = catch_unwind(AssertUnwindSafe(|| {
            serve(&config, output, control, &inputs)
        }));
        let mut outcome = DesktopServeOutcome {
            reader_failure: lifetime.take_failure(),
            ..DesktopServeOutcome::default()
        };
        match served {
            Ok(run) => outcome.run = Some(run),
            Err(payload) => outcome.failure = Some(LifecycleFailure::Panic(payload)),
        }
        outcome
    }
}

fn path_text(path: &Path) -> String {
    compat::decode_to_string(path.as_os_str().as_encoded_bytes())
}

fn write_ready(stdout: &CommandStream, ready: &DesktopReady) -> Result<(), BoxError> {
    let mut frame = serde_json::to_vec(ready)?;
    frame.push(b'\n');
    if frame.len() > MANAGED_LINE_BYTES {
        return Err(DesktopServeError::ReadyTooLong.into());
    }
    if !stdout.publish(&frame) {
        return Err(DesktopServeError::ReadyOutput.into());
    }
    Ok(())
}

fn random_instance_id() -> io::Result<String> {
    // The supported Unix hosts expose their cryptographic random source through this device.
    let mut bytes = [0; INSTANCE_ID_BYTES];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut hex = String::with_capacity(INSTANCE_ID_BYTES * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

const MANAGED_ENV: &[&str] = &[
    "PLAINBASE_HOST",
    "PLAINBASE_PORT",
    "PLAINBASE_STORAGE_BACKEND",
    "PLAINBASE_AUTH_MODE",
    "PLAINBASE_GIT_ENABLED",
    "PLAINBASE_LOG_LEVEL",
];
const PROXY_VARIABLES: &[&str] = &["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];
const LOG_LEVELS: &[&str] = &["TRACE", "DEBUG", "INFO", "WARN", "ERROR", "OFF"];

/// Validates a disposable installation without creating any directory or acquiring server state.
pub fn managed_config(inputs: &InvocationInputs) -> Result<PlainbaseConfig, BoxError> {
    let env = inputs.environment();
    if env
        .keys()
        .any(|key| key.starts_with("PLAINBASE_") && !MANAGED_ENV.contains(&key.as_str()))
    {
        return Err(DesktopServeError::UnsupportedEnvironment.into());
    }
    if env
        .keys()
        .any(|key| PROXY_VARIABLES.contains(&compat::uppercase(key).as_str()))
    {
        return Err(DesktopServeError::ProxyEnvironment.into());
    }
    if env
        .get("PLAINBASE_LOG_LEVEL")
        .is_some_and(|level| !LOG_LEVELS.contains(&compat::uppercase(level).as_str()))
    {
        return Err(DesktopServeError::LogLevel.into());
    }
    for key in ["CONTENT_DIR", "DATA_DIR"] {
        if !env
            .get(key)
            .is_some_and(|value| Path::new(value).is_absolute())
        {
            return Err(DesktopServeError::AbsoluteDirectory(key).into());
        }
    }
    let data = ConfigLoader::data_dir_from(env, inputs.legacy_probe_dir(), inputs.cwd())?;
    // A dangling symlink is existing state too. This proof observes absence without reserving the paths.
    for name in [
        "plainbase.toml",
        PlainbaseConfig::MANAGED_ROOTS_FILE,
        "plainbase.conf",
        PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE,
        PlainbaseConfig::LEGACY_MANAGED_ROOTS_BACKUP_FILE,
    ] {
        if !matches!(fs::symlink_metadata(data.join(name)), Err(error) if error.kind() == io::ErrorKind::NotFound)
        {
            return Err(DesktopServeError::ExistingConfig(name).into());
        }
    }
    let mut config = inputs.load()?;
    if config.host != "127.0.0.1" || config.port != 0 {
        return Err(DesktopServeError::Connector.into());
    }
    if config.storage.backend != StorageBackend::Local
        || !config.storage.ignored_object_keys.is_empty()
    {
        return Err(DesktopServeError::Storage.into());
    }
    if config.auth.mode != AuthMode::Off
        || !config.auth.trusted_proxy_cidrs.is_empty()
        || config.auth.proxy_secret.is_some()
    {
        return Err(DesktopServeError::Authentication.into());
    }
    // The proof requires an explicit false because an unset value inherits history policy.
    if config.git.enabled != Some(false) {
        return Err(DesktopServeError::Git.into());
    }
    if config.roots.origin != RootsOrigin::Synthesized || config.roots.list().len() != 1 {
        return Err(DesktopServeError::Roots.into());
    }
    if !config.main_content_root().is_dir() || !config.data_dir.is_dir() {
        return Err(DesktopServeError::Directories.into());
    }
    config.content_dir = config.main_content_root().canonicalize()?;
    config.data_dir = config.data_dir.canonicalize()?;
    config.roots = Arc::new(RootsConfig::synthesized(
        &config.content_dir,
        &config.storage,
    ));
    Ok(config)
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct DesktopRequest {
    pub protocol: i32,
    pub nonce: String,
}

impl fmt::Debug for DesktopRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopRequest").finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopReady {
    pub r#type: &'static str,
    pub protocol: i32,
    pub nonce: String,
    pub pid: u32,
    pub version: &'static str,
    pub origin: String,
    pub port: u16,
    pub root: String,
    pub data_dir: String,
    pub instance_id: String,
}

impl fmt::Debug for DesktopReady {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopReady").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum DesktopServeError {
    Arguments,
    Io(io::Error),
    ReaderEnded,
    AdditionalBytes,
    EarlyEof,
    InvalidEncoding(std::str::Utf8Error),
    InvalidJson,
    Protocol,
    Nonce,
    RequestTooLong,
    ReadyTooLong,
    ReadyOutput,
    UnsupportedEnvironment,
    ProxyEnvironment,
    LogLevel,
    AbsoluteDirectory(&'static str),
    ExistingConfig(&'static str),
    Connector,
    Storage,
    Authentication,
    Git,
    Roots,
    Directories,
}

impl fmt::Display for DesktopServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Arguments => "no arguments are supported; use the v1 stdin request",
            Self::Io(error) => return fmt::Display::fmt(error, f),
            Self::ReaderEnded => "managed stdin failed",
            Self::AdditionalBytes => "additional stdin bytes are forbidden in protocol v1",
            Self::EarlyEof => "EOF before request newline",
            Self::InvalidEncoding(_) => "invalid managed request encoding",
            Self::InvalidJson => "invalid managed request JSON (protocol and nonce required)",
            Self::Protocol => "unsupported managed protocol",
            Self::Nonce => "invalid managed nonce",
            Self::RequestTooLong => {
                return write!(
                    f,
                    "managed request exceeds {MANAGED_LINE_BYTES} bytes including newline"
                );
            }
            Self::ReadyTooLong => return write!(f, "ready exceeds {MANAGED_LINE_BYTES} bytes"),
            Self::ReadyOutput => "managed ready output failed",
            Self::UnsupportedEnvironment => "unsupported managed PLAINBASE configuration",
            Self::ProxyEnvironment => "managed mode refuses proxy inputs",
            Self::LogLevel => "PLAINBASE_LOG_LEVEL must be TRACE, DEBUG, INFO, WARN, ERROR, or OFF",
            Self::AbsoluteDirectory(key) => {
                return write!(f, "{key} must be an explicit absolute directory");
            }
            Self::ExistingConfig(name) => {
                return write!(
                    f,
                    "managed proof refuses existing or inaccessible {name}; existing-install adoption is not supported"
                );
            }
            Self::Connector => "managed mode requires host 127.0.0.1 and port 0",
            Self::Storage => "managed mode requires local storage without object-store inputs",
            Self::Authentication => "managed mode requires off authentication without proxy inputs",
            Self::Git => "managed mode requires git history explicitly disabled",
            Self::Roots => "managed mode requires a single local root",
            Self::Directories => {
                "managed CONTENT_DIR and DATA_DIR must already exist as directories"
            }
        };
        f.write_str(message)
    }
}

impl Error for DesktopServeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidEncoding(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
struct ReaderState {
    stopped: StopLatch,
    run_latch: Mutex<Option<Arc<StopLatch>>>,
    failure: Mutex<Option<LifecycleFailure>>,
}

impl ReaderState {
    fn is_stopped(&self) -> bool {
        self.stopped.is_requested()
            || self
                .run_latch
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_some_and(|latch| latch.is_requested())
    }

    fn arm(&self, latch: Arc<StopLatch>) {
        let mut run_latch = self
            .run_latch
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.stopped.is_requested() {
            latch.request(StopCause::StdinClosed);
        }
        *run_latch = Some(latch);
    }

    fn signal_shutdown(&self) {
        self.stopped.request(StopCause::StdinClosed);
        let run_latch = self
            .run_latch
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(latch) = &*run_latch {
            latch.request(StopCause::StdinClosed);
        }
    }
}

struct WakeOwner<'a>(&'a ReaderState);

impl Drop for WakeOwner<'_> {
    fn drop(&mut self) {
        self.0.signal_shutdown();
    }
}

/// The reader can cancel boot and serve without acquiring or closing server resources.
#[derive(Debug)]
pub struct ManagedDesktopInput {
    request: Option<mpsc::Receiver<DesktopRequest>>,
    state: Arc<ReaderState>,
    reader: Option<JoinHandle<()>>,
}

impl ManagedDesktopInput {
    pub fn new(mut input: impl Read + Send + 'static) -> io::Result<Self> {
        let (send_request, request) = mpsc::channel();
        let state = Arc::new(ReaderState::default());
        let reader_state = Arc::clone(&state);
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        // Stdin can stay blocked across a signal. The detached worker owns only the pipe and its bounded state.
        let reader = thread::Builder::new()
            .name("plainbase-desktop-stdin".into())
            .spawn(move || {
                let wake = WakeOwner(&reader_state);
                tracing::dispatcher::with_default(&dispatch, || {
                    let input_result = catch_unwind(AssertUnwindSafe(|| {
                        let request = read_desktop_request(&mut input)?;
                        if send_request.send(request).is_ok() && read_byte(&mut input)?.is_some() {
                            return Err(DesktopServeError::AdditionalBytes);
                        }
                        Ok(())
                    }));
                    let failure = match input_result {
                        Ok(Ok(())) => return,
                        Ok(Err(error)) => LifecycleFailure::error(error),
                        Err(payload) => LifecycleFailure::Panic(payload),
                    };
                    // Store the original before the sender closes or the guard wakes the serving owner.
                    *reader_state
                        .failure
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(failure);
                });
                drop(wake);
                drop(send_request);
            })?;
        Ok(Self {
            request: Some(request),
            state,
            reader: Some(reader),
        })
    }

    /// Takes the published request, or its original failure if publication never happened.
    pub fn request(&mut self) -> Result<DesktopRequest, LifecycleFailure> {
        self.request
            .take()
            .and_then(|request| request.recv().ok())
            .ok_or_else(|| {
                self.take_failure()
                    .unwrap_or_else(|| LifecycleFailure::error(DesktopServeError::ReaderEnded))
            })
    }

    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.state.is_stopped()
    }

    pub fn signal_shutdown(&self) {
        self.state.signal_shutdown();
    }

    pub fn await_stop(&self) {
        // Rust does not interrupt the waiting thread. The latch stays stopped after any waiter returns.
        let _ = self.state.stopped.wait();
    }

    #[must_use]
    pub fn failure(&self) -> Option<String> {
        let failure = self
            .state
            .failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let error = match failure.as_ref()? {
            as_panic @ LifecycleFailure::Panic(_) => return Some(reader_message(as_panic)),
            LifecycleFailure::Error(error) => Arc::clone(error),
        };
        drop(failure);
        Some(reader_message(&LifecycleFailure::Error(error)))
    }

    #[must_use]
    pub fn take_failure(&self) -> Option<LifecycleFailure> {
        self.state
            .failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Joins a reader whose input is known to have ended.
    pub fn join_reader(&mut self) -> thread::Result<()> {
        self.reader.take().map_or(Ok(()), JoinHandle::join)
    }
}

impl Drop for ManagedDesktopInput {
    fn drop(&mut self) {
        self.signal_shutdown();
    }
}

fn read_byte(input: &mut impl Read) -> Result<Option<u8>, DesktopServeError> {
    let mut byte = [0];
    loop {
        match input.read(&mut byte) {
            Ok(0) => return Ok(None),
            Ok(_) => return Ok(Some(byte[0])),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(DesktopServeError::Io(error)),
        }
    }
}

pub fn read_desktop_request(input: &mut impl Read) -> Result<DesktopRequest, DesktopServeError> {
    let mut bytes = Vec::new();
    for _ in 0..MANAGED_LINE_BYTES {
        match read_byte(input)?.ok_or(DesktopServeError::EarlyEof)? {
            b'\n' => {
                let text =
                    std::str::from_utf8(&bytes).map_err(DesktopServeError::InvalidEncoding)?;
                return decode_request(text);
            }
            byte => bytes.push(byte),
        }
    }
    Err(DesktopServeError::RequestTooLong)
}

fn decode_request(text: &str) -> Result<DesktopRequest, DesktopServeError> {
    let (protocol, nonce) = request_fields(text).ok_or(DesktopServeError::InvalidJson)?;
    if protocol != 1 {
        return Err(DesktopServeError::Protocol);
    }
    let nonce = nonce.to_utf8().map_err(|_| DesktopServeError::Nonce)?;
    if !(32..=128).contains(&nonce.len())
        || !nonce
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(DesktopServeError::Nonce);
    }
    Ok(DesktopRequest { protocol, nonce })
}

fn json_space(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\r', '\n'])
}

fn request_fields(text: &str) -> Option<(i32, JsonText)> {
    let mut rest = json_space(json_space(text).strip_prefix('{')?);
    let mut protocol = None;
    let mut nonce = None;
    // This private versioned handshake refuses unknown fields. Every occurrence of a field is decoded:
    // member commas are optional and the last valid duplicate value wins.
    loop {
        let key = take_string(&mut rest)?.to_utf8().ok()?;
        rest = json_space(json_space(rest).strip_prefix(':')?);
        match key.as_str() {
            "protocol" => protocol = Some(take_protocol(&mut rest)?),
            "nonce" => nonce = Some(take_string(&mut rest)?),
            _ => return None,
        }
        rest = json_space(rest);
        if let Some(tail) = rest.strip_prefix('}') {
            return json_space(tail).is_empty().then_some((protocol?, nonce?));
        }
        rest = json_space(rest.strip_prefix(',').unwrap_or(rest));
    }
}

fn take_string(rest: &mut &str) -> Option<JsonText> {
    let mut chars = rest.strip_prefix('"')?.char_indices();
    while let Some((at, ch)) = chars.next() {
        match ch {
            '\\' => {
                chars.next()?;
            }
            '"' => {
                let (token, tail) = rest.split_at(at + 2);
                if let JsonTree::String(text) = &JsonTree::parse(token).ok()? {
                    *rest = tail;
                    return Some(text.clone());
                }
                return None;
            }
            _ => {}
        }
    }
    None
}

fn take_protocol(rest: &mut &str) -> Option<i32> {
    let quoted = rest.starts_with('"');
    let text = rest.strip_prefix('"').unwrap_or(rest);
    let end = text
        .find(|ch: char| ch <= ' ' || "\"\\,:[{}]".contains(ch))
        .unwrap_or(text.len());
    let (number, tail) = text.split_at(end);
    *rest = if quoted {
        tail.strip_prefix('"')?
    } else {
        tail
    };
    // The number may be quoted and may carry an integral exponent; digits accumulate with wrapping
    // i64 arithmetic. A value outside i32 is a JSON error.
    let (negative, digits) = number
        .strip_prefix('-')
        .map_or((false, number), |digits| (true, digits));
    let (mantissa, exponent) = digits
        .split_once(['e', 'E'])
        .map_or((digits, None), |(base, power)| (base, Some(power)));
    if mantissa.is_empty() {
        return None;
    }
    let mut value = 0_i64;
    for digit in mantissa.bytes() {
        if !digit.is_ascii_digit() {
            return None;
        }
        value = value.wrapping_mul(10).wrapping_sub(i64::from(digit - b'0'));
        if value > 0 {
            return None;
        }
    }
    if let Some(exponent) = exponent {
        let mut power = 0_i64;
        let mut nonnegative = true;
        for symbol in exponent.bytes() {
            match symbol {
                b'+' => nonnegative = true,
                b'-' => nonnegative = false,
                b'0'..=b'9' => {
                    power = power
                        .wrapping_mul(10)
                        .wrapping_add(i64::from(symbol - b'0'))
                }
                _ => return None,
            }
        }
        let power = if nonnegative {
            power as f64
        } else {
            -(power as f64)
        };
        let scaled = value as f64 * 10_f64.powf(power);
        if scaled.floor() != scaled
            || !(-9_223_372_036_854_775_808_f64..=9_223_372_036_854_775_808_f64).contains(&scaled)
        {
            return None;
        }
        value = scaled as i64;
    }
    i32::try_from(if negative {
        value
    } else {
        value.checked_neg()?
    })
    .ok()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::panic::panic_any;
    use std::time::Duration;

    use super::*;
    use crate::run_owned_server;

    type TestResult = Result<(), BoxError>;
    const WAIT: Duration = Duration::from_secs(5);
    const REQUEST: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/desktop_serve/request.json"
    ));

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        fn stream(&self) -> CommandStream {
            CommandStream::new(self.clone())
        }

        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct ReadFn<F>(F);

    impl<F: FnMut() -> io::Result<usize>> Read for ReadFn<F> {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            (self.0)()
        }
    }

    struct ObservedReader<R> {
        reader: R,
        _on_drop: mpsc::Sender<()>,
    }

    impl<R: Read> Read for ObservedReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.reader.read(buf)
        }
    }

    fn observe_end<R: Read>(reader: R) -> (ObservedReader<R>, mpsc::Receiver<()>) {
        let (on_drop, ended) = mpsc::channel();
        (
            ObservedReader {
                reader,
                _on_drop: on_drop,
            },
            ended,
        )
    }

    fn await_reader_end(ended: &mpsc::Receiver<()>) -> TestResult {
        match ended.recv_timeout(WAIT) {
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
            result => Err(format!("expected the reader to drop its input, got {result:?}").into()),
        }
    }

    fn request() -> Cursor<&'static [u8]> {
        assert_eq!(REQUEST.lines().count(), 1);
        Cursor::new(REQUEST.as_bytes())
    }

    fn fixture() -> Result<(tempfile::TempDir, InvocationInputs), BoxError> {
        let base = tempfile::tempdir()?;
        let root = base.path().canonicalize()?;
        let content = root.join("content");
        let data = root.join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        let env = [
            ("CONTENT_DIR", path_text(&content)),
            ("DATA_DIR", path_text(&data)),
            ("PLAINBASE_HOST", "127.0.0.1".into()),
            ("PLAINBASE_PORT", "0".into()),
            ("PLAINBASE_AUTH_MODE", "off".into()),
            ("PLAINBASE_GIT_ENABLED", "false".into()),
            ("PLAINBASE_STORAGE_BACKEND", "local".into()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
        let inputs = InvocationInputs::new(env, root.clone(), root)?;
        Ok((base, inputs))
    }

    #[test]
    fn public_mode_is_an_unsupported_managed_environment_setting() -> TestResult {
        let (_base, inputs) = fixture()?;
        let mut env = inputs.environment().clone();
        env.insert("PLAINBASE_PUBLIC".to_owned(), "1".to_owned());
        let inputs = InvocationInputs::new(
            env,
            inputs.cwd().to_owned(),
            inputs.legacy_probe_dir().to_owned(),
        )?;
        let error = managed_config(&inputs).unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<DesktopServeError>(),
                Some(DesktopServeError::UnsupportedEnvironment)
            ),
            "{error:?}"
        );
        Ok(())
    }

    fn clean_run() -> RunOutcome {
        run_owned_server(|_, _| Ok(()))
    }

    #[derive(Debug)]
    struct ContextError(&'static str, io::Error);

    impl fmt::Display for ContextError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
    }

    impl Error for ContextError {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.1)
        }
    }

    #[test]
    fn valid_managed_request_supplies_no_companion_factory_while_ordinary_server_retains_its_default()
    -> TestResult {
        let (_base, inputs) = fixture()?;
        let (input, ended) = observe_end(request());
        let mut served = false;
        let status = DesktopServeCommand::run_as_main(
            &[],
            input,
            CommandStream::new(io::sink()),
            &managed_command_output(CommandStream::new(io::sink())),
            || Ok(inputs),
            |_, _, _, _| {
                served = true;
                clean_run()
            },
            HttpServerControl::default(),
        );

        assert_eq!(status, 0);
        assert!(served);
        await_reader_end(&ended)
    }

    #[test]
    fn reader_fatal_before_request_completes_the_actual_request_future_with_its_original_error()
    -> TestResult {
        let sentinel = "fatal first stdin read";
        let (input, ended) = observe_end(ReadFn(move || panic_any(sentinel)));
        let mut lifetime = ManagedDesktopInput::new(input)?;

        await_reader_end(&ended)?;
        assert!(lifetime.is_stopped());
        let LifecycleFailure::Panic(payload) = lifetime.request().unwrap_err() else {
            panic!("the request must fail with the reader panic");
        };
        assert_eq!(payload.downcast_ref::<&str>(), Some(&sentinel));
        Ok(())
    }

    #[test]
    fn reader_fatal_before_request_reaches_the_command_owner_without_state_acquisition()
    -> TestResult {
        let sentinel = "fatal unpublished stdin request";
        let (input, ended) = observe_end(ReadFn(move || panic_any(sentinel)));
        let ready = Capture::default();
        let diagnostics = Capture::default();
        let stdout = ready.stream();
        let output = managed_command_output(diagnostics.stream());
        let (complete, completion) = mpsc::channel();
        let owner = thread::spawn(move || {
            let mut served = false;
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                DesktopServeCommand::run_as_main(
                    &[],
                    input,
                    stdout,
                    &output,
                    || InvocationInputs::capture_for(Default::default()),
                    |_, _, _, _| {
                        served = true;
                        clean_run()
                    },
                    HttpServerControl::default(),
                )
            }));
            let _ = complete.send((outcome, served));
        });

        let (outcome, served) = completion.recv_timeout(WAIT)?;
        owner.join().expect("command owner exits after delivery");
        await_reader_end(&ended)?;
        assert!(!served, "called serve without a validated request");
        let payload = outcome.expect_err("reader panic must resume at the owner");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&sentinel));
        assert_eq!(ready.text(), "");
        assert_eq!(diagnostics.text(), "");
        Ok(())
    }

    #[test]
    fn should_unwrap_only_the_request_future_when_its_input_fails_before_state_acquisition() {
        for message in ["request operation context", "request execution context"] {
            let input = ReadFn(move || {
                Err(io::Error::other(ContextError(
                    message,
                    io::Error::other("inner detail"),
                )))
            });
            let ready = Capture::default();
            let diagnostics = Capture::default();
            let mut served = false;
            let status = DesktopServeCommand::run_as_main(
                &[],
                input,
                ready.stream(),
                &managed_command_output(diagnostics.stream()),
                || InvocationInputs::capture_for(Default::default()),
                |_, _, _, _| {
                    served = true;
                    clean_run()
                },
                HttpServerControl::default(),
            );

            assert_eq!(status, 1);
            assert!(!served);
            assert_eq!(ready.text(), "");
            assert_eq!(
                plainbase_domain::compat::trim(&diagnostics.text()),
                format!("desktop-serve: {message}")
            );
        }
    }

    mod rust_only {
        use std::net::{SocketAddr, TcpStream};
        use std::sync::OnceLock;

        use plainbase_fs::{DataDirLock, Marker};
        use signal_hook::consts::SIGTERM;

        use super::*;
        use crate::runtime::ServerOpeners;
        use crate::{RunFailureSource, run_server};

        #[test]
        fn rejects_an_argument_before_reading_stdin() -> TestResult {
            let args: [String; 1] = serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/desktop_serve/arguments.json"
            )))?;
            let (record_read, reads) = mpsc::channel();
            let input = ReadFn(move || {
                let _ = record_read.send(());
                Ok(0)
            });
            let ready = Capture::default();
            let diagnostics = Capture::default();
            let status = DesktopServeCommand::run_as_main(
                &args.map(OsString::from),
                input,
                ready.stream(),
                &managed_command_output(diagnostics.stream()),
                || Err(io::Error::other("unexpected invocation input capture")),
                |_, _, _, _| clean_run(),
                HttpServerControl::default(),
            );

            assert_eq!(
                reads.recv_timeout(WAIT),
                Err(mpsc::RecvTimeoutError::Disconnected),
                "read or retained stdin while rejecting argv"
            );
            assert_eq!(status, 1);
            assert_eq!(ready.text(), "");
            assert_eq!(
                diagnostics.text(),
                "desktop-serve: no arguments are supported; use the v1 stdin request\n"
            );
            Ok(())
        }

        fn with_ended_reader(
            input: impl Read + Send + 'static,
            output: &dyn CommandOutput,
            serve: impl FnOnce(&PlainbaseConfig, &dyn CommandOutput, ServerRunControl) -> RunOutcome,
        ) -> Result<DesktopServeOutcome, BoxError> {
            let (_base, inputs) = fixture()?;
            let (input, ended) = observe_end(input);
            Ok(DesktopServeCommand::run(
                &[],
                input,
                CommandStream::new(io::sink()),
                output,
                || Ok(inputs),
                |config, output, control, _| {
                    await_reader_end(&ended).unwrap();
                    serve(config, output, control)
                },
                HttpServerControl::default(),
            ))
        }

        #[test]
        fn reader_clean_eof_after_request_stops_the_run_without_failure() -> TestResult {
            let diagnostics = Capture::default();
            let output = managed_command_output(diagnostics.stream());
            let outcome = with_ended_reader(request(), &output, |_, _, mut control| {
                let latch = Arc::new(StopLatch::default());
                control.arm.take().unwrap()(Arc::clone(&latch));
                assert!(latch.is_requested());
                assert!(matches!(latch.wait(), Some(StopCause::StdinClosed)));
                clean_run()
            })?;

            assert_eq!(outcome.finish(&output, io::sink()), 0);
            assert_eq!(diagnostics.text(), "");
            Ok(())
        }

        #[test]
        fn reader_error_after_request_prints_one_desktop_serve_line() -> TestResult {
            let diagnostics = Capture::default();
            let output = managed_command_output(diagnostics.stream());
            let input = request().chain(ReadFn(|| {
                Err(io::Error::other(ContextError(
                    "managed read failed",
                    io::Error::other("inner detail"),
                )))
            }));
            let outcome = with_ended_reader(input, &output, |_, _, _| clean_run())?;

            let Some(LifecycleFailure::Error(error)) = &outcome.reader_failure else {
                panic!("expected the original read error");
            };
            assert_eq!(
                plainbase_domain::compat::error_chain(error.as_ref()),
                "managed read failed: inner detail"
            );
            assert_eq!(outcome.finish(&output, io::sink()), 1);
            assert_eq!(diagnostics.text(), "desktop-serve: managed read failed\n");
            Ok(())
        }

        struct BrokenDiagnostic(Capture);

        impl Write for BrokenDiagnostic {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write_all(bytes)?;
                Err(io::Error::from(io::ErrorKind::BrokenPipe))
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        #[test]
        fn simultaneous_run_and_reader_failures_keep_the_run_primary() -> TestResult {
            let input =
                || request().chain(ReadFn(|| Err(io::Error::other("secondary read failure"))));
            let diagnostics = Capture::default();
            let output = managed_command_output(diagnostics.stream());
            let outcome = with_ended_reader(input(), &output, |_, _, _| {
                run_owned_server(|_, _| {
                    Err(ContextError("primary run failure", io::Error::other("run cause")).into())
                })
            })?;
            let mut report = Vec::new();
            assert_eq!(outcome.finish(&output, &mut report), 1);
            assert_eq!(
                diagnostics.text(),
                "desktop-serve: secondary read failure\ndesktop-serve: primary run failure: run cause\n"
            );
            assert_eq!(
                report,
                b"Construction: primary run failure: run cause\nFinalization: secondary read failure\n"
            );

            let sentinel = "primary run panic";
            let attempted = Capture::default();
            let output =
                managed_command_output(CommandStream::new(BrokenDiagnostic(attempted.clone())));
            let outcome = with_ended_reader(input(), &output, |_, _, _| {
                run_owned_server(|_, _| panic_any(sentinel))
            })?;
            let mut report = Vec::new();
            let payload = catch_unwind(AssertUnwindSafe(|| outcome.finish(&output, &mut report)))
                .expect_err("a broken secondary diagnostic must leave the primary panic");
            assert_eq!(payload.downcast_ref::<&str>(), Some(&sentinel));
            assert_eq!(attempted.text(), "desktop-serve: secondary read failure\n");
            assert_eq!(
                report,
                b"Construction: primary run panic\nFinalization: secondary read failure\n"
            );
            Ok(())
        }

        #[test]
        fn boot_refusal_prints_serve_once_and_raises_a_reader_failure_alone() -> TestResult {
            for reader_failure in [false, true] {
                let diagnostics = Capture::default();
                let output = managed_command_output(diagnostics.stream());
                let input = request().chain(ReadFn(move || {
                    if reader_failure {
                        return Err(io::Error::other("read beside refusal"));
                    }
                    Ok(0)
                }));
                let mut expected = String::new();
                let outcome = with_ended_reader(input, &output, |config, output, control| {
                    let lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)
                        .unwrap()
                        .expect("fixture owns the data directory lock");
                    expected = format!(
                        "serve: another Plainbase process is holding {} - stop it before starting a second instance\n",
                        config.data_dir.display()
                    );
                    let outcome = run_server(config, output, &ServerOpeners::default(), control);
                    lock.release().unwrap();
                    outcome
                })?;
                let mut report = Vec::new();
                assert_eq!(outcome.finish(&output, &mut report), 1);
                assert!(report.is_empty());
                if reader_failure {
                    expected.push_str("desktop-serve: read beside refusal\n");
                }
                assert_eq!(diagnostics.text(), expected);
            }
            Ok(())
        }

        #[test]
        fn armed_sigterm_plus_a_resumed_primary_panic_exits_143() -> TestResult {
            let sentinel = "managed primary panic";
            let diagnostics = Capture::default();
            let output = managed_command_output(diagnostics.stream());
            let intake = SignalIntake::with_test_source(|_| {}, || Some(SIGTERM))?;
            let outcome = with_ended_reader(request(), &output, |_, _, mut control| {
                let mut run = run_owned_server(|_, _| {
                    let latch = Arc::new(StopLatch::default());
                    intake.arm(Arc::clone(&latch));
                    control.arm.take().unwrap()(latch);
                    panic_any(sentinel)
                });
                run.armed_signal = intake.close();
                run
            })?;

            let run = outcome.run.as_ref().expect("the run returned its outcome");
            assert_eq!(run.armed_signal, Some(SIGTERM));
            let Some((RunFailureSource::Boot, LifecycleFailure::Panic(payload))) = &run.primary
            else {
                panic!("expected the retained primary panic: {run:?}");
            };
            assert_eq!(payload.downcast_ref::<&str>(), Some(&sentinel));
            let mut report = Vec::new();
            assert_eq!(outcome.finish_process(&output, &mut report), 143);
            assert_eq!(report, b"Construction: managed primary panic\n");
            assert_eq!(diagnostics.text(), "");
            Ok(())
        }

        #[test]
        fn reader_only_panic_without_a_signal_exits_one() -> TestResult {
            let diagnostics = Capture::default();
            let output = managed_command_output(diagnostics.stream());
            let input = request().chain(ReadFn(|| panic_any("only stdin panicked")));
            let outcome = with_ended_reader(input, &output, |_, _, _| clean_run())?;

            let mut report = Vec::new();
            assert_eq!(outcome.finish_process(&output, &mut report), 1);
            assert!(report.is_empty());
            assert_eq!(diagnostics.text(), "");
            Ok(())
        }

        #[test]
        fn reader_panic_resumes_after_http_drain_and_data_lock_release() -> TestResult {
            let sentinel = "stdin panicked after ready";
            let report =
                run_through_ready(move || panic_any(sentinel), |_, _, _| Ok(()), sentinel)?;
            assert!(report.is_empty());
            Ok(())
        }

        #[test]
        fn engine_task_panic_after_ready_keeps_serving_until_stdin_closes() -> TestResult {
            let sentinel = "desktop application task panicked";
            let report = run_through_ready(
                || Ok(0),
                move |server, address, latch| {
                    let recorded = server
                        .launch_application_child(move |_| async move { panic_any(sentinel) })?;
                    tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()?
                        .block_on(async { tokio::time::timeout(WAIT, recorded).await })??;
                    assert!(!latch.is_requested());

                    let mut socket = TcpStream::connect_timeout(&address, WAIT)?;
                    socket.set_read_timeout(Some(WAIT))?;
                    socket.set_write_timeout(Some(WAIT))?;
                    write!(
                        socket,
                        "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
                    )?;
                    let mut response = String::new();
                    socket.take(16_384).read_to_string(&mut response)?;
                    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
                    assert!(!latch.is_requested());
                    Ok(())
                },
                sentinel,
            )?;
            assert_eq!(report, format!("Resource: {sentinel}\n").as_bytes());
            Ok(())
        }

        fn run_through_ready(
            tail: impl FnMut() -> io::Result<usize> + Send + 'static,
            after_ready: impl Fn(&HttpServer, SocketAddr, &StopLatch) -> TestResult
            + Send
            + Sync
            + 'static,
            sentinel: &'static str,
        ) -> Result<Vec<u8>, BoxError> {
            let (_base, inputs) = fixture()?;
            let data = inputs.cwd().join("data");
            let diagnostics = Capture::default();
            let output = managed_command_output(diagnostics.stream());
            let ready = Capture::default();
            let (finish_input, input_finished) = mpsc::channel();
            let mut tail = tail;
            let input = request().chain(ReadFn(move || {
                match input_finished.recv_timeout(WAIT * 4) {
                    Ok(()) => tail(),
                    Err(mpsc::RecvTimeoutError::Disconnected) => Ok(0),
                    Err(error) => Err(io::Error::other(error)),
                }
            }));
            let drained = Arc::new(OnceLock::new());
            let drain_receipt = Arc::clone(&drained);
            let data_at_stop = data.clone();
            let outcome = DesktopServeCommand::run(
                &[],
                input,
                ready.stream(),
                &output,
                || Ok(inputs),
                |config, output, mut control, _| {
                    let latch = Arc::new(OnceLock::new());
                    let armed = Arc::clone(&latch);
                    let arm = control.arm.take().unwrap();
                    control.arm = Some(Box::new(move |latch| {
                        arm(Arc::clone(&latch));
                        armed.set(latch).unwrap();
                    }));
                    let publish_ready = control.on_ready.take().unwrap();
                    control.on_ready = Some(Box::new(move |server, address| {
                        publish_ready(server, address)?;
                        after_ready(server, address, latch.get().unwrap())?;
                        finish_input.send(())?;
                        Ok(())
                    }));
                    let close_http = control.close_http;
                    control.close_http = Box::new(move |server| {
                        let outcome = close_http(server);
                        let lock = DataDirLock::try_acquire(&data_at_stop, Marker::DataDir);
                        drain_receipt
                            .set((
                                server.admission().admitted_count(),
                                lock.map(|lock| lock.is_none()),
                            ))
                            .unwrap();
                        outcome
                    });
                    run_server(config, output, &ServerOpeners::default(), control)
                },
                HttpServerControl::default(),
            );

            let mut report = Vec::new();
            let delivered = catch_unwind(AssertUnwindSafe(|| outcome.finish(&output, &mut report)));
            let payload = delivered.map_or_else(Ok, |status| {
                Err(format!(
                    "expected the original panic, got status {status}. {}{}",
                    diagnostics.text(),
                    String::from_utf8_lossy(&report)
                ))
            })?;
            assert_eq!(payload.downcast_ref::<&str>(), Some(&sentinel));
            assert!(matches!(drained.get(), Some((0, Ok(true)))), "{drained:?}");
            let lock = DataDirLock::try_acquire(&data, Marker::DataDir)?
                .expect("data lock must be free when the panic reaches the caller");
            lock.release()?;
            assert!(ready.text().starts_with("{\"type\":\"ready\","));
            assert_eq!(diagnostics.text(), "");
            Ok(report)
        }
    }
}
