//! The server the app starts, against the release `plainbase`: spawn, attach and stop, quitting while
//! it starts, and start failures with their stderr. Each test's config read and child see only the
//! environment it builds, never the test process's own.

use std::ffi::OsString;
use std::fmt::Debug;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, PoisonError};
use std::thread;
use std::time::Duration;

use plainbase_config::InvocationInputs;
use plainbase_desktop::local::{
    self, ChildSpec, Failure, Local, Outcome, Probe, Server, Slot, Start,
};
use serde_json::Value;
use tempfile::TempDir;

/// One test's temp HOME and launch directory, and the only environment its config read and child see.
struct World {
    temp: TempDir,
    home: PathBuf,
    cwd: PathBuf,
    vars: Vec<(String, String)>,
    server: PathBuf,
}

impl World {
    fn new(extra: &[(&str, String)]) -> Self {
        let server = std::env::var_os("PLAINBASE_DESKTOP_TEST_SERVER")
            .map(PathBuf::from)
            .expect("PLAINBASE_DESKTOP_TEST_SERVER must name the release plainbase; run desktop.py check");
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let cwd = temp.path().join("cwd");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&cwd).unwrap();
        let mut vars = vec![
            ("HOME".to_owned(), home.to_str().unwrap().to_owned()),
            ("PLAINBASE_GIT_ENABLED".to_owned(), "false".to_owned()),
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ];
        vars.extend(
            extra
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.clone())),
        );
        Self {
            temp,
            home,
            cwd,
            vars,
            server,
        }
    }

    fn inputs(&self) -> InvocationInputs {
        InvocationInputs::new(
            self.vars.iter().cloned().collect(),
            self.cwd.clone(),
            self.cwd.clone(),
        )
        .unwrap()
    }

    fn local(&self) -> Local {
        local::origin(&self.inputs().load().unwrap()).unwrap()
    }

    fn spec(&self, binary: PathBuf, local: &Local) -> ChildSpec {
        ChildSpec {
            binary,
            vars: self
                .vars
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value)))
                .collect(),
            cwd: self.cwd.clone(),
            host: local.host.clone(),
            port: local.port,
        }
    }

    fn script(&self, body: &str) -> PathBuf {
        let path = self.temp.path().join("serve.sh");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

fn free_ports() -> (u16, u16) {
    let first = TcpListener::bind("127.0.0.1:0").unwrap();
    let second = TcpListener::bind("127.0.0.1:0").unwrap();
    (
        first.local_addr().unwrap().port(),
        second.local_addr().unwrap().port(),
    )
}

/// A blocking step on a helper thread, so the test can give up on it.
struct Step<T> {
    name: &'static str,
    result: mpsc::Receiver<T>,
    helper: thread::JoinHandle<()>,
}

fn step<T: Send + 'static>(
    name: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Step<T> {
    let (sender, result) = mpsc::channel();
    let helper = thread::spawn(move || {
        let _ = sender.send(work());
    });
    Step {
        name,
        result,
        helper,
    }
}

impl<T: Debug> Step<T> {
    /// The step's result. Past the deadline it kills `server`, its only owner, so no reused pid can be
    /// hit; that ends a step waiting on the child. Then it joins the helper and fails.
    fn within(self, seconds: u64, server: impl FnOnce() -> Option<Arc<Server>>) -> T {
        match self.result.recv_timeout(Duration::from_secs(seconds)) {
            Ok(value) => {
                self.helper.join().unwrap();
                value
            }
            Err(RecvTimeoutError::Disconnected) => {
                std::panic::resume_unwind(self.helper.join().unwrap_err())
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some(server) = server() {
                    let _ = server.kill();
                }
                self.helper.join().unwrap();
                panic!(
                    "{} missed its {seconds} s deadline; after the kill it gave {:?}",
                    self.name,
                    self.result.try_recv()
                );
            }
        }
    }
}

/// The app's slot and quit flag. Dropping it kills a child still in the slot, so a failed test leaves
/// no server running.
#[derive(Default)]
struct App {
    slot: Arc<Slot>,
    quitting: Arc<AtomicBool>,
}

impl App {
    /// `spawn_and_wait` on a helper; `on_spawn` sends the server to the returned receiver.
    fn spawn_and_wait(
        &self,
        spec: ChildSpec,
        local: Local,
    ) -> (Step<Result<Outcome, Failure>>, mpsc::Receiver<Arc<Server>>) {
        let (spawned, server) = mpsc::channel();
        let (slot, quitting) = (Arc::clone(&self.slot), Arc::clone(&self.quitting));
        let waiting = step("spawn_and_wait", move || {
            local::spawn_and_wait(&spec, &local, &slot, &quitting, move |server| {
                let _ = spawned.send(server);
            })
        });
        (waiting, server)
    }

    fn shutdown(&self) -> Step<Option<ExitStatus>> {
        let (slot, quitting) = (Arc::clone(&self.slot), Arc::clone(&self.quitting));
        step("shutdown", move || local::shutdown(&slot, &quitting))
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let left = self
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(server) = left {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

/// Answers every request on its port with a valid Plainbase healthz body, until dropped.
struct Impostor {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Impostor {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            let body =
                r#"{"status":"ok","version":"0.8.0","roots":[{"root":"docs","available":true}]}"#;
            for stream in listener.incoming() {
                if stopping.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                // Reading the whole request first keeps an early close from resetting the reply.
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            addr,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Impostor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees the stop flag.
        let _ = TcpStream::connect(self.addr);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn health(addr: SocketAddr) -> Value {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET /healthz HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap_or_else(|error| panic!("{error}: {response}"))
}

fn failure(outcome: Result<Outcome, Failure>) -> Failure {
    match outcome {
        Err(failure) => failure,
        other => panic!("expected a Failure, got {other:?}"),
    }
}

#[test]
fn spawn_attach_stop() {
    let world = World::new(&[]);
    let (port, moved) = free_ports();
    let docs = world.temp.path().join("docs");
    fs::create_dir(&docs).unwrap();
    fs::write(docs.join("index.md"), "# Home\n").unwrap();
    let inputs = world.inputs();
    local::create_operator_config(&inputs, &docs).unwrap();
    let file = world.home.join(".plainbase").join("plainbase.toml");
    let created = fs::read_to_string(&file).unwrap();
    fs::write(
        &file,
        format!("{created}host = \"127.0.0.1\"\nport = {port}\n"),
    )
    .unwrap();
    let config = inputs.load().unwrap();
    // The child must bind what the app read, not what the file says when the child starts.
    fs::write(
        &file,
        format!("{created}host = \"[::1]\"\nport = {moved}\n"),
    )
    .unwrap();

    let first_runs = AtomicUsize::new(0);
    let plan = || {
        local::plan_start(
            None,
            || Ok(config.clone()),
            |config| {
                first_runs.fetch_add(1, Ordering::SeqCst);
                local::needs_first_run(&inputs, config)
            },
            local::healthz,
        )
    };
    let local = match plan() {
        Start::Spawn(local) => local,
        other => panic!("expected Spawn, got {other:?}"),
    };
    assert_eq!(local.url.as_str(), format!("http://127.0.0.1:{port}/"));

    let app = App::default();
    let (waiting, spawned) =
        app.spawn_and_wait(world.spec(world.server.clone(), &local), local.clone());
    let outcome = waiting.within(60, || spawned.try_recv().ok());
    assert!(matches!(outcome, Ok(Outcome::Spawned)), "{outcome:?}");
    let server = spawned.recv().unwrap();

    let health = health(local.addr);
    let docs_root = health["roots"]
        .as_array()
        .and_then(|roots| roots.iter().find(|root| root["root"] == "docs"));
    assert_eq!(
        docs_root.map(|root| &root["available"]),
        Some(&Value::Bool(true)),
        "{health}"
    );
    assert!(
        world
            .home
            .join(".plainbase")
            .join("plainbase.lock")
            .exists()
    );

    first_runs.store(0, Ordering::SeqCst);
    assert_eq!(plan(), Start::Attach(local.clone()));
    assert_eq!(first_runs.load(Ordering::SeqCst), 0);

    let stopped = app.shutdown().within(30, || Some(Arc::clone(&server)));
    assert_eq!(
        stopped.and_then(|status| status.code()),
        Some(143),
        "{stopped:?}"
    );
    assert_eq!(local::healthz(local.addr), Probe::Refused);
}

#[test]
fn quit_during_start() {
    let world = World::new(&[("PLAINBASE_PORT", free_ports().0.to_string())]);
    let local = world.local();
    let spec = world.spec(world.script("exec /bin/sleep 60"), &local);
    let app = App::default();
    let (waiting, spawned) = app.spawn_and_wait(spec, local);
    let server = spawned
        .recv_timeout(Duration::from_secs(5))
        .expect("on_spawn missed its 5 s deadline");
    let stopped = app.shutdown().within(5, || Some(Arc::clone(&server)));
    assert_eq!(
        stopped.and_then(|status| status.signal()),
        Some(15),
        "{stopped:?}"
    );
    let outcome = waiting.within(5, || Some(Arc::clone(&server)));
    assert!(matches!(outcome, Ok(Outcome::Quit)), "{outcome:?}");
}

#[test]
fn competing_listener_reports_stderr() {
    let impostor = Impostor::start();
    let world = World::new(&[("PLAINBASE_PORT", impostor.addr.port().to_string())]);
    let local = world.local();
    let app = App::default();
    let (waiting, spawned) = app.spawn_and_wait(world.spec(world.server.clone(), &local), local);
    let failure = failure(waiting.within(60, || spawned.try_recv().ok()));
    assert!(
        failure.status.is_some_and(|status| !status.success()),
        "{failure:?}"
    );
    assert!(
        failure.stderr.contains("Address already in use"),
        "{failure:?}"
    );
}

#[test]
fn bound_required() {
    let impostor = Impostor::start();
    let world = World::new(&[("PLAINBASE_PORT", impostor.addr.port().to_string())]);
    let local = world.local();
    let spec = world.spec(
        world.script("sleep 2\necho \"bind: address in use\" >&2\nexit 1"),
        &local,
    );
    let app = App::default();
    let (waiting, spawned) = app.spawn_and_wait(spec, local);
    let failure = failure(waiting.within(60, || spawned.try_recv().ok()));
    assert_eq!(
        failure.status.and_then(|status| status.code()),
        Some(1),
        "{failure:?}"
    );
    assert!(
        failure.stderr.contains("bind: address in use"),
        "{failure:?}"
    );
}
