//! Port of `server/src/main/kotlin/com/plainbase/domain/service/UrlAliasRegistry.kt`.

// hazard 13: Kotlin's `ExperimentalAtomicApi::class` is a compile-time opt-in, not runtime reflection.
use std::sync::Arc;

use arc_swap::ArcSwap;
use indexmap::IndexMap;

use crate::repository::{StoreError, UrlAlias, UrlAliasRepository};
use crate::root::{RootedPageId, RootedPath};

/// The in-memory view over the persisted `url_alias` registry: old canonical URL path to page id, keyed per root.
/// Lookups ([`find`](Self::find)) are memory-only; writes go through to the [`UrlAliasRepository`] and the view
/// follows (write-through), so the alias route never pays a query per request.
///
/// **One hop, by construction:** an alias maps a rooted path to a [`PageId`](crate::page::PageId), never to another
/// alias. After any number of moves every recorded old path resolves in one hop (chain collapse). Re-registering a
/// path re-points it (one row per rooted path).
///
/// The view is an immutable map swapped whole (copy-on-write): a reader always sees a complete map. Kotlin swaps it
/// through an `AtomicReference`, with no locks and no `@Volatile`; `ArcSwap` keeps readers lock-free.
/// Loading happens once at construction: the registry is app state in DATA_DIR, NOT rebuildable from the tree alone
/// (a documented exception); rebuilds only append through [`register`](Self::register) and
/// [`drop_shadowed`](Self::drop_shadowed).
pub struct UrlAliasRegistry {
    repository: Arc<dyn UrlAliasRepository>,
    // hazard 12: Kotlin `AtomicReference<Map>` with a plain `load` and a plain `store`: a reader sees a whole map and
    // every store that completed before its load. `ArcSwap` preserves this visibility. A write is a separate load and
    // store, never a compare-and-set, as in Kotlin, so two concurrent writers can lose one's update in memory (the
    // repository keeps both). The only production writer is IndexBuilder's alias pass (IndexBuilder.kt:722, :757,
    // :786), which runs inside the `@Synchronized` `rebuild` and `rebuildAfterCreate` (IndexBuilder.kt:156-161), so
    // writes are serialized there, not here.
    // hazard 13: nothing compares these snapshots by identity, in Kotlin or here. `all` hands out the published `Arc`,
    // so two calls with no write between them share one allocation, as Kotlin returns one map object.
    // hazard 3: Kotlin's `associate`, `Map + pair` and `Map - key` each build a `LinkedHashMap`, and `all` hands the
    // map to callers, so this is an `IndexMap`. Its equality ignores order, as Kotlin's `Map` equality does.
    aliases: ArcSwap<IndexMap<RootedPath, RootedPageId>>,
}

impl std::fmt::Debug for UrlAliasRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UrlAliasRegistry").finish_non_exhaustive()
    }
}

impl UrlAliasRegistry {
    pub fn new(repository: Arc<dyn UrlAliasRepository>) -> Result<Self, StoreError> {
        // hazard 11: Kotlin's constructor throws when the load fails, and so does this `?`. ReindexCommand.kt:181
        // builds the registry inside the `runCatching` at ReindexCommand.kt:109, which exits 1. The server builds it
        // through the Koin `single` at IndexModule.kt:36 inside `runOwnedServer`, whose catch at Application.kt:527
        // records a construction failure and fails startup.
        // hazard 3: `associate` puts each row into a `LinkedHashMap` in list order, so a repeated path keeps its first
        // position and its last target. Collecting into an `IndexMap` does the same.
        let aliases = repository
            .aliases()?
            .into_iter()
            .map(|alias| (alias.path, alias.target))
            .collect();
        Ok(UrlAliasRegistry {
            repository,
            aliases: ArcSwap::from_pointee(aliases),
        })
    }

    /// The rooted page aliased at `path`, or `None` when no alias claims it.
    pub fn find(&self, path: &RootedPath) -> Option<RootedPageId> {
        self.load().get(path).cloned()
    }

    /// Every registered alias, as the current immutable view.
    pub fn all(&self) -> Arc<IndexMap<RootedPath, RootedPageId>> {
        self.load()
    }

    /// Registers `path` as an alias of the page `target`, replacing any alias previously at that rooted path.
    pub fn register(&self, path: &RootedPath, target: &RootedPageId) -> Result<(), StoreError> {
        // hazard 11: Kotlin throws here before the view changes, and so does this `?`. IndexBuilder's alias pass
        // (IndexBuilder.kt:757, :786) does not catch it; it leaves `rebuildInternal` at IndexBuilder.kt:248, before the
        // snapshot is published at :249. RebuildScheduler.kt:84 contains a scheduled rebuild's failure as a logged
        // error, WritePipeline.kt:234 a create's as `WrittenButUnindexed`, and ReindexCommand.kt:109 as exit status 1.
        self.repository.register(path, target)?;
        // hazard 3: `Map + pair` copies into a `LinkedHashMap` and `put`s: an existing path keeps its position with
        // the new target and a new path goes last. `IndexMap::insert` does the same.
        let mut next = IndexMap::clone(&self.load());
        next.insert(path.clone(), target.clone());
        self.store(next);
        Ok(())
    }

    /// Drops the alias shadowed by the live canonical `canonical_path` (a live canonical path always wins, within its
    /// root) and returns it for issue recording, or `None` when nothing was shadowed. The memory probe makes the
    /// per-canonical sweep free; the repository is touched only on a hit.
    pub fn drop_shadowed(
        &self,
        canonical_path: &RootedPath,
    ) -> Result<Option<UrlAlias>, StoreError> {
        if !self.load().contains_key(canonical_path) {
            return Ok(None);
        }
        // hazard 11: Kotlin throws here before the view changes, and so does this `?`. Its only production caller is
        // the same alias pass (IndexBuilder.kt:722), contained as for `register`.
        // A `None` from the store leaves the view as it is, as Kotlin's `?: return null` does.
        let Some(dropped) = self.repository.drop_shadowed(canonical_path)? else {
            return Ok(None);
        };
        // Loaded again rather than reusing the probe's snapshot: Kotlin calls `load` a second time here.
        // hazard 3: Kotlin's `Map - key` keeps the order of the remaining entries. `shift_remove` keeps it;
        // `swap_remove` would move the last entry into the gap.
        let mut next = IndexMap::clone(&self.load());
        next.shift_remove(canonical_path);
        self.store(next);
        Ok(Some(dropped))
    }

    fn load(&self) -> Arc<IndexMap<RootedPath, RootedPageId>> {
        self.aliases.load_full()
    }

    fn store(&self, next: IndexMap<RootedPath, RootedPageId>) {
        self.aliases.store(Arc::new(next));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use crate::content::TreePath;
    use crate::page::PageId;
    use crate::root::RootName;

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197b555-1111-7222-8333-444455556666";
    const Z: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b70";

    /// An in-memory `url_alias` table. `aliases` returns the rows in insertion order, `register` re-points an existing
    /// path in place, `drop_shadowed` removes and returns the row. Every call is counted; `fail` makes every call
    /// return `Err`.
    #[derive(Default)]
    struct FakeAliases {
        rows: Mutex<Vec<UrlAlias>>,
        fail: AtomicBool,
        calls: AtomicUsize,
    }

    impl FakeAliases {
        fn with(rows: Vec<UrlAlias>) -> Arc<Self> {
            Arc::new(FakeAliases {
                rows: Mutex::new(rows),
                ..FakeAliases::default()
            })
        }

        fn enter(&self) -> Result<std::sync::MutexGuard<'_, Vec<UrlAlias>>, StoreError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(StoreError::new("injected store failure"));
            }
            Ok(self.rows.lock().unwrap())
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn rows(&self) -> Vec<UrlAlias> {
            self.rows.lock().unwrap().clone()
        }
    }

    impl UrlAliasRepository for FakeAliases {
        fn register(&self, path: &RootedPath, target: &RootedPageId) -> Result<(), StoreError> {
            let mut rows = self.enter()?;
            match rows.iter_mut().find(|row| &row.path == path) {
                Some(row) => row.target = target.clone(),
                None => rows.push(alias(path.clone(), target.clone())),
            }
            Ok(())
        }

        fn find(&self, path: &RootedPath) -> Result<Option<RootedPageId>, StoreError> {
            let rows = self.enter()?;
            Ok(rows
                .iter()
                .find(|row| &row.path == path)
                .map(|row| row.target.clone()))
        }

        fn aliases(&self) -> Result<Vec<UrlAlias>, StoreError> {
            Ok(self.enter()?.clone())
        }

        fn drop_shadowed(
            &self,
            canonical_path: &RootedPath,
        ) -> Result<Option<UrlAlias>, StoreError> {
            let mut rows = self.enter()?;
            Ok(rows
                .iter()
                .position(|row| &row.path == canonical_path)
                .map(|index| rows.remove(index)))
        }
    }

    fn rooted(path: &str) -> RootedPath {
        RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(path).unwrap(),
        }
    }

    fn page(id: &str) -> RootedPageId {
        RootedPageId {
            root: RootName::PRIMARY,
            id: PageId::require(id).unwrap(),
        }
    }

    fn alias(path: RootedPath, target: RootedPageId) -> UrlAlias {
        UrlAlias { path, target }
    }

    fn keys(registry: &UrlAliasRegistry) -> Vec<RootedPath> {
        registry.all().keys().cloned().collect()
    }

    #[test]
    fn concurrent_publication_reads_only_complete_published_values() {
        let registry = UrlAliasRegistry::new(FakeAliases::with(Vec::new())).unwrap();
        let snapshots: Vec<_> = (0..8)
            .map(|i| {
                IndexMap::from([
                    (rooted(&format!("a{i}")), page(X)),
                    (rooted(&format!("b{i}")), page(Y)),
                ])
            })
            .collect();
        registry.store(snapshots[0].clone());
        let start = std::sync::Barrier::new(snapshots.len());
        std::thread::scope(|scope| {
            for next in &snapshots {
                let (registry, snapshots, start) = (&registry, &snapshots, &start);
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..128 {
                        registry.store(next.clone());
                        let read = registry.all();
                        assert!(snapshots.iter().any(|value| value == read.as_ref()));
                        assert_eq!(read.len(), 2);
                    }
                });
            }
        });
        assert!(
            snapshots
                .iter()
                .any(|value| value == registry.all().as_ref())
        );
    }

    #[test]
    fn construction_loads_every_persisted_alias_once_and_find_reads_only_memory() {
        let store = FakeAliases::with(vec![
            alias(rooted("old/b"), page(X)),
            alias(rooted("old/a"), page(Y)),
            alias(rooted("old/b"), page(Z)),
        ]);
        let registry = UrlAliasRegistry::new(store.clone()).unwrap();
        assert_eq!(store.calls(), 1);
        assert_eq!(keys(&registry), [rooted("old/b"), rooted("old/a")]);
        assert_eq!(registry.find(&rooted("old/b")), Some(page(Z)));
        assert_eq!(registry.find(&rooted("old/a")), Some(page(Y)));
        assert_eq!(registry.find(&rooted("nowhere")), None);
        assert_eq!(store.calls(), 1);
    }

    #[test]
    fn a_failed_load_fails_construction() {
        let store = FakeAliases::with(vec![alias(rooted("old"), page(X))]);
        store.fail.store(true, Ordering::SeqCst);
        let failure = UrlAliasRegistry::new(store).err().unwrap();
        assert_eq!(failure.to_string(), "injected store failure");
    }

    #[test]
    fn register_writes_through_and_re_registering_re_points_the_path_in_place() {
        let store = FakeAliases::with(Vec::new());
        let registry = UrlAliasRegistry::new(store.clone()).unwrap();
        registry.register(&rooted("first"), &page(X)).unwrap();
        registry.register(&rooted("second"), &page(Y)).unwrap();
        registry.register(&rooted("first"), &page(Z)).unwrap();

        assert_eq!(keys(&registry), [rooted("first"), rooted("second")]);
        assert_eq!(registry.find(&rooted("first")), Some(page(Z)));
        assert_eq!(
            store.rows(),
            [
                alias(rooted("first"), page(Z)),
                alias(rooted("second"), page(Y))
            ]
        );
    }

    #[test]
    fn a_failed_register_leaves_the_view_unchanged() {
        let store = FakeAliases::with(vec![alias(rooted("old"), page(X))]);
        let registry = UrlAliasRegistry::new(store.clone()).unwrap();
        let before = registry.all();
        store.fail.store(true, Ordering::SeqCst);

        let failure = registry.register(&rooted("new"), &page(Y)).unwrap_err();

        assert_eq!(failure.to_string(), "injected store failure");
        assert!(Arc::ptr_eq(&before, &registry.all()));
        assert_eq!(registry.find(&rooted("new")), None);
    }

    #[test]
    fn a_snapshot_taken_before_a_write_is_not_changed_by_it() {
        let registry = UrlAliasRegistry::new(FakeAliases::with(Vec::new())).unwrap();
        let before = registry.all();
        assert!(Arc::ptr_eq(&before, &registry.all()));

        registry.register(&rooted("old"), &page(X)).unwrap();

        assert!(before.is_empty());
        assert!(!Arc::ptr_eq(&before, &registry.all()));
        assert_eq!(registry.all().get(&rooted("old")), Some(&page(X)));
    }

    #[test]
    fn drop_shadowed_on_a_memory_miss_never_touches_the_repository() {
        let store = FakeAliases::with(Vec::new());
        let registry = UrlAliasRegistry::new(store.clone()).unwrap();
        // A row the view never saw: only the memory probe can keep the store from dropping it.
        store
            .rows
            .lock()
            .unwrap()
            .push(alias(rooted("old"), page(X)));
        let calls = store.calls();

        assert_eq!(registry.drop_shadowed(&rooted("old")).unwrap(), None);

        assert_eq!(store.calls(), calls);
        assert_eq!(store.rows(), [alias(rooted("old"), page(X))]);
    }

    #[test]
    fn drop_shadowed_keeps_the_view_when_the_repository_drops_nothing() {
        let store = FakeAliases::with(vec![alias(rooted("old"), page(X))]);
        let registry = UrlAliasRegistry::new(store.clone()).unwrap();
        store.rows.lock().unwrap().clear();
        let calls = store.calls();

        assert_eq!(registry.drop_shadowed(&rooted("old")).unwrap(), None);

        assert_eq!(store.calls(), calls + 1);
        assert_eq!(registry.find(&rooted("old")), Some(page(X)));
    }

    #[test]
    fn drop_shadowed_removes_the_hit_and_keeps_the_order_of_the_rest() {
        let store = FakeAliases::with(vec![
            alias(rooted("a"), page(X)),
            alias(rooted("b"), page(Y)),
            alias(rooted("c"), page(Z)),
        ]);
        let registry = UrlAliasRegistry::new(store.clone()).unwrap();

        let dropped = registry.drop_shadowed(&rooted("a")).unwrap();

        assert_eq!(dropped, Some(alias(rooted("a"), page(X))));
        assert_eq!(keys(&registry), [rooted("b"), rooted("c")]);
        assert_eq!(registry.find(&rooted("a")), None);
        assert_eq!(
            store.rows(),
            [alias(rooted("b"), page(Y)), alias(rooted("c"), page(Z))]
        );
    }

    #[test]
    fn a_failed_drop_shadowed_leaves_the_view_unchanged() {
        let store = FakeAliases::with(vec![alias(rooted("old"), page(X))]);
        let registry = UrlAliasRegistry::new(store.clone()).unwrap();
        let before = registry.all();
        store.fail.store(true, Ordering::SeqCst);

        let failure = registry.drop_shadowed(&rooted("old")).unwrap_err();

        assert_eq!(failure.to_string(), "injected store failure");
        assert!(Arc::ptr_eq(&before, &registry.all()));
        assert_eq!(registry.find(&rooted("old")), Some(page(X)));
    }

    #[test]
    fn the_registry_and_its_snapshots_can_be_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<UrlAliasRegistry>();
        assert_send_sync::<Arc<IndexMap<RootedPath, RootedPageId>>>();
    }
}
