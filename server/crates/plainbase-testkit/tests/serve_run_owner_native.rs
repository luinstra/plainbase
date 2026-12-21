//! In-process contracts of the ordinary serve run owner.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::panic;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_cli::cli::{
    CommandOutput, CommandStream, PlainCommandEventSink, StreamCommandOutput,
};
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{RunFailureSource, RunOutcome, exit_code, run_server};
use plainbase_config::{InvocationInputs, PlainbaseConfig};
use plainbase_fs::{DataDirLock, Marker, close_file};
use plainbase_http::{EngineFailureOwner, HttpServer, HttpStartError};
use plainbase_lifecycle::{LifecycleFailure, StopCause, TerminationSignal};

pub mod support;

use support::command::CommandFixtureError;
use support::fake_watch::with_fake_watches;
use support::{LogCapture, captured};

const WAIT: Duration = Duration::from_secs(5);
const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/serve_run_owner_native/readme.md"
));

pub fn assert_drain(server: &HttpServer, data: &Path) -> io::Result<()> {
    assert!(server.admission().is_closed());
    assert_eq!(server.admission().admitted_count(), 0);
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .expect("the server must release the data directory lock after draining")
        .release()?;
    Ok(())
}

pub fn fixture<T>(
    block: impl FnOnce(&Path, &Path, IndexMap<String, String>) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let directory = tempfile::Builder::new()
        .prefix("plainbase-serve-native")
        .tempdir()?;
    let base = directory.path().canonicalize()?;
    let content = base.join("content");
    let data = base.join("data");
    fs::create_dir(&content)?;
    fs::create_dir(&data)?;
    let mut readme = File::create(content.join("readme.md"))?;
    readme
        .write_all(README.as_bytes())
        .and(close_file(readme))?;
    let environment = IndexMap::from([
        (
            "CONTENT_DIR".into(),
            content.to_str().ok_or("invalid CONTENT_DIR")?.into(),
        ),
        (
            "DATA_DIR".into(),
            data.to_str().ok_or("invalid DATA_DIR")?.into(),
        ),
        ("PLAINBASE_HOST".into(), "127.0.0.1".into()),
        ("PLAINBASE_PORT".into(), "0".into()),
        ("PLAINBASE_AUTH_MODE".into(), "off".into()),
        ("PLAINBASE_GIT_ENABLED".into(), "false".into()),
        ("PLAINBASE_STORAGE_BACKEND".into(), "local".into()),
    ]);
    block(&content, &data, environment)
}

#[test]
fn ordinary_installed_hook_before_default_start_refuses_resurrection_after_complete_cleanup()
-> Result<(), CommandFixtureError> {
    fixture(|_, data, env| {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = occupied.local_addr()?;
        let mut config = InvocationInputs::capture_for(env)?.load()?;
        config.port = i32::from(address.port());
        let output = StreamCommandOutput::new(
            CommandStream::new(io::sink()),
            CommandStream::new(io::sink()),
            PlainCommandEventSink::new(CommandStream::new(io::sink())),
        );
        let logs = LogCapture::new(tracing::Level::INFO, None);
        let dispatch = tracing::Dispatch::new(logs.clone());
        let closes = Arc::new(Mutex::new(Vec::new()));
        let record = |name| {
            let closes = Arc::clone(&closes);
            move || closes.lock().expect("close receipts").push(name)
        };
        let http = record("http");
        let watcher = record("watcher");
        let driver = record("driver");
        let search = record("search");
        let stop = ServerRunControl::default();
        let data_at_rebuild = data.to_owned();
        let control = ServerRunControl {
            initial_rebuild: Box::new(move |builder| {
                assert_lock_held(&data_at_rebuild)?;
                builder.rebuild()?;
                Ok(())
            }),
            arm: Some(Box::new(|latch| {
                // Record the stop at arm time so the running owner sees it before default start.
                let _ = latch.request(StopCause::Signal(rustix::process::Signal::TERM.as_raw()));
            })),
            start_server: Box::new(|_, _| panic!("an armed stop must skip start")),
            close_http: Box::new(move |server| {
                http();
                (stop.close_http)(server)
            }),
            close_watcher: Box::new(move |handle| {
                watcher();
                (stop.close_watcher)(handle)
            }),
            close_driver: Box::new(move |database| {
                driver();
                (stop.close_driver)(database)
            }),
            close_search: Box::new(move |database| {
                search();
                (stop.close_search)(database)
            }),
            ..ServerRunControl::default()
        };
        let observed = Arc::default();
        let outcome = tracing::dispatcher::with_default(&dispatch, || {
            run_with_observed_http(&config, &output, control, &observed)
        });
        assert!(outcome.report.is_clean(), "{:?}", outcome.report.failures());
        let messages = captured(&logs);
        assert!(
            !messages
                .iter()
                .any(|(message, _)| message.starts_with("Application started in "))
        );
        assert!(
            !messages
                .iter()
                .any(|(message, _)| message.starts_with("Responding at "))
        );
        let mut names = closes.lock().expect("close receipts").clone();
        names.sort_unstable();
        assert_eq!(names, ["driver", "http", "search", "watcher"]);
        let server = observed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or("the ordinary HTTP server was never acquired")?;
        assert_drain(&server, data)?;
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let refusal = server
            .start(
                runtime.handle(),
                address,
                &config.host,
                EngineFailureOwner::Join,
            )
            .expect_err("a stopped engine must refuse start");
        assert!(matches!(refusal, HttpStartError::Stopping));
        assert_eq!(refusal.to_string(), "HTTP server is stopping or stopped");
        assert!(refusal.source().is_none());
        Ok(())
    })
}

#[test]
fn boot_and_bind_failures_release_acquired_resources_and_do_not_reach_the_next_engine()
-> Result<(), CommandFixtureError> {
    fixture(|_, data, env| {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = occupied.local_addr()?.port();
        let output = StreamCommandOutput::new(
            CommandStream::new(io::sink()),
            CommandStream::new(io::sink()),
            PlainCommandEventSink::new(CommandStream::new(io::sink())),
        );
        for fail_bind in [false, true] {
            let mut config = InvocationInputs::capture_for(env.clone())?.load()?;
            if fail_bind {
                config.port = i32::from(port);
            }
            let control = ServerRunControl {
                initial_rebuild: Box::new(move |builder| {
                    if !fail_bind {
                        return Err(io::Error::other("injected boot failure").into());
                    }
                    builder.rebuild()?;
                    Ok(())
                }),
                // Without a stop request a successful start would wait forever.
                on_ready: Some(Box::new(
                    |_, _| Err("startup unexpectedly succeeded".into()),
                )),
                ..ServerRunControl::default()
            };
            let outcome = run_server(
                &config,
                &output,
                &with_fake_watches(ServerOpeners::default()),
                control,
            );
            let primary = match &outcome.primary {
                Some((RunFailureSource::Boot, LifecycleFailure::Error(error))) => error,
                _ => panic!("missing startup owner failure: {outcome:?}"),
            };
            if fail_bind {
                assert!(
                    matches!(
                        primary.downcast_ref::<HttpStartError>(),
                        Some(HttpStartError::Bind(error))
                            if error.kind() == io::ErrorKind::AddrInUse
                    ),
                    "{primary:?}"
                );
            } else {
                assert_eq!(primary.to_string(), "injected boot failure");
            }
            assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
            probe_released_lock(data)?;
        }
        // An unowned startup failure must never reach the next engine in this process.
        let config = InvocationInputs::capture_for(env)?.load()?;
        let latch = Arc::new(OnceLock::new());
        let armed = Arc::clone(&latch);
        let stop_at_ready = Arc::clone(&latch);
        let control = ServerRunControl {
            arm: Some(Box::new(move |latch| {
                let _ = armed.set(latch);
            })),
            on_ready: Some(Box::new(move |_, _| {
                stop_at_ready
                    .get()
                    .ok_or("ready before arm")?
                    .request(StopCause::Signal(TerminationSignal::Terminate.number()));
                Ok(())
            })),
            ..ServerRunControl::default()
        };
        let outcome = run_server(
            &config,
            &output,
            &with_fake_watches(ServerOpeners::default()),
            control,
        );
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        assert!(latch.get().is_some_and(|latch| latch.is_requested()));
        Ok(())
    })
}

#[test]
fn engine_task_panic_after_ready_closes_http_before_releasing_the_lock()
-> Result<(), CommandFixtureError> {
    const SENTINEL: &str = "application task panicked";
    fixture(|_, data, env| {
        let config = InvocationInputs::capture_for(env)?.load()?;
        let output = StreamCommandOutput::new(
            CommandStream::new(io::sink()),
            CommandStream::new(io::sink()),
            PlainCommandEventSink::new(CommandStream::new(io::sink())),
        );
        let latch = Arc::new(OnceLock::new());
        let armed = Arc::clone(&latch);
        let closed = Arc::new(OnceLock::new());
        let receipt = Arc::clone(&closed);
        let data_at_stop = data.to_owned();
        let stop = ServerRunControl::default();
        let control = ServerRunControl {
            arm: Some(Box::new(move |latch| armed.set(latch).unwrap())),
            on_ready: Some(Box::new(move |server, _| {
                let recorded =
                    server.launch_application_child(|_| async { panic::panic_any(SENTINEL) })?;
                tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()?
                    .block_on(async { tokio::time::timeout(WAIT, recorded).await })??;
                let latch = latch.get().ok_or("ready before arm")?;
                assert!(!latch.is_requested());
                latch.request(StopCause::Signal(TerminationSignal::Terminate.number()));
                Ok(())
            })),
            close_http: Box::new(move |server| {
                let stopped = (stop.close_http)(server);
                let lock = DataDirLock::try_acquire(&data_at_stop, Marker::DataDir);
                receipt
                    .set((
                        server.admission().admitted_count(),
                        lock.map(|lock| lock.is_none()),
                    ))
                    .unwrap();
                stopped
            }),
            ..ServerRunControl::default()
        };
        let outcome = run_server(
            &config,
            &output,
            &with_fake_watches(ServerOpeners::default()),
            control,
        );
        assert!(matches!(closed.get(), Some((0, Ok(true)))), "{closed:?}");
        let Some((RunFailureSource::Engine, LifecycleFailure::Panic(payload))) = &outcome.primary
        else {
            panic!("expected the engine task panic, got {outcome:?}");
        };
        assert_eq!(payload.downcast_ref::<&str>(), Some(&SENTINEL));
        probe_released_lock(data)?;
        Ok(())
    })
}

fn assert_lock_held(data: &Path) -> io::Result<()> {
    assert!(DataDirLock::try_acquire(data, Marker::DataDir)?.is_none());
    Ok(())
}

fn probe_released_lock(data: &Path) -> io::Result<()> {
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .expect("the owner must release the data directory lock")
        .release()
}

fn run_with_observed_http(
    config: &PlainbaseConfig,
    output: &dyn CommandOutput,
    control: ServerRunControl,
    observed: &Arc<Mutex<Option<Arc<HttpServer>>>>,
) -> RunOutcome {
    let observed = Arc::clone(observed);
    let create = control.create_http_server;
    let control = ServerRunControl {
        create_http_server: Box::new(move |config, state, frontend, sink, latch, http| {
            let server = create(config, state, frontend, sink, latch, http)?;
            *observed.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&server));
            Ok(server)
        }),
        ..control
    };
    run_server(
        config,
        output,
        &with_fake_watches(ServerOpeners::default()),
        control,
    )
}
