use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_fs::{DataDirLock, Marker};
use plainbase_testkit::write_page;
use rustix::fs::{Mode, OFlags, open};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

#[path = "support/raw_http.rs"]
mod raw_http;

const DEADLINE: Duration = Duration::from_secs(45);
const REQUIRED_STATE_CASES: usize = 6;
const ADD_ROOT: &[&str] = &["root", "add", "secondary", "secondary", "--history", "off"];

#[test]
fn cross_binary_locks() -> io::Result<()> {
    let Some((kotlin, rust)) = binaries()? else {
        return Ok(());
    };

    // SQLite can change WAL read marks in the shared-memory file without changing state.
    let ignore_shm = |path: &Path| path.to_string_lossy().ends_with(".db-shm");
    let mut executed = 0;
    let mut failures = Vec::new();
    for (direction, holder, contender) in [
        ("Kotlin holds, Rust tries", &kotlin, &rust),
        ("Rust holds, Kotlin tries", &rust, &kotlin),
    ] {
        let fixture = tempfile::tempdir()?;
        let cwd = fixture.path().canonicalize()?;
        let state = cwd.join("state");
        let content = cwd.join("content");
        write_fixture(&cwd)?;

        let mut server = Process::spawn(holder, &cwd, &["serve"])?;
        server.ready()?;
        let cases = [
            (
                &["serve"][..],
                format!(
                    "serve: another Plainbase process is holding {}",
                    state.display()
                ),
                false,
            ),
            (
                &["reindex"][..],
                format!("reindex: a Plainbase server is holding {}", state.display()),
                true,
            ),
            (
                &["admin", "mint-token", "cross-lock"][..],
                format!(
                    "admin mint-token: a Plainbase server is holding {}",
                    state.display()
                ),
                true,
            ),
        ];
        let before = (
            snapshot(&state, ignore_shm)?,
            snapshot(&content, ignore_shm)?,
        );
        let mut attempted = Vec::new();
        for (args, diagnostic, retry) in cases {
            let mut result = expect_command(contender, &cwd, args, 1, Some(&diagnostic));
            if args == ["serve"]
                && before
                    != (
                        snapshot(&state, ignore_shm)?,
                        snapshot(&content, ignore_shm)?,
                    )
            {
                result = result.and(Err(io::Error::other("serve refusal changed fixture state")));
            }
            attempted.push((args, retry, result));
            server.ensure_running()?;
        }
        server.stop()?;

        for (args, retry, refused) in attempted {
            let released = if retry {
                expect_command(contender, &cwd, args, 0, None)
            } else {
                Ok(())
            };
            executed += 1;
            let case = format!("{direction}, {}", args.join(" "));
            match refused.and(released) {
                Ok(()) => eprintln!("ok: {case}"),
                Err(error) => failures.push(format!("{case}: {error}")),
            }
        }
    }

    eprintln!("executed {executed}/{REQUIRED_STATE_CASES} cross-binary state-lock cases");
    assert_eq!(
        executed, REQUIRED_STATE_CASES,
        "every cross-binary state-lock case is required"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn cross_binary_locks_roots() -> io::Result<()> {
    let Some((kotlin, rust)) = binaries()? else {
        return Ok(());
    };

    let fixture = tempfile::tempdir()?;
    let cwd = fixture.path().canonicalize()?;
    write_fixture(&cwd)?;
    fs::create_dir(cwd.join("secondary"))?;
    let state = cwd.join("state");
    let marker = state.join(Marker::Roots.file_name());
    let refused = format!(
        "root: another `plainbase root` command is holding {}",
        marker.display()
    );
    // Closing even a separate descriptor for the marker releases this process's fcntl lock.
    let ignore_marker = |path: &Path| path == marker;
    let before = snapshot(&state, ignore_marker)?;
    let lock = DataDirLock::try_acquire(&state, Marker::Roots)?
        .ok_or_else(|| io::Error::other("could not acquire fixture roots.lock"))?;
    for (name, contender) in [("Kotlin", &kotlin), ("Rust control", &rust)] {
        expect_command(contender, &cwd, ADD_ROOT, 1, Some(&refused))?;
        assert_eq!(
            snapshot(&state, ignore_marker)?,
            before,
            "{name} refusal changed state"
        );
    }
    lock.release()?;
    expect_command(&kotlin, &cwd, ADD_ROOT, 0, Some("added root 'secondary'"))?;
    assert!(fs::read_to_string(state.join("roots.conf"))?.contains("secondary"));
    eprintln!("ok: Rust lock helper holds, Kotlin and Rust root add refuse");

    let fixture = tempfile::tempdir()?;
    let cwd = fixture.path().canonicalize()?;
    write_fixture(&cwd)?;
    fs::create_dir(cwd.join("secondary"))?;
    let state = cwd.join("state");
    let marker = state.join(Marker::Roots.file_name());
    let refused = format!(
        "root: another `plainbase root` command is holding {}",
        marker.display()
    );
    let ignore_marker = |path: &Path| path == marker;
    let config = state.join("plainbase.conf");
    let original = fs::read_to_string(&config)?;
    fs::write(
        config,
        format!("include required(file(\"hold.conf\"))\n{original}"),
    )?;
    let fifo = cwd.join("hold.conf");
    let status = Command::new("/usr/bin/mkfifo").arg(&fifo).status()?;
    if !status.success() {
        return Err(io::Error::other(format!("mkfifo exited {status}")));
    }

    let before = snapshot(&state, ignore_marker)?;
    // The include is read under the lock. Removing a missing root exits before config is read again.
    let mut holder = Process::spawn(&kotlin, &cwd, &["root", "remove", "missing"])?;
    let writer = hold_config_read(&mut holder, &fifo)?;
    expect_command(&rust, &cwd, ADD_ROOT, 1, Some(&refused))?;
    assert_eq!(
        snapshot(&state, ignore_marker)?,
        before,
        "Rust refusal changed state"
    );
    drop(writer);
    holder.expect_exit(1, Some("root remove: no such root 'missing'"))?;
    expect_command(&rust, &cwd, ADD_ROOT, 0, Some("added root 'secondary'"))?;
    assert!(fs::read_to_string(state.join("roots.toml"))?.contains("secondary"));
    eprintln!("ok: Kotlin root remove holds, Rust root add refuses");
    Ok(())
}

fn hold_config_read(holder: &mut Process, fifo: &Path) -> io::Result<OwnedFd> {
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        holder.ensure_running()?;
        // The writer opens only once Kotlin reaches the reader and keeps EOF from arriving
        // until the Rust contender has exited.
        match open(
            fifo,
            OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(writer) => return Ok(writer),
            Err(Errno::NXIO) => thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::Error::other(format!(
        "Kotlin never reached the roots lock fixture include\n{}",
        holder.log()?
    )))
}

fn write_fixture(cwd: &Path) -> io::Result<()> {
    let state = cwd.join("state");
    fs::create_dir(&state)?;
    write_page(
        &cwd.join("content"),
        "fixture.md",
        "# Cross-binary lock fixture\n",
    )?;
    fs::write(
        state.join("plainbase.conf"),
        "contentDir = \"content\"\nhost = \"127.0.0.1\"\nport = 0\nauth.mode = off\ngit.enabled = false\n",
    )?;
    fs::write(
        state.join("plainbase.toml"),
        "contentDir = \"content\"\nhost = \"127.0.0.1\"\nport = 0\n[auth]\nmode = \"off\"\n[git]\nenabled = false\n",
    )
}

fn binaries() -> io::Result<Option<(PathBuf, PathBuf)>> {
    let Some(kotlin) = env::var_os("PLAINBASE_TEST_KOTLIN_BIN") else {
        eprintln!(
            "skipped cross-binary locks: set PLAINBASE_TEST_KOTLIN_BIN to the Kotlin launcher"
        );
        return Ok(None);
    };
    let kotlin = executable(Path::new(&kotlin), "PLAINBASE_TEST_KOTLIN_BIN")?;
    let rust = env::var_os("PLAINBASE_TEST_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/plainbase"),
        PathBuf::from,
    );
    let rust = executable(&rust, "PLAINBASE_TEST_RUST_BIN or :server-rs:releaseBinary")?;
    Ok(Some((kotlin, rust)))
}

fn executable(path: &Path, source: &str) -> io::Result<PathBuf> {
    let metadata = fs::metadata(path).ok();
    if !metadata.is_some_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0) {
        return Err(io::Error::other(format!(
            "{source} must supply an executable, got {}",
            path.display()
        )));
    }
    // Resolve relative arguments before running the binary in the disposable working directory.
    // Keep the launcher name intact in case its script uses it to find the installed distribution.
    std::path::absolute(path)
}

fn expect_command(
    executable: &Path,
    cwd: &Path,
    args: &[&str],
    code: i32,
    diagnostic: Option<&str>,
) -> io::Result<()> {
    Process::spawn(executable, cwd, args)?.expect_exit(code, diagnostic)
}

fn snapshot(
    root: &Path,
    ignore: impl Fn(&Path) -> bool + Copy,
) -> io::Result<BTreeMap<PathBuf, Option<[u8; 32]>>> {
    let mut files = BTreeMap::new();
    for entry in root.read_dir()? {
        let entry = entry?;
        let path = entry.path();
        if ignore(&path) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            files.insert(path.clone(), None);
            files.extend(snapshot(&path, ignore)?);
        } else {
            files.insert(path.clone(), Some(Sha256::digest(fs::read(path)?).into()));
        }
    }
    Ok(files)
}

struct Process {
    child: Child,
    capture: NamedTempFile,
}

impl Process {
    fn spawn(executable: &Path, cwd: &Path, args: &[&str]) -> io::Result<Self> {
        let capture = NamedTempFile::new_in(cwd)?;
        let mut command = Command::new(executable);
        command.env_clear();
        for name in ["PATH", "HOME", "JAVA_HOME"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        let child = command
            .current_dir(cwd)
            .env("DATA_DIR", cwd.join("state"))
            .args(args)
            .stdin(Stdio::null())
            .stdout(capture.as_file().try_clone()?)
            .stderr(capture.as_file().try_clone()?)
            .spawn()?;
        Ok(Self { child, capture })
    }

    fn log(&self) -> io::Result<String> {
        Ok(String::from_utf8_lossy(&fs::read(self.capture.path())?).into_owned())
    }

    fn ensure_running(&mut self) -> io::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!(
                "process exited {status}\n{}",
                self.log()?
            )));
        }
        Ok(())
    }

    fn ready(&mut self) -> io::Result<()> {
        let deadline = Instant::now() + DEADLINE;
        while Instant::now() < deadline {
            self.ensure_running()?;
            if let Some(port) = self.log()?.lines().find_map(|line| {
                let (_, address) = line.split_once("Responding at http://127.0.0.1:")?;
                address
                    .split(|char: char| !char.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            }) && raw_http::desktop_http(port, "GET", "/healthz", None, &[], false)
                .is_ok_and(|response| response.starts_with("HTTP/1.1 200 "))
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err(io::Error::other(format!(
            "serve never became ready\n{}",
            self.log()?
        )))
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        let deadline = Instant::now() + DEADLINE;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err(io::Error::other(format!(
            "process never exited\n{}",
            self.log()?
        )))
    }

    fn expect_exit(&mut self, code: i32, diagnostic: Option<&str>) -> io::Result<()> {
        let status = self.wait()?;
        let log = self.log()?;
        if status.code() != Some(code) || diagnostic.is_some_and(|expected| !log.contains(expected))
        {
            return Err(io::Error::other(format!(
                "expected exit {code} and diagnostic {diagnostic:?}, got {status}\n{log}"
            )));
        }
        Ok(())
    }

    fn stop(&mut self) -> io::Result<()> {
        self.ensure_running()?;
        kill_process(Pid::from_child(&self.child), Signal::TERM)?;
        self.wait()?;
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
