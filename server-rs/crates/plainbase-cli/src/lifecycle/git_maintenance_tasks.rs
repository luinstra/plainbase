//! Port of `server/src/main/kotlin/com/plainbase/frameworks/lifecycle/GitMaintenanceTasks.kt`.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use plainbase_git::{GitExecutor, run_auto_maintenance};
use plainbase_lifecycle::CompletionWait;

type BoxError = Box<dyn Error + Send + Sync>;
type Spawner = Box<dyn Fn(String, MaintenanceWork) -> io::Result<()> + Send + Sync>;
type JobRunner = Arc<dyn Fn(&GitExecutor) -> Result<(), BoxError> + Send + Sync>;

/// The body one maintenance worker runs.
pub type MaintenanceWork = Box<dyn FnOnce() + Send>;

/// Owns independent Git maintenance jobs. Ordinary nonzero Git results and the fallback remain best-effort;
/// an unexpected job failure (an error the job returns, or a panic) makes final cleanup unclean. Retains only
/// the first failure, counting later observations without retaining them. This caps retained failures, not
/// job failure logs.
pub struct GitMaintenanceTasks {
    spawner: Spawner,
    job_runner: JobRunner,
    active: bool,
    worker_sequence: AtomicU64,
    jobs: Arc<Jobs>,
}

impl fmt::Debug for GitMaintenanceTasks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitMaintenanceTasks")
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

impl Default for GitMaintenanceTasks {
    fn default() -> Self {
        Self::new()
    }
}

impl GitMaintenanceTasks {
    /// One primary and one fallback Git invocation, each bounded by the default Git timeout.
    const JOB_FORECAST_MILLIS: i64 = 2 * GitExecutor::DEFAULT_TIMEOUT_SECONDS * 1000;

    /// Runs `git maintenance run --auto`, with its `gc --auto` fallback, on a named worker thread per job.
    pub fn new() -> Self {
        Self {
            spawner: Box::new(spawn_worker),
            job_runner: Arc::new(|exec: &GitExecutor| {
                run_auto_maintenance(exec);
                Ok(())
            }),
            active: true,
            worker_sequence: AtomicU64::new(0),
            jobs: Arc::new(Jobs {
                state: Mutex::default(),
                released: Condvar::new(),
            }),
        }
    }

    /// Admits no job and starts no worker.
    pub fn inert() -> Self {
        Self {
            active: false,
            ..Self::new()
        }
    }

    /// Replaces how a worker starts. The spawner receives the worker's name and body; it either starts the
    /// body or fails without running it.
    pub fn with_spawner(
        mut self,
        spawner: impl Fn(String, MaintenanceWork) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.spawner = Box::new(spawner);
        self
    }

    /// Replaces the job each admitted worker runs with its executor.
    pub fn with_job_runner(
        mut self,
        job_runner: impl Fn(&GitExecutor) -> Result<(), BoxError> + Send + Sync + 'static,
    ) -> Self {
        self.job_runner = Arc::new(job_runner);
        self
    }

    /// The retained failures: only the first, since every later observation is counted and dropped.
    pub fn failures(&self) -> Vec<Arc<dyn Error + Send + Sync>> {
        self.jobs.lock().failure.iter().cloned().collect()
    }

    pub fn omitted_failure_count(&self) -> i64 {
        self.jobs.lock().omitted_failures
    }

    /// Admits one complete primary/fallback obligation, or skips it after close.
    pub fn dispatch(&self, exec: &GitExecutor) -> bool {
        if !self.active {
            return false;
        }
        let Some(slot) = Slot::admit(&self.jobs) else {
            return false;
        };
        let slot = Arc::new(slot);
        let name = format!(
            "plainbase-git-maintenance-{}",
            self.worker_sequence
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1)
        );
        let work: MaintenanceWork = {
            let slot = Arc::clone(&slot);
            let job_runner = Arc::clone(&self.job_runner);
            let exec = exec.clone();
            // The worker logs through the dispatcher of the thread that admitted its job.
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            Box::new(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    slot.jobs.run_job(&*job_runner, &exec);
                });
            })
        };
        let submitted = match catch_unwind(AssertUnwindSafe(|| (self.spawner)(name, work))) {
            Ok(spawned) => spawned.map_err(BoxError::from),
            Err(payload) => Err(panic_error(&*payload)),
        };
        match submitted {
            Ok(()) => true,
            Err(failure) => {
                // This dispatch still holds the slot, so close keeps waiting until the failure is handled.
                slot.jobs.submission_failed(failure);
                false
            }
        }
    }

    /// Returns the current unfinished-job forecast without closing admission.
    pub fn forecast_millis(&self) -> i64 {
        i64::from(self.jobs.lock().unfinished) * Self::JOB_FORECAST_MILLIS
    }

    /// Atomically stops new jobs and returns the forecast for the admitted jobs.
    pub fn close_admission_and_forecast_millis(&self) -> i64 {
        let mut state = self.jobs.lock();
        state.admission_closed = true;
        i64::from(state.unfinished) * Self::JOB_FORECAST_MILLIS
    }

    pub fn unfinished_jobs_for_test(&self) -> u32 {
        self.jobs.lock().unfinished
    }

    pub fn admission_closed_for_test(&self) -> bool {
        self.jobs.lock().admission_closed
    }

    /// Stops admission and waits, without bound, until every admitted job has ended, including a job whose
    /// submission failed and is still being handled.
    pub fn close(&self) {
        self.close_admission_and_forecast_millis();
        // Nothing in the Rust server interrupts threads, so the wait has no interrupt to carry.
        CompletionWait::await_forever(
            &self.jobs.state,
            &self.jobs.released,
            |state| state.unfinished == 0,
            || {},
        );
    }
}

struct Jobs {
    state: Mutex<JobState>,
    released: Condvar,
}

#[derive(Default)]
struct JobState {
    admission_closed: bool,
    unfinished: u32,
    failure: Option<Arc<dyn Error + Send + Sync>>,
    omitted_failures: i64,
}

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, JobState> {
        // Every update under this lock is a single step, so a poisoned state is still consistent.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn retain(&self, failure: BoxError) {
        let mut state = self.lock();
        if state.failure.is_none() {
            state.failure = Some(Arc::from(failure));
        } else {
            state.omitted_failures = state.omitted_failures.saturating_add(1);
        }
    }

    fn run_job(
        &self,
        job_runner: &dyn Fn(&GitExecutor) -> Result<(), BoxError>,
        exec: &GitExecutor,
    ) {
        let outcome = catch_unwind(AssertUnwindSafe(|| job_runner(exec)))
            .unwrap_or_else(|payload| Err(panic_error(&*payload)));
        if let Err(failure) = outcome {
            let chain = error_chain(&*failure);
            self.retain(failure);
            tracing::warn!(error = %chain, "auto-maintenance job failed; final cleanup will be unclean");
        }
    }

    fn submission_failed(&self, failure: BoxError) {
        let chain = error_chain(&*failure);
        self.retain(failure);
        // The JVM server rethrew a submission `Error` here. A Rust spawner fails with an owned error or a panic,
        // and both are warned like the JVM server's ordinary exceptions.
        tracing::warn!(error = %chain, "auto-maintenance worker could not be submitted");
    }
}

/// One admitted job's place in the close wait. The worker body and the dispatch that admitted it share it,
/// and the job is released once both are done with it: when the body ends, normally or by unwinding, or when
/// the body was never started and the dispatch has handled the failed submission.
struct Slot {
    jobs: Arc<Jobs>,
}

impl Slot {
    fn admit(jobs: &Arc<Jobs>) -> Option<Self> {
        let mut state = jobs.lock();
        if state.admission_closed {
            return None;
        }
        // Each admitted job holds a live thread or an in-flight dispatch, so the count stays far below the limit.
        state.unfinished += 1;
        drop(state);
        Some(Self {
            jobs: Arc::clone(jobs),
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.jobs.lock();
        // Every slot was counted once by `admit`, so the count is at least one here.
        state.unfinished -= 1;
        self.jobs.released.notify_all();
    }
}

/// Starts a named worker thread. No handle is kept: shutdown waits for the job through close, not by joining
/// the thread.
fn spawn_worker(name: String, work: MaintenanceWork) -> io::Result<()> {
    thread::Builder::new().name(name).spawn(work).map(drop)
}

/// A caught panic as the failure it stands for, carrying the payload's text.
fn panic_error(payload: &(dyn Any + Send)) -> BoxError {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("maintenance panicked without a message")
        .into()
}

fn error_chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(source) = cause {
        text.push_str(": ");
        text.push_str(&source.to_string());
        cause = source.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::AtomicBool;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    const BOUND: Duration = Duration::from_secs(5);
    const JOB_WARNING: &str = "auto-maintenance job failed; final cleanup will be unclean";
    const SUBMISSION_WARNING: &str = "auto-maintenance worker could not be submitted";
    const FALLBACK_GIT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/git_maintenance_tasks/fallback-git.sh"
    ));

    type Workers = Arc<Mutex<Vec<JoinHandle<()>>>>;
    type Events = Arc<Mutex<Vec<(Level, String, String)>>>;

    fn unused_executor() -> GitExecutor {
        GitExecutor::new("unused-worktree", "unused-home")
    }

    /// Starts each worker as a named thread and keeps its handle, so the test can join it.
    fn tracked_spawner(
        workers: &Workers,
    ) -> impl Fn(String, MaintenanceWork) -> io::Result<()> + Send + Sync + 'static {
        let workers = Arc::clone(workers);
        move |name: String, work: MaintenanceWork| {
            let worker = thread::Builder::new().name(name).spawn(work)?;
            workers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(worker);
            Ok(())
        }
    }

    /// Joins every worker started so far; a worker that ended in a panic was not contained.
    fn join_workers(workers: &Workers) {
        let started: Vec<_> = workers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect();
        for worker in started {
            assert!(
                worker.join().is_ok(),
                "a maintenance worker ended with an uncaught panic"
            );
        }
    }

    /// Each job fails with the next message, in the order the jobs run.
    fn failing_jobs(
        messages: Vec<&'static str>,
    ) -> impl Fn(&GitExecutor) -> Result<(), BoxError> + Send + Sync + 'static {
        let next = Mutex::new(messages.into_iter());
        move |_: &GitExecutor| {
            let message = next
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .next()
                .expect("one failure per job");
            Err(message.into())
        }
    }

    fn failure_messages(tasks: &GitMaintenanceTasks) -> Vec<String> {
        tasks.failures().iter().map(ToString::to_string).collect()
    }

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + BOUND;
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn join_within<T>(handle: JoinHandle<T>, what: &str) -> T {
        wait_until(what, || handle.is_finished());
        handle
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
    }

    fn spawn_closer(tasks: &Arc<GitMaintenanceTasks>) -> JoinHandle<()> {
        let tasks = Arc::clone(tasks);
        thread::spawn(move || tasks.close())
    }

    fn close_bounded(tasks: &Arc<GitMaintenanceTasks>, workers: &Workers) {
        join_within(spawn_closer(tasks), "product close within the bounded wait");
        join_workers(workers);
    }

    struct Latch {
        count: Mutex<usize>,
        reached: Condvar,
    }

    impl Latch {
        fn new(count: usize) -> Arc<Self> {
            Arc::new(Self {
                count: Mutex::new(count),
                reached: Condvar::new(),
            })
        }

        fn count_down(&self) {
            let mut count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.reached.notify_all();
            }
        }

        fn wait(&self, timeout: Duration) -> bool {
            let count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
            let (count, _) = self
                .reached
                .wait_timeout_while(count, timeout, |count| *count > 0)
                .unwrap_or_else(PoisonError::into_inner);
            *count == 0
        }
    }

    /// A stand-in git binary in a fresh directory, and an executor that runs it.
    struct FallbackGit {
        _dir: tempfile::TempDir,
        home: PathBuf,
        exec: GitExecutor,
    }

    impl FallbackGit {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            fs::create_dir(&home).unwrap();
            let binary = dir.path().join("git");
            install_script(&binary, FALLBACK_GIT);
            let exec = GitExecutor::with_options(
                dir.path().join("work"),
                &home,
                GitExecutor::DEFAULT_TIMEOUT_SECONDS,
                binary,
                GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
                GitExecutor::DEFAULT_MAX_STDERR_BYTES,
            );
            Self {
                _dir: dir,
                home,
                exec,
            }
        }

        fn calls(&self) -> Vec<String> {
            fs::read_to_string(self.home.join("calls"))
                .unwrap_or_default()
                .split_terminator('\n')
                .map(str::to_owned)
                .collect()
        }

        fn marked(&self, name: &str) -> bool {
            self.home.join(name).exists()
        }

        fn mark(&self, name: &str) {
            fs::write(self.home.join(name), b"").unwrap();
        }
    }

    fn install_script(path: &Path, script: &str) {
        // A concurrent fork in the test process could inherit a writable script descriptor and make the exec
        // fail with ETXTBSY, so a child process writes the script.
        let status = Command::new("/bin/sh")
            .args([
                "-ec",
                r#"printf '%s' "$2" > "$1"
exec /bin/chmod 700 "$1""#,
                "install-script",
            ])
            .arg(path)
            .arg(script)
            .status()
            .expect("could not run the script installer");
        assert!(
            status.success(),
            "installing {} failed: {status}",
            path.display()
        );
    }

    struct Capture(Events);

    #[derive(Default)]
    struct Fields {
        message: String,
        error: String,
    }

    impl Visit for Fields {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            match field.name() {
                "message" => self.message = format!("{value:?}"),
                "error" => self.error = format!("{value:?}"),
                _ => {}
            }
        }
    }

    impl Subscriber for Capture {
        fn register_callsite(
            &self,
            _: &'static Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Thread-local subscribers must not cache another thread's interest globally.
            tracing::subscriber::Interest::sometimes()
        }

        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut fields = Fields::default();
            event.record(&mut fields);
            self.0.lock().unwrap_or_else(PoisonError::into_inner).push((
                *event.metadata().level(),
                fields.message,
                fields.error,
            ));
        }
    }

    /// Runs `block` with a log capture as the thread's dispatcher; a worker it admits carries the capture.
    fn capture_logs<T>(block: impl FnOnce() -> T) -> (T, Vec<(Level, String, String)>) {
        let events = Events::default();
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let interest_guard = tracing::Dispatch::new(Capture(Arc::clone(&events)));
        let value = tracing::subscriber::with_default(Capture(Arc::clone(&events)), block);
        drop(interest_guard);
        let events = events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        (value, events)
    }

    fn warning(message: &str, error: &str) -> (Level, String, String) {
        (Level::WARN, message.to_owned(), error.to_owned())
    }

    #[test]
    fn should_ignore_retained_identities_and_count_every_omitted_observation_when_primary_is_error()
    {
        // The JVM server skipped a failure instance it already held and kept one `Error` beside the first
        // failure. Each Rust failure is its own value, so all six are observations: one kept, five counted.
        let failures = [
            "first Error",
            "first Error",
            "repeated omitted Error",
            "repeated omitted Error",
            "omitted Exception",
            "first Error",
        ];
        let workers = Workers::default();
        let tasks = Arc::new(
            GitMaintenanceTasks::new()
                .with_spawner(tracked_spawner(&workers))
                .with_job_runner(failing_jobs(failures.to_vec())),
        );

        for _ in failures {
            assert!(tasks.dispatch(&unused_executor()));
            join_workers(&workers);
        }
        close_bounded(&tasks, &workers);

        for _ in 0..3 {
            assert_eq!(failure_messages(&tasks), ["first Error"]);
            assert_eq!(tasks.omitted_failure_count(), 5);
        }
    }

    /// The JVM server rethrew the submission `Error` to the caller and kept a separate `Error` slot. A Rust
    /// submission fails with a spawn error or a panicking spawner, which is retained like any other failure.
    fn propagate_exact_submission_error_after_history_is_full(fail_start: bool) {
        let workers = Workers::default();
        let fail = Arc::new(AtomicBool::new(false));
        let spawner = {
            let fail = Arc::clone(&fail);
            let tracked = tracked_spawner(&workers);
            move |name: String, work: MaintenanceWork| {
                if !fail.load(Ordering::SeqCst) {
                    return tracked(name, work);
                }
                if fail_start {
                    panic!("unretained submission Error");
                }
                Err(io::Error::other("unretained submission Error"))
            }
        };
        let tasks = Arc::new(
            GitMaintenanceTasks::new()
                .with_spawner(spawner)
                .with_job_runner(failing_jobs(vec![
                    "primary worker failure",
                    "representative worker Error",
                    "primary worker failure",
                    "representative worker Error",
                ])),
        );

        for _ in 0..4 {
            assert!(tasks.dispatch(&unused_executor()));
            join_workers(&workers);
        }
        assert_eq!(failure_messages(&tasks), ["primary worker failure"]);
        assert_eq!(tasks.omitted_failure_count(), 3);
        fail.store(true, Ordering::SeqCst);

        assert!(!tasks.dispatch(&unused_executor()));
        assert_eq!(failure_messages(&tasks), ["primary worker failure"]);
        assert_eq!(tasks.omitted_failure_count(), 4);
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
        close_bounded(&tasks, &workers);
    }

    #[test]
    fn should_propagate_exact_submission_error_after_history_is_full_when_fail_start_false() {
        propagate_exact_submission_error_after_history_is_full(false);
    }

    #[test]
    fn should_propagate_exact_submission_error_after_history_is_full_when_fail_start_true() {
        propagate_exact_submission_error_after_history_is_full(true);
    }

    #[test]
    fn inert_preparation_behavior_never_admits_or_creates_a_worker() {
        let tasks = GitMaintenanceTasks::inert();

        assert!(!tasks.dispatch(&GitExecutor::new("unused-worktree", "unused-home")));
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
        tasks.close();
    }

    #[test]
    fn two_jobs_run_independently_while_close_seals_admission_and_waits_without_interrupting_them()
    {
        let entered = Latch::new(2);
        let release = Latch::new(1);
        let completed = Latch::new(2);
        let worker_names = Arc::new(Mutex::new(Vec::new()));
        let worker_failures = Arc::new(AtomicBool::new(false));
        let workers = Workers::default();
        let job = {
            let (entered, release, completed) = (
                Arc::clone(&entered),
                Arc::clone(&release),
                Arc::clone(&completed),
            );
            let (worker_names, worker_failures) =
                (Arc::clone(&worker_names), Arc::clone(&worker_failures));
            move |_: &GitExecutor| -> Result<(), BoxError> {
                worker_names
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(thread::current().name().map(str::to_owned));
                entered.count_down();
                let released = release.wait(BOUND);
                completed.count_down();
                if released {
                    Ok(())
                } else {
                    worker_failures.store(true, Ordering::SeqCst);
                    Err("maintenance release timed out".into())
                }
            }
        };
        let tasks = Arc::new(
            GitMaintenanceTasks::new()
                .with_spawner(tracked_spawner(&workers))
                .with_job_runner(job),
        );
        let executor = unused_executor();

        assert!(tasks.dispatch(&executor));
        assert!(tasks.dispatch(&executor));
        assert!(entered.wait(BOUND));

        let closer = spawn_closer(&tasks);
        wait_until("admission to close", || tasks.admission_closed_for_test());
        assert!(!tasks.dispatch(&executor));
        assert!(!closer.is_finished());
        assert_eq!(tasks.unfinished_jobs_for_test(), 2);

        release.count_down();
        join_within(closer, "close");
        assert!(completed.wait(BOUND));
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
        // Rust threads have no daemon flag; both jobs ran on the named maintenance workers.
        let mut names = worker_names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        names.sort();
        assert_eq!(
            names,
            [
                Some("plainbase-git-maintenance-1".to_owned()),
                Some("plainbase-git-maintenance-2".to_owned()),
            ]
        );
        // Nothing in the Rust server interrupts threads, so no worker interrupt can be observed.
        assert!(!worker_failures.load(Ordering::SeqCst));
        join_workers(&workers);
    }

    #[test]
    fn primary_failure_invokes_fallback_under_the_same_admitted_obligation_and_preserves_its_interrupt()
     {
        // Nothing in the Rust server interrupts threads, so no interrupt crosses from the primary to the
        // fallback; the fallback itself still runs under the one admitted job.
        let git = FallbackGit::new();
        let workers = Workers::default();
        let tasks = Arc::new(GitMaintenanceTasks::new().with_spawner(tracked_spawner(&workers)));

        assert!(tasks.dispatch(&git.exec));
        close_bounded(&tasks, &workers);

        assert_eq!(git.calls(), ["maintenance run --auto --quiet", "gc --auto"]);
        assert!(tasks.failures().is_empty());
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
    }

    #[test]
    fn held_fallback_keeps_close_pending_as_one_obligation_until_fallback_completes() {
        let git = FallbackGit::new();
        git.mark("hold-fallback");
        let workers = Workers::default();
        let tasks = Arc::new(GitMaintenanceTasks::new().with_spawner(tracked_spawner(&workers)));

        assert!(tasks.dispatch(&git.exec));
        wait_until("the primary", || {
            git.calls()
                .first()
                .is_some_and(|call| call == "maintenance run --auto --quiet")
        });
        wait_until("the fallback", || git.marked("fallback-entered"));

        let closer = spawn_closer(&tasks);
        wait_until("admission to close", || tasks.admission_closed_for_test());
        assert_eq!(tasks.unfinished_jobs_for_test(), 1);
        assert!(!closer.is_finished());
        assert!(!git.marked("fallback-completed"));

        git.mark("release-fallback");
        wait_until("the fallback to complete", || {
            git.marked("fallback-completed")
        });
        join_workers(&workers);
        join_within(closer, "close");
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
        assert!(tasks.failures().is_empty());
    }

    #[test]
    fn worker_error_is_contained_asynchronously_and_releases_its_slot() {
        let workers = Workers::default();
        let tasks = Arc::new(
            GitMaintenanceTasks::new()
                .with_spawner(tracked_spawner(&workers))
                .with_job_runner(|_: &GitExecutor| -> Result<(), BoxError> {
                    panic!("worker failure")
                }),
        );

        let ((), logs) = capture_logs(|| {
            assert!(tasks.dispatch(&unused_executor()));
            close_bounded(&tasks, &workers);
        });

        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
        assert_eq!(failure_messages(&tasks), ["worker failure"]);
        assert_eq!(logs, [warning(JOB_WARNING, "worker failure")]);
    }

    #[test]
    fn submission_failure_releases_its_slot_and_preserves_synchronous_error_propagation() {
        // The JVM server rethrew this `Error` to the caller; a Rust spawn error is warned and refused.
        let tasks = Arc::new(GitMaintenanceTasks::new().with_spawner(
            |_: String, _: MaintenanceWork| Err(io::Error::other("submission failure")),
        ));

        let (submitted, logs) = capture_logs(|| tasks.dispatch(&unused_executor()));

        assert!(!submitted);
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
        assert_eq!(failure_messages(&tasks), ["submission failure"]);
        assert_eq!(logs, [warning(SUBMISSION_WARNING, "submission failure")]);
        close_bounded(&tasks, &Workers::default());
    }

    #[test]
    fn thread_start_submission_failure_releases_its_slot_and_preserves_synchronous_error_propagation()
     {
        // The JVM server rethrew this `Error` to the caller; a panicking spawner is warned and refused.
        let tasks = Arc::new(GitMaintenanceTasks::new().with_spawner(
            |_: String, _: MaintenanceWork| -> io::Result<()> { panic!("thread start failure") },
        ));

        let (submitted, logs) = capture_logs(|| tasks.dispatch(&unused_executor()));

        assert!(!submitted);
        assert_eq!(tasks.unfinished_jobs_for_test(), 0);
        assert_eq!(failure_messages(&tasks), ["thread start failure"]);
        assert_eq!(logs, [warning(SUBMISSION_WARNING, "thread start failure")]);
        close_bounded(&tasks, &Workers::default());
    }

    #[test]
    fn production_workers_are_named_and_log_through_the_dispatching_thread() {
        let worker_name = Arc::new(Mutex::new(None));
        let tasks = Arc::new(GitMaintenanceTasks::new().with_job_runner({
            let worker_name = Arc::clone(&worker_name);
            move |_: &GitExecutor| -> Result<(), BoxError> {
                *worker_name.lock().unwrap_or_else(PoisonError::into_inner) =
                    thread::current().name().map(str::to_owned);
                Err("production worker failure".into())
            }
        }));

        let ((), logs) = capture_logs(|| {
            assert!(tasks.dispatch(&unused_executor()));
            close_bounded(&tasks, &Workers::default());
        });

        assert_eq!(
            *worker_name.lock().unwrap_or_else(PoisonError::into_inner),
            Some("plainbase-git-maintenance-1".to_owned())
        );
        assert_eq!(failure_messages(&tasks), ["production worker failure"]);
        assert_eq!(logs, [warning(JOB_WARNING, "production worker failure")]);
    }

    #[test]
    fn forecast_counts_sixty_seconds_per_unfinished_job_until_close() {
        let entered = Latch::new(1);
        let release = Latch::new(1);
        let workers = Workers::default();
        let tasks = Arc::new(
            GitMaintenanceTasks::new()
                .with_spawner(tracked_spawner(&workers))
                .with_job_runner({
                    let (entered, release) = (Arc::clone(&entered), Arc::clone(&release));
                    move |_: &GitExecutor| -> Result<(), BoxError> {
                        entered.count_down();
                        if release.wait(BOUND) {
                            Ok(())
                        } else {
                            Err("forecast job release timed out".into())
                        }
                    }
                }),
        );
        assert_eq!(tasks.forecast_millis(), 0);

        assert!(tasks.dispatch(&unused_executor()));
        assert!(entered.wait(BOUND));
        assert_eq!(tasks.forecast_millis(), 60_000);
        assert_eq!(tasks.close_admission_and_forecast_millis(), 60_000);
        assert!(tasks.admission_closed_for_test());

        release.count_down();
        close_bounded(&tasks, &workers);
        assert_eq!(tasks.forecast_millis(), 0);
        assert_eq!(tasks.close_admission_and_forecast_millis(), 0);
        assert!(tasks.failures().is_empty());
    }
}
