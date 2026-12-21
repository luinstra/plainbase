//! REST harness for requests across multiple configured roots.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::Router;
use indexmap::IndexMap;
use plainbase_cli::runtime::{BootRootSignals, LocalStoreInputs, RootBootProbe, RootStoreFactory};
use plainbase_cli::{RootGateVerdict, root_gate_verdicts};
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::{
    ContentPathPolicy, TreePath, WatchCallbacks, WatchCoverage, WatchHandle,
};
use plainbase_domain::history::{HistoryError, HistoryProvider};
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, PageCheckpointRepository, Supersession};
use plainbase_domain::root::{
    BreakCause, HistoryMode, Root, RootAvailability, RootBackend, RootConvergence, RootName,
    RootNameError, RootRegistry, RootStoreEntry, RootStores, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, Alarm, AlarmAction, CommitGlob, IdProvider, IndexBuilder,
    IndexBuilderSource, PageRootResolver, RebuildScheduler, RootStoreError, UuidV7IdProvider,
};
use plainbase_fs::{IgnoreRules, LocalContentStore};
use plainbase_git::NoOpHistoryProvider;
use plainbase_http::RouteParts;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_store::app_db::{
    SqliteAuditRepository, SqliteDirtyPageRepository, SqliteProposalRepository,
};
use plainbase_store::search::Fts5SearchProvider;
use plainbase_testkit::{FakeWatches, IndexHarness, IndexHarnessOptions, write_page};
use tempfile::TempDir;

use super::rest::{
    BoxError, HistoriesByRoot, PrincipalOverride, TestRouteOptions, rest_client, test_route_context,
};

pub type IndexFixtureFactory<T> = Box<dyn FnOnce(&IndexHarness) -> Arc<T>>;

#[derive(Default)]
pub struct MultiRootRestOptions {
    /// Each direct-commit glob keeps the root under which it was configured.
    pub globs: Vec<CommitGlob>,
    pub enforced: bool,
    pub extract: Option<PrincipalOverride>,
    pub histories: Option<HistoriesByRoot>,
    /// Most fixtures drive rebuilds directly. Enable real watches to test idle root loss.
    pub live_watchers: bool,
    /// Runs after the first rebuild so a fake can use the identity assigned to a seeded page.
    pub resolver_factory: Option<IndexFixtureFactory<PageRootResolver>>,
    /// Use the same fake identity repository as the resolver to exercise unverified absence.
    pub absence_factory: Option<IndexFixtureFactory<AbsenceClassifier>>,
}

impl fmt::Debug for MultiRootRestOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MultiRootRestOptions")
            .field("enforced", &self.enforced)
            .field("live_watchers", &self.live_watchers)
            .finish_non_exhaustive()
    }
}

/// Owns the retained identity and search state of a possibly degraded multi-root fixture.
/// The test supplies the stores and probes, while the shared boot gate decides availability.
pub struct MultiRootRestHarness {
    index: Option<IndexHarness>,
    stores_by_root: IndexMap<RootName, Arc<LocalContentStore>>,
    /// Roots selected for observation, even when the test drives rebuilds without watch threads.
    pub watched: Vec<RootName>,
    watchers: Vec<Box<dyn WatchHandle>>,
    scheduler: Option<Arc<RebuildScheduler>>,
    _watch_state: TempDir,
}

impl fmt::Debug for MultiRootRestHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MultiRootRestHarness")
            .field("index", &self.index)
            .field("watched", &self.watched)
            .finish_non_exhaustive()
    }
}

impl MultiRootRestHarness {
    pub fn new(roots: Vec<Root>) -> Result<Self, BoxError> {
        let registry = Arc::new(RootRegistry::of(roots)?);
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let watch_state = tempfile::Builder::new()
            .prefix("plainbase-multiroot-watch")
            .tempdir()?;
        let signals = Arc::new(BootRootSignals::new());
        let watches = FakeWatches::default();
        let mut stores_by_root = IndexMap::new();
        let mut sources = Vec::new();
        // Construction is inert even for a missing path. Availability suppresses scans and watches.
        for root in registry.roots() {
            let path = local_path(root)?;
            let loss_state = availability.clone();
            let loss_root = root.name.clone();
            let rebind = signals.clone();
            let rebind_root = root.name.clone();
            let store = Arc::new(RootStoreFactory::local(LocalStoreInputs {
                root: path.to_owned(),
                ignore_rules: IgnoreRules::default(),
                exclusions: vec![watch_state.path().to_owned()],
                root_name: root.name.clone(),
                on_root_unavailable: Arc::new(move || {
                    loss_state.mark_unavailable(&loss_root, UnavailableCause::Vanished);
                }),
                // A replacement tree can still serve, but epochs earned over the old tree expire.
                on_identity_rebind: Arc::new(move || {
                    rebind
                        .broke(rebind_root.clone(), BreakCause::IdentityRebind)
                        .map_err(|failure| RootStoreError::Other(Box::new(failure)))
                }),
                policy: Arc::new(ContentPathPolicy::legacy()),
                data_dir: watch_state.path().to_owned(),
                watch_backend: Some(watches.factory()),
            })?);
            sources.push(IndexBuilderSource::new(
                root.clone(),
                store.clone(),
                Arc::new(NoOpHistoryProvider),
            ));
            stores_by_root.insert(root.name.clone(), store);
        }
        // Explicit sources supply all scan paths. The index fixture owns the real FTS listener and
        // wires it to the same policies and retired-ID repository as targeted search updates.
        let index = IndexHarness::with_options(
            local_path(registry.primary())?,
            IndexHarnessOptions {
                root_registry: Some(registry.clone()),
                availability: Some(availability),
                sources: Some(sources),
                ..IndexHarnessOptions::default()
            },
        )?;
        let epochs = index.epochs.clone();
        let harness = Self {
            index: Some(index),
            stores_by_root,
            watched: Vec::new(),
            watchers: Vec::new(),
            scheduler: None,
            _watch_state: watch_state,
        };
        signals.arm(move |root, cause| epochs.broke(root, cause))?;
        Ok(harness)
    }

    pub fn index(&self) -> &IndexHarness {
        // Only teardown takes the index, after which no caller can borrow the harness again.
        self.index.as_ref().expect("open fixture owns its index")
    }

    pub fn registry(&self) -> &Arc<RootRegistry> {
        &self.index().root_registry
    }

    pub fn availability(&self) -> &Arc<RootAvailability> {
        &self.index().availability
    }

    /// Health and observation proofs must see the exact coverage written by the watchers.
    pub fn convergence(&self) -> &Arc<RootConvergence> {
        &self.index().convergence
    }

    pub fn search_provider(&self) -> &Arc<Fts5SearchProvider> {
        &self.index().search_provider
    }

    pub fn builder(&self) -> &Arc<IndexBuilder> {
        &self.index().builder
    }

    pub fn id_map(&self) -> &Arc<dyn IdMapRepository> {
        &self.index().id_map
    }

    pub fn checkpoints(&self) -> &Arc<dyn PageCheckpointRepository> {
        &self.index().checkpoints
    }

    pub fn dirty_pages(&self) -> &Arc<SqliteDirtyPageRepository> {
        &self.index().dirty_pages
    }

    pub fn proposals(&self) -> &Arc<SqliteProposalRepository> {
        &self.index().proposal_repository
    }

    pub fn audit(&self) -> &Arc<SqliteAuditRepository> {
        &self.index().audit_repository
    }

    pub fn store(&self, root: &str) -> Result<&Arc<LocalContentStore>, BoxError> {
        let root = RootName::require(root)?;
        self.stores_by_root.get(&root).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no content store for root '{root}'"),
            )
            .into()
        })
    }

    /// The domain lookup resolves to the same stores used by the scans and boot probes.
    pub fn stores(&self) -> Arc<RootStores> {
        Arc::new(RootStores::new(
            self.stores_by_root
                .iter()
                .map(|(name, store)| {
                    (
                        name.clone(),
                        RootStoreEntry {
                            store: store.clone(),
                            manifests: None,
                        },
                    )
                })
                .collect(),
        ))
    }

    /// Seed before watching or rebuilding so the first scan cannot label a boot miss as a vanished root.
    /// The caller owns the unsealed route parts and can install fixture overrides before mounting.
    pub fn boot(&mut self, options: MultiRootRestOptions) -> Result<RouteParts, BoxError> {
        self.seed_boot_availability(options.histories.as_ref())?;
        self.register_watchers(options.live_watchers)?;
        self.builder().rebuild()?;
        let index = self.index();
        test_route_context(
            index,
            self.search_provider().clone(),
            TestRouteOptions {
                histories_by_root: options.histories,
                enforced: options.enforced,
                agent_direct_commit_globs: options.globs,
                extract: options.extract,
                convergence: Some(self.convergence().clone()),
                resolver: options.resolver_factory.map(|factory| factory(index)),
                absence: Some(
                    options
                        .absence_factory
                        .map_or_else(|| index.absence.clone(), |factory| factory(index)),
                ),
                ..TestRouteOptions::default()
            },
        )
    }

    /// Run the real ranked gate with local test probes, without opening a serve process.
    pub fn seed_boot_availability(
        &self,
        histories: Option<&HistoriesByRoot>,
    ) -> Result<(), BoxError> {
        let probes = self
            .stores_by_root
            .iter()
            .map(|(root, store)| {
                let history = histories.map_or_else(
                    || Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
                    |lookup| lookup(root),
                );
                let probe: Box<dyn RootBootProbe> = Box::new(LocalBootProbe {
                    store: store.clone(),
                    history,
                });
                (root.clone(), probe)
            })
            .collect();
        for verdict in root_gate_verdicts(self.registry(), &probes)? {
            if let RootGateVerdict::Unavailable { root, .. } = verdict {
                self.availability()
                    .mark_unavailable(&root, UnavailableCause::MissingAtBoot);
            }
        }
        Ok(())
    }

    fn register_watchers(&mut self, live_watchers: bool) -> Result<(), BoxError> {
        let serving = self.availability().current();
        let serving_roots = self
            .stores_by_root
            .keys()
            .filter(|root| serving.is_available(root));
        let watched_from = self.watched.len();
        self.watched.extend(serving_roots.cloned());
        let serving_roots = &self.watched[watched_from..];
        // Tests that drive rebuilds supply the same observation precondition and can report a break themselves.
        let epochs = self.index().epochs.clone();
        for root in serving_roots {
            epochs.observing(root)?;
        }
        if live_watchers {
            let builder = self.builder().clone();
            let convergence = self.convergence().clone();
            let scheduler = RebuildScheduler::new(
                move || {
                    builder.rebuild()?;
                    Ok(())
                },
                Arc::new(TracingAlarm {
                    alarm: ExecutorAlarm::new()?,
                    dispatch: tracing::dispatcher::get_default(Clone::clone),
                }),
            );
            self.scheduler = Some(scheduler.clone());
            for root in serving_roots {
                let coverage_root = root.clone();
                let break_root = root.clone();
                let convergence = convergence.clone();
                let epochs = epochs.clone();
                let scheduler = scheduler.clone();
                let mut callbacks = WatchCallbacks::new(move |_| scheduler.schedule());
                // The store reports disappearance through availability. Partial coverage goes to health and
                // observation breaks revoke proof authority while the root can still serve.
                callbacks.on_coverage = Box::new(move |coverage| {
                    convergence.record(&coverage_root, coverage == WatchCoverage::Whole);
                    Ok(())
                });
                callbacks.on_break = Box::new(move |cause| Ok(epochs.broke(&break_root, cause)?));
                let watcher = self.store(root.value())?.watch(callbacks)?;
                self.watchers.push(watcher);
            }
        }
        Ok(())
    }

    /// Seed durable rows for a root removed from the configuration between restarts.
    pub fn detached_root(&self, name: &str, path: &str, id: PageId) -> Result<(), BoxError> {
        let root = self.require_detached(name)?;
        let target = RootedPath {
            root: root.clone(),
            path: TreePath::require(path)?,
        };
        self.id_map()
            .bind(&target, id, false, &Supersession::none())?;
        let mut checkpoints = self.checkpoints().load();
        let url_path = TreePath::require(path.strip_suffix(".md").unwrap_or(path))?;
        checkpoints.insert(RootedPageId { root, id }, Some(url_path));
        Ok(self.checkpoints().replace(&checkpoints)?)
    }

    /// Seed a binding without a scanned page, so the boot arm can distinguish 503 from 404.
    pub fn id_map_only(&self, root: &str, path: &str, id: PageId) -> Result<(), BoxError> {
        let target = RootedPath {
            root: RootName::require(root)?,
            path: TreePath::require(path)?,
        };
        self.id_map()
            .bind(&target, id, false, &Supersession::none())?;
        Ok(())
    }

    /// Displace the ID through the public bind path. The resolver filters the resulting tombstone
    /// for the detached root, so its permalink stays missing.
    pub fn detached_tombstone(&self, name: &str, path: &str, id: PageId) -> Result<(), BoxError> {
        let root = self.require_detached(name)?;
        let target = RootedPath {
            root: root.clone(),
            path: TreePath::require(path)?,
        };
        self.id_map()
            .bind(&target, id, false, &Supersession::none())?;
        self.id_map().bind(
            &target,
            UuidV7IdProvider.next(),
            false,
            &Supersession::none(),
        )?;
        if self.id_map().retired_at(&root, id)?.is_none() {
            return Err(io::Error::other(format!(
                "expected '{id}' to be tombstoned by the displacing bind"
            ))
            .into());
        }
        Ok(())
    }

    fn require_detached(&self, name: &str) -> Result<RootName, BoxError> {
        let root = RootName::require(name)?;
        if self.registry().by_name(&root).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("'{name}' must NOT be in the registry - that is what makes it detached"),
            )
            .into());
        }
        Ok(root)
    }

    pub fn close(mut self) -> Result<(), BoxError> {
        self.close_owned()
    }

    fn close_owned(&mut self) -> Result<(), BoxError> {
        // Join watchers before the scheduler, since they can still queue rebuilds. Join the
        // scheduler before closing the index and its search database, even after a close error.
        let closes = self
            .watchers
            .drain(..)
            .map(|watcher| watcher.close().map_err(BoxError::from))
            .chain(std::iter::once_with(|| {
                self.scheduler
                    .take()
                    .map_or(Ok(()), |scheduler| scheduler.close())
            }))
            .chain(std::iter::once_with(|| {
                self.index.take().map_or(Ok(()), IndexHarness::close)
            }));
        finish_rest_fixture(Ok(Ok(())), closes)
    }
}

impl Drop for MultiRootRestHarness {
    fn drop(&mut self) {
        let _ = catch_unwind(AssertUnwindSafe(|| self.close_owned()));
    }
}

fn local_path(root: &Root) -> io::Result<&Path> {
    root.local_path()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "root has no local path"))
}

struct LocalBootProbe {
    store: Arc<LocalContentStore>,
    history: Arc<dyn HistoryProvider>,
}

impl RootBootProbe for LocalBootProbe {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.store.available()
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        self.history.gate_check()
    }
}

struct TracingAlarm {
    alarm: ExecutorAlarm,
    dispatch: tracing::Dispatch,
}

impl Alarm for TracingAlarm {
    fn after(&self, delay_millis: i64, action: AlarmAction) -> Result<(), BoxError> {
        let dispatch = self.dispatch.clone();
        self.alarm.after(
            delay_millis,
            Box::new(move || tracing::dispatcher::with_default(&dispatch, action)),
        )
    }

    fn close(&self) -> Result<(), BoxError> {
        self.alarm.close()
    }
}

/// Describes a local configured root with independently selectable write and history policy.
pub fn test_root(
    name: &str,
    path: &Path,
    editable: bool,
    history: HistoryMode,
) -> Result<Root, RootNameError> {
    Ok(Root::new(
        RootName::require(name)?,
        RootBackend::Local {
            path: path.to_owned(),
        },
        editable,
        history,
    ))
}

/// Runs against the caller's mounted routes using the shared REST layers and scoped fixture ownership.
pub fn multi_root_test<T>(
    roots: Vec<Root>,
    options: MultiRootRestOptions,
    mount: impl FnOnce(RouteParts) -> Router,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let mut harness = MultiRootRestHarness::new(roots)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let parts = harness.boot(options)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let router = rest_client(mount(parts))?;
        runtime.block_on(block(router, &harness))
    }));
    // Drop the router and join its request runtime before closing the databases, including on unwind.
    finish_rest_fixture(outcome, [harness.close()])
}

/// Keeps the callback failure or first close failure primary and retains later close failures.
pub fn finish_rest_fixture<T>(
    outcome: std::thread::Result<Result<T, BoxError>>,
    closes: impl IntoIterator<Item = Result<(), BoxError>>,
) -> Result<T, BoxError> {
    let mut suppressed = closes
        .into_iter()
        .filter_map(Result::err)
        .collect::<Vec<_>>();
    if suppressed.is_empty() {
        return outcome.unwrap_or_else(|payload| resume_unwind(payload));
    }
    let primary = match outcome {
        Ok(Ok(_)) => suppressed.remove(0),
        Ok(Err(error)) => error,
        Err(payload) => Box::new(FixturePanic::new(payload)),
    };
    if suppressed.is_empty() {
        return Err(primary);
    }
    Err(Box::new(RestFixtureFailure {
        primary,
        suppressed,
    }))
}

#[derive(Debug)]
struct RestFixtureFailure {
    primary: BoxError,
    suppressed: Vec<BoxError>,
}

impl fmt::Display for RestFixtureFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.primary)?;
        for failure in &self.suppressed {
            write!(f, "\nSuppressed during REST fixture close: {failure}")?;
        }
        Ok(())
    }
}

impl Error for RestFixtureFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.primary.as_ref())
    }
}

// With close failures, report a test error so the runner can display all causes of a failed unwind.
#[derive(Debug)]
struct FixturePanic {
    message: String,
    _payload: Mutex<Box<dyn Any + Send>>,
}

impl fmt::Display for FixturePanic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "REST fixture callback panicked: {}", self.message)
    }
}

impl Error for FixturePanic {}

impl FixturePanic {
    fn new(payload: Box<dyn Any + Send>) -> Self {
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload")
            .to_owned();
        Self {
            message,
            _payload: Mutex::new(payload),
        }
    }
}

/// Writes the exact UTF-8 page, including its trailing newline, creating parent directories.
pub fn seed_page(root: &Path, relative_path: &str, title: &str, body: &str) -> io::Result<()> {
    write_page(
        root,
        relative_path,
        &format!("---\ntitle: {title}\n---\n\n# {title}\n\n{body}\n"),
    )
}
