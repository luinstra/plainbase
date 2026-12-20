//! The server's real run owner starts and tears down in process.

use std::fs;
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_cli::cli::{CommandOutput, CommandOutputError, WriteIntent};
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{exit_code, run_server};
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_domain::repository::StoreError;
use plainbase_fs::{DataDirLock, Marker};
use plainbase_lifecycle::{StopCause, StopLatch, TerminationSignal};
use plainbase_objectstore::{ObjectContentStore, S3ObjectClient};
use plainbase_testkit::write_page;

use support::child::{
    FixtureStop, FixtureWorkers, IN_PROCESS_RUN_DEADLINE, publish_bound_port_on_ready,
    run_fixture_bounded,
};
use support::command::{CommandFixtureError, Stage0cParentDeadline};
use support::fake_watch::with_fake_watches;

pub mod support;

const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_ownership/readme.md"
));
const MIRROR_SENTINEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects_native/sentinel.md"
));

#[test]
fn a_local_run_returns_cleanly_and_releases_its_resources() -> Result<(), CommandFixtureError> {
    with_fixture(|content, data, stop| {
        let closes = Arc::new(NativeResourceCounts::default());
        let armed = Arc::new(AtomicBool::new(false));
        let control = ServerRunControl {
            start_server: Box::new(|_, _| Ok(())),
            arm: Some(Box::new({
                let armed = Arc::clone(&armed);
                move |latch| {
                    stop.arm(latch);
                    armed.store(true, Ordering::Relaxed);
                }
            })),
            ..close_control(data, &closes)
        };
        let outcome = run_server(
            &config(content, data)?,
            &NativeOutput,
            &with_fake_watches(ServerOpeners::new()),
            control,
        );

        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        assert!(armed.load(Ordering::Relaxed));
        assert_eq!(closes.driver.load(Ordering::Relaxed), 1);
        assert_eq!(closes.search.load(Ordering::Relaxed), 1);
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn a_port_zero_run_publishes_its_complete_bound_port_marker_before_returning_naturally()
-> Result<(), CommandFixtureError> {
    with_fixture(|content, data, stop| {
        let marker = data.join("bound-port");
        let latch = Arc::new(OnceLock::<Arc<StopLatch>>::new());
        let bound_port = Arc::new(OnceLock::new());
        let closes = Arc::new(NativeResourceCounts::default());
        let mut config =
            PlainbaseConfig::new(content.to_owned(), data.to_owned(), "127.0.0.1".into(), 0);
        config.git.enabled = Some(false);
        let control = ServerRunControl {
            arm: Some(Box::new({
                let latch = Arc::clone(&latch);
                move |armed| {
                    stop.arm(Arc::clone(&armed));
                    latch.get_or_init(|| armed);
                }
            })),
            on_ready: Some(Box::new({
                let marker = marker.clone();
                let bound_port = Arc::clone(&bound_port);
                move |server, bound| {
                    // Publication runs after bind and before the owner waits. Its error goes straight to the owner.
                    publish_bound_port_on_ready(server, &marker)?;
                    let port = bound.port();
                    assert!(port > 0);
                    assert_eq!(fs::read_to_string(&marker)?, format!("port={port}\n"));
                    assert!(!marker.with_file_name(".bound-port.tmp").exists());
                    bound_port.get_or_init(|| port);
                    let latch = latch
                        .get()
                        .ok_or_else(|| io::Error::other("server was not armed"))?;
                    // A normal stop wakes the waiting owner after the marker assertions have run.
                    let _ = latch.request(StopCause::Signal(TerminationSignal::Terminate.number()));
                    Ok(())
                }
            })),
            ..close_control(data, &closes)
        };
        let outcome = run_server(
            &config,
            &NativeOutput,
            &with_fake_watches(ServerOpeners::new()),
            control,
        );

        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        let port = bound_port.get().expect("bound port was observed");
        assert_eq!(fs::read_to_string(&marker)?, format!("port={port}\n"));
        assert_eq!(closes.driver.load(Ordering::Relaxed), 1);
        assert_eq!(closes.search.load(Ordering::Relaxed), 1);
        require_lock_available(data)?;
        Ok(())
    })
}

#[test]
fn an_object_run_defers_construction_while_the_native_data_lock_remains_held()
-> Result<(), CommandFixtureError> {
    with_bounded_fixture_base("plainbase-server-run-native-object", |base, _| {
        let data = base.join("data");
        fs::create_dir(&data)?;
        let content = base.join("unused-content");
        let mirror = data.join("mirror");
        fs::create_dir(&mirror)?;
        write_page(&mirror, "sentinel.md", MIRROR_SENTINEL)?;
        let sentinel = mirror.join("sentinel.md");
        let mirror_before = fs::read(&sentinel)?;
        let config = object_config_from_env(&content, &data, free_port()?)?;
        // The other cases in this test binary only serve local roots.
        let constructions = ObjectContentStore::<S3ObjectClient>::CONSTRUCTIONS;
        let before = constructions.load(Ordering::Relaxed);
        let opens = Arc::new(NativeResourceCounts::default());
        let closes = Arc::new(NativeResourceCounts::default());
        let openers = counting_openers(&opens);
        let held = DataDirLock::try_acquire(&data, Marker::DataDir)?.expect("fixture lock");
        let outcome = run_server(
            &config,
            &NativeOutput,
            &with_fake_watches(openers),
            close_control(&data, &closes),
        );

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        assert_eq!(opens.driver.load(Ordering::Relaxed), 0);
        assert_eq!(closes.driver.load(Ordering::Relaxed), 0);
        assert_eq!(opens.object.load(Ordering::Relaxed), 0);
        assert_eq!(closes.object.load(Ordering::Relaxed), 0);
        assert_eq!(opens.search.load(Ordering::Relaxed), 0);
        assert_eq!(closes.search.load(Ordering::Relaxed), 0);
        assert_eq!(constructions.load(Ordering::Relaxed), before);
        assert!(!data.join("plainbase.db").exists());
        assert_eq!(fs::read(sentinel)?, mirror_before);
        held.release()?;
        require_lock_available(&data)?;
        Ok(())
    })
}

#[derive(Debug, Default)]
struct NativeResourceCounts {
    driver: AtomicUsize,
    object: AtomicUsize,
    search: AtomicUsize,
}

fn counting_openers(counts: &Arc<NativeResourceCounts>) -> ServerOpeners {
    let defaults = ServerOpeners::new();
    ServerOpeners {
        open_driver: Arc::new({
            let counts = Arc::clone(counts);
            move |path| {
                counts.driver.fetch_add(1, Ordering::Relaxed);
                (defaults.open_driver)(path)
            }
        }),
        open_object: Arc::new({
            let counts = Arc::clone(counts);
            move |config, ignore, is_dirty, rows| {
                counts.object.fetch_add(1, Ordering::Relaxed);
                (defaults.open_object)(config, ignore, is_dirty, rows)
            }
        }),
        open_search: Arc::new({
            let counts = Arc::clone(counts);
            move |path| {
                counts.search.fetch_add(1, Ordering::Relaxed);
                (defaults.open_search)(path)
            }
        }),
        open_local: defaults.open_local,
        open_discussion_backend: defaults.open_discussion_backend,
    }
}

fn close_control(data: &Path, counts: &Arc<NativeResourceCounts>) -> ServerRunControl {
    let store_error = |error: io::Error| StoreError::caused_by(error.to_string(), error);
    ServerRunControl {
        close_driver: Box::new({
            let (data, counts) = (data.to_owned(), Arc::clone(counts));
            move |driver| {
                require_lock_held(&data).map_err(store_error)?;
                counts.driver.fetch_add(1, Ordering::Relaxed);
                driver.close()
            }
        }),
        close_object: Box::new({
            let (data, counts) = (data.to_owned(), Arc::clone(counts));
            move |object| {
                require_lock_held(&data)?;
                counts.object.fetch_add(1, Ordering::Relaxed);
                object.close();
                Ok(())
            }
        }),
        close_search: Box::new({
            let (data, counts) = (data.to_owned(), Arc::clone(counts));
            move |search| {
                require_lock_held(&data).map_err(store_error)?;
                counts.search.fetch_add(1, Ordering::Relaxed);
                search.close()
            }
        }),
        ..ServerRunControl::default()
    }
}

#[derive(Debug)]
pub struct NativeOutput;

impl CommandOutput for NativeOutput {
    fn result(&self, _: &str, _: bool) -> Result<(), CommandOutputError> {
        Ok(())
    }

    fn error(&self, _: &str) -> Result<(), CommandOutputError> {
        Ok(())
    }

    fn intent(&self, _: &WriteIntent) -> Result<(), CommandOutputError> {
        Ok(())
    }
}

pub fn config(content: &Path, data: &Path) -> io::Result<PlainbaseConfig> {
    let mut config = PlainbaseConfig::new(
        content.to_owned(),
        data.to_owned(),
        Ipv4Addr::LOCALHOST.to_string(),
        i32::from(free_port()?),
    );
    config.git.enabled = Some(false);
    Ok(config)
}

pub fn object_config_from_env(
    content: &Path,
    data: &Path,
    endpoint_port: u16,
) -> Result<PlainbaseConfig, CommandFixtureError> {
    let env = IndexMap::from([
        ("CONTENT_DIR".into(), content.display().to_string()),
        ("DATA_DIR".into(), data.display().to_string()),
        ("PLAINBASE_STORAGE_BACKEND".into(), "object".into()),
        (
            "PLAINBASE_S3_ENDPOINT".into(),
            format!("https://127.0.0.1:{endpoint_port}"),
        ),
        ("PLAINBASE_S3_BUCKET".into(), "docs".into()),
        ("PLAINBASE_S3_ACCESS_KEY_ID".into(), "key".into()),
        ("PLAINBASE_S3_SECRET_ACCESS_KEY".into(), "secret".into()),
        ("PLAINBASE_GIT_ENABLED".into(), "false".into()),
        ("PLAINBASE_HOST".into(), "127.0.0.1".into()),
        ("PLAINBASE_PORT".into(), free_port()?.to_string()),
    ]);
    Ok(ConfigLoader::from_env(&env, &std::env::current_dir()?)?)
}

pub fn with_fixture(
    block: impl FnOnce(&Path, &Path, Arc<FixtureStop>) -> Result<(), CommandFixtureError>
    + Send
    + 'static,
) -> Result<(), CommandFixtureError> {
    with_bounded_fixture_base("plainbase-server-run-native", move |base, stop| {
        let content = base.join("content");
        let data = base.join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        write_page(&content, "readme.md", README)?;
        block(&content, &data, stop)
    })
}

pub fn with_bounded_fixture_base(
    prefix: &str,
    block: impl FnOnce(&Path, Arc<FixtureStop>) -> Result<(), CommandFixtureError> + Send + 'static,
) -> Result<(), CommandFixtureError> {
    let base = tempfile::Builder::new().prefix(prefix).tempdir()?;
    let path = base.path().to_owned();
    let workers = FixtureWorkers::default();
    let outcome = run_fixture_bounded(
        &workers,
        IN_PROCESS_RUN_DEADLINE,
        "plainbase-native-fixture",
        "native fixture run",
        "worker",
        move |stop| block(&path, stop),
    );
    // A worker that survives the cleanup deadline still owns its fixture files.
    if !workers.await_quiescence(Stage0cParentDeadline::new(Duration::ZERO)?) {
        let _ = base.keep();
    }
    outcome
}

pub fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

pub fn require_lock_held(data: &Path) -> io::Result<()> {
    if let Some(lock) = DataDirLock::try_acquire(data, Marker::DataDir)? {
        lock.release()?;
        return Err(io::Error::other(
            "DATA_DIR lock was released before resource cleanup",
        ));
    }
    Ok(())
}

pub fn require_lock_available(data: &Path) -> io::Result<()> {
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .ok_or_else(|| io::Error::other("DATA_DIR lock was not released"))?
        .release()
}
