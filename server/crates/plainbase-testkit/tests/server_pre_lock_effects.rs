//! Exercises the production seams for effects that must remain on the lock-owned side of startup.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt as _;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use plainbase_cli::cli::{CommandOutput, CommandOutputError, WriteIntent};
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{RunFailureSource, exit_code, run_server};
use plainbase_config::{ConfigLoader, GitConfig, PlainbaseConfig};
use plainbase_domain::repository::StoreError;
use plainbase_fs::{DataDirLock, LocalContentStore, Marker, RootFileKey, close_file};
use plainbase_lifecycle::LifecycleFailure;
use plainbase_objectstore::{
    ClientError, ObjectContentStore, ObjectStoreBuildError, S3ObjectClient, SigV4Signer,
};
use plainbase_store::search::SearchDb;
use rusqlite::{Connection, OpenFlags};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use tempfile::TempDir;

#[path = "support/fake_watch.rs"]
mod fake_watch;

use fake_watch::with_fake_watches;

type BoxError = Box<dyn Error + Send + Sync>;

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects/page.md"
));
const ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects/original.md"
));
const REPLACEMENT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects/replacement.md"
));
const V17_SQL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects/v17.sql"
));

#[test]
fn fixture_cleanup_keeps_a_timeout_sticky_and_deletes_only_after_a_released_worker_exits()
-> Result<(), BoxError> {
    let (entered, did_enter) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let (worker_result, result) = mpsc::sync_channel(1);
    let (worker_files, files) = mpsc::sync_channel(1);
    let release_on_timeout = release.clone();
    let mut base = None;

    let outcome = with_fixture(
        "cleanup-release",
        FixtureOptions {
            run_timeout: Duration::from_millis(25),
            cleanup_timeout: Duration::from_millis(25),
            entry_timeout: Duration::from_secs(1),
            on_worker_survives: Box::new(move || {
                let _ = release_on_timeout.try_send(());
            }),
            on_worker_result: Arc::new(move |outcome| {
                let _ = worker_result.send(matches!(outcome, Ok(Ok(_))));
            }),
            ..FixtureOptions::default()
        },
        |fixture, content, data| {
            base = Some(fixture.base().to_owned());
            let (content, data) = (content.to_owned(), data.to_owned());
            fixture.run_bounded(move || {
                entered.send(())?;
                // The fixture's timeout callback releases this wait while both trees are still live.
                released.recv()?;
                worker_files.send((content.exists(), data.exists()))?;
                Ok(0)
            })
        },
    );
    let _ = release.try_send(());

    assert!(outcome.unwrap_err().is::<FixtureTimeout>());
    did_enter.recv_timeout(Duration::from_secs(1))?;
    assert_eq!(files.try_recv()?, (true, true));
    assert!(result.try_recv()?);
    assert!(!base.expect("the fixture supplied its base path").exists());
    Ok(())
}

fn hold_data_lock(data: &Path) -> io::Result<DataDirLock> {
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .ok_or_else(|| io::Error::other("fixture DATA_DIR is locked"))
}

fn assert_held_lock_refusal(output: &CaptureOutput, status: i32) {
    assert_eq!(status, 1);
    let errors = output.errors.lock().unwrap();
    let [refusal] = errors.as_slice() else {
        panic!("expected one refusal, got {errors:?}");
    };
    assert!(
        refusal.contains("another Plainbase process is holding"),
        "{refusal}"
    );
}

fn run_status(
    fixture: &mut FixtureOwner,
    config: PlainbaseConfig,
    output: &Arc<CaptureOutput>,
    openers: ServerOpeners,
    control: ServerRunControl,
) -> Result<i32, BoxError> {
    let output = Arc::clone(output);
    fixture.run_bounded(move || {
        let outcome = run_server(
            &config,
            output.as_ref(),
            &with_fake_watches(openers),
            control,
        );
        let status = exit_code(&outcome);
        match outcome.primary {
            Some((_, LifecycleFailure::Error(error))) => Err(Box::new(error)),
            Some((_, LifecycleFailure::Panic(payload))) => resume_unwind(payload),
            None => Ok(status),
        }
    })
}

fn observe_held_lock(
    fixture: &mut FixtureOwner,
    config: PlainbaseConfig,
    stats: &Arc<OpenStats>,
    openers: ServerOpeners,
    baseline: &PreLockBaseline<'_>,
    swap: Option<&SwapFixture>,
) -> Result<PreLockObservation, BoxError> {
    let before = ConstructionCounts::capture();
    let data = config.data_dir.clone();
    let output = Arc::new(CaptureOutput::default());
    let lock = hold_data_lock(&data)?;
    let status = run_status(fixture, config, &output, openers, stats.control(&data))?;
    assert_held_lock_refusal(&output, status);
    let swap = swap.map(|swap| swap.observation.lock().unwrap());
    let observation =
        capture_pre_lock_observation(&data, stats, before, baseline, swap.as_deref())?;
    require_no_pre_lock_resources(&observation)?;
    lock.release()?;
    Ok(observation)
}

#[test]
fn object_held_lock_refusal_leaves_an_absent_app_database_and_all_resource_constructors_untouched()
-> Result<(), BoxError> {
    with_fixture(
        "object-absent",
        FixtureOptions::default(),
        |fixture, content, data| {
            let mirror = data.join("mirror");
            fs::create_dir(&mirror)?;
            write_fixture(&mirror.join("sentinel.md"), "must remain untouched")?;
            let stats = Arc::new(OpenStats::default());
            let observation = observe_held_lock(
                fixture,
                object_config(content, data)?,
                &stats,
                stats.openers(ServerOpeners::default(), None),
                &PreLockBaseline {
                    mirror: Some((&mirror, tree_snapshot(&mirror)?)),
                    ..Default::default()
                },
                None,
            )?;
            assert!(observation.app_family.is_empty());
            assert!(observation.search_family.is_empty());
            Ok(())
        },
    )
}

fn seed_prior_state(data: &Path, search: bool) -> Result<PreLockBaseline<'static>, BoxError> {
    let app = data.join("plainbase.db");
    seed_v17_database(&app)?;
    if search {
        seed_search_database(&data.join("search.db"))?;
    }
    Ok(PreLockBaseline {
        app_family: file_family(data, "plainbase.db")?,
        search_family: file_family(data, "search.db")?,
        app_schema: Some(v17_signature(&app)?),
        mirror: None,
    })
}

#[test]
fn object_held_lock_refusal_preserves_a_real_v17_app_database_and_search_database_byte_for_byte()
-> Result<(), BoxError> {
    with_fixture(
        "object-prior",
        FixtureOptions::default(),
        |fixture, content, data| {
            let baseline = seed_prior_state(data, true)?;
            let mirror = data.join("mirror");
            fs::create_dir(&mirror)?;
            write_fixture(&mirror.join("sentinel.md"), "must remain untouched")?;
            let baseline = PreLockBaseline {
                mirror: Some((&mirror, tree_snapshot(&mirror)?)),
                ..baseline
            };
            let stats = Arc::new(OpenStats::default());
            let observation = observe_held_lock(
                fixture,
                object_config(content, data)?,
                &stats,
                stats.openers(ServerOpeners::default(), None),
                &baseline,
                None,
            )?;
            assert_eq!(
                observation.app_family,
                fingerprint_family(&baseline.app_family)
            );
            assert_eq!(
                observation.search_family,
                fingerprint_family(&baseline.search_family)
            );
            Ok(())
        },
    )
}

const OBJECT_CONSTRUCTOR_FAILURE: &str = "object constructor sentinel";

fn failing_object_opener() -> ServerOpeners {
    ServerOpeners {
        open_object: Arc::new(|_, _, _, _| {
            Err(ObjectStoreBuildError::Client(ClientError::Protocol(
                OBJECT_CONSTRUCTOR_FAILURE.into(),
            )))
        }),
        ..ServerOpeners::default()
    }
}

#[test]
fn object_constructor_failure_occurs_only_after_lock_refuses_before_the_object_opener()
-> Result<(), BoxError> {
    with_fixture(
        "object-constructor-held",
        FixtureOptions::default(),
        |fixture, content, data| {
            let before = ConstructionCounts::capture();
            let stats = Arc::new(OpenStats::default());
            let output = Arc::new(CaptureOutput::default());
            let lock = hold_data_lock(data)?;
            let status = run_status(
                fixture,
                object_config(content, data)?,
                &output,
                stats.openers(failing_object_opener(), None),
                stats.control(data),
            )?;
            assert_held_lock_refusal(&output, status);
            assert_eq!(stats.driver_opens.load(Ordering::Relaxed), 0);
            assert_eq!(stats.object_opens.load(Ordering::Relaxed), 0);
            assert_eq!(stats.search_opens.load(Ordering::Relaxed), 0);
            assert_eq!(
                ConstructionCounts::capture().delta_from(before),
                ConstructionCounts { object: 0, s3: 0 }
            );
            lock.release()?;
            hold_data_lock(data)?.release()?;
            Ok(())
        },
    )
}

#[test]
fn object_constructor_failure_occurs_only_after_lock_invokes_the_object_opener_after_acquisition()
-> Result<(), BoxError> {
    with_fixture(
        "object-constructor-acquired",
        FixtureOptions::default(),
        |fixture, content, data| {
            let before = ConstructionCounts::capture();
            let stats = Arc::new(OpenStats::default());
            let config = object_config(content, data)?;
            let openers = stats.openers(failing_object_opener(), Some(data.to_owned()));
            let control = stats.control(data);
            fixture.run_bounded(move || {
            let outcome = run_server(&config, &CaptureOutput::default(), &with_fake_watches(openers), control);
            let Some((RunFailureSource::Boot, LifecycleFailure::Error(error))) = &outcome.primary else {
                panic!("expected the boot opener failure, got {:?}", outcome.primary);
            };
            assert!(matches!(error.downcast_ref::<ClientError>(), Some(ClientError::Protocol(message)) if message == OBJECT_CONSTRUCTOR_FAILURE));
            assert!(error.source().is_none());
            Ok(exit_code(&outcome))
        })?;
            assert_eq!(stats.driver_opens.load(Ordering::Relaxed), 1);
            assert_eq!(stats.driver_closes.load(Ordering::Relaxed), 1);
            assert_eq!(stats.object_opens.load(Ordering::Relaxed), 1);
            assert_eq!(stats.search_opens.load(Ordering::Relaxed), 0);
            assert_eq!(*stats.driver_open_lock_held.lock().unwrap(), Some(true));
            assert_eq!(*stats.object_open_lock_held.lock().unwrap(), Some(true));
            assert_eq!(
                ConstructionCounts::capture().delta_from(before),
                ConstructionCounts { object: 0, s3: 0 }
            );
            hold_data_lock(data)?.release()?;
            Ok(())
        },
    )
}

#[test]
fn ordinary_local_held_lock_refusal_preserves_an_absent_app_database() -> Result<(), BoxError> {
    with_fixture(
        "local-absent",
        FixtureOptions::default(),
        |fixture, content, data| {
            let stats = Arc::new(OpenStats::default());
            let observation = observe_held_lock(
                fixture,
                local_config(content, data),
                &stats,
                stats.openers(ServerOpeners::default(), None),
                &PreLockBaseline::default(),
                None,
            )?;
            assert!(observation.app_family.is_empty());
            assert!(observation.search_family.is_empty());
            Ok(())
        },
    )
}

#[test]
fn ordinary_local_held_lock_refusal_preserves_a_real_v17_app_database() -> Result<(), BoxError> {
    with_fixture(
        "local-prior",
        FixtureOptions::default(),
        |fixture, content, data| {
            let baseline = seed_prior_state(data, false)?;
            let stats = Arc::new(OpenStats::default());
            let observation = observe_held_lock(
                fixture,
                local_config(content, data),
                &stats,
                stats.openers(ServerOpeners::default(), None),
                &baseline,
                None,
            )?;
            assert_eq!(
                observation.app_family,
                fingerprint_family(&baseline.app_family)
            );
            Ok(())
        },
    )
}

#[test]
fn a_retained_populated_local_directory_swap_reaches_the_real_gate_and_refuses_without_app_effects()
-> Result<(), BoxError> {
    with_swap_fixture("local-swap-refused", |fixture, swap, content, data| {
        let stats = Arc::new(OpenStats::default());
        let observation = observe_held_lock(
            fixture,
            local_config(content, data),
            &stats,
            swap.openers(&stats),
            &PreLockBaseline::default(),
            Some(&swap),
        )?;
        assert!(observation.store_returned);
        assert!(observation.keys_distinct);
        Ok(())
    })
}

#[test]
fn a_retained_populated_local_directory_swap_preserves_prior_app_and_search_files_under_refusal()
-> Result<(), BoxError> {
    with_swap_fixture(
        "local-swap-refused-prior",
        |fixture, swap, content, data| {
            let baseline = seed_prior_state(data, true)?;
            let stats = Arc::new(OpenStats::default());
            let observation = observe_held_lock(
                fixture,
                local_config(content, data),
                &stats,
                swap.openers(&stats),
                &baseline,
                Some(&swap),
            )?;
            assert_eq!(
                observation.app_family,
                fingerprint_family(&baseline.app_family)
            );
            assert_eq!(
                observation.search_family,
                fingerprint_family(&baseline.search_family)
            );
            assert_eq!(observation.app_schema, baseline.app_schema);
            assert!(observation.store_returned);
            assert!(observation.keys_distinct);
            Ok(())
        },
    )
}

#[test]
fn the_same_retained_populated_local_directory_swap_survives_the_lock_owned_handoff()
-> Result<(), BoxError> {
    with_swap_fixture("local-swap-acquired", |fixture, swap, content, data| {
        let stats = Arc::new(OpenStats::default());
        let app_before = file_family(data, "plainbase.db")?;
        let search_before = file_family(data, "search.db")?;
        let status = run_status(
            fixture,
            local_config(content, data),
            &Arc::new(CaptureOutput::default()),
            swap.openers(&stats),
            stats.control(data),
        )?;
        assert_eq!(status, 0);
        let swap = swap.observation.lock().unwrap();
        assert_distinct_file_keys(&swap)?;
        assert!(swap.store.is_some());
        assert_eq!(stats.driver_opens.load(Ordering::Relaxed), 1);
        assert_eq!(stats.driver_closes.load(Ordering::Relaxed), 1);
        assert_eq!(stats.search_opens.load(Ordering::Relaxed), 1);
        assert_eq!(stats.search_closes.load(Ordering::Relaxed), 1);
        assert!(app_before.is_empty());
        assert!(search_before.is_empty());
        assert!(!file_family(data, "plainbase.db")?.is_empty());
        assert!(!file_family(data, "search.db")?.is_empty());
        Ok(())
    })
}

#[derive(Debug, Default)]
pub struct OpenStats {
    pub driver_opens: AtomicUsize,
    pub driver_closes: AtomicUsize,
    pub driver_open_lock_held: Mutex<Option<bool>>,
    pub object_opens: AtomicUsize,
    pub object_open_lock_held: Mutex<Option<bool>>,
    pub search_opens: AtomicUsize,
    pub search_closes: AtomicUsize,
}

impl OpenStats {
    pub fn openers(
        self: &Arc<Self>,
        defaults: ServerOpeners,
        lock_data: Option<PathBuf>,
    ) -> ServerOpeners {
        let ServerOpeners {
            open_driver,
            open_local,
            open_object,
            open_search,
            open_discussion_backend,
        } = defaults;
        let driver = Arc::clone(self);
        let driver_lock_data = lock_data.clone();
        let object = Arc::clone(self);
        let search = Arc::clone(self);
        ServerOpeners {
            open_driver: Arc::new(move |path| {
                driver.driver_opens.fetch_add(1, Ordering::Relaxed);
                if let Some(data) = driver_lock_data.as_deref() {
                    let held = lock_held(data).map_err(|error| {
                        StoreError::caused_by("cannot inspect DATA_DIR lock", error)
                    })?;
                    *driver
                        .driver_open_lock_held
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(held);
                }
                open_driver(path)
            }),
            open_local,
            open_object: Arc::new(move |config, ignore_rules, is_dirty, rows_at_start| {
                object.object_opens.fetch_add(1, Ordering::Relaxed);
                if let Some(data) = lock_data.as_deref() {
                    let held = lock_held(data).map_err(ClientError::Transport)?;
                    *object
                        .object_open_lock_held
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(held);
                }
                open_object(config, ignore_rules, is_dirty, rows_at_start)
            }),
            open_search: Arc::new(move |path| {
                search.search_opens.fetch_add(1, Ordering::Relaxed);
                open_search(path)
            }),
            open_discussion_backend,
        }
    }

    pub fn control(self: &Arc<Self>, data: &Path) -> ServerRunControl {
        let defaults = ServerRunControl::default();
        let driver = Arc::clone(self);
        let driver_data = data.to_owned();
        let object_data = data.to_owned();
        let search = Arc::clone(self);
        let search_data = data.to_owned();
        ServerRunControl {
            // The fixture observes boot and teardown without starting a listener.
            start_server: Box::new(|_, _| Ok(())),
            close_driver: Box::new(move |db| {
                require_lock_held(&driver_data).map_err(|error| {
                    StoreError::caused_by("app database close requires the DATA_DIR lock", error)
                })?;
                driver.driver_closes.fetch_add(1, Ordering::Relaxed);
                (defaults.close_driver)(db)
            }),
            close_object: Box::new(move |store| {
                require_lock_held(&object_data)?;
                (defaults.close_object)(store)
            }),
            close_search: Box::new(move |db| {
                require_lock_held(&search_data).map_err(|error| {
                    StoreError::caused_by("search database close requires the DATA_DIR lock", error)
                })?;
                search.search_closes.fetch_add(1, Ordering::Relaxed);
                (defaults.close_search)(db)
            }),
            ..defaults
        }
    }
}

#[derive(Debug, Default)]
pub struct SwapObservation {
    pub store: Option<Arc<LocalContentStore>>,
    pub original_key: Option<RootFileKey>,
    pub replacement_key: Option<RootFileKey>,
}

#[derive(Debug)]
pub struct SwapFixture {
    base: PathBuf,
    replacement: PathBuf,
    pub observation: Arc<Mutex<SwapObservation>>,
}

impl SwapFixture {
    pub fn openers(&self, stats: &Arc<OpenStats>) -> ServerOpeners {
        let defaults = ServerOpeners::default();
        let open_local = defaults.open_local;
        let retained = self.base.join("original-retained");
        let replacement = self.replacement.clone();
        let observation = Arc::clone(&self.observation);
        let defaults = ServerOpeners {
            open_local: Arc::new(move |inputs| {
                let path = inputs.root.clone();
                let opened = open_local(inputs)?;
                let mut observed = observation.lock().unwrap_or_else(PoisonError::into_inner);
                observed.store = Some(Arc::clone(&opened));
                observed.original_key = Some(file_key(&path)?);
                // Keep both populated trees alive so their keys cannot alias through inode reuse.
                renameat_with(CWD, &path, CWD, &retained, RenameFlags::NOREPLACE)?;
                renameat_with(CWD, &replacement, CWD, &path, RenameFlags::NOREPLACE)?;
                observed.replacement_key = Some(file_key(&path)?);
                Ok(opened)
            }),
            ..defaults
        };
        stats.openers(defaults, None)
    }
}

#[derive(Debug, Default)]
pub struct CaptureOutput {
    pub errors: Mutex<Vec<String>>,
}

impl CommandOutput for CaptureOutput {
    fn result(&self, _: &str, _: bool) -> Result<(), CommandOutputError> {
        Ok(())
    }

    fn error(&self, text: &str) -> Result<(), CommandOutputError> {
        self.errors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(text.to_owned());
        Ok(())
    }

    fn intent(&self, _: &WriteIntent) -> Result<(), CommandOutputError> {
        Ok(())
    }
}

pub type WorkerResult = thread::Result<Result<i32, BoxError>>;
type WorkerResultObserver = dyn Fn(&WorkerResult) + Send + Sync;

#[derive(Debug)]
pub struct FixtureTimeout {
    message: String,
    pub cleanup_failures: Vec<String>,
}

impl fmt::Display for FixtureTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for FixtureTimeout {}

pub struct FixtureOptions {
    pub run_timeout: Duration,
    pub cleanup_timeout: Duration,
    pub entry_timeout: Duration,
    pub on_worker_survives: Box<dyn Fn()>,
    pub on_worker_result: Arc<WorkerResultObserver>,
    pub before_worker_entry: Arc<dyn Fn() + Send + Sync>,
}

impl fmt::Debug for FixtureOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixtureOptions")
            .field("run_timeout", &self.run_timeout)
            .field("cleanup_timeout", &self.cleanup_timeout)
            .field("entry_timeout", &self.entry_timeout)
            .finish_non_exhaustive()
    }
}

impl Default for FixtureOptions {
    fn default() -> Self {
        Self {
            run_timeout: Duration::from_secs(30),
            cleanup_timeout: Duration::from_secs(10),
            entry_timeout: Duration::from_secs(1),
            on_worker_survives: Box::new(|| {}),
            on_worker_result: Arc::new(|_| {}),
            before_worker_entry: Arc::new(|| {}),
        }
    }
}

#[derive(Debug)]
pub struct FixtureOwner {
    base: TempDir,
    options: FixtureOptions,
    worker: Option<JoinHandle<WorkerResult>>,
}

impl FixtureOwner {
    fn new(base: TempDir, options: FixtureOptions) -> Self {
        Self {
            base,
            options,
            worker: None,
        }
    }

    pub fn base(&self) -> &Path {
        self.base.path()
    }

    pub fn run_bounded(
        &mut self,
        block: impl FnOnce() -> Result<i32, BoxError> + Send + 'static,
    ) -> Result<i32, BoxError> {
        if self.worker.is_some() {
            return Err(io::Error::other("pre-lock fixture already owns a worker").into());
        }
        let (entry, entered) = mpsc::sync_channel(1);
        let worker_entry = entry.clone();
        let before_entry = Arc::clone(&self.options.before_worker_entry);
        let observe = Arc::clone(&self.options.on_worker_result);
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let worker = thread::Builder::new()
            .name("plainbase-prelock-fixture".into())
            .spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    let outcome = catch_unwind(AssertUnwindSafe(|| {
                        before_entry();
                        let _ = worker_entry.send(());
                        block()
                    }));
                    // The observer runs after the result is fixed and cannot replace it.
                    let _ = catch_unwind(AssertUnwindSafe(|| observe(&outcome)));
                    outcome
                })
            })?;

        // Keep the entry wait bounded even if the worker panics before announcing entry.
        let did_enter = entered.recv_timeout(self.options.entry_timeout).is_ok();
        drop(entry);
        let timeout = if !did_enter {
            let millis = self.options.entry_timeout.as_millis();
            Some(format!(
                "pre-lock fixture worker did not enter within its {millis}ms entry bound"
            ))
        } else if !wait_for_worker(&worker, self.options.run_timeout) {
            let millis = self.options.run_timeout.as_millis();
            Some(format!(
                "pre-lock fixture exceeded its {millis}ms run bound"
            ))
        } else {
            None
        };
        if let Some(message) = timeout {
            return Err(self.abort_worker(worker, message).into());
        }
        match worker.join() {
            Ok(Ok(result)) => result,
            Ok(Err(payload)) | Err(payload) => resume_unwind(payload),
        }
    }

    fn abort_worker(
        &mut self,
        worker: JoinHandle<WorkerResult>,
        message: String,
    ) -> FixtureTimeout {
        let mut cleanup_failures = Vec::new();
        // Rust threads are not interrupted. The callback releases any controlled fixture wait.
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| (self.options.on_worker_survives)()))
        {
            cleanup_failures.push(LifecycleFailure::Panic(payload).render());
        }
        if wait_for_worker(&worker, self.options.cleanup_timeout) {
            let _ = worker.join();
        } else {
            let millis = self.options.cleanup_timeout.as_millis();
            cleanup_failures.push(format!(
                "pre-lock fixture worker survived its {millis}ms cleanup bound"
            ));
            self.worker = Some(worker);
        }
        FixtureTimeout {
            message,
            cleanup_failures,
        }
    }
}

impl Drop for FixtureOwner {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            if !worker.is_finished() {
                let _ = catch_unwind(AssertUnwindSafe(|| (self.options.on_worker_survives)()));
                if !wait_for_worker(&worker, self.options.cleanup_timeout) {
                    // An unfinished worker may still be using both trees. Keep them for diagnosis.
                    self.base.disable_cleanup(true);
                    return;
                }
            }
            let _ = worker.join();
        }
    }
}

fn wait_for_worker(worker: &JoinHandle<WorkerResult>, timeout: Duration) -> bool {
    let started = Instant::now();
    while !worker.is_finished() {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return false;
        }
        thread::sleep(remaining.min(Duration::from_millis(1)));
    }
    true
}

pub fn with_fixture<T>(
    prefix: &str,
    options: FixtureOptions,
    block: impl FnOnce(&mut FixtureOwner, &Path, &Path) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let base = tempfile::Builder::new()
        .prefix(&format!("plainbase-prelock-{prefix}"))
        .tempdir()?;
    let mut fixture = FixtureOwner::new(base, options);
    let content = fixture.base().join("content");
    let data = fixture.base().join("data");
    fs::create_dir(&content)?;
    fs::create_dir(&data)?;
    write_fixture(&content.join("index.md"), PAGE)?;
    block(&mut fixture, &content, &data)
}

pub fn with_swap_fixture<T>(
    prefix: &str,
    block: impl FnOnce(&mut FixtureOwner, SwapFixture, &Path, &Path) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let base = tempfile::Builder::new()
        .prefix(&format!("plainbase-prelock-{prefix}"))
        .tempdir()?;
    let mut fixture = FixtureOwner::new(base, FixtureOptions::default());
    let content = fixture.base().join("content");
    let replacement = fixture.base().join("replacement");
    let data = fixture.base().join("data");
    fs::create_dir(&content)?;
    fs::create_dir(&replacement)?;
    fs::create_dir(&data)?;
    write_fixture(&content.join("index.md"), ORIGINAL)?;
    write_fixture(&replacement.join("index.md"), REPLACEMENT)?;
    let swap = SwapFixture {
        base: fixture.base().to_owned(),
        replacement,
        observation: Arc::new(Mutex::new(SwapObservation::default())),
    };
    block(&mut fixture, swap, &content, &data)
}

pub fn local_config(content: &Path, data: &Path) -> PlainbaseConfig {
    let mut config =
        PlainbaseConfig::new(content.to_owned(), data.to_owned(), "127.0.0.1".into(), 0);
    config.git = GitConfig {
        enabled: Some(false),
        ..GitConfig::default()
    };
    config
}

pub fn object_config(content: &Path, data: &Path) -> Result<PlainbaseConfig, BoxError> {
    let env = IndexMap::from([
        ("CONTENT_DIR".into(), content.display().to_string()),
        ("DATA_DIR".into(), data.display().to_string()),
        ("PLAINBASE_STORAGE_BACKEND".into(), "object".into()),
        // No case reaches a request or a real bind. Keep fixture setup independent of socket access.
        ("PLAINBASE_S3_ENDPOINT".into(), "https://127.0.0.1:1".into()),
        ("PLAINBASE_S3_BUCKET".into(), "docs".into()),
        ("PLAINBASE_S3_ACCESS_KEY_ID".into(), "key".into()),
        ("PLAINBASE_S3_SECRET_ACCESS_KEY".into(), "secret".into()),
        ("PLAINBASE_GIT_ENABLED".into(), "false".into()),
        ("PLAINBASE_HOST".into(), "127.0.0.1".into()),
        ("PLAINBASE_PORT".into(), "0".into()),
    ]);
    Ok(ConfigLoader::from_env(&env, &std::env::current_dir()?)?)
}

pub fn seed_v17_database(path: &Path) -> rusqlite::Result<()> {
    let raw = Connection::open(path)?;
    raw.execute_batch(V17_SQL)?;
    raw.close().map_err(|(_, error)| error)
}

pub fn seed_search_database(path: &Path) -> Result<(), StoreError> {
    SearchDb::new(path)?.close()
}

#[derive(Debug, PartialEq, Eq)]
pub struct V17Signature {
    pub user_version: i64,
    pub columns: Vec<String>,
    pub observation: i64,
}

pub fn v17_signature(path: &Path) -> rusqlite::Result<V17Signature> {
    // Reading the signature must never create or upgrade the database being inspected.
    let raw = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let user_version = raw.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let columns = raw
        .prepare("SELECT name FROM pragma_table_info('root_observation') ORDER BY cid")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let observation = raw.query_row(
        "SELECT observation_id FROM root_observation WHERE root = 'docs'",
        [],
        |row| row.get(0),
    )?;
    raw.close().map_err(|(_, error)| error)?;
    Ok(V17Signature {
        user_version,
        columns,
        observation,
    })
}

pub type FileSnapshot = IndexMap<PathBuf, Vec<u8>>;
pub type FileFingerprints = IndexMap<PathBuf, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConstructionCounts {
    pub object: usize,
    pub s3: usize,
}

impl ConstructionCounts {
    pub fn capture() -> Self {
        Self {
            object: ObjectContentStore::<S3ObjectClient>::CONSTRUCTIONS.load(Ordering::Relaxed),
            s3: S3ObjectClient::CONSTRUCTIONS.load(Ordering::Relaxed),
        }
    }

    pub fn delta_from(self, before: Self) -> Self {
        Self {
            object: self.object.wrapping_sub(before.object),
            s3: self.s3.wrapping_sub(before.s3),
        }
    }
}

#[derive(Debug, Default)]
pub struct PreLockBaseline<'a> {
    pub app_family: FileSnapshot,
    pub search_family: FileSnapshot,
    pub app_schema: Option<V17Signature>,
    pub mirror: Option<(&'a Path, FileSnapshot)>,
}

#[derive(Debug)]
pub struct PreLockObservation {
    pub driver_opens: usize,
    pub object_opens: usize,
    pub search_opens: usize,
    pub object_construction_delta: usize,
    pub s3_construction_delta: usize,
    pub app_family: FileFingerprints,
    pub search_family: FileFingerprints,
    pub app_family_unchanged: bool,
    pub search_family_unchanged: bool,
    pub app_schema: Option<V17Signature>,
    pub app_schema_unchanged: bool,
    pub mirror_unchanged: Option<bool>,
    pub store_returned: bool,
    pub retained_key: Option<RootFileKey>,
    pub replacement_key: Option<RootFileKey>,
    pub keys_distinct: bool,
}

pub fn capture_pre_lock_observation(
    data: &Path,
    stats: &OpenStats,
    construction_before: ConstructionCounts,
    baseline: &PreLockBaseline<'_>,
    swap: Option<&SwapObservation>,
) -> Result<PreLockObservation, BoxError> {
    let app_family = fingerprint_family(&file_family(data, "plainbase.db")?);
    let search_family = fingerprint_family(&file_family(data, "search.db")?);
    let app_path = data.join("plainbase.db");
    let app_schema = if baseline.app_schema.is_some() && app_path.try_exists()? {
        Some(v17_signature(&app_path)?)
    } else {
        None
    };
    let mirror_unchanged = baseline
        .mirror
        .as_ref()
        .map(|(path, before)| {
            Ok::<_, io::Error>(fingerprint_tree(path)? == fingerprint_family(before))
        })
        .transpose()?;
    let constructions = ConstructionCounts::capture().delta_from(construction_before);
    let retained_key = swap.and_then(|swap| swap.original_key);
    let replacement_key = swap.and_then(|swap| swap.replacement_key);
    Ok(PreLockObservation {
        driver_opens: stats.driver_opens.load(Ordering::Relaxed),
        object_opens: stats.object_opens.load(Ordering::Relaxed),
        search_opens: stats.search_opens.load(Ordering::Relaxed),
        object_construction_delta: constructions.object,
        s3_construction_delta: constructions.s3,
        app_family_unchanged: app_family == fingerprint_family(&baseline.app_family),
        search_family_unchanged: search_family == fingerprint_family(&baseline.search_family),
        app_schema_unchanged: app_schema == baseline.app_schema,
        mirror_unchanged,
        app_family,
        search_family,
        app_schema,
        store_returned: swap.is_some_and(|swap| swap.store.is_some()),
        retained_key,
        replacement_key,
        keys_distinct: matches!((retained_key, replacement_key), (Some(a), Some(b)) if a != b),
    })
}

pub fn require_no_pre_lock_resources(observation: &PreLockObservation) -> io::Result<()> {
    if observation.driver_opens != 0
        || observation.object_opens != 0
        || observation.search_opens != 0
        || observation.object_construction_delta != 0
        || observation.s3_construction_delta != 0
        || !observation.app_family_unchanged
        || !observation.search_family_unchanged
        || !observation.app_schema_unchanged
        || observation.mirror_unchanged == Some(false)
    {
        return Err(io::Error::other(format!(
            "complete pre-lock observation: {observation:?}"
        )));
    }
    Ok(())
}

pub fn fingerprint_family(family: &FileSnapshot) -> FileFingerprints {
    family
        .iter()
        .map(|(name, bytes)| (name.clone(), SigV4Signer::sha256_hex(bytes)))
        .collect()
}

fn fingerprint_tree(root: &Path) -> io::Result<FileFingerprints> {
    Ok(fingerprint_family(&tree_snapshot(root)?))
}

pub fn file_family(dir: &Path, stem: &str) -> io::Result<FileSnapshot> {
    let mut files = FileSnapshot::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let name = PathBuf::from(format!("{stem}{suffix}"));
        let path = dir.join(&name);
        if path.try_exists()? {
            files.insert(name, fs::read(path)?);
        }
    }
    Ok(files)
}

pub fn tree_snapshot(root: &Path) -> io::Result<FileSnapshot> {
    let mut files = FileSnapshot::new();
    if root.try_exists()? {
        read_tree(root, Path::new(""), &mut files)?;
    }
    Ok(files)
}

fn read_tree(path: &Path, relative: &Path, files: &mut FileSnapshot) -> io::Result<()> {
    // A linked regular file contributes bytes, but a linked directory is never traversed.
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            read_tree(&entry.path(), &relative.join(entry.file_name()), files)?;
        }
    } else if metadata.is_file() || (metadata.is_symlink() && path.is_file()) {
        files.insert(relative.to_owned(), fs::read(path)?);
    }
    Ok(())
}

pub fn write_fixture(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(text.as_bytes());
    let closed = close_file(file);
    written.and(closed)
}

fn file_key(path: &Path) -> io::Result<RootFileKey> {
    let metadata = fs::metadata(path)?;
    Ok(RootFileKey {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

pub fn assert_distinct_file_keys(swap: &SwapObservation) -> io::Result<()> {
    let original = swap
        .original_key
        .ok_or_else(|| io::Error::other("expected a retained file key"))?;
    let replacement = swap
        .replacement_key
        .ok_or_else(|| io::Error::other("expected a replacement file key"))?;
    if original == replacement {
        return Err(io::Error::other(
            "the retained and replacement directories share a file key",
        ));
    }
    Ok(())
}

#[must_use = "the lock probe result must be checked"]
pub fn lock_held(data: &Path) -> io::Result<bool> {
    match DataDirLock::try_acquire(data, Marker::DataDir)? {
        None => Ok(true),
        Some(lock) => {
            lock.release()?;
            Ok(false)
        }
    }
}

pub fn require_lock_held(data: &Path) -> io::Result<()> {
    if lock_held(data)? {
        Ok(())
    } else {
        Err(io::Error::other(
            "DATA_DIR lock was released before resource cleanup",
        ))
    }
}
