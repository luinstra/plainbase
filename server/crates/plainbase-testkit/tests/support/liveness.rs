//! Watchdogs for conformance tests on a single blocking thread.

use std::future::Future;
use std::io::{self, Read};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use plainbase_http::{Blocking, HttpAdmission};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use tokio::runtime::{Builder, Runtime};
use tokio::time::error::Elapsed;

const CHILD_ENV: &str = "PLAINBASE_LIVENESS_CHILD";
const SUITE_DEADLINE: Duration = Duration::from_secs(180);
const CONTROL_OUTER_DEADLINE: Duration = Duration::from_secs(15);
const CONTROL_DETECTION_DEADLINE: Duration = Duration::from_secs(3);
const CONTROL_REQUEST_DEADLINE: Duration = Duration::from_millis(150);
const NESTED_ENTERED: &str = "liveness: nested call entered";
const WATCHDOG_FIRED: &str = "liveness: request watchdog fired";

pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10);

#[must_use]
pub fn in_liveness_child() -> bool {
    std::env::var(CHILD_ENV).as_deref() == Ok("1")
}

pub fn runtime() -> Runtime {
    let blocking_threads = if in_liveness_child() {
        1
    } else {
        64.max(thread::available_parallelism().map_or(1, std::num::NonZero::get))
    };
    Builder::new_multi_thread()
        .max_blocking_threads(blocking_threads)
        .enable_all()
        .build()
        .expect("start conformance runtime")
}

pub async fn request_watchdog<F: Future>(
    request: F,
    deadline: Duration,
) -> Result<F::Output, Elapsed> {
    if in_liveness_child() {
        tokio::time::timeout(deadline, request).await
    } else {
        Ok(request.await)
    }
}

pub fn run_module_child(gate: &str, control: &str, module_cases: usize) {
    // Shared support contains child entry points for other binaries.
    let mut child = TestChild::spawn(&["--skip", gate, "--skip", control, "--skip", "support::"]);
    let deadline = Instant::now() + SUITE_DEADLINE;
    loop {
        if let Some(status) = child.advance(deadline) {
            let output = child.transcript();
            assert!(
                status.success(),
                "conformance child exited {status}\n{output}"
            );
            let summaries: Vec<_> = output
                .lines()
                .filter(|line| line.starts_with("test result: "))
                .collect();
            assert_eq!(summaries.len(), 1, "expected one child summary\n{output}");
            let expected =
                format!("test result: ok. {module_cases} passed; 0 failed; 0 ignored; 0 measured;");
            assert!(
                summaries[0].starts_with(&expected),
                "expected {expected}\n{output}"
            );
            // Preserve the child's test count in the parent's output.
            print!("{output}");
            return;
        }
        if Instant::now() >= deadline {
            let status = child.terminate();
            let output = child.transcript();
            panic!(
                "conformance child hit its external deadline in {}; kill and reap: {status:?}\n{output}",
                last_case(&output).unwrap_or("no reported case")
            );
        }
    }
}

fn last_case(output: &str) -> Option<&str> {
    // With uncaptured output, libtest prints the name before running the test.
    output.lines().rev().find_map(|line| {
        let (name, _) = line.strip_prefix("test ")?.split_once(" ...")?;
        Some(name)
    })
}

pub fn run_deadlock_control(control: &str) {
    let mut child = TestChild::spawn(&["--exact", control]);
    let outer_deadline = Instant::now() + CONTROL_OUTER_DEADLINE;
    let mut detection_deadline = outer_deadline;
    let mut saw_nested_entry = false;
    loop {
        let deadline = outer_deadline.min(detection_deadline);
        let status = child.advance(deadline);
        let output = child.transcript();
        if !saw_nested_entry && output.contains(NESTED_ENTERED) {
            saw_nested_entry = true;
            detection_deadline = Instant::now() + CONTROL_DETECTION_DEADLINE;
        }
        let saw_watchdog = saw_nested_entry
            && output
                .split_once(NESTED_ENTERED)
                .is_some_and(|(_, after)| after.contains(WATCHDOG_FIRED));
        if let Some(status) = status {
            let expected = match (saw_nested_entry, saw_watchdog) {
                (false, _) => NESTED_ENTERED,
                (true, false) => WATCHDOG_FIRED,
                (true, true) => "the parent to kill and reap the wedged child",
            };
            panic!("deadlock control exited {status} while waiting for {expected}\n{output}");
        }
        if saw_watchdog {
            let status = child
                .terminate()
                .expect("kill and reap the deadlock control");
            assert_eq!(status.signal(), Some(Signal::KILL.as_raw()));
            println!("{NESTED_ENTERED}\n{WATCHDOG_FIRED}");
            return;
        }
        let now = Instant::now();
        if now >= outer_deadline || now >= detection_deadline {
            let missing = if saw_nested_entry {
                WATCHDOG_FIRED
            } else {
                NESTED_ENTERED
            };
            let deadline_name = if now >= outer_deadline {
                "external"
            } else {
                "detection"
            };
            let status = child.terminate();
            let output = child.transcript();
            panic!(
                "deadlock control hit its {deadline_name} deadline without `{missing}`; kill and reap: {status:?}\n{output}"
            );
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the child deliberately violates the blocking-pool rule"
)]
pub fn deadlock_child() {
    runtime().block_on(async {
        let admission = Arc::new(HttpAdmission::new());
        assert_eq!(admission.arm(), Ok(true));
        let ticket = admission.try_admit().unwrap();
        let blocking = Blocking::new(());
        let (entered, entry) = tokio::sync::oneshot::channel();
        let hop = blocking.run(&ticket, move |()| {
            let runtime = tokio::runtime::Handle::current();
            let nested = runtime.spawn_blocking(|| {});
            println!("{NESTED_ENTERED}");
            entered.send(()).unwrap();
            runtime.block_on(nested).unwrap();
        });
        tokio::pin!(hop);
        tokio::select! {
            result = &mut hop => panic!("nested call completed before the watchdog: {result:?}"),
            result = entry => result.unwrap(),
        }
        assert!(
            request_watchdog(&mut hop, CONTROL_REQUEST_DEADLINE)
                .await
                .is_err()
        );
        println!("{WATCHDOG_FIRED}");
        // Keep the runtime alive so teardown cannot release the wait by retiring queued work.
        let result = hop.await;
        panic!("nested call completed after the watchdog: {result:?}");
    });
}

struct TestChild {
    process: Child,
    stdout: Option<ChildStdout>,
    output: Vec<u8>,
    status: Option<ExitStatus>,
}

impl TestChild {
    fn spawn(filters: &[&str]) -> Self {
        let mut process = Command::new(std::env::current_exe().expect("locate test binary"))
            .args(["--test-threads=1", "--nocapture", "--color=never"])
            .args(filters)
            .env(CHILD_ENV, "1")
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .expect("start liveness test child");
        let stdout = process.stdout.take();
        Self {
            process,
            stdout,
            output: Vec::new(),
            status: None,
        }
    }

    fn advance(&mut self, deadline: Instant) -> Option<ExitStatus> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Some(stdout) = &mut self.stdout {
            let mut fds = [PollFd::new(&*stdout, PollFlags::IN)];
            let timeout = Timespec::try_from(remaining).expect("bounded liveness deadline");
            match poll(&mut fds, Some(&timeout)) {
                Ok(0) | Err(Errno::INTR) => return None,
                Ok(_) => {}
                Err(error) => panic!("poll liveness child output: {error}"),
            }
            let mut buffer = [0; 8192];
            match stdout.read(&mut buffer) {
                Ok(0) => self.stdout = None,
                Ok(count) => self.output.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => panic!("read liveness child output: {error}"),
            }
        } else {
            // EOF can happen before the process exits. Keep the wait bounded independently.
            self.status = self.process.try_wait().expect("poll liveness child exit");
            if self.status.is_none() {
                thread::sleep(remaining.min(Duration::from_millis(10)));
            }
        }
        self.status
    }

    fn transcript(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.output)
    }

    fn terminate(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status {
            return Ok(status);
        }
        match kill_process_group(Pid::from_child(&self.process), Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(error) => {
                self.process.kill()?;
                self.status = Some(self.process.wait()?);
                return Err(error.into());
            }
        }
        let status = self.process.wait()?;
        self.status = Some(status);
        Ok(status)
    }
}

impl Drop for TestChild {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}
