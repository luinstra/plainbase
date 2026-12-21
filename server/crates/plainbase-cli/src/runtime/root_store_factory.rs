//! LOCAL and OBJECT content store construction from prepared roots.

use std::io;
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_config::{PlainbaseConfig, StorageBackend};
use plainbase_domain::content::ContentStore;
use plainbase_domain::root::{Root, RootRegistry, RootStoreEntry, RootStores};
use plainbase_fs::{IgnoreRules, LocalContentStore};
use plainbase_objectstore::{
    ObjectContentStore, ObjectContentStoreFactory, ObjectDirtyCheck, ObjectStoreBuildError,
    ObjectStoreClient, RowsAtStartProvider,
};

use crate::runtime::LocalStoreInputs;

/// Shared LOCAL/OBJECT store construction from prepared roots and runtime inputs.
#[derive(Debug, Clone, Copy)]
pub struct RootStoreFactory;

impl RootStoreFactory {
    /// Builds a root's store with the caller's ignore rules, exclusions and path policy, its loss and rebind
    /// callbacks, and the state directory its watches need.
    pub fn local(inputs: LocalStoreInputs) -> io::Result<LocalContentStore> {
        let LocalStoreInputs {
            root,
            ignore_rules,
            exclusions,
            root_name,
            on_root_unavailable,
            on_identity_rebind,
            policy,
            data_dir,
            watch_backend,
        } = inputs;
        let store = LocalContentStore::with_options(root, ignore_rules, &exclusions, policy)?
            .with_root_name(root_name)
            .with_on_root_unavailable(move || {
                on_root_unavailable();
                Ok(())
            })
            .with_fallible_identity_rebind(move || on_identity_rebind())
            .with_watch_data_dir(data_dir);
        Ok(match watch_backend {
            Some(open) => store.with_watch_backend(open),
            None => store,
        })
    }

    pub fn object_store(
        config: &PlainbaseConfig,
        ignore_rules: IgnoreRules,
        is_dirty: Arc<ObjectDirtyCheck>,
        rows_at_start: Arc<RowsAtStartProvider>,
    ) -> Result<ObjectContentStore<dyn ObjectStoreClient>, ObjectStoreBuildError> {
        ObjectContentStoreFactory::build(config, ignore_rules, is_dirty, rows_at_start)
    }

    /// Runs only the selected backend's constructor. The object store is also its root's manifest source; a local
    /// store has none.
    pub fn primary<C, E>(
        backend: StorageBackend,
        local: impl FnOnce() -> Result<Arc<LocalContentStore>, E>,
        object_store: impl FnOnce() -> Result<Arc<ObjectContentStore<C>>, E>,
    ) -> Result<RootStoreEntry, E>
    where
        C: ObjectStoreClient + ?Sized + 'static,
    {
        Ok(match backend {
            StorageBackend::Local => RootStoreEntry {
                store: local()?,
                manifests: None,
            },
            StorageBackend::Object => {
                let store = object_store()?;
                RootStoreEntry {
                    store: Arc::clone(&store) as Arc<dyn ContentStore>,
                    manifests: Some(store),
                }
            }
        })
    }

    /// The primary's entry, then one local store per extra in registry order.
    pub fn roots<E>(
        registry: &RootRegistry,
        primary: RootStoreEntry,
        mut local_extra: impl FnMut(&Root) -> Result<Arc<dyn ContentStore>, E>,
    ) -> Result<RootStores, E> {
        let mut by_root = IndexMap::from([(registry.primary().name.clone(), primary)]);
        for root in registry.extras() {
            let store = local_extra(root)?;
            by_root.insert(
                root.name.clone(),
                RootStoreEntry {
                    store,
                    manifests: None,
                },
            );
        }
        Ok(RootStores::new(by_root))
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::fs;
    use std::path::Path;
    use std::ptr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use indexmap::IndexSet;
    use plainbase_config::StorageConfig;
    use plainbase_domain::content::{ContentPathPolicy, TreePath, WatchCallbacks};
    use plainbase_domain::root::{
        BindingEpoch, HistoryMode, RootBackend, RootName, RowsAtStart, UnavailableCause,
    };
    use plainbase_domain::service::{RootStoreError, RootUnavailable};

    use super::*;

    fn local_inputs(root: &Path, data_dir: &Path) -> LocalStoreInputs {
        LocalStoreInputs {
            root: root.to_path_buf(),
            ignore_rules: IgnoreRules::default(),
            exclusions: vec![data_dir.to_path_buf()],
            root_name: RootName::PRIMARY,
            on_root_unavailable: Arc::new(|| {}),
            on_identity_rebind: Arc::new(|| Ok(())),
            policy: ContentPathPolicy::all(),
            data_dir: data_dir.to_path_buf(),
            watch_backend: None,
        }
    }

    // Construction never contacts the endpoint, so a closed port is enough.
    fn object_store(data_dir: &Path) -> Arc<ObjectContentStore<dyn ObjectStoreClient>> {
        let mut config = PlainbaseConfig::new(
            data_dir.join("unused-content"),
            data_dir.to_path_buf(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some("http://127.0.0.1:1".to_owned()),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        };
        let not_dirty: Arc<ObjectDirtyCheck> = Arc::new(|_| Ok(false));
        let no_rows: Arc<RowsAtStartProvider> = Arc::new(|| {
            Ok(RowsAtStart {
                rows: IndexSet::new(),
                binding_epoch: BindingEpoch::new(0),
            })
        });
        Arc::new(
            RootStoreFactory::object_store(&config, IgnoreRules::default(), not_dirty, no_rows)
                .unwrap(),
        )
    }

    fn same_store<T: ?Sized, U: ?Sized>(actual: &Arc<T>, expected: &Arc<U>) -> bool {
        ptr::addr_eq(Arc::as_ptr(actual), Arc::as_ptr(expected))
    }

    #[test]
    fn primary_selection_evaluates_only_the_selected_concrete_operation() {
        let base = tempfile::tempdir().unwrap();
        let local = Arc::new(
            RootStoreFactory::local(local_inputs(base.path(), &base.path().join("state"))).unwrap(),
        );
        let object = object_store(base.path());

        let selected = RootStoreFactory::primary(
            StorageBackend::Local,
            || Ok::<_, Infallible>(Arc::clone(&local)),
            || -> Result<Arc<ObjectContentStore<dyn ObjectStoreClient>>, Infallible> {
                panic!("OBJECT selected")
            },
        )
        .unwrap();
        assert!(same_store(&selected.store, &local));

        let selected = RootStoreFactory::primary(
            StorageBackend::Object,
            || -> Result<Arc<LocalContentStore>, Infallible> { panic!("LOCAL selected") },
            || Ok(Arc::clone(&object)),
        )
        .unwrap();
        assert!(same_store(&selected.store, &object));
    }

    #[test]
    fn object_roots_carry_a_manifest_source_and_local_roots_none() {
        let base = tempfile::tempdir().unwrap();
        let data_dir = base.path().join("state");
        let object = object_store(base.path());
        let object_registry = RootRegistry::of(vec![Root::new(
            RootName::PRIMARY,
            RootBackend::Object {
                bucket: "docs".to_owned(),
                prefix: String::new(),
            },
            true,
            HistoryMode::Off,
        )])
        .unwrap();
        let primary = RootStoreFactory::primary(
            StorageBackend::Object,
            || -> Result<Arc<LocalContentStore>, Infallible> { panic!("LOCAL selected") },
            || Ok(Arc::clone(&object)),
        )
        .unwrap();
        let stores =
            RootStoreFactory::roots(&object_registry, primary, |_| -> Result<_, Infallible> {
                panic!("an object primary has no extras")
            })
            .unwrap();
        assert!(same_store(
            stores.find(&RootName::PRIMARY).unwrap(),
            &object
        ));
        assert!(same_store(
            stores.manifests_or_none(&RootName::PRIMARY).unwrap(),
            &object
        ));

        let primary_dir = base.path().join("primary");
        let extra_dir = base.path().join("extra");
        fs::create_dir(&primary_dir).unwrap();
        fs::create_dir(&extra_dir).unwrap();
        let extra = RootName::require("extra").unwrap();
        let local_registry = RootRegistry::of(vec![
            Root::new(
                RootName::PRIMARY,
                RootBackend::Local {
                    path: primary_dir.clone(),
                },
                true,
                HistoryMode::Off,
            ),
            Root::new(
                extra.clone(),
                RootBackend::Local { path: extra_dir },
                true,
                HistoryMode::Off,
            ),
        ])
        .unwrap();
        let primary = RootStoreFactory::primary(
            StorageBackend::Local,
            || RootStoreFactory::local(local_inputs(&primary_dir, &data_dir)).map(Arc::new),
            || -> Result<Arc<ObjectContentStore<dyn ObjectStoreClient>>, io::Error> {
                panic!("OBJECT selected")
            },
        )
        .unwrap();
        let mut visited = Vec::new();
        let stores = RootStoreFactory::roots(&local_registry, primary, |root| {
            visited.push(root.name.clone());
            let mut inputs = local_inputs(root.local_path().unwrap(), &data_dir);
            inputs.root_name = root.name.clone();
            Ok::<_, io::Error>(Arc::new(RootStoreFactory::local(inputs)?) as Arc<dyn ContentStore>)
        })
        .unwrap();
        assert_eq!(visited, std::slice::from_ref(&extra));
        assert!(stores.find(&RootName::PRIMARY).is_some());
        assert!(stores.find(&extra).is_some());
        assert!(stores.manifests_or_none(&RootName::PRIMARY).is_none());
        assert!(stores.manifests_or_none(&extra).is_none());
    }

    #[test]
    fn a_failed_rebind_from_the_inputs_is_returned_once_by_the_built_store() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let mut inputs = local_inputs(&root, &base.path().join("state"));
        inputs.on_identity_rebind =
            Arc::new(|| Err(RootStoreError::Other("rebind announcement failed".into())));
        let store = RootStoreFactory::local(inputs).unwrap();
        assert!(store.available().unwrap());

        // Keep the old tree alive so the filesystem cannot reuse its inode for the replacement.
        fs::rename(&root, base.path().join("old-tree")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("page.md"), "# Page, redeployed\n").unwrap();

        assert!(
            matches!(store.available(), Err(RootStoreError::Other(error)) if error.to_string() == "rebind announcement failed")
        );
        assert!(store.available().unwrap());
    }

    #[test]
    fn a_built_store_watches_with_its_state_directory_and_root_name() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let data_dir = base.path().join("state");
        let mut inputs = local_inputs(&root, &data_dir);
        inputs.root_name = RootName::require("extra").unwrap();
        let store = RootStoreFactory::local(inputs).unwrap();

        let watch = store
            .watch(WatchCallbacks {
                on_change: Box::new(|_| Ok(())),
                on_failure: Box::new(|_| Ok(())),
                on_coverage: Box::new(|_| Ok(())),
                on_break: Box::new(|_| Ok(())),
            })
            .unwrap();
        let sentinel_created = data_dir.join("runtime/watch-sentinel/extra").is_dir();
        watch.close().unwrap();

        // Only the macOS backend creates the per-root delivery sentinel directory when the watch starts.
        assert!(sentinel_created || !cfg!(target_os = "macos"));
    }

    #[test]
    fn a_built_store_publishes_a_lost_root_once_and_refuses_under_its_root_name() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        let losses = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&losses);
        let mut inputs = local_inputs(&root, &base.path().join("state"));
        inputs.root_name = RootName::require("extra").unwrap();
        inputs.on_root_unavailable = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let store = RootStoreFactory::local(inputs).unwrap();
        fs::rename(&root, base.path().join("unmounted")).unwrap();

        let refused = store
            .create_exclusive(
                &TreePath::require("page.md").unwrap(),
                b"# Page\n",
                &|bytes| bytes.len().to_string(),
            )
            .unwrap_err();

        assert!(matches!(
            refused,
            RootStoreError::Unavailable(RootUnavailable {
                root,
                reason: UnavailableCause::Vanished,
            }) if root.value() == "extra"
        ));
        assert_eq!(losses.load(Ordering::SeqCst), 1);
    }
}
