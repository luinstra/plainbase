//! Port of `server/src/test/kotlin/com/plainbase/DesktopServeProcessTest.kt`.
//!
//! Runs Cargo's production CLI against disposable state and an ephemeral listener.

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plainbase_domain::compat;
use plainbase_fs::{DataDirLock, Marker, close_file};
use serde::Deserialize;
use serde_json::{Map, Value};
use tempfile::TempDir;

#[path = "desktop_serve_process/rust_only.rs"]
mod rust_only;

const NONCE_FIXTURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/desktop_serve/process-nonce.txt"
));
const PAGE_ID_FIXTURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/desktop_serve/process-page-id.txt"
));
const PROCESS_CASES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/desktop_serve/process-cases.json"
));
const SIGNAL_PROBE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/desktop_serve/signal-probe.sh"
));
pub const DESKTOP_NONCE: &str = NONCE_FIXTURE.trim_ascii_end();
pub const DESKTOP_PAGE_ID: &str = PAGE_ID_FIXTURE.trim_ascii_end();

const STDOUT_CAP: usize = 16_384;
const STDERR_CAP: usize = 65_536;
const READY_WAIT: Duration = Duration::from_secs(40);
const EXIT_WAIT: Duration = Duration::from_secs(20);
const CLEANUP_WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(10);
const BOUND_LOG: &str = "Responding at http://127.0.0.1:";

#[derive(Deserialize)]
struct ProcessCases {
    hosts: Vec<Vec<String>>,
    origins: Vec<Vec<String>>,
    unsafe_methods: Vec<String>,
    invalid_requests: Vec<InvalidRequest>,
    unicode_roots: Vec<String>,
}

#[derive(Deserialize)]
struct InvalidRequest {
    input: String,
    diagnostic: String,
    repeat: Option<usize>,
}

#[test]
fn should_keep_child_pipes_open_when_the_signal_only_helper_sends_term() -> io::Result<()> {
    let base = tempfile::Builder::new()
        .prefix("plainbase-signal-probe")
        .tempdir()?;
    let (read, write) = io::pipe()?;
    let stderr = write.try_clone()?;
    let (ready, first_line) = mpsc::channel();
    let (finished, output) = mpsc::channel();
    let reader = thread::Builder::new()
        .name("signal-probe-stdout".into())
        .spawn(move || {
            let mut input = BufReader::new(read);
            let captured: io::Result<_> = (|| {
                let mut lines = (&mut input).lines();
                let first = lines
                    .next()
                    .transpose()?
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
                let _ = ready.send(first.clone());
                let second = lines
                    .next()
                    .transpose()?
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
                let extra = lines.next().transpose()?;
                Ok(([first, second], extra))
            })();
            let _ = finished.send(captured);
            close_file(input.into_inner())
        })?;
    let started = Command::new("/bin/sh")
        .args(["-c", SIGNAL_PROBE])
        .current_dir(base.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::from(write))
        .stderr(Stdio::from(stderr))
        .spawn();
    let mut process = match started {
        Ok(process) => process,
        Err(error) => {
            let _ = join_reader(reader);
            return Err(error);
        }
    };

    let observed = (|| {
        let ready = first_line
            .recv_timeout(CLEANUP_WAIT)
            .map_err(io::Error::other)?;
        if ready != "READY" {
            return Err(io::Error::other(format!(
                "expected READY, received {ready:?}"
            )));
        }
        signal_owned_child(&mut process)?;
        let stdin = process
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("missing probe stdin"))?;
        stdin.write_all(b"signal-probe-marker\n")?;
        stdin.flush()?;
        let captured = output
            .recv_timeout(CLEANUP_WAIT)
            .map_err(io::Error::other)??;
        let status = poll_exit(&mut process, CLEANUP_WAIT)?.ok_or(io::ErrorKind::TimedOut)?;
        Ok((captured, status))
    })();

    // An already-closed pipe must not prevent reaping the child and joining the reader.
    let _ = process.stdin.take().map(close_file);
    let stopped = match poll_exit(&mut process, CLEANUP_WAIT) {
        Ok(Some(_)) => Ok(()),
        _ => {
            let _ = process.kill();
            poll_exit(&mut process, CLEANUP_WAIT).and_then(|status| {
                status
                    .map(|_| ())
                    .ok_or_else(|| io::ErrorKind::TimedOut.into())
            })
        }
    };
    let joined = join_reader(reader);
    let ((lines, extra), status) =
        observed.and_then(|result| stopped.and(joined).map(|()| result))?;
    assert_eq!(lines, ["READY", "signal-probe-marker"]);
    assert_eq!(extra, None);
    assert_eq!(status.code(), Some(0));
    Ok(())
}

#[test]
fn managed_child_echoes_its_bound_identity_and_eof_releases_the_data_dir_lock() -> io::Result<()> {
    let mut child = DesktopChild::new("content", "desktop-serve")?;
    child.request()?;
    let ready = child.ready()?;
    assert_eq!(primitive_content(&ready, "type")?, "ready");
    assert_eq!(primitive_content(&ready, "protocol")?, "1");
    assert_eq!(primitive_content(&ready, "nonce")?, DESKTOP_NONCE);
    assert_eq!(
        compat::to_long_or_null(&primitive_content(&ready, "pid")?),
        Some(i64::from(child.process.id()))
    );
    assert_eq!(
        primitive_content(&ready, "root")?,
        child.content.canonicalize()?.display().to_string()
    );
    assert_eq!(
        primitive_content(&ready, "dataDir")?,
        child.data.canonicalize()?.display().to_string()
    );
    let port = ready_port(&ready)?;
    assert!(port > 0);
    assert_eq!(
        primitive_content(&ready, "origin")?,
        format!("http://127.0.0.1:{port}")
    );

    let health = desktop_http(port, "GET", "/healthz", None)?;
    assert!(health.contains("200 OK"), "{health}");
    let instance = primitive_content(&ready, "instanceId")?;
    assert!(
        compat::lowercase(&health).contains(&format!("x-plainbase-instance: {instance}")),
        "{health}"
    );
    assert!(health.contains("\"available\":true"), "{health}");
    assert!(
        !health.contains(child.content.to_string_lossy().as_ref()),
        "{health}"
    );
    assert!(DataDirLock::try_acquire(&child.data, Marker::DataDir)?.is_none());

    close_file(take_stdin(&mut child)?)?;
    assert_eq!(child.await_exit()?, 0);
    child.assert_lock_released()?;
    assert_eq!(child.stdout_tail(), "");
    child.close()
}

#[test]
fn managed_child_rejects_wrong_raw_host_and_unsafe_origin_before_any_request_body_or_mutation()
-> io::Result<()> {
    let cases = process_cases()?;
    let mut child = DesktopChild::new("content", "desktop-serve")?;
    child.request()?;
    let port = ready_port(&child.ready()?)?;
    let origin = format!("http://127.0.0.1:{port}");
    let host = format!("Host: 127.0.0.1:{port}");
    let wrong_port = if port == u16::MAX { port - 1 } else { port + 1 };
    let assert_reply =
        |method: &str, route: &str, headers: Option<&[&str]>, expected: &str| -> io::Result<()> {
            let reply = desktop_http(port, method, route, headers)?;
            assert!(
                reply.contains(expected),
                "{method} {route} {headers:?}: {reply}"
            );
            Ok(())
        };

    assert_eq!(cases.hosts.len(), 5);
    for headers in cases.hosts {
        let headers: Vec<_> = headers
            .iter()
            .map(|header| header.replace("{port}", &port.to_string()))
            .collect();
        let headers: Vec<_> = headers.iter().map(String::as_str).collect();
        assert_reply("GET", "/healthz", Some(headers.as_slice()), "421")?;
    }
    // Forwarded authority can neither bypass a bad raw Host nor poison a good one.
    assert_reply(
        "GET",
        "/healthz",
        Some(&[
            "Host: evil.invalid",
            &format!("X-Forwarded-Host: 127.0.0.1:{port}"),
        ]),
        "421",
    )?;
    assert_reply(
        "GET",
        "/healthz",
        Some(&[&host, "Forwarded: host=evil.invalid"]),
        "200 OK",
    )?;

    let readme = child.content.join("readme.md");
    let before = fs::read(&readme)?;
    let assets = format!("/api/v1/pages/{DESKTOP_PAGE_ID}/assets");
    assert_eq!(cases.origins.len(), 8);
    for headers in cases.origins {
        let headers: Vec<_> = headers
            .iter()
            .map(|header| {
                header
                    .replace("{port}", &port.to_string())
                    .replace("{wrong_port}", &wrong_port.to_string())
                    .replace("{origin}", &origin)
            })
            .collect();
        let mut request_headers = vec![host.as_str(), "Content-Length: 9999"];
        request_headers.extend(headers.iter().map(String::as_str));
        for route in ["/api/v1/admin/rescan", "/api/v1/admin/reindex", &assets] {
            // Withhold the declared body so refusal has to arrive before the receive completes.
            assert_reply("POST", route, Some(request_headers.as_slice()), "403")?;
        }
    }
    assert_reply(
        "POST",
        "/api/v1/admin/rescan",
        Some(&["Host: evil.invalid", "Content-Length: 9999"]),
        "421",
    )?;
    assert_eq!(cases.unsafe_methods.len(), 8);
    for method in cases.unsafe_methods {
        assert_reply(&method, "/healthz", None, "403")?;
    }
    assert_eq!(fs::read(&readme)?, before);
    let mut entries = fs::read_dir(&child.content)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort();
    assert_eq!(entries, ["readme.md"]);
    for action in ["rescan", "reindex"] {
        assert_reply(
            "POST",
            &format!("/api/v1/admin/{action}"),
            Some(&[&host, &format!("Origin: {origin}")]),
            "200 OK",
        )?;
    }
    assert_reply("GET", "/api/v1/mcp", None, "404")?;
    child.close()
}

#[test]
fn sigterm_exits_a_ready_managed_child_while_its_stdin_remains_open_and_releases_its_lock()
-> io::Result<()> {
    let mut child = DesktopChild::new("content", "desktop-serve")?;
    child.request()?;
    child.ready()?;
    signal_owned_child(&mut child.process)?;
    assert_eq!(child.await_exit()?, 143);
    child.assert_lock_released()?;
    child.close()
}

#[test]
fn managed_command_refuses_malformed_bounded_input_and_early_eof_before_creating_application_state()
-> io::Result<()> {
    let cases = process_cases()?.invalid_requests;
    assert_eq!(cases.len(), 6);
    for case in cases {
        let mut child = DesktopChild::new("content", "desktop-serve")?;
        let input = case
            .input
            .replace("{nonce}", DESKTOP_NONCE)
            .repeat(case.repeat.unwrap_or(1));
        let mut stdin = take_stdin(&mut child)?;
        let sent = stdin.write_all(input.as_bytes());
        sent.and(close_file(stdin))?;
        let code = child.await_exit()?;
        let stderr = child.stderr();
        assert_eq!(code, 1, "{stderr}");
        assert!(
            stderr.contains(&case.diagnostic),
            "expected {:?}: {stderr}",
            case.diagnostic
        );
        assert!(!child.data.join("plainbase.db").exists());
        assert_eq!(child.stdout_tail(), "");
        child.close()?;
    }
    Ok(())
}

#[test]
fn additional_stdin_bytes_after_ready_fail_the_protocol_and_release_ownership() -> io::Result<()> {
    let mut child = DesktopChild::new("content", "desktop-serve")?;
    child.request()?;
    child.ready()?;
    let stdin = child
        .process
        .stdin
        .as_mut()
        .ok_or_else(|| io::Error::other("child stdin is closed"))?;
    stdin.write_all(&[1])?;
    stdin.flush()?;
    assert_eq!(child.await_exit()?, 1);
    let stderr = child.stderr();
    assert!(stderr.contains("additional stdin"), "{stderr}");
    child.assert_lock_released()?;
    child.close()
}

#[test]
fn stdout_failure_and_data_dir_contention_cannot_leave_an_owned_backend_running() -> io::Result<()>
{
    let mut child = DesktopChild::with_closed_stdout()?;
    child.request()?;
    assert_eq!(child.await_exit()?, 1);
    child.assert_lock_released()?;
    child.close()?;

    let mut child = DesktopChild::new("content", "desktop-serve")?;
    let lock = DataDirLock::try_acquire(&child.data, Marker::DataDir)?
        .ok_or_else(|| io::Error::other("fixture could not acquire DATA_DIR lock"))?;
    child.request()?;
    assert_eq!(child.await_exit()?, 1);
    let stderr = child.stderr();
    assert!(stderr.contains("another Plainbase process"), "{stderr}");
    assert!(!child.data.join("plainbase.db").exists());
    lock.release()?;
    child.assert_lock_released()?;
    child.close()
}

#[test]
fn real_subprocess_round_trips_nfd_and_nfc_root_identity_without_an_invented_normalization_rule()
-> io::Result<()> {
    let names = process_cases()?.unicode_roots;
    assert_eq!(names.len(), 2);
    for name in names {
        let mut child = DesktopChild::new(&name, "desktop-serve")?;
        child.request()?;
        // The filesystem supplies the canonical spelling for both Unicode forms.
        assert_eq!(
            primitive_content(&child.ready()?, "root")?,
            child.content.canonicalize()?.display().to_string()
        );
        child.close()?;
    }
    Ok(())
}

#[test]
fn ordinary_serve_ignores_closed_stdin_and_retains_its_http_behavior() -> io::Result<()> {
    let mut child = DesktopChild::new("content", "serve")?;
    close_file(take_stdin(&mut child)?)?;
    let port = child.normal_port()?;
    let headers = ["Host: arbitrary.invalid"];
    let health = desktop_http(port, "GET", "/healthz", Some(&headers))?;
    assert!(health.contains("200 OK"), "{health}");
    let rescan = desktop_http(port, "POST", "/api/v1/admin/rescan", Some(&headers))?;
    assert!(rescan.contains("200 OK"), "{rescan}");
    signal_owned_child(&mut child.process)?;
    assert_eq!(child.await_exit()?, 143);
    child.assert_lock_released()?;
    child.close()
}

fn process_cases() -> io::Result<ProcessCases> {
    Ok(serde_json::from_str(PROCESS_CASES)?)
}

fn take_stdin(child: &mut DesktopChild) -> io::Result<ChildStdin> {
    child
        .process
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("child stdin is closed"))
}

fn primitive_content<'a>(frame: &'a Map<String, Value>, key: &str) -> io::Result<Cow<'a, str>> {
    match frame.get(key) {
        Some(Value::String(text)) => Ok(Cow::Borrowed(text)),
        Some(Value::Number(number)) => Ok(Cow::Owned(number.to_string())),
        Some(Value::Bool(true)) => Ok(Cow::Borrowed("true")),
        Some(Value::Bool(false)) => Ok(Cow::Borrowed("false")),
        Some(Value::Null) => Ok(Cow::Borrowed("null")),
        _ => Err(io::Error::other(format!(
            "ready frame needs a primitive {key}"
        ))),
    }
}

fn ready_port(frame: &Map<String, Value>) -> io::Result<u16> {
    compat::to_int_or_null(&primitive_content(frame, "port")?)
        .and_then(|port| u16::try_from(port).ok())
        .ok_or_else(|| io::Error::other("ready frame port is not a socket port"))
}

fn desktop_http(
    port: u16,
    method: &str,
    path: &str,
    headers: Option<&[&str]>,
) -> io::Result<String> {
    const RESPONSE_LIMIT: usize = 16_384;

    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(CLEANUP_WAIT))?;
    let host = format!("Host: 127.0.0.1:{port}");
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    for header in headers.unwrap_or(&[&host]) {
        request.push_str(header);
        request.push_str("\r\n");
    }
    request.push_str("Connection: close\r\n\r\n");
    socket.write_all(request.as_bytes())?;
    socket.flush()?;

    let mut input = BufReader::new(socket).take(RESPONSE_LIMIT as u64);
    let mut response = Vec::new();
    while response.len() < RESPONSE_LIMIT && !response.ends_with(b"\r\n\r\n") {
        if input.read_until(b'\n', &mut response)? == 0 {
            return Err(io::Error::other(format!(
                "connection ended before response: {}",
                compat::decode_to_string(&response)
            )));
        }
    }

    let head = compat::decode_to_string(&response);
    if method == "GET" && path == "/healthz" && head.contains("200 OK") {
        let length = head.split("\r\n").find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            (name.eq_ignore_ascii_case("content-length")
                && !value.is_empty()
                && value.bytes().all(|byte| byte.is_ascii_digit()))
            .then_some(value)
        });
        let available = RESPONSE_LIMIT - response.len();
        let length = length
            .map(str::parse::<i32>)
            .transpose()
            .map_err(io::Error::other)?;
        let remaining = length.map_or(available, |value| value as usize);
        if remaining > available {
            return Err(io::Error::other("response body exceeds test limit"));
        }
        input.take(remaining as u64).read_to_end(&mut response)?;
        return Ok(compat::decode_to_string(&response));
    }
    Ok(head)
}

/// Sends TERM to the owned PID without closing or taking any of its pipes.
pub fn signal_owned_child(process: &mut Child) -> io::Result<()> {
    send_signal(process, "TERM")
}

fn send_signal(process: &mut Child, signal: &str) -> io::Result<()> {
    if process.try_wait()?.is_some() {
        return Err(io::Error::other("owned child has already exited"));
    }
    let status = Command::new("/bin/kill")
        .args([&format!("-{signal}"), &process.id().to_string()])
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "could not send {signal} to owned child: {status}"
        )));
    }
    Ok(())
}

#[derive(Debug)]
pub struct DesktopChild {
    pub content: PathBuf,
    pub data: PathBuf,
    pub process: Child,
    base: Option<TempDir>,
    first_line: mpsc::Receiver<io::Result<String>>,
    normal_port: mpsc::Receiver<u16>,
    out: CapturedOutput,
    err: CapturedOutput,
    readers: Vec<JoinHandle<io::Result<()>>>,
}

impl DesktopChild {
    pub fn new(content_name: &str, command: &str) -> io::Result<Self> {
        Self::spawn(content_name, &[command], true, true, None, |_| Ok(()))
    }

    /// Starts the child with a broken stdout pipe for the ready-publication failure case.
    pub fn with_closed_stdout() -> io::Result<Self> {
        Self::spawn("content", &["desktop-serve"], false, true, None, |_| Ok(()))
    }

    fn spawn(
        content_name: &str,
        argv: &[&str],
        read_stdout: bool,
        read_stderr: bool,
        ignored_signal: Option<&str>,
        prepare_data: impl FnOnce(&std::path::Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        assert_eq!(NONCE_FIXTURE.lines().count(), 1);
        assert_eq!(PAGE_ID_FIXTURE.lines().count(), 1);
        let base = tempfile::Builder::new()
            .prefix("plainbase-desktop-child")
            .tempdir()?;
        let working_dir = base.path().canonicalize()?;
        let content = working_dir.join(content_name);
        let data = working_dir.join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        prepare_data(&data)?;
        let mut readme = File::create(content.join("readme.md"))?;
        let written = write!(
            readme,
            "---\nid: {DESKTOP_PAGE_ID}\ntitle: Readme\n---\n\n# Readme\n"
        );
        written.and(close_file(readme))?;

        let executable = env!("CARGO_BIN_EXE_plainbase");
        let mut invocation = match ignored_signal {
            Some(signal) => {
                let mut shell = Command::new("/bin/sh");
                shell.args([
                    "-c",
                    rust_only::INHERIT_IGNORED,
                    "ignored-signal",
                    signal,
                    executable,
                ]);
                shell
            }
            None => Command::new(executable),
        };
        let process = invocation
            .args(argv)
            .current_dir(&working_dir)
            .env_clear()
            .envs([
                ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin"),
                ("LANG", "en_US.UTF-8"),
                ("PLAINBASE_HOST", "127.0.0.1"),
                ("PLAINBASE_PORT", "0"),
                ("PLAINBASE_AUTH_MODE", "off"),
                ("PLAINBASE_GIT_ENABLED", "false"),
                ("PLAINBASE_STORAGE_BACKEND", "local"),
                ("PLAINBASE_LOG_LEVEL", "INFO"),
            ])
            .env("TMPDIR", &working_dir)
            .env("CONTENT_DIR", &content)
            .env("DATA_DIR", &data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let (line, first_line) = mpsc::channel();
        let (port, normal_port) = mpsc::channel();
        let mut child = Self {
            content,
            data,
            process,
            base: Some(base),
            first_line,
            normal_port,
            out: CapturedOutput::default(),
            err: CapturedOutput::default(),
            readers: Vec::new(),
        };
        let stdout = child
            .process
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        if read_stdout {
            let out = Arc::clone(&child.out);
            child.readers.push(
                thread::Builder::new()
                    .name("desktop-test-stdout".into())
                    .spawn(move || {
                        let mut stdout = BufReader::new(stdout);
                        let captured = drain_stdout(&mut stdout, line, &out);
                        captured.and(close_file(stdout.into_inner()))
                    })?,
            );
        } else {
            close_file(stdout)?;
        }
        let mut stderr = child
            .process
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("missing child stderr"))?;
        if read_stderr {
            let err = Arc::clone(&child.err);
            child.readers.push(
                thread::Builder::new()
                    .name("desktop-test-stderr".into())
                    .spawn(move || {
                        let captured = drain_stderr(&mut stderr, port, &err);
                        captured.and(close_file(stderr))
                    })?,
            );
        } else {
            close_file(stderr)?;
        }
        Ok(child)
    }

    pub fn request(&mut self) -> io::Result<()> {
        let stdin = self
            .process
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("child stdin is closed"))?;
        writeln!(stdin, "{{\"protocol\":1,\"nonce\":\"{DESKTOP_NONCE}\"}}")?;
        stdin.flush()
    }

    pub fn ready(&self) -> io::Result<Map<String, Value>> {
        let line = self.first_line.recv_timeout(READY_WAIT).map_err(|error| {
            io::Error::other(format!("no ready line ({error}): {}", self.stderr()))
        })??;
        if line.is_empty() {
            return Err(io::Error::other(format!(
                "no ready line: {}",
                self.stderr()
            )));
        }
        Ok(serde_json::from_str(&line)?)
    }

    pub fn normal_port(&self) -> io::Result<u16> {
        self.normal_port.recv_timeout(READY_WAIT).map_err(|error| {
            io::Error::other(format!(
                "no ordinary serve port ({error}): {}",
                self.stderr()
            ))
        })
    }

    pub fn await_exit(&mut self) -> io::Result<i32> {
        let status = self.wait_for_exit(EXIT_WAIT)?;
        self.join_readers()?;
        status.code().ok_or_else(|| {
            io::Error::other(format!("child ended with {status}: {}", self.stderr()))
        })
    }

    pub fn stdout_tail(&self) -> String {
        captured_text(&self.out)
    }

    pub fn stderr(&self) -> String {
        captured_text(&self.err)
    }

    pub fn assert_lock_released(&self) -> io::Result<()> {
        DataDirLock::try_acquire(&self.data, Marker::DataDir)?
            .ok_or_else(|| io::Error::other("child retained DATA_DIR lock"))?
            .release()
    }

    pub fn close(mut self) -> io::Result<()> {
        self.cleanup()
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> io::Result<ExitStatus> {
        poll_exit(&mut self.process, timeout)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("child failed to exit: {}", self.stderr()),
            )
        })
    }

    fn join_readers(&mut self) -> io::Result<()> {
        let mut result = Ok(());
        for reader in self.readers.drain(..) {
            result = result.and(join_reader(reader));
        }
        result
    }

    fn cleanup(&mut self) -> io::Result<()> {
        let closed = self.process.stdin.take().map_or(Ok(()), close_file);
        let stopped = self.wait_for_exit(EXIT_WAIT).or_else(|_| {
            let _ = self.process.kill();
            self.wait_for_exit(CLEANUP_WAIT)
        });
        let drained = self.join_readers();
        if stopped.is_err()
            && let Some(base) = self.base.take()
        {
            // Leave the directory available for diagnosis if the owned child could not be reaped.
            let _ = base.keep();
        }
        stopped.and(closed).and(drained)
    }
}

fn poll_exit(process: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        let status = process.try_wait()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if status.is_some() || remaining.is_zero() {
            return Ok(status);
        }
        thread::sleep(remaining.min(POLL));
    }
}

fn join_reader(reader: JoinHandle<io::Result<()>>) -> io::Result<()> {
    let deadline = Instant::now() + CLEANUP_WAIT;
    while !reader.is_finished() && Instant::now() < deadline {
        thread::sleep(POLL);
    }
    if reader.is_finished() {
        reader
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("child output reader panicked")))
    } else {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "child output reader did not end",
        ))
    }
}

impl Drop for DesktopChild {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

type CapturedOutput = Arc<Mutex<Vec<u8>>>;

fn captured_text(output: &CapturedOutput) -> String {
    compat::decode_to_string(&output.lock().unwrap_or_else(PoisonError::into_inner))
}

fn retain(output: &CapturedOutput, bytes: &[u8], cap: usize) {
    let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
    let count = bytes.len().min(cap - output.len());
    output.extend_from_slice(&bytes[..count]);
}

fn drain_stdout(
    input: &mut impl Read,
    first_line: mpsc::Sender<io::Result<String>>,
    out: &CapturedOutput,
) -> io::Result<()> {
    let mut bytes = [0; 1];
    let mut line = Vec::new();
    let first = loop {
        match input.read(&mut bytes) {
            Ok(0) => break Ok(String::new()),
            Ok(_) if line.len() == STDOUT_CAP => {
                break Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ready line too large",
                ));
            }
            Ok(_) if bytes[0] == b'\n' => break Ok(compat::decode_to_string(&line)),
            Ok(_) => line.push(bytes[0]),
            Err(error) => break Err(error),
        }
    };
    let failed = first.is_err();
    let _ = first_line.send(first);
    if failed {
        return Ok(());
    }

    let mut buffer = [0; 4096];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        retain(out, &buffer[..count], STDOUT_CAP);
    }
}

fn drain_stderr(
    input: &mut impl Read,
    normal_port: mpsc::Sender<u16>,
    err: &CapturedOutput,
) -> io::Result<()> {
    let mut normal_port = Some(normal_port);
    let mut buffer = [0; 4096];
    loop {
        let count = input.read(&mut buffer)?;
        retain(err, &buffer[..count], STDERR_CAP);
        if normal_port.is_some()
            && let Some(port) = captured_text(err)
                .split(BOUND_LOG)
                .skip(1)
                .find_map(|tail| {
                    let digits = tail.split(|ch: char| !ch.is_ascii_digit()).next()?;
                    // Wait for the delimiter when a pipe read may have split the port number.
                    (digits.len() < tail.len() || count == 0)
                        .then(|| digits.parse().ok())
                        .flatten()
                })
            && let Some(send) = normal_port.take()
        {
            let _ = send.send(port);
        }
        if count == 0 {
            return Ok(());
        }
    }
}
