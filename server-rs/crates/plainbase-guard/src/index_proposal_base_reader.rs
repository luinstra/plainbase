//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/IndexProposalBaseReader.kt`.

use std::{fmt, sync::Arc};

use indexmap::IndexMap;
use plainbase_domain::content::{
    ContentPathPolicy, ContentRead, allows_root_file, allows_rooted_file,
};
use plainbase_domain::page::PageId;
use plainbase_domain::root::{RootName, RootStores, RootedPageId, RootedPath};
use plainbase_domain::service::{
    AbsenceClassifier, CurrentIndex, ProposalBaseReader, RootStoreError,
};

/// Reads proposal bases from the same index publisher and root stores as the guarded read facade.
/// Each lookup takes one immutable snapshot, so rebuilds can publish concurrently without locking
/// the reader. The domain owns the port and the absence decision.
pub struct IndexProposalBaseReader {
    current_index: CurrentIndex,
    stores: Arc<RootStores>,
    absence: Arc<AbsenceClassifier>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for IndexProposalBaseReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexProposalBaseReader")
            .finish_non_exhaustive()
    }
}

impl IndexProposalBaseReader {
    /// Wires proposal reads to the live index publisher, per-root stores, and file eligibility rules.
    pub fn new(
        current_index: CurrentIndex,
        stores: Arc<RootStores>,
        absence: Arc<AbsenceClassifier>,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    ) -> Self {
        Self {
            current_index,
            stores,
            absence,
            policies,
        }
    }
}

impl ProposalBaseReader for IndexProposalBaseReader {
    fn path_of(&self, root: &RootName, page_id: PageId) -> Option<RootedPath> {
        let snapshot = (self.current_index)();
        let page = snapshot.page_at(&RootedPageId {
            root: root.clone(),
            id: page_id,
        })?;
        // The same ID can exist in several roots. A proposal can follow a move inside its own root.
        allows_root_file(&self.policies, &page.root, &page.path).then(|| RootedPath {
            root: page.root.clone(),
            path: page.path.clone(),
        })
    }

    fn current_bytes(&self, target: &RootedPath) -> Result<ContentRead, RootStoreError> {
        if !allows_rooted_file(&self.policies, target) {
            return Ok(ContentRead::ConfirmedAbsent);
        }
        // A configured root without a store is a wiring failure that must reach the caller.
        let root = &target.root;
        let store = self.stores.find(root).ok_or_else(|| {
            RootStoreError::Other(format!(
                "no store for root '{root}': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first"
            ).into())
        })?;
        // The classifier consults durable bindings. Passing its answer through preserves the
        // difference between an unmounted root, unwitnessed bytes, and a confirmed miss.
        self.absence.read(store.as_ref(), target)
    }

    fn occupied(&self, target: &RootedPath) -> bool {
        if !allows_rooted_file(&self.policies, target) {
            return false;
        }
        let snapshot = (self.current_index)();
        // Snapshot file membership is useful even when bytes are unreadable. Apply still checks
        // exclusive creation and separately rejects canonical URL collisions.
        // This pre-apply flag can miss a canonical URL collision without ever reporting a false one.
        snapshot.by_path().contains_key(target)
            || snapshot.section(&target.root).assets.contains(&target.path)
    }
}

#[cfg(test)]
mod tests {
    use arc_swap::ArcSwap;
    use plainbase_domain::content::{
        CasResult, ContentEntry, ContentFolder, ContentStat, ContentStore, CreateResult,
        ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
    };
    use plainbase_domain::page::{Frontmatter, IndexedPage, PageIndex, RootSection};
    use plainbase_domain::principal::EditGrant;
    use plainbase_domain::repository::{IdMapRepository, Supersession};
    use plainbase_domain::root::RootStoreEntry;
    use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};

    use super::*;

    struct TestStore(fn(&TreePath) -> Result<StoreRead, RootStoreError>);

    impl ContentStore for TestStore {
        fn available(&self) -> Result<bool, RootStoreError> {
            panic!("proposal reader probed availability")
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            panic!("proposal reader scanned content")
        }

        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            Ok(match self.read_classified(path)? {
                StoreRead::Bytes(bytes) => Some(bytes),
                StoreRead::NoBytes | StoreRead::RootDown => None,
            })
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            (self.0)(path)
        }

        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("proposal reader listed content")
        }

        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("proposal reader called stat")
        }

        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            panic!("proposal reader wrote content")
        }

        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            panic!("proposal reader replaced content")
        }

        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("proposal reader created content")
        }

        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("proposal reader wrote an asset")
        }

        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            panic!("proposal reader watched content")
        }
    }

    fn policies() -> IndexMap<RootName, Arc<ContentPathPolicy>> {
        IndexMap::from([
            (RootName::PRIMARY, Arc::new(ContentPathPolicy::legacy())),
            (archive(), ContentPathPolicy::all()),
        ])
    }

    fn archive() -> RootName {
        RootName::require("archive").unwrap()
    }

    fn target(root: RootName, path: &str) -> RootedPath {
        RootedPath {
            root,
            path: TreePath::require(path).unwrap(),
        }
    }

    fn id() -> PageId {
        PageId::require("018f60f0-d80c-7461-8cc0-f51a0fcd2f41").unwrap()
    }

    fn id_map() -> Arc<dyn IdMapRepository> {
        Arc::new(SqlDelightIdMapRepository::new(Arc::new(
            DatabaseFactory::create_in_memory_driver().unwrap(),
        )))
    }

    fn reader(
        snapshot: CurrentIndex,
        store: TestStore,
        id_map: Arc<dyn IdMapRepository>,
    ) -> IndexProposalBaseReader {
        let policies = policies();
        let stores = RootStores::new(IndexMap::from([(
            RootName::PRIMARY,
            RootStoreEntry {
                store: Arc::new(store),
                manifests: None,
            },
        )]));
        IndexProposalBaseReader::new(
            snapshot,
            Arc::new(stores),
            Arc::new(AbsenceClassifier::new(id_map, policies.clone())),
            policies,
        )
    }

    fn section(target: &RootedPath) -> RootSection {
        let page = Arc::new(IndexedPage {
            root: target.root.clone(),
            id: id(),
            path: target.path.clone(),
            slug: "proposals".into(),
            url_path: Some(TreePath::require("proposals").unwrap()),
            title: "Proposals".into(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            content_hash: String::new(),
            markdown: String::new(),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        });
        RootSection {
            root: target.root.clone(),
            pages: vec![page],
            folders: Vec::new(),
            assets: Default::default(),
        }
    }

    #[test]
    fn unavailable_proposal_base_is_root_down() {
        let reader = reader(
            Box::new(PageIndex::empty),
            TestStore(|_| Ok(StoreRead::RootDown)),
            id_map(),
        );
        let target = target(RootName::PRIMARY, "unavailable.md");

        assert_eq!(
            reader.current_bytes(&target).unwrap(),
            ContentRead::RootDown
        );
    }

    #[test]
    fn proposal_bytes_keep_durable_absence_and_fresh_content_distinct() {
        let bound = target(RootName::PRIMARY, "bound.md");
        let missing = target(RootName::PRIMARY, "missing.md");
        let present = target(RootName::PRIMARY, "present.md");
        let id_map = id_map();
        id_map
            .bind(&bound, id(), true, &Supersession::none())
            .unwrap();
        let store = TestStore(|path| {
            Ok(if path.name() == "present.md" {
                StoreRead::Bytes(b"# Fresh proposal base\n".to_vec())
            } else {
                StoreRead::NoBytes
            })
        });
        let reader = reader(Box::new(PageIndex::empty), store, id_map);

        assert_eq!(
            reader.current_bytes(&bound).unwrap(),
            ContentRead::AbsenceUnknown
        );
        assert_eq!(
            reader.current_bytes(&missing).unwrap(),
            ContentRead::ConfirmedAbsent
        );
        assert_eq!(
            reader.current_bytes(&present).unwrap(),
            ContentRead::Bytes(b"# Fresh proposal base\n".to_vec())
        );
    }

    #[test]
    fn path_of_follows_only_the_pinned_roots_visible_page_in_the_latest_snapshot() {
        let initial = target(RootName::PRIMARY, "old.md");
        let moved = target(RootName::PRIMARY, "moved.md");
        let hidden = target(RootName::PRIMARY, ".private.md");
        let foreign = target(archive(), "archived.md");
        let snapshots = Arc::new(ArcSwap::from_pointee(
            PageIndex::new(vec![section(&initial), section(&foreign)]).unwrap(),
        ));
        let publish = Arc::clone(&snapshots);
        let reader = reader(
            Box::new(move || snapshots.load_full()),
            TestStore(|_| panic!("path lookup read content")),
            id_map(),
        );

        assert_eq!(reader.path_of(&RootName::PRIMARY, id()), Some(initial));
        assert_eq!(reader.path_of(&archive(), id()), Some(foreign.clone()));
        publish.store(Arc::new(
            PageIndex::new(vec![section(&moved), section(&foreign)]).unwrap(),
        ));
        assert_eq!(reader.path_of(&RootName::PRIMARY, id()), Some(moved));
        publish.store(Arc::new(
            PageIndex::new(vec![section(&hidden), section(&foreign)]).unwrap(),
        ));
        assert_eq!(reader.path_of(&RootName::PRIMARY, id()), None);
        publish.store(Arc::new(PageIndex::new(vec![section(&foreign)]).unwrap()));
        assert_eq!(reader.path_of(&RootName::PRIMARY, id()), None);
    }

    #[test]
    fn unreadable_pages_and_assets_still_occupy_only_eligible_file_paths() {
        let indexed = target(RootName::PRIMARY, "guide.md");
        let hidden = target(RootName::PRIMARY, ".private.svg");
        let asset = target(RootName::PRIMARY, "flow.svg");
        let folder = target(RootName::PRIMARY, "folder");
        let url = target(RootName::PRIMARY, "proposals");
        let foreign = target(archive(), "flow.svg");
        let unconfigured = target(RootName::require("unconfigured").unwrap(), "flow.svg");
        let mut root = section(&indexed);
        root.assets.insert(hidden.path.clone());
        root.assets.insert(asset.path.clone());
        root.folders.push(ContentFolder::new(folder.path.clone()));
        let snapshot = Arc::new(PageIndex::new(vec![root]).unwrap());
        let reader = reader(
            Box::new(move || Arc::clone(&snapshot)),
            TestStore(|path| match path.name() {
                "guide.md" | "flow.svg" => Ok(StoreRead::RootDown),
                _ => panic!("a hidden read touched the store"),
            }),
            id_map(),
        );

        assert_eq!(
            reader.current_bytes(&indexed).unwrap(),
            ContentRead::RootDown
        );
        assert_eq!(reader.current_bytes(&asset).unwrap(), ContentRead::RootDown);
        assert!(reader.occupied(&indexed));
        assert!(reader.occupied(&asset));
        assert!(!reader.occupied(&folder));
        assert!(!reader.occupied(&url));
        assert!(!reader.occupied(&foreign));
        assert!(!reader.occupied(&hidden));
        assert!(!reader.occupied(&unconfigured));
        assert_eq!(
            reader.current_bytes(&hidden).unwrap(),
            ContentRead::ConfirmedAbsent
        );
        assert_eq!(
            reader.current_bytes(&unconfigured).unwrap(),
            ContentRead::ConfirmedAbsent
        );
    }

    #[test]
    fn read_failures_keep_their_type_and_the_missing_store_message() {
        let reader = reader(
            Box::new(PageIndex::empty),
            TestStore(|_| {
                Err(RootStoreError::Io(std::io::Error::other(
                    "content read failed",
                )))
            }),
            id_map(),
        );
        let live = target(RootName::PRIMARY, "guide.md");
        let no_store = target(archive(), "guide.md");

        let error = reader.current_bytes(&live).unwrap_err();
        assert!(matches!(error, RootStoreError::Io(_)));
        assert_eq!(error.to_string(), "content read failed");
        let error = reader.current_bytes(&no_store).unwrap_err();
        assert!(matches!(error, RootStoreError::Other(_)));
        assert_eq!(
            error.to_string(),
            "no store for root 'archive': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first"
        );
    }
}
