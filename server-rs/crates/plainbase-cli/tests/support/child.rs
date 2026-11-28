use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(20);
const CLEANUP: Duration = Duration::from_secs(5);
const STREAM_LIMIT: u64 = 65_536;

pub fn plainbase(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plainbase"));
    command.current_dir(cwd).env_clear().envs([
        ("LANG", "C.UTF-8"),
        ("LC_ALL", "C.UTF-8"),
        ("PATH", "/usr/bin:/bin"),
    ]);
    command
}

#[derive(Debug)]
pub struct CliChild {
    process: Child,
    stdout: File,
    stderr: File,
}

impl CliChild {
    pub fn spawn(mut command: Command, cwd: &Path) -> io::Result<Self> {
        // File-backed capture lets the parent poll readiness without racing a pipe reader at exit.
        let stdout = tempfile::tempfile_in(cwd)?;
        let stderr = tempfile::tempfile_in(cwd)?;
        let process = command
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
            .spawn()?;
        Ok(Self {
            process,
            stdout,
            stderr,
        })
    }

    pub fn await_responding(&mut self, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            let status = self.process.try_wait()?;
            let stderr = String::from_utf8_lossy(&read_capture(&self.stderr)?).into_owned();
            if let Some(status) = status {
                return Err(io::Error::other(format!(
                    "serve exited with {status} before readiness:\n{stderr}"
                )));
            }
            if stderr.lines().any(|line| line.contains("Responding at ")) {
                return Ok(());
            }
            if !wait_for_poll(deadline) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("serve never reported readiness:\n{stderr}"),
                ));
            }
        }
    }

    pub fn terminate(&mut self) -> io::Result<()> {
        if self.process.try_wait()?.is_some() {
            return Ok(());
        }
        // This owner is the only reaper, so the child PID cannot be recycled before signalling.
        let status = Command::new("/bin/kill")
            .args(["-TERM", &self.process.id().to_string()])
            .status()?;
        if status.success() || self.process.try_wait()?.is_some() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "could not send SIGTERM: {status}"
            )))
        }
    }

    pub fn wait(&mut self, timeout: Duration) -> io::Result<Output> {
        let status = self.wait_for_exit(timeout)?;
        let stdout = read_capture(&self.stdout)?;
        let stderr = read_capture(&self.stderr)?;
        let status = status.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "owned CLI child did not exit:\nstdout:\n{}\nstderr:\n{}",
                    String::from_utf8_lossy(&stdout),
                    String::from_utf8_lossy(&stderr)
                ),
            )
        })?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.process.try_wait()? {
                return Ok(Some(status));
            }
            if !wait_for_poll(deadline) {
                return Ok(None);
            }
        }
    }
}

impl Drop for CliChild {
    fn drop(&mut self) {
        let _ = self.terminate();
        if !matches!(self.wait_for_exit(CLEANUP), Ok(Some(_))) {
            let _ = self.process.kill();
            let _ = self.wait_for_exit(CLEANUP);
        }
    }
}

fn read_capture(file: &File) -> io::Result<Vec<u8>> {
    let size = file.metadata()?.len();
    let size = usize::try_from(size)
        .ok()
        .filter(|_| size <= STREAM_LIMIT)
        .ok_or_else(|| io::Error::other("CLI child exceeded its stream capture bound"))?;
    let mut bytes = vec![0; size];
    // Positional reads leave the child's write offset untouched even while it is logging.
    file.read_exact_at(&mut bytes, 0)?;
    Ok(bytes)
}

fn wait_for_poll(deadline: Instant) -> bool {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return false;
    }
    thread::sleep(POLL.min(remaining));
    true
}
