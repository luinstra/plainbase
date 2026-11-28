//! Port of `server/src/test/kotlin/com/plainbase/frameworks/lifecycle/Stage0cW1AlarmShutdownTest.kt`.
//! The rebuild remains inside the real alarm worker while a fresh process probes the data lock.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::{exit_code, run_server};
use plainbase_domain::kt;
use plainbase_domain::service::{IndexBuilder, RebuildScheduler};
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_lifecycle::{StopCause, StopLatch};
use rusqlite::trace::{TraceEvent, TraceEventCodes};

use support::child::{
    FixtureWorkers, OwnedResourceCapture, OwnershipFixtureOptions, OwnershipFixtureRecord,
    OwnershipOutput, RecordingAlarm, finish_fixture, object_config_for_ownership, panic_failure,
    with_empty_list_endpoint, with_ownership_fixture,
};
use support::command::{
    CommandFixtureError, FixtureFailure, IdentitySafeFailureAccumulator, Stage0cParentDeadline,
    Stage0cReadiness, probe_data_dir_lock,
};

pub mod support;

pub const TEST_GRACE_MILLIS: i64 = 100;
pub const SHUTDOWN_LATCH_TIMEOUT: Duration = Duration::from_secs(5);
pub const PARENT_WATCHDOG: Duration = Duration::from_secs(180);
const OBSERVATION_BOUND: Duration = Duration::from_secs(30);

/// Observes the same physical connection on which the rebuild's query was held.
#[derive(Debug)]
pub struct HeldQuery {
    pub statement: String,
    pub thread: ThreadId,
    connection_closed: Arc<AtomicBool>,
}

impl HeldQuery {
    #[must_use]
    pub fn connection_closed(&self) -> bool {
        self.connection_closed.load(Ordering::SeqCst)
    }
}

/// Holds the first read on the armed scheduler thread, at the real SQLite statement boundary.
#[derive(Debug)]
pub struct HoldingSqlDriver {
    pub armed: AtomicBool,
    pub scheduled_thread: OnceLock<ThreadId>,
    pub entered: Stage0cReadiness,
    pub release: Stage0cReadiness,
    pub completed: AtomicBool,
    pub query: OnceLock<HeldQuery>,
    pub wait_failure: OnceLock<io::Error>,
    parent: Stage0cParentDeadline,
}

impl HoldingSqlDriver {
    pub fn new(parent: Stage0cParentDeadline) -> Self {
        Self {
            armed: AtomicBool::new(false),
            scheduled_thread: OnceLock::new(),
            entered: Stage0cReadiness::default(),
            release: Stage0cReadiness::default(),
            completed: AtomicBool::new(false),
            query: OnceLock::new(),
            wait_failure: OnceLock::new(),
            parent,
        }
    }

    fn observe(&self, event: TraceEvent<'_>, closed: &Arc<AtomicBool>) {
        let thread = thread::current().id();
        if !self.armed.load(Ordering::SeqCst) || self.scheduled_thread.get() != Some(&thread) {
            return;
        }
        match event {
            TraceEvent::Stmt(statement, _) if self.query.get().is_none() => {
                let sql = statement.sql();
                // Transaction control also traces on this connection. Wait at the first read.
                if !sql.split_ascii_whitespace().next().is_some_and(|keyword| {
                    keyword.eq_ignore_ascii_case("SELECT") || keyword.eq_ignore_ascii_case("WITH")
                }) {
                    return;
                }
                if self
                    .query
                    .set(HeldQuery {
                        statement: sql.into_owned(),
                        thread,
                        connection_closed: Arc::clone(closed),
                    })
                    .is_ok()
                {
                    self.entered.signal();
                    // A trace callback has no error return. Keep any wait failure for the owner and
                    // let SQLite finish the statement so fixture cleanup can still join the worker.
                    let wait = self
                        .parent
                        .await_latch(&self.release, "alarm shutdown query release", Duration::MAX)
                        .and_then(|released| {
                            released.then_some(()).ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "held query was not released",
                                )
                            })
                        });
                    if let Err(error) = wait {
                        let _ = self.wait_failure.set(error);
                    }
                }
            }
            TraceEvent::Profile(statement, _)
                if self.query.get().is_some_and(|query| {
                    Arc::ptr_eq(&query.connection_closed, closed)
                        && query.statement == statement.sql()
                }) =>
            {
                self.completed.store(true, Ordering::SeqCst);
            }
            _ => {}
        }
    }
}

struct HeldRebuild {
    driver: Arc<HoldingSqlDriver>,
    scheduler: OnceLock<Arc<RebuildScheduler>>,
    alarm: OnceLock<Arc<RecordingAlarm>>,
    armed_stop: OnceLock<Arc<StopLatch>>,
    initial_rebuilds: AtomicUsize,
    scheduled_failure: OnceLock<FixtureFailure>,
    scheduled_completed: AtomicBool,
    grace_exhausted: Stage0cReadiness,
    grace_exhausted_at: OnceLock<Instant>,
    grace_exhausted_invocations: AtomicUsize,
    events: Arc<Mutex<Vec<String>>>,
}

impl HeldRebuild {
    fn create_scheduler(
        self: &Arc<Self>,
        builder: Arc<IndexBuilder>,
        fixture: &OwnershipFixtureRecord,
    ) -> Result<Arc<RebuildScheduler>, CommandFixtureError> {
        let delegate = ExecutorAlarm::with_thread_name("plainbase-stage0c-w1-alarm")?;
        let observed = Arc::downgrade(self);
        delegate.configure_shutdown_wait_for_test(TEST_GRACE_MILLIS, move || {
            if let Some(observed) = observed.upgrade() {
                let _ = observed.grace_exhausted_at.set(Instant::now());
                observed
                    .grace_exhausted_invocations
                    .fetch_add(1, Ordering::SeqCst);
                observed.grace_exhausted.signal();
            }
        })?;
        let alarm = Arc::new(RecordingAlarm::new(
            delegate,
            Some(Arc::clone(&self.events)),
            || {},
        ));
        // The rebuild closure must not keep its own scheduler alive.
        let observed = Arc::downgrade(self);
        let scheduler = RebuildScheduler::new(
            move || {
                let observed = observed
                    .upgrade()
                    .ok_or_else(|| io::Error::other("rebuild fixture disappeared"))?;
                let _ = observed.driver.scheduled_thread.set(thread::current().id());
                let result = catch_unwind(AssertUnwindSafe(|| {
                    builder.rebuild().map(|_| ()).map_err(Arc::new)
                }));
                match &result {
                    Ok(Err(error)) => {
                        let _ = observed.scheduled_failure.set(error.clone());
                    }
                    Err(payload) => {
                        let _ = observed.scheduled_failure.set(panic_failure(&**payload));
                    }
                    Ok(Ok(())) => {}
                }
                observed.scheduled_completed.store(true, Ordering::SeqCst);
                Ok(result.unwrap_or_else(|payload| resume_unwind(payload))?)
            },
            alarm.clone(),
        );
        let _ = self.alarm.set(alarm.clone());
        let _ = self.scheduler.set(Arc::clone(&scheduler));
        let close = Arc::clone(&scheduler);
        fixture.track(
            "scheduler",
            move || close.close().map_err(Arc::from),
            move || alarm.is_closed_for_test(),
        );
        Ok(scheduler)
    }

    fn observe_shutdown(
        &self,
        fixture: &OwnershipFixtureRecord,
        captured: &OwnedResourceCapture,
        data: &Path,
    ) -> Result<(), CommandFixtureError> {
        let parent = self.driver.parent;
        let alarm = self.alarm.get().expect("server created its scheduler");
        assert!(parent.await_latch(
            &alarm.close_entered,
            "scheduler drain entry",
            OBSERVATION_BOUND
        )?);
        let started = *alarm
            .close_started_at
            .get()
            .expect("alarm close entry was recorded");
        assert!(
            parent.await_latch(
                &self.grace_exhausted,
                "alarm shutdown alarm grace exhaustion",
                SHUTDOWN_LATCH_TIMEOUT,
            )?,
            "alarm shutdown alarm did not reach its indefinite wait"
        );
        let exhausted = self
            .grace_exhausted_at
            .get()
            .expect("alarm grace exhaustion was recorded");
        assert!(
            exhausted.duration_since(started)
                >= Duration::from_millis(2 * TEST_GRACE_MILLIS.cast_unsigned()),
            "alarm shutdown alarm grace callback fired before both grace periods elapsed"
        );
        // The latch requester returns immediately. Pending shutdown is measured on the serving owner.
        let pending = !fixture.completed_successfully();
        let lock_state = probe_data_dir_lock(
            data,
            parent,
            Some(&|label, child| {
                let closing = Arc::clone(&child);
                fixture.track(
                    label,
                    move || {
                        closing
                            .close()
                            .map_err(|failure| Arc::new(failure) as FixtureFailure)
                    },
                    move || child.is_complete(),
                );
                Ok(())
            }),
        )?;
        let driver_open = !self
            .driver
            .query
            .get()
            .expect("scheduled query entered")
            .connection_closed();
        let search_open = !captured.search_connections_closed_for_test();
        let object = lock(&captured.object_store)
            .clone()
            .expect("server opened the object store");
        let object_open = object.available()?
            && object
                .transport_state_for_test()
                .is_some_and(|(closed, _)| !closed);
        let events = lock(&self.events);
        for resource in ["object", "search", "driver"] {
            assert!(
                !events.iter().any(|event| event == resource),
                "{resource} closed before scheduled rebuild completion"
            );
        }
        assert!(
            !alarm.is_closed_for_test(),
            "alarm terminated before held work was released"
        );
        assert!(pending);
        assert_eq!(lock_state, "HELD");
        assert!(driver_open);
        assert!(search_open);
        assert!(object_open);
        Ok(())
    }
}

// A failing observer still has to unblock SQLite so the owner can finish joining and closing.
struct ReleaseQuery(Arc<HoldingSqlDriver>);

impl Drop for ReleaseQuery {
    fn drop(&mut self) {
        self.0.release.signal();
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn record_close(events: Option<&Mutex<Vec<String>>>, resource: &str) {
    if let Some(events) = events {
        lock(events).push(resource.to_owned());
    }
}

fn captured_closers(
    captured: &Arc<OwnedResourceCapture>,
    events: Option<Arc<Mutex<Vec<String>>>>,
) -> ServerRunControl {
    let (driver, search, object) = (captured.clone(), captured.clone(), captured.clone());
    let (driver_events, search_events, object_events, http_events) = (
        events.clone(),
        events.clone(),
        events.clone(),
        events.clone(),
    );
    ServerRunControl {
        close_http: Box::new(move |server| {
            record_close(http_events.as_deref(), "http");
            server.stop_retaining(&mut || {})
        }),
        close_watcher: Box::new(move |watcher| {
            record_close(events.as_deref(), "watcher");
            Ok(watcher.close()?)
        }),
        close_driver: Box::new(move |db| {
            record_close(driver_events.as_deref(), "driver");
            driver.close_driver(db)
        }),
        close_search: Box::new(move |db| {
            record_close(search_events.as_deref(), "search");
            search.close_search(db)
        }),
        close_object: Box::new(move |store| {
            record_close(object_events.as_deref(), "object");
            object.close_object(store)
        }),
        ..ServerRunControl::default()
    }
}

#[test]
fn a_real_rebuild_remains_live_through_both_alarm_waits_and_retains_data_dir_ownership()
-> Result<(), CommandFixtureError> {
    let parent = Stage0cParentDeadline::new(PARENT_WATCHDOG)?;
    with_empty_list_endpoint(
        || {},
        |endpoint| {
            with_ownership_fixture(
                OwnershipFixtureOptions {
                    run_timeout: PARENT_WATCHDOG,
                    join_timeout: Duration::from_millis(
                        ExecutorAlarm::CLOSE_BOUND_MILLIS.cast_unsigned(),
                    ),
                    parent: Some(parent),
                },
                |fixture, content, data| {
                    let held = Arc::new(HeldRebuild {
                        driver: Arc::new(HoldingSqlDriver::new(parent)),
                        scheduler: OnceLock::new(),
                        alarm: OnceLock::new(),
                        armed_stop: OnceLock::new(),
                        initial_rebuilds: AtomicUsize::new(0),
                        scheduled_failure: OnceLock::new(),
                        scheduled_completed: AtomicBool::new(false),
                        grace_exhausted: Stage0cReadiness::default(),
                        grace_exhausted_at: OnceLock::new(),
                        grace_exhausted_invocations: AtomicUsize::new(0),
                        events: Arc::default(),
                    });
                    let captured = Arc::new(OwnedResourceCapture::default());
                    type Observer = JoinHandle<Result<Instant, CommandFixtureError>>;
                    let observer = Arc::new(Mutex::new(None::<Observer>));
                    let worker = Arc::clone(&observer);
                    let rescue = Arc::clone(&held.driver);
                    fixture.track(
                        "alarm shutdown observer",
                        move || {
                            rescue.release.signal();
                            Ok(())
                        },
                        move || lock(&worker).as_ref().is_none_or(JoinHandle::is_finished),
                    );
                    let arm = Arc::clone(&held);
                    let schedule = Arc::clone(&held);
                    let boot = Arc::clone(&held);
                    let start = Arc::clone(&held);
                    let arm_fixture = Arc::clone(fixture);
                    let schedule_fixture = Arc::clone(fixture);
                    let start_fixture = Arc::clone(fixture);
                    let observed_data = data.to_owned();
                    let observed_resources = Arc::clone(&captured);
                    let observer_slot = Arc::clone(&observer);
                    let workers = FixtureWorkers::default();
                    let driver = Arc::clone(&held.driver);
                    let openers = captured.openers_with_driver_trace(
                        fixture,
                        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
                        move |event, closed| driver.observe(event, closed),
                    );
                    let config = object_config_for_ownership(content, data, endpoint, false)?;
                    let control = ServerRunControl {
                        arm: Some(Box::new(move |latch| {
                            arm_fixture.arm(Arc::clone(&latch));
                            let _ = arm.armed_stop.set(latch);
                        })),
                        create_scheduler: Box::new(move |builder| {
                            schedule.create_scheduler(builder, &schedule_fixture)
                        }),
                        initial_rebuild: Box::new(move |builder| {
                            boot.initial_rebuilds.fetch_add(1, Ordering::SeqCst);
                            Ok(builder.rebuild().map(|_| ())?)
                        }),
                        start_server: Box::new(move |_, _| {
                            let release = ReleaseQuery(Arc::clone(&start.driver));
                            start
                                .driver
                                .armed
                                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                                .map_err(|_| {
                                    io::Error::other("scheduler was armed more than once")
                                })?;
                            start
                                .scheduler
                                .get()
                                .ok_or_else(|| {
                                    io::Error::other("server did not create its scheduler")
                                })?
                                .schedule()?;
                            if !parent.await_latch(
                                &start.driver.entered,
                                "alarm shutdown scheduled rebuild query entry",
                                OBSERVATION_BOUND,
                            )? {
                                return Err(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "scheduled rebuild never entered its query",
                                )
                                .into());
                            }
                            let stop = start.armed_stop.get().ok_or_else(|| {
                                io::Error::other("server did not arm its stop latch")
                            })?;
                            let held = Arc::clone(&start);
                            let fixture = Arc::clone(&start_fixture);
                            let captured = Arc::clone(&observed_resources);
                            let data = observed_data.clone();
                            *lock(&observer_slot) = Some(workers.start(
                                "plainbase-stage0c-w1-observer",
                                move || {
                                    held.observe_shutdown(&fixture, &captured, &data)?;
                                    let released = Instant::now();
                                    fixture.bound_run_completion(released + OBSERVATION_BOUND);
                                    drop(release);
                                    Ok(released)
                                },
                            )?);
                            let _ = stop.request(StopCause::StdinClosed);
                            Ok(())
                        }),
                        ..captured_closers(&captured, Some(Arc::clone(&held.events)))
                    };
                    let outcome = catch_unwind(AssertUnwindSafe(|| {
                        let outcome = fixture.run(move || {
                            Ok(run_server(
                                &config,
                                &OwnershipOutput::default(),
                                &openers,
                                control,
                            ))
                        })?;
                        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
                        Ok(())
                    }));
                    held.driver.release.signal();
                    let observed = {
                        let mut observer = lock(&observer);
                        if observer
                            .as_ref()
                            .is_some_and(|worker| !parent.join(worker, OBSERVATION_BOUND))
                        {
                            Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "alarm shutdown observer survived bounded cleanup",
                            ))
                        } else {
                            Ok(observer.take().map(JoinHandle::join))
                        }
                    };
                    let mut failures = IdentitySafeFailureAccumulator::default();
                    let released = match observed {
                        Ok(Some(Ok(Ok(released)))) => Some(released),
                        Ok(Some(Ok(Err(error)))) => {
                            failures.add(Some(error.into()));
                            None
                        }
                        Ok(Some(Err(payload))) if matches!(outcome, Ok(Ok(()))) => {
                            resume_unwind(payload)
                        }
                        Ok(Some(Err(payload))) => {
                            failures.add(Some(panic_failure(&*payload)));
                            None
                        }
                        Err(error) => {
                            failures.add(Some(Arc::new(error)));
                            None
                        }
                        Ok(None) => None,
                    };
                    finish_fixture(outcome, failures)?;
                    let released = released.expect("the shutdown observer ran");
                    let alarm = held.alarm.get().expect("server created its scheduler");
                    assert!(alarm.is_closed_for_test());
                    assert_eq!(held.grace_exhausted_invocations.load(Ordering::SeqCst), 1);
                    assert!(
                        alarm
                            .close_completed_at
                            .get()
                            .is_some_and(|completed| *completed > released),
                        "alarm shutdown scheduler close completed before held work was released"
                    );
                    if let Some(failure) = held.scheduled_failure.get() {
                        return Err(Arc::clone(failure).into());
                    }
                    assert!(
                        held.driver.wait_failure.get().is_none(),
                        "held SQL wait failed: {:?}",
                        held.driver.wait_failure.get()
                    );
                    assert!(held.driver.completed.load(Ordering::SeqCst));
                    assert!(held.scheduled_completed.load(Ordering::SeqCst));
                    assert_eq!(held.initial_rebuilds.load(Ordering::SeqCst), 1);
                    let query = held
                        .driver
                        .query
                        .get()
                        .expect("scheduled rebuild entered SQLite");
                    assert!(!kt::is_blank(&query.statement));
                    assert_eq!(Some(&query.thread), held.driver.scheduled_thread.get());
                    assert_eq!(probe_data_dir_lock(data, parent, None)?, "AVAILABLE");
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn a_healthy_actual_owner_return_closes_the_graph_without_arming_a_held_rebuild()
-> Result<(), CommandFixtureError> {
    let parent = Stage0cParentDeadline::new(OBSERVATION_BOUND)?;
    with_empty_list_endpoint(
        || {},
        |endpoint| {
            with_ownership_fixture(
                OwnershipFixtureOptions {
                    parent: Some(parent),
                    ..Default::default()
                },
                |fixture, content, data| {
                    let captured = Arc::new(OwnedResourceCapture::default());
                    let initial_rebuilds = Arc::new(AtomicUsize::new(0));
                    let alarm = Arc::new(OnceLock::new());
                    let boot = Arc::clone(&initial_rebuilds);
                    let observed_alarm = Arc::clone(&alarm);
                    let control = ServerRunControl {
                        create_scheduler: Box::new(move |builder| {
                            let alarm = Arc::new(RecordingAlarm::new(
                                ExecutorAlarm::with_thread_name("plainbase-stage0c-w1-healthy")?,
                                None,
                                || {},
                            ));
                            let _ = observed_alarm.set(Arc::clone(&alarm));
                            Ok(RebuildScheduler::new(
                                move || Ok(builder.rebuild().map(|_| ())?),
                                alarm,
                            ))
                        }),
                        initial_rebuild: Box::new(move |builder| {
                            boot.fetch_add(1, Ordering::SeqCst);
                            Ok(builder.rebuild().map(|_| ())?)
                        }),
                        start_server: Box::new(|_, _| Ok(())),
                        ..captured_closers(&captured, None)
                    };
                    let openers = captured.openers(fixture);
                    let config = object_config_for_ownership(content, data, endpoint, false)?;
                    let outcome = fixture.run(move || {
                        Ok(run_server(
                            &config,
                            &OwnershipOutput::default(),
                            &openers,
                            control,
                        ))
                    })?;
                    assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
                    assert_eq!(initial_rebuilds.load(Ordering::SeqCst), 1);
                    assert!(
                        alarm
                            .get()
                            .expect("server created its scheduler")
                            .is_closed_for_test()
                    );
                    assert!(
                        lock(&captured.object_store)
                            .as_ref()
                            .and_then(|object| object.transport_state_for_test())
                            .is_some_and(|(closed, _)| closed)
                    );
                    assert!(captured.search_connections_closed_for_test());
                    assert!(captured.driver_close_completed());
                    assert_eq!(probe_data_dir_lock(data, parent, None)?, "AVAILABLE");
                    Ok(())
                },
            )
        },
    )
}
