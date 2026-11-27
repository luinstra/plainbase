//! Port of `frameworks/koin/ContentModuleWiringTest.kt`.
//!
//! Uses the real composition functions so a missing store alias or an eager history path is visible here.
//! Preparing the wiring leaves the database unopened. Only tests that need it open it explicitly.

#[path = "support/command.rs"]
pub mod command;

use std::cell::Cell;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{
    RootBootInputs, RootBootPreparationError, SelectedHistory, ServerOpeners,
    prepare_root_boot_inputs,
};
use plainbase_cli::{
    ContentModule, ContentModuleError, HistoryModule, RepositoryModule, ServingGitBundleDr,
    content_module, content_stores, create_content_module, create_git_bundle_dr,
    create_repository_module, history_module,
};
use plainbase_config::{
    ConfigLoader, PlainbaseConfig, RootsConfig, RootsOrigin, StorageBackend, StorageConfig,
};
use plainbase_domain::content::{ContentStore, TreePath};
use plainbase_domain::history::HistoryProvider;
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{Stage, StoreError, Supersession};
use plainbase_domain::root::{
    BindingEpoch, BindingRef, HistoryMode, Root, RootBackend, RootName, RootedPageId, RootedPath,
};
use plainbase_lifecycle::{Closer, Phase, ServerResources};
use plainbase_objectstore::{
    ObjectContentStoreFactory, ObjectDirtyCheck, ObjectStoreClient, RowsAtStartProvider,
    S3ObjectClient,
};
use plainbase_store::sqldelight::{AppDb, DatabaseFactory};
use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

const WIRING_BYTES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/content_module_wiring/wiring.md"
));

pub fn object_config(
    data_dir: &Path,
    git_enabled: Option<bool>,
    endpoint: Option<&str>,
) -> PlainbaseConfig {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/content_module_wiring/object-config.tsv"
    ));
    assert_eq!(fixture.lines().count(), 1);
    let fields: Vec<_> = fixture.trim_end().split('\t').collect();
    let [default_endpoint, bucket, access_key, secret_key] = fields.as_slice() else {
        panic!("expected the endpoint, bucket and two keys in the object fixture");
    };
    let env = IndexMap::from([("DATA_DIR".to_owned(), data_dir.to_str().unwrap().to_owned())]);
    let mut config = ConfigLoader::from_env(&env, &std::env::current_dir().unwrap()).unwrap();
    config.data_dir = data_dir.to_owned();
    config.storage = StorageConfig {
        backend: StorageBackend::Object,
        endpoint: Some(endpoint.unwrap_or(default_endpoint).to_owned()),
        bucket: Some((*bucket).to_owned()),
        access_key_id: Some((*access_key).to_owned()),
        secret_access_key: Some((*secret_key).to_owned()),
        ..StorageConfig::default()
    };
    config.git.enabled = git_enabled;
    config
}

#[derive(Debug)]
pub struct PreparedModules<'a> {
    config: &'a PlainbaseConfig,
    openers: ServerOpeners,
    pub inputs: RootBootInputs,
    pub history: HistoryModule,
}

impl PreparedModules<'_> {
    pub fn repositories(
        &self,
        owner: &mut ServerResources,
    ) -> Result<RepositoryModule, StoreError> {
        create_repository_module(self.config, owner, &*self.openers.open_driver, AppDb::close)
    }

    pub fn content(
        &self,
        repositories: &RepositoryModule,
        owner: &mut ServerResources,
    ) -> Result<ContentModule, ContentModuleError> {
        content_module(
            self.config,
            &self.inputs,
            repositories.content_repositories(),
            &*self.openers.open_object,
            owner,
        )
    }
}

pub fn prepared_modules(config: &PlainbaseConfig, openers: ServerOpeners) -> PreparedModules<'_> {
    let inputs = prepare_root_boot_inputs(
        config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .unwrap();
    let history = history_module(&inputs.history);
    PreparedModules {
        config,
        openers,
        inputs,
        history,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum QueryRead {
    Epoch,
    Bindings,
}

thread_local! {
    static ROWS_WINDOW: Cell<Option<Vec<QueryRead>>> = const { Cell::new(None) };
}

/// Opens the real app database with a trace on each pooled connection.
pub fn open_observing_driver(path: &Path) -> Result<AppDb, StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| StoreError::caused_by(error.to_string(), error))?;
    }
    let path = path.to_owned();
    DatabaseFactory::migrate_or_close(AppDb::new(
        move || {
            let mut connection = Connection::open(&path)?;
            connection.trace_v2(TraceEventCodes::SQLITE_TRACE_PROFILE, Some(observe_query))?;
            Ok(connection)
        },
        Duration::from_millis(3000),
    ))
    .map_err(|error| StoreError::caused_by(error.to_string(), error))
}

fn observe_query(event: TraceEvent<'_>) {
    let TraceEvent::Profile(statement, _) = event else {
        return;
    };
    ROWS_WINDOW.with(|window| {
        let Some(mut reads) = window.take() else {
            return;
        };
        let normalized = statement
            .sql()
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_uppercase();
        if ["ROOT_OBSERVATION", "OBSERVATION_ID", "BINDING_EPOCH"]
            .into_iter()
            .all(|name| normalized.contains(name))
        {
            reads.push(QueryRead::Epoch);
        } else if normalized.contains("FROM ID_MAP") {
            reads.push(QueryRead::Bindings);
        }
        window.set(Some(reads));
    });
}

pub fn observe_reads<T>(read: impl FnOnce() -> T) -> (T, Vec<QueryRead>) {
    struct RestoreWindow(Option<Vec<QueryRead>>);

    impl Drop for RestoreWindow {
        fn drop(&mut self) {
            let _ = ROWS_WINDOW.try_with(|window| window.set(self.0.take()));
        }
    }

    let _restore = RestoreWindow(ROWS_WINDOW.replace(Some(Vec::new())));
    let result = read();
    (
        result,
        ROWS_WINDOW
            .take()
            .expect("query observation window is open"),
    )
}

pub fn with_temp_data_dir<T>(run: impl FnOnce(&Path) -> T) -> T {
    let dir = tempfile::Builder::new()
        .prefix("plainbase-content-module-wiring")
        .tempdir()
        .unwrap();
    run(dir.path())
}

fn local_config(data_dir: &Path, content: Option<&Path>) -> PlainbaseConfig {
    let mut env = IndexMap::from([("DATA_DIR".to_owned(), data_dir.to_str().unwrap().to_owned())]);
    if let Some(content) = content {
        env.insert(
            "CONTENT_DIR".to_owned(),
            content.to_str().unwrap().to_owned(),
        );
    }
    ConfigLoader::from_env(&env, &std::env::current_dir().unwrap()).unwrap()
}

fn with_owner<T>(run: impl FnOnce(&mut ServerResources) -> T) -> T {
    let mut owner = ServerResources::new();
    let result = catch_unwind(AssertUnwindSafe(|| run(&mut owner)));
    let report = owner.shutdown();
    let value = result.unwrap_or_else(|panic| resume_unwind(panic));
    assert!(
        report.is_clean(),
        "cleanup failures: {:?}",
        report.failures()
    );
    value
}

fn acquire_bundle(
    config: &PlainbaseConfig,
    modules: &PreparedModules<'_>,
    content: &ContentModule,
    owner: &mut ServerResources,
) -> Arc<ServingGitBundleDr> {
    create_git_bundle_dr(
        config,
        &modules.inputs.history,
        Arc::clone(&content.object.as_ref().unwrap().store),
        owner,
        |_| Ok(()),
        |dr| dr.close().map_err(Into::into),
    )
    .unwrap()
}

#[test]
fn the_production_module_set_resolves_content_store_to_local_content_store_in_local_mode() {
    with_temp_data_dir(|base| {
        let content_dir = base.join("content");
        fs::create_dir(&content_dir).unwrap();
        let config = local_config(&base.join("state"), Some(&content_dir));
        let modules = prepared_modules(&config, ServerOpeners::default());
        let stores = content_stores(&modules.inputs, config.storage.backend, || {
            panic!("LOCAL wiring opened the object store")
        })
        .unwrap();
        let local: Arc<dyn ContentStore> = modules.inputs.local_stores[&RootName::PRIMARY].clone();
        assert!(Arc::ptr_eq(stores.get(&RootName::PRIMARY).unwrap(), &local));
        modules.history.providers.primary().unwrap();
    });
}

#[test]
fn prepared_local_store_history_and_availability_retain_identity_after_koin_registration() {
    with_temp_data_dir(|data_dir| {
        let config = local_config(data_dir, None);
        let modules = prepared_modules(&config, ServerOpeners::default());
        with_owner(|owner| {
            let repositories =
                plainbase_cli::runtime::ContentRepositories::new(Arc::new(AppDb::new(
                    || panic!("resolving the prepared LOCAL inputs opened a database connection"),
                    Duration::from_secs(3),
                )));
            let content = content_module(
                &config,
                &modules.inputs,
                &repositories,
                &*modules.openers.open_object,
                owner,
            )
            .unwrap();
            let local: Arc<dyn ContentStore> =
                modules.inputs.local_stores[&RootName::PRIMARY].clone();
            assert!(Arc::ptr_eq(
                &content.availability,
                &modules.inputs.availability
            ));
            assert!(Arc::ptr_eq(
                content.stores.get(&RootName::PRIMARY).unwrap(),
                &local
            ));
            let prepared = modules.inputs.history.by_root[&RootName::PRIMARY].provider();
            assert!(Arc::ptr_eq(
                modules.history.providers.primary().unwrap(),
                &prepared
            ));
        });
    });
}

#[test]
fn storage_backend_object_resolves_content_store_to_the_hybrid_history_provider_resolves_without_constructing_the_dead_content_dir_local_content_store_the_r9_boot_trap_this_test_guards()
 {
    with_temp_data_dir(|data_dir| {
        let config = object_config(data_dir, None, None);
        let modules = prepared_modules(
            &config,
            ServerOpeners {
                open_local: Arc::new(|_| panic!("OBJECT wiring opened a LOCAL store")),
                ..ServerOpeners::default()
            },
        );
        with_owner(|owner| {
            let repositories = modules.repositories(owner).unwrap();
            let content = modules.content(&repositories, owner).unwrap();
            let object: Arc<dyn ContentStore> = content.object.as_ref().unwrap().store.clone();
            assert!(Arc::ptr_eq(
                content.stores.get(&RootName::PRIMARY).unwrap(),
                &object
            ));
            assert!(!modules.history.providers.primary().unwrap().enabled());
        });
    });
}

#[test]
fn object_mode_explicit_git_enabled_true_resolves_a_real_git_cli_history_provider_over_the_mirror_whose_gate_check_passes_when_git_is_present_c5_bound_decision_1_replaces_the_c4_refusal()
 {
    with_temp_data_dir(|data_dir| {
        let config = object_config(data_dir, Some(true), None);
        let modules = prepared_modules(&config, ServerOpeners::default());
        let SelectedHistory::Git(provider) = &modules.inputs.history.by_root[&RootName::PRIMARY]
        else {
            panic!("expected the Git history adapter");
        };
        let provider: Arc<dyn HistoryProvider> = provider.clone();
        let history = modules.history.providers.primary().unwrap();
        assert!(Arc::ptr_eq(history, &provider));
        assert!(history.enabled());
        // The binary probe succeeds before the mirror or its callbacks are available.
        history.gate_check().unwrap();
    });
}

#[test]
fn object_history_provider_and_bundle_dr_share_the_prepared_locks() {
    with_temp_data_dir(|data_dir| {
        let config = object_config(data_dir, Some(true), None);
        let modules = prepared_modules(&config, ServerOpeners::default());
        with_owner(|owner| {
            let repositories = modules.repositories(owner).unwrap();
            let content = modules.content(&repositories, owner).unwrap();
            let bundle = acquire_bundle(&config, &modules, &content, owner);
            let SelectedHistory::Git(provider) =
                &modules.inputs.history.by_root[&RootName::PRIMARY]
            else {
                panic!("expected the Git history adapter");
            };
            let prepared_provider: Arc<dyn HistoryProvider> = provider.clone();
            assert!(Arc::ptr_eq(
                modules.history.providers.primary().unwrap(),
                &prepared_provider
            ));

            let prepared = modules.inputs.history.object_locks.get().unwrap();
            assert!(Arc::ptr_eq(
                provider.repo_write_monitor().unwrap(),
                &prepared.repo_write
            ));
            let bundle_locks = bundle.locks();
            assert!(Arc::ptr_eq(&bundle_locks.repo_write, &prepared.repo_write));
            assert!(Arc::ptr_eq(&bundle_locks.ship, &prepared.ship));

            let registered = modules.history.object_locks();
            assert!(Arc::ptr_eq(&registered.repo_write, &prepared.repo_write));
            assert!(Arc::ptr_eq(&registered.ship, &prepared.ship));
        });
    });
}

#[test]
fn an_omitted_required_local_extra_fails_by_root_instead_of_aliasing_the_primary() {
    with_temp_data_dir(|data_dir| {
        let primary_dir = data_dir.join("primary");
        let extra_dir = data_dir.join("extra");
        fs::create_dir(&primary_dir).unwrap();
        fs::create_dir(&extra_dir).unwrap();
        let extra = RootName::require("extra").unwrap();
        let mut config = local_config(data_dir, None);
        config.content_dir = primary_dir.clone();
        config.roots = RootsConfig::of(
            vec![
                Root::new(
                    RootName::PRIMARY,
                    RootBackend::Local { path: primary_dir },
                    true,
                    HistoryMode::Off,
                ),
                Root::new(
                    extra.clone(),
                    RootBackend::Local { path: extra_dir },
                    true,
                    HistoryMode::Off,
                ),
            ],
            RootsOrigin::Explicit,
            true,
            IndexSet::new(),
        )
        .unwrap()
        .into();
        assert_missing_local_store(&config, &extra, "root 'extra'");
    });
}

#[test]
fn an_omitted_required_local_primary_fails_with_the_named_missing_input() {
    with_temp_data_dir(|data_dir| {
        assert_missing_local_store(
            &local_config(data_dir, None),
            &RootName::PRIMARY,
            "no prepared LOCAL store for root 'docs'",
        );
    });
}

fn assert_missing_local_store(config: &PlainbaseConfig, root: &RootName, message: &str) {
    let mut modules = prepared_modules(config, ServerOpeners::default());
    assert!(modules.inputs.local_stores.shift_remove(root).is_some());
    let error = content_stores(&modules.inputs, config.storage.backend, || {
        panic!("LOCAL wiring opened the object store")
    })
    .unwrap_err();
    assert!(matches!(
        &error,
        ContentModuleError::PreparedStore(RootBootPreparationError::MissingLocalStore(name)) if name == root
    ));
    let chain = kt::error_chain(&error);
    assert!(chain.contains(message), "{chain}");
}

#[test]
fn object_mode_resolves_the_lazy_dr_bundle_and_the_no_op_write_history_adapter_through_production_wiring()
 {
    with_temp_data_dir(|data_dir| {
        let config = object_config(data_dir, None, None);
        let modules = prepared_modules(&config, ServerOpeners::default());
        with_owner(|owner| {
            let repositories = modules.repositories(owner).unwrap();
            let content = modules.content(&repositories, owner).unwrap();
            let _bundle: Arc<ServingGitBundleDr> =
                acquire_bundle(&config, &modules, &content, owner);
            assert_eq!(
                modules
                    .history
                    .write_hook
                    .commit(
                        &RootName::PRIMARY,
                        &TreePath::require("wiring.md").unwrap(),
                        WIRING_BYTES.as_bytes(),
                        None,
                        None,
                    )
                    .unwrap(),
                None
            );
        });
    });
}

#[test]
fn the_private_object_worker_joins_between_disaster_recovery_and_discussion_database() {
    thread_local! {
        static WORKER_LIFETIME: Arc<()> = Arc::new(());
    }

    with_temp_data_dir(|data_dir| {
        let config = object_config(data_dir, Some(true), None);
        let modules = prepared_modules(&config, ServerOpeners::default());
        let worker = Arc::new(OnceLock::new());
        let phases = Arc::new(Mutex::new(Vec::new()));

        let store_alias = with_owner(|owner| {
            let repositories = modules.repositories(owner).unwrap();
            let record_object = Arc::clone(&phases);
            let observed_worker = Arc::clone(&worker);
            let content = create_content_module(
                &config,
                &modules.inputs,
                repositories.content_repositories(),
                &move |config, ignore_rules, is_dirty, rows_at_start| {
                    ObjectContentStoreFactory::build_with_client(
                        config,
                        |config, io| {
                            // The marker lives on the worker OS thread, past the end of this task.
                            let lifetime = io.run(async {
                                tokio::spawn(async {
                                    assert_eq!(
                                        thread::current().name(),
                                        Some("plainbase-object-io")
                                    );
                                    WORKER_LIFETIME.with(Arc::downgrade)
                                })
                                .await
                                .unwrap()
                            });
                            observed_worker.set(lifetime).unwrap();
                            let client: Arc<dyn ObjectStoreClient> =
                                Arc::new(S3ObjectClient::new(config, io)?);
                            Ok(client)
                        },
                        |client, io| {
                            ObjectContentStoreFactory::build_store(
                                client,
                                io,
                                config,
                                ignore_rules,
                                is_dirty,
                                rows_at_start,
                            )
                            .map_err(Into::into)
                        },
                    )
                    .map(Arc::new)
                },
                move |store| {
                    record_object.lock().unwrap().push(Phase::ObjectTransport);
                    store.close();
                    Ok(())
                },
                owner,
            )
            .unwrap();
            let store = Arc::clone(&content.object.as_ref().unwrap().store);
            let worker = worker.get().unwrap();
            assert!(
                worker.upgrade().is_some(),
                "object worker must start before teardown"
            );

            let dr_worker = worker.clone();
            let record_dr = Arc::clone(&phases);
            create_git_bundle_dr(
                &config,
                &modules.inputs.history,
                Arc::clone(&store),
                owner,
                |_| Ok(()),
                move |dr| {
                    dr.close()?;
                    assert!(
                        dr_worker.upgrade().is_some(),
                        "DR finished after the worker exited"
                    );
                    record_dr.lock().unwrap().push(Phase::DisasterRecovery);
                    Ok(())
                },
            )
            .unwrap();

            let db_worker = worker.clone();
            let record_db = Arc::clone(&phases);
            owner.own(
                Phase::DiscussionDatabase,
                Phase::DiscussionDatabase.label(),
                Closer::new(move || {
                    assert!(
                        db_worker.upgrade().is_none(),
                        "discussion database closer entered with object worker still alive"
                    );
                    record_db.lock().unwrap().push(Phase::DiscussionDatabase);
                    Ok(())
                }),
            );
            store
        });
        assert_eq!(
            *phases.lock().unwrap(),
            [
                Phase::DisasterRecovery,
                Phase::ObjectTransport,
                Phase::DiscussionDatabase
            ]
        );
        drop(store_alias);
    });
}

#[test]
fn object_mode_snapshots_the_real_durable_rows_and_binding_epoch_at_the_list_boundary() {
    command::with_empty_list_endpoint(|endpoint| {
        with_temp_data_dir(|data_dir| {
            let config = object_config(data_dir, None, Some(endpoint));
            let dirty_check = Arc::new(OnceLock::<Arc<ObjectDirtyCheck>>::new());
            let read_orders = Arc::new(Mutex::new(Vec::new()));
            let defaults = ServerOpeners::default();
            let openers = ServerOpeners {
                open_driver: Arc::new(open_observing_driver),
                open_object: Arc::new({
                    let dirty_check = Arc::clone(&dirty_check);
                    let read_orders = Arc::clone(&read_orders);
                    move |config, rules, is_dirty, rows| {
                        dirty_check
                            .set(Arc::clone(&is_dirty))
                            .unwrap_or_else(|_| panic!("object opened twice"));
                        let read_orders = Arc::clone(&read_orders);
                        let observed: Arc<RowsAtStartProvider> = Arc::new(move || {
                            let (snapshot, reads) = observe_reads(|| rows());
                            read_orders.lock().unwrap().push(reads);
                            snapshot
                        });
                        (defaults.open_object)(config, rules, is_dirty, observed)
                    }
                }),
                ..ServerOpeners::default()
            };
            let modules = prepared_modules(&config, openers);
            with_owner(|owner| {
                let repositories = modules.repositories(owner).unwrap();
                let content = modules.content(&repositories, owner).unwrap();
                let object = content.object.as_ref().unwrap();
                let is_dirty = dirty_check.get().unwrap();
                let repos = repositories.content_repositories();
                let fixture = include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/content_module_wiring/list-rows.tsv"
                ));
                let parse = |line: &str| {
                    let (path, id) = line.split_once('\t').unwrap();
                    (
                        TreePath::require(path).unwrap(),
                        PageId::require(id).unwrap(),
                    )
                };
                let cases: Vec<_> = fixture.lines().map(parse).collect();
                let [
                    (path, id),
                    (dirty_path_a, dirty_id_a),
                    (dirty_path_b, dirty_id_b),
                    (second_path, second_id),
                ] = cases.as_slice()
                else {
                    panic!("expected two bindings and two dirty rows");
                };
                let root = RootName::PRIMARY;
                let rooted = |path: &TreePath| RootedPath {
                    root: root.clone(),
                    path: path.clone(),
                };
                let rooted_id = |id| RootedPageId {
                    root: root.clone(),
                    id,
                };

                assert!(object.dirty_paths().unwrap().is_empty());
                assert!(!is_dirty(dirty_path_b).unwrap());
                repos
                    .dirty_pages
                    .mark(*dirty_id_a, &rooted(dirty_path_a), "hash-a", Stage::Writing)
                    .unwrap();
                assert_eq!(
                    object.dirty_paths().unwrap(),
                    IndexSet::from([dirty_path_a.clone()])
                );
                repos.dirty_pages.clear(&rooted_id(*dirty_id_a)).unwrap();
                assert!(object.dirty_paths().unwrap().is_empty());
                repos
                    .dirty_pages
                    .mark(*dirty_id_b, &rooted(dirty_path_b), "hash-b", Stage::Writing)
                    .unwrap();
                assert!(is_dirty(dirty_path_b).unwrap());
                repos.dirty_pages.clear(&rooted_id(*dirty_id_b)).unwrap();
                assert!(!is_dirty(dirty_path_b).unwrap());

                let mut expected_rows = IndexSet::new();
                let mut expected_reads = Vec::new();
                for (number, (path, id)) in [(path, id), (second_path, second_id)]
                    .into_iter()
                    .enumerate()
                {
                    repos.retirements.observation(&root).unwrap();
                    repos
                        .id_map
                        .bind(&rooted(path), *id, false, &Supersession::none())
                        .unwrap();
                    let expected_epoch = repos.retirements.binding_epoch(&root).unwrap();
                    assert_eq!(expected_epoch, BindingEpoch::new([1, 2][number]));

                    object.store.poll_once(|_| Ok(())).unwrap();

                    let manifest = object
                        .store
                        .latest_manifest()
                        .expect("LIST did not publish a manifest");
                    expected_rows.insert(BindingRef {
                        path: path.clone(),
                        id: *id,
                    });
                    assert_eq!(manifest.rows_at_start, expected_rows);
                    assert_eq!(manifest.binding_epoch, expected_epoch);
                    expected_reads.push(vec![QueryRead::Epoch, QueryRead::Bindings]);
                    assert_eq!(*read_orders.lock().unwrap(), expected_reads);
                }
            });
        });
        Ok(())
    })
    .unwrap();
}
