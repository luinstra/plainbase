//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectListReadCompletenessTest.kt`.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{ContentStore, ScanResult, StoreRead, TreePath};
use plainbase_domain::kt::SystemClock;
use plainbase_domain::page::{FrontmatterParser, PageId, PageIndex, PageIndexView};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::repository::RootTopologyRepository;
use plainbase_domain::repository::{
    IdMapRepository, PageCheckpointRepository, RetirementRepository, StoreError,
};
use plainbase_domain::root::{
    BindingLatch, BindingRef, BindingStatus, HistoryMode, ObservationEpoch, Root, RootAvailability,
    RootBackend, RootBinding, RootConvergence, RootLimbo, RootName, RootRegistry, RootedPageId,
    RootedPath, RowsAtStart,
};
use plainbase_domain::service::{
    CitationFactory, FrontmatterPatcher, IdProvider, IndexBuilder, IndexBuilderPorts,
    IndexBuilderSource, PageIdentityService, PublicationListener, RootStoreError, UrlAliasRegistry,
    UuidV7IdProvider,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_objectstore::{MirrorState, ObjectContentStore, ObjectContentStoreOptions, ObjectIo};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, SqlDelightIdMapRepository, SqlDelightPageCheckpointRepository,
    SqlDelightRetirementRepository, SqlDelightRootTopologyRepository, SqlDelightUrlAliasRepository,
};
use plainbase_testkit::{ObjectAbsenceWorld, allow_all_policies, materialized_page, page};

#[path = "support/object.rs"]
pub mod object;
use object::{ObservedStore, TestIds, fake_object_store::FakeObjectStore};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;
type Checkpoints = IndexMap<RootedPageId, Option<TreePath>>;
type LiveBindings = HashMap<RootedPath, (PageId, bool)>;
type RetiredBindings = HashSet<(RootedPath, PageId)>;

const BINDING: &str = "https://r2.example|handbook|";

#[test]
fn should_retain_every_bound_page_when_one_enumerated_candidate_loses_bytes_after_a_complete_scan()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let fixture = ReadFixture::new(true)?;
    let initial = fixture.prepare_initial(&mut world)?;
    fixture.bucket.remove(&fixture.a.path.value());
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;

    let manifest = store
        .latest_manifest()
        .expect("the deletion poll completed its LIST");
    assert_eq!(
        manifest.listed,
        HashSet::from([fixture.c.path.clone(), fixture.anchor.path.clone()])
    );
    assert_eq!(
        manifest.rows_at_start,
        IndexSet::from([
            fixture.a.binding(),
            fixture.c.binding(),
            fixture.anchor.binding()
        ])
    );

    let c_file = world.mirror_root().join(fixture.c.path.value());
    let c_bytes = fixture.c.bytes.clone();
    let scan_paths = HashSet::from([fixture.c.path.clone(), fixture.anchor.path.clone()]);
    let c = fixture.c.primary_path();
    let c_id = fixture.c.id;
    let id_map = world.id_map().clone();
    let observed = Arc::new(
        ObservedStore::new(store.clone())
            .with_after_scan(move |scan| {
                assert!(scan.complete);
                assert_eq!(scanned_paths(scan), scan_paths);
                assert_eq!(fs::read(&c_file).map_err(RootStoreError::Io)?, c_bytes);
                // Lose the bytes after enumeration while the anchor keeps the mirror available.
                fs::remove_file(&c_file).expect("the test can delete the C mirror file");
                Ok(())
            })
            .with_after_read(move |path, read| {
                if *path == c.path {
                    assert_eq!(*read, StoreRead::NoBytes);
                    let row = id_map
                        .find(&c)
                        .map_err(|error| RootStoreError::Other(Box::new(error)))?
                        .expect("the candidate was still bound during the classified read");
                    assert_eq!((row.id, row.materialized), (c_id, true));
                }
                Ok(())
            }),
    );
    let snapshot = world
        .builder_with(Arc::new(NoOpHistoryProvider), Some(observed.clone()))?
        .rebuild()?;

    assert_eq!(observed.scan_count(), 1);
    assert_eq!(live_bindings(world.id_map())?, fixture.initial_bindings());
    assert_eq!(
        observed
            .take_reads()
            .into_iter()
            .filter(|(path, _)| *path == fixture.c.path)
            .collect::<Vec<_>>(),
        [(fixture.c.path.clone(), StoreRead::NoBytes)],
    );
    assert_eq!(
        snapshot_paths(&snapshot),
        HashSet::from([fixture.anchor.primary_path()])
    );
    assert!(retired_bindings(world.id_map())?.is_empty());
    assert_eq!(world.checkpoints().load(), initial);
    assert_limbo(world.limbo(), [fixture.a.binding(), fixture.c.binding()]);
    world.close()
}

#[test]
fn should_publish_bytes_without_identity_as_an_unmaterialized_page() -> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let fixture = ReadFixture::new(false)?;
    let initial = fixture.prepare_initial(&mut world)?;
    let draft = page("draft.md")?;
    let draft_bytes = b"---\ntitle: Draft\n---\n\n# Draft\n\nbody\n";
    fixture.bucket.remove(&fixture.a.path.value());
    fixture.bucket.seed(&draft.value(), draft_bytes);
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;

    let scan = store.scan()?;
    assert!(scan.complete);
    assert_eq!(
        scanned_paths(&scan),
        HashSet::from([draft.clone(), fixture.anchor.path.clone()])
    );
    assert_eq!(
        store.read_classified(&draft)?,
        StoreRead::Bytes(draft_bytes.to_vec())
    );
    assert_eq!(FrontmatterReader.parse(draft_bytes).scalar("id"), None);

    let observed = Arc::new(ObservedStore::new(store.clone()));
    let snapshot = world
        .builder_with(Arc::new(NoOpHistoryProvider), Some(observed.clone()))?
        .rebuild()?;
    let draft_rooted = rooted_path(&RootName::PRIMARY, &draft);
    let draft_page = &snapshot.by_path()[&draft_rooted];
    let draft_binding = world
        .id_map()
        .find(&draft_rooted)?
        .expect("the draft is bound");

    assert_eq!(
        observed
            .take_reads()
            .into_iter()
            .filter(|(path, _)| *path == draft)
            .collect::<Vec<_>>(),
        [(draft, StoreRead::Bytes(draft_bytes.to_vec()))],
    );
    assert!(!draft_page.materialized);
    assert_eq!(
        (draft_binding.id, draft_binding.materialized),
        (draft_page.id, false)
    );
    assert_eq!(
        snapshot_paths(&snapshot),
        HashSet::from([draft_rooted, fixture.anchor.primary_path()])
    );
    assert!(world.id_map().find(&fixture.a.primary_path())?.is_none());
    assert_eq!(
        retired_bindings(world.id_map())?,
        HashSet::from([(fixture.a.primary_path(), fixture.a.id)])
    );
    assert_eq!(
        world.checkpoints().load(),
        IndexMap::from([
            (draft_page.rooted(), draft_page.url_path.clone()),
            (
                rooted_id(&RootName::PRIMARY, fixture.anchor.id),
                initial[&rooted_id(&RootName::PRIMARY, fixture.anchor.id)].clone()
            ),
        ]),
    );
    assert!(world.limbo().current().is_empty());
    world.close()
}

#[test]
fn should_retire_prior_bindings_when_a_complete_generation_has_zero_markdown_candidates()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let fixture = ReadFixture::new(false)?;
    fixture.prepare_initial(&mut world)?;
    fixture.remove_initial_pages();
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;

    assert!(
        store
            .latest_manifest()
            .expect("the empty LIST completed")
            .listed
            .is_empty()
    );
    let scan = store.scan()?;
    assert!(scan.complete);
    assert!(scan.files.is_empty());
    assert!(store.available()?);

    let snapshot = world.builder()?.rebuild()?;
    assert!(snapshot.pages().is_empty());
    let section = snapshot.section(&RootName::PRIMARY);
    assert!(section.pages.is_empty());
    assert!(section.folders.is_empty());
    assert!(section.assets.is_empty());
    fixture.assert_initial_pages_retired(&world)?;
    world.close()
}

#[test]
fn should_retire_prior_pages_while_excluding_assets_and_ignored_or_metadata_descendants()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let fixture = ReadFixture::new(false)?;
    fixture.prepare_initial(&mut world)?;
    fixture.remove_initial_pages();
    let asset = page("asset.bin")?;
    let uppercase = page("UPPER.MD")?;
    let hidden = page(".hidden.md")?;
    let metadata_descendant = page("_folder.yaml/ignored.md")?;
    fixture.bucket.seed(&asset.value(), b"\x01\x02\x03");
    fixture.bucket.seed(&uppercase.value(), b"not a page");
    fixture.bucket.seed(&hidden.value(), b"hidden");
    fixture
        .bucket
        .seed(&metadata_descendant.value(), b"ignored");
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;

    let manifest = store
        .latest_manifest()
        .expect("the replacement LIST completed");
    assert_eq!(
        manifest.listed,
        HashSet::from([asset.clone(), uppercase.clone(), metadata_descendant])
    );
    let scan = store.scan()?;
    assert!(scan.complete);
    assert_eq!(
        scanned_paths(&scan),
        HashSet::from([asset.clone(), uppercase.clone()])
    );

    let observed = Arc::new(ObservedStore::new(store.clone()));
    let snapshot = world
        .builder_with(Arc::new(NoOpHistoryProvider), Some(observed.clone()))?
        .rebuild()?;
    assert!(observed.take_reads().is_empty());
    assert!(snapshot.pages().is_empty());
    assert_eq!(
        snapshot.section(&RootName::PRIMARY).assets,
        IndexSet::from([asset, uppercase])
    );
    fixture.assert_initial_pages_retired(&world)?;
    world.close()
}

#[test]
fn should_retain_bindings_when_the_walk_is_incomplete_even_though_every_read_succeeds() -> TestResult
{
    let mut world = ObjectAbsenceWorld::new()?;
    let fixture = ReadFixture::new(false)?;
    let initial = fixture.prepare_initial(&mut world)?;
    fixture.bucket.remove(&fixture.a.path.value());
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;

    let anchor = fixture.anchor.path.clone();
    let observed = Arc::new(
        ObservedStore::new(store.clone()).with_after_scan(move |scan| {
            assert!(scan.complete);
            assert_eq!(scanned_paths(scan), HashSet::from([anchor.clone()]));
            // The readable anchor is enough to publish a page. Retirement also needs a complete walk.
            scan.complete = false;
            Ok(())
        }),
    );
    let snapshot = world
        .builder_with(Arc::new(NoOpHistoryProvider), Some(observed.clone()))?
        .rebuild()?;

    assert_eq!(observed.scan_count(), 1);
    assert_eq!(
        observed.take_reads(),
        [(
            fixture.anchor.path.clone(),
            StoreRead::Bytes(fixture.anchor.bytes.clone())
        )]
    );
    assert_eq!(
        snapshot_paths(&snapshot),
        HashSet::from([fixture.anchor.primary_path()])
    );
    assert_eq!(live_bindings(world.id_map())?, fixture.initial_bindings());
    assert!(retired_bindings(world.id_map())?.is_empty());
    assert_eq!(world.checkpoints().load(), initial);
    assert_limbo(world.limbo(), [fixture.a.binding()]);
    world.close()
}

#[test]
fn should_isolate_object_list_retirement_between_programmatic_object_roots() -> TestResult {
    let world = DualObjectWorld::new()?;
    let ids = TestIds::default();
    let victim = SeededPage::new("a.md", ids.next(), "victim")?;
    let primary_anchor = SeededPage::new("primary-anchor.md", ids.next(), "primary")?;
    let peer_anchor = SeededPage::new("peer-anchor.md", ids.next(), "peer")?;
    let replacement = page("b.md")?;
    // The same relative path and ID live independently in both roots.
    for (root, anchor) in [
        (&world.primary, &primary_anchor),
        (&world.peer, &peer_anchor),
    ] {
        victim.seed(&root.bucket);
        anchor.seed(&root.bucket);
        root.boot(&world.latch)?;
    }

    let primary = &world.primary.root.name;
    let peer = &world.peer.root.name;
    let primary_victim = victim.primary_path();
    let peer_victim = rooted_path(peer, &victim.path);
    let primary_anchor_path = primary_anchor.primary_path();
    let peer_anchor_path = rooted_path(peer, &peer_anchor.path);
    let victim_in_peer = rooted_id(peer, victim.id);

    let initial = world.builder(None)?.rebuild()?;
    assert_eq!(
        snapshot_paths(&initial),
        HashSet::from([
            primary_victim.clone(),
            primary_anchor_path.clone(),
            peer_victim.clone(),
            peer_anchor_path.clone(),
        ])
    );
    assert_eq!(
        live_bindings(&world.id_map)?,
        HashMap::from([
            (primary_victim.clone(), (victim.id, true)),
            (primary_anchor_path.clone(), (primary_anchor.id, true)),
            (peer_victim.clone(), (victim.id, true)),
            (peer_anchor_path.clone(), (peer_anchor.id, true)),
        ])
    );
    let mut expected_checkpoints: Checkpoints = [
        rooted_id(primary, victim.id),
        rooted_id(primary, primary_anchor.id),
        victim_in_peer.clone(),
        rooted_id(peer, peer_anchor.id),
    ]
    .into_iter()
    .map(|id| {
        let url_path = initial.by_rooted_id()[&id].url_path.clone();
        (id, url_path)
    })
    .collect();
    assert_eq!(world.checkpoints.load(), expected_checkpoints);
    assert!(retired_bindings(&world.id_map)?.is_empty());
    assert!(world.limbo.current().is_empty());

    world.primary.bucket.remove(&victim.path.value());
    world
        .primary
        .bucket
        .seed(&replacement.value(), &victim.bytes);
    world.peer.bucket.remove(&victim.path.value());
    world.primary.store.poll_once(|_| Ok(()))?;
    world.peer.store.poll_once(|_| Ok(()))?;

    let replacement_file = world.primary.mirror.join(replacement.value());
    let expected = HashSet::from([replacement.clone(), primary_anchor.path.clone()]);
    let observed = Arc::new(
        ObservedStore::new(world.primary.store.clone()).with_after_scan(move |scan| {
            assert!(scan.complete);
            assert_eq!(scanned_paths(scan), expected);
            fs::remove_file(&replacement_file)
                .expect("the test can delete the primary replacement mirror file");
            Ok(())
        }),
    );

    let snapshot = world.builder(Some(observed))?.rebuild()?;
    assert_eq!(
        snapshot_paths(&snapshot),
        HashSet::from([primary_anchor_path, peer_anchor_path])
    );
    assert!(!snapshot.by_path().contains_key(&primary_victim));
    assert!(
        !snapshot
            .by_path()
            .contains_key(&rooted_path(primary, &replacement))
    );
    assert!(!snapshot.by_path().contains_key(&peer_victim));
    assert_eq!(
        world
            .id_map
            .binding_in_root(primary, victim.id)?
            .map(|row| row.path),
        Some(primary_victim)
    );
    assert!(world.id_map.binding_in_root(peer, victim.id)?.is_none());
    assert_eq!(
        retired_bindings(&world.id_map)?,
        HashSet::from([(peer_victim, victim.id)])
    );
    assert!(expected_checkpoints.shift_remove(&victim_in_peer).is_some());
    assert_eq!(world.checkpoints.load(), expected_checkpoints);
    assert_limbo(&world.limbo, [victim.binding()]);
    assert_eq!(
        world.primary.bucket.current_bytes(&replacement.value()),
        Some(victim.bytes)
    );
    world.close()
}

#[derive(Debug)]
struct SeededPage {
    path: TreePath,
    id: PageId,
    bytes: Vec<u8>,
}

impl SeededPage {
    fn new(path: &str, id: PageId, title: &str) -> TestResult<Self> {
        Ok(Self {
            path: page(path)?,
            id,
            bytes: materialized_page(id, title),
        })
    }

    fn seed(&self, bucket: &FakeObjectStore) {
        bucket.seed(&self.path.value(), &self.bytes);
    }

    fn primary_path(&self) -> RootedPath {
        rooted_path(&RootName::PRIMARY, &self.path)
    }

    fn binding(&self) -> BindingRef {
        BindingRef {
            path: self.path.clone(),
            id: self.id,
        }
    }
}

#[derive(Debug)]
struct ReadFixture {
    a: SeededPage,
    c: SeededPage,
    anchor: SeededPage,
    bucket: Arc<FakeObjectStore>,
    with_bound_candidate: bool,
}

impl ReadFixture {
    fn new(with_bound_candidate: bool) -> TestResult<Self> {
        let ids = TestIds::default();
        let fixture = Self {
            a: SeededPage::new("a.md", ids.next(), "A")?,
            c: SeededPage::new("c.md", ids.next(), "C")?,
            anchor: SeededPage::new("anchor.md", ids.next(), "Anchor")?,
            bucket: Arc::new(FakeObjectStore::default()),
            with_bound_candidate,
        };
        for page in fixture.initial_pages() {
            page.seed(&fixture.bucket);
        }
        Ok(fixture)
    }

    fn initial_pages(&self) -> impl Iterator<Item = &SeededPage> {
        std::iter::once(&self.a)
            .chain(self.with_bound_candidate.then_some(&self.c))
            .chain(std::iter::once(&self.anchor))
    }

    fn initial_bindings(&self) -> LiveBindings {
        self.initial_pages()
            .map(|page| (page.primary_path(), (page.id, true)))
            .collect()
    }

    fn prepare_initial(&self, world: &mut ObjectAbsenceWorld) -> TestResult<Checkpoints> {
        let binding = RootBinding::new(BINDING);
        let snapshot = world
            .boot(self.bucket.clone(), binding.clone(), true)?
            .rebuild()?;
        assert_eq!(
            world
                .topology()
                .topology(&RootName::PRIMARY)?
                .unwrap()
                .status,
            BindingStatus::Trusted
        );
        assert_eq!(
            snapshot_paths(&snapshot),
            self.initial_pages().map(SeededPage::primary_path).collect()
        );
        for page in self.initial_pages() {
            assert!(snapshot.by_rooted_id()[&rooted_id(&RootName::PRIMARY, page.id)].materialized);
        }
        assert_eq!(live_bindings(world.id_map())?, self.initial_bindings());
        assert!(retired_bindings(world.id_map())?.is_empty());
        assert!(world.limbo().current().is_empty());
        let urls = snapshot_checkpoints(&snapshot);
        assert_eq!(world.checkpoints().load(), urls);
        let manifest = world
            .store()?
            .latest_manifest()
            .expect("hydration published the initial LIST");
        assert_eq!(manifest.binding, binding);
        assert_eq!(
            manifest.listed,
            self.initial_pages()
                .map(|page| page.path.clone())
                .collect::<HashSet<_>>()
        );
        assert!(manifest.rows_at_start.is_empty());
        Ok(urls)
    }

    fn remove_initial_pages(&self) {
        self.bucket.remove(&self.a.path.value());
        self.bucket.remove(&self.anchor.path.value());
    }

    fn assert_initial_pages_retired(&self, world: &ObjectAbsenceWorld) -> TestResult {
        assert!(world.id_map().bindings()?.is_empty());
        assert!(world.checkpoints().load().is_empty());
        assert_eq!(
            retired_bindings(world.id_map())?,
            HashSet::from([
                (self.a.primary_path(), self.a.id),
                (self.anchor.primary_path(), self.anchor.id),
            ])
        );
        assert!(world.limbo().current().is_empty());
        Ok(())
    }
}

fn rooted_path(root: &RootName, path: &TreePath) -> RootedPath {
    RootedPath {
        root: root.clone(),
        path: path.clone(),
    }
}

fn rooted_id(root: &RootName, id: PageId) -> RootedPageId {
    RootedPageId {
        root: root.clone(),
        id,
    }
}

fn snapshot_paths(snapshot: &PageIndex) -> HashSet<RootedPath> {
    snapshot
        .pages()
        .iter()
        .map(|page| rooted_path(&page.root, &page.path))
        .collect()
}

fn snapshot_checkpoints(snapshot: &PageIndex) -> Checkpoints {
    snapshot
        .pages()
        .iter()
        .map(|page| (page.rooted(), page.url_path.clone()))
        .collect()
}

fn scanned_paths(scan: &ScanResult) -> HashSet<TreePath> {
    scan.files.iter().map(|file| file.path.clone()).collect()
}

fn live_bindings(id_map: &SqlDelightIdMapRepository) -> Result<LiveBindings, StoreError> {
    Ok(id_map
        .bindings()?
        .into_iter()
        .map(|row| (row.path, (row.id, row.materialized)))
        .collect())
}

fn retired_bindings(id_map: &SqlDelightIdMapRepository) -> Result<RetiredBindings, StoreError> {
    Ok(id_map
        .retired_bindings()?
        .into_iter()
        .map(|row| (row.path, row.id))
        .collect())
}

fn assert_limbo<const N: usize>(limbo: &RootLimbo, expected: [BindingRef; N]) {
    assert_eq!(
        *limbo.current(),
        IndexMap::from([(RootName::PRIMARY, IndexSet::from(expected))])
    );
}

/// Two programmatic roots with independent buckets and mirrors sharing one app database.
#[derive(Debug)]
struct DualObjectWorld {
    primary: ObjectRoot,
    peer: ObjectRoot,
    registry: RootRegistry,
    db: Arc<AppDb>,
    id_map: Arc<SqlDelightIdMapRepository>,
    retirements: Arc<SqlDelightRetirementRepository>,
    latch: Arc<BindingLatch>,
    aliases: Arc<UrlAliasRegistry>,
    checkpoints: Arc<SqlDelightPageCheckpointRepository>,
    limbo: Arc<RootLimbo>,
    data_dir: tempfile::TempDir,
}

impl DualObjectWorld {
    fn new() -> TestResult<Self> {
        let data_dir = tempfile::Builder::new()
            .prefix("pb-dual-object-read")
            .tempdir()?;
        let db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
        let id_map = Arc::new(SqlDelightIdMapRepository::new(db.clone()));
        let retirements = Arc::new(SqlDelightRetirementRepository::new(db.clone()));
        let make_root = |root, bucket, binding| {
            ObjectRoot::new(
                root,
                bucket,
                binding,
                data_dir.path(),
                id_map.clone(),
                retirements.clone(),
            )
        };
        let primary = make_root(RootName::PRIMARY, "primary", "https://primary|docs|")?;
        let peer = make_root(RootName::require("peer")?, "peer", "https://peer|docs|")?;
        let registry = RootRegistry::of(vec![primary.root.clone(), peer.root.clone()])?;
        let latch = Arc::new(BindingLatch::new(Arc::new(
            SqlDelightRootTopologyRepository::new(db.clone()),
        )));
        let aliases = Arc::new(UrlAliasRegistry::new(Arc::new(
            SqlDelightUrlAliasRepository::new(db.clone()),
        ))?);
        let checkpoints = Arc::new(SqlDelightPageCheckpointRepository::new(db.clone()));
        Ok(Self {
            primary,
            peer,
            registry,
            db,
            id_map,
            retirements,
            latch,
            aliases,
            checkpoints,
            limbo: Arc::new(RootLimbo::default()),
            data_dir,
        })
    }

    fn builder(&self, primary_store: Option<Arc<dyn ContentStore>>) -> TestResult<IndexBuilder> {
        let names = self.registry.roots().iter().map(|root| root.name.clone());
        Ok(IndexBuilder::new(
            vec![self.primary.source(primary_store), self.peer.source(None)],
            &|root| {
                self.registry
                    .rank(root)
                    .and_then(|rank| i32::try_from(rank).ok())
                    .unwrap_or(-1)
            },
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(FrontmatterReader),
                renderer_factory: Arc::new(render),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: self.id_map.clone(),
                alias_registry: self.aliases.clone(),
                checkpoint: self.checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: names.clone().collect(),
                listeners: vec![Arc::new(CheckpointPublication(self.checkpoints.clone()))],
                page_listeners: Vec::new(),
                search_indexer: None,
                availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
                retirements: self.retirements.clone(),
                limbo: self.limbo.clone(),
                epochs: Arc::new(ObservationEpoch::new(
                    self.retirements.clone(),
                    Arc::new(RootConvergence::new()),
                )),
                bindings: self.latch.clone(),
                policies: allow_all_policies(names),
            },
        )?)
    }

    fn close(self) -> TestResult {
        self.primary.store.close();
        self.peer.store.close();
        drop(self.primary);
        drop(self.peer);
        self.db.close()?;
        let _ = self.data_dir.close();
        Ok(())
    }
}

#[derive(Debug)]
struct ObjectRoot {
    root: Root,
    mirror: PathBuf,
    bucket: Arc<FakeObjectStore>,
    store: Arc<ObjectContentStore<FakeObjectStore>>,
}

impl ObjectRoot {
    fn new(
        name: RootName,
        bucket_name: &str,
        binding: &str,
        data_dir: &Path,
        id_map: Arc<SqlDelightIdMapRepository>,
        retirements: Arc<SqlDelightRetirementRepository>,
    ) -> TestResult<Self> {
        let mirror = data_dir.join(format!("{bucket_name}-mirror"));
        fs::create_dir(&mirror)?;
        let local = LocalContentStore::new(mirror.clone())?.with_root_name(name.clone());
        let state = MirrorState::new(data_dir.join(format!("{bucket_name}-state")));
        let bucket = Arc::new(FakeObjectStore::default());
        let mut options = ObjectContentStoreOptions::new(
            mirror.clone(),
            RootBinding::new(binding),
            String::new(),
            Duration::from_secs(3600),
            Arc::new(|_| Ok(false)),
        );
        let root_name = name.clone();
        options.rows_at_start = Arc::new(move || {
            // Read the epoch first, so a bind between these reads invalidates the captured stamp.
            let binding_epoch = retirements.binding_epoch(&root_name)?;
            let rows = id_map
                .bindings()?
                .into_iter()
                .filter(|row| row.path.root == root_name)
                .map(|row| BindingRef {
                    path: row.path.path,
                    id: row.id,
                })
                .collect();
            Ok(RowsAtStart {
                rows,
                binding_epoch,
            })
        });
        let store = Arc::new(ObjectContentStore::new(
            bucket.clone(),
            Arc::new(ObjectIo::new()?),
            Arc::new(local),
            Arc::new(state),
            options,
        )?);
        let root = Root::new(
            name,
            RootBackend::Object {
                bucket: bucket_name.to_owned(),
                prefix: String::new(),
            },
            true,
            HistoryMode::Off,
        );
        Ok(Self {
            root,
            mirror,
            bucket,
            store,
        })
    }

    fn boot(&self, latch: &BindingLatch) -> TestResult {
        if latch.observe(&self.root.name, self.store.binding())? != BindingStatus::Trusted {
            // An untrusted binding must establish its witness bytes against its own bucket.
            self.store.rebind();
        }
        self.store.hydrate(false, || Ok(IndexSet::new()))?;
        Ok(())
    }

    fn source(&self, override_store: Option<Arc<dyn ContentStore>>) -> IndexBuilderSource {
        IndexBuilderSource {
            root: self.root.clone(),
            store: override_store.unwrap_or_else(|| self.store.clone()),
            history: Arc::new(NoOpHistoryProvider),
            manifests: Some(self.store.clone()),
        }
    }
}

struct CheckpointPublication(Arc<dyn PageCheckpointRepository>);

impl PublicationListener for CheckpointPublication {
    fn published(&self, snapshot: &Arc<PageIndex>, retired: &IndexSet<RootedPageId>) -> TestResult {
        Ok(self.0.replace_from(snapshot, retired)?)
    }
}

fn render(view: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
    Box::new(PulldownRenderer::new(view))
}
