//! Exercises acquisition and partial-startup ownership in the production serving composition.

use std::error::Error;
use std::fs::{self, File};
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{RunFailureSource, RunOutcome, ServingGitBundleDr, exit_code, run_server};
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin};
use plainbase_domain::compat;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
use plainbase_domain::service::{RebuildScheduler, RootStoreError};
use plainbase_fs::{DataDirLock, LocalContentStore, Marker, close_file};
use plainbase_git::{GitExecutor, Restored};
use plainbase_http::HttpFailure;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_lifecycle::{CleanupDomain, LifecycleFailure, StopLatch};
use plainbase_store::app_db::AppDb;
use plainbase_testkit::write_page;

use git_oracle::GitOracle;
use support::child::{
    DEFAULT_OBJECT_ENDPOINT, OnceCloser, OwnedResourceCapture, OwnershipFixtureOptions,
    OwnershipFixtureRecord, OwnershipOutput, RecordingAlarm, object_config_for_ownership,
    with_empty_list_endpoint, with_ownership_fixture,
};
use support::command::{
    CommandFixtureError, FixtureFailure, IdentitySafeFailureAccumulator, Stage0cParentDeadline,
};
use support::fake_watch::with_fake_watches;

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
pub mod support;

const PRUNE_FAILURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_ownership/session-prune-failure.sql"
));
const MIRROR_SEED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_ownership/mirror-seed.md"
));
const EXTRA_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_ownership/extra.md"
));

#[test]
fn opener_refusal_preserves_the_original_exception_and_distinct_cleanup_error_after_lock_release()
-> Result<(), CommandFixtureError> {
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let outcome = run_bounded(
                fixture,
                local_config_for_ownership(content, data, 0),
                ServerOpeners {
                    open_search: Arc::new(|_| Err(StoreError::new("search opener"))),
                    ..ServerOpeners::default()
                },
                ServerRunControl {
                    close_driver: Box::new(|driver| {
                        driver.close()?;
                        panic!("driver cleanup");
                    }),
                    ..ServerRunControl::default()
                },
            )?;

            let actual = boot_error(&outcome)?;
            assert_eq!(all_messages(actual).collect::<Vec<_>>(), ["search opener"]);
            assert_eq!(
                outcome.report.failures(),
                [
                    (CleanupDomain::Construction, "search opener".to_owned()),
                    (CleanupDomain::Resource, "driver cleanup".to_owned()),
                ]
            );
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn post_return_app_sql_failure_closes_the_acquired_driver_and_releases_the_lock()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "post-return session prune failure";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let config = local_config_for_ownership(content, data, 0);
            let capture = Arc::new(OwnedResourceCapture::default());
            let driver_lock = Arc::new(OnceLock::new());
            let driver_closed = Arc::new(AtomicBool::new(false));
            let driver_close_calls = Arc::new(AtomicUsize::new(0));
            let mut openers = capture.openers(fixture);
            let open_driver = openers.open_driver;
            openers.open_driver = Arc::new(move |path| {
                let driver = open_driver(path)?;
                install_session_prune_failure(&driver)?;
                Ok(driver)
            });
            let control = ServerRunControl {
                close_driver: Box::new({
                    let capture = Arc::clone(&capture);
                    let data = data.to_owned();
                    let driver_lock = Arc::clone(&driver_lock);
                    let driver_closed = Arc::clone(&driver_closed);
                    let driver_close_calls = Arc::clone(&driver_close_calls);
                    move |driver| {
                        driver_close_calls.fetch_add(1, Ordering::SeqCst);
                        observe_lock(&driver_lock, &data);
                        capture.close_driver(driver)?;
                        // The boot owner closes the pool while this borrowed driver is still alive.
                        let closed = driver
                            .autocommit::<_, StoreError>(|_| Ok(()))
                            .is_err_and(|error| error.to_string() == "Connection is closed");
                        driver_closed.store(closed, Ordering::SeqCst);
                        Ok(())
                    }
                }),
                ..ServerRunControl::default()
            };
            let outcome = run_bounded(fixture, config, openers, control)?;

            assert!(
                all_causes(boot_error(&outcome)?).any(|cause| {
                    matches!(cause.downcast_ref::<rusqlite::Error>(),
                Some(rusqlite::Error::SqliteFailure(_, Some(message))) if message == FAILURE)
                }),
                "{outcome:?}"
            );
            assert!(capture.driver_opened.load(Ordering::SeqCst));
            assert!(driver_closed.load(Ordering::SeqCst));
            assert!(capture.driver_close_completed());
            assert_eq!(driver_close_calls.load(Ordering::SeqCst), 1);
            assert_eq!(driver_lock.get(), Some(&true));
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn route_context_assembly_failure_closes_the_actual_acquired_search_db()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "route context assembly failure";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let search_lock = Arc::new(OnceLock::new());
            let search_closes = Arc::new(AtomicUsize::new(0));
            let route_context_seen = Arc::new(AtomicUsize::new(0));
            let runtime_context_seen = Arc::new(AtomicUsize::new(0));
            let control = ServerRunControl {
                build_route_parts: Box::new({
                    let route_context_seen = Arc::clone(&route_context_seen);
                    move |_| {
                        route_context_seen.fetch_add(1, Ordering::SeqCst);
                        Err(FAILURE.into())
                    }
                }),
                on_runtime_context: Box::new({
                    let runtime_context_seen = Arc::clone(&runtime_context_seen);
                    move |_| {
                        runtime_context_seen.fetch_add(1, Ordering::SeqCst);
                    }
                }),
                close_search: Box::new({
                    let capture = Arc::clone(&capture);
                    let search_lock = Arc::clone(&search_lock);
                    let search_closes = Arc::clone(&search_closes);
                    let data = data.to_owned();
                    move |search| {
                        observe_lock(&search_lock, &data);
                        search_closes.fetch_add(1, Ordering::SeqCst);
                        capture.close_search(search)
                    }
                }),
                close_driver: Box::new({
                    let capture = Arc::clone(&capture);
                    move |driver| capture.close_driver(driver)
                }),
                ..ServerRunControl::default()
            };
            let outcome = run_bounded(
                fixture,
                local_config_for_ownership(content, data, 0),
                capture.openers(fixture),
                control,
            )?;

            assert!(
                all_messages(boot_error(&outcome)?).any(|message| message == FAILURE),
                "{outcome:?}"
            );
            assert!(capture.search_opened.load(Ordering::SeqCst));
            assert_eq!(search_closes.load(Ordering::SeqCst), 1);
            assert_eq!(search_lock.get(), Some(&true));
            require_search_close(&capture);
            assert_eq!(route_context_seen.load(Ordering::SeqCst), 1);
            assert_eq!(runtime_context_seen.load(Ordering::SeqCst), 0);
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn a_later_watcher_registration_failure_drains_the_earlier_watcher_and_transferred_alarm()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "watcher N registration failed";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let extra = fixture.base.join("extra-root");
            fs::create_dir(&extra)?;
            write_page(&extra, "extra.md", EXTRA_PAGE)?;
            let extra_name = RootName::require("extra")?;
            let mut config = local_config_for_ownership(content, data, 0);
            config.roots = Arc::new(RootsConfig::of(
                vec![
                    Root::new(
                        RootName::PRIMARY,
                        RootBackend::Local {
                            path: content.to_owned(),
                        },
                        true,
                        HistoryMode::Off,
                    ),
                    Root::new(
                        extra_name.clone(),
                        RootBackend::Local { path: extra },
                        true,
                        HistoryMode::Off,
                    ),
                ],
                RootsOrigin::Explicit,
                true,
                Default::default(),
            )?);
            let capture = Arc::new(OwnedResourceCapture::default());
            let registrations = Arc::new(Mutex::new(Vec::new()));
            let acquired = Arc::new(AtomicUsize::new(0));
            let events = Arc::new(Mutex::new(Vec::new()));
            let watcher = Arc::new(WatcherOwnership::default());
            let watcher_at_close = Arc::new(OnceLock::new());
            let watcher_at_scheduler = Arc::new(OnceLock::new());
            let scheduler_lock = Arc::new(OnceLock::new());
            let alarm = Arc::new(RecordingAlarm::new(
                ExecutorAlarm::new()?,
                Some(Arc::clone(&events)),
                {
                    let watcher = Arc::clone(&watcher);
                    let watcher_at_scheduler = Arc::clone(&watcher_at_scheduler);
                    let scheduler_lock = Arc::clone(&scheduler_lock);
                    let data = data.to_owned();
                    move || {
                        observe_lock(&scheduler_lock, &data);
                        let _ = watcher_at_scheduler.set(watcher.completed());
                    }
                },
            ));
            let control = ServerRunControl {
                on_watcher_registration: Box::new({
                    let registrations = Arc::clone(&registrations);
                    let extra_name = extra_name.clone();
                    move |root| {
                        registrations.lock().unwrap().push(root.clone());
                        // This observation is infallible in production. The boot boundary retains the injected failure.
                        if root == &extra_name {
                            panic!("{FAILURE}");
                        }
                    }
                }),
                on_watcher_acquired: Box::new({
                    let acquired = Arc::clone(&acquired);
                    let fixture = Arc::clone(fixture);
                    let watcher = Arc::clone(&watcher);
                    move |root, _| {
                        acquired.fetch_add(1, Ordering::SeqCst);
                        watcher.acquired(root, &fixture);
                    }
                }),
                create_scheduler: Box::new({
                    let alarm = Arc::clone(&alarm);
                    let fixture = Arc::clone(fixture);
                    move |builder| {
                        let rescue = Arc::clone(&alarm);
                        let completed = Arc::clone(&alarm);
                        fixture.track(
                            "scheduler",
                            move || {
                                plainbase_domain::service::Alarm::close(rescue.as_ref())
                                    .map_err(Arc::from)
                            },
                            move || completed.is_closed_for_test(),
                        );
                        Ok(RebuildScheduler::new(
                            move || builder.rebuild().map(|_| ()).map_err(Into::into),
                            Arc::<RecordingAlarm>::clone(&alarm),
                        ))
                    }
                }),
                close_watcher: Box::new({
                    let watcher_at_close = Arc::clone(&watcher_at_close);
                    let ownership = Arc::clone(&watcher);
                    let events = Arc::clone(&events);
                    move |watcher| {
                        let closed = ownership.close.invoke(|| watcher.close().map_err(Arc::new));
                        let _ = watcher_at_close.set(ownership.completed());
                        closed?;
                        events.lock().unwrap().push("watcher".to_owned());
                        Ok(())
                    }
                }),
                close_search: Box::new({
                    let capture = Arc::clone(&capture);
                    let events = Arc::clone(&events);
                    move |search| {
                        events.lock().unwrap().push("search".to_owned());
                        capture.close_search(search)
                    }
                }),
                close_driver: Box::new({
                    let capture = Arc::clone(&capture);
                    let events = Arc::clone(&events);
                    move |driver| {
                        events.lock().unwrap().push("driver".to_owned());
                        capture.close_driver(driver)
                    }
                }),
                ..ServerRunControl::default()
            };
            let openers = watcher.openers(capture.openers(fixture));
            let outcome = run_bounded(fixture, config, openers, control)?;

            let failure = boot_failure(&outcome)?;
            assert!(
                matches!(failure, LifecycleFailure::Panic(_)) && failure.render().contains(FAILURE),
                "{failure:?}"
            );
            assert_eq!(
                *registrations.lock().unwrap(),
                [RootName::PRIMARY, extra_name]
            );
            assert_eq!(acquired.load(Ordering::SeqCst), 1);
            assert_eq!(watcher.close.invocation_count.load(Ordering::SeqCst), 1);
            assert_eq!(watcher.close.returned_count.load(Ordering::SeqCst), 1);
            assert!(watcher.completed());
            assert_eq!(watcher_at_close.get(), Some(&true));
            assert_eq!(watcher_at_scheduler.get(), Some(&true));
            assert_eq!(alarm.close_count.load(Ordering::SeqCst), 1);
            assert_eq!(alarm.close_returned.load(Ordering::SeqCst), 1);
            assert!(alarm.is_closed_for_test());
            assert!(capture.search_opened.load(Ordering::SeqCst));
            require_search_close(&capture);
            require_driver_close(&capture);
            assert_eq!(scheduler_lock.get(), Some(&true));
            assert_eq!(
                *events.lock().unwrap(),
                ["watcher", "scheduler", "search", "driver"]
            );
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn first_rebuild_failure_owns_the_real_unstarted_http_handle_and_never_starts_it()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "initial rebuild failure";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let http = Arc::new(HttpOwnership::default());
            let control = ServerRunControl {
                initial_rebuild: Box::new(|builder| {
                    builder.rebuild()?;
                    Err(FAILURE.into())
                }),
                ..http.control(fixture, data, &capture, None)
            };
            let outcome = run_bounded(
                fixture,
                local_config_for_ownership(content, data, 0),
                capture.openers(fixture),
                control,
            )?;

            assert_eq!(
                all_messages(boot_error(&outcome)?).collect::<Vec<_>>(),
                [FAILURE]
            );
            assert!(http.acquired.load(Ordering::SeqCst));
            http.require_closed();
            require_search_close(&capture);
            require_driver_close(&capture);
            assert_eq!(http.starts.load(Ordering::SeqCst), 0);
            assert!(http.armed.get().is_none());
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn hook_installation_failure_removes_the_real_hook_before_owned_cleanup_returns()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "hook installation failure";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let http = Arc::new(HttpOwnership::default());
            let control = http.control(fixture, data, &capture, Some(FAILURE));
            let outcome = run_bounded(
                fixture,
                local_config_for_ownership(content, data, 0),
                capture.openers(fixture),
                control,
            )?;

            let failure = boot_failure(&outcome)?;
            assert!(matches!(failure, LifecycleFailure::Panic(_)), "{failure:?}");
            assert_eq!(failure.render(), FAILURE);
            assert!(http.armed.get().is_none());
            http.require_closed();
            require_search_close(&capture);
            require_driver_close(&capture);
            assert_eq!(http.search_lock.get(), Some(&true));
            assert_eq!(http.driver_lock.get(), Some(&true));
            assert_eq!(http.starts.load(Ordering::SeqCst), 0);
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn actual_start_failure_preserves_the_sentinel_after_http_and_hook_acquisition()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "actual start failure";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let http = Arc::new(HttpOwnership::default());
            let control = ServerRunControl {
                start_server: Box::new(|_, _| Err(io::Error::other(FAILURE).into())),
                ..http.control(fixture, data, &capture, None)
            };
            let outcome = run_bounded(
                fixture,
                local_config_for_ownership(content, data, 0),
                capture.openers(fixture),
                control,
            )?;

            assert_eq!(
                all_messages(boot_error(&outcome)?).collect::<Vec<_>>(),
                [FAILURE]
            );
            assert!(http.acquired.load(Ordering::SeqCst));
            assert!(http.armed.get().is_some());
            http.require_closed();
            require_search_close(&capture);
            require_driver_close(&capture);
            assert!(http.driver_closed.load(Ordering::SeqCst));
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn occupied_loopback_bind_closes_the_already_constructed_http_server()
-> Result<(), CommandFixtureError> {
    let port = next_ownership_port()?;
    let occupied = Arc::new(Mutex::new(None));
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let http = Arc::new(HttpOwnership::default());
            let mut control = http.control(fixture, data, &capture, None);
            let observe_http = control.on_http_acquired;
            control.on_http_acquired = Box::new({
                let fixture = Arc::clone(fixture);
                let occupied = Arc::clone(&occupied);
                move |server| {
                    observe_http(server);
                    let rescue = Arc::clone(&occupied);
                    let tracked = Arc::clone(&occupied);
                    fixture.track(
                        "occupied port",
                        move || {
                            drop(rescue.lock().unwrap().take());
                            Ok(())
                        },
                        move || tracked.lock().unwrap().is_none(),
                    );
                    *occupied.lock().unwrap() =
                        Some(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(Arc::new));
                }
            });
            control.start_server = Box::new({
                let http = Arc::clone(&http);
                let occupied = Arc::clone(&occupied);
                move |server, start| {
                    if let Some(Err(error)) = occupied.lock().unwrap().as_ref() {
                        return Err(Arc::clone(error).into());
                    }
                    assert!(server.admission().is_accepting());
                    http.starts.fetch_add(1, Ordering::SeqCst);
                    start()
                }
            });
            let outcome = run_bounded(
                fixture,
                local_config_for_ownership(content, data, port),
                capture.openers(fixture),
                control,
            )?;

            assert!(all_messages(boot_error(&outcome)?).any(|message| {
                let message = compat::lowercase(&message);
                message.contains("bind") || message.contains("address")
            }));
            assert!(matches!(*occupied.lock().unwrap(), Some(Ok(_))));
            assert_eq!(http.starts.load(Ordering::SeqCst), 1);
            assert!(http.acquired.load(Ordering::SeqCst));
            http.require_closed();
            require_search_close(&capture);
            require_driver_close(&capture);
            assert!(http.driver_closed.load(Ordering::SeqCst));
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )?;
    assert!(occupied.lock().unwrap().is_none());
    Ok(())
}

#[test]
fn actual_dr_acquisition_and_arm_precede_closed_endpoint_restore_refusal_and_ordered_close()
-> Result<(), CommandFixtureError> {
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let dr = Arc::new(DrOwnership::default());
            let armed = Arc::new(AtomicUsize::new(0));
            let control = ServerRunControl {
                after_dr_arm: Box::new({
                    let armed = Arc::clone(&armed);
                    move |_| {
                        armed.fetch_add(1, Ordering::SeqCst);
                    }
                }),
                ..dr.control(fixture, data, &capture)
            };
            let (outcome, errors) = run_object_bounded(fixture, content, data, &capture, control)?;

            require_object_refusal(&outcome, &errors, "object storage endpoint is unreachable");
            assert_eq!(dr.acquired.load(Ordering::SeqCst), 1);
            assert_eq!(armed.load(Ordering::SeqCst), 1);
            dr.require_closed(&capture);
            assert_eq!(dr.object_closes.load(Ordering::SeqCst), 1);
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn an_acquired_dr_remains_owned_when_the_real_arm_operation_refuses()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "DR arm operation failed";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let dr = Arc::new(DrOwnership::default());
            let entered = Arc::new(AtomicBool::new(false));
            let control = ServerRunControl {
                arm_object_history: Box::new({
                    let entered = Arc::clone(&entered);
                    move |_, _| {
                        entered.store(true, Ordering::SeqCst);
                        Err(io::Error::other(FAILURE).into())
                    }
                }),
                ..dr.control(fixture, data, &capture)
            };
            let (outcome, errors) = run_object_bounded(fixture, content, data, &capture, control)?;

            require_object_refusal(&outcome, &errors, FAILURE);
            assert!(entered.load(Ordering::SeqCst));
            dr.require_closed(&capture);
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn an_acquired_dr_remains_owned_when_actual_hydrate_fails_after_a_typed_restore_result()
-> Result<(), CommandFixtureError> {
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            seed_complete_mirror(data, false)?;
            let capture = Arc::new(OwnedResourceCapture::default());
            let dr = Arc::new(DrOwnership::default());
            let restore_entered = Arc::new(AtomicBool::new(false));
            let restored = Arc::new(OnceLock::new());
            let hydrate_strict = Arc::new(OnceLock::new());
            let control = ServerRunControl {
                restore_bundle: Box::new({
                    let restore_entered = Arc::clone(&restore_entered);
                    let restored = Arc::clone(&restored);
                    move |dr| {
                        restore_entered.store(true, Ordering::SeqCst);
                        let result = dr.restore()?;
                        let _ = restored.set(result.clone());
                        Ok(result)
                    }
                }),
                hydrate_object: Box::new({
                    let hydrate_strict = Arc::clone(&hydrate_strict);
                    let hydrate = ServerRunControl::default().hydrate_object;
                    move |content, strict| {
                        let _ = hydrate_strict.set(strict);
                        hydrate(content, strict)
                    }
                }),
                ..dr.control(fixture, data, &capture)
            };
            let (outcome, errors) = run_object_bounded(fixture, content, data, &capture, control)?;

            require_object_refusal(&outcome, &errors, "object storage endpoint is unreachable");
            assert!(restore_entered.load(Ordering::SeqCst));
            assert_eq!(restored.get(), Some(&Restored::NOT_RESTORED));
            assert_eq!(hydrate_strict.get(), Some(&false));
            dr.require_closed(&capture);
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn an_acquired_dr_remains_owned_when_the_reconcile_boundary_refuses_after_typed_restore_and_hydrate()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "DR reconcile operation failed";
    let endpoint_requests = Arc::new(AtomicUsize::new(0));
    with_empty_list_endpoint(
        {
            let endpoint_requests = Arc::clone(&endpoint_requests);
            move || {
                endpoint_requests.fetch_add(1, Ordering::SeqCst);
            }
        },
        |endpoint| {
            with_ownership_fixture(
                OwnershipFixtureOptions::default(),
                |fixture, content, data| {
                    seed_complete_mirror(data, true)?;
                    let expected_tip = GitOracle::open(&data.join("mirror"))
                        .resolve("HEAD")
                        .ok_or_else(|| io::Error::other("seeded mirror has no HEAD"))?;
                    let config = object_config_for_ownership(content, data, endpoint, true)?;
                    let capture = Arc::new(OwnedResourceCapture::default());
                    let dr = Arc::new(DrOwnership::default());
                    let restore_entered = Arc::new(AtomicBool::new(false));
                    let restored = Arc::new(OnceLock::new());
                    let hydrate_strict = Arc::new(OnceLock::new());
                    let reconcile_entered = Arc::new(AtomicBool::new(false));
                    let control = ServerRunControl {
                        restore_bundle: Box::new({
                            let restore_entered = Arc::clone(&restore_entered);
                            let restored = Arc::clone(&restored);
                            move |dr| {
                                restore_entered.store(true, Ordering::SeqCst);
                                let result = dr.restore()?;
                                let _ = restored.set(result.clone());
                                Ok(result)
                            }
                        }),
                        hydrate_object: Box::new({
                            let hydrate_strict = Arc::clone(&hydrate_strict);
                            let hydrate = ServerRunControl::default().hydrate_object;
                            move |content, strict| {
                                let _ = hydrate_strict.set(strict);
                                hydrate(content, strict)
                            }
                        }),
                        reconcile_bundle: Box::new({
                            let reconcile_entered = Arc::clone(&reconcile_entered);
                            move |_, _| {
                                reconcile_entered.store(true, Ordering::SeqCst);
                                Err(io::Error::other(FAILURE).into())
                            }
                        }),
                        ..dr.control(fixture, data, &capture)
                    };
                    let openers = capture.openers(fixture);
                    let (outcome, errors) = fixture.run(move || {
                        let output = OwnershipOutput::default();
                        let outcome =
                            run_server(&config, &output, &with_fake_watches(openers), control);
                        Ok((outcome, output.errors.into_inner()?))
                    })?;

                    require_object_refusal(&outcome, &errors, FAILURE);
                    assert!(restore_entered.load(Ordering::SeqCst));
                    assert_eq!(restored.get().map(Restored::is_restored), Some(true));
                    assert_eq!(
                        restored.get().and_then(Restored::tip),
                        Some(expected_tip.as_str())
                    );
                    assert_eq!(endpoint_requests.load(Ordering::SeqCst), 2);
                    assert_eq!(hydrate_strict.get(), Some(&true));
                    assert!(reconcile_entered.load(Ordering::SeqCst));
                    dr.require_closed(&capture);
                    require_lock_available_for_ownership(data)?;
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn http_construction_refusal_owns_earlier_watcher_and_scheduler_services()
-> Result<(), CommandFixtureError> {
    const FAILURE: &str = "typed HTTP construction failure";
    with_ownership_fixture(
        OwnershipFixtureOptions::default(),
        |fixture, content, data| {
            let capture = Arc::new(OwnedResourceCapture::default());
            let events = Arc::new(Mutex::new(Vec::new()));
            let watcher = Arc::new(WatcherOwnership::default());
            let watcher_at_close = Arc::new(OnceLock::new());
            let watcher_at_scheduler = Arc::new(OnceLock::new());
            let watcher_lock = Arc::new(OnceLock::new());
            let scheduler_lock = Arc::new(OnceLock::new());
            let search_lock = Arc::new(OnceLock::new());
            let driver_lock = Arc::new(OnceLock::new());
            let driver_closed = Arc::new(AtomicBool::new(false));
            let alarm = Arc::new(RecordingAlarm::new(
                ExecutorAlarm::new()?,
                Some(Arc::clone(&events)),
                {
                    let watcher = Arc::clone(&watcher);
                    let watcher_at_scheduler = Arc::clone(&watcher_at_scheduler);
                    let scheduler_lock = Arc::clone(&scheduler_lock);
                    let data = data.to_owned();
                    move || {
                        observe_lock(&scheduler_lock, &data);
                        let _ = watcher_at_scheduler.set(watcher.completed());
                    }
                },
            ));
            let http_constructed = Arc::new(AtomicUsize::new(0));
            let start_entered = Arc::new(AtomicUsize::new(0));
            let control = ServerRunControl {
                on_watcher_acquired: Box::new({
                    let watcher = Arc::clone(&watcher);
                    let fixture = Arc::clone(fixture);
                    move |root, _| watcher.acquired(root, &fixture)
                }),
                create_scheduler: Box::new({
                    let alarm = Arc::clone(&alarm);
                    let fixture = Arc::clone(fixture);
                    move |builder| {
                        let rescue = Arc::clone(&alarm);
                        let completed = Arc::clone(&alarm);
                        fixture.track(
                            "scheduler",
                            move || {
                                plainbase_domain::service::Alarm::close(rescue.as_ref())
                                    .map_err(Arc::from)
                            },
                            move || completed.is_closed_for_test(),
                        );
                        Ok(RebuildScheduler::new(
                            move || builder.rebuild().map(|_| ()).map_err(Into::into),
                            Arc::<RecordingAlarm>::clone(&alarm),
                        ))
                    }
                }),
                create_http_server: Box::new({
                    let http_constructed = Arc::clone(&http_constructed);
                    move |_, _, _, _, _, _| {
                        http_constructed.fetch_add(1, Ordering::SeqCst);
                        Err(io::Error::other(FAILURE).into())
                    }
                }),
                close_watcher: Box::new({
                    let ownership = Arc::clone(&watcher);
                    let watcher_at_close = Arc::clone(&watcher_at_close);
                    let watcher_lock = Arc::clone(&watcher_lock);
                    let events = Arc::clone(&events);
                    let data = data.to_owned();
                    move |watcher| {
                        observe_lock(&watcher_lock, &data);
                        let result = ownership.close.invoke(|| watcher.close().map_err(Arc::new));
                        let _ = watcher_at_close.set(ownership.completed());
                        result?;
                        events.lock().unwrap().push("watcher".to_owned());
                        Ok(())
                    }
                }),
                close_search: Box::new({
                    let capture = Arc::clone(&capture);
                    let search_lock = Arc::clone(&search_lock);
                    let events = Arc::clone(&events);
                    let data = data.to_owned();
                    move |search| {
                        observe_lock(&search_lock, &data);
                        capture.close_search(search)?;
                        events.lock().unwrap().push("search".to_owned());
                        Ok(())
                    }
                }),
                close_driver: Box::new({
                    let capture = Arc::clone(&capture);
                    let driver_lock = Arc::clone(&driver_lock);
                    let driver_closed = Arc::clone(&driver_closed);
                    let events = Arc::clone(&events);
                    let data = data.to_owned();
                    move |driver| {
                        observe_lock(&driver_lock, &data);
                        capture.close_driver(driver)?;
                        driver_closed.store(
                            driver
                                .autocommit::<_, StoreError>(|_| Ok(()))
                                .is_err_and(|error| error.to_string() == "Connection is closed"),
                            Ordering::SeqCst,
                        );
                        events.lock().unwrap().push("driver".to_owned());
                        Ok(())
                    }
                }),
                start_server: Box::new({
                    let start_entered = Arc::clone(&start_entered);
                    move |_, _| {
                        start_entered.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    }
                }),
                ..ServerRunControl::default()
            };
            let outcome = run_bounded(
                fixture,
                local_config_for_ownership(content, data, 0),
                watcher.openers(capture.openers(fixture)),
                control,
            )?;
            assert_eq!(
                all_messages(boot_error(&outcome)?).collect::<Vec<_>>(),
                [FAILURE]
            );
            assert_eq!(http_constructed.load(Ordering::SeqCst), 1);
            assert_eq!(start_entered.load(Ordering::SeqCst), 0);
            assert_eq!(watcher.close.invocation_count.load(Ordering::SeqCst), 1);
            assert_eq!(watcher.close.returned_count.load(Ordering::SeqCst), 1);
            assert!(watcher.completed());
            assert_eq!(watcher_at_close.get(), Some(&true));
            assert_eq!(watcher_at_scheduler.get(), Some(&true));
            assert_eq!(alarm.close_count.load(Ordering::SeqCst), 1);
            assert_eq!(alarm.close_returned.load(Ordering::SeqCst), 1);
            assert!(alarm.is_closed_for_test());
            require_search_close(&capture);
            require_driver_close(&capture);
            assert!(driver_closed.load(Ordering::SeqCst));
            assert_eq!(watcher_lock.get(), Some(&true));
            assert_eq!(scheduler_lock.get(), Some(&true));
            assert_eq!(search_lock.get(), Some(&true));
            assert_eq!(driver_lock.get(), Some(&true));
            assert_eq!(
                *events.lock().unwrap(),
                ["watcher", "scheduler", "search", "driver"]
            );
            require_lock_available_for_ownership(data)?;
            Ok(())
        },
    )
}

#[test]
fn ownership_fixture_keeps_a_watchdog_timeout_when_a_worker_succeeds_late()
-> Result<(), CommandFixtureError> {
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let fixture = synthetic_ownership_fixture("plainbase-ownership-late", SHORT_OWNERSHIP_OPTIONS)?;
    let stop = fixture.watchdog_stop();
    let (cancellation_returned, cancellation) = mpsc::sync_channel(1);
    let late_result = Arc::new(OnceLock::new());
    let result = fixture.run({
        let stop = stop.clone();
        let late_result = Arc::clone(&late_result);
        move || {
            // A Rust worker cooperates with the watchdog through its stop token.
            runtime.block_on(stop.cancelled());
            let _ = cancellation_returned.send(());
            let result = "late success";
            let _ = late_result.set(result);
            Ok(result)
        }
    });
    let cancellation_returned = cancellation.recv_timeout(Duration::from_secs(1)).is_ok();
    let completed_successfully = fixture.completed_successfully();
    let late_result = late_result.get().copied();
    stop.cancel();
    let _ = fixture.cleanup();
    remove_completed_fixture(&fixture)?;

    assert!(
        result
            .expect_err("expected a watchdog timeout")
            .to_string()
            .contains("watchdog")
    );
    assert!(cancellation_returned);
    assert!(completed_successfully);
    assert_eq!(late_result, Some("late success"));
    Ok(())
}

#[test]
fn ownership_fixture_honors_a_completion_deadline_armed_during_the_run()
-> Result<(), CommandFixtureError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let fixture = synthetic_ownership_fixture(
        "plainbase-ownership-completion-bound",
        OwnershipFixtureOptions {
            run_timeout: Duration::from_secs(5),
            ..OwnershipFixtureOptions::default()
        },
    )?;
    let stop = fixture.watchdog_stop();
    let worker_fixture = Arc::clone(&fixture);
    let result = fixture.run(move || {
        worker_fixture.bound_run_completion(Instant::now() + Duration::from_millis(30));
        runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(1), stop.cancelled()).await;
        });
        Ok(())
    });
    remove_completed_fixture(&fixture)?;

    assert!(
        result
            .expect_err("expected the completion deadline to expire")
            .to_string()
            .contains("watchdog")
    );
    Ok(())
}

#[test]
fn ownership_fixture_retains_a_path_for_an_unnamed_surviving_worker()
-> Result<(), CommandFixtureError> {
    let fixture =
        synthetic_ownership_fixture("plainbase-ownership-survivor", SHORT_OWNERSHIP_OPTIONS)?;
    let (release, held) = mpsc::channel::<()>();
    let result = fixture.run(move || {
        // The outer fixture owns the release and join of this worker.
        let _ = held.recv();
        Ok(())
    });
    let cleanup = fixture.cleanup();
    let can_delete_while_held = fixture.can_delete();
    let _ = release.send(());
    wait_until_deletable(&fixture);
    remove_completed_fixture(&fixture)?;

    assert!(result.is_err());
    assert!(
        cleanup
            .expect_err("expected a surviving worker")
            .to_string()
            .contains("survived")
    );
    assert!(!can_delete_while_held);
    Ok(())
}

#[test]
fn ownership_fixture_bounds_a_held_fallback_and_joins_it_after_release()
-> Result<(), CommandFixtureError> {
    let fixture =
        synthetic_ownership_fixture("plainbase-ownership-fallback", SHORT_OWNERSHIP_OPTIONS)?;
    fixture.run(|| Ok("ready"))?;
    let (release, held) = mpsc::channel();
    let (closer_started, started) = mpsc::sync_channel(1);
    let closed = Arc::new(AtomicBool::new(false));
    fixture.track(
        "held fallback",
        {
            let closed = Arc::clone(&closed);
            let held = Mutex::new(held);
            move || {
                let _ = closer_started.send(());
                held.lock()
                    .unwrap()
                    .recv()
                    .map_err(|error| Arc::new(error) as FixtureFailure)?;
                closed.store(true, Ordering::SeqCst);
                Ok(())
            }
        },
        {
            let closed = Arc::clone(&closed);
            move || closed.load(Ordering::SeqCst)
        },
    );
    let (disarm, armed) = mpsc::sync_channel(1);
    let outer_watchdog = thread::Builder::new()
        .name("plainbase-ownership-fallback-watchdog".to_owned())
        .spawn(move || {
            // Normal teardown releases the closer immediately. The deadline releases it if teardown stalls.
            let _ = armed.recv_timeout(Duration::from_millis(1_100));
            let _ = release.send(());
        })?;
    let started_at = Instant::now();
    let cleanup = fixture.cleanup();
    let elapsed = started_at.elapsed();
    let closer_started = started.recv_timeout(Duration::from_secs(1)).is_ok();
    let can_delete_while_held = fixture.can_delete();
    let _ = disarm.send(());
    if Stage0cParentDeadline::new(Duration::from_secs(1))?
        .join(&outer_watchdog, Duration::from_secs(1))
    {
        let _ = outer_watchdog.join();
    }
    let _ = fixture.cleanup();
    let closed = closed.load(Ordering::SeqCst);
    remove_completed_fixture(&fixture)?;

    assert!(closer_started);
    assert!(elapsed < Duration::from_secs(1));
    assert!(
        cleanup
            .expect_err("expected a held fallback")
            .to_string()
            .contains("cleanup worker")
    );
    assert!(!can_delete_while_held);
    assert!(closed);
    Ok(())
}

#[test]
fn expired_parent_returns_promptly_and_retains_a_live_worker_fixture_path()
-> Result<(), CommandFixtureError> {
    let fixture = synthetic_ownership_fixture(
        "plainbase-ownership-expired-parent",
        OwnershipFixtureOptions {
            parent: Some(Stage0cParentDeadline {
                deadline: Instant::now() - Duration::from_nanos(1),
            }),
            ..OwnershipFixtureOptions::default()
        },
    )?;
    let (worker_started, started) = mpsc::sync_channel(1);
    let (release, held) = mpsc::channel::<()>();
    let started_at = Instant::now();
    let result = fixture.run(move || {
        let _ = worker_started.send(());
        // The worker stays live until the caller observes the expired-parent path.
        let _ = held.recv();
        Ok(())
    });
    let elapsed = started_at.elapsed();
    let worker_started = started.recv_timeout(Duration::from_secs(1)).is_ok();
    let cleanup = fixture.cleanup();
    let can_delete_while_held = fixture.can_delete();
    let path_retained = fixture.base.exists();
    let _ = release.send(());
    let joined = fixture.join_run_for_test(Duration::from_secs(1));
    wait_until_deletable(&fixture);
    remove_completed_fixture(&fixture)?;

    assert!(result.is_err());
    assert!(elapsed < Duration::from_millis(500));
    assert!(worker_started);
    assert!(cleanup.is_err());
    assert!(!can_delete_while_held);
    assert!(path_retained);
    assert!(joined);
    Ok(())
}

#[test]
fn ownership_fixture_preserves_a_throwing_fallback_identity_across_outer_cleanup()
-> Result<(), CommandFixtureError> {
    const ORIGINAL: &str = "original fallback failure";
    const LATER: &str = "later cleanup failure";
    let fixture = synthetic_ownership_fixture(
        "plainbase-ownership-failure-identity",
        SHORT_OWNERSHIP_OPTIONS,
    )?;
    fixture.run(|| Ok("ready"))?;
    let original: FixtureFailure = Arc::new(io::Error::other(ORIGINAL));
    fixture.track(
        "throwing fallback",
        {
            let original = Arc::clone(&original);
            move || Err(Arc::clone(&original))
        },
        || false,
    );
    let cleanup = fixture.cleanup();
    let can_delete = fixture.can_delete();
    let _ = fixture.cleanup();
    fs::remove_dir_all(&fixture.base)?;

    let cleanup = cleanup.expect_err("expected the fallback failure");
    assert!(Arc::ptr_eq(&cleanup.entries()[0], &original));
    assert_eq!(
        all_messages(cleanup.entries()[0].as_ref()).collect::<Vec<_>>(),
        [ORIGINAL]
    );
    let later: FixtureFailure = Arc::new(io::Error::other(LATER));
    let mut outer_failures = IdentitySafeFailureAccumulator::default();
    for failure in cleanup.entries() {
        outer_failures.add(Some(Arc::clone(failure)));
    }
    outer_failures.add(Some(Arc::clone(&later)));
    let primary = outer_failures
        .failure()
        .expect("expected a primary failure");
    assert!(Arc::ptr_eq(primary, &original));
    assert_eq!(
        outer_failures
            .into_entries()
            .iter()
            .skip(1)
            .filter(|failure| Arc::ptr_eq(failure, &later))
            .count(),
        1
    );
    assert!(!can_delete);
    Ok(())
}

const SHORT_OWNERSHIP_OPTIONS: OwnershipFixtureOptions = OwnershipFixtureOptions {
    run_timeout: Duration::from_millis(30),
    join_timeout: Duration::from_millis(30),
    parent: None,
};

fn synthetic_ownership_fixture(
    prefix: &str,
    options: OwnershipFixtureOptions,
) -> io::Result<Arc<OwnershipFixtureRecord>> {
    let base = tempfile::Builder::new().prefix(prefix).tempdir()?.keep();
    Ok(Arc::new(OwnershipFixtureRecord::new(base, options)))
}

fn wait_until_deletable(fixture: &Arc<OwnershipFixtureRecord>) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while !fixture.can_delete() && Instant::now() < deadline {
        let _ = fixture.cleanup();
        thread::yield_now();
    }
}

fn remove_completed_fixture(fixture: &OwnershipFixtureRecord) -> io::Result<()> {
    assert!(
        fixture.can_delete(),
        "fixture path retained: {}",
        fixture.base.display()
    );
    fs::remove_dir_all(&fixture.base)
}

#[derive(Default)]
struct WatcherOwnership {
    store: OnceLock<Arc<LocalContentStore>>,
    stopped: OnceLock<Box<dyn Fn() -> bool + Send + Sync>>,
    close: OnceCloser<Arc<RootStoreError>>,
}

impl WatcherOwnership {
    fn openers(self: &Arc<Self>, mut openers: ServerOpeners) -> ServerOpeners {
        let ownership = Arc::clone(self);
        let open_local = openers.open_local;
        openers.open_local = Arc::new(move |inputs| {
            let primary = inputs.root_name == RootName::PRIMARY;
            let store = open_local(inputs)?;
            if primary {
                assert!(ownership.store.set(Arc::clone(&store)).is_ok());
            }
            Ok(store)
        });
        openers
    }

    fn acquired(self: &Arc<Self>, root: &RootName, fixture: &OwnershipFixtureRecord) {
        assert_eq!(root, &RootName::PRIMARY);
        let stopped = self
            .store
            .get()
            .and_then(|store| store.watch_completion_for_test())
            .expect("the primary store registered its sole watcher");
        assert!(!stopped());
        assert!(self.stopped.set(Box::new(stopped)).is_ok());
        let ownership = Arc::clone(self);
        fixture.track("watcher", || Ok(()), move || ownership.completed());
    }

    fn completed(&self) -> bool {
        self.close
            .completed(|| self.stopped.get().is_some_and(|stopped| stopped()))
    }
}

#[derive(Debug, Default)]
struct DrOwnership {
    acquired: AtomicUsize,
    dr: OnceLock<Arc<ServingGitBundleDr>>,
    close: OnceCloser<FixtureFailure>,
    dr_lock: OnceLock<bool>,
    object_lock: OnceLock<bool>,
    driver_lock: OnceLock<bool>,
    object_closes: AtomicUsize,
    events: Mutex<Vec<&'static str>>,
}

impl DrOwnership {
    fn control(
        self: &Arc<Self>,
        fixture: &Arc<OwnershipFixtureRecord>,
        data: &Path,
        capture: &Arc<OwnedResourceCapture>,
    ) -> ServerRunControl {
        ServerRunControl {
            on_dr_acquired: Box::new({
                let ownership = Arc::clone(self);
                let fixture = Arc::clone(fixture);
                move |dr| {
                    let _ = ownership.dr.set(Arc::clone(dr));
                    ownership.acquired.fetch_add(1, Ordering::SeqCst);
                    let rescue = Arc::clone(&ownership);
                    let tracked = Arc::clone(&ownership);
                    let dr = Arc::clone(dr);
                    fixture.track(
                        "DR",
                        move || rescue.close_dr(&dr),
                        move || tracked.dr_close_completed(),
                    );
                    Ok(())
                }
            }),
            close_dr: Box::new({
                let ownership = Arc::clone(self);
                let data = data.to_owned();
                move |dr| {
                    observe_lock(&ownership.dr_lock, &data);
                    ownership.close_dr(dr)?;
                    ownership.events.lock().unwrap().push("dr");
                    Ok(())
                }
            }),
            close_object: Box::new({
                let ownership = Arc::clone(self);
                let capture = Arc::clone(capture);
                let data = data.to_owned();
                move |store| {
                    observe_lock(&ownership.object_lock, &data);
                    ownership.object_closes.fetch_add(1, Ordering::SeqCst);
                    ownership.events.lock().unwrap().push("object");
                    capture.close_object(store)
                }
            }),
            close_driver: Box::new({
                let ownership = Arc::clone(self);
                let capture = Arc::clone(capture);
                let data = data.to_owned();
                move |driver| {
                    observe_lock(&ownership.driver_lock, &data);
                    ownership.events.lock().unwrap().push("driver");
                    capture.close_driver(driver)
                }
            }),
            ..ServerRunControl::default()
        }
    }

    fn close_dr(&self, dr: &ServingGitBundleDr) -> Result<(), FixtureFailure> {
        self.close.invoke(|| {
            assert!(
                self.dr
                    .get()
                    .is_some_and(|owned| std::ptr::eq(&**owned, dr))
            );
            dr.close()
                .map_err(|error| Arc::new(error) as FixtureFailure)
        })
    }

    fn dr_close_completed(&self) -> bool {
        self.close
            .completed(|| self.dr.get().is_some_and(|dr| dr.is_closed_for_test()))
    }

    fn require_closed(&self, capture: &OwnedResourceCapture) {
        assert_eq!(self.close.invocation_count.load(Ordering::SeqCst), 1);
        assert_eq!(self.close.returned_count.load(Ordering::SeqCst), 1);
        assert!(self.dr_close_completed());
        assert_eq!(
            capture.object_close.invocation_count.load(Ordering::SeqCst),
            1
        );
        assert!(
            capture
                .object_store
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|store| capture.object_close_completed(store))
        );
        assert!(!capture.search_opened.load(Ordering::SeqCst));
        assert_eq!(
            capture.search_close.invocation_count.load(Ordering::SeqCst),
            0
        );
        require_driver_close(capture);
        assert_eq!(self.dr_lock.get(), Some(&true));
        assert_eq!(self.object_lock.get(), Some(&true));
        assert_eq!(self.driver_lock.get(), Some(&true));
        assert_eq!(*self.events.lock().unwrap(), ["dr", "object", "driver"]);
    }
}

fn run_object_bounded(
    fixture: &Arc<OwnershipFixtureRecord>,
    content: &Path,
    data: &Path,
    capture: &Arc<OwnedResourceCapture>,
    control: ServerRunControl,
) -> Result<(RunOutcome, Vec<String>), CommandFixtureError> {
    let config = object_config_for_ownership(content, data, DEFAULT_OBJECT_ENDPOINT, true)?;
    let openers = capture.openers(fixture);
    fixture.run(move || {
        let output = OwnershipOutput::default();
        let outcome = run_server(&config, &output, &with_fake_watches(openers), control);
        Ok((outcome, output.errors.into_inner()?))
    })
}

fn require_object_refusal(outcome: &RunOutcome, errors: &[String], message: &str) {
    assert_eq!(exit_code(outcome), 1);
    let [error] = errors else {
        panic!("expected a single error containing {message:?}, got {errors:?}: {outcome:?}");
    };
    assert!(error.contains(message), "{error:?}");
}

#[derive(Debug, Default)]
struct HttpOwnership {
    acquired: AtomicBool,
    close_count: AtomicUsize,
    closed: AtomicBool,
    close_lock: OnceLock<bool>,
    starts: AtomicUsize,
    armed: OnceLock<Arc<StopLatch>>,
    search_lock: OnceLock<bool>,
    driver_lock: OnceLock<bool>,
    driver_closed: AtomicBool,
}

impl HttpOwnership {
    fn control(
        self: &Arc<Self>,
        fixture: &Arc<OwnershipFixtureRecord>,
        data: &Path,
        capture: &Arc<OwnedResourceCapture>,
        acquisition_failure: Option<&'static str>,
    ) -> ServerRunControl {
        ServerRunControl {
            on_http_acquired: Box::new({
                let http = Arc::clone(self);
                let fixture = Arc::clone(fixture);
                move |_| {
                    http.acquired.store(true, Ordering::SeqCst);
                    let tracked = Arc::clone(&http);
                    fixture.track(
                        "HTTP",
                        || Ok(()),
                        move || tracked.closed.load(Ordering::SeqCst),
                    );
                    // HTTP already belongs to the owner, so even an unwind here must drain it.
                    if let Some(failure) = acquisition_failure {
                        panic!("{failure}");
                    }
                }
            }),
            start_server: Box::new({
                let http = Arc::clone(self);
                move |_, _| {
                    http.starts.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }),
            arm: Some(Box::new({
                let http = Arc::clone(self);
                let fixture = Arc::clone(fixture);
                move |latch| {
                    fixture.arm(Arc::clone(&latch));
                    let _ = http.armed.set(latch);
                }
            })),
            close_http: Box::new({
                let http = Arc::clone(self);
                let data = data.to_owned();
                move |server| {
                    http.close_count.fetch_add(1, Ordering::SeqCst);
                    let lock = data_dir_lock_held_for_ownership(&data);
                    let mut stopped = server.stop_retaining(&mut || {});
                    http.closed
                        .store(stopped.stop_failures.is_empty(), Ordering::SeqCst);
                    match lock {
                        Ok(held) => {
                            let _ = http.close_lock.set(held);
                        }
                        Err(error) => stopped.stop_failures.push(HttpFailure::Error(error.into())),
                    }
                    stopped
                }
            }),
            close_search: Box::new({
                let capture = Arc::clone(capture);
                let http = Arc::clone(self);
                let data = data.to_owned();
                move |search| {
                    if acquisition_failure.is_some() {
                        observe_lock(&http.search_lock, &data);
                    }
                    capture.close_search(search)
                }
            }),
            close_driver: Box::new({
                let capture = Arc::clone(capture);
                let http = Arc::clone(self);
                let data = data.to_owned();
                move |driver| {
                    if acquisition_failure.is_some() {
                        observe_lock(&http.driver_lock, &data);
                    }
                    capture.close_driver(driver)?;
                    let closed = driver
                        .autocommit::<_, StoreError>(|_| Ok(()))
                        .is_err_and(|error| error.to_string() == "Connection is closed");
                    http.driver_closed.store(closed, Ordering::SeqCst);
                    Ok(())
                }
            }),
            ..ServerRunControl::default()
        }
    }

    fn require_closed(&self) {
        assert_eq!(self.close_count.load(Ordering::SeqCst), 1);
        assert!(self.closed.load(Ordering::SeqCst));
        assert_eq!(self.close_lock.get(), Some(&true));
    }
}

fn run_bounded(
    fixture: &Arc<OwnershipFixtureRecord>,
    config: PlainbaseConfig,
    openers: ServerOpeners,
    control: ServerRunControl,
) -> Result<RunOutcome, CommandFixtureError> {
    fixture.run(move || {
        Ok(run_server(
            &config,
            &OwnershipOutput::default(),
            &with_fake_watches(openers),
            control,
        ))
    })
}

fn boot_failure(outcome: &RunOutcome) -> Result<&LifecycleFailure, CommandFixtureError> {
    match &outcome.primary {
        Some((RunFailureSource::Boot, failure)) => Ok(failure),
        _ => Err(format!("expected a boot failure, got {outcome:?}").into()),
    }
}

fn boot_error(outcome: &RunOutcome) -> Result<&(dyn Error + 'static), CommandFixtureError> {
    match boot_failure(outcome)? {
        LifecycleFailure::Error(error) => Ok(error.as_ref()),
        failure @ LifecycleFailure::Panic(_) => {
            Err(format!("expected a boot error, got {}", failure.render()).into())
        }
    }
}

fn observe_lock(observation: &OnceLock<bool>, data: &Path) {
    // Store a missing sample on probe failure and let the real closer run before reporting it.
    if let Ok(held) = data_dir_lock_held_for_ownership(data) {
        let _ = observation.set(held);
    }
}

fn require_search_close(capture: &OwnedResourceCapture) {
    assert_eq!(
        capture.search_close.invocation_count.load(Ordering::SeqCst),
        1
    );
    assert!(
        capture
            .search_close
            .completed(|| capture.normal_search_connections_closed_for_test())
    );
}

fn require_driver_close(capture: &OwnedResourceCapture) {
    assert_eq!(
        capture.driver_close.invocation_count.load(Ordering::SeqCst),
        1
    );
    assert!(capture.driver_close_completed());
}

/// Seed the failure on the acquired database so boot reaches the real session prune.
pub fn install_session_prune_failure(driver: &AppDb) -> Result<(), StoreError> {
    // A trigger aborts the actual DELETE. The expired row ensures SQLite visits it.
    driver.write(|connection| {
        connection
            .execute_batch(PRUNE_FAILURE)
            .map_err(|error| StoreError::caused_by(error.to_string(), error))
    })
}

pub fn local_config_for_ownership(content: &Path, data: &Path, port: u16) -> PlainbaseConfig {
    let mut config = PlainbaseConfig::new(
        content.to_owned(),
        data.to_owned(),
        Ipv4Addr::LOCALHOST.to_string(),
        i32::from(port),
    );
    config.git.enabled = Some(false);
    config
}

pub fn next_ownership_port() -> io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

pub fn seed_complete_mirror(data: &Path, restore_pending: bool) -> io::Result<()> {
    let mirror = data.join("mirror");
    let home = data.join("git-home");
    fs::create_dir_all(&mirror)?;
    fs::create_dir_all(&home)?;
    let git = GitExecutor::new(&mirror, &home);
    let run = |args: &[&str]| {
        let result = git.run(args, &[], None, None);
        if result.ok() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "git {}: {}",
                args.join(" "),
                result.stderr
            )))
        }
    };
    run(&["init"])?;
    run(&["config", "user.name", "Plainbase Test"])?;
    run(&["config", "user.email", "plainbase-test@localhost"])?;
    write_page(&mirror, "seed.md", MIRROR_SEED)?;
    run(&["add", "--all"])?;
    run(&["commit", "-m", "seed"])?;
    if restore_pending {
        close_file(File::create_new(data.join("restore-pending"))?)?;
    }
    Ok(())
}

pub fn data_dir_lock_held_for_ownership(data: &Path) -> io::Result<bool> {
    let Some(lock) = DataDirLock::try_acquire(data, Marker::DataDir)? else {
        return Ok(true);
    };
    lock.release()?;
    Ok(false)
}

pub fn require_lock_available_for_ownership(data: &Path) -> io::Result<()> {
    DataDirLock::try_acquire(data, Marker::DataDir)?
        .ok_or_else(|| io::Error::other("DATA_DIR lock was not released"))?
        .release()
}

pub fn all_messages(error: &(dyn Error + 'static)) -> impl Iterator<Item = String> {
    all_causes(error).map(ToString::to_string)
}

pub fn all_causes<'a>(
    error: &'a (dyn Error + 'static),
) -> impl Iterator<Item = &'a (dyn Error + 'static)> {
    std::iter::successors(Some(error), |&cause| cause.source())
}
