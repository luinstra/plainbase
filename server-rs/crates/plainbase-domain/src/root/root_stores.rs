//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/RootStores.kt`.

use std::sync::Arc;

use indexmap::IndexMap;

use crate::content::ContentStore;
use crate::root::{ObjectManifestProvider, RootName};

/// One root's content store, and its object manifest source when the root is object-backed.
///
/// Kotlin finds the manifest source with `byRoot[root] as? ObjectManifestProvider`: the object-backed store class is
/// both. A Rust trait object cannot be cast to another trait, so the composition root hands over the same store a
/// second time, as `ObjectManifestProvider`, and `None` for a local root.
#[derive(Clone)]
pub struct RootStoreEntry {
    pub store: Arc<dyn ContentStore>,
    pub manifests: Option<Arc<dyn ObjectManifestProvider>>,
}

impl std::fmt::Debug for RootStoreEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootStoreEntry").finish_non_exhaustive()
    }
}

/// The per-root content stores, built from the registry and looked up by the named root.
#[derive(Clone, Debug)]
pub struct RootStores {
    // hazard 3: lookups only; nothing iterates the map.
    by_root: IndexMap<RootName, RootStoreEntry>,
}

impl RootStores {
    pub fn new(by_root: IndexMap<RootName, RootStoreEntry>) -> Self {
        Self { by_root }
    }

    /// Missing roots indicate a wiring error and retain the root name in the failure.
    ///
    /// # Panics
    /// When `root` has no store.
    // hazard 11: Kotlin's `requireNotNull` throws IllegalArgumentException. The `runCatching` lookups
    // (WritePipeline.kt:477, :492) use `find` here. Bare request lookups also arrive through `stores::get`
    // (GuardedApplicationFactory.kt:119, RestModule.kt:84, :160, DiscussionModule.kt:118, :126); a wiring-bug miss
    // reaches the edge's catch-all 500, as this panic must. Boot wiring and CLI callers instead fail startup or the
    // command (ReindexCommand.kt:307 logs and exits 1; AdoptCommand.kt:192, :338 lets it escape).
    // The registry-built map and resolved/available root guards prevent misses in correctly wired request paths;
    // DiscussionModule.kt:98 reads only after finding a page in that root's snapshot.
    pub fn get(&self, root: &RootName) -> &Arc<dyn ContentStore> {
        self.find(root).unwrap_or_else(|| {
            panic!(
                "no store for root '{root}': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first"
            )
        })
    }

    /// The store for `root`, or `None` for an unregistered root: Kotlin's `runCatching { stores[root] }`.
    pub fn find(&self, root: &RootName) -> Option<&Arc<dyn ContentStore>> {
        self.by_root.get(root).map(|entry| &entry.store)
    }

    /// Returns the object manifest source for an object-backed root, or `None` for a local root.
    pub fn manifests_or_none(&self, root: &RootName) -> Option<&Arc<dyn ObjectManifestProvider>> {
        self.by_root.get(root)?.manifests.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{
        CasResult, ContentEntry, ContentStat, CreateResult, ScanResult, StoreRead, TreePath,
        WatchCallbacks, WatchHandle,
    };
    use crate::principal::EditGrant;
    use crate::service::RootStoreError;

    /// A store no test reads: RootStores only holds and hands it back.
    struct Unread;

    fn unused<T>() -> Result<T, RootStoreError> {
        Err(RootStoreError::Other("not used by these tests".into()))
    }

    impl ContentStore for Unread {
        fn available(&self) -> Result<bool, RootStoreError> {
            unused()
        }
        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            unused()
        }
        fn read(&self, _: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            unused()
        }
        fn read_classified(&self, _: &TreePath) -> Result<StoreRead, RootStoreError> {
            unused()
        }
        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            Vec::new()
        }
        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            None
        }
        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            unused()
        }
        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            unused()
        }
        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            unused()
        }
        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            unused()
        }
        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            unused()
        }
    }

    fn docs() -> RootName {
        RootName::PRIMARY
    }

    fn local(root: RootName) -> RootStores {
        let store: Arc<dyn ContentStore> = Arc::new(Unread);
        RootStores::new(IndexMap::from([(
            root,
            RootStoreEntry {
                store,
                manifests: None,
            },
        )]))
    }

    // Not in the Kotlin suite (its tests use RootStores only as wiring). RootStores.kt:11-13: the failure names the root.
    #[test]
    #[should_panic(
        expected = "no store for root 'extra': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first"
    )]
    fn an_unregistered_root_panics_with_its_name() {
        local(docs()).get(&RootName::require("extra").unwrap());
    }

    // Not in the Kotlin suite. A registered root answers its store; `find` answers `None` where `get` would panic, and
    // a local root has no manifest source (RootStores.kt:16).
    #[test]
    fn a_registered_root_answers_its_store_and_a_local_root_no_manifests() {
        let stores = local(docs());
        assert!(stores.find(&docs()).is_some());
        let _ = stores.get(&docs());
        assert!(stores.find(&RootName::require("extra").unwrap()).is_none());
        assert!(stores.manifests_or_none(&docs()).is_none());
        assert!(
            stores
                .manifests_or_none(&RootName::require("extra").unwrap())
                .is_none()
        );
    }
}
