//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/ReindexCommandTest.kt`.
//!
//! Temp content and state directories drive the real offline command. The suite reopens the
//! rebuilt search database independently and uses the cross-process lock probe for lock assertions.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_cli::cli::{
    CommandOutput, CommandOutputError, CommandStream, ReindexCommand, StoreDecorator,
    StreamCommandOutput, WriteIntent,
};
use plainbase_cli::runtime::OfflineStoreOperations;
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin, StorageBackend, StorageConfig};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::repository::{IdMapRepository, StoreError};
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, RootedPageId};
use plainbase_domain::search::{SearchProvider, SearchQuery};
use plainbase_domain::service::RootStoreError;
use plainbase_domain::{kt, page::PageId};
use plainbase_fs::{DataDirLock, Marker, close_file};
use plainbase_store::search::{Fts5SearchProvider, SearchDb, SearchDbConnection};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use rusqlite::Connection;
use tracing::Level;

#[path = "support/command.rs"]
pub mod command;
pub use command::CommandOutputCapture;
use command::{
    CommandFixtureError, CommandOutputFixture, FixtureFailure, OfflineStoreFixture,
    Stage0cParentDeadline, probe_data_dir_lock, resume_with_cleanup, with_empty_list_endpoint,
    with_list_refusal_endpoint, with_retained_directories,
};
#[path = "support/log_capture.rs"]
mod log_capture;
use log_capture::{LogCapture, captured};

pub static HANDBOOK: LazyLock<RootName> = LazyLock::new(|| RootName::require("handbook").unwrap());
pub static ALPHA_ID: LazyLock<PageId> =
    LazyLock::new(|| PageId::require("01900000-0000-7000-8000-000000000201").unwrap());
pub static BETA_ID: LazyLock<PageId> =
    LazyLock::new(|| PageId::require("01900000-0000-7000-8000-000000000202").unwrap());
pub static REPLACEMENT_ALPHA_ID: LazyLock<PageId> =
    LazyLock::new(|| PageId::require("01900000-0000-7000-8000-000000000203").unwrap());
pub static HANDBOOK_PAGE_ID: LazyLock<PageId> =
    LazyLock::new(|| PageId::require("01900000-0000-7000-8000-000000000204").unwrap());

/// Simulates a root disappearing between the command's preflight and the page pass.
pub fn vanish_after_first_probe(
    root: &RootName,
) -> impl Fn(&RootName, Arc<dyn ContentStore>) -> Arc<dyn ContentStore> + '_ {
    move |name, store| {
        if name == root {
            Arc::new(StoreView {
                inner: store,
                probed: Some(AtomicBool::new(false)),
            })
        } else {
            store
        }
    }
}

struct StoreView {
    inner: Arc<dyn ContentStore>,
    probed: Option<AtomicBool>,
}

fn decorate_store(_: &RootName, store: Arc<dyn ContentStore>) -> Arc<dyn ContentStore> {
    Arc::new(StoreView {
        inner: store,
        probed: None,
    })
}

impl ContentStore for StoreView {
    fn available(&self) -> Result<bool, RootStoreError> {
        if let Some(probed) = &self.probed {
            // The offline caller probes in order on one thread. The atomic makes the view shareable.
            Ok(!probed.swap(true, Ordering::Relaxed))
        } else {
            self.inner.available()
        }
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.inner.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.inner.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.inner.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.inner.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.inner.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.inner.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.inner
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.inner.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.inner.write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.inner.watch(callbacks)
    }
}

/// Seeds two pages and gives the command a fresh state directory.
pub fn with_reindex_tree<T>(
    run: impl FnOnce(&PlainbaseConfig) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let content = tempfile::Builder::new()
        .prefix("pb-reindex-content")
        .tempdir()?;
    let data = tempfile::Builder::new()
        .prefix("pb-reindex-data")
        .tempdir()?;
    let content = content.keep();
    let data = data.keep();
    with_retained_directories(&[&content, &data], || {
        let pages = [
            (
                "alpha.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/reindex_command/alpha.md"
                )),
                *ALPHA_ID,
            ),
            (
                "beta.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/reindex_command/beta.md"
                )),
                *BETA_ID,
            ),
        ];
        assert_eq!(pages.len(), 2);
        for (name, text, id) in pages {
            write_page(&content.join(name), text, id)?;
        }
        run(&PlainbaseConfig::new(
            content.clone(),
            data.clone(),
            "127.0.0.1".into(),
            0,
        ))
    })
}

/// Uses the server's explicit topology and exposes the extra root so the caller can unmount it.
pub fn with_two_root_tree<T>(
    run: impl FnOnce(&PlainbaseConfig, &Path) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let handbook = tempfile::Builder::new()
        .prefix("pb-reindex-handbook")
        .tempdir()?
        .keep();
    with_retained_directories(&[&handbook], || {
        with_reindex_tree(|base| {
            write_page(
                &handbook.join("onboarding.md"),
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/reindex_command/onboarding.md"
                )),
                *HANDBOOK_PAGE_ID,
            )?;
            let mut config = base.clone();
            config.roots = Arc::new(RootsConfig::of(
                vec![
                    Root::new(
                        RootName::PRIMARY,
                        RootBackend::Local {
                            path: config.content_dir.clone(),
                        },
                        true,
                        HistoryMode::Off,
                    ),
                    Root::new(
                        HANDBOOK.clone(),
                        RootBackend::Local {
                            path: handbook.clone(),
                        },
                        true,
                        HistoryMode::Off,
                    ),
                ],
                RootsOrigin::Explicit,
                true,
                Default::default(),
            )?);
            run(&config, &handbook)
        })
    })
}

fn write_page(path: &Path, text: &str, id: PageId) -> io::Result<()> {
    let mut ids = text.lines().filter_map(|line| line.strip_prefix("id: "));
    assert_eq!(ids.next(), Some(id.value().as_str()), "{}", path.display());
    assert_eq!(ids.next(), None, "{}", path.display());
    write_fixture(path, text)
}

fn write_fixture(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(text.as_bytes()).and(close_file(file))
}

pub fn run_reindex(args: &[&str], config: &PlainbaseConfig, capture: &CommandOutputCapture) -> i32 {
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    ReindexCommand::run(&args, config, &capture.current()).expect("command usage write succeeds")
}

pub fn run_reindex_with_decorator(
    args: &[&str],
    config: &PlainbaseConfig,
    decorate: &StoreDecorator<'_>,
    capture: &CommandOutputCapture,
) -> i32 {
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    ReindexCommand::run_with_decorator(&args, config, decorate, &capture.current())
        .expect("command usage write succeeds")
}

pub fn object_config(base: &PlainbaseConfig, endpoint: &str) -> PlainbaseConfig {
    let mut config = base.clone();
    config.storage = StorageConfig {
        backend: StorageBackend::Object,
        endpoint: Some(endpoint.into()),
        bucket: Some("docs".into()),
        access_key_id: Some("k".into()),
        secret_access_key: Some("s".into()),
        ..StorageConfig::default()
    };
    config
}

fn search_total(provider: &Fts5SearchProvider, text: &str) -> i64 {
    provider
        .search(&SearchQuery::new(text.into(), 20, 0))
        .unwrap()
        .total
}

fn assert_summary(output: &str, expected: &str) {
    assert!(kt::lines(output).any(|line| line == expected), "{output:?}");
}

fn docs_page(id: PageId) -> RootedPageId {
    RootedPageId {
        root: RootName::PRIMARY,
        id,
    }
}

#[test]
fn reindex_exits_0_prints_the_exact_summary_line_and_the_rebuilt_search_db_answers_a_known_term()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let out = CommandOutputCapture::default().capture_stdout(|capture| {
            assert_eq!(run_reindex(&[], config, capture), 0);
        });
        assert_summary(
            &out,
            &format!(
                "reindex: rebuilt the search index for 2 page(s) under {}",
                config.content_dir.display()
            ),
        );

        // Reopen the engine independently of the command's lifetime.
        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        assert!(search_total(&provider, "capacitor") > 0);
        let indexed = provider.indexed_state()?;
        assert_eq!(
            indexed.keys().cloned().collect::<IndexSet<_>>(),
            IndexSet::from([docs_page(*ALPHA_ID), docs_page(*BETA_ID)])
        );
        assert_eq!(indexed.len(), 2);
        db.close()?;
        Ok(())
    })
}

#[test]
fn reindex_displaces_a_fixed_id_page_without_carrying_the_stale_raw_engine_row()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let capture = CommandOutputCapture::default();
        assert_eq!(run_reindex(&[], config, &capture), 0);

        let driver = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
        let id_map = SqlDelightIdMapRepository::new(Arc::clone(&driver));
        assert_eq!(
            id_map
                .binding_in_root(&RootName::PRIMARY, *ALPHA_ID)?
                .map(|row| row.path.path.value())
                .as_deref(),
            Some("alpha.md")
        );
        driver.close()?;

        write_page(
            &config.content_dir.join("alpha.md"),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/reindex_command/replacement-alpha.md"
            )),
            *REPLACEMENT_ALPHA_ID,
        )?;
        let out = capture.capture_stdout(|capture| {
            assert_eq!(run_reindex(&[], config, capture), 0);
        });
        assert_summary(
            &out,
            &format!(
                "reindex: rebuilt the search index for 2 page(s) under {}",
                config.content_dir.display()
            ),
        );

        let driver = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
        let id_map = SqlDelightIdMapRepository::new(Arc::clone(&driver));
        assert_eq!(
            id_map
                .retired_at(&RootName::PRIMARY, *ALPHA_ID)?
                .map(|row| row.path.path.value())
                .as_deref(),
            Some("alpha.md")
        );
        assert_eq!(id_map.binding_in_root(&RootName::PRIMARY, *ALPHA_ID)?, None);
        assert_eq!(
            id_map
                .binding_in_root(&RootName::PRIMARY, *REPLACEMENT_ALPHA_ID)?
                .map(|row| row.path.path.value())
                .as_deref(),
            Some("alpha.md")
        );
        driver.close()?;

        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        let indexed = Fts5SearchProvider::new(Arc::clone(&db)).indexed_state()?;
        assert_eq!(
            indexed.keys().cloned().collect::<IndexSet<_>>(),
            IndexSet::from([docs_page(*REPLACEMENT_ALPHA_ID), docs_page(*BETA_ID)])
        );
        db.close()?;
        Ok(())
    })
}

#[test]
fn extra_arguments_are_a_usage_error_exit_2() -> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let output = CommandOutputFixture::default();
        assert_eq!(
            ReindexCommand::run(&["--bogus".into()], config, &output.output)?,
            2
        );
        assert_eq!(output.stderr(), "usage: plainbase reindex\n");
        Ok(())
    })
}

#[test]
fn reindex_propagates_a_failed_usage_write() -> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let output = StreamCommandOutput::new(
            CommandStream::new(io::sink()),
            CommandStream::new(io::Cursor::new(Box::<[u8]>::default())),
            |_: &WriteIntent| Ok(()),
        );
        let logs = LogCapture::new(Level::ERROR, Some("::reindex_command"));
        let result = tracing::subscriber::with_default(logs.clone(), || {
            ReindexCommand::run(&["--bogus".into()], config, &output)
        });
        assert!(matches!(
            result,
            Err(CommandOutputError::PublicationFailed {
                channel: "command error",
            })
        ));
        assert!(logs.events().is_empty());
        Ok(())
    })
}

#[test]
fn reindex_argument_acceptance_matches_fixture() -> Result<(), CommandFixtureError> {
    let cases: Vec<(Vec<String>, i32)> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reindex_command/arguments.json"
    )))
    .unwrap();
    assert_eq!(cases.len(), 9);

    with_reindex_tree(|config| {
        for (args, exit) in cases {
            let output = CommandOutputFixture::default();
            let tail: Vec<_> = args.iter().map(OsString::from).collect();
            assert_eq!(
                ReindexCommand::run(&tail, config, &output.output)?,
                exit,
                "{args:?}"
            );
            assert_eq!(output.stdout().is_empty(), exit == 2, "{args:?}");
            if exit == 0 && !args.is_empty() {
                assert!(output.stdout().contains("Usage: plainbase reindex"));
                assert!(output.stderr().is_empty());
                assert!(!config.search_database_path().exists());
            }
        }
        Ok(())
    })
}

#[test]
fn reindex_contains_a_search_open_error() -> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let operations = OfflineStoreOperations {
            open_search: Arc::new(|_| {
                Err(StoreError::caused_by(
                    "search database open failed",
                    io::Error::other("injected I/O failure"),
                ))
            }),
            ..OfflineStoreOperations::new()
        };
        assert_contained_failure(
            config,
            "search database open failed: injected I/O failure",
            |output| {
                ReindexCommand::run_with_operations(
                    &[],
                    config,
                    &|_, store| store,
                    output,
                    &operations,
                )
            },
        )
    })
}

#[test]
fn reindex_contains_a_store_decorator_panic() -> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        assert_contained_failure(config, "store decoration panicked", |output| {
            ReindexCommand::run_with_decorator(
                &[],
                config,
                &|_, _| panic!("store decoration panicked"),
                output,
            )
        })
    })
}

struct FailingSearchClose {
    connection: Connection,
    failure: Option<&'static str>,
}

impl SearchDbConnection for FailingSearchClose {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
        SearchDbConnection::close(Box::new(self.connection))?;
        match self.failure {
            Some(message) => Err(Arc::new(StoreError::new(message))),
            None => Ok(()),
        }
    }
}

#[test]
fn reindex_reports_each_search_connection_close_failure_in_order() -> Result<(), CommandFixtureError>
{
    with_reindex_tree(|config| {
        let operations = OfflineStoreOperations {
            open_search: Arc::new(|path| {
                let mut failures = [
                    "writer close failed",
                    "first reader close failed",
                    "second reader close failed",
                ]
                .into_iter();
                SearchDb::with_connection_opener(path, |path| {
                    let connection = Connection::open(path).map_err(|error| {
                        Arc::new(StoreError::caused_by(error.to_string(), error))
                    })?;
                    Ok(Box::new(FailingSearchClose {
                        connection,
                        failure: failures.next(),
                    }))
                })
            }),
            ..OfflineStoreOperations::new()
        };
        let logs = LogCapture::new(Level::ERROR, Some("::reindex_command"));
        let status = tracing::subscriber::with_default(logs.clone(), || {
            ReindexCommand::run_with_operations(
                &[],
                config,
                &|_, _| panic!("decoration failed"),
                &CommandOutputFixture::default().output,
                &operations,
            )
        })?;
        assert_eq!(status, 1);
        assert_eq!(
            captured(&logs),
            [
                ("reindex failed".into(), "decoration failed".into()),
                (
                    "reindex cleanup failed".into(),
                    "first reader close failed".into()
                ),
                (
                    "reindex cleanup failed".into(),
                    "second reader close failed".into()
                ),
                (
                    "reindex cleanup failed".into(),
                    "writer close failed".into()
                ),
            ]
        );
        Ok(())
    })
}

fn assert_contained_failure(
    config: &PlainbaseConfig,
    error: &str,
    run: impl FnOnce(&dyn CommandOutput) -> Result<i32, CommandOutputError>,
) -> Result<(), CommandFixtureError> {
    let output = CommandOutputFixture::default();
    let logs = LogCapture::new(Level::ERROR, Some("::reindex_command"));
    let status = tracing::subscriber::with_default(logs.clone(), || run(&output.output));
    assert_eq!(status?, 1);
    assert_eq!(captured(&logs), [("reindex failed".into(), error.into())]);
    assert_eq!(output.stdout(), "");
    assert_eq!(output.stderr(), "");
    let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
    assert_eq!(
        probe_data_dir_lock(&config.data_dir, parent, None)?,
        "AVAILABLE"
    );
    Ok(())
}

#[test]
fn storage_backend_object_with_an_incomplete_q9_matrix_fails_fast_at_require_content_dir_exit_1_taking_no_lock_and_writing_nothing_c4_replaced_the_outright_refusal_with_real_object_wiring_but_require_content_dir_s_pre_lock_q9_gate_still_refuses_a_config_missing_its_required_keys()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let mut config = config.clone();
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            ..StorageConfig::default()
        };
        let err = CommandOutputCapture::default().capture_stderr(|capture| {
            assert_eq!(run_reindex(&[], &config, capture), 1);
        });
        assert!(!err.contains(
            "storage.backend=object is configured but the object backend is not available"
        ));
        // A rejected config cannot open either database and leaves the state directory available.
        assert!(!config.app_database_path().try_exists()?);
        assert!(!config.search_database_path().try_exists()?);
        DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)?
            .expect("data-directory lock is available")
            .release()?;
        Ok(())
    })
}

#[test]
fn storage_backend_object_fully_configured_but_unreachable_reindex_hydrates_first_fails_fast_and_actionably_exit_1_rather_than_silently_reindexing_an_empty_stale_mirror()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        with_list_refusal_endpoint(|endpoint, requests| {
            let config = object_config(config, endpoint);
            // The operational failure is logged, while the command returns the refusal status.
            CommandOutputCapture::default().capture_stderr(|capture| {
                assert_eq!(run_reindex(&[], &config, capture), 1);
            });
            assert!(requests.load(Ordering::SeqCst) > 0);
            Ok(())
        })
    })
}

#[test]
fn a_multi_root_reindex_covers_every_configured_root_both_roots_documents_survive_the_swap_and_the_count_is_the_whole_corpus()
-> Result<(), CommandFixtureError> {
    with_two_root_tree(|config, _| {
        let out = CommandOutputCapture::default().capture_stdout(|capture| {
            assert_eq!(run_reindex(&[], config, capture), 0);
        });
        assert_summary(
            &out,
            "reindex: rebuilt the search index for 3 page(s) across 2 roots: docs (2), handbook (1)",
        );

        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        let indexed = provider.indexed_state()?;
        // The generation swap must take the complete configured corpus.
        assert_eq!(
            indexed
                .keys()
                .map(|key| key.root.clone())
                .collect::<IndexSet<_>>(),
            IndexSet::from([RootName::PRIMARY, HANDBOOK.clone()])
        );
        assert_eq!(
            indexed.keys().cloned().collect::<IndexSet<_>>(),
            IndexSet::from([
                docs_page(*ALPHA_ID),
                docs_page(*BETA_ID),
                RootedPageId {
                    root: HANDBOOK.clone(),
                    id: *HANDBOOK_PAGE_ID,
                },
            ])
        );
        assert_eq!(indexed.len(), 3);
        assert!(search_total(&provider, "capacitor") > 0);
        assert!(search_total(&provider, "onboarding") > 0);
        db.close()?;
        Ok(())
    })
}

fn nested_data_config(config: &PlainbaseConfig, handbook: &Path) -> io::Result<PlainbaseConfig> {
    let mut config = config.clone();
    config.data_dir = handbook.join("plainbase-data");
    fs::create_dir_all(&config.data_dir)?;
    let secret = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reindex_command/secret.md"
    ));
    assert_eq!(
        kt::lines(secret)
            .filter(|line| *line == "not corpus")
            .count(),
        1
    );
    write_fixture(&config.data_dir.join("secret.md"), secret)?;
    Ok(config)
}

#[test]
fn local_reindex_keeps_the_declared_root_order_and_excludes_data_dir_nested_in_an_extra()
-> Result<(), CommandFixtureError> {
    with_two_root_tree(|config, handbook| {
        let config = nested_data_config(config, handbook)?;
        let out = CommandOutputCapture::default().capture_stdout(|capture| {
            assert_eq!(run_reindex(&[], &config, capture), 0);
        });
        assert_summary(
            &out,
            "reindex: rebuilt the search index for 3 page(s) across 2 roots: docs (2), handbook (1)",
        );
        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        assert_eq!(provider.indexed_state()?.len(), 3);
        assert_eq!(search_total(&provider, "not corpus"), 0);
        db.close()?;
        Ok(())
    })
}

#[test]
fn local_reindex_constructs_primary_first_while_indexing_the_declared_root_order()
-> Result<(), CommandFixtureError> {
    with_two_root_tree(|config, handbook| {
        let mut config = nested_data_config(config, handbook)?;
        config.roots = Arc::new(RootsConfig::of(
            config.roots.list().iter().rev().cloned().collect(),
            RootsOrigin::Explicit,
            true,
            Default::default(),
        )?);
        let local_opens = Arc::new(Mutex::new(Vec::new()));
        let decorated = Mutex::new(Vec::new());
        let mut fixture = OfflineStoreFixture::default();
        let mut operations = fixture.operations();
        let open_local = operations.open_local;
        let seen = Arc::clone(&local_opens);
        operations.open_local = Arc::new(move |inputs| {
            seen.lock().unwrap().push(inputs.root_name.clone());
            open_local(inputs)
        });
        operations.open_object =
            Arc::new(|_, _, _, _| panic!("OBJECT must not open in LOCAL mode"));
        let out = CommandOutputCapture::default().capture_stdout(|capture| {
            assert_eq!(
                ReindexCommand::run_with_operations(
                    &[],
                    &config,
                    &|name, store| {
                        decorated.lock().unwrap().push(name.clone());
                        decorate_store(name, store)
                    },
                    &capture.current(),
                    &operations,
                )
                .unwrap(),
                0
            );
        });
        let primary_first = [RootName::PRIMARY, HANDBOOK.clone()];
        assert_eq!(*local_opens.lock().unwrap(), primary_first);
        assert_eq!(*decorated.lock().unwrap(), primary_first);
        assert_summary(
            &out,
            "reindex: rebuilt the search index for 3 page(s) across 2 roots: handbook (1), docs (2)",
        );
        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        assert_eq!(search_total(&provider, "not corpus"), 0);
        db.close()?;
        fixture.close()?;
        Ok(())
    })
}

#[test]
fn object_reindex_uses_the_default_high_level_store_ignores_content_dir_and_closes_the_raw_store()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        with_empty_list_endpoint(|endpoint| {
            let mut config = object_config(config, endpoint);
            config.content_dir = config.data_dir.join("ignored-content");
            let mut fixture = OfflineStoreFixture::default();
            let mut operations = fixture.production_operations();
            let local_opens = Arc::new(Mutex::new(Vec::new()));
            let seen_local = Arc::clone(&local_opens);
            let open_local = operations.open_local;
            operations.open_local = Arc::new(move |inputs| {
                seen_local.lock().unwrap().push(inputs.root_name.clone());
                open_local(inputs)
            });
            let object_opens = Arc::new(AtomicUsize::new(0));
            let seen_object = Arc::clone(&object_opens);
            let open_object = operations.open_object;
            operations.open_object =
                Arc::new(move |config, ignore_rules, is_dirty, rows_at_start| {
                    seen_object.fetch_add(1, Ordering::SeqCst);
                    open_object(config, ignore_rules, is_dirty, rows_at_start)
                });
            let closes = Arc::new(AtomicUsize::new(0));
            let seen_close = Arc::clone(&closes);
            operations.close_object = Arc::new(move |store| {
                seen_close.fetch_add(1, Ordering::SeqCst);
                store.close();
                Ok(())
            });

            let out = CommandOutputCapture::default().capture_stdout(|capture| {
                assert_eq!(
                    ReindexCommand::run_with_operations(
                        &[],
                        &config,
                        &|_, store| store,
                        &capture.current(),
                        &operations,
                    )
                    .unwrap(),
                    0
                );
            });
            assert_summary(
                &out,
                &format!(
                    "reindex: rebuilt the search index for 0 page(s) under {}",
                    config.data_dir.join("mirror").display()
                ),
            );
            assert_eq!(object_opens.load(Ordering::SeqCst), 1);
            assert!(local_opens.lock().unwrap().is_empty());
            let stores = fixture.stores();
            let [store] = stores.as_slice() else {
                panic!("expected one raw OBJECT store");
            };
            assert_eq!(store.transport_state_for_test(), Some((true, true)));
            assert_eq!(closes.load(Ordering::SeqCst), 1);
            let connections = fixture.connections();
            assert!(!connections.is_empty());
            assert!(connections.iter().all(|connection| connection.is_closed()));
            assert_driver_closed(&fixture);
            fixture.close()?;
            assert_eq!(closes.load(Ordering::SeqCst), 1);
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

fn assert_driver_closed(fixture: &OfflineStoreFixture) {
    let drivers = fixture.drivers();
    let [driver] = drivers.as_slice() else {
        panic!("expected one app database driver");
    };
    assert_eq!(driver.close_count(), 1);
}

fn assert_tracked_client_closed(fixture: &OfflineStoreFixture) {
    let clients = fixture.clients();
    let [client] = clients.as_slice() else {
        panic!("expected one object client");
    };
    assert_eq!(client.close_count(), 1);
    client.assert_transport_closed();
}

#[derive(Default)]
struct CloseLocks {
    client: Arc<Mutex<Vec<&'static str>>>,
    search: Arc<Mutex<Vec<&'static str>>>,
    driver: Arc<Mutex<Vec<&'static str>>>,
}

impl CloseLocks {
    fn track(
        fixture: &OfflineStoreFixture,
        data_dir: &Path,
        parent: Stage0cParentDeadline,
    ) -> Self {
        let locks = Self::default();
        let record = |states: &Arc<Mutex<Vec<_>>>| {
            let states = Arc::clone(states);
            let data_dir = data_dir.to_owned();
            move || -> Result<(), FixtureFailure> {
                // Probe from a child so same-process lock bookkeeping cannot satisfy the assertion.
                let state = probe_data_dir_lock(&data_dir, parent, None)
                    .map_err(|error| Arc::new(error) as FixtureFailure)?;
                states.lock().unwrap().push(state);
                Ok(())
            }
        };
        fixture.on_client_close(record(&locks.client));
        fixture.on_connection_close(record(&locks.search));
        fixture.on_driver_close(record(&locks.driver));
        locks
    }

    fn assert_held_until_closed(
        &self,
        fixture: &OfflineStoreFixture,
        data_dir: &Path,
        parent: Stage0cParentDeadline,
    ) -> Result<(), CommandFixtureError> {
        assert_eq!(*self.client.lock().unwrap(), ["HELD"]);
        assert_eq!(*self.driver.lock().unwrap(), ["HELD"]);
        assert_eq!(
            *self.search.lock().unwrap(),
            vec!["HELD"; fixture.connections().len()]
        );
        assert_eq!(probe_data_dir_lock(data_dir, parent, None)?, "AVAILABLE");
        Ok(())
    }
}

#[test]
fn reindex_closes_a_raw_object_store_when_primary_decoration_fails()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        with_empty_list_endpoint(|endpoint| {
            let config = object_config(config, endpoint);
            let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
            let mut fixture = OfflineStoreFixture::default();
            let locks = CloseLocks::track(&fixture, &config.data_dir, parent);
            let mut operations = fixture.operations();
            let closes = Arc::new(AtomicUsize::new(0));
            let seen_close = Arc::clone(&closes);
            operations.close_object = Arc::new(move |store| {
                seen_close.fetch_add(1, Ordering::SeqCst);
                store.close();
                Err(io::Error::other("raw close failed").into())
            });
            let logs = LogCapture::new(Level::ERROR, Some("::reindex_command"));
            tracing::subscriber::with_default(logs.clone(), || {
                assert_eq!(
                    ReindexCommand::run_with_operations(
                        &[],
                        &config,
                        &|_, _| panic!("decoration failed"),
                        &CommandOutputCapture::default().current(),
                        &operations,
                    )
                    .unwrap(),
                    1
                );
            });
            assert_eq!(
                captured(&logs),
                [
                    ("reindex failed".into(), "decoration failed".into()),
                    ("reindex cleanup failed".into(), "raw close failed".into()),
                ]
            );
            assert_eq!(closes.load(Ordering::SeqCst), 1);
            assert_tracked_client_closed(&fixture);
            let connections = fixture.connections();
            assert!(!connections.is_empty());
            assert!(connections.iter().all(|connection| connection.is_closed()));
            assert!(
                connections
                    .iter()
                    .all(|connection| connection.close_count() == 1)
            );
            assert_driver_closed(&fixture);
            locks.assert_held_until_closed(&fixture, &config.data_dir, parent)?;

            fixture.close()?;
            assert_eq!(closes.load(Ordering::SeqCst), 1);
            assert_tracked_client_closed(&fixture);
            assert_driver_closed(&fixture);
            assert!(
                connections
                    .iter()
                    .all(|connection| connection.close_count() == 1)
            );
            Ok(())
        })
    })
}

#[test]
fn reindex_closes_a_partially_assembled_object_store_before_returning_the_construction_failure()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let config = object_config(config, "http://127.0.0.1:1");
        let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
        let mut fixture = OfflineStoreFixture::default();
        let locks = CloseLocks::track(&fixture, &config.data_dir, parent);
        let mut operations = fixture.operations();
        // Fail after acquiring the client and assembling the store, before any request is needed.
        operations.open_object =
            fixture.open_object_then_fail(|| io::Error::other("store assembly failed").into());
        let logs = LogCapture::new(Level::ERROR, Some("::reindex_command"));
        tracing::subscriber::with_default(logs.clone(), || {
            CommandOutputCapture::default().capture_stderr(|capture| {
                assert_eq!(
                    ReindexCommand::run_with_operations(
                        &[],
                        &config,
                        &|_, store| store,
                        &capture.current(),
                        &operations,
                    )
                    .unwrap(),
                    1
                );
            });
        });
        {
            let events = logs.events();
            let failure = events
                .iter()
                .find(|event| event.message == "reindex failed")
                .expect("reindex failure logged at ERROR");
            assert_eq!(failure.error, "store assembly failed");
        }
        assert_tracked_client_closed(&fixture);
        let connections = fixture.connections();
        assert!(!connections.is_empty());
        assert!(connections.iter().all(|connection| connection.is_closed()));
        assert_driver_closed(&fixture);
        locks.assert_held_until_closed(&fixture, &config.data_dir, parent)?;

        fixture.close()?;
        assert_tracked_client_closed(&fixture);
        assert_driver_closed(&fixture);
        Ok(())
    })
}

#[test]
fn reindex_closes_a_raw_store_behind_a_non_closeable_decorated_view_before_its_success_result()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        with_empty_list_endpoint(|endpoint| {
            let config = object_config(config, endpoint);
            let mut fixture = OfflineStoreFixture::default();
            let out = CommandOutputCapture::default().capture_stdout(|capture| {
                assert_eq!(
                    ReindexCommand::run_with_operations(
                        &[],
                        &config,
                        &decorate_store,
                        &capture.current(),
                        &fixture.operations(),
                    )
                    .unwrap(),
                    0
                );
            });
            assert!(out.contains("reindex: rebuilt the search index for 0 page(s)"));
            assert_tracked_client_closed(&fixture);
            let connections = fixture.connections();
            assert!(!connections.is_empty());
            assert!(connections.iter().all(|connection| connection.is_closed()));
            assert_driver_closed(&fixture);

            fixture.close()?;
            assert_tracked_client_closed(&fixture);
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

#[test]
fn reindex_retains_the_data_dir_lock_through_raw_object_search_and_driver_close()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        with_empty_list_endpoint(|endpoint| {
            let config = object_config(config, endpoint);
            let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
            let mut fixture = OfflineStoreFixture::default();
            let events = Arc::new(Mutex::new(Vec::new()));
            let observe = |resource| {
                let events = Arc::clone(&events);
                let data_dir = config.data_dir.clone();
                move || -> Result<(), FixtureFailure> {
                    let state = probe_data_dir_lock(&data_dir, parent, None)
                        .map_err(|error| Arc::new(error) as FixtureFailure)?;
                    events.lock().unwrap().push((resource, state));
                    Ok(())
                }
            };
            let search_close = observe("search-close");
            let search_seen = AtomicBool::new(false);
            fixture.on_connection_close(move || {
                if !search_seen.swap(true, Ordering::SeqCst) {
                    search_close()?;
                }
                Ok(())
            });
            fixture.on_driver_close(observe("driver-close"));
            let mut operations = fixture.operations();
            let object_close = observe("object-close");
            let close_object = operations.close_object;
            operations.close_object = Arc::new(move |store| {
                let observation = object_close();
                close_object(store)?;
                observation.map_err(Into::into)
            });

            assert_eq!(
                ReindexCommand::run_with_operations(
                    &[],
                    &config,
                    &|_, store| store,
                    &CommandOutputFixture::default().output,
                    &operations,
                )?,
                0
            );
            assert_eq!(
                *events.lock().unwrap(),
                [
                    ("object-close", "HELD"),
                    ("search-close", "HELD"),
                    ("driver-close", "HELD"),
                ]
            );
            assert_eq!(
                probe_data_dir_lock(&config.data_dir, parent, None)?,
                "AVAILABLE"
            );
            assert_search_closed(&fixture);
            assert_driver_closed(&fixture);
            fixture.close()?;
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

#[test]
fn fixture_records_an_observer_failure_after_closing_every_retained_jdbc_delegate()
-> Result<(), CommandFixtureError> {
    let data = tempfile::Builder::new()
        .prefix("pb-fixture-observer-data")
        .tempdir()?
        .keep();
    with_retained_directories(&[&data], || {
        let mut fixture = OfflineStoreFixture::default();
        let observer_failure: FixtureFailure =
            Arc::new(io::Error::other("lock observation failed"));
        // Every connection sees the same fault. The fixture should report it once.
        fixture.on_connection_close(move || Err(Arc::clone(&observer_failure)));

        let body = panic::catch_unwind(AssertUnwindSafe(|| {
            (fixture.operations().open_search)(&data.join("search.db"))
                .expect("open fixture search database")
                .close()
                .expect("close every search connection before reporting the observer failure");
            panic!("body failed");
        }))
        .unwrap_err();
        let cleanup = fixture
            .close()
            .expect_err("fixture records the observer failure");
        let [secondary] = cleanup.entries() else {
            panic!("expected one observer failure, got {cleanup:?}");
        };
        assert_eq!(
            kt::error_chain(secondary.as_ref()),
            "lock observation failed"
        );

        let mut diagnostics = Vec::new();
        let primary = panic::catch_unwind(AssertUnwindSafe(|| {
            resume_with_cleanup(body, Some(&cleanup), &mut diagnostics);
        }))
        .unwrap_err();
        assert_eq!(primary.downcast_ref::<&str>(), Some(&"body failed"));
        assert_eq!(diagnostics, b"cleanup: lock observation failed\n");
        assert_search_closed(&fixture);
        assert!(
            fixture
                .connections()
                .iter()
                .all(|connection| connection.close_count() == 1)
        );
        Ok(())
    })
}

#[test]
fn reindex_closes_the_raw_object_store_when_the_list_endpoint_refuses_hydration()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        with_list_refusal_endpoint(|endpoint, requests| {
            let config = object_config(config, endpoint);
            let mut fixture = OfflineStoreFixture::default();
            let logs = LogCapture::new(None, Some("::reindex_command"));
            let exit = tracing::subscriber::with_default(logs.clone(), || {
                ReindexCommand::run_with_operations(
                    &[],
                    &config,
                    &|_, store| store,
                    &CommandOutputFixture::default().output,
                    &fixture.operations(),
                )
            })?;
            assert_eq!(exit, 1);
            assert!(
                logs.events()
                    .iter()
                    .any(|event| event.message == "reindex failed")
            );
            assert!(requests.load(Ordering::SeqCst) > 0);
            assert_tracked_client_closed(&fixture);
            assert_search_closed(&fixture);
            assert_driver_closed(&fixture);
            fixture.close()?;
            assert_tracked_client_closed(&fixture);
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

#[test]
fn a_raw_object_close_failure_returns_status_1_and_logs_the_same_throwable()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        with_empty_list_endpoint(|endpoint| {
            let config = object_config(config, endpoint);
            let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
            let mut fixture = OfflineStoreFixture::default();
            let locks = CloseLocks::track(&fixture, &config.data_dir, parent);
            let mut operations = fixture.operations();
            operations.close_object = Arc::new(|store| {
                store.close();
                Err(io::Error::other("raw close failed").into())
            });
            let logs = LogCapture::new(Level::ERROR, Some("::reindex_command"));
            let output = CommandOutputFixture::default();
            let exit = tracing::subscriber::with_default(logs.clone(), || {
                ReindexCommand::run_with_operations(
                    &[],
                    &config,
                    &|_, store| store,
                    &output.output,
                    &operations,
                )
            })?;
            assert_eq!(exit, 1);
            let events = logs.events();
            let event = events
                .iter()
                .find(|event| event.message == "reindex failed")
                .expect("reindex failure logged at ERROR");
            assert_eq!(event.error, "raw close failed");
            drop(events);
            assert!(
                !output
                    .stdout()
                    .contains("reindex: rebuilt the search index")
            );
            assert_tracked_client_closed(&fixture);
            assert_search_closed(&fixture);
            assert_driver_closed(&fixture);
            locks.assert_held_until_closed(&fixture, &config.data_dir, parent)?;
            fixture.close()?;
            assert_tracked_client_closed(&fixture);
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

fn assert_search_closed(fixture: &OfflineStoreFixture) {
    let connections = fixture.connections();
    assert!(!connections.is_empty());
    assert!(connections.iter().all(|connection| connection.is_closed()));
}

#[test]
fn an_unavailable_extra_root_refuses_the_whole_reindex_exit_1_without_purging_its_search_rows()
-> Result<(), CommandFixtureError> {
    with_two_root_tree(|config, handbook| {
        seed_both_roots(config);
        // Removing the directory models a missing mount that configuration still accepts.
        fs::remove_file(handbook.join("onboarding.md"))?;
        fs::remove_dir(handbook)?;

        let err = CommandOutputCapture::default().capture_stderr(|capture| {
            assert_eq!(run_reindex(&[], config, capture), 1);
        });
        assert!(err.contains("root 'handbook' is not available"));
        assert!(err.contains(concat!(
            "reindex: refusing to rebuild - offline reindex requires every configured root to be available. ",
            "Restore the path(s), or remove the root(s) from the roots {} block if they are gone for good."
        )));

        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        assert_both_roots_indexed(&Fts5SearchProvider::new(Arc::clone(&db)))?;
        db.close()?;
        Ok(())
    })
}

#[test]
fn a_root_that_vanishes_mid_rebuild_past_the_preflight_aborts_before_the_swap_exit_1_leaving_the_prior_search_generation_intact_while_the_page_pass_reports_incomplete_coverage()
-> Result<(), CommandFixtureError> {
    with_two_root_tree(|config, _| {
        seed_both_roots(config);
        assert_mid_rebuild_refusal(config, &HANDBOOK);

        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        assert_both_roots_indexed(&provider)?;
        // The previous generation's handbook page is still searchable after the aborted swap.
        assert!(search_total(&provider, "onboarding") > 0);
        db.close()?;
        Ok(())
    })
}

#[test]
fn main_s_store_is_decorated_too_main_vanishing_mid_rebuild_reports_incomplete_coverage_exactly_as_an_extra_does()
-> Result<(), CommandFixtureError> {
    with_two_root_tree(|config, _| {
        seed_both_roots(config);
        // Primary is opened separately from the extras, so it needs its own decoration witness.
        assert_mid_rebuild_refusal(config, &RootName::PRIMARY);

        let db = Arc::new(SearchDb::new(&config.search_database_path())?);
        assert_both_roots_indexed(&Fts5SearchProvider::new(Arc::clone(&db)))?;
        db.close()?;
        Ok(())
    })
}

fn seed_both_roots(config: &PlainbaseConfig) {
    CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(run_reindex(&[], config, capture), 0);
    });
}

fn assert_mid_rebuild_refusal(config: &PlainbaseConfig, root: &RootName) {
    let err = CommandOutputCapture::default().capture_stderr(|capture| {
        assert_eq!(
            run_reindex_with_decorator(&[], config, &vanish_after_first_probe(root), capture),
            1
        );
    });
    assert!(err.contains(&format!(
        "root '{root}' went away while it was being indexed"
    )));
    assert!(err.contains("page pass covers 1 of 2 configured root(s)"));
    assert!(err.contains("previous search generation is unchanged"));
    assert!(err.contains("page pass may already have updated content or application metadata"));
}

fn assert_both_roots_indexed(provider: &Fts5SearchProvider) -> Result<(), StoreError> {
    let indexed = provider.indexed_state()?;
    assert_eq!(
        indexed.keys().map(|key| &key.root).collect::<IndexSet<_>>(),
        IndexSet::from([&RootName::PRIMARY, &*HANDBOOK])
    );
    Ok(())
}

#[test]
fn criterion_14_a_running_server_s_data_dir_lock_makes_reindex_refuse_with_exit_1_and_write_nothing()
-> Result<(), CommandFixtureError> {
    with_reindex_tree(|config| {
        let lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)?
            .expect("fresh data directory lock");
        let err = CommandOutputCapture::default().capture_stderr(|capture| {
            assert_eq!(run_reindex(&[], config, capture), 1);
        });
        assert!(err.contains(&format!(
            "a Plainbase server is holding {}",
            config.data_dir.display()
        )));
        assert!(err.contains("POST /api/v1/admin/reindex"));
        // The lock is checked before opening the search engine underneath a running server.
        assert!(!config.search_database_path().try_exists()?);
        lock.release()?;

        CommandOutputCapture::default().capture_stdout(|capture| {
            assert_eq!(run_reindex(&[], config, capture), 0);
        });
        Ok(())
    })
}
