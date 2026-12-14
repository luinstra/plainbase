//! Process-level contracts of a spawned `serve` child and the CLI's signal handling.
//!
//! Runs Cargo's production CLI against disposable state and an ephemeral listener.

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
use tempfile::TempDir;

#[path = "serve_child_process/rust_only.rs"]
mod rust_only;

const PAGE_ID_FIXTURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/serve_child_process/process-page-id.txt"
));
const SIGNAL_PROBE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/serve_child_process/signal-probe.sh"
));
pub const PAGE_ID: &str = PAGE_ID_FIXTURE.trim_ascii_end();

const STDOUT_CAP: usize = 16_384;
const STDERR_CAP: usize = 65_536;
const READY_WAIT: Duration = Duration::from_secs(40);
const EXIT_WAIT: Duration = Duration::from_secs(20);
const CLEANUP_WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(10);
const BOUND_LOG: &str = "Responding at http://127.0.0.1:";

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
fn ordinary_serve_ignores_closed_stdin_and_retains_its_http_behavior() -> io::Result<()> {
    let mut child = ServeChild::new()?;
    close_file(take_stdin(&mut child)?)?;
    let port = child.normal_port()?;
    let headers = ["Host: arbitrary.invalid"];
    let health = raw_http(port, "GET", "/healthz", Some(&headers))?;
    assert!(health.contains("200 OK"), "{health}");
    assert!(health.contains("\"available\":true"), "{health}");
    assert!(
        !health.contains(child.content.to_string_lossy().as_ref()),
        "{health}"
    );
    let rescan = raw_http(port, "POST", "/api/v1/admin/rescan", Some(&headers))?;
    assert!(rescan.contains("200 OK"), "{rescan}");
    signal_owned_child(&mut child.process)?;
    assert_eq!(child.await_exit()?, 143);
    child.assert_lock_released()?;
    child.close()
}

fn take_stdin(child: &mut ServeChild) -> io::Result<ChildStdin> {
    child
        .process
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("child stdin is closed"))
}

fn raw_http(port: u16, method: &str, path: &str, headers: Option<&[&str]>) -> io::Result<String> {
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
pub struct ServeChild {
    pub content: PathBuf,
    pub data: PathBuf,
    pub process: Child,
    base: Option<TempDir>,
    normal_port: mpsc::Receiver<u16>,
    out: CapturedOutput,
    err: CapturedOutput,
    readers: Vec<JoinHandle<io::Result<()>>>,
}

impl ServeChild {
    pub fn new() -> io::Result<Self> {
        Self::spawn(&["serve"], true, None, |_| Ok(()))
    }

    fn spawn(
        argv: &[&str],
        read_stderr: bool,
        ignored_signal: Option<&str>,
        prepare_data: impl FnOnce(&std::path::Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        assert_eq!(PAGE_ID_FIXTURE.lines().count(), 1);
        let base = tempfile::Builder::new()
            .prefix("plainbase-serve-child")
            .tempdir()?;
        let working_dir = base.path().canonicalize()?;
        let content = working_dir.join("content");
        let data = working_dir.join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        prepare_data(&data)?;
        let mut readme = File::create(content.join("readme.md"))?;
        let written = write!(
            readme,
            "---\nid: {PAGE_ID}\ntitle: Readme\n---\n\n# Readme\n"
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
        let stderr = if read_stderr {
            Stdio::piped()
        } else {
            // The read end closes before the child exists, so every stderr write sees a broken pipe.
            let (reader, writer) = io::pipe()?;
            drop(reader);
            Stdio::from(writer)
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
            .stderr(stderr)
            .spawn()?;

        let (port, normal_port) = mpsc::channel();
        let mut child = Self {
            content,
            data,
            process,
            base: Some(base),
            normal_port,
            out: CapturedOutput::default(),
            err: CapturedOutput::default(),
            readers: Vec::new(),
        };
        let mut stdout = child
            .process
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        let out = Arc::clone(&child.out);
        child.readers.push(
            thread::Builder::new()
                .name("serve-test-stdout".into())
                .spawn(move || {
                    let captured = drain_stdout(&mut stdout, &out);
                    captured.and(close_file(stdout))
                })?,
        );
        if read_stderr {
            let mut stderr = child
                .process
                .stderr
                .take()
                .ok_or_else(|| io::Error::other("missing child stderr"))?;
            let err = Arc::clone(&child.err);
            child.readers.push(
                thread::Builder::new()
                    .name("serve-test-stderr".into())
                    .spawn(move || {
                        let captured = drain_stderr(&mut stderr, port, &err);
                        captured.and(close_file(stderr))
                    })?,
            );
        }
        Ok(child)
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

impl Drop for ServeChild {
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

fn drain_stdout(input: &mut impl Read, out: &CapturedOutput) -> io::Result<()> {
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
