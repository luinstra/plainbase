//! Local-mode decisions: where the server is, whether it is Plainbase, what the window may load, the
//! first-run configuration, and the life of the server the app starts. Only std and plainbase-config,
//! so none of it needs the Tauri runtime.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_config::{
    ConfigBootInspector, ConfigLoader, InvocationInputs, PlainbaseConfig, StorageBackend,
    resolve_bind_address, resolve_state_paths,
};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;
use tauri::Url;
use tempfile::NamedTempFile;

const OPERATOR_FILE: &str = "plainbase.toml";
const LEGACY_OPERATOR_FILE: &str = "plainbase.conf";
const PROBE_DEADLINE: Duration = Duration::from_secs(3);
const PROBE_RESPONSE_CAP: usize = 1 << 20;
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const REAP_INTERVAL: Duration = Duration::from_millis(50);
const TAIL_LINES: usize = 200;
const LINE_CAP: usize = 4096;
const EOF_WAIT: Duration = Duration::from_secs(2);

/// The local server as the app probes and loads it, and as `serve` is told to bind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    /// The resolved address, with a wildcard host replaced by its family's loopback.
    pub addr: SocketAddr,
    pub url: Url,
    /// The configured host, unchanged, so bind admission and cookie security match `serve`.
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Plainbase,
    /// Nothing is listening.
    Refused,
    /// Something answered that is not Plainbase, or nothing answered in time.
    Other,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    Remote(Url),
    Error(String),
    FirstRun,
    Attach(Local),
    Spawn(Local),
}

/// Decides one launch. A remote URL never falls back to local, and the port is probed at most once.
pub fn plan_start(
    remote: Option<Url>,
    load: impl FnOnce() -> Result<PlainbaseConfig, String>,
    first_run: impl FnOnce(&PlainbaseConfig) -> bool,
    probe: impl FnOnce(SocketAddr) -> Probe,
) -> Start {
    if let Some(url) = remote {
        return Start::Remote(url);
    }
    let config = match load() {
        Ok(config) => config,
        Err(message) => return Start::Error(message),
    };
    let local = match origin(&config) {
        Ok(local) => local,
        Err(message) => return Start::Error(message),
    };
    match probe(local.addr) {
        Probe::Plainbase => Start::Attach(local),
        Probe::Refused if first_run(&config) => Start::FirstRun,
        Probe::Refused => Start::Spawn(local),
        // Spawning would only fail to bind, and only after indexing the whole corpus.
        Probe::Other => Start::Error(format!(
            "Port {} is held by something that did not answer as Plainbase. To use another port, \
             write both port and contentDir in {}. A set PLAINBASE_PORT overrides the file.",
            local.port,
            config.data_dir.join(OPERATOR_FILE).display()
        )),
    }
}

/// Resolves the configured host and port as `serve` resolves its bind address.
pub fn origin(config: &PlainbaseConfig) -> Result<Local, String> {
    let port = u16::try_from(config.port)
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| format!("port must be between 1 and 65535, not {}", config.port))?;
    let resolved = resolve_bind_address(config)
        .map_err(|error| format!("cannot resolve host {}: {error}", config.host))?;
    let addr = match resolved {
        SocketAddr::V4(v4) if v4.ip().is_unspecified() => (Ipv4Addr::LOCALHOST, port).into(),
        SocketAddr::V6(v6) if v6.scope_id() != 0 => {
            return Err(format!(
                "host {} needs an IPv6 scope, which a URL cannot carry",
                config.host
            ));
        }
        SocketAddr::V6(v6) if v6.ip().is_unspecified() => (Ipv6Addr::LOCALHOST, port).into(),
        addr => addr,
    };
    let url = Url::parse(&format!("http://{addr}/")).map_err(|error| error.to_string())?;
    Ok(Local {
        addr,
        url,
        host: config.host.clone(),
        port,
    })
}

/// Asks `addr` for `/healthz` within one 3 s deadline that covers the connect and every read.
pub fn healthz(addr: SocketAddr) -> Probe {
    let deadline = Instant::now() + PROBE_DEADLINE;
    match TcpStream::connect_timeout(&addr, PROBE_DEADLINE) {
        Ok(mut stream) => match exchange(&mut stream, addr, deadline) {
            Some(response) if is_plainbase(&response) => Probe::Plainbase,
            _ => Probe::Other,
        },
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => Probe::Refused,
        Err(_) => Probe::Other,
    }
}

fn exchange(stream: &mut TcpStream, addr: SocketAddr, deadline: Instant) -> Option<Vec<u8>> {
    // None once the deadline has passed: a `None` timeout would block forever.
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
    };
    stream.set_write_timeout(Some(remaining()?)).ok()?;
    let request = format!(
        "GET /healthz HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        // Per read, so a server dripping bytes cannot stretch the deadline.
        stream.set_read_timeout(Some(remaining()?)).ok()?;
        match stream.read(&mut buffer) {
            Ok(0) => return Some(response),
            Ok(read) => {
                response.extend_from_slice(&buffer[..read]);
                if response.len() > PROBE_RESPONSE_CAP {
                    return None;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

fn is_plainbase(response: &[u8]) -> bool {
    let Some(end) = response.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let status = std::str::from_utf8(&response[..end])
        .ok()
        .and_then(|head| head.lines().next())
        .and_then(|line| line.split(' ').nth(1));
    if status != Some("200") {
        return false;
    }
    let Ok(health) = serde_json::from_slice::<Value>(&response[end + 4..]) else {
        return false;
    };
    // The generic {"status":"ok"} shape is common; the primary root `docs` is Plainbase's own.
    health["status"] == "ok"
        && health["version"].is_string()
        && health["roots"]
            .as_array()
            .is_some_and(|roots| roots.iter().any(|root| root["root"] == "docs"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Allow,
    /// An http(s) URL on another origin, for the browser.
    External,
    Deny,
}

/// What the main window does with a navigation to `url` while showing `target`.
pub fn navigation(target: &Url, url: &Url) -> Nav {
    if url.origin() == target.origin() {
        Nav::Allow
    } else if is_web(url) {
        Nav::External
    } else {
        Nav::Deny
    }
}

/// True for the http(s) URLs the app may hand to the browser.
pub fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Downloads are allowed only from the target's own origin, judged on the URL that started them.
pub fn download_allowed(target: &Url, url: &Url) -> bool {
    url.origin() == target.origin()
}

/// The line the main window logs for a finished load: scheme, host, port and path, never the query or
/// fragment, which can carry tokens.
pub fn loaded_line(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port_or_known_default() {
        Some(port) => format!("loaded {}://{host}:{port}{}", url.scheme(), url.path()),
        None => format!("loaded {}://{host}{}", url.scheme(), url.path()),
    }
}

/// Where `serve` reads the operator file, or `None` when DATA_DIR cannot be resolved at all.
pub fn operator_file(inputs: &InvocationInputs) -> Option<PathBuf> {
    resolve_state_paths(inputs.environment(), inputs.cwd())
        .ok()
        .map(|paths| paths.data_dir.join(OPERATOR_FILE))
}

/// True only when the app may create the standard config: local storage, no operator file of either
/// name, and no `CONTENT_DIR` in the environment, where even a blank value overrides the file.
pub fn needs_first_run(inputs: &InvocationInputs, config: &PlainbaseConfig) -> bool {
    // A new plainbase.toml would shadow a plainbase.conf.
    config.storage.backend == StorageBackend::Local
        && !inputs.environment().contains_key("CONTENT_DIR")
        && absent(&config.data_dir.join(OPERATOR_FILE))
        && absent(&config.data_dir.join(LEGACY_OPERATOR_FILE))
}

/// Any entry but NotFound counts as present, even a dangling symlink or one that cannot be read.
fn absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

/// Checks a picked content folder as `serve` would check it, returning it as text.
pub fn validate_content_dir<'a>(
    inputs: &InvocationInputs,
    pick: &'a Path,
) -> Result<&'a str, String> {
    let text = pick
        .to_str()
        .ok_or_else(|| format!("{} is not valid UTF-8", pick.display()))?;
    if !pick.is_absolute() {
        return Err(format!("{text} is not an absolute path"));
    }
    if text.chars().any(char::is_control) {
        return Err(format!("{text:?} contains a control character"));
    }
    let mut environment = inputs.environment().clone();
    environment.insert("CONTENT_DIR".to_owned(), text.to_owned());
    let config =
        ConfigLoader::from_env_and_file(&environment, inputs.legacy_probe_dir(), inputs.cwd())
            .map_err(|error| error.to_string())?;
    let refusals =
        ConfigBootInspector::boot_refusals(&config).map_err(|error| error.to_string())?;
    if refusals.is_empty() {
        Ok(text)
    } else {
        Err(refusals
            .into_iter()
            .map(|refusal| refusal.message)
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

/// Creates `DATA_DIR/plainbase.toml` naming `pick`, only while no config exists. Returns `Ok` when
/// another writer published first too, since relaunching loads whichever file won.
pub fn create_operator_config(inputs: &InvocationInputs, pick: &Path) -> Result<(), String> {
    let config = inputs.load().map_err(|error| error.to_string())?;
    let target = config.data_dir.join(OPERATOR_FILE);
    if !needs_first_run(inputs, &config) {
        return Err(format!(
            "The app only creates {} when no configuration exists and CONTENT_DIR is unset.",
            target.display()
        ));
    }
    let content_dir = validate_content_dir(inputs, pick)?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&config.data_dir)
        .map_err(|error| format!("cannot create {}: {error}", config.data_dir.display()))?;
    match publish(&config.data_dir, content_dir) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result.map_err(|error| format!("cannot write {}: {error}", target.display())),
    }
}

// contentDir, unlike [roots.docs], leaves the roots synthesized, so CONTENT_DIR still overrides it.
fn publish(data_dir: &Path, content_dir: &str) -> io::Result<()> {
    let mut temp = NamedTempFile::new_in(data_dir)?;
    writeln!(temp, "contentDir = {}", toml_edit::Value::from(content_dir))?;
    temp.as_file().sync_all()?;
    // A plainbase.conf written since the first-run check would be shadowed by the new file.
    if !absent(&data_dir.join(LEGACY_OPERATOR_FILE)) {
        return Err(io::Error::other(format!(
            "{LEGACY_OPERATOR_FILE} now exists"
        )));
    }
    temp.persist_noclobber(data_dir.join(OPERATOR_FILE))
        .map(drop)
        .map_err(|error| error.error)
}

/// How the app starts its own `serve`.
#[derive(Debug, Clone)]
pub struct ChildSpec {
    pub binary: PathBuf,
    /// The launch environment, which replaces the app's own.
    pub vars: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
    /// The host and port the app read and polls; the child binds them whatever the file says by then.
    pub host: String,
    pub port: u16,
}

/// The server the app started, and the only owner of its process.
#[derive(Debug)]
pub struct Server {
    child: Mutex<Child>,
    stderr: Arc<Stderr>,
}

/// What the drain has kept of the child's stderr.
#[derive(Debug, Default)]
struct Stderr {
    state: Mutex<Drained>,
    closed: Condvar,
}

#[derive(Debug, Default)]
struct Drained {
    tail: VecDeque<String>,
    bound: bool,
    eof: bool,
}

impl Server {
    /// Starts `binary serve` with only the spec's environment, its stderr drained on a thread.
    pub fn spawn(spec: &ChildSpec) -> io::Result<Self> {
        let (reader, writer) = io::pipe()?;
        let stderr = Arc::new(Stderr::default());
        let ready = format!("Responding at http://{}:{}", spec.host, spec.port);
        let drained = Arc::clone(&stderr);
        // Started first, so a failed spawn closes the pipe and ends the drain instead of leaving a child.
        thread::Builder::new()
            .name("serve stderr".to_owned())
            .spawn(move || drain(reader, &ready, &drained))?;
        let child = command(spec).stderr(writer).spawn()?;
        Ok(Self {
            child: Mutex::new(child),
            stderr,
        })
    }

    /// Sends SIGTERM unless the child has already exited.
    pub fn terminate(&self) -> io::Result<()> {
        let mut child = lock(&self.child);
        // Checked under the lock that also reaps, so the pid cannot belong to another process yet.
        if child.try_wait()?.is_none() {
            kill_process(Pid::from_child(&child), Signal::TERM)?;
        }
        Ok(())
    }

    /// Sends SIGKILL unless the child has already been reaped.
    pub fn kill(&self) -> io::Result<()> {
        lock(&self.child).kill()
    }

    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        lock(&self.child).try_wait()
    }

    /// Waits for the child to exit, locking only per check so a signal can still reach it.
    pub fn wait(&self) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(status);
            }
            thread::sleep(REAP_INTERVAL);
        }
    }

    fn bound(&self) -> bool {
        lock(&self.stderr.state).bound
    }
}

// The readiness line is in the default text log at INFO, so neither may come from the launch env.
fn command(spec: &ChildSpec) -> Command {
    let mut command = Command::new(&spec.binary);
    command
        .arg("serve")
        .env_clear()
        .envs(spec.vars.iter().map(|(name, value)| (name, value)))
        .env("PLAINBASE_HOST", &spec.host)
        .env("PLAINBASE_PORT", spec.port.to_string())
        .env("PLAINBASE_LOG_LEVEL", "INFO")
        .env_remove("PLAINBASE_LOG_FORMAT")
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    command
}

/// Keeps the last 200 lines of `reader`, each cut to 4 KiB, until EOF, and notes the line `ready`.
fn drain(reader: impl Read, ready: &str, stderr: &Stderr) {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = match reader
            .by_ref()
            .take(LINE_CAP as u64)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        if line.last() == Some(&b'\n') {
            line.pop();
        } else if read == LINE_CAP {
            // A read error here ends the loop on the next read.
            let _ = reader.skip_until(b'\n');
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        let mut state = lock(&stderr.state);
        state.bound |= is_ready(&text, ready);
        state.tail.push_back(text);
        if state.tail.len() > TAIL_LINES {
            state.tail.pop_front();
        }
    }
    lock(&stderr.state).eof = true;
    stderr.closed.notify_all();
}

// A text log line is `<time> <LEVEL> <target> - <message>`. Only serve's own INFO message counts, not
// a warning quoting a path that contains the same words.
fn is_ready(line: &str, ready: &str) -> bool {
    line.split_once(" - ").is_some_and(|(head, message)| {
        message == ready && head.split_whitespace().nth(1) == Some("INFO")
    })
}

/// The kept stderr, after up to 2 s for EOF: a grandchild can hold the pipe after the child exits.
fn failure_tail(stderr: &Stderr) -> String {
    let state = lock(&stderr.state);
    let (mut state, _) = stderr
        .closed
        .wait_timeout_while(state, EOF_WAIT, |state| !state.eof)
        .unwrap_or_else(PoisonError::into_inner);
    state.tail.make_contiguous().join("\n")
}

/// Where the app keeps the server it started, so that quitting can stop it.
pub type Slot = Mutex<Option<Arc<Server>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The child bound the port itself and answers as Plainbase.
    Spawned,
    /// `shutdown` came first; the child, if any, is its to stop.
    Quit,
}

#[derive(Debug)]
pub struct Failure {
    pub message: String,
    /// `None` when the child never started.
    pub status: Option<ExitStatus>,
    /// The end of the child's stderr, as plain text.
    pub stderr: String,
}

/// Starts the server on a port the probe found free, then waits with no time limit until the child has
/// bound `local` and answers as Plainbase, exits, or is taken by `shutdown`. `on_spawn` runs once the
/// child is in `slot`.
pub fn spawn_and_wait(
    spec: &ChildSpec,
    local: &Local,
    slot: &Slot,
    quitting: &AtomicBool,
    on_spawn: impl FnOnce(Arc<Server>),
) -> Result<Outcome, Failure> {
    let server = {
        let mut owned = lock(slot);
        if quitting.load(Ordering::SeqCst) {
            return Ok(Outcome::Quit);
        }
        let server = Server::spawn(spec).map(Arc::new).map_err(|error| Failure {
            message: format!("Cannot start {}: {error}", spec.binary.display()),
            status: None,
            stderr: String::new(),
        })?;
        *owned = Some(Arc::clone(&server));
        server
    };
    on_spawn(Arc::clone(&server));
    loop {
        let ready = server.bound() && healthz(local.addr) == Probe::Plainbase;
        let polled = poll(&mut lock(slot), &server, ready);
        match polled {
            Some(Ok(outcome)) => return Ok(outcome),
            Some(Err(status)) => {
                return Err(Failure {
                    message: format!("The server exited ({status}) before it was ready."),
                    status: Some(status),
                    stderr: failure_tail(&server.stderr),
                });
            }
            None => thread::sleep(POLL_INTERVAL),
        }
    }
}

/// One check under the slot lock: `Some(Ok)` ends the wait, `Some(Err)` is a child that exited and has
/// left the slot, `None` waits on. An empty slot means `shutdown` took the child.
fn poll(
    owned: &mut Option<Arc<Server>>,
    server: &Server,
    ready: bool,
) -> Option<Result<Outcome, ExitStatus>> {
    if owned.is_none() {
        return Some(Ok(Outcome::Quit));
    }
    match server.try_wait() {
        Ok(Some(status)) => {
            *owned = None;
            Some(Err(status))
        }
        Ok(None) if ready => Some(Ok(Outcome::Spawned)),
        // A failed status check is retried on the next poll.
        _ => None,
    }
}

/// Stops the server the app started, if any, waiting with no time limit. A `spawn_and_wait` still
/// waiting then returns `Quit`, and one that has not spawned yet never will.
pub fn shutdown(slot: &Slot, quitting: &AtomicBool) -> Option<ExitStatus> {
    quitting.store(true, Ordering::SeqCst);
    let server = lock(slot).take()?;
    // A failed SIGTERM leaves the wait to end only when the child exits by itself.
    let _ = server.terminate();
    server.wait().ok()
}

// A panic elsewhere must not keep the app from reaching or stopping its child.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::net::TcpListener;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::{Barrier, mpsc};

    use plainbase_config::{ConfigInput, InputSource, Setting};

    use super::*;

    const PORT: u16 = 4321;

    /// Environment entries a case adds to HOME.
    type Extra = &'static [(&'static str, &'static str)];

    fn config(host: &str, port: i32) -> PlainbaseConfig {
        PlainbaseConfig::new("/content".into(), "/data".into(), host.to_owned(), port)
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn local(addr: &str, url_text: &str, host: &str) -> Local {
        Local {
            addr: addr.parse().unwrap(),
            url: url(url_text),
            host: host.to_owned(),
            port: PORT,
        }
    }

    fn counted(
        remote: Option<Url>,
        loaded: Result<PlainbaseConfig, String>,
        first_run: bool,
        probe: Probe,
    ) -> (Start, [usize; 3]) {
        let calls = [Cell::new(0), Cell::new(0), Cell::new(0)];
        let bump = |index: usize| calls[index].set(calls[index].get() + 1);
        let start = plan_start(
            remote,
            || {
                bump(0);
                loaded
            },
            |_| {
                bump(1);
                first_run
            },
            |addr| {
                bump(2);
                assert_eq!(addr, SocketAddr::from((Ipv4Addr::LOCALHOST, PORT)));
                probe
            },
        );
        (start, calls.map(Cell::into_inner))
    }

    #[test]
    fn plan_start_calls_only_what_each_branch_needs() {
        let port = i32::from(PORT);
        let expected = local("127.0.0.1:4321", "http://127.0.0.1:4321/", "127.0.0.1");
        let remote = url("https://docs.example.com/");
        assert_eq!(
            counted(
                Some(remote.clone()),
                Ok(config("127.0.0.1", port)),
                true,
                Probe::Plainbase
            ),
            (Start::Remote(remote), [0, 0, 0])
        );
        assert_eq!(
            counted(None, Err("bad toml".to_owned()), true, Probe::Plainbase),
            (Start::Error("bad toml".to_owned()), [1, 0, 0])
        );
        for bad_port in [0, 70_000] {
            let (start, calls) = counted(
                None,
                Ok(config("127.0.0.1", bad_port)),
                true,
                Probe::Plainbase,
            );
            assert!(matches!(start, Start::Error(_)), "{start:?}");
            assert_eq!(calls, [1, 0, 0], "port {bad_port}");
        }
        assert_eq!(
            counted(None, Ok(config("127.0.0.1", port)), true, Probe::Plainbase),
            (Start::Attach(expected.clone()), [1, 0, 1])
        );
        assert_eq!(
            counted(None, Ok(config("127.0.0.1", port)), true, Probe::Refused),
            (Start::FirstRun, [1, 1, 1])
        );
        assert_eq!(
            counted(None, Ok(config("127.0.0.1", port)), false, Probe::Refused),
            (Start::Spawn(expected), [1, 1, 1])
        );
        let (start, calls) = counted(None, Ok(config("127.0.0.1", port)), true, Probe::Other);
        assert_eq!(calls, [1, 0, 1]);
        let Start::Error(message) = start else {
            panic!("expected an error, got {start:?}");
        };
        assert!(message.contains("Port 4321"), "{message}");
        assert!(message.contains("contentDir"), "{message}");
        assert!(message.contains("PLAINBASE_PORT"), "{message}");
    }

    #[test]
    fn origin_maps_wildcards_to_loopback_and_keeps_the_configured_host() {
        let v4 = ("127.0.0.1:4321", "http://127.0.0.1:4321/");
        let v6 = ("[::1]:4321", "http://[::1]:4321/");
        for (host, (addr, url_text)) in [
            ("127.0.0.1", v4),
            ("0.0.0.0", v4),
            ("localhost", v4),
            ("::", v6),
            ("[::1]", v6),
            ("::1", v6),
        ] {
            assert_eq!(
                origin(&config(host, i32::from(PORT))),
                Ok(local(addr, url_text, host)),
                "{host}"
            );
        }
        for port in [0, -1, 65_536] {
            assert!(origin(&config("127.0.0.1", port)).is_err(), "port {port}");
        }
    }

    // ---- healthz

    fn read_request(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => request.extend_from_slice(&buffer[..read]),
            }
        }
        String::from_utf8_lossy(&request).into_owned()
    }

    /// Answers one connection with `response` after reading the whole request, which it returns.
    fn serve_once(response: Vec<u8>) -> (SocketAddr, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            let _ = stream.write_all(&response);
            request
        });
        (addr, server)
    }

    fn http(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn probe_with(response: Vec<u8>) -> (Probe, String) {
        let (addr, server) = serve_once(response);
        let probe = healthz(addr);
        (probe, server.join().unwrap())
    }

    #[test]
    fn healthz_accepts_a_real_shaped_200_kb_body_and_sends_host() {
        let mut roots = vec![serde_json::json!({"root": "docs", "available": true, "limbo": 0})];
        roots.extend((0..4000).map(|index| {
            serde_json::json!({
                "root": format!("notes-{index}"), "available": index % 2 == 0, "coverage": "partial", "limbo": index,
            })
        }));
        let body =
            serde_json::json!({"status": "ok", "version": "0.8.0", "roots": roots}).to_string();
        assert!(body.len() >= 200_000);
        let (addr, server) = serve_once(http("200 OK", &body));
        assert_eq!(healthz(addr), Probe::Plainbase);
        let request = server.join().unwrap();
        assert!(
            request.starts_with("GET /healthz HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request.contains(&format!("\r\nHost: {addr}\r\n")),
            "{request}"
        );
        assert!(
            request.contains("\r\nAccept: application/json\r\n"),
            "{request}"
        );
    }

    #[test]
    fn healthz_calls_every_other_answer_other() {
        let docs = r#"[{"root":"docs","available":true,"limbo":0}]"#;
        for (status, body) in [
            (
                "503 Service Unavailable",
                format!(r#"{{"status":"ok","version":"0.8.0","roots":{docs}}}"#),
            ),
            ("200 OK", format!(r#"{{"status":"ok","roots":{docs}}}"#)),
            ("200 OK", r#"{"status":"ok","version":"1"}"#.to_owned()),
            (
                "200 OK",
                r#"{"status":"ok","version":"0.8.0","roots":[{"root":"other"}]}"#.to_owned(),
            ),
            (
                "200 OK",
                r#"{"status":"ok","version":"0.8.0","roots":{"root":"docs"}}"#.to_owned(),
            ),
            (
                "200 OK",
                format!(r#"{{"status":"starting","version":"0.8.0","roots":{docs}}}"#),
            ),
        ] {
            assert_eq!(
                probe_with(http(status, &body)).0,
                Probe::Other,
                "{status} {body}"
            );
        }
    }

    #[test]
    fn healthz_reports_a_closed_port_as_refused_at_once() {
        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let started = Instant::now();
        assert_eq!(healthz(addr), Probe::Refused);
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn healthz_gives_up_on_a_slow_drip_at_its_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let drip = {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                while !stop.load(Ordering::SeqCst) && stream.write_all(b"H").is_ok() {
                    thread::sleep(Duration::from_millis(500));
                }
            })
        };
        let (sender, receiver) = mpsc::channel();
        let helper = thread::spawn(move || sender.send(healthz(addr)).unwrap());
        let outcome = receiver.recv_timeout(Duration::from_millis(3500));
        // Stopping the drip closes its socket, which ends a probe that is still reading.
        stop.store(true, Ordering::SeqCst);
        drip.join().unwrap();
        helper.join().unwrap();
        match outcome {
            Ok(probe) => assert_eq!(probe, Probe::Other),
            Err(_) => panic!("healthz missed its 3.5 s deadline against a slow drip"),
        }
    }

    // ---- navigation

    #[test]
    fn navigation_allows_the_target_origin_and_sends_other_web_urls_out() {
        let target = url("http://127.0.0.1:4321/");
        assert_eq!(
            navigation(&target, &url("http://127.0.0.1:4321/docs/a?b#c")),
            Nav::Allow
        );
        for external in [
            "http://127.0.0.1:4322/docs",
            "https://127.0.0.1:4321/docs",
            "https://example.com/",
        ] {
            assert_eq!(
                navigation(&target, &url(external)),
                Nav::External,
                "{external}"
            );
        }
        // A same-origin blob URL is allowed, so open_external must check the scheme itself.
        let blob = url("blob:http://127.0.0.1:4321/0b7e2f1c");
        assert_eq!(navigation(&target, &blob), Nav::Allow);
        assert!(!is_web(&blob));
        assert!(is_web(&url("https://example.com/")));
        for denied in [
            "tauri://localhost/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hi",
            "mailto:someone@example.com",
        ] {
            assert_eq!(navigation(&target, &url(denied)), Nav::Deny, "{denied}");
        }
        assert!(download_allowed(
            &target,
            &url("http://127.0.0.1:4321/assets/a.zip")
        ));
        for cross in [
            "http://127.0.0.1:4322/a.zip",
            "https://example.com/a.zip",
            "data:text/plain,a",
        ] {
            assert!(!download_allowed(&target, &url(cross)), "{cross}");
        }
    }

    #[test]
    fn loaded_line_keeps_the_port_and_path_and_drops_query_and_fragment() {
        for (loaded, line) in [
            (
                "http://127.0.0.1:4321/docs?token=secret#top",
                "loaded http://127.0.0.1:4321/docs",
            ),
            ("http://[::1]:4321/docs", "loaded http://[::1]:4321/docs"),
            (
                "https://user:pw@docs.example.com/a/b",
                "loaded https://docs.example.com:443/a/b",
            ),
        ] {
            assert_eq!(loaded_line(&url(loaded)), line, "{loaded}");
        }
    }

    // ---- first run

    struct Sandbox {
        _temp: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        cwd: PathBuf,
        data: PathBuf,
    }

    impl Sandbox {
        /// A HOME and an empty launch directory; DATA_DIR is HOME/.plainbase and does not exist yet.
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().to_owned();
            let home = root.join("home");
            let cwd = root.join("cwd");
            fs::create_dir(&home).unwrap();
            fs::create_dir(&cwd).unwrap();
            let data = home.join(".plainbase");
            Self {
                _temp: temp,
                root,
                home,
                cwd,
                data,
            }
        }

        fn inputs(&self, extra: &[(&str, &str)]) -> InvocationInputs {
            let environment = [("HOME", self.home.to_str().unwrap())]
                .into_iter()
                .chain(extra.iter().copied())
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect();
            InvocationInputs::new(environment, self.cwd.clone(), self.cwd.clone()).unwrap()
        }

        fn folder(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            fs::create_dir(&path).unwrap();
            path
        }

        fn data_entries(&self) -> Vec<String> {
            let Ok(entries) = fs::read_dir(&self.data) else {
                return Vec::new();
            };
            let mut names: Vec<String> = entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    #[test]
    fn create_operator_config_round_trips_awkward_paths_through_the_loader() {
        for name in [
            "with spaces",
            "double\"quote",
            "back\\slash",
            "triple'''single",
            "hash#mark",
            "equals=sign",
            "non-ASCII é 日本 ß",
        ] {
            let sandbox = Sandbox::new();
            let pick = sandbox.folder(name);
            assert_eq!(
                create_operator_config(&sandbox.inputs(&[]), &pick),
                Ok(()),
                "{name}"
            );
            let decoded = sandbox.inputs(&[]).observe().unwrap();
            assert_eq!(decoded.config.content_dir, pick, "{name}");
            let records: Vec<_> = decoded
                .provenance
                .records()
                .iter()
                .filter(|record| {
                    record.contributing()
                        && record.input() == &ConfigInput::Setting(Setting::ContentDir)
                })
                .collect();
            assert_eq!(records.len(), 1, "{name}: {records:?}");
            assert_eq!(records[0].source(), InputSource::OperatorFile, "{name}");
            assert_eq!(sandbox.data_entries(), ["plainbase.toml"], "{name}");
        }
    }

    #[test]
    fn create_operator_config_makes_a_missing_data_dir_and_the_file_private() {
        let sandbox = Sandbox::new();
        assert!(!sandbox.data.exists());
        let pick = sandbox.folder("docs");
        assert_eq!(create_operator_config(&sandbox.inputs(&[]), &pick), Ok(()));
        let mode = fs::metadata(&sandbox.data).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{mode:o}");
        let file = sandbox.data.join("plainbase.toml");
        let mode = fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }

    #[test]
    fn create_operator_config_refuses_and_writes_nothing() {
        let sandbox = Sandbox::new();
        let docs = sandbox.folder("docs");
        let refused: [(&str, PathBuf, Extra); 4] = [
            ("line feed", sandbox.folder("line\nfeed"), &[]),
            ("escape", sandbox.folder("esc\u{1b}ape"), &[]),
            ("relative", PathBuf::from("relative/docs"), &[]),
            (
                "CONTENT_DIR set",
                docs.clone(),
                &[("CONTENT_DIR", "/elsewhere")],
            ),
        ];
        for (case, pick, extra) in refused {
            let result = create_operator_config(&sandbox.inputs(extra), &pick);
            assert!(result.is_err(), "{case}: {result:?}");
            assert!(!sandbox.data.exists(), "{case} created DATA_DIR");
        }

        fs::create_dir(&sandbox.data).unwrap();
        fs::write(sandbox.data.join("plainbase.conf"), "contentDir = /old\n").unwrap();
        let result = create_operator_config(&sandbox.inputs(&[]), &docs);
        assert!(result.is_err(), "{result:?}");
        assert_eq!(sandbox.data_entries(), ["plainbase.conf"]);
    }

    #[test]
    fn publish_never_replaces_an_existing_config_and_leaves_no_temp() {
        let sandbox = Sandbox::new();
        fs::create_dir(&sandbox.data).unwrap();
        let target = sandbox.data.join("plainbase.toml");
        let original = b"# written by hand\nport = 9000\n";
        fs::write(&target, original).unwrap();
        let result = publish(&sandbox.data, "/somewhere/else");
        let after = fs::read(&target).unwrap();
        assert!(
            after == original,
            "the existing config changed to {:?}",
            String::from_utf8_lossy(&after)
        );
        assert_eq!(sandbox.data_entries(), ["plainbase.toml"]);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn publish_refuses_once_a_plainbase_conf_exists_and_leaves_no_temp() {
        let sandbox = Sandbox::new();
        fs::create_dir(&sandbox.data).unwrap();
        fs::write(sandbox.data.join("plainbase.conf"), "contentDir = /old\n").unwrap();
        let error = publish(&sandbox.data, "/somewhere/else").unwrap_err();
        // AlreadyExists would read as another writer's plainbase.toml, which counts as success.
        assert_ne!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(sandbox.data_entries(), ["plainbase.conf"]);
    }

    #[test]
    fn needs_first_run_only_without_any_config_or_content_dir() {
        let object = [
            ("PLAINBASE_STORAGE_BACKEND", "object"),
            ("PLAINBASE_S3_ENDPOINT", "https://s3.example.com"),
            ("PLAINBASE_S3_BUCKET", "bucket"),
            ("PLAINBASE_S3_ACCESS_KEY_ID", "access"),
            ("PLAINBASE_S3_SECRET_ACCESS_KEY", "secret"),
        ];
        // (case, setup in DATA_DIR, extra environment, loads, expected)
        type Setup = fn(&Path);
        let cases: [(&str, Setup, Extra, bool, bool); 8] = [
            ("nothing", |_| {}, &[], true, true),
            (
                "leftover temp only",
                |data| fs::write(data.join(".tmpA1b2C3"), "contentDir = ").unwrap(),
                &[],
                true,
                true,
            ),
            (
                "roots.toml alone",
                |data| {
                    let notes = data.with_file_name("notes");
                    fs::create_dir(&notes).unwrap();
                    let path = toml_edit::Value::from(notes.to_str().unwrap());
                    fs::write(
                        data.join("roots.toml"),
                        format!("[roots.notes]\npath = {path}\n"),
                    )
                    .unwrap();
                },
                &[],
                true,
                true,
            ),
            (
                "plainbase.toml",
                |data| fs::write(data.join("plainbase.toml"), "port = 9000\n").unwrap(),
                &[],
                true,
                false,
            ),
            (
                "plainbase.conf",
                |data| fs::write(data.join("plainbase.conf"), "port = 9000\n").unwrap(),
                &[],
                false,
                false,
            ),
            (
                "dangling plainbase.toml",
                |data| symlink(data.join("missing"), data.join("plainbase.toml")).unwrap(),
                &[],
                false,
                false,
            ),
            (
                "CONTENT_DIR set",
                |_| {},
                &[("CONTENT_DIR", "/docs")],
                true,
                false,
            ),
            (
                "CONTENT_DIR blank",
                |_| {},
                &[("CONTENT_DIR", " ")],
                true,
                false,
            ),
        ];
        for (case, setup, extra, loads, expected) in cases {
            let sandbox = Sandbox::new();
            fs::create_dir(&sandbox.data).unwrap();
            setup(&sandbox.data);
            let inputs = sandbox.inputs(extra);
            let config = match (inputs.load(), loads) {
                (Ok(config), true) => config,
                // These refuse to load, so judge them on a default config with the same DATA_DIR.
                (Err(_), false) => PlainbaseConfig::new(
                    sandbox.cwd.clone(),
                    sandbox.data.clone(),
                    "127.0.0.1".to_owned(),
                    8080,
                ),
                (result, _) => panic!("{case}: unexpected load result {:?}", result.map(|_| ())),
            };
            assert_eq!(needs_first_run(&inputs, &config), expected, "{case}");
        }

        let sandbox = Sandbox::new();
        let inputs = sandbox.inputs(&object);
        let config = inputs.load().unwrap();
        assert_eq!(config.storage.backend, StorageBackend::Object);
        assert!(!needs_first_run(&inputs, &config), "object storage");
    }

    #[test]
    fn operator_file_follows_data_dir_as_serve_resolves_it() {
        let sandbox = Sandbox::new();
        assert_eq!(
            operator_file(&sandbox.inputs(&[])),
            Some(sandbox.data.join("plainbase.toml"))
        );
        assert_eq!(
            operator_file(&sandbox.inputs(&[("DATA_DIR", "state/../elsewhere")])),
            Some(sandbox.cwd.join("elsewhere/plainbase.toml"))
        );
        let no_home =
            InvocationInputs::new(Default::default(), sandbox.cwd.clone(), sandbox.cwd.clone())
                .unwrap();
        assert_eq!(operator_file(&no_home), None);
    }

    #[test]
    fn validate_content_dir_refuses_what_serve_refuses() {
        let sandbox = Sandbox::new();
        let inputs = sandbox.inputs(&[]);
        let home = validate_content_dir(&inputs, &sandbox.home).unwrap_err();
        assert!(home.contains("reserved .plainbase directory"), "{home}");
        let missing = sandbox.root.join("missing");
        let error = validate_content_dir(&inputs, &missing).unwrap_err();
        assert!(
            error.contains("does not exist or is not a directory"),
            "{error}"
        );
        let file = sandbox.root.join("file.md");
        fs::write(&file, "# not a folder\n").unwrap();
        let error = validate_content_dir(&inputs, &file).unwrap_err();
        assert!(
            error.contains("does not exist or is not a directory"),
            "{error}"
        );
        let docs = sandbox.folder("docs");
        assert_eq!(
            validate_content_dir(&inputs, &docs),
            Ok(docs.to_str().unwrap())
        );
    }

    // ---- the started server

    const READY: &str = "Responding at http://127.0.0.1:4321";

    fn spec(vars: &[(&str, &str)]) -> ChildSpec {
        ChildSpec {
            binary: PathBuf::from("/nonexistent/plainbase"),
            vars: vars
                .iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
            cwd: PathBuf::from("/"),
            host: "::1".to_owned(),
            port: PORT,
        }
    }

    #[test]
    fn the_child_always_logs_info_text_on_the_host_and_port_the_app_read() {
        for level in ["off", " Warn ", "debug"] {
            let command = command(&spec(&[
                ("HOME", "/home/me"),
                ("PLAINBASE_LOG_LEVEL", level),
                ("PLAINBASE_LOG_FORMAT", "json"),
                ("PLAINBASE_HOST", "0.0.0.0"),
                ("PLAINBASE_PORT", "9"),
            ]));
            let set: BTreeMap<&str, &str> = command
                .get_envs()
                .filter_map(|(name, value)| Some((name.to_str()?, value?.to_str()?)))
                .collect();
            assert_eq!(
                set,
                BTreeMap::from([
                    ("HOME", "/home/me"),
                    ("PLAINBASE_HOST", "::1"),
                    ("PLAINBASE_LOG_LEVEL", "INFO"),
                    ("PLAINBASE_PORT", "4321"),
                ]),
                "{level:?}: {:?}",
                command.get_envs().collect::<Vec<_>>()
            );
            assert_eq!(command.get_args().collect::<Vec<_>>(), ["serve"]);
            assert_eq!(command.get_current_dir(), Some(Path::new("/")));
        }
    }

    /// A drain on its own thread over a fresh pipe, as `Server::spawn` runs it.
    fn draining() -> (io::PipeWriter, Arc<Stderr>, thread::JoinHandle<()>) {
        let (reader, writer) = io::pipe().unwrap();
        let stderr = Arc::new(Stderr::default());
        let drained = Arc::clone(&stderr);
        let handle = thread::spawn(move || drain(reader, READY, &drained));
        (writer, stderr, handle)
    }

    #[test]
    fn failure_tail_waits_for_a_writer_that_outlives_the_exit() {
        let (mut writer, stderr, handle) = draining();
        let (exited, exit) = mpsc::channel();
        let release = Arc::new(Barrier::new(2));
        let late = {
            let release = Arc::clone(&release);
            thread::spawn(move || {
                writer.write_all(b"first line\n").unwrap();
                exited.send(()).unwrap();
                release.wait();
                thread::sleep(Duration::from_millis(500));
                writer.write_all(b"last line\n").unwrap();
            })
        };
        exit.recv().unwrap();
        release.wait();
        let tail = failure_tail(&stderr);
        late.join().unwrap();
        handle.join().unwrap();
        assert_eq!(tail, "first line\nlast line");
    }

    #[test]
    fn drain_cuts_a_long_line_to_4_kib_and_keeps_reading() {
        let (mut writer, stderr, handle) = draining();
        writer.write_all(&vec![b'x'; 1 << 20]).unwrap();
        writer.write_all(b"\nafter\n").unwrap();
        drop(writer);
        handle.join().unwrap();
        assert_eq!(
            failure_tail(&stderr),
            format!("{}\nafter", "x".repeat(4096))
        );
    }

    #[test]
    fn drain_keeps_only_the_last_200_lines() {
        let (mut writer, stderr, handle) = draining();
        for index in 0..250 {
            writeln!(writer, "line {index}").unwrap();
        }
        drop(writer);
        handle.join().unwrap();
        let expected: Vec<String> = (50..250).map(|index| format!("line {index}")).collect();
        assert_eq!(failure_tail(&stderr), expected.join("\n"));
    }

    #[test]
    fn drain_marks_bound_only_on_the_exact_readiness_line() {
        for (line, bound) in [
            (
                "12:00:00.000 WARN  plainbase_cli::application - root 'docs' is not available at \
                 /tmp/x - Responding at http://127.0.0.1:4321: it will serve 503 until the path is \
                 restored and the server restarted",
                false,
            ),
            (
                "12:00:00.000 WARN  plainbase_cli::application - Responding at http://127.0.0.1:4321",
                false,
            ),
            (
                "12:00:00.000 INFO  plainbase_http::http_server - Responding at http://127.0.0.1:43210",
                false,
            ),
            (
                "12:00:00.000 INFO  plainbase_http::http_server - Responding at http://127.0.0.1:4321",
                true,
            ),
        ] {
            let (mut writer, stderr, handle) = draining();
            writeln!(writer, "{line}").unwrap();
            drop(writer);
            handle.join().unwrap();
            assert_eq!(lock(&stderr.state).bound, bound, "{line}");
        }
    }

    #[test]
    fn spawn_and_wait_after_shutdown_quits_without_spawning() {
        let local = local("127.0.0.1:4321", "http://127.0.0.1:4321/", "127.0.0.1");
        let never = |_| panic!("nothing should have spawned");
        // The same spec without a shutdown first fails to spawn, so the Quit below is shutdown's doing.
        let missing = spawn_and_wait(
            &spec(&[]),
            &local,
            &Slot::default(),
            &AtomicBool::new(false),
            never,
        );
        assert!(
            matches!(&missing, Err(Failure { status: None, .. })),
            "{missing:?}"
        );

        let slot = Slot::default();
        let quitting = AtomicBool::new(false);
        assert_eq!(shutdown(&slot, &quitting), None);
        let outcome = spawn_and_wait(&spec(&[]), &local, &slot, &quitting, never);
        assert!(matches!(outcome, Ok(Outcome::Quit)), "{outcome:?}");
        assert!(lock(&slot).is_none());
    }
}
