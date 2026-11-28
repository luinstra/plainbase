//! Port of `DesktopServeNativeTest.kt`.
//!
//! These fixtures exercise the desktop command in process. The process suite owns the child proof.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, symlink};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_cli::cli::{
    CommandOutput, CommandStream, DesktopServeCommand, DesktopServeError, MANAGED_LINE_BYTES,
    ManagedDesktopInput, PathWire, managed_command_output, managed_config, read_desktop_request,
};
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{RunFailureSource, RunOutcome, run_owned_server, run_server};
use plainbase_config::{InvocationInputs, PlainbaseConfig};
use plainbase_domain::kt;
use plainbase_fs::{DataDirLock, Marker, close_file};
use plainbase_http::{EngineFailureOwner, HttpServer, HttpServerControl, HttpStartError};
use plainbase_lifecycle::{LifecycleFailure, StopCause};
use serde_json::{Value, json};

pub mod support;

use support::child::finish_fixture;
use support::command::{
    CommandFixtureError, FixtureFailure, IdentitySafeFailureAccumulator, Stage0cParentDeadline,
    Stage0cReadiness,
};
use support::rest_auth::primitive_content;
use support::{LogCapture, captured};

const NONCE_FIXTURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/desktop_serve_native/nonce.txt"
));
pub const NONCE: &str = NONCE_FIXTURE.trim_ascii_end();
const WAIT: Duration = Duration::from_secs(5);
const WATCHDOG: Duration = Duration::from_secs(20);
const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/managed_admission/readme.md"
));

pub fn request_bytes() -> Vec<u8> {
    assert_eq!(NONCE_FIXTURE.lines().count(), 1);
    format!("{{\"protocol\":1,\"nonce\":\"{NONCE}\"}}\n").into_bytes()
}

/// Reads only the response head, even when the server has yet to finish the body.
pub fn native_head(port: u16, method: &str, path: &str, headers: &[&str]) -> io::Result<String> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(WAIT))?;
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    for header in headers {
        request.push_str(header);
        request.push_str("\r\n");
    }
    request.push_str("Connection: close\r\n\r\n");
    socket.write_all(request.as_bytes())?;
    socket.flush()?;

    let mut input = BufReader::new(socket);
    let mut head = Vec::new();
    while head.len() < 16_384 {
        let mut byte = [0];
        if input.read(&mut byte)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection ended before response",
            ));
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            return Ok(head
                .into_iter()
                .map(|byte| {
                    if byte.is_ascii() {
                        char::from(byte)
                    } else {
                        char::REPLACEMENT_CHARACTER
                    }
                })
                .collect());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "response head too large",
    ))
}

/// Supplies one request, then waits for the test to release the original read error or panic.
pub struct FailingReaderInput {
    request: Cursor<Vec<u8>>,
    tail: Option<ReaderTail>,
    control: Arc<FailingReader>,
    _end_guard: mpsc::Sender<()>,
}

type ReaderTail = Box<dyn FnOnce(&mut [u8]) -> io::Result<usize> + Send>;

impl fmt::Debug for FailingReaderInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FailingReaderInput").finish_non_exhaustive()
    }
}

impl Read for FailingReaderInput {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.request.position() == 0 {
            self.control.started.store(true, Ordering::Release);
        }
        let count = self.request.read(buffer)?;
        if count != 0 {
            return Ok(count);
        }
        let Some(tail) = self.tail.take() else {
            return Ok(0);
        };
        self.control.waiting.signal();
        // The same absolute deadline rescues the input if the test never releases it.
        let _ = self.control.watchdog.await_latch(
            &self.control.release,
            "release of failing stdin read",
            WATCHDOG,
        );
        tail(buffer)
    }
}

/// Coordinates the owner and stdin reader without depending on the reader thread's identity.
#[derive(Debug)]
pub struct FailingReader {
    waiting: Stage0cReadiness,
    release: Stage0cReadiness,
    ended: Mutex<mpsc::Receiver<()>>,
    started: AtomicBool,
    explicit_release: AtomicBool,
    watchdog: Stage0cParentDeadline,
}

impl FailingReader {
    pub fn wait_until_waiting(&self) -> io::Result<bool> {
        self.watchdog
            .await_latch(&self.waiting, "failing stdin read to begin", WAIT)
    }

    pub fn release_failure(&self) {
        self.explicit_release.store(true, Ordering::Release);
        self.release.signal();
    }

    #[must_use]
    pub fn explicitly_released(&self) -> bool {
        self.explicit_release.load(Ordering::Acquire)
    }

    /// A closed channel observes that the command reader dropped its owned input.
    pub fn await_end(&self) -> io::Result<()> {
        match self
            .ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv_timeout(WAIT)
        {
            Err(mpsc::RecvTimeoutError::Disconnected) if self.started.load(Ordering::Acquire) => {
                Ok(())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(io::Error::other("owned stdin reader never read the input"))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "owned stdin reader must terminate after explicit release",
            )),
        }
    }
}

pub fn with_failing_reader<T>(
    failure: impl FnOnce() -> io::Result<usize> + Send + 'static,
    block: impl FnOnce(FailingReaderInput, Arc<FailingReader>) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    with_reader_tail(WATCHDOG, move |_| failure(), block)
}

fn with_reader_tail<T>(
    timeout: Duration,
    tail: impl FnOnce(&mut [u8]) -> io::Result<usize> + Send + 'static,
    block: impl FnOnce(FailingReaderInput, Arc<FailingReader>) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let (end_guard, ended) = mpsc::channel();
    let control = Arc::new(FailingReader {
        waiting: Stage0cReadiness::default(),
        release: Stage0cReadiness::default(),
        ended: Mutex::new(ended),
        started: AtomicBool::new(false),
        explicit_release: AtomicBool::new(false),
        watchdog: Stage0cParentDeadline::new(timeout)?,
    });
    let input = FailingReaderInput {
        request: Cursor::new(request_bytes()),
        tail: Some(Box::new(tail)),
        control: Arc::clone(&control),
        _end_guard: end_guard,
    };
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| block(input, Arc::clone(&control))));
    let rescued = control.watchdog.remaining(WATCHDOG).is_zero();
    control.release.signal();
    let mut cleanup = IdentitySafeFailureAccumulator::default();
    cleanup.add(
        control
            .await_end()
            .err()
            .map(|error| -> FixtureFailure { Arc::new(error) }),
    );
    if rescued {
        cleanup.add(Some(Arc::new(io::Error::other(
            "normal test completion must not use watchdog rescue",
        ))));
    }
    finish_fixture(outcome, cleanup)
}

pub fn assert_managed_drain(server: &HttpServer, data: &Path) -> io::Result<()> {
    assert!(server.admission().is_closed());
    assert_eq!(server.admission().admitted_count(), 0);
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .expect("the server must release the data directory lock after draining")
        .release()?;
    Ok(())
}

pub fn fixture<T>(
    block: impl FnOnce(&Path, &Path, IndexMap<String, String>) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let directory = tempfile::Builder::new()
        .prefix("plainbase-desktop-native")
        .tempdir()?;
    let base = directory.path().canonicalize()?;
    let content = base.join("content");
    let data = base.join("data");
    fs::create_dir(&content)?;
    fs::create_dir(&data)?;
    let mut readme = File::create(content.join("readme.md"))?;
    readme
        .write_all(README.as_bytes())
        .and(close_file(readme))?;
    let environment = IndexMap::from([
        (
            "CONTENT_DIR".into(),
            content.to_str().ok_or("invalid CONTENT_DIR")?.into(),
        ),
        (
            "DATA_DIR".into(),
            data.to_str().ok_or("invalid DATA_DIR")?.into(),
        ),
        ("PLAINBASE_HOST".into(), "127.0.0.1".into()),
        ("PLAINBASE_PORT".into(), "0".into()),
        ("PLAINBASE_AUTH_MODE".into(), "off".into()),
        ("PLAINBASE_GIT_ENABLED".into(), "false".into()),
        ("PLAINBASE_STORAGE_BACKEND".into(), "local".into()),
    ]);
    block(&content, &data, environment)
}

#[test]
fn malformed_utf8_has_a_safe_encoding_message_and_original_decoding_cause() {
    let failure = read_desktop_request(&mut Cursor::new(malformed_request_bytes()))
        .expect_err("the request ends with an incomplete UTF-8 sequence");
    assert_eq!(failure.to_string(), "invalid managed request encoding");
    assert!(
        failure
            .source()
            .is_some_and(|cause| cause.is::<std::str::Utf8Error>())
    );
}

#[test]
fn malformed_utf8_command_refusal_acquires_no_state_and_leaks_no_request()
-> Result<(), CommandFixtureError> {
    let (reader, events) = mpsc::channel();
    let input = ObservedInput {
        bytes: Cursor::new(malformed_request_bytes()),
        reader,
    };
    let ready = CapturedBytes::default();
    let diagnostics = CapturedBytes::default();
    let output = managed_command_output(CommandStream::new(diagnostics.clone()));
    let mut served = false;
    let status = DesktopServeCommand::run_as_main(
        &[],
        input,
        CommandStream::new(ready.clone()),
        &output,
        || InvocationInputs::capture_for(IndexMap::new()),
        |_, _, _, _| {
            served = true;
            run_owned_server(|_, _| Ok(()))
        },
        HttpServerControl::default(),
    );
    events.recv_timeout(WAIT)?;
    assert_eq!(
        events.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!(status, 1);
    assert!(!served);
    assert!(ready.bytes().is_empty());
    assert_eq!(
        diagnostics.text()?,
        "desktop-serve: invalid managed request encoding\n"
    );
    Ok(())
}

#[test]
fn ordinary_retained_reader_cause_preserves_the_exact_exception_sentinel()
-> Result<(), CommandFixtureError> {
    for message in ["retained stdin context", "retained execution context"] {
        with_failing_reader(
            move || Err(io::Error::other(ContextError::new(message, "inner detail"))),
            |input, reader| {
                let mut lifetime = ManagedDesktopInput::new(input)?;
                lifetime
                    .request()
                    .expect("the reader publishes the valid request");
                assert!(reader.wait_until_waiting()?);
                reader.release_failure();
                reader.await_end()?;
                let Some(LifecycleFailure::Error(failure)) = lifetime.take_failure() else {
                    panic!("the command owner must retain the ordinary reader error");
                };
                assert!(matches!(
                    failure.downcast_ref::<DesktopServeError>(),
                    Some(DesktopServeError::Io(_))
                ));
                assert_eq!(failure.to_string(), message);
                let cause = failure
                    .source()
                    .expect("the original read error is retained");
                let causes = std::iter::successors(Some(cause), |&source| source.source())
                    .map(ToString::to_string)
                    .collect::<Vec<_>>();
                assert_eq!(causes, [message, "inner detail"]);
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn reader_fatal_after_ready_reaches_owner_only_after_http_drain_and_lock_release()
-> Result<(), CommandFixtureError> {
    let sentinel = "fatal stdin read after managed ready";
    fixture(|_, data, env| {
        with_failing_reader(
            move || panic::panic_any(sentinel),
            |input, reader| {
                let ready = CapturedBytes::default();
                let diagnostics = CapturedBytes::default();
                let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                let server = Arc::default();
                let reader_at_ready = Arc::clone(&reader);
                let data_at_ready = data.to_owned();
                let stdout = ready.after_ready(move |frame| {
                    assert!(reader_at_ready.wait_until_waiting()?);
                    assert_lock_held(&data_at_ready)?;
                    let port = ready_port(frame)?;
                    let host = format!("Host: 127.0.0.1:{port}");
                    assert!(native_head(port, "GET", "/healthz", &[&host])?.contains("200 OK"));
                    reader_at_ready.release_failure();
                    Ok(())
                });
                let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                    DesktopServeCommand::run_as_main(
                        &[],
                        input,
                        stdout,
                        &output,
                        || InvocationInputs::capture_for(env),
                        |config, output, control, _| {
                            run_with_observed_http(config, output, control, &server)
                        },
                        HttpServerControl::default(),
                    )
                }));
                assert!(reader.explicitly_released(), "{}", diagnostics.text()?);
                assert_observed_drain(&server, data)?;
                let address = SocketAddr::from((Ipv4Addr::LOCALHOST, ready_port(&ready.bytes())?));
                assert!(TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err());
                let payload = outcome.expect_err("the reader panic must escape after cleanup");
                assert_eq!(payload.downcast_ref::<&str>(), Some(&sentinel));
                assert!(!diagnostics.text()?.contains("desktop-serve:"));
                Ok(())
            },
        )
    })
}

#[test]
fn reader_fatal_stays_secondary_to_primary_application_failure_after_shared_cleanup()
-> Result<(), CommandFixtureError> {
    let secondary = "secondary fatal reader during boot";
    for primary_panics in [false, true] {
        fixture(|_, data, env| {
            with_failing_reader(
                move || panic::panic_any(secondary),
                |input, reader| {
                    let ready = CapturedBytes::default();
                    let diagnostics = CapturedBytes::default();
                    let attempted = Arc::default();
                    let output = managed_command_output(diagnostics.observe_secondary(
                        data,
                        secondary,
                        &attempted,
                        || panic!("secondary diagnostic failed"),
                    ));
                    let server = Arc::default();
                    let data_at_rebuild = data.to_owned();
                    let primary = if primary_panics {
                        "primary application fatal"
                    } else {
                        "primary application context"
                    };
                    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                        DesktopServeCommand::run_as_main(
                            &[],
                            input,
                            CommandStream::new(ready.clone()),
                            &output,
                            || InvocationInputs::capture_for(env),
                            |config, output, control, _| {
                                let control = ServerRunControl {
                                    initial_rebuild: Box::new(move |_| {
                                        assert!(reader.wait_until_waiting()?);
                                        assert_lock_held(&data_at_rebuild)?;
                                        reader.release_failure();
                                        reader.await_end()?;
                                        if primary_panics {
                                            panic::panic_any(primary);
                                        }
                                        Err(ContextError::new(primary, "primary inner detail")
                                            .into())
                                    }),
                                    ..control
                                };
                                run_with_observed_http(config, output, control, &server)
                            },
                            HttpServerControl::default(),
                        )
                    }));
                    assert!(ready.bytes().is_empty());
                    if let Err(error) = assert_observed_drain(&server, data) {
                        return Err(format!("{error}. {}", diagnostics.text()?).into());
                    }
                    assert!(
                        attempted.load(Ordering::Acquire),
                        "secondary diagnostic must be attempted after the shared drain"
                    );
                    if primary_panics {
                        let payload = outcome.expect_err("the application panic must resume");
                        assert_eq!(payload.downcast_ref::<&str>(), Some(&primary));
                    } else {
                        assert_eq!(outcome.expect("the application error becomes a status"), 1);
                        assert!(
                            diagnostics
                                .text()?
                                .contains(&format!("desktop-serve: {primary}"))
                        );
                    }
                    Ok(())
                },
            )
        })?;
    }
    Ok(())
}

#[test]
fn reader_fatal_preserves_retained_shutdown_priority_including_self_alias_and_broken_diagnostics()
-> Result<(), CommandFixtureError> {
    // Independent panic payloads cannot alias each other.
    for case in ["exception", "fatal", "diagnostic"] {
        fixture(|_, data, env| {
            let secondary = format!("secondary reader fatal {case}");
            let reader_panic = secondary.clone();
            with_failing_reader(
                move || panic::panic_any(reader_panic),
                |input, reader| {
                    let ready = CapturedBytes::default();
                    let diagnostics = CapturedBytes::default();
                    let attempted = Arc::default();
                    let output = managed_command_output(diagnostics.observe_secondary(
                        data,
                        &secondary,
                        &attempted,
                        move || {
                            if case == "diagnostic" {
                                return Err(io::Error::other("secondary diagnostic failed"));
                            }
                            Ok(())
                        },
                    ));
                    let server = Arc::default();
                    let reader_at_ready = Arc::clone(&reader);
                    let data_at_ready = data.to_owned();
                    let stdout = ready.after_ready(move |_| {
                        assert!(reader_at_ready.wait_until_waiting()?);
                        assert_lock_held(&data_at_ready)?;
                        reader_at_ready.release_failure();
                        Ok(())
                    });
                    let primary = if case == "exception" {
                        "shutdown operation context".to_owned()
                    } else {
                        format!("primary shutdown fatal {case}")
                    };
                    let primary_at_stop = primary.clone();
                    let http = HttpServerControl {
                        after_engine_stop: Some(Arc::new(move || {
                            if case == "exception" {
                                return Err(ContextError::new(
                                    "shutdown operation context",
                                    "shutdown inner detail",
                                )
                                .into());
                            }
                            panic::panic_any(primary_at_stop.clone());
                        })),
                        ..HttpServerControl::default()
                    };
                    let outcome = DesktopServeCommand::run(
                        &[],
                        input,
                        stdout,
                        &output,
                        || InvocationInputs::capture_for(env),
                        |config, output, control, _| {
                            run_with_observed_http(config, output, control, &server)
                        },
                        http,
                    );
                    let mut report = Vec::new();
                    let delivered = panic::catch_unwind(AssertUnwindSafe(|| {
                        outcome.finish(&output, &mut report)
                    }));
                    assert!(!ready.bytes().is_empty(), "{}", diagnostics.text()?);
                    assert!(reader.explicitly_released());
                    assert_observed_drain(&server, data)?;
                    assert!(attempted.load(Ordering::Acquire));
                    let primary_report = if case == "exception" {
                        assert_eq!(delivered.expect("the shutdown error becomes a status"), 1);
                        assert!(
                            diagnostics
                                .text()?
                                .contains(&format!("desktop-serve: {primary}"))
                        );
                        format!("Resource: {primary}: shutdown inner detail")
                    } else {
                        let payload = delivered.expect_err("the shutdown panic must resume");
                        assert_eq!(payload.downcast_ref::<String>(), Some(&primary));
                        format!("Resource: {primary}")
                    };
                    let report = String::from_utf8(report)?;
                    let secondary_report = format!("Finalization: {secondary}");
                    let mut entries = report.lines();
                    assert_eq!(entries.next(), Some(primary_report.as_str()));
                    assert_eq!(entries.next(), Some(secondary_report.as_str()));
                    assert!(!entries.any(|line| line == secondary_report));
                    Ok(())
                },
            )
        })?;
    }
    Ok(())
}

#[test]
fn ordinary_reader_exceptions_after_ready_keep_diagnostic_context_and_status_after_cleanup()
-> Result<(), CommandFixtureError> {
    for message in ["stdin operation context", "stdin execution context"] {
        fixture(|_, data, env| {
            with_failing_reader(
                move || Err(io::Error::other(ContextError::new(message, "inner detail"))),
                |input, reader| {
                    let ready = CapturedBytes::default();
                    let diagnostics = CapturedBytes::default();
                    let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                    let server = Arc::default();
                    let reader_at_ready = Arc::clone(&reader);
                    let data_at_ready = data.to_owned();
                    let stdout = ready.after_ready(move |_| {
                        assert_lock_held(&data_at_ready)?;
                        reader_at_ready.release_failure();
                        Ok(())
                    });
                    let status = DesktopServeCommand::run_as_main(
                        &[],
                        input,
                        stdout,
                        &output,
                        || InvocationInputs::capture_for(env),
                        |config, output, control, _| {
                            run_with_observed_http(config, output, control, &server)
                        },
                        HttpServerControl::default(),
                    );
                    assert_eq!(status, 1);
                    assert!(!ready.bytes().is_empty(), "{}", diagnostics.text()?);
                    assert!(reader.explicitly_released());
                    assert_observed_drain(&server, data)?;
                    assert_eq!(
                        kt::lines(&diagnostics.text()?)
                            .filter(|line| line.starts_with("desktop-serve:"))
                            .collect::<Vec<_>>(),
                        [format!("desktop-serve: {message}")]
                    );
                    Ok(())
                },
            )
        })?;
    }
    Ok(())
}

#[test]
fn managed_ready_publishes_checked_utf8_bytes_through_an_ascii_print_stream_and_drains_after_eof()
-> Result<(), CommandFixtureError> {
    const PATHS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/desktop_serve_native/unicode-paths.txt"
    ));
    let paths: Vec<_> = PATHS.lines().collect();
    let [root_name, data_name] = paths.as_slice() else {
        return Err("expected two Unicode directory names".into());
    };
    fixture(|content, data, mut env| {
        let root = content.with_file_name(root_name);
        let state = data.with_file_name(data_name);
        fs::create_dir(&root)?;
        fs::create_dir(&state)?;
        env.insert("CONTENT_DIR".into(), path_text(&root)?);
        env.insert("DATA_DIR".into(), path_text(&state)?);
        with_failing_reader(
            || Ok(0),
            |input, reader| {
                let ready = CapturedBytes::default();
                let diagnostics = CapturedBytes::default();
                let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                let stdout = ready.after_ready(move |_| {
                    reader.release_failure();
                    Ok(())
                });
                let status = DesktopServeCommand::run_as_main(
                    &[],
                    input,
                    stdout,
                    &output,
                    || InvocationInputs::capture_for(env),
                    |config, output, control, _| {
                        run_server(config, output, &ServerOpeners::default(), control)
                    },
                    HttpServerControl::default(),
                );
                assert_eq!(status, 0, "{}", diagnostics.text()?);
                let frame = ready.bytes();
                let decoded: Value = serde_json::from_slice(&frame)?;
                let text = |field: &str| {
                    decoded[field]
                        .as_str()
                        .ok_or_else(|| format!("invalid ready {field}"))
                };
                let integer = |field: &str| {
                    decoded[field]
                        .as_i64()
                        .ok_or_else(|| format!("invalid ready {field}"))
                };
                // Build the wire fields in contract order and use the filesystem's real paths.
                let expected = json!({
                    "type": text("type")?,
                    "protocol": i32::try_from(integer("protocol")?)?,
                    "nonce": text("nonce")?,
                    "pid": integer("pid")?,
                    "version": text("version")?,
                    "origin": text("origin")?,
                    "port": i32::try_from(integer("port")?)?,
                    "root": path_text(&root.canonicalize()?)?,
                    "dataDir": path_text(&state.canonicalize()?)?,
                    "instanceId": text("instanceId")?,
                });
                assert_eq!(frame, PathWire::encode(&expected.to_string())?);
                assert_eq!(frame.iter().filter(|&&byte| byte == b'\n').count(), 1);
                probe_released_lock(&state)?;
                Ok(())
            },
        )
    })
}

#[test]
fn managed_cli_preserves_exception_status_and_fatal_error_identity_after_eof_cleanup()
-> Result<(), CommandFixtureError> {
    let fatal = "injected managed CLI fatal Error";
    for (message, inner) in [
        ("injected managed CLI application failure", None),
        ("managed operation context", Some("inner detail")),
        ("managed execution context", Some("inner detail")),
        (fatal, None),
    ] {
        fixture(|_, data, env| {
            with_failing_reader(
                || Ok(0),
                |input, reader| {
                    let diagnostics = CapturedBytes::default();
                    let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                    let reader_at_ready = Arc::clone(&reader);
                    let outcome = DesktopServeCommand::run(
                        &[],
                        input,
                        CommandStream::new(CapturedBytes::default()),
                        &output,
                        || InvocationInputs::capture_for(env),
                        |config, output, mut control, _| {
                            let latch = Arc::new(OnceLock::new());
                            let armed = Arc::clone(&latch);
                            let arm = control.arm.take().expect("managed arm observer");
                            control.arm = Some(Box::new(move |latch| {
                                arm(Arc::clone(&latch));
                                let _ = armed.set(latch);
                            }));
                            let publish_ready =
                                control.on_ready.take().expect("managed ready publisher");
                            control.on_ready = Some(Box::new(move |server, address| {
                                publish_ready(server, address)?;
                                let joined =
                                    server.launch_application_child(move |_| async move {
                                        if message == fatal {
                                            panic::panic_any(fatal);
                                        }
                                        if let Some(inner) = inner {
                                            return Err(ContextError::new(message, inner).into());
                                        }
                                        Err(io::Error::other(message).into())
                                    })?;
                                tokio::runtime::Builder::new_current_thread()
                                    .enable_time()
                                    .build()?
                                    .block_on(async {
                                        tokio::time::timeout(WAIT, joined).await
                                    })??;
                                // A retained task failure must leave the engine serving until the host closes stdin.
                                assert!(!latch.get().ok_or("missing armed latch")?.is_requested());
                                let host = format!("Host: {address}");
                                assert!(
                                    native_head(address.port(), "GET", "/healthz", &[&host])?
                                        .starts_with("HTTP/1.1 200 ")
                                );
                                reader_at_ready.release_failure();
                                Ok(())
                            }));
                            run_server(config, output, &ServerOpeners::default(), control)
                        },
                        HttpServerControl::default(),
                    );
                    probe_released_lock(data)?;
                    let delivered = panic::catch_unwind(AssertUnwindSafe(|| {
                        outcome.finish(&output, io::sink())
                    }));
                    let diagnostics = diagnostics.text()?;
                    assert!(
                        reader.explicitly_released(),
                        "the managed ready callback must join the failing task before EOF. {diagnostics}"
                    );
                    if message == fatal {
                        let payload = delivered.expect_err("the original panic must resume");
                        assert_eq!(payload.downcast_ref::<&str>(), Some(&fatal));
                        assert!(!diagnostics.contains("desktop-serve:"));
                    } else {
                        assert_eq!(delivered.expect("ordinary failures become a status"), 1);
                        // Rust carries the cause as the error's source, so the line renders the chain.
                        let rendered = match inner {
                            Some(inner) => format!("desktop-serve: {message}: {inner}"),
                            None => format!("desktop-serve: {message}"),
                        };
                        assert_eq!(desktop_lines(&diagnostics), [rendered]);
                    }
                    assert!(!diagnostics.contains(NONCE));
                    Ok(())
                },
            )
        })?;
    }
    Ok(())
}

#[test]
fn request_byte_bound_includes_newline_and_malformed_utf8_is_refused()
-> Result<(), CommandFixtureError> {
    const INVALID: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/desktop_serve_native/invalid-requests.jsonl"
    ));
    let mut exact = request_bytes();
    exact.pop();
    // This request is ASCII, so its character and wire byte offsets agree.
    exact.resize(MANAGED_LINE_BYTES - 1, b' ');
    exact.push(b'\n');
    assert_eq!(read_desktop_request(&mut exact.as_slice())?.nonce, NONCE);

    let mut unlimited = RepeatingInput { reads: 0 };
    assert!(matches!(
        read_desktop_request(&mut unlimited),
        Err(DesktopServeError::RequestTooLong)
    ));
    assert_eq!(unlimited.reads, MANAGED_LINE_BYTES);
    assert!(matches!(
        read_desktop_request(&mut [0xc3, 0x28, b'\n'].as_slice()),
        Err(DesktopServeError::InvalidEncoding(_))
    ));

    let request = request_bytes();
    let invalid: Vec<_> = INVALID.lines().collect();
    assert_eq!(invalid.len(), 4);
    let values = invalid
        .into_iter()
        .map(|line| format!("{}\n", line.replace("<nonce>", NONCE)).into_bytes());
    for bad in [Vec::new(), request[..request.len() - 1].to_vec()]
        .into_iter()
        .chain(values)
    {
        assert!(matches!(
            read_desktop_request(&mut bad.as_slice()),
            Err(DesktopServeError::EarlyEof
                | DesktopServeError::InvalidJson
                | DesktopServeError::Protocol
                | DesktopServeError::Nonce)
        ));
    }
    Ok(())
}

struct RepeatingInput {
    reads: usize,
}

impl Read for RepeatingInput {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        io::repeat(b'x').read(bytes)
    }
}

#[test]
fn eof_and_extra_bytes_record_cancellation_without_invoking_server_cleanup()
-> Result<(), CommandFixtureError> {
    let mut eof = ManagedDesktopInput::new(Cursor::new(request_bytes()))?;
    assert_eq!(eof.request().map_err(|error| error.render())?.nonce, NONCE);
    eof.join_reader()
        .unwrap_or_else(|payload| panic::resume_unwind(payload));
    eof.await_stop();
    assert!(eof.is_stopped());
    assert_eq!(eof.failure(), None);

    let mut request = request_bytes();
    request.push(0);
    let mut extra = ManagedDesktopInput::new(Cursor::new(request))?;
    extra.request().map_err(|error| error.render())?;
    extra
        .join_reader()
        .unwrap_or_else(|payload| panic::resume_unwind(payload));
    extra.await_stop();
    assert_eq!(
        extra.failure().as_deref(),
        Some("additional stdin bytes are forbidden in protocol v1")
    );
    Ok(())
}

#[test]
fn configuration_refusals_happen_before_the_server_acquires_application_state()
-> Result<(), CommandFixtureError> {
    const OVERRIDES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/desktop_serve_native/refused-overrides.txt"
    ));
    fixture(|_, data, env| {
        let overrides: Vec<_> = OVERRIDES.lines().collect();
        assert_eq!(overrides.len(), 14);
        for entry in overrides {
            let (key, value) = entry.split_once('=').ok_or("expected a key and value")?;
            let value = value.replace("<data>", &path_text(data)?);
            let mut env = env.clone();
            env.insert(key.into(), value);
            let ready = CapturedBytes::default();
            let diagnostics = CapturedBytes::default();
            let output = managed_command_output(CommandStream::new(diagnostics.clone()));
            let status = DesktopServeCommand::run_as_main(
                &[],
                Cursor::new(request_bytes()),
                CommandStream::new(ready.clone()),
                &output,
                || InvocationInputs::capture_for(env),
                |_, _, _, _| panic!("configuration refusal reached the server"),
                HttpServerControl::default(),
            );
            assert_eq!(status, 1, "{key}");
            let diagnostic = diagnostics.text()?;
            assert!(!diagnostic.is_empty());
            assert!(!diagnostic.contains(NONCE));
            assert!(ready.bytes().is_empty());
            assert!(!data.join("plainbase.db").try_exists()?);
        }

        let inputs = InvocationInputs::capture_for(env.clone())?;
        for name in ["plainbase.conf", "roots.conf", "roots.conf.bak"] {
            let path = data.join(name);
            close_file(File::create(&path)?)?;
            let result = managed_config(&inputs);
            fs::remove_file(path)?;
            assert_existing_config_refusal(result);
        }
        // A directory at the config path also refuses, even though the ordinary loader would ignore it.
        let directory = data.join("plainbase.conf");
        fs::create_dir(&directory)?;
        let result = managed_config(&inputs);
        fs::remove_dir(directory)?;
        assert_existing_config_refusal(result);

        let dangling = data.join("roots.conf.bak");
        symlink(data.join("missing-backup"), &dangling)?;
        let result = managed_config(&inputs);
        fs::remove_file(dangling)?;
        assert_existing_config_refusal(result);
        assert_eq!(fs::read_dir(data)?.count(), 0);

        let mut env = env;
        env.insert("PLAINBASE_LOG_LEVEL".into(), "debug".into());
        assert_eq!(
            managed_config(&InvocationInputs::capture_for(env)?)?.host,
            "127.0.0.1"
        );
        Ok(())
    })
}

fn assert_existing_config_refusal(result: Result<PlainbaseConfig, CommandFixtureError>) {
    assert!(matches!(
        result
            .err()
            .and_then(|error| error.downcast::<DesktopServeError>().ok())
            .as_deref(),
        Some(DesktopServeError::ExistingConfig(_))
    ));
}

#[test]
fn unicode_root_identity_follows_actual_jdk_realpath_bytes_for_nfd_and_nfc()
-> Result<(), CommandFixtureError> {
    const NAMES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/desktop_serve_native/canonical-root-names.txt"
    ));
    fixture(|content, _, env| {
        let names: Vec<_> = NAMES.lines().collect();
        assert_eq!(names.len(), 2);
        for name in names {
            let root = content.join(name);
            fs::create_dir_all(&root)?;
            let mut env = env.clone();
            env.insert("CONTENT_DIR".into(), path_text(&root)?);
            let config = managed_config(&InvocationInputs::capture_for(env)?)?;
            // Derive the expected bytes from realpath because the filesystem may alias the two spellings.
            let canonical = root.canonicalize()?;
            assert_eq!(
                config.main_content_root().as_os_str(),
                canonical.as_os_str()
            );
            assert_eq!(config.content_dir.as_os_str(), canonical.as_os_str());
            let source = fs::metadata(&root)?;
            let resolved = fs::metadata(config.main_content_root())?;
            assert_eq!(
                (source.dev(), source.ino()),
                (resolved.dev(), resolved.ino())
            );
        }
        Ok(())
    })
}

#[test]
fn eof_during_boot_never_binds_or_publishes_ready_and_the_normal_owner_releases_its_lock()
-> Result<(), CommandFixtureError> {
    fixture(|_, data, env| {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = occupied.local_addr()?.port();
        with_failing_reader(
            || Ok(0),
            |input, reader| {
                let ready = CapturedBytes::default();
                let diagnostics = CapturedBytes::default();
                let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                let server = Arc::default();
                let ready_at_rebuild = ready.clone();
                let data_at_rebuild = data.to_owned();
                let close_failed = Arc::<AtomicBool>::default();
                let close_failed_at_stop = Arc::clone(&close_failed);
                let status = DesktopServeCommand::run_as_main(
                    &[],
                    input,
                    CommandStream::new(ready.clone()),
                    &output,
                    || InvocationInputs::capture_for(env),
                    |config, output, mut control, _| {
                        let mut config = config.clone();
                        config.port = i32::from(port);
                        let close_http = control.close_http;
                        control.close_http = Box::new(move |server| {
                            let stopped = close_http(server);
                            close_failed_at_stop.store(
                                !stopped.stop_failures.is_empty()
                                    || stopped.engine_failure.is_some(),
                                Ordering::Release,
                            );
                            stopped
                        });
                        control.start_server = Box::new(|_, _| panic!("EOF must skip start"));
                        control.initial_rebuild = Box::new(move |builder| {
                            assert!(ready_at_rebuild.bytes().is_empty());
                            reader.release_failure();
                            reader.await_end()?;
                            assert_lock_held(&data_at_rebuild)?;
                            // Only the serving owner may tear down the dependencies still needed by the scan.
                            builder.rebuild()?;
                            Ok(())
                        });
                        run_with_observed_http(&config, output, control, &server)
                    },
                    HttpServerControl::default(),
                );
                let diagnostics = diagnostics.text()?;
                assert_eq!(status, 0, "{diagnostics}");
                assert!(!close_failed.load(Ordering::Acquire));
                assert!(ready.bytes().is_empty());
                assert!(!diagnostics.contains(NONCE));
                assert_observed_drain(&server, data)?;
                Ok(())
            },
        )
    })
}

#[test]
fn ordinary_installed_hook_before_default_start_refuses_resurrection_after_complete_cleanup()
-> Result<(), CommandFixtureError> {
    fixture(|_, data, env| {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = occupied.local_addr()?;
        let mut config = managed_config(&InvocationInputs::capture_for(env)?)?;
        config.port = i32::from(address.port());
        let output = managed_command_output(CommandStream::new(io::sink()));
        let logs = LogCapture::new(tracing::Level::INFO, None);
        let dispatch = tracing::Dispatch::new(logs.clone());
        let closes = Arc::new(Mutex::new(Vec::new()));
        let record = |name| {
            let closes = Arc::clone(&closes);
            move || closes.lock().expect("close receipts").push(name)
        };
        let http = record("http");
        let watcher = record("watcher");
        let driver = record("driver");
        let search = record("search");
        let stop = ServerRunControl::default();
        let control = ServerRunControl {
            arm: Some(Box::new(|latch| {
                // Record the stop at arm time so the running owner sees it before default start.
                let _ = latch.request(StopCause::Signal(rustix::process::Signal::TERM.as_raw()));
            })),
            start_server: Box::new(|_, _| panic!("an armed stop must skip start")),
            close_http: Box::new(move |server| {
                http();
                (stop.close_http)(server)
            }),
            close_watcher: Box::new(move |handle| {
                watcher();
                (stop.close_watcher)(handle)
            }),
            close_driver: Box::new(move |database| {
                driver();
                (stop.close_driver)(database)
            }),
            close_search: Box::new(move |database| {
                search();
                (stop.close_search)(database)
            }),
            ..ServerRunControl::default()
        };
        let observed = Arc::default();
        let outcome = tracing::dispatcher::with_default(&dispatch, || {
            run_with_observed_http(&config, &output, control, &observed)
        });
        assert!(outcome.report.is_clean(), "{:?}", outcome.report.failures());
        let messages = captured(&logs);
        assert!(
            !messages
                .iter()
                .any(|(message, _)| message.starts_with("Application started in "))
        );
        assert!(
            !messages
                .iter()
                .any(|(message, _)| message.starts_with("Responding at "))
        );
        let mut names = closes.lock().expect("close receipts").clone();
        names.sort_unstable();
        assert_eq!(names, ["driver", "http", "search", "watcher"]);
        let server = observed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or("the ordinary HTTP server was never acquired")?;
        assert_managed_drain(&server, data)?;
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let refusal = server
            .start(
                runtime.handle(),
                address,
                &config.host,
                EngineFailureOwner::Join,
            )
            .expect_err("a stopped engine must refuse start");
        assert!(matches!(refusal, HttpStartError::Stopping));
        assert_eq!(refusal.to_string(), "HTTP server is stopping or stopped");
        assert!(refusal.source().is_none());
        Ok(())
    })
}

#[test]
fn recorded_stdin_failure_is_reported_after_exceptional_boot_cleanup_without_replacing_the_primary_failure()
-> Result<(), CommandFixtureError> {
    let secondary = "additional stdin bytes are forbidden in protocol v1";
    for primary_panics in [false, true] {
        fixture(|_, data, env| {
            with_reader_tail(
                WATCHDOG,
                |bytes| {
                    bytes[0] = 0;
                    Ok(1)
                },
                |input, reader| {
                    let ready = CapturedBytes::default();
                    let diagnostics = CapturedBytes::default();
                    let attempted = Arc::default();
                    let output = managed_command_output(diagnostics.observe_secondary(
                        data,
                        secondary,
                        &attempted,
                        || Ok(()),
                    ));
                    let data_at_rebuild = data.to_owned();
                    let primary = if primary_panics {
                        "primary boot fatal error"
                    } else {
                        "primary boot context"
                    };
                    let outcome = DesktopServeCommand::run(
                        &[],
                        input,
                        CommandStream::new(ready.clone()),
                        &output,
                        || InvocationInputs::capture_for(env),
                        |config, output, mut control, _| {
                            control.initial_rebuild = Box::new(move |_| {
                                reader.release_failure();
                                reader.await_end()?;
                                assert_lock_held(&data_at_rebuild)?;
                                if primary_panics {
                                    panic::panic_any(primary);
                                }
                                Err(ContextError::new(primary, "primary inner detail").into())
                            });
                            run_server(config, output, &ServerOpeners::default(), control)
                        },
                        HttpServerControl::default(),
                    );
                    let mut report = Vec::new();
                    let delivered = panic::catch_unwind(AssertUnwindSafe(|| {
                        outcome.finish(&output, &mut report)
                    }));
                    assert!(ready.bytes().is_empty());
                    probe_released_lock(data)?;
                    let report = String::from_utf8(report)?;
                    assert!(
                        attempted.load(Ordering::Acquire),
                        "the reader diagnostic must follow boot cleanup. {report}"
                    );
                    let mut expected = vec![format!("desktop-serve: {secondary}")];
                    let primary_report = if primary_panics {
                        let payload = delivered.expect_err("the boot panic must resume");
                        assert_eq!(payload.downcast_ref::<&str>(), Some(&primary));
                        format!("Construction: {primary}")
                    } else {
                        assert_eq!(delivered.expect("the boot error becomes a status"), 1);
                        expected.push(format!("desktop-serve: {primary}: primary inner detail"));
                        format!("Construction: {primary}: primary inner detail")
                    };
                    let mut reports = kt::lines(&report);
                    assert_eq!(reports.next(), Some(primary_report.as_str()));
                    let reader_report = format!("Finalization: {secondary}");
                    assert_eq!(reports.next(), Some(reader_report.as_str()));
                    assert!(!reports.any(|line| line == reader_report));
                    let diagnostics = diagnostics.text()?;
                    assert_eq!(desktop_lines(&diagnostics), expected);
                    assert!(!diagnostics.contains(NONCE));
                    Ok(())
                },
            )
        })?;
    }
    Ok(())
}

#[test]
fn boot_and_bind_failures_publish_no_ready_and_release_acquired_resources()
-> Result<(), CommandFixtureError> {
    fixture(|_, data, env| {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = occupied.local_addr()?.port();
        for fail_bind in [false, true] {
            with_reader_tail(
                Duration::from_secs(10),
                |_| Ok(0),
                |input, _| {
                    let ready = CapturedBytes::default();
                    let status = DesktopServeCommand::run_as_main(
                        &[],
                        input,
                        CommandStream::new(ready.clone()),
                        &managed_command_output(CommandStream::new(io::sink())),
                        || InvocationInputs::capture_for(env.clone()),
                        |config, output, mut control, _| {
                            let mut config = config.clone();
                            if fail_bind {
                                config.port = i32::from(port);
                            }
                            let ready = ready.clone();
                            control.initial_rebuild = Box::new(move |builder| {
                                assert!(ready.bytes().is_empty());
                                if !fail_bind {
                                    return Err(io::Error::other("injected boot failure").into());
                                }
                                builder.rebuild()?;
                                Ok(())
                            });
                            let outcome =
                                run_server(&config, output, &ServerOpeners::default(), control);
                            let primary = match &outcome.primary {
                                Some((RunFailureSource::Boot, LifecycleFailure::Error(error))) => {
                                    error
                                }
                                _ => panic!("missing startup owner failure: {outcome:?}"),
                            };
                            if fail_bind {
                                assert!(
                                    matches!(
                                        primary.downcast_ref::<HttpStartError>(),
                                        Some(HttpStartError::Bind(error))
                                            if error.kind() == io::ErrorKind::AddrInUse
                                    ),
                                    "{primary:?}"
                                );
                            } else {
                                assert_eq!(primary.to_string(), "injected boot failure");
                            }
                            outcome
                        },
                        HttpServerControl::default(),
                    );
                    assert_eq!(status, 1);
                    assert!(ready.bytes().is_empty());
                    probe_released_lock(data)?;
                    Ok(())
                },
            )?;
        }
        // An unowned startup failure must never reach the next engine in this process.
        with_failing_reader(
            || Ok(0),
            |input, reader| {
                let ready = CapturedBytes::default();
                let stdout = ready.after_ready(move |_| {
                    reader.release_failure();
                    Ok(())
                });
                let diagnostics = CapturedBytes::default();
                let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                let status = DesktopServeCommand::run_as_main(
                    &[],
                    input,
                    stdout,
                    &output,
                    || InvocationInputs::capture_for(env),
                    |config, output, control, _| {
                        run_server(config, output, &ServerOpeners::default(), control)
                    },
                    HttpServerControl::default(),
                );
                assert_eq!(status, 0, "{}", diagnostics.text()?);
                assert!(!ready.bytes().is_empty());
                Ok(())
            },
        )
    })
}

#[test]
fn failed_ready_output_drains_the_actual_server_and_releases_its_lock()
-> Result<(), CommandFixtureError> {
    fixture(|_, data, env| {
        with_failing_reader(
            || Ok(0),
            |input, _| {
                let diagnostics = CapturedBytes::default();
                let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                let status = DesktopServeCommand::run_as_main(
                    &[],
                    input,
                    CommandStream::new(BrokenReadyOutput),
                    &output,
                    || InvocationInputs::capture_for(env),
                    |config, output, control, _| {
                        run_server(config, output, &ServerOpeners::default(), control)
                    },
                    HttpServerControl::default(),
                );
                let diagnostics = diagnostics.text()?;
                assert_eq!(status, 1, "{diagnostics}");
                assert!(diagnostics.contains("ready output failed"), "{diagnostics}");
                probe_released_lock(data)?;
                Ok(())
            },
        )
    })
}

struct BrokenReadyOutput;

impl Write for BrokenReadyOutput {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("injected stdout failure"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn installed_shutdown_hook_releases_the_stdin_park_and_reaches_the_main_finally()
-> Result<(), CommandFixtureError> {
    fixture(|_, data, env| {
        with_failing_reader(
            || Ok(0),
            |input, _| {
                let ready = CapturedBytes::default();
                let diagnostics = CapturedBytes::default();
                let output = managed_command_output(CommandStream::new(diagnostics.clone()));
                let status = DesktopServeCommand::run_as_main(
                    &[],
                    input,
                    CommandStream::new(ready.clone()),
                    &output,
                    || InvocationInputs::capture_for(env),
                    |config, output, mut control, _| {
                        let armed = Arc::new(OnceLock::new());
                        let publish_arm = Arc::clone(&armed);
                        let arm = control.arm.take();
                        control.arm = Some(Box::new(move |latch| {
                            if let Some(arm) = &arm {
                                arm(Arc::clone(&latch));
                            }
                            let _ = publish_arm.set(latch);
                        }));
                        let publish_ready = control.on_ready.take();
                        let ready = ready.clone();
                        control.on_ready = Some(Box::new(move |server, bound| {
                            if let Some(publish_ready) = &publish_ready {
                                publish_ready(server, bound)?;
                            }
                            let frame = ready.bytes();
                            let version = primitive_content(&frame, &[], "version")?;
                            assert_eq!(PlainbaseConfig::VERSION, version);
                            let instance = primitive_content(&frame, &[], "instanceId")?;
                            assert!(
                                instance.len() == 64
                                    && instance.bytes().all(|byte| {
                                        byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                                    })
                            );
                            let port = primitive_content(&frame, &[], "port")?;
                            let port = u16::try_from(
                                kt::to_int_or_null(&port).ok_or("invalid ready port")?,
                            )?;
                            let host = format!("Host: 127.0.0.1:{port}");
                            assert!(
                                native_head(port, "GET", "/healthz", &[&host])?.contains("200 OK")
                            );
                            assert!(
                                native_head(port, "GET", "/healthz", &["Host: hostile.invalid"])?
                                    .contains("421")
                            );
                            let other_port = if port == u16::MAX { port - 1 } else { port + 1 };
                            let origin = format!("Origin: http://127.0.0.1:{other_port}");
                            assert!(
                                native_head(
                                    port,
                                    "POST",
                                    "/api/v1/admin/rescan",
                                    &[&host, &origin, "Content-Length: 1000"],
                                )?
                                .contains("403")
                            );
                            assert!(
                                native_head(port, "GET", "/api/v1/mcp", &[&host])?.contains("404")
                            );
                            // Stop only after the flushed frame and probes, while stdin is still open.
                            let latch = armed.get().ok_or("serve had not armed its stop latch")?;
                            let _ = latch
                                .request(StopCause::Signal(rustix::process::Signal::TERM.as_raw()));
                            Ok(())
                        }));
                        run_server(config, output, &ServerOpeners::default(), control)
                    },
                    HttpServerControl::default(),
                );
                assert!(!ready.bytes().is_empty(), "{}", diagnostics.text()?);
                assert_eq!(status, 0, "{}", diagnostics.text()?);
                probe_released_lock(data)?;
                Ok(())
            },
        )
    })
}

fn desktop_lines(diagnostics: &str) -> Vec<&str> {
    kt::lines(diagnostics)
        .filter(|line| line.starts_with("desktop-serve:"))
        .collect()
}

fn malformed_request_bytes() -> Vec<u8> {
    let mut bytes = request_bytes();
    bytes.insert(bytes.len() - 1, 0xc3);
    bytes
}

struct ObservedInput {
    bytes: Cursor<Vec<u8>>,
    reader: mpsc::Sender<()>,
}

impl Read for ObservedInput {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.bytes.position() == 0 && !buffer.is_empty() {
            let _ = self.reader.send(());
        }
        self.bytes.read(buffer)
    }
}

#[derive(Debug)]
struct ContextError(&'static str, io::Error);

impl ContextError {
    fn new(message: &'static str, source: &'static str) -> Self {
        Self(message, io::Error::other(source))
    }
}

impl fmt::Display for ContextError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(self.0)
    }
}

impl Error for ContextError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.1)
    }
}

#[derive(Clone, Default)]
struct CapturedBytes(Arc<Mutex<Vec<u8>>>);

impl CapturedBytes {
    fn bytes(&self) -> Vec<u8> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn text(&self) -> Result<String, std::string::FromUtf8Error> {
        String::from_utf8(self.bytes())
    }

    fn after_ready(
        &self,
        after_flush: impl FnOnce(&[u8]) -> Result<(), CommandFixtureError> + Send + 'static,
    ) -> CommandStream {
        CommandStream::new(ReadyOutput {
            bytes: self.clone(),
            after_flush: Some(after_flush),
        })
    }

    fn observe_secondary(
        &self,
        data: &Path,
        message: &str,
        attempted: &Arc<AtomicBool>,
        inject: impl Fn() -> io::Result<()> + Send + 'static,
    ) -> CommandStream {
        let expected = format!("desktop-serve: {message}\n");
        let data = data.to_owned();
        let attempted = Arc::clone(attempted);
        CommandStream::new(DiagnosticOutput {
            bytes: self.clone(),
            before_write: move |frame: &[u8]| {
                if frame == expected.as_bytes() {
                    probe_released_lock(&data)?;
                    attempted.store(true, Ordering::Release);
                    inject()?;
                }
                Ok(())
            },
        })
    }
}

impl Write for CapturedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ReadyOutput<F> {
    bytes: CapturedBytes,
    after_flush: Option<F>,
}

impl<F: FnOnce(&[u8]) -> Result<(), CommandFixtureError>> Write for ReadyOutput<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        let frame = self.bytes.bytes();
        if !frame.is_empty()
            && let Some(after_flush) = self.after_flush.take()
        {
            after_flush(&frame).map_err(io::Error::other)?;
        }
        Ok(())
    }
}

struct DiagnosticOutput<F> {
    bytes: CapturedBytes,
    before_write: F,
}

impl<F: Fn(&[u8]) -> io::Result<()>> Write for DiagnosticOutput<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (self.before_write)(bytes)?;
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn ready_port(frame: &[u8]) -> Result<u16, CommandFixtureError> {
    let ready: Value = serde_json::from_slice(frame)?;
    Ok(u16::try_from(
        ready["port"].as_u64().ok_or("missing ready port")?,
    )?)
}

fn path_text(path: &Path) -> Result<String, CommandFixtureError> {
    Ok(path
        .to_str()
        .ok_or("expected a Unicode fixture path")?
        .to_owned())
}

fn assert_lock_held(data: &Path) -> io::Result<()> {
    assert!(DataDirLock::try_acquire(data, Marker::DataDir)?.is_none());
    Ok(())
}

fn probe_released_lock(data: &Path) -> io::Result<()> {
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .expect("the owner must release the data directory lock")
        .release()
}

fn run_with_observed_http(
    config: &PlainbaseConfig,
    output: &dyn CommandOutput,
    control: ServerRunControl,
    observed: &Arc<Mutex<Option<Arc<HttpServer>>>>,
) -> RunOutcome {
    let observed = Arc::clone(observed);
    let create = control.create_http_server;
    let control = ServerRunControl {
        create_http_server: Box::new(move |config, state, frontend, sink, latch, http| {
            let server = create(config, state, frontend, sink, latch, http)?;
            *observed.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&server));
            Ok(server)
        }),
        ..control
    };
    run_server(config, output, &ServerOpeners::default(), control)
}

fn assert_observed_drain(observed: &Mutex<Option<Arc<HttpServer>>>, data: &Path) -> io::Result<()> {
    let server = observed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .ok_or_else(|| io::Error::other("the managed HTTP server was never acquired"))?;
    assert_managed_drain(&server, data)
}
