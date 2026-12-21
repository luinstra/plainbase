//! The serving owner finishes cleanup before returning the original readiness callback error.

use std::fs;
use std::panic;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::Duration;

use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::run_server;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_http::HttpFailure;
use plainbase_lifecycle::{CleanupDomain, StopCause, StopLatch};

use support::child::{OwnershipOutput, with_fixture_scope};
use support::command::{CommandFixtureError, Stage0cParentDeadline};
use support::fake_watch::with_fake_watches;

pub mod support;

pub const SHUTDOWN_RACES: [bool; 2] = [false, true];
const WAIT: Duration = Duration::from_secs(10);
const OWNER_JOIN: Duration = Duration::from_secs(15);
const PRIMARY: &str = "companion construction sentinel";
const CLEANUP: &str = "companion cleanup sentinel";

#[test]
fn waiting_serve_delivers_original_companion_error_only_after_held_cleanup_and_owner_joins_shutdown()
-> Result<(), CommandFixtureError> {
    for shutdown_race in SHUTDOWN_RACES {
        run_ownership_case(shutdown_race)?;
    }
    Ok(())
}

fn run_ownership_case(shutdown_race: bool) -> Result<(), CommandFixtureError> {
    let directory = tempfile::Builder::new()
        .prefix("pb-companion-owner")
        .tempdir()?;
    with_fixture_scope(directory, |base, workers| {
        let content = base.join("content");
        let data = base.join("state");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        let mut config = PlainbaseConfig::new(content, data, "127.0.0.1".to_owned(), 0);
        config.auth.mode = AuthMode::Off;
        config.git.enabled = Some(false);

        let (ready, entered) = mpsc::channel();
        let (fail, failing) = mpsc::channel();
        let (cleanup, cleaning) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let failing = Mutex::new(failing);
        let released = Mutex::new(released);
        let latch = Arc::new(OnceLock::<Arc<StopLatch>>::new());
        let armed = Arc::clone(&latch);
        let driver_closes = Arc::new(AtomicUsize::new(0));
        let driver = Arc::clone(&driver_closes);
        let http_closes = Arc::new(AtomicUsize::new(0));
        let http = Arc::clone(&http_closes);

        let owner = workers.start("companion-invocation-owner", move || {
            run_server(
                &config,
                &OwnershipOutput::default(),
                &with_fake_watches(ServerOpeners::default()),
                ServerRunControl {
                    arm: Some(Box::new(move |stop| {
                        let _ = armed.set(stop);
                    })),
                    on_ready: Some(Box::new(move |server, bound| {
                        ready.send((bound.port(), Arc::clone(server.admission())))?;
                        failing
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .recv_timeout(WAIT)?;
                        Err(PRIMARY.into())
                    })),
                    close_http: Box::new(move |server| {
                        http.fetch_add(1, Ordering::SeqCst);
                        let held = (|| -> Result<(), CommandFixtureError> {
                            cleanup.send(())?;
                            released
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .recv_timeout(WAIT)?;
                            Ok(())
                        })();
                        let mut stopped = server.stop_retaining(&mut || {});
                        stopped.stop_failures.push(HttpFailure::Error(match held {
                            Ok(()) => CLEANUP.into(),
                            Err(error) => error,
                        }));
                        stopped
                    }),
                    close_driver: Box::new(move |db| {
                        driver.fetch_add(1, Ordering::SeqCst);
                        db.close()
                    }),
                    ..ServerRunControl::default()
                },
            )
        })?;

        let observations = (|| -> Result<(), CommandFixtureError> {
            // Dropping either sender releases the owner's bounded wait if an observation fails.
            let (fail, release) = (fail, release);
            let (port, admission) = entered.recv_timeout(WAIT)?;
            assert!(port > 0, "shutdown={shutdown_race}");
            assert!(!owner.is_finished(), "shutdown={shutdown_race}");
            fail.send(())?;
            cleaning.recv_timeout(WAIT)?;
            assert!(!admission.is_accepting(), "shutdown={shutdown_race}");
            if shutdown_race {
                let latch = latch.get().ok_or("stop latch was not armed")?;
                let _ = latch.request(StopCause::Signal(15));
            }
            assert!(!owner.is_finished(), "shutdown={shutdown_race}");
            assert_eq!(
                driver_closes.load(Ordering::SeqCst),
                0,
                "shutdown={shutdown_race}"
            );
            release.send(())?;
            Ok(())
        })();

        // The latch request returns immediately. Only the owner can prove the graph has finished closing.
        assert!(Stage0cParentDeadline::new(OWNER_JOIN)?.join(&owner, OWNER_JOIN));
        let outcome = owner
            .join()
            .unwrap_or_else(|payload| panic::resume_unwind(payload));
        if let Err(error) = observations {
            return match outcome.primary {
                Some((_, failure)) => Err(format!("{error}: {}", failure.render()).into()),
                None => Err(error),
            };
        }
        let (_, delivered) = outcome
            .primary
            .expect("the startup failure reaches the owner");
        assert_eq!(delivered.render(), PRIMARY, "shutdown={shutdown_race}");
        let failures = outcome.report.failures();
        assert_eq!(
            failures.first(),
            Some(&(CleanupDomain::Construction, PRIMARY.to_owned())),
            "shutdown={shutdown_race}: {failures:?}"
        );
        assert!(
            failures
                .iter()
                .skip(1)
                .any(|(domain, message)| *domain == CleanupDomain::Resource && message == CLEANUP),
            "shutdown={shutdown_race}: {failures:?}"
        );
        assert_eq!(
            driver_closes.load(Ordering::SeqCst),
            1,
            "shutdown={shutdown_race}"
        );
        assert_eq!(
            http_closes.load(Ordering::SeqCst),
            1,
            "shutdown={shutdown_race}"
        );
        Ok(())
    })
}
