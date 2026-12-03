//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/GitExecutor.kt`.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", test))]
use nix::errno::Errno as NixErrno;
#[cfg(any(target_os = "linux", test))]
use nix::unistd::{Pid as NixPid, getpgid};
use plainbase_domain::compat;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Access, OFlags, access, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitOptions, kill_process_group, test_kill_process_group, waitpgid,
};

use crate::git_bundle_dr::ShipStop;

static LIVE_GROUPS: Mutex<Vec<(Pid, &'static str)>> = Mutex::new(Vec::new());
static EXITING: AtomicBool = AtomicBool::new(false);

fn resolve_git_binary(binary: &OsStr, path: Option<&OsStr>) -> io::Result<PathBuf> {
    if binary.as_encoded_bytes().contains(&b'/') {
        return Ok(PathBuf::from(binary));
    }
    // Resolve against the server environment before clearing the child's environment.
    // A miss reports the OS text for ENOENT, and a match that cannot run (a directory or a non-executable file)
    // keeps EACCES, as the JVM's search does.
    let mut failure: io::Error = rustix::io::Errno::NOENT.into();
    for directory in std::env::split_paths(path.unwrap_or(OsStr::new("/bin:/usr/bin"))) {
        let candidate = std::path::absolute(directory.join(binary))?;
        if candidate.is_file() {
            match access(&candidate, Access::EXEC_OK) {
                Ok(()) => return Ok(candidate),
                Err(error) => failure = error.into(),
            }
        } else if candidate.is_dir() {
            failure = rustix::io::Errno::ACCESS.into();
        }
    }
    Err(failure)
}

fn pending_helpers(stdout: bool, stderr: bool, stdin: bool) -> String {
    let helpers = [
        (stdout, "git-stdout-drain"),
        (stderr, "git-stderr-drain"),
        (stdin, "git-stdin-writer"),
    ]
    .into_iter()
    .filter_map(|(pending, name)| pending.then_some(name))
    .collect::<Vec<_>>()
    .join(",");
    if helpers.is_empty() {
        "none".to_owned()
    } else {
        helpers
    }
}

/// Kills the currently owned Git groups before an early server exit.
pub fn kill_live_groups() {
    EXITING.store(true, Ordering::SeqCst);
    let deadline =
        Instant::now() + Duration::from_secs(GitExecutor::DEFAULT_TIMEOUT_SECONDS as u64);
    let mut warned = Vec::new();
    loop {
        let groups = LIVE_GROUPS.lock().unwrap_or_else(PoisonError::into_inner);
        for &(group, operation) in groups.iter() {
            if let Err(failure) = terminate_group(group)
                && !warned.contains(&group)
            {
                warn_termination_unavailable(operation, failure);
                warned.push(group);
            }
        }
        let pending = !groups.is_empty();
        drop(groups);
        if !pending || Instant::now() >= deadline {
            break;
        }
        // A fork in progress can survive a group kill. Let the invocation owner reap between retries.
        std::thread::sleep(
            Duration::from_millis(GitExecutor::PROCESS_OBSERVATION_CADENCE_MILLIS)
                .min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

/// Kills the whole group; a group that is already gone counts as terminated.
fn terminate_group(group: Pid) -> Result<(), Errno> {
    match kill_process_group(group, Signal::KILL) {
        Err(Errno::SRCH) => Ok(()),
        result => result,
    }
}

fn warn_termination_unavailable(operation: &str, failure: Errno) {
    tracing::warn!(error = %compat::error_chain(&failure), "git {operation} process termination was unavailable");
}

/// Returns a fixed diagnostic category without echoing untrusted arguments.
pub fn git_operation_category(args: &[impl AsRef<OsStr>]) -> &'static str {
    let index = if args.first().is_some_and(|arg| arg.as_ref() == "-c")
        && args.get(1).is_some_and(|arg| {
            matches!(
                arg.as_ref().to_str(),
                Some("core.useReplaceRefs=false" | "fetch.fsckObjects=true")
            )
        }) {
        2
    } else {
        0
    };
    match args.get(index).and_then(|arg| arg.as_ref().to_str()) {
        Some("bundle") => "bundle",
        Some("commit-tree") => "commit-tree",
        Some("diff") => "diff",
        Some("fetch") => "fetch",
        Some("gc") => "gc",
        Some("hash-object") => "hash-object",
        Some("init") => "init",
        Some("log") => "log",
        Some("ls-tree") => "ls-tree",
        Some("maintenance") => "maintenance",
        Some("merge-base") => "merge-base",
        Some("read-tree") => "read-tree",
        Some("reset") => "reset",
        Some("rev-parse") => "rev-parse",
        Some("status") => "status",
        Some("symbolic-ref") => "symbolic-ref",
        Some("update-index") => "update-index",
        Some("update-ref") => "update-ref",
        Some("write-tree") => "write-tree",
        _ => "run",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitAbnormalCause {
    Timeout,
    /// The bundle ship's stop was requested while the invocation ran.
    Interruption,
    OutputOverflow,
    HelperFailure,
}

impl GitAbnormalCause {
    fn name(self) -> &'static str {
        match self {
            Self::Timeout => "TIMEOUT",
            Self::Interruption => "INTERRUPTION",
            Self::OutputOverflow => "OUTPUT_OVERFLOW",
            Self::HelperFailure => "HELPER_FAILURE",
        }
    }
}

/// Preserves the first abnormal cause; cleanup fallout cannot replace it.
#[derive(Debug, Default)]
pub struct GitAbnormalCauseLatch {
    first: Mutex<Option<(GitAbnormalCause, Option<io::Error>)>>,
}

impl GitAbnormalCauseLatch {
    #[must_use]
    pub fn latch(&self, cause: GitAbnormalCause, failure: Option<io::Error>) -> bool {
        let mut first = self.first.lock().unwrap_or_else(PoisonError::into_inner);
        if first.is_some() {
            return false;
        }
        *first = Some((cause, failure));
        true
    }

    #[must_use]
    pub fn cause(&self) -> Option<GitAbnormalCause> {
        self.first
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|(cause, _)| *cause)
    }

    pub fn failure(&self) -> Option<String> {
        self.first
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|(_, failure)| failure.as_ref().map(|failure| compat::error_chain(failure)))
    }

    fn helper_failed(&self, failure: io::Error, operation: &str) {
        // IO failures after escalation are expected cleanup, not a replacement cause.
        if self.cause().is_some() {
            tracing::debug!(
                error = %compat::error_chain(&failure),
                "git {operation} helper ended during expected cleanup"
            );
        } else {
            let _ = self.latch(GitAbnormalCause::HelperFailure, Some(failure));
        }
    }
}

/// The single hermetic Git chokepoint: pinned config, isolated environment and no shell.
/// Each invocation owns a process group until its child, pipes and group have completed.
/// The deadline bounds normal completion. Escalation can outlive it because releasing a
/// caller's lock while its processes or pipes remain active would abandon owned work.
/// A descendant that leaves the group while holding a pipe escapes the group kill and keeps
/// the invocation pending until something outside terminates it.
#[derive(Debug, Clone)]
pub struct GitExecutor {
    work_tree: PathBuf,
    home: PathBuf,
    timeout_seconds: i64,
    git_binary: OsString,
    max_stdout_bytes: i64,
    max_stderr_bytes: i64,
    process_observation_cadence: Duration,
}

impl GitExecutor {
    pub const DEFAULT_TIMEOUT_SECONDS: i64 = 30;
    pub const DEFAULT_MAX_STDOUT_BYTES: i64 = 64 * 1024 * 1024;
    pub const DEFAULT_MAX_STDERR_BYTES: i64 = 1024 * 1024;
    pub const PROCESS_OBSERVATION_CADENCE_MILLIS: u64 = 25;

    pub fn new(work_tree: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self::with_options(
            work_tree,
            home,
            Self::DEFAULT_TIMEOUT_SECONDS,
            "git",
            Self::DEFAULT_MAX_STDOUT_BYTES,
            Self::DEFAULT_MAX_STDERR_BYTES,
        )
    }

    pub fn with_options(
        work_tree: impl Into<PathBuf>,
        home: impl Into<PathBuf>,
        timeout_seconds: i64,
        git_binary: impl Into<OsString>,
        max_stdout_bytes: i64,
        max_stderr_bytes: i64,
    ) -> Self {
        Self {
            work_tree: work_tree.into(),
            home: home.into(),
            timeout_seconds,
            git_binary: git_binary.into(),
            max_stdout_bytes,
            max_stderr_bytes,
            process_observation_cadence: Duration::from_millis(
                Self::PROCESS_OBSERVATION_CADENCE_MILLIS,
            ),
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn with_fast_process_observation_for_tests(mut self) -> Self {
        self.process_observation_cadence = Duration::from_millis(1);
        self
    }

    pub fn run(
        &self,
        args: &[impl AsRef<OsStr>],
        env: &[(&str, &str)],
        stdin: Option<&[u8]>,
        timeout_seconds_override: Option<i64>,
    ) -> GitResult {
        self.run_internal(
            args,
            env,
            stdin,
            Target::WorkTree(None),
            timeout_seconds_override.unwrap_or(self.timeout_seconds),
            Instant::now,
        )
    }

    /// [`run`](Self::run) that a requested ship stop cuts short: the stop becomes the invocation's abnormal cause, so
    /// the whole group is killed and reaped and the result is exit -1 with the interruption diagnostic. Only the bundle
    /// ship can make a stop, so no commit, maintenance, restore or rebuild invocation can be cut short this way.
    pub(crate) fn run_stoppable(
        &self,
        args: &[impl AsRef<OsStr>],
        timeout_seconds_override: Option<i64>,
        stop: &ShipStop,
    ) -> GitResult {
        self.run_internal(
            args,
            &[],
            None,
            Target::WorkTree(Some(stop)),
            timeout_seconds_override.unwrap_or(self.timeout_seconds),
            Instant::now,
        )
    }

    /// Probes the binary independently of whether the work tree exists.
    pub fn version_probe(&self) -> GitResult {
        self.run_internal(
            &["--version"],
            &[],
            None,
            Target::VersionProbe,
            self.timeout_seconds,
            Instant::now,
        )
    }

    #[must_use]
    pub fn parse_sha(stdout: &[u8]) -> Option<String> {
        // Decode and split like the JVM server, including bare CR and Java whitespace.
        // Valid object ids are ASCII, where byte counts and UTF-16 lengths agree.
        let text = compat::decode_to_string(stdout);
        compat::lines(&text)
            .map(compat::trim)
            .find(|line| {
                matches!(line.len(), 40 | 64)
                    && line
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
            .map(str::to_owned)
    }

    fn run_internal(
        &self,
        args: &[impl AsRef<OsStr>],
        env: &[(&str, &str)],
        stdin: Option<&[u8]>,
        target: Target<'_>,
        timeout_seconds: i64,
        start_clock: impl FnOnce() -> Instant,
    ) -> GitResult {
        let (operation, stop) = match target {
            Target::WorkTree(stop) => (git_operation_category(args), stop),
            Target::VersionProbe => ("versionProbe", None),
        };
        // Serialize spawn/registration with emergency kills so no started group is missed.
        let mut groups = LIVE_GROUPS.lock().unwrap_or_else(PoisonError::into_inner);
        let spawn = resolve_git_binary(&self.git_binary, std::env::var_os("PATH").as_deref())
            .and_then(|binary| {
                let mut command = Command::new(binary);
                if let Target::WorkTree(_) = target {
                    command.arg("-C").arg(&self.work_tree);
                }
                // Disable repository-controlled hooks and keep maintenance in the foreground.
                // Disabling fsmonitor prevents work from escaping invocation completion.
                command
                    .args(PINNED_CONFIG)
                    .args(args)
                    .env_clear()
                    .env("HOME", &self.home)
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_SYSTEM", "/dev/null")
                    .env("LC_ALL", "C")
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .env("GIT_ASKPASS", "true")
                    .env("GIT_OPTIONAL_LOCKS", "0")
                    .env("GIT_LITERAL_PATHSPECS", "1")
                    .envs(env.iter().copied())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .process_group(0);

                command.spawn()
            });
        let mut child = match spawn {
            Ok(child) => child,
            Err(failure) => {
                tracing::warn!(
                    error = %compat::error_chain(&failure),
                    "git {operation} could not be started (is git installed?)"
                );
                return GitResult {
                    exit_code: -1,
                    stdout: Vec::new(),
                    stderr: format!(
                        "Cannot run program \"{}\": {failure}",
                        self.git_binary.to_string_lossy()
                    ),
                };
            }
        };
        // A successfully spawned Unix child always has a positive representable pid.
        let group = Pid::from_child(&child);
        groups.push((group, operation));
        drop(groups);
        let started = start_clock();
        // JVM seconds-to-nanoseconds conversion saturates instead of overflowing.
        let budget =
            Duration::from_nanos(timeout_seconds.max(0).saturating_mul(1_000_000_000) as u64);
        let causes = GitAbnormalCauseLatch::default();
        let stdout = prepare_pipe(child.stdout.take(), &causes, operation);
        let stderr = prepare_pipe(child.stderr.take(), &causes, operation);
        let mut input = prepare_pipe(child.stdin.take(), &causes, operation);
        let mut remaining_input = stdin.unwrap_or_default();
        if remaining_input.is_empty() {
            input = None;
        }
        let mut stdout = OutputPipe::new(stdout, self.max_stdout_bytes);
        let mut stderr = OutputPipe::new(stderr, self.max_stderr_bytes);
        let mut exit_code = None;
        let mut pending_logged = false;
        let mut group_empty = false;
        let mut termination_warned = false;
        // Nothing in the Rust server interrupts threads, so interrupt capture and restoration have no counterpart. A
        // ship stop takes the interruption's place, observed at the same cadence and even when requested before spawn.
        loop {
            if stop.is_some_and(ShipStop::git_stop_requested) {
                let _ = causes.latch(GitAbnormalCause::Interruption, None);
            }
            if started.elapsed() >= budget {
                let _ = causes.latch(GitAbnormalCause::Timeout, None);
            }
            if causes.cause().is_some() {
                // The kill repeats every poll until the group is empty; a member it cannot reach warns once.
                if !group_empty
                    && let Err(failure) = terminate_group(group)
                    && !termination_warned
                {
                    warn_termination_unavailable(operation, failure);
                    termination_warned = true;
                }
                if !pending_logged {
                    tracing::warn!(
                        "git {operation} completion pending after {}ms; processes=group#{} helpers={} cause={}",
                        started.elapsed().as_millis(),
                        group.as_raw_pid(),
                        pending_helpers(
                            stdout.pipe.is_some(),
                            stderr.pipe.is_some(),
                            input.is_some()
                        ),
                        causes.cause().map(GitAbnormalCause::name).unwrap_or("null")
                    );
                    pending_logged = true;
                }
            }
            reap_child(&mut child, &mut exit_code, &causes, operation);
            stdout.drain(&causes, operation);
            stderr.drain(&causes, operation);
            if let Some(pipe) = input.as_mut() {
                match pipe.write(&remaining_input[..remaining_input.len().min(DRAIN_CHUNK_BYTES)]) {
                    Ok(0) => {
                        causes.helper_failed(
                            io::Error::new(
                                io::ErrorKind::WriteZero,
                                "failed to write whole buffer",
                            ),
                            operation,
                        );
                        input = None;
                    }
                    Ok(count) => {
                        remaining_input = &remaining_input[count..];
                        if remaining_input.is_empty() {
                            input = None;
                        }
                    }
                    Err(failure)
                        if matches!(
                            failure.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(failure) => {
                        causes.helper_failed(failure, operation);
                        input = None;
                    }
                }
            }
            if !group_empty && exit_code.is_some() {
                group_empty = reap_group(group, &causes, operation);
            }
            // A stop requested by now is still the invocation's cause, even when this turn observed completion, and it
            // wins over a deadline that expired on the same turn, as at the top of the loop. Check the original deadline
            // again after it: completion observed after expiry is still a timeout.
            if stop.is_some_and(ShipStop::git_stop_requested) {
                let _ = causes.latch(GitAbnormalCause::Interruption, None);
            }
            if started.elapsed() >= budget {
                let _ = causes.latch(GitAbnormalCause::Timeout, None);
            }
            if group_empty && stdout.pipe.is_none() && stderr.pipe.is_none() && input.is_none() {
                break;
            }
            let mut fds = Vec::with_capacity(3);
            if let Some(pipe) = &stdout.pipe {
                fds.push(PollFd::new(pipe, PollFlags::IN));
            }
            if let Some(pipe) = &stderr.pipe {
                fds.push(PollFd::new(pipe, PollFlags::IN));
            }
            if let Some(pipe) = &input {
                fds.push(PollFd::new(pipe, PollFlags::OUT));
            }
            let slice = if causes.cause().is_some() {
                // Faster exit observation in tests must keep the normal kill and reap pacing.
                Duration::from_millis(Self::PROCESS_OBSERVATION_CADENCE_MILLIS)
            } else {
                self.process_observation_cadence
                    .min(budget.saturating_sub(started.elapsed()))
            };
            let timeout = Timespec {
                tv_sec: 0,
                tv_nsec: slice.subsec_nanos().into(),
            };
            if let Err(failure) = poll(&mut fds, Some(&timeout))
                && failure != Errno::INTR
            {
                causes.helper_failed(failure.into(), operation);
            }
        }
        // The group has been retired, so the exit can finish without reporting a Git failure.
        while EXITING.load(Ordering::SeqCst) {
            std::thread::park();
        }
        let captured_stderr = compat::decode_to_string(&stderr.bytes);
        let Some(cause) = causes.cause() else {
            return GitResult {
                exit_code: exit_code.unwrap_or(-1),
                stdout: stdout.bytes,
                stderr: captured_stderr,
            };
        };
        let diagnostic = match cause {
            GitAbnormalCause::Timeout => {
                format!("git {operation} timed out while completing the invocation")
            }
            GitAbnormalCause::Interruption => {
                format!("git {operation} interrupted while completing the invocation")
            }
            GitAbnormalCause::OutputOverflow => format!(
                "git {operation} output exceeded the in-memory read cap ({} MiB stdout / {} MiB stderr) and was force-killed \u{2014} repo history/diff too large for an in-memory read",
                self.max_stdout_bytes / (1024 * 1024),
                self.max_stderr_bytes / (1024 * 1024)
            ),
            GitAbnormalCause::HelperFailure => {
                format!("git {operation} helper failed while completing the invocation")
            }
        };
        let stderr = if cause == GitAbnormalCause::HelperFailure && !captured_stderr.is_empty() {
            format!("{diagnostic}\n{captured_stderr}")
        } else {
            diagnostic
        };
        if let Some(failure) = causes.failure() {
            tracing::error!(error = %failure, "{stderr}");
        } else {
            tracing::error!("{stderr}");
        }
        GitResult {
            exit_code: -1,
            stdout: stdout.bytes,
            stderr,
        }
    }
}

/// What an invocation runs against and what may cut it short.
#[derive(Clone, Copy)]
enum Target<'a> {
    /// `git -C <work tree> ...`, cut short only by the ship stop it was given, if any.
    WorkTree(Option<&'a ShipStop>),
    /// The binary probe, which must not depend on the work tree existing.
    VersionProbe,
}

fn prepare_pipe<T: AsFd>(
    pipe: Option<T>,
    causes: &GitAbnormalCauseLatch,
    operation: &str,
) -> Option<T> {
    let Some(pipe) = pipe else {
        causes.helper_failed(io::Error::other("git pipe unavailable"), operation);
        return None;
    };
    match fcntl_getfl(&pipe).and_then(|flags| fcntl_setfl(&pipe, flags | OFlags::NONBLOCK)) {
        Ok(()) => Some(pipe),
        Err(failure) => {
            causes.helper_failed(failure.into(), operation);
            None
        }
    }
}

struct OutputPipe<T> {
    pipe: Option<T>,
    bytes: Vec<u8>,
    cap: i64,
}

impl<T: Read> OutputPipe<T> {
    fn new(pipe: Option<T>, cap: i64) -> Self {
        Self {
            pipe,
            bytes: Vec::new(),
            cap,
        }
    }

    fn drain(&mut self, causes: &GitAbnormalCauseLatch, operation: &str) {
        let Some(pipe) = self.pipe.as_mut() else {
            return;
        };
        // One bounded read per turn keeps both outputs and stdin progressing under a flood.
        let mut chunk = [0; DRAIN_CHUNK_BYTES];
        match pipe.read(&mut chunk) {
            Ok(0) => self.pipe = None,
            Ok(count) => {
                if count as u64 > (self.cap.max(0) as u64).saturating_sub(self.bytes.len() as u64) {
                    let _ = causes.latch(GitAbnormalCause::OutputOverflow, None);
                    self.pipe = None;
                } else {
                    self.bytes.extend_from_slice(&chunk[..count]);
                }
            }
            Err(failure)
                if matches!(
                    failure.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(failure) => {
                causes.helper_failed(failure, operation);
                self.pipe = None;
            }
        }
    }
}

fn reap_child(
    child: &mut Child,
    exit_code: &mut Option<i32>,
    causes: &GitAbnormalCauseLatch,
    operation: &str,
) {
    if exit_code.is_some() {
        return;
    }
    observe_child_exit(child.try_wait(), exit_code, causes, operation);
}

fn observe_child_exit(
    result: io::Result<Option<ExitStatus>>,
    exit_code: &mut Option<i32>,
    causes: &GitAbnormalCauseLatch,
    operation: &str,
) {
    match result {
        Ok(Some(status)) => {
            *exit_code = Some(
                status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
            )
        }
        Ok(None) => {}
        Err(failure) if failure.kind() == io::ErrorKind::Interrupted => {}
        Err(failure) => {
            causes.helper_failed(failure, operation);
            // A failed wait cannot supply a status; continue through group kill and reaping.
            *exit_code = Some(-1);
        }
    }
}

#[must_use]
fn reap_group(group: Pid, causes: &GitAbnormalCauseLatch, operation: &str) -> bool {
    // As PID 1, orphaned descendants become our children. Reap only this invocation's group,
    // after std has reaped the direct child, so unrelated invocations keep their exit statuses.
    let children_reaped = loop {
        match waitpgid(group, WaitOptions::NOHANG) {
            Ok(Some(_)) => continue,
            Err(Errno::INTR) => continue,
            Ok(None) => break false,
            Err(Errno::CHILD) => break true,
            Err(failure) => {
                causes.helper_failed(failure.into(), operation);
                break false;
            }
        }
    };
    let mut groups = LIVE_GROUPS.lock().unwrap_or_else(PoisonError::into_inner);
    match group_has_live_members(group) {
        Ok(false) if children_reaped => {
            groups.retain(|&(live, _)| live != group);
            true
        }
        Ok(_) => false,
        Err(failure) => {
            causes.helper_failed(failure, operation);
            false
        }
    }
}

fn group_has_live_members(group: Pid) -> io::Result<bool> {
    match test_kill_process_group(group) {
        Err(Errno::SRCH) => return Ok(false),
        Ok(()) | Err(Errno::PERM) => {}
        Err(failure) => return Err(failure.into()),
    }
    #[cfg(target_os = "linux")]
    {
        // Unreaped orphans can persist forever under a non-reaping parent outside our ancestry.
        proc_group_has_live_members(std::path::Path::new("/proc"), group)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // macOS has no procfs. EPERM remains pending until the adopting parent reaps its zombies.
        Ok(true)
    }
}

#[cfg(any(target_os = "linux", test))]
fn proc_group_has_live_members(proc_root: &std::path::Path, group: Pid) -> io::Result<bool> {
    proc_group_has_live_members_with_reader(
        proc_root,
        group,
        |path| std::fs::read(path),
        // Linux can report group 0 for kernel threads or when the group leader is outside our PID namespace.
        // Use nix for the lookup because rustix's Pid cannot hold 0.
        |pid| getpgid(Some(NixPid::from_raw(pid.as_raw_pid()))).map(NixPid::as_raw),
    )
}

#[cfg(any(target_os = "linux", test))]
fn proc_group_has_live_members_with_reader(
    proc_root: &std::path::Path,
    group: Pid,
    mut read_stat: impl FnMut(&std::path::Path) -> io::Result<Vec<u8>>,
    mut get_process_group: impl FnMut(Pid) -> nix::Result<i32>,
) -> io::Result<bool> {
    let mut pending = false;
    for entry in std::fs::read_dir(proc_root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
            .filter(|pid| *pid > 0)
            .and_then(Pid::from_raw)
        else {
            continue;
        };
        let stat_path = entry.path().join("stat");
        let mut read_record = || match read_stat(&stat_path) {
            // An exiting process can leave an empty record after its entry was listed.
            Ok(stat) if stat.is_empty() => Ok(None),
            Ok(stat) => proc_stat_group(&stat, pid.as_raw_pid()).map(Some),
            // Processes can exit between enumeration and opening (NotFound) or reading (ESRCH) their stat record.
            Err(failure)
                if failure.kind() == io::ErrorKind::NotFound
                    || failure.raw_os_error() == Some(Errno::SRCH.raw_os_error()) =>
            {
                Ok(None)
            }
            Err(failure) if failure.kind() == io::ErrorKind::PermissionDenied => {
                // Procfs can hide the stat record while getpgid still sees membership.
                // An unreadable member of our group keeps the scan pending since its state is unknown.
                match get_process_group(pid) {
                    Ok(actual_group) => pending |= actual_group == group.as_raw_pid(),
                    Err(NixErrno::ESRCH) => {}
                    Err(failure) => return Err(failure.into()),
                }
                Ok(None)
            }
            Err(failure) => Err(failure),
        };
        let Some((mut state, mut pgid, mut threads)) = read_record()? else {
            continue;
        };
        // Reopen once because the released PID may be gone or resolve to a new leader after exec.
        // A second released record still has an unknown group, so it keeps the scan pending.
        if (pgid, threads) == (-1, 0) {
            let Some(record) = read_record()? else {
                continue;
            };
            (state, pgid, threads) = record;
            pending |= pgid == -1;
        }
        // A zombie leader can retain live threads; only a single-thread zombie proves completion.
        if pgid == group.as_raw_pid() && (state != b'Z' || threads > 1) {
            return Ok(true);
        }
    }
    Ok(pending)
}

#[cfg(any(target_os = "linux", test))]
fn proc_stat_group(stat: &[u8], expected_pid: i32) -> io::Result<(u8, i32, i32)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid process stat record");
    let open = stat
        .iter()
        .position(|byte| *byte == b'(')
        .ok_or_else(invalid)?;
    // Command names may contain whitespace, closing parentheses and non-UTF-8 bytes.
    let close = stat
        .iter()
        .rposition(|byte| *byte == b')')
        .filter(|close| *close > open)
        .ok_or_else(invalid)?;
    let number = |bytes: &[u8]| -> io::Result<i32> {
        std::str::from_utf8(bytes)
            .map_err(|_| invalid())?
            .trim()
            .parse()
            .map_err(|_| invalid())
    };
    if number(&stat[..open])? != expected_pid || expected_pid <= 0 {
        return Err(invalid());
    }
    let mut fields = stat[close + 1..]
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty());
    let state = fields.next().ok_or_else(invalid)?;
    if state.len() != 1 || !b"RSDZTtXxKWPI".contains(&state[0]) {
        return Err(invalid());
    }
    if number(fields.next().ok_or_else(invalid)?)? < 0 {
        return Err(invalid());
    }
    let group = number(fields.next().ok_or_else(invalid)?)?;
    let threads = number(fields.nth(14).ok_or_else(invalid)?)?;
    // Linux prints group -1 and zero threads for a task released during the read. The scan reads it once more.
    if (group < 0 || threads < 1) && (group, threads) != (-1, 0) {
        return Err(invalid());
    }
    Ok((state[0], group, threads))
}

const DRAIN_CHUNK_BYTES: usize = 64 * 1024;
const PINNED_CONFIG: &[&str] = &[
    "-c",
    "core.autocrlf=false",
    "-c",
    "core.eol=lf",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "init.defaultBranch=main",
    "-c",
    "core.quotePath=false",
    "-c",
    "core.precomposeUnicode=false",
    "-c",
    "log.showSignature=false",
    "-c",
    "protocol.ext.allow=never",
    "-c",
    "maintenance.autoDetach=false",
    "-c",
    "gc.autoDetach=false",
    "-c",
    "core.fsmonitor=",
];

/// A nonzero exit is an ordinary invocation result. Output streams remain distinct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitResult {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl GitResult {
    #[must_use]
    pub fn ok(&self) -> bool {
        self.exit_code == 0
    }

    pub fn stdout_text(&self) -> String {
        compat::decode_to_string(&self.stdout)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fmt;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::mpsc;

    #[derive(Clone, Default)]
    pub(crate) struct LogCapture(pub(crate) Arc<Mutex<Vec<LogFields>>>);

    impl LogCapture {
        pub(crate) fn capture<T>(&self, body: impl FnOnce() -> T) -> T {
            // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
            let _interest_guard = tracing::Dispatch::new(self.clone());
            tracing::subscriber::with_default(self.clone(), body)
        }
    }

    /// One captured event's fields by name, and its level.
    pub(crate) struct LogFields(
        pub(crate) BTreeMap<String, String>,
        pub(crate) tracing::Level,
    );

    impl tracing::field::Visit for LogFields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
            self.0.insert(field.name().to_owned(), format!("{value:?}"));
        }
    }

    impl tracing::Subscriber for LogCapture {
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Thread-local subscribers must not cache another thread's interest globally.
            tracing::subscriber::Interest::sometimes()
        }
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = LogFields(BTreeMap::new(), *event.metadata().level());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    macro_rules! fixture {
        ($name:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/executor/",
                $name
            ))
        };
    }

    pub(crate) fn install_test_script(path: &Path, script: &str, mode: Option<&str>) {
        // A concurrent fork in the test process could inherit a writable script FD and cause ETXTBSY.
        let status = Command::new("/bin/sh")
            .args([
                "-ec",
                r#"printf '%s' "$2" > "$1"
if [ -n "$3" ]; then
    exec /bin/chmod "$3" "$1"
fi"#,
                "install-test-script",
            ])
            .arg(path)
            .arg(script)
            .arg(mode.unwrap_or_default())
            .status()
            .expect("could not run script installer");
        assert!(
            status.success(),
            "installing {} failed: {status}",
            path.display()
        );
    }

    #[test]
    fn proc_stat_records_and_zombie_only_groups() {
        let fixture = FakeGit::new(fixture!("exit.sh"));
        let proc_root = fixture.root.join("proc");
        fs::create_dir(&proc_root).unwrap();
        let cases: Vec<_> = fixture!("proc-stat.tsv").lines().collect();
        assert_eq!(cases.len(), 15);
        for case in cases {
            let fields: Vec<_> = case.split('\t').collect();
            let pid = fields[2].parse().unwrap();
            let result = proc_stat_group(fields[1].as_bytes(), pid);
            if fields[3] == "ERR" {
                assert_eq!(
                    result.unwrap_err().kind(),
                    io::ErrorKind::InvalidData,
                    "{case}"
                );
            } else {
                assert_eq!(
                    result.unwrap(),
                    (
                        fields[3].as_bytes()[0],
                        fields[4].parse().unwrap(),
                        fields[5].parse().unwrap()
                    ),
                    "{case}"
                );
                let directory = proc_root.join(fields[2]);
                fs::create_dir(&directory).unwrap();
                fs::write(directory.join("stat"), fields[1]).unwrap();
            }
        }
        let group = Pid::from_raw(42).unwrap();
        assert!(
            proc_group_has_live_members(&proc_root, Pid::from_raw(44).unwrap()).unwrap(),
            "a zombie leader can still have live threads"
        );
        assert!(proc_group_has_live_members(&proc_root, group).unwrap());
        fs::remove_dir_all(proc_root.join("101")).unwrap();
        assert!(
            !proc_group_has_live_members(&proc_root, group).unwrap(),
            "a zombie-only group is complete"
        );
        // Disappearing processes are normal; invalid data and other I/O failures still surface.
        fs::create_dir(proc_root.join("200")).unwrap();
        assert!(!proc_group_has_live_members(&proc_root, group).unwrap());
        fs::write(proc_root.join("200/stat"), b"").unwrap();
        assert!(
            !proc_group_has_live_members(&proc_root, group).unwrap(),
            "an exiting process can leave an empty record"
        );
        fs::remove_file(proc_root.join("200/stat")).unwrap();
        fs::create_dir(proc_root.join("200/stat")).unwrap();
        assert!(proc_group_has_live_members(&proc_root, group).is_err());
        fs::remove_dir(proc_root.join("200/stat")).unwrap();
        let invalid = fixture!("proc-stat.tsv")
            .lines()
            .find(|case| case.starts_with("missing-close\t"))
            .unwrap()
            .split('\t')
            .nth(1)
            .unwrap();
        fs::write(proc_root.join("200/stat"), invalid).unwrap();
        assert_eq!(
            proc_group_has_live_members(&proc_root, group)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    pub(crate) struct FakeGit {
        _directory: tempfile::TempDir,
        root: PathBuf,
        pub(crate) home: PathBuf,
        binary: PathBuf,
    }

    impl FakeGit {
        pub(crate) fn new(script: &str) -> Self {
            // Cargo can be container PID 1 without reaping orphans. Adopt fixture descendants
            // here so each invocation can reap its own group instead of waiting on Cargo.
            #[cfg(target_os = "linux")]
            rustix::process::set_child_subreaper(Some(rustix::process::getpid())).unwrap();
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().to_owned();
            let home = root.join("home");
            fs::create_dir(&home).unwrap();
            let binary = root.join("fake-git");
            install_test_script(&binary, script, Some("755"));
            Self {
                _directory: directory,
                root,
                home,
                binary,
            }
        }

        fn executor(&self) -> GitExecutor {
            self.options(
                30,
                GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
                GitExecutor::DEFAULT_MAX_STDERR_BYTES,
            )
        }

        pub(crate) fn options(&self, timeout: i64, stdout: i64, stderr: i64) -> GitExecutor {
            GitExecutor::with_options(
                &self.root,
                &self.home,
                timeout,
                &self.binary,
                stdout,
                stderr,
            )
        }
    }

    #[test]
    fn binary_lookup_uses_the_server_path_before_the_child_environment_is_cleared() {
        let script = "#!/bin/sh\necho FAKE-GIT-FROM-PARENT-PATH\n";
        let fixture = FakeGit::new(script);
        let binary = fixture.root.join("git");
        install_test_script(&binary, script, Some("755"));
        let path = std::env::join_paths([fixture.root.as_path(), std::path::Path::new("/usr/bin")])
            .unwrap();
        let resolved = resolve_git_binary(OsStr::new("git"), Some(&path)).unwrap();
        let output = Command::new(&resolved).env_clear().output().unwrap();
        assert_eq!(
            compat::decode_to_string(&output.stdout).trim(),
            "FAKE-GIT-FROM-PARENT-PATH"
        );
        assert_eq!(resolved, binary);
    }

    #[test]
    fn binary_lookup_bypasses_path_for_a_name_containing_a_slash() {
        assert_eq!(
            resolve_git_binary(OsStr::new("./git"), Some(OsStr::new("/nonexistent"))).unwrap(),
            PathBuf::from("./git")
        );
    }

    #[test]
    fn binary_lookup_skips_non_executable_files_and_directories_and_fails_when_missing() {
        let script = "#!/bin/sh\nexit 0\n";
        let fixture = FakeGit::new(script);
        let blocked = fixture.root.join("blocked");
        let directory = fixture.root.join("directory");
        fs::create_dir(&blocked).unwrap();
        fs::create_dir(&directory).unwrap();
        install_test_script(&blocked.join("git"), "not executable", Some("644"));
        fs::create_dir(directory.join("git")).unwrap();
        install_test_script(&fixture.root.join("git"), script, Some("755"));
        let path = std::env::join_paths([&blocked, &directory, &fixture.root]).unwrap();
        assert_eq!(
            resolve_git_binary(OsStr::new("git"), Some(&path)).unwrap(),
            fixture.root.join("git")
        );
        let missing = resolve_git_binary(OsStr::new("missing-git"), Some(&path)).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            missing.raw_os_error(),
            Some(rustix::io::Errno::NOENT.raw_os_error())
        );
        let only_directory = std::env::join_paths([&directory]).unwrap();
        let unrunnable = resolve_git_binary(OsStr::new("git"), Some(&only_directory)).unwrap_err();
        assert_eq!(unrunnable.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn pending_helpers_lists_only_pending_names_with_no_trailing_separator() {
        assert_eq!(
            pending_helpers(true, true, false),
            "git-stdout-drain,git-stderr-drain"
        );
        assert_eq!(pending_helpers(false, false, false), "none");
        assert_eq!(pending_helpers(false, false, true), "git-stdin-writer");
        assert_eq!(
            pending_helpers(true, true, true),
            "git-stdout-drain,git-stderr-drain,git-stdin-writer"
        );
    }

    #[test]
    fn the_assembled_argv_pins_the_c_config_the_args() {
        let fixture = FakeGit::new(fixture!("argv.sh"));
        let result = fixture.executor().run(&["write-tree"], &[], None, None);
        assert!(result.ok(), "{result:?}");
        let expected =
            fixture!("expected-argv.txt").replace("WORK_TREE", fixture.root.to_str().unwrap());
        assert_eq!(result.stdout_text(), expected);
    }

    #[test]
    fn operation_diagnostics_use_only_safe_git_categories() {
        let cases = fixture!("categories.tsv");
        assert_eq!(cases.lines().count(), 5);
        for line in cases.lines() {
            let mut fields: Vec<_> = line.split('\t').collect();
            let expected = fields.pop().unwrap();
            assert_eq!(git_operation_category(&fields), expected);
        }
        assert_eq!(git_operation_category(&[] as &[&str]), "run");
    }

    #[test]
    fn the_environment_is_hermetic_pinned_home_nulled_config_no_prompt_ambient_home_cannot_leak() {
        let fixture = FakeGit::new(fixture!("env.sh"));
        let result = fixture.executor().run(&["write-tree"], &[], None, None);
        assert!(result.ok(), "{result:?}");
        let text = result.stdout_text();
        let vars: std::collections::BTreeMap<_, _> = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        assert_eq!(vars.get("HOME"), Some(&fixture.home.to_str().unwrap()));
        assert_eq!(vars.get("GIT_CONFIG_GLOBAL"), Some(&"/dev/null"));
        assert_eq!(vars.get("GIT_CONFIG_SYSTEM"), Some(&"/dev/null"));
        assert_eq!(vars.get("LC_ALL"), Some(&"C"));
        assert_eq!(vars.get("GIT_TERMINAL_PROMPT"), Some(&"0"));
        assert_eq!(vars.get("GIT_ASKPASS"), Some(&"true"));
        assert_eq!(vars.get("GIT_OPTIONAL_LOCKS"), Some(&"0"));
        assert_eq!(vars.get("GIT_LITERAL_PATHSPECS"), Some(&"1"));
        assert!(!vars.contains_key("PATH"));
    }

    #[test]
    fn parse_sha_accepts_a_64_hex_sha_256_object_id_and_a_40_hex_sha_1_rejects_partial_garbage_r6e()
    {
        let cases = fixture!("sha-cases.tsv");
        assert_eq!(cases.lines().count(), 14);
        for line in cases.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 3);
            let input = fields[1]
                .replace("\\r", "\r")
                .replace("\\n", "\n")
                .replace("\\u001c", "\u{001c}")
                .replace("\\u001f", "\u{001f}")
                .replace("\\u00a0", "\u{00a0}")
                .replace("\\u0085", "\u{0085}");
            let expected = if fields[2] == "-" {
                None
            } else {
                Some(fields[2])
            };
            assert_eq!(
                GitExecutor::parse_sha(input.as_bytes()).as_deref(),
                expected,
                "{}",
                fields[0]
            );
        }
    }

    #[test]
    fn stderr_output_does_not_corrupt_a_parsed_sha_f1() {
        // Ownership warnings must never merge into the bytes used to identify a commit.
        let fixture = FakeGit::new(fixture!("sha.sh"));
        let result = fixture
            .executor()
            .run(&["rev-parse", "HEAD"], &[], None, None);
        let sha = "a".repeat(40);
        assert_eq!(GitExecutor::parse_sha(&result.stdout), Some(sha.clone()));
        assert!(result.stderr.contains("dubious ownership"));
        assert_eq!(compat::trim(&result.stdout_text()), sha);
        assert_ne!(result.stdout_text(), result.stderr);
    }

    #[test]
    fn a_git_that_floods_stdout_and_stderr_does_not_deadlock() {
        // Both emissions exceed pipe capacity, exposing a sequential-drain deadlock.
        let fixture = FakeGit::new(fixture!("flood-both.sh"));
        let result = fixture.executor().run(&["log"], &[], None, None);
        assert!(result.ok(), "{result:?}");
        assert!(
            compat::lines(&result.stdout_text())
                .filter(|&line| line == "stdoutline")
                .count()
                > 40_000
        );
        assert!(
            compat::lines(&result.stderr)
                .filter(|&line| line == "stderrline")
                .count()
                > 40_000
        );
    }

    #[test]
    fn a_missing_git_binary_yields_a_clean_git_result_error_not_a_thrown_stack_trace() {
        let fixture = FakeGit::new(fixture!("argv.sh"));
        let executor = GitExecutor::with_options(
            &fixture.root,
            &fixture.home,
            30,
            "/nonexistent/git",
            1024,
            1024,
        );
        let result = executor.run(&["--version"], &[], None, None);
        assert!(!result.ok());
        assert_eq!(result.exit_code, -1);
        assert!(
            result
                .stderr
                .starts_with("Cannot run program \"/nonexistent/git\": "),
            "{}",
            result.stderr
        );
        assert!(
            result
                .stderr
                .contains(&io::Error::from_raw_os_error(2).to_string())
        );
    }

    #[test]
    fn a_hung_git_is_force_killed_at_the_timeout_and_returns_a_git_result_failure_p1_1() {
        let fixture = FakeGit::new(fixture!("sleep.sh"));
        let start = Instant::now();
        let logs = LogCapture::default();
        let result = logs.capture(|| {
            fixture
                .options(2, 64 * 1024 * 1024, 1024 * 1024)
                .run(&["gc"], &[], None, None)
        });
        assert!(!result.ok());
        assert_eq!(
            result.stderr,
            "git gc timed out while completing the invocation"
        );
        assert!(start.elapsed() < Duration::from_secs(15));
        assert!(
            logs.0.lock().unwrap().iter().any(|fields| fields
                .0
                .get("message")
                .is_some_and(|message| message
                    .contains("helpers=git-stdout-drain,git-stderr-drain cause=TIMEOUT")))
        );
    }

    #[test]
    fn logging_keeps_kotlin_messages_and_puts_failures_in_the_error_field() {
        let logs = LogCapture::default();
        logs.capture(|| {
            let fixture = FakeGit::new(fixture!("close-stdin.sh"));
            let mut executor = fixture.executor();
            executor.git_binary = "/nonexistent/git".into();
            assert!(!executor.version_probe().ok());
            let causes = GitAbnormalCauseLatch::default();
            assert!(causes.latch(GitAbnormalCause::Timeout, None));
            causes.helper_failed(io::Error::other("cleanup failure"), "gc");
            let result =
                fixture
                    .executor()
                    .run(&["hash-object"], &[], Some(&vec![b'x'; 256 * 1024]), None);
            assert!(!result.ok());
        });
        let events = logs.0.lock().unwrap();
        assert!(
            events.iter().any(|fields| fields
                .0
                .get("message")
                .is_some_and(|message| message
                    == "git versionProbe could not be started (is git installed?)")
                && fields.0.contains_key("error"))
        );
        assert!(events.iter().any(|fields| {
            fields
                .0
                .get("message")
                .is_some_and(|message| message == "git gc helper ended during expected cleanup")
                && fields
                    .0
                    .get("error")
                    .is_some_and(|error| error == "cleanup failure")
        }));
        assert!(events.iter().any(
            |fields| fields.0.get("message").is_some_and(|message| message
                == "git hash-object helper failed while completing the invocation\ncaptured\n")
                && fields.0.contains_key("error")
        ));
    }

    #[test]
    fn a_non_interrupted_wait_error_is_terminal_and_latches_helper_failure() {
        for failure in [
            io::Error::from(Errno::CHILD),
            io::Error::other("wait failed"),
        ] {
            let causes = GitAbnormalCauseLatch::default();
            let mut exit_code = None;
            observe_child_exit(Err(failure), &mut exit_code, &causes, "gc");
            assert_eq!(exit_code, Some(-1));
            assert_eq!(causes.cause(), Some(GitAbnormalCause::HelperFailure));
        }
        let causes = GitAbnormalCauseLatch::default();
        let mut exit_code = None;
        observe_child_exit(
            Err(io::Error::from(Errno::INTR)),
            &mut exit_code,
            &causes,
            "gc",
        );
        assert_eq!(exit_code, None);
        assert_eq!(causes.cause(), None);
    }

    #[test]
    fn a_large_stdin_payload_to_a_git_that_never_reads_it_still_force_kills_at_the_timeout_p2() {
        // A payload larger than pipe capacity must not block the deadline observer.
        let fixture = FakeGit::new(fixture!("no-stdin.sh"));
        let start = Instant::now();
        let result = fixture.options(2, 64 * 1024 * 1024, 1024 * 1024).run(
            &["hash-object", "--stdin"],
            &[],
            Some(&vec![b'x'; 256 * 1024]),
            None,
        );
        assert!(!result.ok());
        assert!(result.stderr.contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn stdout_exceeding_the_byte_cap_force_kills_git_and_returns_an_actionable_failure_never_an_oom_w5()
     {
        // An infinite producer checks that the byte cap acts before the time limit.
        let fixture = FakeGit::new(fixture!("flood-stdout.sh"));
        let start = Instant::now();
        let result = fixture
            .options(30, 64 * 1024, 1024 * 1024)
            .run(&["log"], &[], None, None);
        assert!(!result.ok());
        assert_eq!(result.exit_code, -1);
        assert!(result.stderr.contains("exceeded the in-memory read cap"));
        assert!(result.stdout.len() < 64 * 1024 + 1024 * 1024);
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn stderr_exceeding_its_byte_cap_also_force_kills_git_and_fails_loud_w5() {
        let fixture = FakeGit::new(fixture!("flood-stderr.sh"));
        let start = Instant::now();
        let result =
            fixture
                .options(30, 64 * 1024 * 1024, 64 * 1024)
                .run(&["log"], &[], None, None);
        assert!(!result.ok());
        assert!(result.stderr.contains("exceeded the in-memory read cap"));
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn output_under_the_cap_is_unaffected_a_normal_size_read_returns_its_full_stdout_w5() {
        // The cap must not truncate ordinary successful reads.
        let fixture = FakeGit::new(fixture!("under-cap.sh"));
        let result = fixture
            .options(30, 64 * 1024, 1024 * 1024)
            .run(&["log"], &[], None, None);
        assert!(result.ok(), "{result:?}");
        assert_eq!(
            compat::lines(&result.stdout_text())
                .filter(|&line| line == "payloadline")
                .count(),
            1000
        );
    }

    #[test]
    fn a_git_that_spawns_a_pipe_holding_child_and_hangs_still_returns_within_the_bounded_timeout_p2_1()
     {
        // Killing only the shell leaves its child holding stdout open indefinitely.
        let fixture = FakeGit::new(fixture!("pipe-child.sh"));
        let executor = fixture.options(2, 64 * 1024 * 1024, 1024 * 1024);
        let start = Instant::now();
        let (send, receive) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = send.send(executor.run(&["gc"], &[], None, None));
        });
        let result = receive.recv_timeout(Duration::from_secs(8));
        if result.is_err() {
            // Clean up only this fixture's owned group before reporting a failed bounded wait.
            let pid: i32 = fs::read_to_string(fixture.home.join("group.pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let _ = kill_process_group(Pid::from_raw(pid).unwrap(), Signal::KILL);
        }
        worker.join().unwrap();
        assert!(
            !result
                .expect("pipe-holding child survived the invocation timeout")
                .ok()
        );
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn real_git_normal_result_and_stdin_helper_complete_under_the_owner() {
        let fixture = FakeGit::new(fixture!("argv.sh"));
        let executor = GitExecutor::new(&fixture.root, &fixture.home);
        assert!(
            executor.version_probe().ok(),
            "installed Git must be runnable"
        );
        assert!(
            executor.run(&["init"], &[], None, None).ok(),
            "the disposable repository must initialize"
        );
        let result = executor.run(
            &["hash-object", "--no-filters", "--stdin"],
            &[],
            Some(b"native process owner\n"),
            None,
        );
        assert_eq!(result.exit_code, 0);
        assert!(result.stderr.is_empty(), "{}", result.stderr);
        assert!(GitExecutor::parse_sha(&result.stdout).is_some());
    }

    #[test]
    fn version_probe_omits_the_work_tree_and_keeps_all_config_pins() {
        let fixture = FakeGit::new(fixture!("argv.sh"));
        let executor = GitExecutor::with_options(
            fixture.root.join("absent"),
            &fixture.home,
            i64::MAX,
            &fixture.binary,
            1024 * 1024,
            1024,
        );
        let result = executor.version_probe();
        assert!(result.ok(), "{result:?}");
        let expected: Vec<_> = PINNED_CONFIG
            .iter()
            .copied()
            .chain(std::iter::once("--version"))
            .collect();
        assert_eq!(
            compat::lines(&result.stdout_text())
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn explicit_environment_overrides_pins_and_passes_values_without_a_shell() {
        let fixture = FakeGit::new(fixture!("env.sh"));
        let result = fixture.executor().run(
            &["status"],
            &[("HOME", "explicit"), ("PAYLOAD", "$(false); spaces")],
            None,
            None,
        );
        assert!(result.ok(), "{result:?}");
        assert!(result.stdout_text().contains("HOME=explicit\n"));
        assert!(result.stdout_text().contains("PAYLOAD=$(false); spaces\n"));
    }

    #[test]
    fn zero_and_negative_deadlines_are_timeouts_even_when_the_child_finishes() {
        let fixture = FakeGit::new(fixture!("exit.sh"));
        for timeout in -1..=0 {
            let result = fixture
                .executor()
                .run(&["status"], &[], None, Some(timeout));
            assert_eq!(result.exit_code, -1);
            assert_eq!(
                result.stderr,
                "git status timed out while completing the invocation"
            );
        }
    }

    #[test]
    fn a_nonzero_exit_keeps_both_streams_and_is_not_a_helper_failure() {
        let fixture = FakeGit::new(fixture!("exit.sh"));
        let result = fixture.executor().run(&["status"], &[], None, None);
        assert_eq!(
            result,
            GitResult {
                exit_code: 23,
                stdout: b"out".to_vec(),
                stderr: "err".to_owned()
            }
        );
    }

    #[test]
    fn first_abnormal_cause_survives_cleanup_failures() {
        let causes = GitAbnormalCauseLatch::default();
        assert!(causes.latch(GitAbnormalCause::Timeout, None));
        assert!(!causes.latch(GitAbnormalCause::OutputOverflow, None));
        causes.helper_failed(io::Error::other("cleanup"), "log");
        assert_eq!(causes.cause(), Some(GitAbnormalCause::Timeout));
        assert!(causes.failure().is_none());
    }

    #[test]
    fn failed_stdin_is_a_helper_failure_and_preserves_captured_stderr() {
        let fixture = FakeGit::new(fixture!("close-stdin.sh"));
        let start = Instant::now();
        let result = fixture.executor().run(
            &["hash-object", "--stdin"],
            &[],
            Some(&vec![b'x'; 256 * 1024]),
            None,
        );
        assert_eq!(result.exit_code, -1);
        assert_eq!(
            result.stderr,
            "git hash-object helper failed while completing the invocation\ncaptured\n"
        );
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn output_caps_are_inclusive_and_negative_caps_refuse_any_output() {
        let fixture = FakeGit::new(fixture!("exit.sh"));
        let exact = fixture.options(30, 3, 3).run(&["status"], &[], None, None);
        assert_eq!(exact.exit_code, 23);
        assert_eq!(exact.stdout, b"out");
        assert_eq!(exact.stderr, "err");
        for cap in -1..=2 {
            let result = fixture
                .options(30, cap, 1024)
                .run(&["status"], &[], None, None);
            assert_eq!(result.exit_code, -1);
            assert!(result.stderr.contains("exceeded the in-memory read cap"));
        }
    }

    #[test]
    fn the_live_group_registry_reaps_killed_groups_and_parks_their_owners() {
        const CHILD_ENV: &str = "PLAINBASE_GIT_REGISTRY_CHILD";
        if std::env::var_os(CHILD_ENV).is_none() {
            // Re-exec just this test so its process-wide kill cannot affect parallel tests.
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "git_executor::tests::the_live_group_registry_reaps_killed_groups_and_parks_their_owners"])
                .env(CHILD_ENV, "1").output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                compat::decode_to_string(&output.stdout),
                compat::decode_to_string(&output.stderr)
            );
            return;
        }
        let mut cases = 0;
        for _ in 0..32 {
            let fixture = FakeGit::new(fixture!("fork-loop.sh"));
            let mut invocation = ControlledInvocation::start(&fixture, 30, &[], Vec::new());
            let group = invocation.pid("group.pid");
            kill_live_groups();
            assert!(
                LIVE_GROUPS
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_empty()
            );
            assert_eq!(test_kill_process_group(group), Err(Errno::SRCH));
            let result = invocation.receive.recv_timeout(Duration::from_millis(100));
            assert!(
                matches!(result, Err(mpsc::RecvTimeoutError::Timeout)),
                "{result:?}"
            );
            drop(invocation.worker.take());
            cases += 1;
        }
        assert_eq!(cases, 32);
    }

    const PROMPT_COMPLETION_BUDGET: Duration = Duration::from_secs(2);

    struct ControlledInvocation<'a> {
        fixture: &'a FakeGit,
        worker: Option<std::thread::JoinHandle<()>>,
        receive: mpsc::Receiver<GitResult>,
    }

    impl<'a> ControlledInvocation<'a> {
        fn start(fixture: &'a FakeGit, timeout: i64, env: &[(&str, &str)], stdin: Vec<u8>) -> Self {
            Self::start_with_args(fixture, timeout, &["status"], env, stdin)
        }

        fn start_with_args(
            fixture: &'a FakeGit,
            timeout: i64,
            args: &'static [&'static str],
            env: &[(&str, &str)],
            stdin: Vec<u8>,
        ) -> Self {
            Self::start_with_clock(fixture, timeout, args, env, stdin, Instant::now)
        }

        fn start_with_clock(
            fixture: &'a FakeGit,
            timeout: i64,
            args: &'static [&'static str],
            env: &[(&str, &str)],
            stdin: Vec<u8>,
            start_clock: impl FnOnce() -> Instant + Send + 'static,
        ) -> Self {
            let executor = fixture.options(timeout, 64 * 1024, 64 * 1024);
            let env: Vec<_> = env
                .iter()
                .map(|&(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            let (send, receive) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let env: Vec<_> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                let _ = send.send(executor.run_internal(
                    args,
                    &env,
                    Some(&stdin),
                    Target::WorkTree(None),
                    timeout,
                    start_clock,
                ));
            });
            Self {
                fixture,
                worker: Some(worker),
                receive,
            }
        }

        fn start_at_pid_readiness(
            fixture: &'a FakeGit,
            pid_file: &str,
            args: &'static [&'static str],
            env: &[(&str, &str)],
            stdin: Vec<u8>,
        ) -> (Self, Instant) {
            let ready = fixture.home.join(pid_file);
            let (send_start, receive_start) = mpsc::channel();
            let invocation = Self::start_with_clock(
                fixture,
                PROMPT_COMPLETION_BUDGET.as_secs() as i64,
                args,
                env,
                stdin,
                move || {
                    wait_for_control_within(
                        "fixture PID publication",
                        Duration::from_secs(30),
                        || fs::read_to_string(&ready).is_ok_and(|text| text.ends_with('\n')),
                    );
                    let started = Instant::now();
                    send_start.send(started).unwrap();
                    started
                },
            );
            let started = receive_start
                .recv_timeout(Duration::from_secs(30))
                .expect("fixture did not publish its invocation start time");
            (invocation, started)
        }

        fn release(&self, marker: &str) {
            fs::write(self.fixture.home.join(marker), b"release\n").unwrap();
        }

        fn pid(&self, name: &str) -> Pid {
            let path = self.fixture.home.join(name);
            let mut pid = None;
            // Fixture processes can start slowly under a loaded parallel run; a longer bound only delays a real failure.
            wait_for_control_within(name, Duration::from_secs(30), || {
                // Publication can be observed between opening the file and writing its complete line.
                pid = fs::read_to_string(&path).ok().and_then(|text| {
                    text.strip_suffix('\n')?
                        .parse()
                        .ok()
                        .and_then(Pid::from_raw)
                });
                pid.is_some()
            });
            pid.unwrap()
        }

        fn pending(&self) {
            assert!(
                matches!(self.receive.try_recv(), Err(mpsc::TryRecvError::Empty)),
                "invocation completed while owned work was still pending"
            );
        }

        fn finish(&mut self) -> GitResult {
            let result = self
                .receive
                .recv_timeout(Duration::from_secs(8))
                .expect("owned invocation did not complete within eight seconds");
            self.worker.take().unwrap().join().unwrap();
            let group = self.pid("group.pid");
            assert_eq!(test_kill_process_group(group), Err(Errno::SRCH));
            result
        }
    }

    impl Drop for ControlledInvocation<'_> {
        fn drop(&mut self) {
            if self.worker.is_none() {
                return;
            }
            // Release every fixture barrier before a scoped kill; never kill another test's groups.
            for marker in [
                "release-parent",
                "release-child",
                "fork",
                "release-grandchild",
                "release-zombie",
                "release-live",
                "release-escaped",
                "start",
            ] {
                let _ = fs::write(self.fixture.home.join(marker), b"release\n");
            }
            if let Ok(text) = fs::read_to_string(self.fixture.home.join("group.pid"))
                && let Ok(raw) = text.trim().parse()
                && let Some(group) = Pid::from_raw(raw)
            {
                let _ = kill_process_group(group, Signal::KILL);
            }
            // A broken completion predicate must fail a bounded assertion without hanging test cleanup.
            if self.receive.recv_timeout(Duration::from_secs(3)).is_ok()
                && let Some(worker) = self.worker.take()
            {
                let _ = worker.join();
            }
        }
    }

    fn wait_for_control(description: &str, condition: impl FnMut() -> bool) {
        wait_for_control_within(description, Duration::from_secs(5), condition);
    }

    fn wait_for_control_within(
        description: &str,
        bound: Duration,
        mut condition: impl FnMut() -> bool,
    ) {
        let deadline = Instant::now() + bound;
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(crate) fn process_gone(pid: Pid) -> bool {
        matches!(rustix::process::test_kill_process(pid), Err(Errno::SRCH))
    }

    fn controlled_parent_exit(expected_exit_code: &str) {
        let fixture = FakeGit::new(fixture!("controlled-child.sh"));
        let mut invocation = ControlledInvocation::start(
            &fixture,
            30,
            &[("PARENT_EXIT", expected_exit_code)],
            Vec::new(),
        );
        let parent = invocation.pid("group.pid");
        let child = invocation.pid("child.pid");
        invocation.release("release-parent");
        wait_for_control("direct parent reaping", || process_gone(parent));
        assert!(!process_gone(child));
        invocation.pending();
        invocation.release("release-child");
        let result = invocation.finish();
        assert_eq!(
            result.exit_code,
            expected_exit_code.parse::<i32>().unwrap(),
            "{result:?}"
        );
        assert!(result.stdout.is_empty());
        assert!(result.stderr.is_empty());
        assert!(process_gone(child));
    }

    #[test]
    fn controlled_fake_git_parent_exits_before_its_child_and_returns_zero() {
        controlled_parent_exit("0");
    }

    #[test]
    fn controlled_fake_git_parent_exits_before_its_child_and_returns_nonzero() {
        controlled_parent_exit("23");
    }

    #[test]
    fn controlled_fake_git_parent_exit_keeps_the_original_deadline_for_a_held_child() {
        let fixture = FakeGit::new(fixture!("controlled-child.sh"));
        let ready = fixture.home.join("ready");
        let (send_start, receive_start) = mpsc::channel();
        let mut invocation = ControlledInvocation::start_with_clock(
            &fixture,
            2,
            &["status"],
            &[],
            Vec::new(),
            move || {
                // Start from fixture readiness so process startup cannot eat the parent-exit window.
                wait_for_control_within("held child readiness", Duration::from_secs(30), || {
                    ready.exists()
                });
                let started = Instant::now();
                send_start.send(started).unwrap();
                started
            },
        );
        let parent = invocation.pid("group.pid");
        let child = invocation.pid("child.pid");
        let started = receive_start.recv_timeout(Duration::from_secs(30)).unwrap();
        std::thread::sleep(Duration::from_secs(1).saturating_sub(started.elapsed()));
        invocation.release("release-parent");
        wait_for_control("direct parent reaping", || process_gone(parent));
        assert!(
            !process_gone(child),
            "missed the held-child observation window between parent exit and the two-second deadline"
        );
        invocation.pending();
        let result = invocation.finish();
        assert_eq!(result.exit_code, -1);
        assert_eq!(
            result.stderr,
            "git status timed out while completing the invocation"
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(2),
            "completed in {elapsed:?}"
        );
        // A reset cannot finish before three seconds because the parent was held for the first second.
        assert!(
            elapsed < Duration::from_millis(2750),
            "deadline reset or cleanup stalled: {elapsed:?}"
        );
        assert!(process_gone(child));
    }

    #[test]
    fn controlled_fake_git_retains_a_child_that_forks_after_parent_exit() {
        let fixture = FakeGit::new(fixture!("late-fork.sh"));
        let mut invocation = ControlledInvocation::start(&fixture, 30, &[], Vec::new());
        let parent = invocation.pid("group.pid");
        let child = invocation.pid("child.pid");
        invocation.release("release-parent");
        wait_for_control("direct parent reaping", || process_gone(parent));
        invocation.pending();
        invocation.release("fork");
        let grandchild = invocation.pid("grandchild.pid");
        invocation.release("release-child");
        wait_for_control("intermediate child exit", || process_gone(child));
        assert!(!process_gone(grandchild));
        // All pipes are already closed; group membership alone must retain the caller.
        invocation.pending();
        invocation.release("release-grandchild");
        assert_eq!(invocation.finish().exit_code, 0);
        assert!(process_gone(grandchild));
    }

    #[test]
    fn a_child_surviving_the_original_deadline_produces_sticky_timeout_after_confirmation() {
        let fixture = FakeGit::new(fixture!("pipe-child.sh"));
        let mut invocation = ControlledInvocation::start(&fixture, 1, &[], Vec::new());
        let result = invocation.finish();
        assert_eq!(result.exit_code, -1);
        assert_eq!(
            result.stderr,
            "git status timed out while completing the invocation"
        );
    }

    #[test]
    fn a_final_helper_completion_after_the_original_deadline_remains_a_timeout() {
        const HELPER: &str = "PLAINBASE_TEST_ESCAPED_PIPE_OWNER";
        if std::env::var_os(HELPER).is_some() {
            // A separate group can retain the invocation's pipes after its direct parent exits.
            // Re-execution uses Rust's process-group API on both supported operating systems.
            let child = Command::new("/bin/sh")
                .arg(std::env::var_os("ESCAPED_PIPE_SCRIPT").unwrap())
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .process_group(0)
                .spawn()
                .unwrap();
            drop(child);
            return;
        }
        let delays: Vec<_> = fixture!("helper-start-delays.tsv").lines().collect();
        assert_eq!(delays.len(), 2);
        for delay in delays {
            let (_, delay) = delay.split_once('\t').unwrap();
            let fixture = FakeGit::new(fixture!("escaped-pipe-parent.sh"));
            let script = fixture.home.join("escaped-pipe.sh");
            install_test_script(&script, fixture!("escaped-pipe.sh"), None);
            let executable = std::env::current_exe().unwrap();
            let ready = fixture.home.join("escaped.pid");
            let mut invocation = ControlledInvocation::start_with_clock(
                &fixture,
                1,
                &["status"],
                &[
                    (HELPER, "1"),
                    ("TEST_EXECUTABLE", executable.to_str().unwrap()),
                    ("ESCAPED_PIPE_SCRIPT", script.to_str().unwrap()),
                    ("START_DELAY", delay),
                ],
                Vec::new(),
                move || {
                    // Re-execution may take longer than the invocation's deliberately short timeout, and much
                    // longer under a loaded parallel run; startup is not the property under test.
                    wait_for_control_within(
                        "escaped helper startup before starting its deadline",
                        Duration::from_secs(30),
                        || fs::read_to_string(&ready).is_ok_and(|text| text.ends_with('\n')),
                    );
                    Instant::now()
                },
            );
            let escaped = invocation.pid("escaped.pid");
            let parent = invocation.pid("group.pid");
            wait_for_control("original group completion", || process_gone(parent));
            // Wait a full budget after observed readiness, beyond even the latest possible start time.
            std::thread::sleep(Duration::from_millis(1200));
            invocation.pending();
            assert!(!process_gone(escaped));
            invocation.release("release-escaped");
            let result = invocation.finish();
            assert_eq!(result.exit_code, -1);
            assert_eq!(
                result.stderr,
                "git status timed out while completing the invocation"
            );
            wait_for_control("escaped fixture reaping", || {
                // Linux subreapers adopt this deliberately escaped fixture; macOS delegates it to init.
                let _ = rustix::process::waitpid(Some(escaped), WaitOptions::NOHANG);
                process_gone(escaped)
            });
        }
    }

    fn controlled_helper_failure(parent_exit: &str, args: &'static [&'static str]) -> GitResult {
        let fixture = FakeGit::new(fixture!("controlled-stdin-failure.sh"));
        let (mut invocation, started) = ControlledInvocation::start_at_pid_readiness(
            &fixture,
            "group.pid",
            args,
            &[("PARENT_EXIT", parent_exit)],
            vec![b'x'; 4 * 1024 * 1024],
        );
        let parent = invocation.pid("group.pid");
        assert!(!process_gone(parent));
        invocation.pending();
        // More bytes than a pipe can hold ensures the writer is still pending when the reader exits.
        invocation.release("release-parent");
        let result = invocation.finish();
        let elapsed = started.elapsed();
        assert!(
            elapsed < PROMPT_COMPLETION_BUDGET,
            "helper failure with parent exit {parent_exit} took {elapsed:?} from readiness to completion"
        );
        assert!(process_gone(parent));
        assert_eq!(result.exit_code, -1);
        result
    }

    #[test]
    fn a_helper_body_failure_after_normal_parent_exit_is_not_suppressed() {
        let result = controlled_helper_failure("0", &["status"]);
        assert_eq!(
            result.stderr,
            "git status helper failed while completing the invocation"
        );
        assert!(!result.stderr.contains("timed out"));
    }

    #[test]
    fn a_nonzero_git_helper_failure_retains_drained_stderr_and_completed_work() {
        let result = controlled_helper_failure("23", &["hash-object", "--stdin"]);
        assert!(result.stdout.is_empty());
        assert_eq!(
            result.stderr,
            "git hash-object helper failed while completing the invocation\ndistinctive helper failure\n"
        );
    }

    #[test]
    fn an_overflow_helper_signals_while_the_invocation_caller_owns_process_observation() {
        // The held descendant keeps the group alive if overflow cleanup waits for the deadline.
        for stream in ["stdout", "stderr"] {
            let fixture = FakeGit::new(fixture!("controlled-overflow.sh"));
            let (mut invocation, started) = ControlledInvocation::start_at_pid_readiness(
                &fixture,
                "child.pid",
                &["log"],
                &[("OUTPUT_STREAM", stream)],
                Vec::new(),
            );
            let parent = invocation.pid("group.pid");
            let child = invocation.pid("child.pid");
            assert!(!process_gone(parent));
            assert!(!process_gone(child));
            invocation.pending();
            invocation.release("start");
            let result = invocation.finish();
            let elapsed = started.elapsed();
            assert!(
                elapsed < PROMPT_COMPLETION_BUDGET,
                "{stream} overflow took {elapsed:?} from readiness to completion"
            );
            assert_eq!(result.exit_code, -1);
            assert!(
                result
                    .stderr
                    .starts_with("git log output exceeded the in-memory read cap"),
                "{result:?}"
            );
            assert!(!result.stderr.contains("timed out"));
            assert!(!result.stderr.contains("helper failed"));
            assert!(result.stdout.len() <= 64 * 1024);
            assert!(process_gone(parent));
            assert!(process_gone(child));
        }
    }

    // The JVM suite's pair: an interruption, here the bundle ship's stop, latched before an output overflow. First-cause
    // ordering also matters when timeout, overflow and pipe failures race during cleanup.
    #[test]
    fn the_first_abnormal_cause_wins_in_barrier_ordered_races() {
        let latch = Arc::new(GitAbnormalCauseLatch::default());
        let (established, first_established) = mpsc::channel();
        let first = std::thread::spawn({
            let latch = Arc::clone(&latch);
            move || {
                assert!(latch.latch(GitAbnormalCause::Interruption, None));
                established.send(()).unwrap();
            }
        });
        let second = std::thread::spawn({
            let latch = Arc::clone(&latch);
            move || {
                first_established
                    .recv_timeout(Duration::from_secs(1))
                    .unwrap();
                assert!(!latch.latch(GitAbnormalCause::OutputOverflow, None));
            }
        });
        first.join().unwrap();
        second.join().unwrap();
        assert_eq!(latch.cause(), Some(GitAbnormalCause::Interruption));

        for first in [
            GitAbnormalCause::Timeout,
            GitAbnormalCause::OutputOverflow,
            GitAbnormalCause::HelperFailure,
        ] {
            let latch = Arc::new(GitAbnormalCauseLatch::default());
            let (send, receive) = mpsc::channel();
            let established = Arc::clone(&latch);
            let first_worker = std::thread::spawn(move || {
                assert!(established.latch(first, Some(io::Error::other("first failure"))));
                send.send(()).unwrap();
            });
            let later = Arc::clone(&latch);
            let second_worker = std::thread::spawn(move || {
                receive.recv_timeout(Duration::from_secs(2)).unwrap();
                assert!(!later.latch(
                    GitAbnormalCause::HelperFailure,
                    Some(io::Error::other("cleanup failure"))
                ));
            });
            first_worker.join().unwrap();
            second_worker.join().unwrap();
            assert_eq!(latch.cause(), Some(first));
            assert_eq!(latch.failure().as_deref(), Some("first failure"));
        }
    }

    fn proc_parent(pid: Pid) -> Option<i32> {
        // Read only ancestry for fixture topology; completion belongs to the real group reaper.
        fs::read_to_string(format!("/proc/{}/status", pid.as_raw_pid()))
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("PPid:")?.trim().parse().ok())
    }

    #[cfg(target_os = "linux")]
    struct NonReapingParent {
        child: Child,
        home: PathBuf,
    }

    #[cfg(target_os = "linux")]
    impl Drop for NonReapingParent {
        fn drop(&mut self) {
            let group = fs::read_to_string(self.home.join("group.pid"))
                .ok()
                .and_then(|text| text.trim().parse().ok())
                .and_then(Pid::from_raw);
            let parent_group = Pid::from_child(&self.child);
            let _ = kill_process_group(parent_group, Signal::KILL);
            let _ = self.child.wait();
            let deadline = Instant::now() + Duration::from_secs(3);
            for group in group.into_iter().chain(std::iter::once(parent_group)) {
                while Instant::now() < deadline {
                    let _ = terminate_group(group);
                    match waitpgid(group, WaitOptions::NOHANG) {
                        Err(Errno::CHILD) => break,
                        _ => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn an_orphan_zombie_under_a_non_reaping_parent_completes_invocation() {
        const MODE: &str = "PLAINBASE_TEST_NON_REAPING_PARENT";
        let executable = std::env::current_exe().unwrap();
        let test =
            "git_executor::tests::an_orphan_zombie_under_a_non_reaping_parent_completes_invocation";
        match std::env::var(MODE).as_deref() {
            Ok("parent") => {
                rustix::process::set_child_subreaper(Some(rustix::process::getpid())).unwrap();
                let server = Command::new(executable)
                    .args(["--exact", test, "--nocapture"])
                    .env(MODE, "server")
                    .spawn()
                    .unwrap();
                drop(server);
                // This parent deliberately never waits for its adopted children.
                loop {
                    std::thread::park();
                }
            }
            Ok("server") => {
                assert_ne!(std::process::id(), 1);
                assert!(rustix::process::child_subreaper().unwrap().is_none());
                let home = PathBuf::from(std::env::var_os("FIXTURE_HOME").unwrap());
                let root = home.parent().unwrap();
                let executor =
                    GitExecutor::with_options(root, &home, 30, root.join("fake-git"), 1024, 1024);
                let result = executor.run(&["status"], &[], None, None);
                assert_eq!(result.exit_code, 0, "{result:?}");
                assert!(result.stdout.is_empty());
                assert!(result.stderr.is_empty());
                fs::write(home.join("completed"), b"0\n").unwrap();
                return;
            }
            _ => {}
        }
        let fixture = FakeGit::new(fixture!("orphan-zombie.sh"));
        let parent = NonReapingParent {
            child: Command::new(executable)
                .args(["--exact", test, "--nocapture"])
                .env(MODE, "parent")
                .env("FIXTURE_HOME", &fixture.home)
                .process_group(0)
                .spawn()
                .unwrap(),
            home: fixture.home.clone(),
        };
        let mut child = None;
        wait_for_control("orphan fixture readiness", || {
            child = fs::read_to_string(fixture.home.join("child.pid"))
                .ok()
                .and_then(|text| text.strip_suffix('\n')?.parse().ok())
                .and_then(Pid::from_raw);
            child.is_some()
        });
        let child = child.unwrap();
        fs::write(fixture.home.join("release-parent"), b"release\n").unwrap();
        wait_for_control("adoption by the non-reaping parent", || {
            proc_parent(child) == Some(parent.child.id() as i32)
        });
        assert!(!fixture.home.join("completed").exists());
        fs::write(fixture.home.join("release-zombie"), b"release\n").unwrap();
        wait_for_control("orphan zombie state", || {
            fs::read(format!("/proc/{}/stat", child.as_raw_pid()))
                .ok()
                .and_then(|stat| proc_stat_group(&stat, child.as_raw_pid()).ok())
                .is_some_and(|(state, _, _)| state == b'Z')
        });
        assert_eq!(proc_parent(child), Some(parent.child.id() as i32));
        assert!(!process_gone(child));
        let group = fs::read_to_string(fixture.home.join("group.pid")).unwrap();
        let group = Pid::from_raw(group.trim().parse().unwrap()).unwrap();
        // The old signal-only predicate stays pending for this unreaped zombie.
        assert_eq!(test_kill_process_group(group), Ok(()));
        assert!(!group_has_live_members(group).unwrap());
        wait_for_control("completion with an unreaped orphan zombie", || {
            fixture.home.join("completed").exists()
        });
        assert_eq!(fs::read(fixture.home.join("completed")).unwrap(), b"0\n");
        assert!(!process_gone(child));
    }

    #[test]
    #[ignore = "runs as PID 1 in the Linux gate"]
    fn reparented_zombie_completes_invocation() {
        assert_eq!(
            std::env::consts::OS,
            "linux",
            "requires Linux adoption semantics"
        );
        assert_eq!(
            std::process::id(),
            1,
            "the test binary itself must be namespace PID 1"
        );
        {
            let fixture = FakeGit::new(fixture!("reparented-children.sh"));
            let mut invocation =
                ControlledInvocation::start(&fixture, 10, &[], b"g3z-input\n".to_vec());
            let parent = invocation.pid("group.pid");
            let zombie = invocation.pid("zombie.pid");
            let live = invocation.pid("live.pid");
            wait_for_control("stdin receipt and output publication", || {
                fixture.home.join("ready").exists()
            });
            assert_eq!(
                fs::read(fixture.home.join("stdin.receipt")).unwrap(),
                b"g3z-input\n"
            );
            assert_eq!(proc_parent(zombie), Some(parent.as_raw_pid()));
            assert_eq!(proc_parent(live), Some(parent.as_raw_pid()));
            invocation.release("release-parent");
            wait_for_control("direct parent reaping", || process_gone(parent));
            wait_for_control("adoption by PID 1", || {
                proc_parent(zombie) == Some(1) && proc_parent(live) == Some(1)
            });
            assert!(!process_gone(zombie));
            assert!(!process_gone(live));
            invocation.pending();
            invocation.release("release-zombie");
            // The adopted child must be reaped, not merely classified as an inert zombie.
            // A live sibling keeps the invocation pending while this assertion tests group-scoped waitpid.
            wait_for_control("adopted zombie reaping", || process_gone(zombie));
            assert!(!process_gone(live));
            invocation.pending();
            invocation.release("release-live");
            let result = invocation.finish();
            assert_eq!(result.exit_code, 0);
            assert_eq!(result.stdout, b"g3z-stdout\n");
            assert_eq!(result.stderr, "g3z-stderr\n");
            assert!(process_gone(live));
            assert!(matches!(
                waitpgid(parent, WaitOptions::NOHANG),
                Err(Errno::CHILD)
            ));
        }
    }

    fn released_process_stat(state: char, group: i32, threads: i32) -> String {
        format!(
            "122 (python3) {state} 0 {group} -1 0 -1 4227148 124 0 0 0 0 0 0 0 20 0 {threads} 0 \
             117692122 0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 17 11 0 0 0 0 0 0 0 0 0 0 0 0 0\n"
        )
    }

    fn assert_released_process_keeps_scan_pending(state: char) {
        let proc_root = tempfile::tempdir().unwrap();
        let root = proc_root.path();
        let group = Pid::from_raw(42).unwrap();
        fs::create_dir(root.join("102")).unwrap();
        fs::write(
            root.join("102/stat"),
            "102 (git) Z 1 42 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1\n",
        )
        .unwrap();
        fs::create_dir(root.join("122")).unwrap();
        fs::write(root.join("122/stat"), released_process_stat(state, -1, 0)).unwrap();

        let observation = proc_group_has_live_members(root, group);
        assert!(
            matches!(observation, Ok(true)),
            "released {state} record should keep the scan pending, got {observation:?}"
        );

        fs::remove_dir_all(root.join("122")).unwrap();
        assert!(!proc_group_has_live_members(root, group).unwrap());
    }

    #[test]
    fn proc_scan_keeps_released_x_pending() {
        assert_released_process_keeps_scan_pending('X');
    }

    #[test]
    fn proc_scan_keeps_released_z_pending() {
        assert_released_process_keeps_scan_pending('Z');
    }

    #[test]
    fn proc_scan_keeps_released_r_pending() {
        assert_released_process_keeps_scan_pending('R');
    }

    #[test]
    fn proc_scan_rejects_either_release_marker_alone() {
        let proc_root = tempfile::tempdir().unwrap();
        let root = proc_root.path();
        let group = Pid::from_raw(42).unwrap();
        fs::create_dir(root.join("122")).unwrap();
        for (pgid, threads) in [(-1, 1), (43, 0)] {
            fs::write(
                root.join("122/stat"),
                released_process_stat('X', pgid, threads),
            )
            .unwrap();
            assert_eq!(
                proc_group_has_live_members(root, group).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "process group {pgid}, thread count {threads}"
            );
        }
    }

    fn assert_released_stat_reread(
        second_read: io::Result<Vec<u8>>,
        expected: Result<bool, io::ErrorKind>,
    ) {
        let proc_root = tempfile::tempdir().unwrap();
        let pid_dir = proc_root.path().join("122");
        fs::create_dir(&pid_dir).unwrap();
        let stat_path = pid_dir.join("stat");
        let group = Pid::from_raw(42).unwrap();
        let mut reads = [
            Ok(released_process_stat('X', -1, 0).into_bytes()),
            second_read,
        ]
        .into_iter();
        let observation = proc_group_has_live_members_with_reader(
            proc_root.path(),
            group,
            |path| {
                assert_eq!(path, stat_path);
                reads
                    .next()
                    .expect("at most two reads of the released record")
            },
            |_| Err(NixErrno::ENOSYS),
        );
        assert_eq!(observation.map_err(|failure| failure.kind()), expected);
        assert!(
            reads.next().is_none(),
            "released record should be read a second time"
        );
    }

    #[test]
    fn proc_scan_released_reread_gone_completes() {
        for gone in [
            Err(io::ErrorKind::NotFound.into()),
            Err(io::Error::from_raw_os_error(Errno::SRCH.raw_os_error())),
            Ok(Vec::new()),
        ] {
            assert_released_stat_reread(gone, Ok(false));
        }
    }

    #[test]
    fn proc_scan_released_reread_live_member_keeps_scan_live() {
        let live = released_process_stat('R', 42, 1).into_bytes();
        assert_released_stat_reread(Ok(live), Ok(true));
    }

    #[test]
    fn proc_scan_released_reread_zombie_leader_completes() {
        let zombie = released_process_stat('Z', 42, 1).into_bytes();
        assert_released_stat_reread(Ok(zombie), Ok(false));
    }

    #[test]
    fn proc_scan_released_reread_still_released_keeps_scan_pending() {
        let released = released_process_stat('X', -1, 0).into_bytes();
        assert_released_stat_reread(Ok(released), Ok(true));
    }

    #[test]
    fn proc_scan_released_reread_malformed_is_an_error() {
        assert_released_stat_reread(
            Ok(b"malformed stat record".to_vec()),
            Err(io::ErrorKind::InvalidData),
        );
    }

    #[test]
    fn proc_scan_later_valid_reread_preserves_pending() {
        let proc_root = tempfile::tempdir().unwrap();
        let root = proc_root.path();
        let group = Pid::from_raw(42).unwrap();
        fs::create_dir(root.join("122")).unwrap();
        fs::create_dir(root.join("123")).unwrap();

        // Use scan order because read_dir does not guarantee which PID comes first.
        let mut reads = [(-1, 0), (-1, 0), (-1, 0), (43, 1)].into_iter();
        let observation = proc_group_has_live_members_with_reader(
            root,
            group,
            |path| {
                let pid = path
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap();
                let (pgid, threads) = reads.next().expect("two reads per process");
                Ok(
                    format!("{pid} (git) R 0 {pgid} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 {threads}\n")
                        .into_bytes(),
                )
            },
            |_| Err(NixErrno::ENOSYS),
        );
        assert!(reads.next().is_none(), "both processes should be reread");
        assert_eq!(observation.map_err(|failure| failure.kind()), Ok(true));
    }

    fn assert_denied_stat_scan(scenario: &str, expected: Result<bool, NixErrno>) {
        let cases: Vec<_> = fixture!("proc-stat-permissions.tsv").lines().collect();
        assert_eq!(cases.len(), 5);
        let mut matching = cases
            .iter()
            .filter_map(|case| case.strip_prefix(scenario)?.strip_prefix('\t'));
        let fields: Vec<_> = matching.next().unwrap().split('\t').collect();
        assert!(matching.next().is_none(), "duplicate case: {scenario}");
        let [pid, group, read_error, lookup] = fields.as_slice() else {
            panic!("expected PID, group, read error and lookup result: {scenario}");
        };
        let group = Pid::from_raw(group.parse().unwrap()).unwrap();
        let read_error = match *read_error {
            "EACCES" => Errno::ACCESS,
            "EPERM" => Errno::PERM,
            _ => panic!("unexpected read error: {read_error}"),
        };
        let lookup = match *lookup {
            "ESRCH" => Err(NixErrno::ESRCH),
            "EIO" => Err(NixErrno::EIO),
            group => Ok(group.parse().unwrap()),
        };
        let proc_root = tempfile::tempdir().unwrap();
        let pid_dir = proc_root.path().join(pid);
        fs::create_dir(&pid_dir).unwrap();
        let stat_path = pid_dir.join("stat");
        let pid = Pid::from_raw(pid.parse().unwrap()).unwrap();
        let mut lookups = 0;
        let observation = proc_group_has_live_members_with_reader(
            proc_root.path(),
            group,
            |path| {
                assert_eq!(path, stat_path);
                Err(read_error.into())
            },
            |candidate| {
                assert_eq!(candidate, pid);
                lookups += 1;
                lookup
            },
        );
        assert_eq!(
            observation.map_err(|failure| failure.raw_os_error()),
            expected.map_err(|errno| Some(errno as i32)),
        );
        assert_eq!(lookups, 1);
    }

    #[test]
    fn proc_scan_permission_denied_for_other_group_completes() {
        assert_denied_stat_scan("other-group", Ok(false));
    }

    #[test]
    fn proc_scan_permission_denied_for_group_zero_completes() {
        assert_denied_stat_scan("zero-group", Ok(false));
    }

    #[test]
    fn proc_scan_permission_denied_for_own_group_stays_pending() {
        assert_denied_stat_scan("own-group", Ok(true));
    }

    #[test]
    fn proc_scan_permission_denied_for_later_other_group_preserves_pending() {
        let proc_root = tempfile::tempdir().unwrap();
        let root = proc_root.path();
        fs::create_dir(root.join("122")).unwrap();
        fs::create_dir(root.join("123")).unwrap();

        // Use scan order because read_dir does not guarantee which PID comes first.
        let group = Pid::from_raw(42).unwrap();
        let groups = [group.as_raw_pid(), 43];
        let mut lookups = 0;
        let observation = proc_group_has_live_members_with_reader(
            root,
            group,
            |_| Err(Errno::PERM.into()),
            |_| {
                let actual_group = groups[lookups];
                lookups += 1;
                Ok(actual_group)
            },
        );
        assert_eq!(lookups, 2);
        assert_eq!(observation.map_err(|failure| failure.kind()), Ok(true));
    }

    #[test]
    fn proc_scan_permission_denied_for_exited_pid_completes() {
        assert_denied_stat_scan("exited", Ok(false));
    }

    #[test]
    fn proc_scan_permission_denied_propagates_group_lookup_error() {
        assert_denied_stat_scan("lookup-failure", Err(NixErrno::EIO));
    }
}
