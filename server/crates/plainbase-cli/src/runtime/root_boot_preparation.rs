//! Root preparation before the DATA_DIR lock: local stores, history selection and boot probes.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use indexmap::IndexMap;
use plainbase_config::{PlainbaseConfig, StorageBackend};
use plainbase_domain::compat;
use plainbase_domain::content::ContentPathPolicy;
use plainbase_domain::history::{HistoryError, HistoryProvider};
use plainbase_domain::root::{
    BreakCause, Root, RootAvailability, RootName, RootRegistry, RootRegistryError, UnavailableCause,
};
use plainbase_domain::service::RootStoreError;
use plainbase_fs::{IgnoreRules, LocalContentPolicyError, LocalContentStore, content_policies};
use plainbase_git::{RepoPathError, RepoPathResolver};

use crate::lifecycle::GitMaintenanceTasks;
use crate::runtime::{
    BootRootSignals, DeferredObjectHistory, LocalStoreInputs, RootHistorySelection,
    RootHistorySelectionError, prepare_root_history_selection,
};

/// Builds one root's local store from its prepared inputs, on the caller's thread.
type LocalOpener<'a> = dyn Fn(LocalStoreInputs) -> io::Result<Arc<LocalContentStore>> + 'a;

/// One root's pre-lock boot checks: whether its store is there, then its history gate.
pub trait RootBootProbe: Send + Sync {
    /// A failed identity-rebind announcement is returned here, by the probe call that rebound.
    fn available(&self) -> Result<bool, RootStoreError>;

    fn gate_check(&self) -> Result<(), HistoryError>;
}

/// Everything boot prepares before the DATA_DIR lock. The stores, callbacks and history adapters here are the ones the
/// server goes on to serve, so the gate probes and later wiring observe the same instances.
pub struct RootBootInputs {
    pub registry: RootRegistry,
    pub ignore_rules: IgnoreRules,
    pub availability: Arc<RootAvailability>,
    pub local_stores: IndexMap<RootName, Arc<LocalContentStore>>,
    pub signals: Arc<BootRootSignals>,
    pub history: RootHistorySelection,
    pub probes: IndexMap<RootName, Box<dyn RootBootProbe>>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for RootBootInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RootBootInputs")
            .field("registry", &self.registry)
            .field(
                "local_stores",
                &self.local_stores.keys().collect::<Vec<_>>(),
            )
            .field("history", &self.history)
            .finish_non_exhaustive()
    }
}

/// Why boot preparation stopped. Each wrapped failure keeps its own message, so serve and the root commands report it
/// as the failing component wrote it.
#[derive(Debug)]
pub enum RootBootPreparationError {
    /// The configured roots do not form a registry.
    Registry(RootRegistryError),
    /// A root's content policy could not be compiled.
    Policy(LocalContentPolicyError),
    /// The local store opener failed.
    OpenLocal(io::Error),
    /// A root that needs a local store has none, because its local input was omitted.
    MissingLocalStore(RootName),
    /// A per-root map built from the same registry has no entry for this root.
    MissingKey(RootName),
    /// The history selection cannot wire this topology.
    History(RootHistorySelectionError),
}

impl fmt::Display for RootBootPreparationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Registry(failure) => fmt::Display::fmt(failure, f),
            Self::Policy(failure) => fmt::Display::fmt(failure, f),
            Self::OpenLocal(failure) => fmt::Display::fmt(failure, f),
            Self::MissingLocalStore(root) => write!(
                f,
                "no prepared LOCAL store for root '{root}': the required LOCAL input was omitted"
            ),
            Self::MissingKey(root) => write!(
                f,
                "no boot input for root '{root}' in a per-root map built from the registry"
            ),
            Self::History(failure) => fmt::Display::fmt(failure, f),
        }
    }
}

impl Error for RootBootPreparationError {
    // A wrapped failure is shown as itself, so its own cause comes next in a chain and its text never repeats.
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registry(failure) => failure.source(),
            Self::Policy(failure) => failure.source(),
            Self::OpenLocal(failure) => failure.source(),
            Self::History(failure) => failure.source(),
            Self::MissingLocalStore(_) | Self::MissingKey(_) => None,
        }
    }
}

impl From<RootRegistryError> for RootBootPreparationError {
    fn from(failure: RootRegistryError) -> Self {
        Self::Registry(failure)
    }
}

impl From<LocalContentPolicyError> for RootBootPreparationError {
    fn from(failure: LocalContentPolicyError) -> Self {
        Self::Policy(failure)
    }
}

impl From<RootHistorySelectionError> for RootBootPreparationError {
    fn from(failure: RootHistorySelectionError) -> Self {
        Self::History(failure)
    }
}

/// Opens every local store through `open_local`, selects each root's history and binds one probe per root, primary
/// first and then the extras in registry order. In object mode the primary is the bucket, so no local store is opened
/// for it and its probe answers available: before hydration a missing mirror is the honest empty state.
pub fn prepare_root_boot_inputs(
    config: &PlainbaseConfig,
    open_local: &LocalOpener<'_>,
    maintenance_tasks: Arc<GitMaintenanceTasks>,
) -> Result<RootBootInputs, RootBootPreparationError> {
    let registry = RootRegistry::of(config.roots.list().to_vec())?;
    let ignore_rules = IgnoreRules::default();
    let availability = Arc::new(RootAvailability::new(Arc::new(compat::SystemClock)));
    let signals = Arc::new(BootRootSignals::new());
    let policies = content_policies(
        &registry,
        config.main_content_root(),
        &config.data_dir,
        &ignore_rules,
    )?;
    let opener = PreparedLocalOpener {
        config,
        ignore_rules: &ignore_rules,
        availability: &availability,
        signals: &signals,
        policies: &policies,
        open_local,
    };
    let primary = registry.primary();
    let object_mode = config.storage.backend == StorageBackend::Object;
    let mut local_stores = IndexMap::new();
    if !object_mode && let Some(local_path) = primary.local_path() {
        local_stores.insert(primary.name.clone(), opener.open(primary, local_path)?);
    }
    for root in registry.extras() {
        if let Some(local_path) = root.local_path() {
            local_stores.insert(root.name.clone(), opener.open(root, local_path)?);
        }
    }
    require_prepared_local_stores(object_mode, &registry, &local_stores)?;

    let object_history = Arc::new(DeferredObjectHistory::new());
    let primary_repo_path = if object_mode {
        deferred_repo_path(&object_history)
    } else {
        local_repo_path(local_store(&local_stores, primary)?)
    };
    let extra_repo_paths: HashMap<RootName, RepoPathResolver> = registry
        .extras()
        .filter_map(|root| {
            local_stores
                .get(&root.name)
                .map(|store| (root.name.clone(), local_repo_path(store)))
        })
        .collect();
    let history = prepare_root_history_selection(
        config,
        &registry,
        primary_repo_path,
        &extra_repo_paths,
        object_history,
        Arc::new(OnceLock::new()),
        maintenance_tasks,
    )?;

    let mut probes: IndexMap<RootName, Box<dyn RootBootProbe>> = IndexMap::new();
    probes.insert(
        primary.name.clone(),
        Box::new(PreparedProbe {
            store: if object_mode {
                None
            } else {
                Some(Arc::clone(local_store(&local_stores, primary)?))
            },
            history: selected_provider(&history, primary)?,
        }),
    );
    for root in registry.extras() {
        probes.insert(
            root.name.clone(),
            Box::new(PreparedProbe {
                store: Some(Arc::clone(local_store(&local_stores, root)?)),
                history: selected_provider(&history, root)?,
            }),
        );
    }
    Ok(RootBootInputs {
        registry,
        ignore_rules,
        availability,
        local_stores,
        signals,
        history,
        probes,
        policies,
    })
}

/// In object mode only the extras are local; otherwise every root is. The first root without a store, in registry
/// order, is refused.
fn require_prepared_local_stores(
    object_mode: bool,
    registry: &RootRegistry,
    local_stores: &IndexMap<RootName, Arc<LocalContentStore>>,
) -> Result<(), RootBootPreparationError> {
    let missing = if object_mode {
        registry
            .extras()
            .find(|root| !local_stores.contains_key(&root.name))
    } else {
        registry
            .roots()
            .iter()
            .find(|root| !local_stores.contains_key(&root.name))
    };
    match missing {
        Some(root) => Err(RootBootPreparationError::MissingLocalStore(
            root.name.clone(),
        )),
        None => Ok(()),
    }
}

fn local_store<'a>(
    local_stores: &'a IndexMap<RootName, Arc<LocalContentStore>>,
    root: &Root,
) -> Result<&'a Arc<LocalContentStore>, RootBootPreparationError> {
    local_stores
        .get(&root.name)
        .ok_or_else(|| RootBootPreparationError::MissingKey(root.name.clone()))
}

fn selected_provider(
    history: &RootHistorySelection,
    root: &Root,
) -> Result<Arc<dyn HistoryProvider>, RootBootPreparationError> {
    history
        .by_root
        .get(&root.name)
        .map(|selected| selected.provider())
        .ok_or_else(|| RootBootPreparationError::MissingKey(root.name.clone()))
}

fn local_repo_path(store: &Arc<LocalContentStore>) -> RepoPathResolver {
    let store = Arc::clone(store);
    Arc::new(move |path| Ok(store.resolve_repo_relative_path(path)))
}

/// The object mirror's paths resolve through callbacks armed after the lock, so a commit before then is refused with
/// the unarmed message.
pub(crate) fn deferred_repo_path(history: &Arc<DeferredObjectHistory>) -> RepoPathResolver {
    let history = Arc::clone(history);
    Arc::new(move |path| {
        history
            .repo_path(path)
            .map_err(|failure| RepoPathError::new(failure.to_string()))
    })
}

/// The shared inputs every prepared local store is opened with.
struct PreparedLocalOpener<'a> {
    config: &'a PlainbaseConfig,
    ignore_rules: &'a IgnoreRules,
    availability: &'a Arc<RootAvailability>,
    signals: &'a Arc<BootRootSignals>,
    policies: &'a IndexMap<RootName, Arc<ContentPathPolicy>>,
    open_local: &'a LocalOpener<'a>,
}

impl PreparedLocalOpener<'_> {
    fn open(
        &self,
        root: &Root,
        local_path: &Path,
    ) -> Result<Arc<LocalContentStore>, RootBootPreparationError> {
        let policy = self
            .policies
            .get(&root.name)
            .cloned()
            .ok_or_else(|| RootBootPreparationError::MissingKey(root.name.clone()))?;
        let availability = Arc::clone(self.availability);
        let signals = Arc::clone(self.signals);
        let unavailable_root = root.name.clone();
        let rebound_root = root.name.clone();
        let open_local = self.open_local;
        open_local(LocalStoreInputs {
            root: local_path.to_owned(),
            ignore_rules: self.ignore_rules.clone(),
            exclusions: vec![self.config.data_dir.clone()],
            root_name: root.name.clone(),
            on_root_unavailable: Arc::new(move || {
                availability.mark_unavailable(&unavailable_root, UnavailableCause::Vanished);
            }),
            on_identity_rebind: Arc::new(move || {
                signals
                    .broke(rebound_root.clone(), BreakCause::IdentityRebind)
                    .map_err(|failure| RootStoreError::Other(Box::new(failure)))
            }),
            policy,
            data_dir: self.config.data_dir.clone(),
            watch_backend: None,
        })
        .map_err(RootBootPreparationError::OpenLocal)
    }
}

/// A root's probe, bound to its prepared store and selected history adapter.
struct PreparedProbe {
    /// `None` only for the object primary. The gate runs before hydration, when the object store itself answers
    /// available whether or not the mirror exists, so this probe does too.
    store: Option<Arc<LocalContentStore>>,
    history: Arc<dyn HistoryProvider>,
}

impl RootBootProbe for PreparedProbe {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.store
            .as_ref()
            .map_or(Ok(true), |store| store.available())
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        self.history.gate_check()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use indexmap::IndexSet;
    use plainbase_config::{ConfigLoader, RootsConfig, RootsOrigin};
    use plainbase_domain::content::TreePath;
    use plainbase_domain::root::{BindingEpoch, HistoryMode, RootBackend, RowsAtStart};
    use plainbase_objectstore::{ObjectDirtyCheck, RowsAtStartProvider};

    use super::*;
    use crate::runtime::{BootRootSignalsError, RootStoreFactory, SelectedHistory, ServerOpeners};

    fn temp_dir(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn text(path: &Path) -> String {
        path.to_str().unwrap().to_owned()
    }

    fn inert() -> Arc<GitMaintenanceTasks> {
        Arc::new(GitMaintenanceTasks::inert())
    }

    fn local_env(content: &Path, data: &Path) -> PlainbaseConfig {
        let env = IndexMap::from([
            ("CONTENT_DIR".to_owned(), text(content)),
            ("DATA_DIR".to_owned(), text(data)),
        ]);
        ConfigLoader::from_env(&env, data).unwrap()
    }

    /// The environment of an object-backed server over the `docs` bucket, with `data` as DATA_DIR.
    fn object_env(data: &Path) -> IndexMap<String, String> {
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_boot_preparation/object-env.tsv"
        ));
        let storage: Vec<(&str, &str)> = compat::lines(fixture)
            .filter_map(|line| line.split_once('\t'))
            .collect();
        assert_eq!(storage.len(), 5);
        let mut env = IndexMap::from([("DATA_DIR".to_owned(), text(data))]);
        env.extend(
            storage
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value.to_owned())),
        );
        env
    }

    fn object_config(env: &IndexMap<String, String>, data: &Path) -> PlainbaseConfig {
        ConfigLoader::from_env(env, data).unwrap()
    }

    #[test]
    fn preparation_constructs_and_returns_the_same_local_stores_and_callbacks() {
        let primary_dir = temp_dir("plainbase-prepared-primary");
        let data_dir = temp_dir("plainbase-prepared-data");
        let config = local_env(primary_dir.path(), data_dir.path());
        let captured = Mutex::new(IndexMap::new());
        let captured_inputs = Mutex::new(IndexMap::new());
        let open_local = |store_inputs: LocalStoreInputs| -> io::Result<Arc<LocalContentStore>> {
            let store = Arc::new(RootStoreFactory::local(store_inputs.clone())?);
            lock(&captured).insert(store_inputs.root_name.clone(), Arc::clone(&store));
            lock(&captured_inputs).insert(store_inputs.root_name.clone(), store_inputs);
            Ok(store)
        };

        let inputs = prepare_root_boot_inputs(&config, &open_local, inert()).unwrap();

        assert_eq!(
            inputs.local_stores.keys().collect::<Vec<_>>(),
            [&RootName::PRIMARY]
        );
        assert!(Arc::ptr_eq(
            &inputs.local_stores[&RootName::PRIMARY],
            &lock(&captured)[&RootName::PRIMARY]
        ));
        assert_eq!(
            lock(&captured_inputs)[&RootName::PRIMARY].exclusions,
            [data_dir.path().to_owned()]
        );
        assert!(inputs.probes[&RootName::PRIMARY].available().unwrap());
        inputs
            .signals
            .broke(RootName::PRIMARY, BreakCause::IdentityRebind)
            .unwrap();
        inputs.signals.arm(|_, _| Ok::<(), io::Error>(())).unwrap();
    }

    // The opener is the only way preparation builds a local store, so counting its calls counts constructions.
    #[test]
    fn object_preparation_does_not_construct_a_local_primary() {
        let data_dir = temp_dir("plainbase-prepared-object");
        let config = object_config(&object_env(data_dir.path()), data_dir.path());
        let production = ServerOpeners::new().open_local;
        let opened = AtomicUsize::new(0);
        let counting_opener = |store_inputs: LocalStoreInputs| {
            opened.fetch_add(1, Ordering::SeqCst);
            production(store_inputs)
        };

        let inputs = prepare_root_boot_inputs(&config, &counting_opener, inert()).unwrap();

        assert!(inputs.local_stores.is_empty());
        assert!(inputs.probes[&RootName::PRIMARY].available().unwrap());
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn object_boot_probe_matches_the_real_store_before_mirror_hydration() {
        for mirror_present in [false, true] {
            let data_dir = temp_dir(&format!("plainbase-object-probe-{mirror_present}"));
            let config = object_config(&object_env(data_dir.path()), data_dir.path());
            let openers = ServerOpeners::new();
            let inputs = prepare_root_boot_inputs(&config, &*openers.open_local, inert()).unwrap();
            let mirror = data_dir.path().join("mirror");
            if mirror_present {
                fs::create_dir_all(&mirror).unwrap();
                fs::write(mirror.join("already-there.md"), "not hydrated").unwrap();
            }
            let not_dirty: Arc<ObjectDirtyCheck> = Arc::new(|_| Ok(false));
            let no_rows: Arc<RowsAtStartProvider> = Arc::new(|| {
                Ok(RowsAtStart {
                    rows: IndexSet::new(),
                    binding_epoch: BindingEpoch::new(0),
                })
            });
            let store =
                (openers.open_object)(&config, inputs.ignore_rules.clone(), not_dirty, no_rows)
                    .unwrap();

            let probe = &inputs.probes[&RootName::PRIMARY];
            let matches = probe.available().unwrap() == store.available().unwrap();
            let available = probe.available().unwrap();
            store.close();
            assert!(matches, "mirror present: {mirror_present}");
            assert!(available, "mirror present: {mirror_present}");
        }
    }

    // An object-backed server synthesizes its primary from the environment with no local path, and its Git history
    // over the mirror must pass the gate before the mirror exists, because the mirror is only restored after the lock.
    #[test]
    fn an_env_synthesized_object_primary_with_git_on_and_no_local_path_gate_checks_through_the_prepared_probe_before_the_mirror_exists()
     {
        let data_dir = temp_dir("plainbase-object-boot-no-transport");
        let mut env = object_env(data_dir.path());
        env.insert("PLAINBASE_GIT_ENABLED".to_owned(), "true".to_owned());
        let config = object_config(&env, data_dir.path());
        let mirror = data_dir.path().join("mirror");

        let inputs =
            prepare_root_boot_inputs(&config, &*ServerOpeners::new().open_local, inert()).unwrap();

        assert!(inputs.registry.primary().local_path().is_none());
        assert!(matches!(
            inputs.history.by_root[&RootName::PRIMARY],
            SelectedHistory::Git(_)
        ));
        assert!(!mirror.exists());
        let probe = &inputs.probes[&RootName::PRIMARY];
        probe.gate_check().unwrap();
        assert!(probe.available().unwrap());
        assert!(!mirror.exists());
    }

    #[test]
    fn a_replaced_populated_local_root_returns_the_failed_rebind_publication_from_the_prepared_store()
     {
        let base = temp_dir("plainbase-prepared-rebind");
        let content = base.path().join("content");
        let data_dir = base.path().join("data");
        fs::create_dir(&content).unwrap();
        fs::create_dir(&data_dir).unwrap();
        fs::write(content.join("page.md"), "# Page\n").unwrap();
        let inputs = prepare_root_boot_inputs(
            &local_env(&content, &data_dir),
            &*ServerOpeners::new().open_local,
            inert(),
        )
        .unwrap();
        let failure = Arc::new(io::Error::other("rebind publication failed"));
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let thrown = Arc::clone(&failure);
        let seen = Arc::clone(&delivered);
        inputs
            .signals
            .arm(move |root, cause| {
                lock(&seen).push((root.clone(), cause));
                Err(Arc::clone(&thrown))
            })
            .unwrap();
        let probe = &inputs.probes[&RootName::PRIMARY];
        assert!(probe.available().unwrap());

        // Keep the old tree alive so the filesystem cannot reuse its inode for the replacement.
        fs::rename(&content, base.path().join("old-tree")).unwrap();
        fs::create_dir(&content).unwrap();
        fs::write(content.join("page.md"), "# Page, redeployed\n").unwrap();

        // The gate's probe asks the prepared store, so its call is the one that rebinds and returns the failure.
        let published = probe.available().unwrap_err();
        let RootStoreError::Other(error) = &published else {
            panic!("the publication failure must be returned as it is, not as {published:?}");
        };
        let signals_error = error.downcast_ref::<BootRootSignalsError>().unwrap();
        assert!(matches!(signals_error, BootRootSignalsError::Delivery(_)));
        let source = signals_error
            .source()
            .unwrap()
            .downcast_ref::<Arc<io::Error>>()
            .unwrap();
        assert!(Arc::ptr_eq(source, &failure));
        assert_eq!(
            *lock(&delivered),
            [(RootName::PRIMARY, BreakCause::IdentityRebind)]
        );
        // The rebind stands, so the prepared store itself now sees the replacement as live.
        assert!(inputs.local_stores[&RootName::PRIMARY].available().unwrap());
    }

    #[test]
    fn a_local_mode_root_without_a_local_path_is_refused_as_an_omitted_local_input() {
        let base = temp_dir("plainbase-prepared-refusal");
        let content = base.path().join("content");
        fs::create_dir(&content).unwrap();
        let extra = RootName::require("extra").unwrap();
        let mut config = PlainbaseConfig::new(
            content.clone(),
            base.path().join("data"),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.roots = Arc::new(
            RootsConfig::of(
                vec![
                    Root::new(
                        RootName::PRIMARY,
                        RootBackend::Local {
                            path: content.clone(),
                        },
                        true,
                        HistoryMode::Off,
                    ),
                    Root::new(
                        extra.clone(),
                        RootBackend::Object {
                            bucket: "docs".to_owned(),
                            prefix: String::new(),
                        },
                        true,
                        HistoryMode::Off,
                    ),
                ],
                RootsOrigin::Explicit,
                true,
                IndexSet::new(),
            )
            .unwrap(),
        );
        let production = ServerOpeners::new().open_local;
        let opened: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
        let recording_opener = |store_inputs: LocalStoreInputs| {
            lock(&opened).push(store_inputs.root.clone());
            production(store_inputs)
        };

        let refused = prepare_root_boot_inputs(&config, &recording_opener, inert()).unwrap_err();

        assert!(
            matches!(&refused, RootBootPreparationError::MissingLocalStore(root) if *root == extra)
        );
        assert_eq!(
            refused.to_string(),
            "no prepared LOCAL store for root 'extra': the required LOCAL input was omitted"
        );
        assert_eq!(*lock(&opened), [content]);
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    /// A primary and an `extra` root, each a populated local directory with history off, under one temp directory that
    /// also holds DATA_DIR.
    struct TwoRoots {
        base: tempfile::TempDir,
        extra_dir: PathBuf,
        config: PlainbaseConfig,
    }

    fn two_roots(prefix: &str) -> TwoRoots {
        let base = temp_dir(prefix);
        let primary_dir = base.path().join("primary");
        let extra_dir = base.path().join("extra");
        for dir in [&primary_dir, &extra_dir] {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join("page.md"), "# Page\n").unwrap();
        }
        let local = |name: RootName, path: &Path| {
            Root::new(
                name,
                RootBackend::Local {
                    path: path.to_owned(),
                },
                true,
                HistoryMode::Off,
            )
        };
        let mut config = PlainbaseConfig::new(
            primary_dir.clone(),
            base.path().join("data"),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.roots = Arc::new(
            RootsConfig::of(
                vec![
                    local(RootName::PRIMARY, &primary_dir),
                    local(extra(), &extra_dir),
                ],
                RootsOrigin::Explicit,
                true,
                IndexSet::new(),
            )
            .unwrap(),
        );
        TwoRoots {
            base,
            extra_dir,
            config,
        }
    }

    #[test]
    fn a_replaced_extra_root_announces_its_own_name_through_its_prepared_probe() {
        let roots = two_roots("plainbase-prepared-extra-rebind");
        let inputs =
            prepare_root_boot_inputs(&roots.config, &*ServerOpeners::new().open_local, inert())
                .unwrap();
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&delivered);
        inputs
            .signals
            .arm(move |root, cause| -> Result<(), io::Error> {
                lock(&seen).push((root.clone(), cause));
                Ok(())
            })
            .unwrap();
        let probe = &inputs.probes[&extra()];
        assert!(probe.available().unwrap());

        // Keep the old tree alive so the filesystem cannot reuse its inode for the replacement.
        fs::rename(&roots.extra_dir, roots.base.path().join("old-extra")).unwrap();
        fs::create_dir(&roots.extra_dir).unwrap();
        fs::write(roots.extra_dir.join("page.md"), "# Page, redeployed\n").unwrap();

        assert!(probe.available().unwrap());
        assert_eq!(*lock(&delivered), [(extra(), BreakCause::IdentityRebind)]);
    }

    #[test]
    fn a_vanished_extra_root_is_marked_vanished_under_its_own_name_by_its_prepared_store() {
        let roots = two_roots("plainbase-prepared-extra-vanish");
        let inputs =
            prepare_root_boot_inputs(&roots.config, &*ServerOpeners::new().open_local, inert())
                .unwrap();
        fs::rename(&roots.extra_dir, roots.base.path().join("unmounted")).unwrap();

        let refused = inputs.local_stores[&extra()]
            .create_exclusive(
                &TreePath::require("new.md").unwrap(),
                b"# New\n",
                &|bytes| bytes.len().to_string(),
            )
            .unwrap_err();

        assert!(matches!(refused, RootStoreError::Unavailable(_)));
        let snapshot = inputs.availability.current();
        assert_eq!(
            snapshot.unavailable().keys().collect::<Vec<_>>(),
            [&extra()]
        );
        assert!(matches!(
            snapshot.unavailable()[&extra()].cause,
            UnavailableCause::Vanished
        ));
    }

    #[test]
    fn every_prepared_local_store_takes_the_configured_data_dir_for_its_watch_state() {
        let roots = two_roots("plainbase-prepared-data-dir");
        let production = ServerOpeners::new().open_local;
        let opened: Mutex<Vec<(RootName, PathBuf)>> = Mutex::new(Vec::new());
        let recording_opener = |store_inputs: LocalStoreInputs| {
            lock(&opened).push((
                store_inputs.root_name.clone(),
                store_inputs.data_dir.clone(),
            ));
            production(store_inputs)
        };

        prepare_root_boot_inputs(&roots.config, &recording_opener, inert()).unwrap();

        let data_dir = roots.config.data_dir.clone();
        assert_eq!(
            *lock(&opened),
            [(RootName::PRIMARY, data_dir.clone()), (extra(), data_dir)]
        );
    }
}
