//! Cached tree JSON for the current page index.

use std::fmt;
use std::sync::Arc;

use arc_swap::ArcSwapOption;
use plainbase_domain::page::PageIndex;
use plainbase_domain::root::{RootAvailability, RootRegistry, Snapshot};
use plainbase_domain::service::{CurrentIndex, IndexBuilder, TreeBuilder};
use plainbase_domain::theming::ThemeCatalog;
use plainbase_protocol::rest::{RootTreeDto, TreeNodeDto, TreeResponse};

/// Memoizes the encoded navigation tree for a pair of published snapshots.
pub struct TreeJsonCache {
    page_snapshot: CurrentIndex,
    registry: Arc<RootRegistry>,
    availability: Arc<RootAvailability>,
    public: bool,
    themes: ThemeCatalog,
    memo: ArcSwapOption<Entry>,
}

impl fmt::Debug for TreeJsonCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeJsonCache").finish_non_exhaustive()
    }
}

struct Entry {
    pages: Arc<PageIndex>,
    availability: Arc<Snapshot>,
    json: Arc<str>,
}

impl TreeJsonCache {
    /// Creates a tree cache over the index and availability publishers used by the read facade.
    pub fn new(
        index_builder: Arc<IndexBuilder>,
        registry: Arc<RootRegistry>,
        availability: Arc<RootAvailability>,
        public: bool,
    ) -> Self {
        Self {
            page_snapshot: Box::new(move || index_builder.current()),
            registry,
            availability,
            public,
            themes: ThemeCatalog::default(),
            memo: ArcSwapOption::empty(),
        }
    }

    /// The catalog is fixed at boot, so the memo needs no key for it.
    pub fn with_themes(self, themes: ThemeCatalog) -> Self {
        Self { themes, ..self }
    }

    /// Returns the tree JSON for the current snapshots. The initial index gives each configured root
    /// an empty tree for the client's pending state. Startup rebuilds the index before listening.
    ///
    /// # Errors
    ///
    /// If JSON encoding fails, returns the encoding error. The HTTP layer answers with the
    /// 500 `internal_error` envelope.
    pub fn current(&self) -> Result<Arc<str>, serde_json::Error> {
        let pages = (self.page_snapshot)();
        let availability = self.availability.current();
        // A watcher can mark a root down without publishing a new index. Holding both immutable
        // snapshots also keeps their identities valid as long as the cached bytes can be reused.
        if let Some(entry) = self.memo.load().as_ref().filter(|entry| {
            Arc::ptr_eq(&entry.pages, &pages) && Arc::ptr_eq(&entry.availability, &availability)
        }) {
            return Ok(Arc::clone(&entry.json));
        }

        // Build outside synchronization. Concurrent misses for the same pair compute identical
        // bytes, and a later read of another pair will miss even if an older build published last.
        let empty = PageIndex::empty();
        let roots = self
            .registry
            .roots()
            .iter()
            .map(|root| {
                let available = availability.is_available(&root.name);
                // Keep down roots listed so the client can recognize root path prefixes.
                // A bare folder keeps the cache from serving stale content carried in the index.
                let index = if available { &pages } else { &empty };
                let tree = TreeBuilder::build(index, &root.name, &root.folder_labels);
                RootTreeDto {
                    root: root.name.value().to_owned(),
                    display_name: root.display_name.clone(),
                    available,
                    // Keep the configured write policy so the client does not treat every
                    // unmounted disk as editable.
                    editable: root.editable,
                    // Ask the registry so the primary flag is independent of config rank.
                    primary: self.registry.is_primary(root),
                    tree: TreeNodeDto::Folder((&tree).into()),
                    discussions_enabled: root.discussions_enabled,
                    theme: self
                        .themes
                        .roots
                        .iter()
                        .find(|(name, _)| *name == root.name)
                        .map(|(_, theme)| theme.value().to_owned()),
                }
            })
            .collect();

        let json: Arc<str> = serde_json::to_string(&TreeResponse {
            roots,
            public: self.public,
            themes: self
                .themes
                .names
                .iter()
                .map(|name| name.value().to_owned())
                .collect(),
        })?
        .into();
        self.memo.store(Some(Arc::new(Entry {
            pages,
            availability,
            json: Arc::clone(&json),
        })));
        Ok(json)
    }
}

#[cfg(test)]
mod tests {
    use arc_swap::ArcSwap;
    use plainbase_domain::compat::SystemClock;
    use plainbase_domain::content::{ContentFolder, TreePath};
    use plainbase_domain::page::RootSection;
    use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, UnavailableCause};
    use plainbase_domain::theming::ThemeName;
    use serde_json::Value;

    use super::*;

    fn root(name: RootName, editable: bool) -> Root {
        Root::new(
            name,
            RootBackend::Local {
                path: "/unused".into(),
            },
            editable,
            HistoryMode::Off,
        )
    }

    fn cache(snapshots: Arc<ArcSwap<PageIndex>>, registry: RootRegistry) -> TreeJsonCache {
        TreeJsonCache {
            page_snapshot: Box::new(move || snapshots.load_full()),
            registry: Arc::new(registry),
            availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
            public: false,
            themes: ThemeCatalog::default(),
            memo: ArcSwapOption::empty(),
        }
    }

    #[test]
    fn an_availability_only_publication_invalidates_the_carried_tree() {
        let name = RootName::require("archive").unwrap();
        let mut archive = root(name.clone(), true);
        archive.display_name = Some("Archive".to_owned());
        archive.discussions_enabled = false;
        archive
            .folder_labels
            .insert("guides".to_owned(), "Handbooks".to_owned());
        let registry = RootRegistry::of(vec![archive, root(RootName::PRIMARY, true)]).unwrap();
        let pages = Arc::new(
            PageIndex::new(vec![RootSection {
                root: name.clone(),
                pages: Vec::new(),
                folders: vec![ContentFolder::new(TreePath::require("guides").unwrap())],
                assets: std::iter::once(TreePath::require("guides/flow.mmd").unwrap()).collect(),
            }])
            .unwrap(),
        );
        let snapshots = Arc::new(ArcSwap::from(Arc::clone(&pages)));
        let cache = cache(Arc::clone(&snapshots), registry);

        let before = cache.current().unwrap();
        let tree: Value = serde_json::from_str(&before).unwrap();
        assert_eq!(tree["roots"][0]["available"], true);
        assert_eq!(
            tree["roots"][0]["tree"]["children"][0]["title"],
            "Handbooks"
        );
        assert_eq!(
            tree["roots"][0]["tree"]["children"][0]["children"][0]["type"],
            "diagram"
        );

        cache
            .availability
            .mark_unavailable(&name, UnavailableCause::WatcherFailed);

        assert!(Arc::ptr_eq(&pages, &snapshots.load_full()));
        let after = cache.current().unwrap();
        let tree: Value = serde_json::from_str(&after).unwrap();
        let archive = &tree["roots"][0];
        assert_eq!(
            archive["available"], false,
            "the cached tree still reports the root as available"
        );
        assert_eq!(archive["root"], "archive");
        assert_eq!(archive["displayName"], "Archive");
        assert_eq!(archive["editable"], true);
        assert_eq!(archive["discussionsEnabled"], false);
        let fields = archive.as_object().unwrap().keys().map(String::as_str);
        assert_eq!(
            fields.collect::<Vec<_>>().join(" "),
            "root displayName available editable primary tree discussionsEnabled"
        );
        assert_eq!(archive["tree"]["url"], "/archive");
        assert!(archive["tree"]["children"].as_array().unwrap().is_empty());
        assert_eq!(tree["roots"][1]["available"], true);
    }

    #[test]
    fn the_first_read_hides_carried_content_when_the_root_goes_down_during_the_page_read() {
        let name = RootName::PRIMARY;
        let registry = RootRegistry::of(vec![root(name.clone(), true)]).unwrap();
        let pages = Arc::new(
            PageIndex::new(vec![RootSection {
                root: name.clone(),
                pages: Vec::new(),
                folders: Vec::new(),
                assets: std::iter::once(TreePath::require("flow.mmd").unwrap()).collect(),
            }])
            .unwrap(),
        );
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let publisher = Arc::clone(&availability);
        let cache = TreeJsonCache {
            page_snapshot: Box::new(move || {
                publisher.mark_unavailable(&name, UnavailableCause::WatcherFailed);
                Arc::clone(&pages)
            }),
            registry: Arc::new(registry),
            availability,
            public: false,
            themes: ThemeCatalog::default(),
            memo: ArcSwapOption::empty(),
        };

        let tree: Value = serde_json::from_str(&cache.current().unwrap()).unwrap();
        let root = &tree["roots"][0];
        let available = root["available"].as_bool();
        let children = root["tree"]["children"].as_array().map(Vec::len);
        assert_eq!((available, children), (Some(false), Some(0)));
    }

    #[test]
    fn a_new_page_snapshot_with_equal_content_rebuilds_the_memo() {
        let snapshots = Arc::new(ArcSwap::from(PageIndex::empty()));
        let registry = RootRegistry::of(vec![root(RootName::PRIMARY, true)]).unwrap();
        let cache = cache(Arc::clone(&snapshots), registry);
        let before = cache.current().unwrap();
        assert!(Arc::ptr_eq(&before, &cache.current().unwrap()));

        snapshots.store(Arc::new(PageIndex::new(Vec::new()).unwrap()));

        let after = cache.current().unwrap();
        assert_eq!(before, after);
        assert!(!Arc::ptr_eq(&before, &after));
        assert!(Arc::ptr_eq(&after, &cache.current().unwrap()));
    }

    #[test]
    fn the_initial_index_lists_empty_roots_in_registry_rank() {
        let extra = root(RootName::require("zeta").unwrap(), false);
        let registry = RootRegistry::of(vec![extra, root(RootName::PRIMARY, true)]).unwrap();
        let cache = cache(Arc::new(ArcSwap::from(PageIndex::empty())), registry);
        let json = cache.current().unwrap();
        let tree: Value = serde_json::from_str(&json).unwrap();
        let roots = tree["roots"].as_array().unwrap();

        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0]["root"], "zeta");
        assert_eq!(roots[0]["primary"], false);
        assert_eq!(roots[0]["editable"], false);
        assert_eq!(roots[1]["root"], "docs");
        assert_eq!(roots[1]["primary"], true);
        assert_eq!(roots[1]["editable"], true);
        for root in roots {
            assert_eq!(root["available"], true);
            assert!(root.get("displayName").is_none());
            assert!(root.get("discussionsEnabled").is_none());
            assert_eq!(root["tree"]["type"], "folder");
            assert_eq!(root["tree"]["path"], "");
            assert_eq!(root["tree"]["page_count"], 0);
            assert!(root["tree"]["children"].as_array().unwrap().is_empty());
        }
        assert_eq!(
            json.as_ref(),
            concat!(
                r#"{"roots":[{"root":"zeta","available":true,"editable":false,"primary":false,"tree":"#,
                r#"{"type":"folder","name":"","title":null,"description":null,"path":"","url":"/zeta","page_count":0,"children":[]}},"#,
                r#"{"root":"docs","available":true,"editable":true,"primary":true,"tree":"#,
                r#"{"type":"folder","name":"","title":null,"description":null,"path":"","url":"/docs","page_count":0,"children":[]}}]}"#,
            )
        );
    }

    #[test]
    fn the_catalog_lists_pairs_in_config_order_and_the_assigned_root_theme() {
        let name = |raw| ThemeName::of(raw).unwrap();
        let extra = root(RootName::require("zeta").unwrap(), false);
        let mut docs = root(RootName::PRIMARY, true);
        docs.discussions_enabled = false;
        let registry = RootRegistry::of(vec![extra, docs]).unwrap();
        let cache = cache(Arc::new(ArcSwap::from(PageIndex::empty())), registry).with_themes(
            ThemeCatalog {
                names: vec![name("sepia"), name("ink")],
                roots: vec![(RootName::PRIMARY, name("ink"))],
            },
        );

        let tree: Value = serde_json::from_str(&cache.current().unwrap()).unwrap();
        let keys = |value: &Value| {
            let keys = value.as_object().unwrap().keys().map(String::as_str);
            keys.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(keys(&tree), "roots themes");
        assert_eq!(tree["themes"], Value::from(vec!["sepia", "ink"]));
        assert_eq!(
            keys(&tree["roots"][0]),
            "root available editable primary tree"
        );
        assert_eq!(
            keys(&tree["roots"][1]),
            "root available editable primary tree discussionsEnabled theme"
        );
        assert_eq!(tree["roots"][1]["theme"], "ink");
    }
}
