//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectMirrorReadAfterCompleteScanTest.kt`.
//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest.kt`.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{ScanResult, StoreRead, TreePath};
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::repository::{
    IdMapRepository, PageCheckpointRepository, RetirementRepository, RootTopologyRepository,
};
use plainbase_domain::root::{
    BindingRef, BindingStatus, ObjectManifest, RootBinding, RootLimbo, RootName, RootedPageId,
    RootedPath,
};
use plainbase_domain::service::IdProvider;
use plainbase_git::NoOpHistoryProvider;
use plainbase_objectstore::{ObjectContentStore, ObjectStoreClient};
use plainbase_testkit::{ObjectAbsenceWorld, materialized_page, page};

#[path = "support/object.rs"]
pub mod object;
use object::{ObservedStore, TestIds, fake_object_store::FakeObjectStore};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;
type Hybrid = Arc<ObjectContentStore<dyn ObjectStoreClient>>;
type Checkpoints = IndexMap<RootedPageId, Option<TreePath>>;

#[test]
fn should_retain_the_materialized_binding_when_the_mirror_loses_the_renamed_page_after_a_complete_scan()
-> TestResult {
    let (world, fixture, initial) = prepare_jvm()?;
    fixture.rename_victim();
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;
    let manifest = fixture.assert_post_poll(&world, &initial, [&fixture.b, &fixture.anchor])?;

    let observed = fixture.observe_scan(
        store,
        [&fixture.b, &fixture.anchor],
        Some((world.mirror_root(), world.id_map().clone(), &manifest)),
    );
    let snapshot = world
        .builder_with(Arc::new(NoOpHistoryProvider), Some(observed.clone()))?
        .rebuild()?;
    fixture.assert_lost_mirror_bytes(store, world.mirror_root(), &manifest, &observed)?;
    fixture.assert_retained_binding(&snapshot, &initial, &state(&world))?;

    store.poll_once(|_| Ok(()))?;
    let recovered = world.builder()?.rebuild()?;
    fixture.assert_readable_rename(&recovered, &initial, &state(&world))?;
    drop(observed);
    world.close()
}

#[test]
fn should_preserve_the_renamed_page_when_its_mirror_bytes_remain_readable() -> TestResult {
    let (world, fixture, initial) = prepare_jvm()?;
    fixture.rename_victim();
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;
    fixture.assert_post_poll(&world, &initial, [&fixture.b, &fixture.anchor])?;

    let observed = fixture.observe_scan(store, [&fixture.b, &fixture.anchor], None);
    let snapshot = world
        .builder_with(Arc::new(NoOpHistoryProvider), Some(observed.clone()))?
        .rebuild()?;
    assert_eq!(observed.scan_count(), 1);
    assert_read(
        &observed,
        &fixture.b,
        StoreRead::Bytes(fixture.victim_bytes.clone()),
    );
    fixture.assert_readable_rename(&snapshot, &initial, &state(&world))?;
    drop(observed);
    world.close()
}

#[test]
fn should_retire_the_old_binding_when_the_bucket_genuinely_deletes_the_page() -> TestResult {
    let (world, fixture, initial) = prepare_jvm()?;
    fixture.bucket.remove(&fixture.a.value());
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;
    fixture.assert_post_poll(&world, &initial, [&fixture.anchor])?;

    let observed = fixture.observe_scan(store, [&fixture.anchor], None);
    let snapshot = world
        .builder_with(Arc::new(NoOpHistoryProvider), Some(observed.clone()))?
        .rebuild()?;
    assert_eq!(observed.scan_count(), 1);
    assert_read(
        &observed,
        &fixture.anchor,
        StoreRead::Bytes(fixture.anchor_bytes.clone()),
    );
    fixture.assert_deletion(&snapshot, &initial, &state(&world))?;
    drop(observed);
    world.close()
}

fn prepare_jvm() -> TestResult<(ObjectAbsenceWorld, Fixture, Checkpoints)> {
    let mut world = ObjectAbsenceWorld::new()?;
    let ids = TestIds::default();
    let fixture = Fixture::new(
        "https://r2.example|handbook|",
        ids.next(),
        ids.next(),
        "victim",
        "anchor",
    )?;
    let snapshot = world
        .boot(fixture.bucket.clone(), fixture.binding.clone(), true)?
        .rebuild()?;
    fixture.assert_trusted(world.topology().as_ref())?;
    let initial = fixture.assert_initial(&snapshot, &state(&world))?;
    assert!(initial.values().all(Option::is_some));
    let manifest = world
        .store()?
        .latest_manifest()
        .expect("hydration published a LIST");
    assert_eq!(manifest.binding, fixture.binding);
    assert_eq!(manifest.listed, paths([&fixture.a, &fixture.anchor]));
    assert!(manifest.rows_at_start.is_empty());
    Ok((world, fixture, initial))
}

struct Fixture {
    a: TreePath,
    b: TreePath,
    anchor: TreePath,
    victim_id: PageId,
    anchor_id: PageId,
    victim_bytes: Vec<u8>,
    anchor_bytes: Vec<u8>,
    bucket: Arc<FakeObjectStore>,
    binding: RootBinding,
}

impl Fixture {
    fn new(
        binding: &str,
        victim_id: PageId,
        anchor_id: PageId,
        victim_title: &str,
        anchor_title: &str,
    ) -> TestResult<Self> {
        let a = page("a.md")?;
        let b = page("b.md")?;
        let anchor = page("anchor.md")?;
        let victim_bytes = materialized_page(victim_id, victim_title);
        let anchor_bytes = materialized_page(anchor_id, anchor_title);
        let bucket = Arc::new(FakeObjectStore::default());
        bucket.seed(&a.value(), &victim_bytes);
        bucket.seed(&anchor.value(), &anchor_bytes);
        Ok(Self {
            a,
            b,
            anchor,
            victim_id,
            anchor_id,
            victim_bytes,
            anchor_bytes,
            bucket,
            binding: RootBinding::new(binding),
        })
    }

    fn rename_victim(&self) {
        let bytes = self
            .bucket
            .current_bytes(&self.a.value())
            .expect("original object");
        assert_eq!(bytes, self.victim_bytes);
        self.bucket.remove(&self.a.value());
        self.bucket.seed(&self.b.value(), &bytes);
    }

    fn assert_trusted(&self, topology: &dyn RootTopologyRepository) -> TestResult {
        assert_eq!(
            topology
                .topology(&RootName::PRIMARY)?
                .expect("observed binding")
                .status,
            BindingStatus::Trusted
        );
        Ok(())
    }

    fn assert_initial(&self, snapshot: &PageIndex, state: &State<'_>) -> TestResult<Checkpoints> {
        assert_published(snapshot, [&self.a, &self.anchor]);
        assert_eq!(state.live()?, self.expected_bindings(&self.a));
        assert!(state.retired()?.is_empty());
        assert!(state.limbo.current().is_empty());
        let urls = [self.victim_id, self.anchor_id]
            .into_iter()
            .map(|id| {
                let key = rooted_id(id);
                let url = snapshot.by_rooted_id()[&key].url_path.clone();
                (key, url)
            })
            .collect();
        assert_eq!(state.checkpoints.load(), urls);
        Ok(urls)
    }

    fn assert_manifest<const N: usize>(
        &self,
        store: &Hybrid,
        retirements: &dyn RetirementRepository,
        listed: [&TreePath; N],
    ) -> TestResult<ObjectManifest> {
        let manifest = store
            .latest_manifest()
            .expect("the bucket published a complete LIST");
        assert_eq!(manifest.binding, self.binding);
        assert_eq!(manifest.listed, paths(listed));
        assert_eq!(
            manifest.rows_at_start,
            IndexSet::from([
                binding(&self.a, self.victim_id),
                binding(&self.anchor, self.anchor_id)
            ])
        );
        assert_eq!(
            manifest.binding_epoch,
            retirements.binding_epoch(&RootName::PRIMARY)?
        );
        Ok(manifest)
    }

    fn assert_post_poll<const N: usize>(
        &self,
        world: &ObjectAbsenceWorld,
        initial: &Checkpoints,
        listed: [&TreePath; N],
    ) -> TestResult<ObjectManifest> {
        let manifest =
            self.assert_manifest(world.store()?, world.retirements().as_ref(), listed)?;
        let victim = world
            .id_map()
            .find(&rooted_path(&self.a))?
            .expect("old binding before rebuild");
        assert_eq!(victim.id, self.victim_id);
        assert!(victim.materialized);
        assert!(world.id_map().find(&rooted_path(&self.b))?.is_none());
        assert_eq!(
            world.checkpoints().load()[&rooted_id(self.victim_id)],
            initial[&rooted_id(self.victim_id)]
        );
        Ok(manifest)
    }

    fn observe_scan<const N: usize>(
        &self,
        store: &Hybrid,
        listed: [&TreePath; N],
        loss: Option<(&Path, Arc<dyn IdMapRepository>, &ObjectManifest)>,
    ) -> Arc<ObservedStore> {
        let expected_paths = paths(listed);
        let real = store.clone();
        let observed = ObservedStore::new(store.clone());
        let Some((mirror, id_map, manifest)) = loss else {
            return Arc::new(observed.with_after_scan(move |scan| {
                assert_scan(scan, &expected_paths);
                assert!(real.available()?);
                Ok(())
            }));
        };

        let expected_manifest = manifest.clone();
        let victim_file = mirror.join(self.b.value());
        let anchor_file = mirror.join(self.anchor.value());
        let victim_bytes = self.victim_bytes.clone();
        let victim_path = rooted_path(&self.b);
        Arc::new(
            observed
                .with_after_scan(move |scan| {
                    assert_scan(scan, &expected_paths);
                    assert_eq!(real.latest_manifest().as_ref(), Some(&expected_manifest));
                    assert_eq!(
                        fs::read(&victim_file).expect("read the enumerated victim from the mirror"),
                        victim_bytes
                    );
                    // Keep the completed scan intact while removing the bytes its next read needs.
                    fs::remove_file(&victim_file)
                        .expect("delete the enumerated victim from the mirror");
                    assert!(anchor_file.is_file());
                    assert!(real.available()?);
                    Ok(())
                })
                .with_after_read(move |path, read| {
                    if *path == victim_path.path {
                        assert_eq!(*read, StoreRead::NoBytes);
                        assert!(
                            id_map
                                .find(&victim_path)
                                .expect("read binding at the probe")
                                .is_none()
                        );
                    }
                    Ok(())
                }),
        )
    }

    fn assert_lost_mirror_bytes(
        &self,
        store: &Hybrid,
        mirror: &Path,
        manifest: &ObjectManifest,
        observed: &ObservedStore,
    ) -> TestResult {
        assert_eq!(observed.scan_count(), 1);
        assert_read(observed, &self.b, StoreRead::NoBytes);
        assert!(store.available()?);
        assert_eq!(store.latest_manifest().as_ref(), Some(manifest));
        assert!(!mirror.join(self.b.value()).exists());
        assert!(mirror.join(self.anchor.value()).is_file());
        self.assert_renamed_bucket_bytes();
        assert_eq!(
            store.read_classified(&self.anchor)?,
            StoreRead::Bytes(self.anchor_bytes.clone())
        );
        Ok(())
    }

    fn assert_retained_binding(
        &self,
        snapshot: &PageIndex,
        initial: &Checkpoints,
        state: &State<'_>,
    ) -> TestResult {
        assert_published(snapshot, [&self.anchor]);
        assert!(
            !snapshot
                .by_rooted_id()
                .contains_key(&rooted_id(self.victim_id))
        );
        assert!(!snapshot.by_path().contains_key(&rooted_path(&self.a)));
        assert!(!snapshot.by_path().contains_key(&rooted_path(&self.b)));
        let anchor = &snapshot.by_rooted_id()[&rooted_id(self.anchor_id)];
        assert!(anchor.materialized);
        assert_eq!(anchor.url_path, initial[&rooted_id(self.anchor_id)]);

        assert_eq!(
            (
                state.live()?,
                state.retired()?,
                state.checkpoints.load(),
                &*state.limbo.current()
            ),
            (
                self.expected_bindings(&self.a),
                HashSet::new(),
                initial.clone(),
                &IndexMap::from([(
                    RootName::PRIMARY,
                    IndexSet::from([binding(&self.a, self.victim_id)])
                )]),
            )
        );
        Ok(())
    }

    fn assert_readable_rename(
        &self,
        snapshot: &PageIndex,
        initial: &Checkpoints,
        state: &State<'_>,
    ) -> TestResult {
        assert_published(snapshot, [&self.b, &self.anchor]);
        let victim = &snapshot.by_rooted_id()[&rooted_id(self.victim_id)];
        assert_eq!(victim.path, self.b);
        assert_eq!(
            snapshot.by_rooted_id()[&rooted_id(self.anchor_id)].path,
            self.anchor
        );
        assert!(state.id_map.find(&rooted_path(&self.a))?.is_none());
        assert_eq!(state.live()?, self.expected_bindings(&self.b));
        assert!(state.retired()?.is_empty());
        assert_eq!(
            state.checkpoints.load(),
            IndexMap::from([
                (rooted_id(self.victim_id), victim.url_path.clone()),
                (
                    rooted_id(self.anchor_id),
                    initial[&rooted_id(self.anchor_id)].clone()
                ),
            ])
        );
        assert!(state.limbo.current().is_empty());
        self.assert_renamed_bucket_bytes();
        Ok(())
    }

    fn assert_deletion(
        &self,
        snapshot: &PageIndex,
        initial: &Checkpoints,
        state: &State<'_>,
    ) -> TestResult {
        assert_published(snapshot, [&self.anchor]);
        assert_eq!(
            snapshot.by_rooted_id()[&rooted_id(self.anchor_id)].path,
            self.anchor
        );
        assert!(!snapshot.by_path().contains_key(&rooted_path(&self.a)));
        assert!(!snapshot.by_path().contains_key(&rooted_path(&self.b)));
        assert!(state.id_map.find(&rooted_path(&self.a))?.is_none());
        assert!(state.id_map.find(&rooted_path(&self.b))?.is_none());
        assert_eq!(
            state.live()?,
            HashMap::from([(rooted_path(&self.anchor), (self.anchor_id, true))])
        );
        assert_eq!(
            state.retired()?,
            HashSet::from([(rooted_path(&self.a), self.victim_id)])
        );
        assert_eq!(
            state.checkpoints.load(),
            IndexMap::from([(
                rooted_id(self.anchor_id),
                initial[&rooted_id(self.anchor_id)].clone()
            )])
        );
        assert!(state.limbo.current().is_empty());
        Ok(())
    }

    fn expected_bindings(&self, victim: &TreePath) -> HashMap<RootedPath, (PageId, bool)> {
        HashMap::from([
            (rooted_path(victim), (self.victim_id, true)),
            (rooted_path(&self.anchor), (self.anchor_id, true)),
        ])
    }

    fn assert_renamed_bucket_bytes(&self) {
        assert_eq!(
            self.bucket.current_bytes(&self.b.value()).as_deref(),
            Some(self.victim_bytes.as_slice())
        );
    }
}

struct State<'a> {
    id_map: &'a dyn IdMapRepository,
    checkpoints: &'a dyn PageCheckpointRepository,
    limbo: &'a RootLimbo,
}

impl State<'_> {
    fn live(&self) -> TestResult<HashMap<RootedPath, (PageId, bool)>> {
        Ok(self
            .id_map
            .bindings()?
            .into_iter()
            .map(|row| (row.path, (row.id, row.materialized)))
            .collect())
    }

    fn retired(&self) -> TestResult<HashSet<(RootedPath, PageId)>> {
        Ok(self
            .id_map
            .retired_bindings()?
            .into_iter()
            .map(|row| (row.path, row.id))
            .collect())
    }
}

fn state(world: &ObjectAbsenceWorld) -> State<'_> {
    State {
        id_map: world.id_map().as_ref(),
        checkpoints: world.checkpoints().as_ref(),
        limbo: world.limbo(),
    }
}

fn paths<const N: usize>(listed: [&TreePath; N]) -> HashSet<TreePath> {
    listed.into_iter().cloned().collect()
}

fn rooted_path(path: &TreePath) -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path: path.clone(),
    }
}

fn rooted_id(id: PageId) -> RootedPageId {
    RootedPageId {
        root: RootName::PRIMARY,
        id,
    }
}

fn binding(path: &TreePath, id: PageId) -> BindingRef {
    BindingRef {
        path: path.clone(),
        id,
    }
}

fn assert_published<const N: usize>(snapshot: &PageIndex, expected: [&TreePath; N]) {
    let actual: HashSet<_> = snapshot
        .pages()
        .iter()
        .map(|page| RootedPath {
            root: page.root.clone(),
            path: page.path.clone(),
        })
        .collect();
    assert_eq!(actual, expected.into_iter().map(rooted_path).collect());
}

fn assert_scan(scan: &ScanResult, expected: &HashSet<TreePath>) {
    assert!(scan.complete);
    assert_eq!(
        scan.files
            .iter()
            .map(|file| file.path.clone())
            .collect::<HashSet<_>>(),
        *expected
    );
}

fn assert_read(observed: &ObservedStore, path: &TreePath, expected: StoreRead) {
    let reads: Vec<_> = observed
        .take_reads()
        .into_iter()
        .filter(|(read_path, _)| read_path == path)
        .collect();
    assert_eq!(reads, [(path.clone(), expected)]);
}

// Closing and reopening the hybrid exercises persisted ETags and a fresh LIST against the
// same file-backed app database, in addition to the real filesystem post-scan loss.
mod native {
    use super::*;

    use std::path::PathBuf;
    use std::time::Duration;

    use plainbase_domain::kt::SystemClock;
    use plainbase_domain::root::{
        BindingLatch, HistoryMode, ObservationEpoch, Root, RootAvailability, RootBackend,
        RootConvergence, RowsAtStart,
    };
    use plainbase_domain::service::{
        CitationFactory, FrontmatterPatcher, IndexBuilder, IndexBuilderPorts, IndexBuilderSource,
        PageIdentityService, PublicationListener, UrlAliasRegistry, UuidV7IdProvider,
    };
    use plainbase_fs::LocalContentStore;
    use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
    use plainbase_objectstore::{MirrorState, ObjectContentStoreOptions, ObjectIo};
    use plainbase_store::sqldelight::{
        AppDb, DatabaseFactory, SqlDelightIdMapRepository, SqlDelightPageCheckpointRepository,
        SqlDelightRetirementRepository, SqlDelightRootTopologyRepository,
        SqlDelightUrlAliasRepository,
    };
    use plainbase_testkit::allow_all_policies;
    use tempfile::TempDir;

    #[test]
    fn renamed_page_disappearing_after_a_complete_scan_retains_the_materialized_binding()
    -> TestResult {
        let (graph, fixture, initial, first) = prepare()?;
        fixture.rename_victim();
        let store = graph.reopen(first, &fixture)?;
        let manifest = fixture.assert_manifest(
            &store,
            graph.retirements.as_ref(),
            [&fixture.b, &fixture.anchor],
        )?;
        assert_eq!(graph.state().live()?, fixture.expected_bindings(&fixture.a));
        assert!(graph.id_map.find(&rooted_path(&fixture.b))?.is_none());
        assert!(store.available()?);

        let observed = fixture.observe_scan(
            &store,
            [&fixture.b, &fixture.anchor],
            Some((&graph.mirror, graph.id_map.clone(), &manifest)),
        );
        let snapshot = graph.builder(&store, Some(observed.clone()))?.rebuild()?;
        fixture.assert_lost_mirror_bytes(&store, &graph.mirror, &manifest, &observed)?;
        fixture.assert_retained_binding(&snapshot, &initial, &graph.state())?;
        drop(observed);
        graph.close(store)
    }

    #[test]
    fn readable_rename_preserves_the_materialized_page_without_retirement() -> TestResult {
        let (graph, fixture, initial, first) = prepare()?;
        fixture.rename_victim();
        let store = graph.reopen(first, &fixture)?;

        let observed = fixture.observe_scan(&store, [&fixture.b, &fixture.anchor], None);
        let snapshot = graph.builder(&store, Some(observed.clone()))?.rebuild()?;
        assert_eq!(observed.scan_count(), 1);
        assert_read(
            &observed,
            &fixture.b,
            StoreRead::Bytes(fixture.victim_bytes.clone()),
        );
        fixture.assert_readable_rename(&snapshot, &initial, &graph.state())?;
        drop(observed);
        graph.close(store)
    }

    #[test]
    fn genuine_deletion_retires_the_old_binding_while_the_anchor_remains() -> TestResult {
        let (graph, fixture, initial, first) = prepare()?;
        fixture.bucket.remove(&fixture.a.value());
        let store = graph.reopen(first, &fixture)?;
        assert_eq!(
            store
                .latest_manifest()
                .expect("hydration published a LIST")
                .listed,
            paths([&fixture.anchor]),
        );
        assert!(store.available()?);
        assert_scan(&store.scan()?, &paths([&fixture.anchor]));
        assert_eq!(
            store.read_classified(&fixture.anchor)?,
            StoreRead::Bytes(fixture.anchor_bytes.clone())
        );

        let snapshot = graph.builder(&store, None)?.rebuild()?;
        fixture.assert_deletion(&snapshot, &initial, &graph.state())?;
        graph.close(store)
    }

    fn prepare() -> TestResult<(NativeGraph, Fixture, Checkpoints, Hybrid)> {
        let fixture = Fixture::new(
            "https://native.example|handbook|",
            PageId::require("05050505-0505-7050-8050-000000000050")?,
            PageId::require("06060606-0606-7060-8060-000000000060")?,
            "Native victim",
            "Native anchor",
        )?;
        let graph = NativeGraph::new()?;
        let first = graph.open_hydrated(&fixture)?;
        let snapshot = graph.builder(&first, None)?.rebuild()?;
        fixture.assert_trusted(graph.topology.as_ref())?;
        let initial = fixture.assert_initial(&snapshot, &graph.state())?;
        Ok((graph, fixture, initial, first))
    }

    struct NativeGraph {
        db: Arc<AppDb>,
        id_map: Arc<SqlDelightIdMapRepository>,
        retirements: Arc<SqlDelightRetirementRepository>,
        topology: Arc<SqlDelightRootTopologyRepository>,
        bindings: Arc<BindingLatch>,
        aliases: Arc<UrlAliasRegistry>,
        checkpoints: Arc<SqlDelightPageCheckpointRepository>,
        limbo: Arc<RootLimbo>,
        mirror: PathBuf,
        data_dir: TempDir,
    }

    impl NativeGraph {
        fn new() -> TestResult<Self> {
            let data_dir = tempfile::Builder::new()
                .prefix("pb-native-object-read")
                .tempdir()?;
            let mirror = data_dir.path().join("mirror");
            fs::create_dir(&mirror)?;
            let db = Arc::new(DatabaseFactory::create_driver(
                &data_dir.path().join("plainbase.db"),
            )?);
            let topology = Arc::new(SqlDelightRootTopologyRepository::new(db.clone()));
            Ok(Self {
                id_map: Arc::new(SqlDelightIdMapRepository::new(db.clone())),
                retirements: Arc::new(SqlDelightRetirementRepository::new(db.clone())),
                topology: topology.clone(),
                bindings: Arc::new(BindingLatch::new(topology)),
                aliases: Arc::new(UrlAliasRegistry::new(Arc::new(
                    SqlDelightUrlAliasRepository::new(db.clone()),
                ))?),
                checkpoints: Arc::new(SqlDelightPageCheckpointRepository::new(db.clone())),
                limbo: Arc::new(RootLimbo::default()),
                db,
                mirror,
                data_dir,
            })
        }

        fn reopen(&self, old: Hybrid, fixture: &Fixture) -> TestResult<Hybrid> {
            old.close();
            drop(old);
            assert_eq!(fixture.bucket.close_count(), 1);
            self.open_hydrated(fixture)
        }

        fn open_hydrated(&self, fixture: &Fixture) -> TestResult<Hybrid> {
            let mut options = ObjectContentStoreOptions::new(
                self.mirror.clone(),
                fixture.binding.clone(),
                String::new(),
                Duration::from_secs(3600),
                Arc::new(|_| Ok(false)),
            );
            let id_map = self.id_map.clone();
            let retirements = self.retirements.clone();
            options.rows_at_start = Arc::new(move || {
                // Read the epoch first so a bind during the snapshot invalidates the LIST stamp.
                let binding_epoch = retirements.binding_epoch(&RootName::PRIMARY)?;
                let rows = id_map
                    .bindings()?
                    .into_iter()
                    .filter(|row| row.path.root == RootName::PRIMARY)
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
            let bucket: Arc<dyn ObjectStoreClient> = fixture.bucket.clone();
            let store = Arc::new(ObjectContentStore::new(
                bucket,
                Arc::new(ObjectIo::new()?),
                Arc::new(LocalContentStore::new(self.mirror.clone())?),
                Arc::new(MirrorState::new(self.data_dir.path().join("mirror-state"))),
                options,
            )?);
            if self
                .bindings
                .observe(&RootName::PRIMARY, &fixture.binding)?
                != BindingStatus::Trusted
            {
                store.rebind();
            }
            store.hydrate(false, || Ok(IndexSet::new()))?;
            Ok(store)
        }

        fn builder(
            &self,
            store: &Hybrid,
            observed: Option<Arc<ObservedStore>>,
        ) -> TestResult<IndexBuilder> {
            let source = IndexBuilderSource {
                root: Root::new(
                    RootName::PRIMARY,
                    RootBackend::Object {
                        bucket: "docs".into(),
                        prefix: String::new(),
                    },
                    true,
                    HistoryMode::Off,
                ),
                store: observed.map_or_else(
                    || -> Arc<dyn plainbase_domain::content::ContentStore> { store.clone() },
                    |probe| probe,
                ),
                history: Arc::new(NoOpHistoryProvider),
                manifests: Some(store.clone()),
            };
            let roots = HashSet::from([RootName::PRIMARY]);
            Ok(IndexBuilder::new(
                vec![source],
                &|name| if *name == RootName::PRIMARY { 0 } else { -1 },
                IndexBuilderPorts {
                    frontmatter_parser: Arc::new(FrontmatterReader),
                    renderer_factory: Arc::new(|view| Box::new(PulldownRenderer::new(view))),
                    identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                    patcher: Arc::new(FrontmatterPatcher::default()),
                    id_map: self.id_map.clone(),
                    alias_registry: self.aliases.clone(),
                    checkpoint: self.checkpoints.clone(),
                    citations: CitationFactory,
                    registered_roots: roots.clone(),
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
                    bindings: self.bindings.clone(),
                    policies: allow_all_policies(roots),
                },
            )?)
        }

        fn state(&self) -> State<'_> {
            State {
                id_map: self.id_map.as_ref(),
                checkpoints: self.checkpoints.as_ref(),
                limbo: &self.limbo,
            }
        }

        fn close(self, store: Hybrid) -> TestResult {
            store.close();
            drop(store);
            self.db.close()?;
            let _ = self.data_dir.close();
            Ok(())
        }
    }

    struct CheckpointPublication(Arc<dyn PageCheckpointRepository>);

    impl PublicationListener for CheckpointPublication {
        fn published(
            &self,
            snapshot: &Arc<PageIndex>,
            retired: &IndexSet<RootedPageId>,
        ) -> TestResult {
            Ok(self.0.replace_from(snapshot, retired)?)
        }
    }
}
