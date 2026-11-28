//! Port of `frameworks/koin/KoinResourceInstallerTest.kt`.
//!
//! Exercises ownership of real resources opened by the ordinary factories.

use std::error::Error;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use plainbase_cli::{
    RepositoryModule, SearchModule, create_repository_module, create_search_module,
    proxy_csrf_for_serving, security_module,
};
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_domain::repository::{
    AgentMode, ApiTokenMeta, ApiTokenRepository, ApiTokenRow, StoreError,
};
use plainbase_fs::{DataDirLock, Marker};
use plainbase_lifecycle::ServerResources;
use plainbase_store::search::SearchDb;
use plainbase_store::sqldelight::{AppDb, DatabaseFactory, SqlDelightApiTokenRepository};
use rusqlite::Connection;
use time::OffsetDateTime;

pub fn close_once<E>(
    closed: &AtomicBool,
    count: &AtomicUsize,
    close: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    if closed
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        count.fetch_add(1, Ordering::SeqCst);
        close()?;
    }
    Ok(())
}

pub fn with_cleanup_watchdog(test: &str, run: impl FnOnce()) -> io::Result<()> {
    const CHILD: &str = "PLAINBASE_INSTALLER_WATCHDOG_CASE";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        run();
        return Ok(());
    }

    // A child deadline bounds blocked cleanup while construction and shutdown stay on one thread.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, test)
        .spawn()?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(io::Error::other(format!("{test} exited {status}"))),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            stopped => {
                let _ = child.kill();
                child.wait()?;
                return stopped.map(|_| ()).and(Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{test} cleanup survived its bound"),
                )));
            }
        }
    }
}

fn test_config(root: &Path, disable_git: bool) -> PlainbaseConfig {
    let mut env = IndexMap::new();
    for (key, name) in [("CONTENT_DIR", "content"), ("DATA_DIR", "data")] {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        env.insert(key.to_owned(), path.to_str().unwrap().to_owned());
    }
    if disable_git {
        env.insert("PLAINBASE_GIT_ENABLED".to_owned(), "false".to_owned());
    }
    ConfigLoader::from_env(&env, root).unwrap()
}

fn shutdown_after<T>(exercise: impl FnOnce(&mut ServerResources) -> T) -> T {
    let mut owner = ServerResources::new();
    // A failed assertion must still drain the owner on its construction thread.
    let result = catch_unwind(AssertUnwindSafe(|| exercise(&mut owner)));
    let report = owner.shutdown();
    let output = result.unwrap_or_else(|panic| resume_unwind(panic));
    assert!(report.is_clean(), "{:?}", report.failures());
    output
}

type CloseEvents = Mutex<Vec<(&'static str, usize)>>;

fn mark_opened_connection(connection: &Connection) -> Result<(), StoreError> {
    // A reopened handle to the same file cannot see a connection's temporary table.
    connection
        .execute_batch("CREATE TEMP TABLE owner_probe (value INTEGER)")
        .map_err(|failure| StoreError::caused_by("could not mark opened connection", failure))
}

fn check_opened_connection(connection: &Connection) -> Result<(), StoreError> {
    connection
        .prepare("SELECT value FROM temp.owner_probe")
        .map(|_| ())
        .map_err(|failure| StoreError::caused_by("expected the factory's connection", failure))
}

fn open_real_factories(
    config: &PlainbaseConfig,
    owner: &mut ServerResources,
    closes: &Arc<CloseEvents>,
) -> (RepositoryModule, SearchModule) {
    let driver_closes = Arc::clone(closes);
    let repositories = create_repository_module(
        config,
        owner,
        |path| {
            let driver = DatabaseFactory::create_driver(path)?;
            driver.autocommit(mark_opened_connection)?;
            Ok(driver)
        },
        move |driver| {
            driver_closes
                .lock()
                .unwrap()
                .push(("driver", std::ptr::from_ref(driver).addr()));
            driver.close()
        },
    )
    .unwrap();
    let search_closes = Arc::clone(closes);
    let search = create_search_module(
        config,
        owner,
        Arc::clone(&repositories.content_repositories().id_map),
        IndexMap::new(),
        |path| {
            let search = SearchDb::new(path)?;
            search.write(mark_opened_connection)?;
            Ok(search)
        },
        move |search| {
            search_closes
                .lock()
                .unwrap()
                .push(("search", std::ptr::from_ref(search).addr()));
            search.close()
        },
    )
    .unwrap();
    (repositories, search)
}

#[test]
fn ordinary_owner_aware_factories_transfer_real_driver_and_search_db_exactly_once() {
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let config = test_config(temp.path(), true);
    let closes = Arc::new(CloseEvents::default());
    let (repositories, search) = shutdown_after(|owner| {
        let (repositories, search) = open_real_factories(&config, owner, &closes);
        repositories
            .database()
            .autocommit(check_opened_connection)
            .unwrap();
        search.database.write(check_opened_connection).unwrap();
        assert!(closes.lock().unwrap().is_empty());
        (repositories, search)
    });

    // Keep both module handles live so their addresses identify the resources drained by the owner.
    let closed = closes.lock().unwrap();
    assert_eq!(closed.len(), 2);
    assert!(closed.contains(&("driver", Arc::as_ptr(repositories.database()).addr())));
    assert!(closed.contains(&("search", Arc::as_ptr(&search.database).addr())));
}

#[test]
fn standalone_app_close_drains_ordinary_real_factories_in_owner_order() {
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let config = test_config(temp.path(), false);
    let closes = Arc::new(CloseEvents::default());
    let _modules = shutdown_after(|owner| open_real_factories(&config, owner, &closes));

    let closed = closes.lock().unwrap();
    let names: Vec<_> = closed.iter().map(|&(name, _)| name).collect();
    assert_eq!(names, ["search", "driver"]);
}

fn select_one(database: &AppDb) -> Result<i64, StoreError> {
    database.autocommit(|connection| {
        connection
            .query_row("SELECT 1", [], |row| row.get(0))
            .map_err(|failure| StoreError::caused_by("SELECT 1 failed", failure))
    })
}

#[test]
fn cached_real_sql_dependency_remains_usable_while_a_later_admitted_provider_fails() {
    with_cleanup_watchdog(
        "cached_real_sql_dependency_remains_usable_while_a_later_admitted_provider_fails",
        || {
            let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
            let config = test_config(temp.path(), false);
            let closes = Arc::new(AtomicUsize::new(0));
            let database = shutdown_after(|owner| {
                let observed = Arc::clone(&closes);
                let repositories = create_repository_module(
                    &config,
                    owner,
                    |_| {
                        let mut driver = DatabaseFactory::create_in_memory_driver()?;
                        driver.set_close_observer_for_test(move || {
                            observed.fetch_add(1, Ordering::SeqCst);
                        });
                        Ok(driver)
                    },
                    AppDb::close,
                )
                .unwrap();
                let database = repositories.database();
                let assert_open = || {
                    assert_eq!(closes.load(Ordering::SeqCst), 0);
                    database.autocommit(|_| Ok::<(), StoreError>(())).unwrap();
                };

                thread::scope(|scope| {
                    const WAIT: Duration = Duration::from_secs(5);
                    let (ready, holder_ready) = mpsc::channel();
                    let (release, holder_release) = mpsc::channel();
                    // The worker holds a clone of the shared driver. The owner still constructs
                    // and shuts down on one thread, and the worker's wait needs no interrupt.
                    let holder = scope.spawn(
                        move || -> Result<&'static str, Box<dyn std::error::Error + Send + Sync>> {
                            let held_database = Arc::clone(database);
                            ready.send(())?;
                            holder_release.recv_timeout(WAIT)?;
                            select_one(&held_database)?;
                            Ok("held")
                        },
                    );

                    let failure = create_search_module(
                        &config,
                        owner,
                        Arc::clone(&repositories.content_repositories().id_map),
                        IndexMap::new(),
                        |_| {
                            holder_ready.recv_timeout(WAIT).map_err(|failure| {
                                StoreError::caused_by("holder readiness timed out", failure)
                            })?;
                            assert_open();
                            Err(StoreError::caused_by(
                                "search provider construction failed",
                                StoreError::new("outer provider failed"),
                            ))
                        },
                        SearchDb::close,
                    )
                    .unwrap_err();
                    assert!(
                        std::iter::successors(Some(&failure as &dyn Error), |&cause| cause
                            .source())
                        .any(|cause| cause.to_string().contains("outer provider failed")),
                        "{failure:?}"
                    );
                    assert_open();
                    assert!(!holder.is_finished());

                    release.send(()).unwrap();
                    assert_eq!(holder.join().unwrap().unwrap(), "held");
                    assert_open();
                });
                Arc::clone(database)
            });

            assert_eq!(closes.load(Ordering::SeqCst), 1);
            assert!(database.autocommit(|_| Ok::<(), StoreError>(())).is_err());
        },
    )
    .unwrap();
}

#[test]
fn effectful_proxy_csrf_admission_waits_for_held_app_meta_work_before_service_drain() {
    with_cleanup_watchdog(
        "effectful_proxy_csrf_admission_waits_for_held_app_meta_work_before_service_drain",
        || {
            let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
            let config = test_config(temp.path(), false);
            let _lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)
                .unwrap()
                .unwrap();
            let closes = Arc::new(AtomicUsize::new(0));
            let csrf = shutdown_after(|owner| {
                let observed = Arc::clone(&closes);
                let repositories = create_repository_module(
                    &config,
                    owner,
                    |path| {
                        let mut driver = DatabaseFactory::create_driver(path)?;
                        driver.set_close_observer_for_test(move || {
                            observed.fetch_add(1, Ordering::SeqCst);
                        });
                        Ok(driver)
                    },
                    AppDb::close,
                )
                .unwrap();

                let stored_keys = || {
                    repositories.database().autocommit(|connection| {
                        connection
                            .query_row(
                                "SELECT count(*) FROM app_meta WHERE key = 'proxy_csrf_hmac_key'",
                                [],
                                |row| row.get::<_, i64>(0),
                            )
                            .map_err(|failure| {
                                StoreError::caused_by("app_meta read failed", failure)
                            })
                    })
                };
                // Inspect the persisted row without reading the secret into the test's output.
                assert_eq!(stored_keys().unwrap(), 0);
                let csrf = proxy_csrf_for_serving(&repositories).unwrap();
                assert_eq!(stored_keys().unwrap(), 1);
                assert_eq!(closes.load(Ordering::SeqCst), 0);
                csrf
            });

            let token = csrf.issue().unwrap();
            assert!(csrf.validate(Some(&token), Some(&token)));
            assert_eq!(closes.load(Ordering::SeqCst), 1);
        },
    )
    .unwrap();
}

#[test]
fn borrowed_graph_inputs_are_not_entered_into_the_owners_service_drain() {
    let closes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&closes);
    let mut borrowed = DatabaseFactory::create_in_memory_driver().unwrap();
    borrowed.set_close_observer_for_test(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    });
    let borrowed = Arc::new(borrowed);
    let tokens = Arc::new(BorrowedTokens {
        inner: SqlDelightApiTokenRepository::new(Arc::clone(&borrowed)),
        resolved: AtomicUsize::new(0),
    });
    let security = shutdown_after(|_| {
        let security = security_module(tokens.clone());
        security.api_token_service.list().unwrap();
        assert_eq!(
            tokens.resolved.load(Ordering::SeqCst),
            Arc::as_ptr(&tokens).addr()
        );
        security
    });
    assert_eq!(closes.load(Ordering::SeqCst), 0);
    borrowed.close().unwrap();
    assert_eq!(closes.load(Ordering::SeqCst), 1);
    drop(security);
}

struct BorrowedTokens {
    inner: SqlDelightApiTokenRepository,
    resolved: AtomicUsize,
}

impl ApiTokenRepository for BorrowedTokens {
    fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError> {
        self.inner.insert(row)
    }

    fn find_by_id(&self, id: &str) -> Result<Option<ApiTokenRow>, StoreError> {
        self.inner.find_by_id(id)
    }

    fn mode_of(&self, id: &str, now: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
        self.inner.mode_of(id, now)
    }

    fn agent_label_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
        self.inner.agent_label_by_id(id)
    }

    fn touch_if_active(&self, id: &str, at: OffsetDateTime) -> Result<bool, StoreError> {
        self.inner.touch_if_active(id, at)
    }

    fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
        self.inner.revoke(id, at)
    }

    fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
        self.resolved
            .store(std::ptr::from_ref(self).addr(), Ordering::SeqCst);
        self.inner.all()
    }
}
