//! Boots, serves and tears down one configured server application.

use std::error::Error;
use std::fmt;
use std::io;
use std::net::{Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use indexmap::{IndexMap, IndexSet};
use plainbase_config::{
    AuthMode, ConfigBootInspectionError, ConfigBootInspector, ConfigValuePolicy, PlainbaseConfig,
    StorageBackend, TransportSecurityPolicy,
};
use plainbase_domain::compat;
use plainbase_domain::compat::Clock as _;
use plainbase_domain::content::{ContentStore, WatchCallbacks, WatchCoverage, WatchHandle};
use plainbase_domain::discussion::{DiscussionId, DiscussionWatchSink};
use plainbase_domain::history::{HistoryProvider, HistoryProviders};
use plainbase_domain::repository::NoRetirements;
use plainbase_domain::root::{
    BindingStatus, BootRefusal, DetachedRoots, Kind, ObservationEpoch, Root, RootAvailability,
    RootConvergence, RootName, RootRegistry, UnavailableCause, Verdict,
};
use plainbase_domain::service::{
    ContentWriteMonitor, DiscussionReparseExecutor, RebuildScheduler, RootStoreError,
};
use plainbase_fs::{DataDirLock, DiscussionWatcher, Marker, absolute_normalized, epoch_eligible};
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{
    HTTP_STOP_BOUND_MILLIS, HttpFailure, HttpServer, HttpStartError, http_runtime,
};
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_lifecycle::{
    CleanupDomain, CleanupReport, Closer, LifecycleFailure, Phase, ServerResources, StopLatch,
};
use plainbase_objectstore::ObjectStoreBuildError;
use plainbase_protocol::wire_double_text;

use crate::cli::{CommandOutput, CommandOutputError};
use crate::lifecycle::{GitMaintenanceTasks, ServerRunControl, own_maintenance};
use crate::runtime::{
    BootRootSignalsError, IndexRuntimeInputs, ObjectHistoryCallbacks, ObservedIndexInputs,
    RootBootInputs, RootBootPreparationError, RootBootProbe, RootHistorySelection, ServerOpeners,
    prepare_root_boot_inputs,
};
use crate::{
    ContentModule, ContentModuleError, DiscussionListeners, RestModuleInputs, ServingDependencies,
    checkpoint_module, create_content_module, create_git_bundle_dr, create_repository_module,
    create_rest_module, create_search_module, discussion_module, history_module, index_module,
    index_support, proxy_csrf_for_serving, security_module, serving_absence,
};

type BoxError = Box<dyn Error + Send + Sync>;

/// The source that decides which failure is delivered to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunFailureSource {
    Boot,
    Engine,
    Cleanup,
}

/// The server's outcome after all its resources and engine work have joined.
#[derive(Debug)]
pub struct RunOutcome {
    pub report: CleanupReport,
    pub primary: Option<(RunFailureSource, LifecycleFailure)>,
    pub boot_refused: bool,
    /// Filled by the process boundary from the closed signal intake.
    pub armed_signal: Option<i32>,
}

#[must_use]
pub fn exit_code(outcome: &RunOutcome) -> i32 {
    outcome.armed_signal.map_or_else(
        || {
            i32::from(
                outcome.boot_refused || !outcome.report.is_clean() || outcome.primary.is_some(),
            )
        },
        |signo| 128 + signo,
    )
}

/// Boots and serves one configured application with ordered teardown, even on boot failure.
pub fn run_server(
    config: &PlainbaseConfig,
    output: &dyn CommandOutput,
    openers: &ServerOpeners,
    control: ServerRunControl,
) -> RunOutcome {
    let control = Arc::new(control);
    run_owned_server(|resources, engine| {
        let maintenance = own_maintenance(resources, GitMaintenanceTasks::new());
        // Gate warnings precede later refusals, and the gate opens no app state.
        consume_config_boot_gate(config, output)?;
        let boot = prepare_root_boot_inputs(config, &*openers.open_local, maintenance).map_err(
            |error| -> BoxError {
                match error {
                    RootBootPreparationError::OpenLocal(error) => Box::new(error),
                    error => Box::new(error),
                }
            },
        )?;
        consume_root_boot_gate(config, &boot, output)?;
        (control.on_boot_availability)(&boot.availability);
        let primary = &boot.registry.primary().name;
        let history = boot
            .history
            .by_root
            .get(primary)
            .ok_or_else(|| format!("no history provider for root '{primary}'"))?;
        if let Some(warning) = object_mode_git_disabled_warning(config, history.provider().as_ref())
        {
            tracing::warn!("{warning}");
        }

        // Ordinary serve follows an existing state-directory symlink. The lock protects its target.
        let lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)?.ok_or_else(|| {
            refuse_serve(output, &format!(
                "another Plainbase process is holding {} - stop it before starting a second instance",
                config.data_dir.display()
            ))
        })?;
        resources.own(
            Phase::DataDirLock,
            Phase::DataDirLock.label(),
            Closer::new(move || Ok(lock.release()?)),
        );
        // Opening SQLite may migrate it. Every stateful constructor follows lock acquisition.
        let close_driver = Arc::clone(&control);
        let repositories =
            create_repository_module(config, resources, &*openers.open_driver, move |db| {
                (close_driver.close_driver)(db)
            })?;
        if let Some(observe) = &control.on_app_database_acquired {
            observe(repositories.database());
        }
        let records = repositories.content_repositories();
        let close_object = Arc::clone(&control);
        let content = create_content_module(
            config,
            &boot,
            records,
            &*openers.open_object,
            move |store| (close_object.close_object)(store),
            resources,
        )
        .map_err(|error| -> BoxError {
            match error {
                ContentModuleError::Object(ObjectStoreBuildError::Client(error)) => Box::new(error),
                error => Box::new(error),
            }
        })?;
        let histories = history_module(&boot.history);
        let configured = boot
            .registry
            .roots()
            .iter()
            .map(|root| root.name.clone())
            .collect();
        if let Some(refusal) = detached_roots_refusal(&records.id_map.roots()?, &configured) {
            return Err(refuse_serve(output, &refusal).into());
        }
        // The ID map guard needs only app state and runs before touching the bucket or mirror.
        hydrate_object_mode(config, &boot, &content, output, &control, resources)?;

        let now = compat::SystemClock.now();
        repositories.sessions.prune(now)?;
        repositories.setup_tokens.prune(now)?;
        let proxy_csrf = proxy_csrf_for_serving(&repositories)?;
        if config.auth.mode == AuthMode::Builtin && repositories.users.count_enabled_admins()? == 0
        {
            tracing::warn!(
                "Setup required: run `plainbase admin setup-token` to mint the first-admin bootstrap token"
            );
        }
        // Prepare before history reads can walk up to an unrelated ancestor repository.
        prepare_histories(
            config,
            &boot.registry,
            &histories.providers,
            &boot.history,
            &boot.availability,
            output,
        )?;

        let registry = Arc::new(boot.registry);
        let support = index_support(records)?;
        let frontmatter_parser = Arc::clone(&support.frontmatter_parser);
        let citations = support.citations;
        let dependencies = ServingDependencies::new(
            config,
            &repositories,
            &registry,
            &boot.policies,
            &support.id_provider,
        );
        let close_search = Arc::clone(&control);
        let search = create_search_module(
            config,
            resources,
            Arc::clone(&support.id_map),
            boot.policies.clone(),
            &*openers.open_search,
            move |db| (close_search.close_search)(db),
        )?;
        if let Some(observe) = &control.on_search_database_acquired {
            observe(&search.database);
        }
        let checkpoint = checkpoint_module(Arc::clone(&support.checkpoint));
        let listeners = DiscussionListeners::default();
        let index = index_module(
            IndexRuntimeInputs {
                registry: Arc::clone(&registry),
                policies: boot.policies,
                stores: content.stores,
                support,
                retirements: Arc::clone(&records.retirements),
                search_indexer: Some(Arc::clone(&search.indexer)),
            },
            ObservedIndexInputs {
                histories: boot
                    .history
                    .by_root
                    .iter()
                    .map(|(root, history)| (root.clone(), history.provider()))
                    .collect(),
                availability: Arc::clone(&content.availability),
                convergence: Arc::clone(&content.convergence),
                limbo: content.limbo,
                epochs: Arc::clone(&content.epoch),
                bindings: content.binding_latch,
                listeners: vec![listeners.publication_listener()],
                page_listeners: vec![listeners.page_reindex_listener()],
            },
            Some(checkpoint),
            None,
        )?;
        let scheduler = (control.create_scheduler)(Arc::clone(&index.builder))?;
        let owned_scheduler = Arc::clone(&scheduler);
        resources.own(
            Phase::Scheduler,
            "rebuild scheduler",
            Closer::new(move || owned_scheduler.close()),
        );
        let discussion = discussion_module(
            config,
            Arc::clone(&registry),
            Arc::clone(&content.availability),
            histories.providers,
            Arc::new(ContentWriteMonitor::default()),
            dependencies,
            resources,
        )?;
        discussion.run_boot()?;
        let reparse = discussion.start_reparse_executor(&listeners, resources)?;
        let absence = serving_absence(&repositories, &index);
        listeners.start_precompute(&discussion, &index, Arc::clone(&absence), resources)?;

        // Register watchers before the full scan so intervening changes schedule a follow-up pass.
        let available = content.availability.current();
        let mut watcher_count = 0;
        for root in registry
            .roots()
            .iter()
            .filter(|root| available.is_available(&root.name))
        {
            (control.on_watcher_registration)(&root.name);
            let store = index.stores.get(&root.name)?;
            start_content_watcher(
                root,
                store.as_ref(),
                &index,
                &scheduler,
                &control,
                resources,
            )?;
            watcher_count += 1;
        }
        start_discussion_watcher(
            &registry,
            &content.availability,
            &reparse,
            &config.data_dir,
            resources,
        )?;

        let credentials = security_module(Arc::clone(&repositories.api_tokens));
        serve_route_parts(
            RestModuleInputs {
                config,
                repositories: &repositories,
                credentials: &credentials,
                index,
                search: &search,
                frontmatter_parser,
                citations,
                write_history: histories.write_hook,
                absence,
                discussion: &discussion,
                proxy_csrf,
            },
            resources,
            engine,
            &control,
            watcher_count + 1,
        )
    })
}

fn start_content_watcher(
    root: &Root,
    store: &dyn ContentStore,
    index: &plainbase_guard::ObservedIndexRuntime,
    scheduler: &Arc<RebuildScheduler>,
    control: &Arc<ServerRunControl>,
    resources: &mut ServerResources,
) -> Result<(), BoxError> {
    let scheduler = Arc::clone(scheduler);
    let mut callbacks = WatchCallbacks::new(move |_| scheduler.schedule());
    let availability = Arc::clone(&index.availability);
    let name = root.name.clone();
    callbacks.on_failure = Box::new(move |error| {
        tracing::error!(error = %compat::error_chain(&error), "the watcher for root '{name}' died; marking it unavailable");
        availability.mark_unavailable(&name, UnavailableCause::WatcherFailed);
        Ok(())
    });
    let convergence = Arc::clone(&index.convergence);
    let name = root.name.clone();
    callbacks.on_coverage = Box::new(move |coverage| {
        convergence.record(&name, coverage == WatchCoverage::Whole);
        Ok(())
    });
    let epochs = Arc::clone(&index.epochs);
    let name = root.name.clone();
    callbacks.on_break = Box::new(move |cause| Ok(epochs.broke(&name, cause)?));

    if root.local_path().is_some_and(epoch_eligible) {
        let epochs = Arc::clone(&index.epochs);
        let name = root.name.clone();
        // observing changes the in-memory state before its fallible durable revoke.
        resources.own(
            Phase::Watchers,
            format!("observation for {name}"),
            Closer::new(move || Ok(epochs.stop_observing(&name)?)),
        );
        index.epochs.observing(&root.name)?;
    }

    let watcher: Arc<dyn WatchHandle> = store.watch(callbacks)?.into();
    let owned = Arc::clone(&watcher);
    let name = root.name.clone();
    let close = Arc::clone(control);
    resources.own(
        Phase::Watchers,
        format!("watcher for {name}"),
        Closer::new(move || (close.close_watcher)(owned.as_ref())),
    );
    (control.on_watcher_acquired)(&root.name, watcher.as_ref());
    Ok(())
}

/// Contains the owned boot and serve body, drains everything, then collects the waiting engine's result.
pub fn run_owned_server(
    boot_and_serve: impl FnOnce(
        &mut ServerResources,
        &mut Option<Arc<HttpServer>>,
    ) -> Result<(), BoxError>,
) -> RunOutcome {
    let mut resources = ServerResources::new();
    let mut engine = None;
    let sink = resources.failure_sink();
    let boot = catch_unwind(AssertUnwindSafe(|| {
        boot_and_serve(&mut resources, &mut engine)
    }));
    let (boot_refused, primary) = match boot {
        Ok(Ok(())) => (false, None),
        Ok(Err(error))
            if matches!(
                error.downcast_ref::<BootGateError>(),
                Some(BootGateError::Refused)
            ) =>
        {
            resources.record_reported_refusal();
            (true, None)
        }
        Ok(Err(error)) => {
            let error = Arc::from(error);
            sink.record_failure(
                CleanupDomain::Construction,
                LifecycleFailure::Error(Arc::clone(&error)),
            );
            (
                false,
                Some((RunFailureSource::Boot, LifecycleFailure::Error(error))),
            )
        }
        Err(payload) => {
            let failure = LifecycleFailure::Panic(payload);
            sink.record_failure(
                CleanupDomain::Construction,
                LifecycleFailure::error(failure.render()),
            );
            (false, Some((RunFailureSource::Boot, failure)))
        }
    };
    crate::process::park_if_exiting();
    let mut report = resources.shutdown();
    // The HTTP closer drains admitted calls and application tasks, including failures during disposal.
    let engine_failure = engine.and_then(|engine| engine.join_engine(&mut || {}));
    let primary = if boot_refused {
        None
    } else {
        primary
            .or_else(|| {
                engine_failure.map(|failure| (RunFailureSource::Engine, lifecycle_failure(failure)))
            })
            .or_else(|| {
                report
                    .take_cleanup_primary()
                    .map(|failure| (RunFailureSource::Cleanup, failure))
            })
    };
    RunOutcome {
        report,
        primary,
        boot_refused,
        armed_signal: None,
    }
}

fn lifecycle_failure(failure: HttpFailure) -> LifecycleFailure {
    match failure {
        HttpFailure::Error(error) => LifecycleFailure::error(error),
        HttpFailure::Panic(payload) => LifecycleFailure::Panic(payload),
    }
}

/// Watches discussion-enabled local roots in registry order, after their reparse worker is owned.
pub fn start_discussion_watcher(
    registry: &RootRegistry,
    availability: &RootAvailability,
    executor: &Arc<DiscussionReparseExecutor>,
    data_dir: &Path,
    resources: &mut ServerResources,
) -> Result<(), BoxError> {
    let mut paths = Vec::new();
    let mut roots_by_path = IndexMap::new();
    for root in watcher_roots(registry, availability) {
        let local = root.local_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("discussion root '{}' has no local path", root.name),
            )
        })?;
        let path = absolute_normalized(local)?;
        roots_by_path.insert(path.clone(), &root.name);
        paths.push(path);
    }
    let watcher = DiscussionWatcher::start(
        &paths,
        &data_dir.join("runtime/discussion-watch-sentinel"),
        |path| {
            let sink = || -> Result<Box<dyn DiscussionWatchSink>, BoxError> {
                let root = roots_by_path.get(path).ok_or_else(|| {
                    format!("no discussion root for watcher path {}", path.display())
                })?;
                Ok(executor.sink_for(root)?)
            };
            match sink() {
                Ok(sink) => Arc::from(sink),
                Err(error) => {
                    tracing::warn!(error = %compat::error_chain(error.as_ref()), "discussion watcher sink could not be created for {}", path.display());
                    Arc::new(NoOpDiscussionSink)
                }
            }
        },
    )?;
    resources.own(
        Phase::Watchers,
        "discussion watcher",
        Closer::new(move || Ok(watcher.close()?)),
    );
    Ok(())
}

struct NoOpDiscussionSink;

impl DiscussionWatchSink for NoOpDiscussionSink {
    fn discussion_changed(&self, _: &DiscussionId) {}
    fn collection_changed(&self) {}
}

/// Completes the serving graph after the boot owner has registered its watchers and background workers.
pub fn serve_route_parts(
    inputs: RestModuleInputs<'_>,
    resources: &mut ServerResources,
    engine: &mut Option<Arc<HttpServer>>,
    control: &Arc<ServerRunControl>,
    watcher_count: i64,
) -> Result<(), BoxError> {
    let config = inputs.config;
    let builder = Arc::clone(&inputs.index.builder);
    let frontend = EmbeddedFrontend::embedded();
    let mut recovery = None;
    let parts = create_rest_module(
        inputs,
        frontend,
        |build| (control.build_route_parts)(build),
        |runtime, _| {
            recovery = Some((
                Arc::clone(&runtime.write_pipeline),
                Arc::clone(&runtime.proposal_service),
            ))
        },
        |parts| (control.after_route_parts_built)(parts),
    )?;
    (control.on_runtime_context)(&parts);

    let latch = Arc::new(StopLatch::default());
    let sink = resources.failure_sink();
    let mut http = control.http.clone();
    if let Some(observer) = &control.body_entry_observer {
        http.body_entry_observer = Some(Arc::clone(observer));
    }
    let application_start = Instant::now();
    let server = (control.create_http_server)(
        config,
        parts
            .with_admin_rebuild_completed(plainbase_sys::release_free_memory)
            .seal(),
        frontend,
        sink.clone(),
        Arc::clone(&latch),
        http,
    )?;
    *engine = Some(Arc::clone(&server));
    let (closing, joining, admission) = (
        Arc::clone(&server),
        Arc::clone(&server),
        Arc::clone(&server),
    );
    let close_control = Arc::clone(control);
    let join_sink = sink.clone();
    resources.own(
        Phase::Http,
        Phase::Http.label(),
        Closer::new(move || {
            let mut failures = closing
                .closer_failures((close_control.close_http)(&closing))
                .map(lifecycle_failure);
            if let Some(primary) = failures.next() {
                sink.record_close_failure(Phase::Http, primary);
            }
            for failure in failures {
                sink.record_failure(CleanupDomain::Resource, failure);
            }
            Ok(())
        })
        .with_join(move || {
            // Drain even if a closer override unwinds before calling stop. The engine returns its failures only once.
            for failure in joining.closer_failures(joining.stop_retaining(&mut || {})) {
                join_sink.record_failure(CleanupDomain::Resource, lifecycle_failure(failure));
            }
            Ok(())
        }),
    );
    resources.on_admission_close(move || {
        admission.close_admission();
        Ok(())
    });
    server.arm(|| {})?;
    (control.on_http_acquired)(&server);

    resources.set_phase_bound(Phase::Http, HTTP_STOP_BOUND_MILLIS);
    resources.set_phase_bound(
        Phase::Watchers,
        watcher_count * <dyn ContentStore>::WATCH_CLOSE_BOUND_MILLIS,
    );
    resources.set_phase_bound(Phase::Scheduler, 3 * ExecutorAlarm::CLOSE_BOUND_MILLIS);
    resources.set_phase_bound(Phase::DisasterRecovery, plainbase_git::CLOSE_BOUND_MILLIS);

    let (writes, proposals) =
        recovery.ok_or("route construction did not collect the serving services")?;
    // Recovery needs the rebuilt index and precedes the first live write.
    (control.initial_rebuild)(&builder)?;
    if config.public && builder.current().pages().is_empty() {
        return Err("public mode cannot serve an empty index".into());
    }
    if !config.public {
        // Leave write-side recovery state for a writable boot.
        writes.reconcile_dirty_pages()?;
        proposals.reconcile_applying()?;
    }
    plainbase_sys::release_free_memory();
    // Boot signals still take the crash-safe boot path through the rebuild and any recovery.
    if let Some(arm) = &control.arm {
        arm(Arc::clone(&latch));
    }
    let runtime = http_runtime()?;
    let handle = runtime.handle().clone();
    resources.own(
        Phase::Runtime,
        Phase::Runtime.label(),
        Closer::new(move || {
            drop(runtime);
            Ok(())
        }),
    );
    if latch.is_requested() {
        return Ok(());
    }
    (control.start_server)(
        &server,
        Box::new(|| {
            let bound = match server.start_with_pre_bind(
                &handle,
                &config.host,
                server.configured_engine_failure_owner(),
                || {
                    let seconds = application_start.elapsed().as_millis() as f64 / 1000.0;
                    tracing::info!(
                        "Application started in {} seconds.",
                        wire_double_text(seconds)
                    );
                    resolve_bind_address(config)
                },
            ) {
                Ok(bound) => bound,
                Err(HttpStartError::Stopping) if latch.is_requested() => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            if let Some(ready) = &control.on_ready
                && !latch.is_requested()
            {
                ready(&server, bound)?;
            }
            let _ = latch.wait();
            Ok(())
        }),
    )
}

fn resolve_bind_address(config: &PlainbaseConfig) -> io::Result<SocketAddr> {
    let port = u16::try_from(config.port).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("port out of range: {}", config.port),
        )
    })?;
    let host = config.host.as_str();
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .filter(|host| {
            let address = host.split_once('%').map_or(*host, |(address, _)| address);
            address.parse::<Ipv6Addr>().is_ok()
        })
        .unwrap_or(host);
    // Prefer IPv4, as Plainbase 0.7 did, keeping resolver order within each family.
    (host, port)
        .to_socket_addrs()?
        .min_by_key(SocketAddr::is_ipv6)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                format!("no address for {}", config.host),
            )
        })
}

#[cfg(test)]
mod bind_address_tests {
    use plainbase_config::ConfigLoader;

    use super::{IndexMap, Path, SocketAddr, resolve_bind_address};

    fn assert_bind_address(host: &str, expected: &str) {
        let env = IndexMap::from([
            (
                "DATA_DIR".to_owned(),
                "/plainbase-config-test-unused".to_owned(),
            ),
            ("PLAINBASE_HOST".to_owned(), host.to_owned()),
            ("PLAINBASE_PORT".to_owned(), "8675".to_owned()),
        ]);
        let config = ConfigLoader::from_env(&env, Path::new("/")).unwrap();
        let address = resolve_bind_address(&config)
            .unwrap_or_else(|error| panic!("resolving {host}: {error}"));
        assert_eq!(address, expected.parse::<SocketAddr>().unwrap(), "{host}");
    }

    #[test]
    fn loopback_literals_resolve_to_the_configured_address() {
        assert_bind_address("[::1]", "[::1]:8675");
        assert_bind_address("::1", "[::1]:8675");
        assert_bind_address("127.0.0.1", "127.0.0.1:8675");
    }

    #[test]
    fn localhost_prefers_ipv4() {
        assert_bind_address("localhost", "127.0.0.1:8675");
    }
}

/// Latches the bucket binding, restores history, hydrates the mirror, then reconciles the restored tip.
pub fn hydrate_object_mode(
    config: &PlainbaseConfig,
    boot: &RootBootInputs,
    content: &ContentModule,
    output: &dyn CommandOutput,
    control: &Arc<ServerRunControl>,
    resources: &mut ServerResources,
) -> Result<(), BoxError> {
    if config.storage.backend != StorageBackend::Object {
        return Ok(());
    }
    let object = content
        .object
        .as_ref()
        .ok_or("the object graph has no object store")?;
    if content
        .binding_latch
        .observe(&boot.registry.primary().name, object.store.binding())?
        != BindingStatus::Trusted
    {
        object.store.rebind();
    }
    let mut hydrate = || -> Result<(), BoxError> {
        if config.git.enabled != Some(true) {
            // The stored binding and first LIST are still checked when history is disabled.
            object.store.hydrate(false, || object.dirty_paths())?;
            return Ok(());
        }
        let close = Arc::clone(control);
        let dr = create_git_bundle_dr(
            config,
            &boot.history,
            Arc::clone(&object.store),
            resources,
            |dr| (control.on_dr_acquired)(dr),
            move |dr| (close.close_dr)(dr),
        )?;
        let mirror = Arc::clone(object.store.mirror());
        let ship = Arc::clone(&dr);
        (control.arm_object_history)(
            &boot.history.object_history,
            ObjectHistoryCallbacks {
                repo_path: Arc::new(move |path| Ok(mirror.resolve_repo_relative_path(path))),
                on_commit: Arc::new(move || {
                    ship.on_commit_async();
                    Ok(())
                }),
            },
        )?;
        (control.after_dr_arm)(&dr);
        boot.history.object_history.require_ready()?;
        let restored = (control.restore_bundle)(&dr)?;
        (control.after_dr_restore)(&dr);
        (control.hydrate_object)(object, restored.is_restored())?;
        (control.after_object_hydrate)(&object.store);
        (control.reconcile_bundle)(&dr, &restored)?;
        (control.after_dr_reconcile)(&dr);
        Ok(())
    };
    hydrate().map_err(|error| {
        boot_operation_refusal(
            output,
            "serve object hydrate or bundle restore failed",
            error,
        )
    })
}

/// Prepares each available root's history in registry order before the first index scan can read it.
pub fn prepare_histories(
    config: &PlainbaseConfig,
    registry: &RootRegistry,
    histories: &HistoryProviders,
    selection: &RootHistorySelection,
    availability: &RootAvailability,
    output: &dyn CommandOutput,
) -> Result<(), BoxError> {
    let prepare = || -> Result<(), BoxError> {
        if config.storage.backend == StorageBackend::Object && config.git.enabled == Some(true) {
            selection.object_history.require_ready()?;
        }
        let serving = availability.current();
        for root in registry
            .roots()
            .iter()
            .filter(|root| serving.is_available(&root.name))
        {
            histories.get(&root.name)?.prepare()?;
        }
        Ok(())
    };
    prepare()
        .map_err(|error| boot_operation_refusal(output, "serve history preparation failed", error))
}

fn boot_operation_refusal(
    output: &dyn CommandOutput,
    diagnostic: &str,
    error: BoxError,
) -> BoxError {
    tracing::error!(error = %compat::error_chain(error.as_ref()), "{diagnostic}");
    refuse_serve(output, &error.to_string()).into()
}

/// Selects discussion watcher roots in registry order from one availability snapshot.
pub fn watcher_roots<'a>(
    registry: &'a RootRegistry,
    availability: &RootAvailability,
) -> Vec<&'a Root> {
    let snapshot = availability.current();
    registry
        .roots()
        .iter()
        .filter(|root| root.supports_discussions() && snapshot.is_available(&root.name))
        .collect()
}

/// A boot decision or a failure of the capability doing the inspection or reporting.
#[derive(Debug)]
pub enum BootGateError {
    Config(ConfigBootInspectionError),
    Probe(RootGateError),
    Preparation(RootBootPreparationError),
    Signals(BootRootSignalsError),
    Output(CommandOutputError),
    /// The diagnostic was delivered. Serve exits 1 without printing it again.
    Refused,
    LocalOnly,
}

impl fmt::Display for BootGateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => error.fmt(f),
            Self::Probe(error) => error.fmt(f),
            Self::Preparation(error) => error.fmt(f),
            Self::Signals(error) => error.fmt(f),
            Self::Output(error) => error.fmt(f),
            Self::Refused => f.write_str("serve refused"),
            Self::LocalOnly => f.write_str(
                "the boot gate runs LOCAL-only: an object-mode candidate carries a [roots] table and is refused at LOAD, \
                 so it can never reach here",
            ),
        }
    }
}

impl Error for BootGateError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Config(error) => error.source(),
            Self::Probe(error) => error.source(),
            Self::Preparation(error) => error.source(),
            Self::Signals(error) => error.source(),
            Self::Output(error) => error.source(),
            Self::Refused | Self::LocalOnly => None,
        }
    }
}

/// Publishes the refusal once. A failed publication remains an output error.
pub fn refuse_serve(output: &dyn CommandOutput, message: &str) -> BootGateError {
    match output.error(&format!("serve: {message}")) {
        Ok(()) => BootGateError::Refused,
        Err(error) => BootGateError::Output(error),
    }
}

/// The topology matrix refuses before the config warnings. The bind guard follows the warnings.
pub const TOPOLOGY_REFUSAL_KINDS: &[Kind] =
    &[Kind::RootPair, Kind::RootVsDataDir, Kind::ObjectKeys];
pub const BIND_REFUSAL_KINDS: &[Kind] = &[Kind::BindGuard];

/// A missing primary degrades just like a missing extra. Offline commands still need its refusal,
/// as does the root command's key diff, where the primary appears on both sides.
pub const DEGRADED_REFUSAL_KINDS: &[Kind] = &[Kind::PrimaryUnusable];

/// Git refusals are emitted through the verdicts so previous roots' warnings stay ahead of them.
/// Their entries in the refusal list are for the root command's key diff.
pub const VERDICT_REFUSAL_KINDS: &[Kind] = &[Kind::GitGate];

/// Checks topology and bind in order, emitting config warnings between those checks.
pub fn consume_config_boot_gate(
    config: &PlainbaseConfig,
    output: &dyn CommandOutput,
) -> Result<(), BootGateError> {
    let refusals = ConfigBootInspector::boot_refusals(config).map_err(BootGateError::Config)?;
    refuse_first(&refusals, TOPOLOGY_REFUSAL_KINDS, output)?;
    for warning in ConfigValuePolicy::storage_warnings(config) {
        tracing::warn!("{warning}");
    }
    for warning in ConfigBootInspector::roots_warnings(config).map_err(BootGateError::Config)? {
        tracing::warn!("{warning}");
    }
    for warning in ConfigValuePolicy::theme_warnings(config) {
        tracing::warn!("{warning}");
    }
    refuse_first(&refusals, BIND_REFUSAL_KINDS, output)?;
    if config.auth.insecure_http {
        if TransportSecurityPolicy::derive(config).non_loopback_bind {
            tracing::warn!(
                "PLAINBASE_INSECURE_HTTP set: serving credentials over PLAINTEXT on {} - anyone on the \
                 network can capture them (ADR-0008)",
                config.host
            );
        } else {
            tracing::info!(
                "PLAINBASE_INSECURE_HTTP set but the bind is loopback ({}) - the override is redundant here \
                 (loopback HTTP is always allowed)",
                config.host
            );
        }
    }
    Ok(())
}

fn refuse_first(
    refusals: &[BootRefusal],
    kinds: &[Kind],
    output: &dyn CommandOutput,
) -> Result<(), BootGateError> {
    match refusals
        .iter()
        .find(|refusal| kinds.contains(&refusal.kind))
    {
        Some(refusal) => Err(refuse_serve(output, &refusal.message)),
        None => Ok(()),
    }
}

/// Updates serve's own availability from the gate's ranked verdicts.
pub fn consume_root_boot_gate(
    config: &PlainbaseConfig,
    inputs: &RootBootInputs,
    output: &dyn CommandOutput,
) -> Result<(), BootGateError> {
    for verdict in evaluate_boot_gate(config, &inputs.registry, &inputs.probes)?.verdicts {
        match verdict {
            RootGateVerdict::Unavailable { root, path } => {
                inputs
                    .availability
                    .mark_unavailable(&root, UnavailableCause::MissingAtBoot);
                // Operator diagnostics replace malformed path bytes with U+FFFD, once per malformed sequence.
                let path =
                    path.map(|path| compat::decode_to_string(path.as_os_str().as_encoded_bytes()));
                let path = path.as_deref().unwrap_or("null");
                tracing::warn!(
                    "root '{root}' is not available at {path}: it will serve 503 until the path is \
                     restored and the server restarted (its pages, aliases and checkpoints are left untouched)"
                );
            }
            RootGateVerdict::Refused { message, .. } => return Err(refuse_serve(output, &message)),
            RootGateVerdict::Ready { .. } => {}
        }
    }
    Ok(())
}

/// Complete structured refusals for comparing root configurations and per-root verdicts for serve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootGate {
    pub refusals: Vec<BootRefusal>,
    pub verdicts: Vec<RootGateVerdict>,
}

/// Collects each refusal, even if an earlier stage already found one. The CLI needs the complete
/// key set to spot a new fault in a candidate. Serve emits only the first refusal of each stage.
///
/// Inspection never creates a git home, a repository, or DATA_DIR. Serve runs the mutating
/// preparation separately after taking the DATA_DIR lock.
pub fn evaluate_boot_gate(
    config: &PlainbaseConfig,
    registry: &RootRegistry,
    probes: &IndexMap<RootName, Box<dyn RootBootProbe>>,
) -> Result<BootGate, BootGateError> {
    let mut refusals = ConfigBootInspector::boot_refusals(config).map_err(BootGateError::Config)?;
    let verdicts = root_gate_verdicts(registry, probes).map_err(BootGateError::Probe)?;
    for verdict in &verdicts {
        if let RootGateVerdict::Refused { root, message } = verdict {
            refusals.push(BootRefusal {
                kind: Kind::GitGate,
                roots: IndexSet::from([root.clone()]),
                message: message.clone(),
            });
        }
    }
    Ok(BootGate { refusals, verdicts })
}

/// One root's boot-gate verdict: serve's own per-root loop, made callable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootGateVerdict {
    /// A root whose store is not there: missing at boot, its gate check skipped, and it serves 503.
    Unavailable {
        root: RootName,
        path: Option<PathBuf>,
    },
    /// The gate check failed: serve exits 1 with this message.
    Refused {
        root: RootName,
        message: String,
    },
    Ready {
        root: RootName,
    },
}

impl RootGateVerdict {
    pub fn root(&self) -> &RootName {
        match self {
            Self::Unavailable { root, .. } | Self::Refused { root, .. } | Self::Ready { root } => {
                root
            }
        }
    }
}

/// Why the per-root loop stopped before it reached a verdict for every root. It is never a verdict: serve and the root
/// commands' boot gate fail with it as they fail on any other boot preparation error.
#[derive(Debug)]
pub enum RootGateError {
    /// A probe could not answer whether its store is there, such as when announcing an identity rebind failed.
    Availability(RootStoreError),
    /// The probes were not built from this registry: this root has none.
    MissingProbe(RootName),
}

impl fmt::Display for RootGateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Availability(failure) => fmt::Display::fmt(failure, f),
            Self::MissingProbe(root) => write!(f, "no availability probe for root '{root}'"),
        }
    }
}

impl Error for RootGateError {
    // The probe's failure is shown as itself, so its own cause comes next in a chain and its text never repeats.
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Availability(failure) => failure.source(),
            Self::MissingProbe(_) => None,
        }
    }
}

/// The per-root half of the boot gate, in registry (rank) order.
///
/// Probe first. A root that is not there is marked unavailable and its gate check is skipped: a `history = native` root
/// sitting on an unmounted disk must degrade to 503 like any other unavailable root, not take the whole server down, and
/// the guard re-arms on the next restart, when the disk is back and it can actually judge the repository. So a CLI that
/// ran the git guard unconditionally would be stricter than the server: it would refuse
/// `root add x /not-yet-mounted --history native`, which serve accepts by design. Enumerating the checks instead of
/// running them is leaky in both directions, and running the server's own loop gets the ordering right for free.
///
/// Separate from the rest of the boot gate so that callers with the wiring but no config, such as a multi-root test
/// harness that seeds boot availability, call the real loop instead of re-implementing its probe half. A test-only copy
/// cannot break production, but it can make a multi-root test pass while serve diverges.
///
/// The loop only decides: serve marks an unavailable root and logs its warning itself, so this function, which the
/// root commands also call, never changes runtime state.
pub fn root_gate_verdicts(
    registry: &RootRegistry,
    probes: &IndexMap<RootName, Box<dyn RootBootProbe>>,
) -> Result<Vec<RootGateVerdict>, RootGateError> {
    // Every root, the primary included. The primary used to be exempt from the probe and refused the boot outright from
    // the topology checks instead: two behaviors for one condition, decided by which root it happened to be. A server
    // that will not start because one volume is late cannot survive a reboot ordering race, and it takes every other
    // root down with it over a directory that is usually seconds away. So the primary degrades exactly as an extra does:
    // 503 for its pages (never 404, which reads as deleted), its own warning, and the same restart to recover once the
    // mount is back (root availability is sticky by design; a vanished root's identity state is not trustworthy
    // afterwards).
    registry
        .roots()
        .iter()
        .map(|root| {
            let probe = probes
                .get(&root.name)
                .ok_or_else(|| RootGateError::MissingProbe(root.name.clone()))?;
            if !probe.available().map_err(RootGateError::Availability)? {
                return Ok(RootGateVerdict::Unavailable {
                    root: root.name.clone(),
                    path: root.local_path().map(Path::to_path_buf),
                });
            }
            // Only a returned failure is a refusal. A panicking gate check is a bug and is not caught here.
            Ok(match probe.gate_check() {
                Ok(()) => RootGateVerdict::Ready {
                    root: root.name.clone(),
                },
                Err(failure) => RootGateVerdict::Refused {
                    root: root.name.clone(),
                    message: failure.to_string(),
                },
            })
        })
        .collect()
}

/// Inspects a standalone local candidate. Serve already has the stores and availability state it
/// must use, and calls the gate with those inputs instead of building a second graph.
pub fn boot_gate_for(config: &PlainbaseConfig) -> Result<BootGate, BootGateError> {
    if config.storage.backend != StorageBackend::Local {
        return Err(BootGateError::LocalOnly);
    }
    let inputs = prepare_root_boot_inputs(
        config,
        &*ServerOpeners::new().open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .map_err(BootGateError::Preparation)?;

    // The root command holds roots.lock, so it cannot open or migrate the app database.
    // With no durable token to mint, the inspection epoch has no delete authority.
    let epoch = ObservationEpoch::new(Arc::new(NoRetirements), Arc::new(RootConvergence::new()));
    inputs
        .signals
        .arm(move |root, cause| epoch.broke(root, cause))
        .map_err(BootGateError::Signals)?;
    evaluate_boot_gate(config, &inputs.registry, &inputs.probes)
}

/// Logs partial detachment and returns a fatal refusal when no bound root is still configured.
/// Recovery starts with restoring root names, then offers targeted deletion after a backup.
#[must_use]
pub fn detached_roots_refusal(
    bound: &IndexSet<RootName>,
    configured: &IndexSet<RootName>,
) -> Option<String> {
    match DetachedRoots::evaluate(bound, configured) {
        Verdict::Clean => None,
        Verdict::Detached { roots } => {
            let roots = sorted_names(&roots);
            tracing::warn!(
                "id_map holds page bindings under root(s) absent from [roots]: {roots}. \
                 Their pages are not served and their permalinks stay dormant until a root with the same name is \
                 restored (root names are permanent; re-adding restores bindings subject to the ADR-0011 D2 supersede rules)."
            );
            None
        }
        Verdict::AllDetached { .. } => Some(format!(
            "REFUSING TO SERVE: every page binding in this DATA_DIR belongs to root(s) absent from the \
             configuration (bound: {}; configured: {}). This DATA_DIR likely \
             belongs to a different deployment, or the [roots] table was rewritten wholesale. Remedies, in order: \
             (1) fix [roots] so the bound name(s) above are declared again (root names are permanent identifiers), \
             or point DATA_DIR at the right directory; (2) if the removal is intentional and losing those roots' \
             permalinks and old-URL redirects is accepted: back up DATA_DIR first, then delete only the detached \
             rows, per root name, from the root-bearing tables - e.g. \
             sqlite3 DATA_DIR/plainbase.db \"DELETE FROM id_map WHERE root='<name>'\" \
             (repeat for retired_binding, url_alias, identity_issue, page_checkpoint, dirty_page, proposals, \
             git_checkpoint, root_observation, and root_topology). Do NOT delete \
             plainbase.db itself: it also holds users, sessions, API tokens, roles, proposals, and the audit log. \
             NOTE: a detached root's PENDING/APPLYING proposals stay exactly as they are - they are never applied, \
             never terminally failed, and never deleted - and they revive if the root's name returns to [roots].",
            sorted_names(bound),
            sorted_names(configured),
        )),
    }
}

fn sorted_names(roots: &IndexSet<RootName>) -> String {
    let mut names: Vec<_> = roots.iter().map(RootName::value).collect();
    names.sort_unstable_by(|a, b| compat::cmp_utf16(a, b));
    names.join(", ")
}

/// The single backup-guidance warning: present exactly when an object-mode boot runs without git history, that is when
/// point-in-time content recovery is entirely the operator's backup schedule. Serve logs it once. There is no snapshot
/// or manifest writer, because backups are operator-owned by decision.
pub fn object_mode_git_disabled_warning(
    config: &PlainbaseConfig,
    history: &dyn HistoryProvider,
) -> Option<&'static str> {
    (config.storage.backend == StorageBackend::Object && !history.enabled()).then_some(
        "object mode with git disabled: no commit-grained history; content point-in-time recovery is your backup \
         schedule (see the backup guidance)",
    )
}

#[cfg(test)]
#[path = "../../plainbase-testkit/tests/support/log_capture.rs"]
mod log_capture;

#[cfg(test)]
mod rust_only {
    use std::fs;
    use std::future::pending;
    use std::net::TcpListener;
    use std::panic::panic_any;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    use plainbase_config::{AuthMode, ConfigLoader};
    use plainbase_domain::page::PageId;
    use plainbase_domain::repository::{
        BindOutcome, IdMapRepository, RetirementRepository, StoreError, Supersession,
    };
    use plainbase_domain::root::RootedPath;
    use plainbase_domain::service::ContentWriteMonitor;
    use plainbase_fs::{DataDirLock, LocalContentStore, Marker};
    use plainbase_git::Restored;
    use plainbase_http::{EngineFailureOwner, HttpServerControl};
    use plainbase_lifecycle::StopCause;
    use plainbase_store::app_db::{
        DatabaseFactory, SqliteIdMapRepository, SqliteRetirementRepository,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::sync::mpsc;

    use super::*;
    use crate::runtime::{IndexRuntimeInputs, ObservedIndexInputs};
    use crate::{
        ServingDependencies, content_module, discussion_module, history_module, index_module,
        index_support, proxy_csrf_for_serving, repository_module, search_module, security_module,
        serving_absence,
    };

    #[derive(Debug, PartialEq, Eq)]
    struct PanicToken(&'static str);

    fn assert_primary_panic(outcome: &RunOutcome, source: RunFailureSource, token: &'static str) {
        let Some((actual_source, LifecycleFailure::Panic(payload))) = &outcome.primary else {
            panic!("expected a primary panic, got {:?}", outcome.primary);
        };
        assert_eq!(*actual_source, source);
        assert_eq!(
            payload.downcast_ref::<PanicToken>(),
            Some(&PanicToken(token))
        );
    }

    fn own_data_dir_lock(resources: &mut ServerResources, data: &Path) -> Result<(), BoxError> {
        let lock = DataDirLock::try_acquire(data, Marker::DataDir)?
            .ok_or("fixture DATA_DIR lock is already held")?;
        resources.own(
            Phase::DataDirLock,
            Phase::DataDirLock.label(),
            Closer::new(move || Ok(lock.release()?)),
        );
        Ok(())
    }

    // Assemble the real route graph and closer around the injected start or rebuild operation.
    fn run_owned_http(control: ServerRunControl, admission_panics: bool) -> io::Result<RunOutcome> {
        let fixture = tempfile::tempdir()?;
        let content = fixture.path().join("docs");
        let data = fixture.path().join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        let mut config = PlainbaseConfig::new(content, data, "127.0.0.1".into(), 0);
        config.auth.mode = AuthMode::Off;
        config.git.enabled = Some(false);
        let control = Arc::new(control);
        Ok(run_owned_server(|resources, engine| {
            own_data_dir_lock(resources, &config.data_dir)?;
            if admission_panics {
                resources.on_admission_close(|| panic_any(PanicToken("admission")));
            }
            let openers = ServerOpeners::default();
            let boot = prepare_root_boot_inputs(
                &config,
                &*openers.open_local,
                Arc::new(GitMaintenanceTasks::inert()),
            )?;
            let repositories = repository_module(&config, resources)?;
            let records = repositories.content_repositories();
            let content =
                content_module(&config, &boot, records, &*openers.open_object, resources)?;
            let histories = history_module(&boot.history);
            let credentials = security_module(Arc::clone(&repositories.api_tokens));
            let support = index_support(records)?;
            let frontmatter_parser = Arc::clone(&support.frontmatter_parser);
            let citations = support.citations;
            let registry = Arc::new(boot.registry);
            let policies = boot.policies;
            let dependencies = ServingDependencies::new(
                &config,
                &repositories,
                &registry,
                &policies,
                &support.id_provider,
            );
            let search = search_module(
                &config,
                resources,
                Arc::clone(&records.id_map),
                policies.clone(),
            )?;
            let discussion = discussion_module(
                &config,
                Arc::clone(&registry),
                Arc::clone(&content.availability),
                Arc::clone(&histories.providers),
                Arc::new(ContentWriteMonitor::default()),
                dependencies,
                resources,
            )?;
            let index = index_module(
                IndexRuntimeInputs {
                    registry,
                    policies,
                    stores: content.stores,
                    support,
                    retirements: Arc::clone(&records.retirements),
                    search_indexer: Some(Arc::clone(&search.indexer)),
                },
                ObservedIndexInputs {
                    histories: boot
                        .history
                        .by_root
                        .iter()
                        .map(|(name, history)| (name.clone(), history.provider()))
                        .collect(),
                    availability: content.availability,
                    convergence: content.convergence,
                    limbo: content.limbo,
                    epochs: content.epoch,
                    bindings: content.binding_latch,
                    listeners: Vec::new(),
                    page_listeners: Vec::new(),
                },
                None,
                None,
            )?;
            serve_route_parts(
                RestModuleInputs {
                    config: &config,
                    repositories: &repositories,
                    credentials: &credentials,
                    absence: serving_absence(&repositories, &index),
                    index,
                    search: &search,
                    frontmatter_parser,
                    citations,
                    write_history: histories.write_hook,
                    discussion: &discussion,
                    proxy_csrf: proxy_csrf_for_serving(&repositories)?,
                },
                resources,
                engine,
                &control,
                0,
            )
        }))
    }

    const HTTP_DEADLINE: Duration = Duration::from_secs(5);

    // The real engine serves and drains the test transport even when a sandbox forbids binds.
    fn run_started_http(
        http: HttpServerControl,
        admission_panics: bool,
        exercise: impl Fn(
            &HttpServer,
            &tokio::runtime::Runtime,
            &mpsc::UnboundedSender<DuplexStream>,
            &StopLatch,
        ) -> Result<(), BoxError>
        + Send
        + Sync
        + 'static,
    ) -> io::Result<RunOutcome> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let latch = Arc::new(OnceLock::new());
        let armed = Arc::clone(&latch);
        run_owned_http(
            ServerRunControl {
                http,
                arm: Some(Box::new(move |stop| {
                    armed.set(stop).expect("one latch per run");
                })),
                start_server: Box::new(move |server, _| {
                    let (incoming, accept) = mpsc::unbounded_channel();
                    let accept = Arc::new(tokio::sync::Mutex::new(accept));
                    server.start_with_test_acceptor(
                        runtime.handle(),
                        EngineFailureOwner::Join,
                        move |_| {
                            let accept = Arc::clone(&accept);
                            async move {
                                let io = accept.lock().await.recv().await;
                                match io {
                                    Some(io) => Ok((
                                        io,
                                        ([127, 0, 0, 1], 30000).into(),
                                        ([127, 0, 0, 1], 8080).into(),
                                    )),
                                    None => pending().await,
                                }
                            }
                        },
                    )?;
                    exercise(
                        server,
                        &runtime,
                        &incoming,
                        latch.get().expect("intake is armed"),
                    )
                }),
                ..ServerRunControl::default()
            },
            admission_panics,
        )
    }

    async fn assert_health(incoming: &mpsc::UnboundedSender<DuplexStream>) -> Result<(), BoxError> {
        let (mut client, server) = tokio::io::duplex(4096);
        incoming.send(server)?;
        tokio::time::timeout(HTTP_DEADLINE, async {
            client
                .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .await?;
            let mut bytes = Vec::new();
            client.read_to_end(&mut bytes).await?;
            assert!(
                bytes.starts_with(b"HTTP/1.1 200 OK\r\n"),
                "{}",
                String::from_utf8_lossy(&bytes)
            );
            Ok(())
        })
        .await?
    }

    #[test]
    fn detached_roots_refusal_stays_primary_when_the_driver_close_fails() -> Result<(), BoxError> {
        let fixture = tempfile::tempdir()?;
        let content = fixture.path().join("docs");
        let data = fixture.path().join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        let mut config = PlainbaseConfig::new(content, data, "127.0.0.1".into(), 0);
        config.auth.mode = AuthMode::Off;
        config.git.enabled = Some(false);
        let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
        let path = RootedPath {
            root: RootName::require("detached")?,
            path: plainbase_domain::content::TreePath::require("page.md")?,
        };
        let page = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        assert_eq!(
            SqliteIdMapRepository::new(Arc::clone(&db)).bind(
                &path,
                page,
                true,
                &Supersession::none(),
            )?,
            BindOutcome::Bound
        );
        db.close()?;
        let output = crate::cli::system_command_output("plain")?;
        let outcome = run_server(
            &config,
            &output,
            &ServerOpeners::default(),
            ServerRunControl {
                close_driver: Box::new(|db| {
                    db.close()?;
                    Err(StoreError::new("driver close failed"))
                }),
                ..ServerRunControl::default()
            },
        );
        assert!(outcome.boot_refused);
        assert!(outcome.primary.is_none(), "{:?}", outcome.primary);
        assert_eq!(exit_code(&outcome), 1);
        assert_eq!(rendered(&outcome)?, "Resource: driver close failed\n");
        Ok(())
    }

    #[test]
    fn a_failed_ineligible_watcher_start_leaves_observation_unrevoked() -> Result<(), BoxError> {
        let fixture = tempfile::tempdir()?;
        let content = fixture.path().join("docs");
        fs::create_dir(&content)?;
        let mut config = PlainbaseConfig::new(
            content.clone(),
            fixture.path().join("data"),
            "127.0.0.1".into(),
            0,
        );
        config.auth.mode = AuthMode::Off;
        config.git.enabled = Some(false);
        let output = crate::cli::system_command_output("plain")?;
        let outcome = run_server(
            &config,
            &output,
            &ServerOpeners {
                // This store has no watch DATA_DIR, so watch fails before starting a native backend.
                open_local: Arc::new(|inputs| Ok(Arc::new(LocalContentStore::new(inputs.root)?))),
                ..ServerOpeners::default()
            },
            ServerRunControl {
                on_watcher_registration: Box::new(move |_| {
                    // The missing path also denies eligibility on Linux, after the boot probe passed.
                    fs::remove_dir(&content).expect("remove content after availability probe");
                    assert!(!epoch_eligible(&content));
                }),
                ..ServerRunControl::default()
            },
        );
        assert!(matches!(
            &outcome.primary,
            Some((RunFailureSource::Boot, LifecycleFailure::Error(_)))
        ));
        assert!(rendered(&outcome)?.contains("content watching requires an explicit DATA_DIR"));
        let db = DatabaseFactory::create_driver(&config.app_database_path())?;
        let observations = SqliteRetirementRepository::new(Arc::new(db)).observations()?;
        assert!(
            !observations.contains_key(&RootName::PRIMARY),
            "{observations:?}"
        );
        Ok(())
    }

    #[test]
    fn boot_panic_reaches_run_outcome_with_its_payload() -> Result<(), BoxError> {
        let fixture = tempfile::tempdir()?;
        let data = fixture.path().join("data");
        let mirror = data.join("mirror");
        let mut env = super::tests::object_env(&data);
        env.insert("PLAINBASE_S3_ENDPOINT".into(), "https://127.0.0.1:1".into());
        env.insert("PLAINBASE_GIT_ENABLED".into(), "true".into());
        let mut config = ConfigLoader::from_env(&env, fixture.path())?;
        config.auth.mode = AuthMode::Off;
        config.storage.poll_seconds = 3600;
        let output = crate::cli::system_command_output("plain")?;

        let events = Arc::new(Mutex::new(Vec::new()));
        let record = |event| {
            let events = Arc::clone(&events);
            move || events.lock().unwrap().push(event)
        };
        let record_close = |event| {
            let record = record(event);
            let data = data.clone();
            move || {
                assert!(
                    DataDirLock::try_acquire(&data, Marker::DataDir)
                        .expect("probe the DATA_DIR lock during cleanup")
                        .is_none(),
                    "DATA_DIR lock already released at {event}"
                );
                record();
            }
        };
        let dr_acquired = record("DR acquired");
        let watcher_acquired = record("watcher acquired");
        let rebuilding = record("first rebuild");
        let watcher_closed = record_close("watcher closed");
        let dr_closed = record_close("DR closed");
        let driver_closed = record_close("app database closed");

        let outcome = run_server(
            &config,
            &output,
            &ServerOpeners::default(),
            ServerRunControl {
                // Model an empty bucket by leaving an empty mirror for Git to prepare.
                restore_bundle: Box::new(|_| Ok(Restored::NOT_RESTORED)),
                hydrate_object: Box::new(move |_, _| Ok(fs::create_dir_all(&mirror)?)),
                on_dr_acquired: Box::new(move |_| {
                    dr_acquired();
                    Ok(())
                }),
                on_watcher_acquired: Box::new(move |_, _| watcher_acquired()),
                initial_rebuild: Box::new(move |_| {
                    rebuilding();
                    panic_any(PanicToken("first rebuild"));
                }),
                close_watcher: Box::new(move |watcher| {
                    watcher.close()?;
                    watcher_closed();
                    Ok(())
                }),
                close_dr: Box::new(move |dr| {
                    dr.close()?;
                    dr_closed();
                    Ok(())
                }),
                close_driver: Box::new(move |db| {
                    db.close()?;
                    driver_closed();
                    Ok(())
                }),
                ..ServerRunControl::default()
            },
        );
        assert_eq!(
            outcome.report.failures(),
            [(CleanupDomain::Construction, "cleanup step panicked".into(),)]
        );
        assert_eq!(
            *events.lock().unwrap(),
            [
                "DR acquired",
                "watcher acquired",
                "first rebuild",
                "watcher closed",
                "DR closed",
                "app database closed",
            ]
        );
        DataDirLock::try_acquire(&data, Marker::DataDir)?
            .expect("the owner released its DATA_DIR lock")
            .release()?;
        assert_primary_panic(&outcome, RunFailureSource::Boot, "first rebuild");
        Ok(())
    }

    #[test]
    fn closer_panic_keeps_its_payload_beside_its_report_entry() {
        let mut resources = ServerResources::new();
        resources.own(
            Phase::Watchers,
            "watcher",
            Closer::new(|| panic!("watcher close")),
        );
        let mut report = resources.shutdown();
        let expected = [(CleanupDomain::Resource, "watcher close".to_owned())];
        assert_eq!(report.failures(), expected);
        let Some(LifecycleFailure::Panic(payload)) = report.take_cleanup_primary() else {
            panic!("closer payload missing from report");
        };
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"watcher close"));
        assert_eq!(report.failures(), expected);
    }

    #[test]
    fn engine_task_panic_reaches_run_outcome_at_the_join() -> Result<(), BoxError> {
        let outcome = run_started_http(
            HttpServerControl::default(),
            false,
            |server, runtime, incoming, latch| {
                runtime.block_on(assert_health(incoming))?;
                let observed = server.launch_application_child(|_| async {
                    panic_any(PanicToken("engine child"))
                })?;
                runtime
                    .block_on(async { tokio::time::timeout(HTTP_DEADLINE, observed).await })??;
                assert!(!latch.is_requested());
                runtime.block_on(assert_health(incoming))?;
                Ok(())
            },
        )?;
        assert_eq!(
            outcome.report.failures(),
            [(
                CleanupDomain::Construction,
                "non-string panic payload".into(),
            )]
        );
        assert_primary_panic(&outcome, RunFailureSource::Engine, "engine child");
        Ok(())
    }

    #[test]
    fn desktop_closer_takes_the_typed_engine_failure_once_after_the_stop_steps()
    -> Result<(), BoxError> {
        for fail_stop in [false, true] {
            let runtime = http_runtime()?;
            let observed = Arc::new(Mutex::new(Vec::new()));
            let before = Arc::clone(&observed);
            let after = Arc::clone(&observed);
            let outcome = run_owned_http(
                ServerRunControl {
                    create_http_server: Box::new(|_, state, frontend, sink, latch, http| {
                        Ok(Arc::new(
                            HttpServer::new(state, frontend, None, sink, latch, http)?
                                .with_engine_failure_owner(EngineFailureOwner::Closer),
                        ))
                    }),
                    http: HttpServerControl {
                        before_engine_stop: Some(Arc::new(move || {
                            before.lock().unwrap().push("before");
                            Ok(())
                        })),
                        after_engine_stop: Some(Arc::new(move || {
                            after.lock().unwrap().push("after");
                            if fail_stop {
                                return Err("after engine stop".into());
                            }
                            Ok(())
                        })),
                        ..HttpServerControl::default()
                    },
                    start_server: Box::new(move |server, _| {
                        server.start_with_test_acceptor::<DuplexStream, _>(
                            runtime.handle(),
                            server.configured_engine_failure_owner(),
                            |_| pending(),
                        )?;
                        let receipt = server.launch_application_child(|_| async {
                            panic_any(PanicToken("desktop engine child"))
                        })?;
                        runtime.block_on(async {
                            tokio::time::timeout(HTTP_DEADLINE, receipt).await
                        })??;
                        Ok(())
                    }),
                    ..ServerRunControl::default()
                },
                false,
            )?;
            assert_eq!(*observed.lock().unwrap(), ["before", "after"]);
            let engine = (CleanupDomain::Resource, "cleanup step panicked".to_owned());
            if fail_stop {
                let stop = (CleanupDomain::Resource, "after engine stop".to_owned());
                assert_eq!(outcome.report.failures(), [stop, engine]);
                assert!(matches!(
                    outcome.primary,
                    Some((RunFailureSource::Cleanup, LifecycleFailure::Error(error)))
                    if error.to_string() == "after engine stop"
                ));
            } else {
                assert_eq!(outcome.report.failures(), [engine]);
                assert_primary_panic(&outcome, RunFailureSource::Cleanup, "desktop engine child");
            }
        }
        Ok(())
    }

    #[test]
    fn admission_panic_stays_primary_when_the_http_closer_also_panics() -> Result<(), BoxError> {
        let outcome = run_started_http(
            HttpServerControl {
                after_engine_stop: Some(Arc::new(|| panic!("after engine stop"))),
                ..HttpServerControl::default()
            },
            true,
            |_, _, _, _| Ok(()),
        )?;
        assert_eq!(
            outcome.report.failures(),
            [
                (CleanupDomain::Admission, "cleanup step panicked".into()),
                (CleanupDomain::Resource, "after engine stop".into()),
            ]
        );
        assert_primary_panic(&outcome, RunFailureSource::Cleanup, "admission");
        Ok(())
    }

    #[test]
    fn http_closer_panic_precedes_its_single_stop_secondary() -> Result<(), BoxError> {
        let outcome = run_started_http(
            HttpServerControl {
                before_engine_stop: Some(Arc::new(|| panic_any(PanicToken("before engine stop")))),
                after_engine_stop: Some(Arc::new(|| {
                    Err(io::Error::other("after engine stop").into())
                })),
                ..HttpServerControl::default()
            },
            false,
            |_, _, _, _| Ok(()),
        )?;
        assert_eq!(
            outcome.report.failures(),
            [
                (CleanupDomain::Resource, "cleanup step panicked".into()),
                (CleanupDomain::Resource, "after engine stop".into()),
            ]
        );
        assert_primary_panic(&outcome, RunFailureSource::Cleanup, "before engine stop");
        Ok(())
    }

    #[test]
    fn forecast_panic_stays_primary_after_the_lock_is_released() -> Result<(), BoxError> {
        let data = tempfile::tempdir()?;
        let closer_data = data.path().to_owned();
        let outcome = run_owned_server(|resources, _| {
            own_data_dir_lock(resources, data.path())?;
            resources.forecast_maintenance(|| panic_any(PanicToken("forecast")), || 0);
            resources.own(
                Phase::Watchers,
                "watcher",
                Closer::new(move || {
                    assert!(DataDirLock::try_acquire(&closer_data, Marker::DataDir)?.is_none());
                    Err("later close".into())
                }),
            );
            Ok(())
        });
        let lock = DataDirLock::try_acquire(data.path(), Marker::DataDir)?
            .expect("the owner released its DATA_DIR lock");
        assert_eq!(
            outcome.report.failures(),
            [
                (CleanupDomain::Finalization, "cleanup step panicked".into()),
                (CleanupDomain::Resource, "later close".into()),
            ]
        );
        assert_primary_panic(&outcome, RunFailureSource::Cleanup, "forecast");
        lock.release()?;
        Ok(())
    }

    #[derive(Debug)]
    struct BrokenDisplay(Arc<()>);

    impl fmt::Display for BrokenDisplay {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("display panic");
        }
    }

    impl Error for BrokenDisplay {}

    fn rendered(outcome: &RunOutcome) -> Result<String, BoxError> {
        let mut output = Vec::new();
        outcome.report.write_to(&mut output)?;
        Ok(String::from_utf8(output)?)
    }

    fn capture_startup(
        port: i32,
        public: bool,
        control: ServerRunControl,
    ) -> Result<(RunOutcome, Vec<String>), BoxError> {
        let fixture = tempfile::tempdir()?;
        let content = fixture.path().join("docs");
        // The ordinary startup witnesses use a missing root to avoid native watchers.
        if public {
            std::fs::create_dir(&content)?;
        }
        let mut config = PlainbaseConfig::new(
            content,
            fixture.path().join("data"),
            "127.0.0.1".into(),
            port,
        );
        config.auth.mode = AuthMode::Off;
        config.git.enabled = Some(false);
        config.public = public;
        let output = crate::cli::system_command_output("plain")?;
        let capture = super::log_capture::LogCapture::new(tracing::Level::INFO, None);
        let outcome = tracing::subscriber::with_default(capture.clone(), || {
            run_server(&config, &output, &ServerOpeners::default(), control)
        });
        let messages = super::log_capture::captured(&capture)
            .into_iter()
            .map(|(message, _)| message)
            .filter(|message| {
                message.starts_with("Application started in ")
                    || message.starts_with("Responding at ")
            })
            .collect();
        Ok((outcome, messages))
    }

    fn assert_application_started_line(message: &str) -> Result<(), BoxError> {
        let time = message
            .strip_prefix("Application started in ")
            .and_then(|message| message.strip_suffix(" seconds."))
            .ok_or("expected the application startup line")?;
        let seconds: f64 = time.parse()?;
        assert!(seconds.is_finite() && seconds >= 0.0);
        assert_eq!(time, wire_double_text(seconds));
        Ok(())
    }

    #[test]
    fn application_startup_is_logged_before_bind_and_responding_only_after_success()
    -> Result<(), BoxError> {
        let stop = Arc::new(OnceLock::<Arc<StopLatch>>::new());
        let stop_at_ready = Arc::clone(&stop);
        let bound = Arc::new(OnceLock::new());
        let record_bound = Arc::clone(&bound);
        let (success, lines) = capture_startup(
            0,
            false,
            ServerRunControl {
                arm: Some(Box::new(move |latch| {
                    let _ = stop.set(latch);
                })),
                on_ready: Some(Box::new(move |_, address| {
                    let _ = record_bound.set(address);
                    stop_at_ready
                        .get()
                        .ok_or("ready before arm")?
                        .request(StopCause::StdinClosed);
                    Ok(())
                })),
                ..ServerRunControl::default()
            },
        )?;
        assert_application_started_line(lines.first().ok_or("missing application startup line")?)?;
        assert!(success.report.is_clean(), "{success:?}");
        let [_, responding] = lines.as_slice() else {
            panic!("expected the ordered startup pair, got {lines:?}");
        };
        assert_eq!(
            responding,
            &format!(
                "Responding at http://{}",
                bound.get().ok_or("missing ready address")?
            )
        );

        let occupied = TcpListener::bind("127.0.0.1:0")?;
        let (failure, lines) = capture_startup(
            i32::from(occupied.local_addr()?.port()),
            false,
            ServerRunControl::default(),
        )?;
        assert!(matches!(failure.primary,
            Some((RunFailureSource::Boot, LifecycleFailure::Error(error)))
            if matches!(error.downcast_ref::<HttpStartError>(), Some(HttpStartError::Bind(error)) if error.kind() == io::ErrorKind::AddrInUse)
        ));
        let [application] = lines.as_slice() else {
            panic!("expected only the application line, got {lines:?}");
        };
        assert_application_started_line(application)
    }

    #[test]
    fn failed_first_rebuild_and_stop_before_start_emit_neither_startup_line() -> Result<(), BoxError>
    {
        let (failure, lines) = capture_startup(
            0,
            false,
            ServerRunControl {
                initial_rebuild: Box::new(|_| Err("first rebuild failed".into())),
                ..ServerRunControl::default()
            },
        )?;
        assert_eq!(
            failure.report.failures(),
            [(CleanupDomain::Construction, "first rebuild failed".into())]
        );
        assert!(lines.is_empty(), "{lines:?}");

        let (stopped, lines) = capture_startup(
            0,
            false,
            ServerRunControl {
                arm: Some(Box::new(|latch| {
                    latch.request(StopCause::StdinClosed);
                })),
                start_server: Box::new(|_, _| Err("start called with a pending stop".into())),
                ..ServerRunControl::default()
            },
        )?;
        assert!(stopped.report.is_clean(), "{stopped:?}");
        assert!(lines.is_empty(), "{lines:?}");
        Ok(())
    }

    #[test]
    fn public_mode_refuses_an_empty_index_before_startup() -> Result<(), BoxError> {
        let latch = Arc::new(OnceLock::<Arc<StopLatch>>::new());
        let stop_at_ready = Arc::clone(&latch);
        let (outcome, lines) = capture_startup(
            0,
            true,
            ServerRunControl {
                arm: Some(Box::new(move |stop| {
                    latch.set(stop).expect("one latch per run");
                })),
                on_ready: Some(Box::new(move |_, _| {
                    stop_at_ready
                        .get()
                        .ok_or("ready before arm")?
                        .request(StopCause::StdinClosed);
                    Ok(())
                })),
                ..ServerRunControl::default()
            },
        )?;
        assert!(
            matches!(&outcome.primary,
                Some((RunFailureSource::Boot, LifecycleFailure::Error(error)))
                if error.to_string().contains("empty index"))
                && lines.is_empty(),
            "expected an empty index boot failure without startup lines, got {outcome:?} and {lines:?}"
        );
        Ok(())
    }

    #[test]
    fn public_mode_preserves_write_side_recovery_state() -> Result<(), BoxError> {
        use plainbase_domain::content::TreePath;
        use plainbase_domain::page::ProposalId;
        use plainbase_domain::repository::{
            DirtyPageRepository, ProposalOperation, ProposalRepository, ProposalRow,
            ProposalStatus, Stage,
        };
        use plainbase_domain::root::RootedPageId;
        use plainbase_domain::service::CitationFactory;
        use plainbase_store::app_db::{SqliteDirtyPageRepository, SqliteProposalRepository};

        let fixture = tempfile::tempdir()?;
        let content = fixture.path().join("docs");
        let data = fixture.path().join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        let bytes = b"# Interrupted save\n";
        fs::write(content.join("page.md"), bytes)?;
        let mut config = PlainbaseConfig::new(content, data, "127.0.0.1".into(), 0);
        config.auth.mode = AuthMode::Off;
        config.git.enabled = Some(false);
        config.public = true;

        let path = RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("page.md")?,
        };
        let page = RootedPageId {
            root: RootName::PRIMARY,
            id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?,
        };
        let db_path = config.app_database_path();
        let db = Arc::new(DatabaseFactory::create_driver(&db_path)?);
        SqliteIdMapRepository::new(Arc::clone(&db)).bind(
            &path,
            page.id,
            true,
            &Supersession::none(),
        )?;
        let dirty = SqliteDirtyPageRepository::new(Arc::clone(&db));
        dirty.mark(
            page.id,
            &path,
            &CitationFactory.content_hash(bytes),
            Stage::Writing,
        )?;
        let expected = dirty.get(&page)?.expect("seeded dirty row");
        let proposal_id = ProposalId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b")?;
        SqliteProposalRepository::new(Arc::clone(&db)).insert(ProposalRow {
            id: proposal_id,
            operation: ProposalOperation::Edit,
            page_id: Some(page.id),
            root: path.root.clone(),
            base_hash: Some(CitationFactory.content_hash(b"# Before the apply\n")),
            target_path: path.path.clone(),
            proposed_content: bytes.to_vec(),
            rationale: "Interrupted apply".into(),
            diff_artifact: String::new(),
            status: ProposalStatus::Applying,
            author_issuer: "builtin".into(),
            author_external_id: "author".into(),
            author_label: "Author".into(),
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            decided_at: None,
            applied_commit: None,
            status_reason: None,
        })?;
        db.close()?;

        let latch = Arc::new(OnceLock::<Arc<StopLatch>>::new());
        let stop_at_ready = Arc::clone(&latch);
        let outcome = run_server(
            &config,
            &crate::cli::system_command_output("plain")?,
            &ServerOpeners::default(),
            ServerRunControl {
                arm: Some(Box::new(move |stop| {
                    latch.set(stop).expect("one latch per run");
                })),
                on_ready: Some(Box::new(move |_, _| {
                    stop_at_ready
                        .get()
                        .ok_or("ready before arm")?
                        .request(StopCause::StdinClosed);
                    Ok(())
                })),
                ..ServerRunControl::default()
            },
        );
        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        let db = Arc::new(DatabaseFactory::create_driver(&db_path)?);
        let dirty = SqliteDirtyPageRepository::new(Arc::clone(&db));
        assert_eq!(dirty.get(&page)?, Some(expected));
        let proposal = SqliteProposalRepository::new(db)
            .find_by_id(proposal_id)?
            .expect("seeded applying proposal");
        assert_eq!(proposal.status, ProposalStatus::Applying);
        Ok(())
    }

    #[test]
    fn stop_at_start_seam_leaves_http_unbound_without_startup_lines() -> Result<(), BoxError> {
        let latch = Arc::new(OnceLock::<Arc<StopLatch>>::new());
        let armed = Arc::clone(&latch);
        let stop_at_start = Arc::clone(&latch);
        let (stopped, lines) = capture_startup(
            0,
            false,
            ServerRunControl {
                arm: Some(Box::new(move |stop| {
                    armed.set(stop).expect("one latch per run");
                })),
                start_server: Box::new(move |server, start| {
                    assert!(
                        stop_at_start
                            .get()
                            .expect("intake is armed")
                            .request(StopCause::StdinClosed)
                    );
                    let result = start();
                    assert!(server.bound_address().is_none());
                    result
                }),
                ..ServerRunControl::default()
            },
        )?;
        assert!(latch.get().is_some_and(|stop| stop.is_requested()));
        assert!(lines.is_empty(), "{lines:?}");
        assert!(stopped.report.is_clean(), "{stopped:?}");
        Ok(())
    }

    #[test]
    fn a_panicking_display_keeps_the_primary_and_later_diagnostics_under_sigterm()
    -> Result<(), BoxError> {
        let original = Arc::new(());
        let token = Arc::clone(&original);
        let mut outcome = run_owned_server(|resources, _| {
            resources.own(
                Phase::Watchers,
                "broken display",
                Closer::new(move || Err(Box::new(BrokenDisplay(token)))),
            );
            resources.own(
                Phase::AppDatabase,
                "later close",
                Closer::new(|| Err("later close".into())),
            );
            Ok(())
        });
        outcome.armed_signal = Some(libc::SIGTERM);
        assert_eq!(
            rendered(&outcome)?,
            concat!(
                "Resource: failure could not be rendered\n",
                "Finalization: display panic\n",
                "Resource: later close\n",
            )
        );
        let Some((RunFailureSource::Cleanup, LifecycleFailure::Error(error))) = &outcome.primary
        else {
            panic!(
                "expected the original cleanup error, got {:?}",
                outcome.primary
            );
        };
        assert!(Arc::ptr_eq(
            &error.downcast_ref::<BrokenDisplay>().unwrap().0,
            &original
        ));
        assert_eq!(exit_code(&outcome), 143);
        Ok(())
    }

    #[derive(Debug)]
    struct LateEngineFailure(io::Error);

    impl fmt::Display for LateEngineFailure {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("application disposal failed")
        }
    }

    impl Error for LateEngineFailure {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }

    fn run_late_engine_failure(
        after_engine_stop: Option<plainbase_http::HttpEngineHook>,
    ) -> io::Result<RunOutcome> {
        run_started_http(
            HttpServerControl {
                after_engine_stop,
                ..HttpServerControl::default()
            },
            false,
            |server, _, _, _| {
                // The child can first fail when the real stop signals application disposal.
                let _observed = server.launch_application_child(|shutdown| async move {
                    shutdown.cancelled().await;
                    Err(
                        Box::new(LateEngineFailure(io::Error::other("disposal source")))
                            as BoxError,
                    )
                })?;
                Ok(())
            },
        )
    }

    #[test]
    fn late_engine_failure_alone_is_reported_once_and_exits_one() -> Result<(), BoxError> {
        let outcome = run_late_engine_failure(None)?;
        assert_eq!(
            outcome.report.failures(),
            [(
                CleanupDomain::Construction,
                "application disposal failed".into()
            )]
        );
        assert!(
            matches!(&outcome.primary, Some((RunFailureSource::Engine, LifecycleFailure::Error(error))) if error.is::<LateEngineFailure>())
        );
        assert_eq!(exit_code(&outcome), 1);
        assert_eq!(
            rendered(&outcome)?,
            "Construction: application disposal failed: disposal source\n"
        );
        Ok(())
    }

    #[test]
    fn late_engine_and_distinct_stop_failures_are_each_reported_once() -> Result<(), BoxError> {
        let capture = super::log_capture::LogCapture::new(tracing::Level::WARN, None);
        let outcome = tracing::subscriber::with_default(capture.clone(), || {
            run_late_engine_failure(Some(Arc::new(|| {
                Err(io::Error::other("after engine stop").into())
            })))
        })?;
        let close_warnings: Vec<_> = super::log_capture::captured(&capture)
            .into_iter()
            .map(|(message, _)| message)
            .filter(|message| message.starts_with("closing http server failed"))
            .collect();
        assert_eq!(
            close_warnings,
            ["closing http server failed: after engine stop"]
        );
        assert_eq!(
            outcome.report.failures(),
            [
                (
                    CleanupDomain::Construction,
                    "application disposal failed".into()
                ),
                (CleanupDomain::Resource, "after engine stop".into()),
            ]
        );
        assert!(
            matches!(&outcome.primary, Some((RunFailureSource::Engine, LifecycleFailure::Error(error))) if error.is::<LateEngineFailure>())
        );
        assert_eq!(exit_code(&outcome), 1);
        assert_eq!(
            rendered(&outcome)?,
            concat!(
                "Construction: application disposal failed: disposal source\n",
                "Resource: after engine stop\n",
            )
        );
        Ok(())
    }

    #[test]
    fn a_clean_report_exits_zero() {
        let outcome = run_owned_server(|_, _| Ok(()));
        assert_eq!(exit_code(&outcome), 0);
    }

    #[test]
    fn a_cleanup_failure_exits_one() {
        let outcome = run_owned_server(|resources, _| {
            resources.own(
                Phase::Watchers,
                "watcher",
                Closer::new(|| Err("watcher close failed".into())),
            );
            Ok(())
        });
        assert_eq!(exit_code(&outcome), 1);
    }

    #[test]
    fn a_construction_only_report_exits_one_without_a_primary() {
        let outcome = run_owned_server(|resources, _| {
            resources.record(CleanupDomain::Construction, "construction failed");
            Ok(())
        });
        assert!(outcome.primary.is_none());
        assert_eq!(exit_code(&outcome), 1);
    }

    #[test]
    fn sigterm_takes_exit_precedence_over_a_late_engine_failure() -> Result<(), BoxError> {
        let mut outcome = run_late_engine_failure(None)?;
        assert!(
            matches!(&outcome.primary, Some((RunFailureSource::Engine, LifecycleFailure::Error(error))) if error.is::<LateEngineFailure>())
        );
        outcome.armed_signal = Some(libc::SIGTERM);
        assert_eq!(exit_code(&outcome), 143);
        assert_eq!(
            rendered(&outcome)?,
            "Construction: application disposal failed: disposal source\n"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use indexmap::{IndexMap, IndexSet};
    use plainbase_config::{ConfigLoader, RootsConfig, RootsOrigin, StorageConfig};
    use plainbase_domain::compat;
    use plainbase_domain::content::TreePath;
    use plainbase_domain::history::{
        Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError,
    };
    use plainbase_domain::root::{HistoryMode, Root, RootBackend};
    use plainbase_git::NoOpHistoryProvider;
    use tracing::Level;

    use super::log_capture::{LogCapture, captured};
    use super::*;
    use crate::lifecycle::GitMaintenanceTasks;
    use crate::runtime::git_repo::{raw_git, raw_git_with_home};
    use crate::runtime::{ObjectHistoryCallbacks, ServerOpeners, prepare_root_boot_inputs};

    type Calls = Arc<Mutex<Vec<String>>>;
    type GateCheck = Box<dyn Fn(&Calls) -> Result<(), HistoryError> + Send + Sync>;

    const WARNING: &str = "object mode with git disabled: no commit-grained history; content point-in-time recovery \
                           is your backup schedule (see the backup guidance)";

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn temp_dir(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn inert() -> Arc<GitMaintenanceTasks> {
        Arc::new(GitMaintenanceTasks::inert())
    }

    fn local_root(name: RootName, path: &Path, history: HistoryMode) -> Root {
        Root::new(
            name,
            RootBackend::Local {
                path: path.to_owned(),
            },
            true,
            history,
        )
    }

    fn record(calls: &Calls, call: String) {
        lock(calls).push(call);
    }

    /// Records `<name>:available` on every availability check, and runs `gate_check` for the history gate.
    struct RecordingProbe {
        available: bool,
        calls: Calls,
        name: &'static str,
        gate_check: GateCheck,
    }

    impl RootBootProbe for RecordingProbe {
        fn available(&self) -> Result<bool, RootStoreError> {
            record(&self.calls, format!("{}:available", self.name));
            Ok(self.available)
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            (self.gate_check)(&self.calls)
        }
    }

    /// A probe whose gate check records `<name>:gate` and passes.
    fn recording_probe(
        available: bool,
        calls: &Calls,
        name: &'static str,
    ) -> Box<dyn RootBootProbe> {
        recording_probe_with(available, calls, name, move |calls| {
            record(calls, format!("{name}:gate"));
            Ok(())
        })
    }

    fn recording_probe_with(
        available: bool,
        calls: &Calls,
        name: &'static str,
        gate_check: impl Fn(&Calls) -> Result<(), HistoryError> + Send + Sync + 'static,
    ) -> Box<dyn RootBootProbe> {
        Box::new(RecordingProbe {
            available,
            calls: Arc::clone(calls),
            name,
            gate_check: Box::new(gate_check),
        })
    }

    fn gate_failure(message: &str) -> HistoryError {
        HistoryError::Other(Box::new(io::Error::other(message.to_owned())))
    }

    #[test]
    fn availability_is_checked_before_history_and_all_ranked_roots_are_evaluated() {
        let extra_dir = temp_dir("plainbase-probe-extra");
        let primary_dir = temp_dir("plainbase-probe-primary");
        let registry = RootRegistry::of(vec![
            local_root(extra(), extra_dir.path(), HistoryMode::Auto),
            local_root(RootName::PRIMARY, primary_dir.path(), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes = IndexMap::from([
            (extra(), recording_probe(false, &calls, "extra")),
            (
                RootName::PRIMARY,
                recording_probe_with(true, &calls, "docs", |_| {
                    Err(gate_failure("git gate failed"))
                }),
            ),
        ]);

        let verdicts = root_gate_verdicts(&registry, &probes).unwrap();

        assert_eq!(
            verdicts
                .iter()
                .map(RootGateVerdict::root)
                .collect::<Vec<_>>(),
            [&extra(), &RootName::PRIMARY]
        );
        assert_eq!(
            verdicts[0],
            RootGateVerdict::Unavailable {
                root: extra(),
                path: registry
                    .by_name(&extra())
                    .and_then(Root::local_path)
                    .map(Path::to_path_buf),
            }
        );
        assert_eq!(
            verdicts[1],
            RootGateVerdict::Refused {
                root: RootName::PRIMARY,
                message: "git gate failed".to_owned(),
            }
        );
        assert_eq!(*lock(&calls), ["extra:available", "docs:available"]);
    }

    #[test]
    fn a_refused_earlier_root_does_not_prevent_evaluation_of_a_later_root() {
        let registry = RootRegistry::of(vec![
            local_root(
                RootName::PRIMARY,
                Path::new("/roots/docs"),
                HistoryMode::Auto,
            ),
            local_root(extra(), Path::new("/roots/extra"), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes = IndexMap::from([
            (
                RootName::PRIMARY,
                recording_probe_with(true, &calls, "docs", |calls| {
                    record(calls, "docs:refused".to_owned());
                    Err(gate_failure("docs refused"))
                }),
            ),
            (
                extra(),
                recording_probe_with(true, &calls, "extra", |calls| {
                    record(calls, "extra:gate".to_owned());
                    Ok(())
                }),
            ),
        ]);

        let verdicts = root_gate_verdicts(&registry, &probes).unwrap();

        assert_eq!(
            verdicts,
            [
                RootGateVerdict::Refused {
                    root: RootName::PRIMARY,
                    message: "docs refused".to_owned(),
                },
                RootGateVerdict::Ready { root: extra() },
            ]
        );
        assert_eq!(
            *lock(&calls),
            [
                "docs:available",
                "docs:refused",
                "extra:available",
                "extra:gate"
            ]
        );
    }

    /// The environment of an object-backed server over the `docs` bucket, with `data` as DATA_DIR.
    pub(super) fn object_env(data: &Path) -> IndexMap<String, String> {
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_boot_preparation/object-env.tsv"
        ));
        let storage: Vec<(&str, &str)> = compat::lines(fixture)
            .filter_map(|line| line.split_once('\t'))
            .collect();
        assert_eq!(storage.len(), 5);
        let mut env = IndexMap::from([("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned())]);
        env.extend(
            storage
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value.to_owned())),
        );
        env
    }

    #[test]
    fn object_gate_evaluation_does_not_call_deferred_history_callbacks() {
        let data_dir = temp_dir("plainbase-object-gate-deferred");
        let mut env = object_env(data_dir.path());
        env.insert("PLAINBASE_GIT_ENABLED".to_owned(), "true".to_owned());
        let config = ConfigLoader::from_env(&env, data_dir.path()).unwrap();
        let ready = [RootGateVerdict::Ready {
            root: RootName::PRIMARY,
        }];

        let unarmed_inputs =
            prepare_root_boot_inputs(&config, &*ServerOpeners::new().open_local, inert()).unwrap();
        assert_eq!(
            root_gate_verdicts(&unarmed_inputs.registry, &unarmed_inputs.probes).unwrap(),
            ready
        );

        let inputs =
            prepare_root_boot_inputs(&config, &*ServerOpeners::new().open_local, inert()).unwrap();
        let path_calls = Arc::new(AtomicUsize::new(0));
        let ship_calls = Arc::new(AtomicUsize::new(0));
        let paths = Arc::clone(&path_calls);
        let ships = Arc::clone(&ship_calls);
        inputs
            .history
            .object_history
            .arm(ObjectHistoryCallbacks {
                repo_path: Arc::new(move |_| {
                    paths.fetch_add(1, Ordering::SeqCst);
                    Ok("unused".to_owned())
                }),
                on_commit: Arc::new(move || {
                    ships.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
            })
            .unwrap();

        assert_eq!(
            root_gate_verdicts(&inputs.registry, &inputs.probes).unwrap(),
            ready
        );
        assert_eq!(path_calls.load(Ordering::SeqCst), 0);
        assert_eq!(ship_calls.load(Ordering::SeqCst), 0);
    }

    // The loop's two failures that are not verdicts.

    #[test]
    fn a_failed_availability_check_stops_the_loop_as_an_error_and_never_becomes_a_verdict() {
        struct FailingAvailability(Calls);
        impl RootBootProbe for FailingAvailability {
            fn available(&self) -> Result<bool, RootStoreError> {
                record(&self.0, "docs:available".to_owned());
                Err(RootStoreError::Other(Box::new(io::Error::other(
                    "rebind publication failed",
                ))))
            }

            fn gate_check(&self) -> Result<(), HistoryError> {
                record(&self.0, "docs:gate".to_owned());
                Ok(())
            }
        }

        let registry = RootRegistry::of(vec![
            local_root(
                RootName::PRIMARY,
                Path::new("/roots/docs"),
                HistoryMode::Auto,
            ),
            local_root(extra(), Path::new("/roots/extra"), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes: IndexMap<RootName, Box<dyn RootBootProbe>> = IndexMap::from([
            (
                RootName::PRIMARY,
                Box::new(FailingAvailability(Arc::clone(&calls))) as Box<dyn RootBootProbe>,
            ),
            (extra(), recording_probe(true, &calls, "extra")),
        ]);

        let failure = root_gate_verdicts(&registry, &probes).unwrap_err();

        let RootGateError::Availability(RootStoreError::Other(cause)) = &failure else {
            panic!("the availability failure must be returned as it is, not as {failure:?}");
        };
        assert_eq!(cause.to_string(), "rebind publication failed");
        assert_eq!(failure.to_string(), "rebind publication failed");
        assert_eq!(*lock(&calls), ["docs:available"]);
    }

    #[test]
    fn a_root_without_a_probe_stops_the_loop_naming_the_root() {
        let registry = RootRegistry::of(vec![
            local_root(
                RootName::PRIMARY,
                Path::new("/roots/docs"),
                HistoryMode::Auto,
            ),
            local_root(extra(), Path::new("/roots/extra"), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes = IndexMap::from([(RootName::PRIMARY, recording_probe(true, &calls, "docs"))]);

        let failure = root_gate_verdicts(&registry, &probes).unwrap_err();

        assert!(matches!(&failure, RootGateError::MissingProbe(root) if *root == extra()));
        assert_eq!(
            failure.to_string(),
            "no availability probe for root 'extra'"
        );
        assert_eq!(*lock(&calls), ["docs:available", "docs:gate"]);
    }

    // The warning is present exactly when object mode boots with git disabled. Git enabled
    // in object mode wires a real Git provider over the mirror, so it does not fire on every object boot.

    /// A configuration from the environment alone, over a DATA_DIR it never opens.
    fn local_config() -> PlainbaseConfig {
        let env = IndexMap::from([(
            "DATA_DIR".to_owned(),
            "/plainbase-config-test-unused".to_owned(),
        )]);
        ConfigLoader::from_env(&env, &std::env::current_dir().unwrap()).unwrap()
    }

    fn object_config() -> PlainbaseConfig {
        let mut config = local_config();
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some("https://acct.example.com".to_owned()),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        };
        config
    }

    /// Reports an enabled history and otherwise answers as the no-op adapter.
    struct EnabledHistoryStub;

    impl HistoryProvider for EnabledHistoryStub {
        fn enabled(&self) -> bool {
            true
        }

        fn commit(
            &self,
            path: &TreePath,
            bytes: &[u8],
            author: Option<&CommitIdentity>,
            committer: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            NoOpHistoryProvider.commit(path, bytes, author, committer)
        }

        fn commit_changes(
            &self,
            changes: &[HistoryChange],
            message: &str,
            author: &CommitIdentity,
            committer: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            NoOpHistoryProvider.commit_changes(changes, message, author, committer)
        }

        fn last_commits(
            &self,
            paths: &[TreePath],
        ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            NoOpHistoryProvider.last_commits(paths)
        }

        fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            NoOpHistoryProvider.log(path, limit)
        }

        fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
            NoOpHistoryProvider.diff(from, to, path)
        }

        fn prepare(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn current_head(&self) -> Option<String> {
            None
        }

        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            false
        }

        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            None
        }
    }

    #[test]
    fn object_mode_with_a_no_op_history_provider_gets_the_exact_git_disabled_warning() {
        let warning =
            object_mode_git_disabled_warning(&object_config(), &NoOpHistoryProvider).unwrap();

        assert!(warning.contains("object mode"));
        assert!(warning.contains("git disabled"));
        assert!(warning.contains("backup"));
        assert_eq!(warning, WARNING);
    }

    #[test]
    fn object_mode_an_enabled_history_provider_no_warn_git_over_the_mirror_once_it_exists() {
        assert_eq!(
            object_mode_git_disabled_warning(&object_config(), &EnabledHistoryStub),
            None
        );
    }

    #[test]
    fn local_mode_never_warns_git_enabled_or_not() {
        assert_eq!(
            object_mode_git_disabled_warning(&local_config(), &NoOpHistoryProvider),
            None
        );
        assert_eq!(
            object_mode_git_disabled_warning(&local_config(), &EnabledHistoryStub),
            None
        );
    }

    #[test]
    fn the_accessor_result_fed_through_the_facade_exactly_as_serve_does_logs_exactly_one_backup_warn()
     {
        // Serve logs the accessor's result as one WARN; this reproduces that single emit step, not a whole boot.
        let capture = LogCapture::new(Level::WARN, None);
        tracing::subscriber::with_default(capture.clone(), || {
            if let Some(warning) =
                object_mode_git_disabled_warning(&object_config(), &NoOpHistoryProvider)
            {
                tracing::warn!("{warning}");
            }
        });

        let warns = captured(&capture)
            .into_iter()
            .filter(|(message, _)| message.contains("backup"))
            .count();
        assert_eq!(warns, 1);
    }

    // The boot-gate halves of the retired local migrate and provision commands: each prepares the boot inputs through
    // the production opener and runs the real loop, then requires that nothing on disk changed.

    /// A canonical temp directory holding the content directory `content_name`. `data_dir` is the candidate's DATA_DIR
    /// and is never created.
    struct GateFixture {
        _temp: tempfile::TempDir,
        base: PathBuf,
        content: PathBuf,
        data_dir: PathBuf,
    }

    fn gate_fixture(prefix: &str, content_name: &str, data_dir_name: &str) -> GateFixture {
        let temp = temp_dir(prefix);
        let base = fs::canonicalize(temp.path()).unwrap();
        let content = base.join(content_name);
        fs::create_dir(&content).unwrap();
        GateFixture {
            _temp: temp,
            content,
            data_dir: base.join(data_dir_name),
            base,
        }
    }

    /// A local configuration whose only root is `docs` at `content` with `history`, and `git.enabled` unset.
    fn single_root_config(
        content: &Path,
        data_dir: &Path,
        history: HistoryMode,
    ) -> PlainbaseConfig {
        let mut config = PlainbaseConfig::new(
            content.to_owned(),
            data_dir.to_owned(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.roots = Arc::new(
            RootsConfig::of(
                vec![local_root(RootName::PRIMARY, content, history)],
                RootsOrigin::Explicit,
                true,
                IndexSet::new(),
            )
            .unwrap(),
        );
        config
    }

    fn boot_gate(config: &PlainbaseConfig) -> Vec<RootGateVerdict> {
        let inputs =
            prepare_root_boot_inputs(config, &*ServerOpeners::new().open_local, inert()).unwrap();
        root_gate_verdicts(&inputs.registry, &inputs.probes).unwrap()
    }

    /// One entry's identity, mode, link count, size and modification time, with its link target or file bytes.
    type Entry = ((u64, u64, u32, u64, u64, i64, i64), Option<Vec<u8>>);

    /// `base` and every entry under it, by path relative to `base` (`base` itself is the empty path), without following
    /// links. `base`'s own entry shows an entry created and removed directly under it, through its modification time.
    fn tree(base: &Path) -> BTreeMap<PathBuf, Entry> {
        let mut entries = BTreeMap::new();
        let mut pending = vec![base.to_owned()];
        while let Some(path) = pending.pop() {
            let metadata = fs::symlink_metadata(&path).unwrap();
            let content = if metadata.is_symlink() {
                Some(
                    fs::read_link(&path)
                        .unwrap()
                        .into_os_string()
                        .into_encoded_bytes(),
                )
            } else if metadata.is_file() {
                Some(fs::read(&path).unwrap())
            } else {
                pending.extend(
                    fs::read_dir(&path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
                None
            };
            let attributes = (
                metadata.dev(),
                metadata.ino(),
                metadata.mode(),
                metadata.nlink(),
                metadata.size(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            );
            entries.insert(
                path.strip_prefix(base).unwrap().to_owned(),
                (attributes, content),
            );
        }
        entries
    }

    fn ready() -> Vec<RootGateVerdict> {
        vec![RootGateVerdict::Ready {
            root: RootName::PRIMARY,
        }]
    }

    #[test]
    fn valid_auto_and_native_real_repositories_pass_public_proposal_without_source_content_git_or_destination_writes()
     {
        for history in [HistoryMode::Auto, HistoryMode::Native] {
            let fixture = gate_fixture("plainbase-migration-owned-", "content", "destination");
            raw_git(&fixture.content, &["init", "-q"]);
            let config = single_root_config(&fixture.content, &fixture.data_dir, history);
            let before = tree(&fixture.base);
            // The snapshot reaches into the repository, so a write anywhere under the base would show.
            assert!(before.contains_key(Path::new("content/.git/HEAD")));

            assert_eq!(boot_gate(&config), ready(), "{history:?}");

            assert_eq!(tree(&fixture.base), before, "{history:?}");
            assert!(!fixture.data_dir.exists(), "{history:?}");
        }
    }

    #[test]
    fn equivalent_invalid_native_history_is_refused_by_real_local_boot_with_no_filesystem_writes() {
        let fixture = gate_fixture("plainbase-migration-owned-", "content", "destination");
        let config = single_root_config(&fixture.content, &fixture.data_dir, HistoryMode::Native);
        let before = tree(&fixture.base);

        let verdicts = boot_gate(&config);

        let [RootGateVerdict::Refused { root, message }] = verdicts.as_slice() else {
            panic!("the native root must be refused, not {verdicts:?}");
        };
        assert_eq!(*root, RootName::PRIMARY);
        assert!(
            message.starts_with(&format!(
                "the root at {} declares `history = native`, but it has no `.git` DIRECTORY of its own (check 1).",
                fixture.content.display()
            )),
            "{message}"
        );
        assert_eq!(tree(&fixture.base), before);
        assert!(!fixture.content.join(".git").exists());
        assert!(!fixture.data_dir.join("git-home").exists());
    }

    #[test]
    fn shared_auto_history_gate_inspects_non_git_and_valid_repositories_unchanged_and_refuses_corrupt_git()
     {
        let fixture = gate_fixture("pb-preview", "content ü", "state");
        // The candidate names only CONTENT_DIR, so its `docs` root is synthesized with `history = auto`.
        let config = PlainbaseConfig::new(
            fixture.content.clone(),
            fixture.data_dir.clone(),
            "127.0.0.1".to_owned(),
            8080,
        );

        let before = tree(&fixture.base);
        assert_eq!(boot_gate(&config), ready());
        assert_eq!(tree(&fixture.base), before);

        raw_git_with_home(&fixture.content, Some(&fixture.base), &["init", "--quiet"]);
        let initialized = tree(&fixture.base);
        assert_eq!(boot_gate(&config), ready());
        assert_eq!(tree(&fixture.base), initialized);

        fs::remove_dir_all(fixture.content.join(".git")).unwrap();
        fs::create_dir(fixture.content.join(".git")).unwrap();
        fs::write(fixture.content.join(".git/HEAD"), "corrupt-sentinel").unwrap();
        let corrupt = tree(&fixture.base);
        let verdicts = boot_gate(&config);
        let [RootGateVerdict::Refused { root, message }] = verdicts.as_slice() else {
            panic!("the corrupt repository must be refused, not {verdicts:?}");
        };
        assert_eq!(*root, RootName::PRIMARY);
        assert!(
            message.starts_with(&format!(
                "Git mode is on but the repository at {} is not accessible (",
                fixture.content.display()
            )),
            "{message}"
        );
        assert_eq!(tree(&fixture.base), corrupt);
    }

    #[test]
    fn public_proposal_captures_canonical_authority_and_runs_real_local_native_history_gate_without_writes()
     {
        let fixture = gate_fixture("pb-migration-native-owned-", "content ü", "destination");
        fs::write(
            fixture.content.join("owner.md"),
            "preserve content and Git authority\n",
        )
        .unwrap();
        raw_git(&fixture.content, &["init", "-q"]);
        std::os::unix::fs::symlink(&fixture.content, fixture.base.join("content-alias")).unwrap();
        let config = single_root_config(&fixture.content, &fixture.data_dir, HistoryMode::Native);
        let before = tree(&fixture.base);

        assert_eq!(boot_gate(&config), ready());

        assert_eq!(tree(&fixture.base), before);
        assert!(!fixture.data_dir.exists());
    }
}
