//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/IndexRuntimeFactory.kt`.

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::ContentPathPolicy;
use plainbase_domain::history::{HistoryProvider, HistoryProviders};
use plainbase_domain::page::{FrontmatterParser, PageIndex, PageIndexView};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::repository::{
    IdMapRepository, NoRetirements, NoTopology, PageCheckpointRepository, RetirementRepository,
    StoreError, UrlAliasRepository,
};
use plainbase_domain::root::{
    BindingLatch, ObjectManifestProvider, ObservationEpoch, RootAvailability, RootConvergence,
    RootLimbo, RootName, RootRegistry, RootStores, RootedPageId,
};
use plainbase_domain::service::{
    CitationFactory, FrontmatterPatcher, IdProvider, IndexBuilder, IndexBuilderError,
    IndexBuilderPorts, IndexBuilderSource, PageIdentityService, PageReindexListener,
    PublicationListener, SearchIndexer, UrlAliasRegistry, UuidV7IdProvider,
};
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::ObservedIndexRuntime;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};

/// The shared collaborators used to build either index profile.
pub struct IndexSupport {
    pub id_provider: Arc<dyn IdProvider>,
    pub identity: Arc<PageIdentityService>,
    pub frontmatter_parser: Arc<dyn FrontmatterParser>,
    pub patcher: Arc<FrontmatterPatcher>,
    pub id_map: Arc<dyn IdMapRepository>,
    pub alias_registry: Arc<UrlAliasRegistry>,
    pub checkpoint: Arc<dyn PageCheckpointRepository>,
    pub citations: CitationFactory,
}

impl fmt::Debug for IndexSupport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexSupport").finish_non_exhaustive()
    }
}

/// The stores, repositories and root configuration supplied to either profile by composition.
pub struct IndexRuntimeInputs {
    pub registry: Arc<RootRegistry>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    pub stores: RootStores,
    pub support: IndexSupport,
    pub retirements: Arc<dyn RetirementRepository>,
    pub search_indexer: Option<Arc<SearchIndexer>>,
}

impl fmt::Debug for IndexRuntimeInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexRuntimeInputs").finish_non_exhaustive()
    }
}

/// Live history, observation state and listeners supplied to the serving index.
pub struct ObservedIndexInputs {
    // Resolve this map fallibly before packaging it as a per-root registry for serving callers.
    pub histories: IndexMap<RootName, Arc<dyn HistoryProvider>>,
    pub availability: Arc<RootAvailability>,
    pub convergence: Arc<RootConvergence>,
    pub limbo: Arc<RootLimbo>,
    pub epochs: Arc<ObservationEpoch>,
    pub bindings: Arc<BindingLatch>,
    pub listeners: Vec<Arc<dyn PublicationListener>>,
    pub page_listeners: Vec<Arc<dyn PageReindexListener>>,
}

impl fmt::Debug for ObservedIndexInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObservedIndexInputs")
            .finish_non_exhaustive()
    }
}

/// Optional construction hook for inspecting sources, configured roots and their ranks before validation.
pub type SourceObserver<'a> =
    dyn FnMut(&[IndexBuilderSource], &IndexSet<RootName>, &dyn Fn(&RootName) -> i32) + 'a;

/// A configuration or wiring failure that prevents construction of an index profile.
#[derive(Debug)]
pub enum IndexRuntimeError {
    MissingStore(RootName),
    MissingHistory(RootName),
    Builder(IndexBuilderError),
}

impl fmt::Display for IndexRuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingStore(root) => write!(
                f,
                "no store for root '{root}': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first"
            ),
            Self::MissingHistory(root) => write!(
                f,
                "no history provider for root '{root}': a per-root lookup ran on an unregistered root"
            ),
            Self::Builder(error) => error.fmt(f),
        }
    }
}

impl Error for IndexRuntimeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Builder(error) => Some(error),
            Self::MissingStore(_) | Self::MissingHistory(_) => None,
        }
    }
}

/// The typed construction boundary for the observed server and offline reindex profiles.
#[derive(Debug)]
pub struct IndexRuntimeFactory;

impl IndexRuntimeFactory {
    /// Creates the frontmatter reader shared by index collaborators.
    pub fn frontmatter_parser() -> Arc<dyn FrontmatterParser> {
        Arc::new(FrontmatterReader)
    }

    /// Creates the UUIDv7 page ID provider shared by identity assignment and page creation.
    pub fn id_provider() -> Arc<dyn IdProvider> {
        Arc::new(UuidV7IdProvider)
    }

    /// Creates the identity service over the supplied page ID provider.
    pub fn identity(id_provider: Arc<dyn IdProvider>) -> Arc<PageIdentityService> {
        Arc::new(PageIdentityService::new(id_provider))
    }

    /// Creates the frontmatter patcher with the standard block size limit.
    pub fn patcher() -> Arc<FrontmatterPatcher> {
        Arc::new(FrontmatterPatcher::default())
    }

    /// Loads the alias registry from the supplied durable repository.
    pub fn alias_registry(
        repository: Arc<dyn UrlAliasRepository>,
    ) -> Result<Arc<UrlAliasRegistry>, StoreError> {
        UrlAliasRegistry::new(repository).map(Arc::new)
    }

    /// Creates the citation and content hash factory used by the index.
    pub fn citations() -> CitationFactory {
        CitationFactory
    }

    /// Builds the observed index with the live history, manifest and authority sources.
    pub fn observed(
        inputs: IndexRuntimeInputs,
        observed: ObservedIndexInputs,
        source_observer: Option<&mut SourceObserver<'_>>,
    ) -> Result<ObservedIndexRuntime, IndexRuntimeError> {
        let ObservedIndexInputs {
            histories,
            availability,
            convergence,
            limbo,
            epochs,
            bindings,
            listeners,
            page_listeners,
        } = observed;
        let ports = inputs.ports(
            Arc::clone(&availability),
            Arc::clone(&limbo),
            Arc::clone(&epochs),
            Arc::clone(&bindings),
            listeners,
            page_listeners,
        );
        let builder = Self::build(
            &inputs,
            |root| {
                histories
                    .get(root)
                    .cloned()
                    .ok_or_else(|| IndexRuntimeError::MissingHistory(root.clone()))
            },
            |root| inputs.stores.manifests_or_none(root).cloned(),
            ports,
            source_observer,
        )?;
        Ok(ObservedIndexRuntime {
            builder: Arc::new(builder),
            registry: inputs.registry,
            stores: inputs.stores,
            histories: HistoryProviders::new(histories),
            availability,
            convergence,
            limbo,
            epochs,
            bindings,
            identity: inputs.support.identity,
            id_provider: inputs.support.id_provider,
            alias_registry: inputs.support.alias_registry,
            policies: inputs.policies,
        })
    }

    /// Publishes durable checkpoints without live absence authority or incremental search sync.
    pub fn offline_reindex(
        inputs: IndexRuntimeInputs,
        source_observer: Option<&mut SourceObserver<'_>>,
    ) -> Result<IndexBuilder, IndexRuntimeError> {
        let history: Arc<dyn HistoryProvider> = Arc::new(NoOpHistoryProvider);
        // A fresh availability holder ignores serving marks. No epoch or binding latch can authorize a deletion,
        // but the real retirement repository still supplies durable freshness and applies the pass's decisions.
        let ports = inputs.ports(
            Arc::new(RootAvailability::new(Arc::new(SystemClock))),
            Arc::new(RootLimbo::default()),
            Arc::new(ObservationEpoch::new(
                Arc::new(NoRetirements),
                Arc::new(RootConvergence::new()),
            )),
            Arc::new(BindingLatch::new(Arc::new(NoTopology))),
            vec![Arc::new(CheckpointPublication(Arc::clone(
                &inputs.support.checkpoint,
            )))],
            Vec::new(),
        );
        Self::build(
            &inputs,
            |_| Ok(Arc::clone(&history)),
            |_| None,
            ports,
            source_observer,
        )
    }

    fn build(
        inputs: &IndexRuntimeInputs,
        history: impl Fn(&RootName) -> Result<Arc<dyn HistoryProvider>, IndexRuntimeError>,
        manifests: impl Fn(&RootName) -> Option<Arc<dyn ObjectManifestProvider>>,
        mut ports: IndexBuilderPorts,
        source_observer: Option<&mut SourceObserver<'_>>,
    ) -> Result<IndexBuilder, IndexRuntimeError> {
        // Both source order and rank come from the registry. The injected stores and history are keyed lookups.
        let sources = inputs
            .registry
            .roots()
            .iter()
            .map(|root| {
                let store = inputs
                    .stores
                    .find(&root.name)
                    .ok_or_else(|| IndexRuntimeError::MissingStore(root.name.clone()))?;
                Ok(IndexBuilderSource {
                    root: root.clone(),
                    store: Arc::clone(store),
                    history: history(&root.name)?,
                    manifests: manifests(&root.name),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Keep unreadable configured roots registered so their absence from a scan does not remove their state.
        let registered_roots: IndexSet<_> = sources
            .iter()
            .map(|source| source.root.name.clone())
            .collect();
        let rank = |root: &RootName| {
            inputs
                .registry
                .rank(root)
                .and_then(|rank| i32::try_from(rank).ok())
                .unwrap_or(-1)
        };
        if let Some(observe) = source_observer {
            observe(&sources, &registered_roots, &rank);
        }
        ports.registered_roots = registered_roots.into_iter().collect();
        IndexBuilder::new(sources, &rank, ports).map_err(IndexRuntimeError::Builder)
    }
}

impl IndexRuntimeInputs {
    fn ports(
        &self,
        availability: Arc<RootAvailability>,
        limbo: Arc<RootLimbo>,
        epochs: Arc<ObservationEpoch>,
        bindings: Arc<BindingLatch>,
        listeners: Vec<Arc<dyn PublicationListener>>,
        page_listeners: Vec<Arc<dyn PageReindexListener>>,
    ) -> IndexBuilderPorts {
        IndexBuilderPorts {
            frontmatter_parser: Arc::clone(&self.support.frontmatter_parser),
            // Bind each renderer to the current root's provisional view for link resolution.
            renderer_factory: Arc::new(renderer_for),
            identity: Arc::clone(&self.support.identity),
            patcher: Arc::clone(&self.support.patcher),
            id_map: Arc::clone(&self.support.id_map),
            alias_registry: Arc::clone(&self.support.alias_registry),
            checkpoint: Arc::clone(&self.support.checkpoint),
            citations: self.support.citations,
            registered_roots: Default::default(),
            listeners,
            page_listeners,
            search_indexer: self.search_indexer.clone(),
            availability,
            retirements: Arc::clone(&self.retirements),
            limbo,
            epochs,
            bindings,
            policies: self.policies.clone(),
        }
    }
}

fn renderer_for<'a>(view: &'a dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'a> {
    Box::new(PulldownRenderer::new(view))
}

struct CheckpointPublication(Arc<dyn PageCheckpointRepository>);

impl PublicationListener for CheckpointPublication {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        // A failed checkpoint write keeps its store error for the builder's publication failure handler.
        self.0.replace_from(snapshot, retired)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use plainbase_domain::content::{
        CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
        TreePath, WatchCallbacks, WatchHandle,
    };
    use plainbase_domain::history::{
        Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError,
    };
    use plainbase_domain::page::{IndexedPage, PageId};
    use plainbase_domain::principal::EditGrant;
    use plainbase_domain::repository::RootTopologyRepository;
    use plainbase_domain::root::{
        AbsenceProof, BindingEpoch, GitCheckpointAdvance, HistoryMode, ObjectManifest,
        ObservationId, Root, RootBackend, RootBinding, RootStoreEntry, RootTopology, RootedPath,
        UnavailableCause,
    };
    use plainbase_domain::search::{
        PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
        SearchResults,
    };
    use plainbase_domain::service::{RootStoreError, SectionSplitter};
    use plainbase_fs::{IgnoreRules, LocalContentStore};
    use plainbase_store::sqldelight::DatabaseFactory;
    use time::OffsetDateTime;

    use super::*;
    use crate::runtime::ContentRepositories;

    #[test]
    fn observed_and_offline_profiles_forward_real_sources_and_keep_authority_boundaries_distinct() {
        let tree = tempfile::tempdir().unwrap();
        let data = tree.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let down = RootName::require("down").unwrap();
        let primary = RootName::PRIMARY;
        let object = RootName::require("object").unwrap();
        let roots = [&down, &primary, &object];

        let down_store = seeded_store(
            tree.path(),
            &data,
            &down,
            "offline.md",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/runtime-profiles/offline.md"
            )),
        );
        let primary_store = seeded_store(
            tree.path(),
            &data,
            &primary,
            "primary.md",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/runtime-profiles/primary.md"
            )),
        );
        let object_store = seeded_store(
            tree.path(),
            &data,
            &object,
            "object.md",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/runtime-profiles/object.md"
            )),
        );
        let registry = Arc::new(
            RootRegistry::of(vec![
                Root::new(
                    down.clone(),
                    RootBackend::Local {
                        path: tree.path().join(down.value()),
                    },
                    true,
                    HistoryMode::Off,
                ),
                Root::new(
                    primary.clone(),
                    RootBackend::Local {
                        path: tree.path().join(primary.value()),
                    },
                    true,
                    HistoryMode::Native,
                ),
                Root::new(
                    object.clone(),
                    RootBackend::Object {
                        bucket: "bucket".into(),
                        prefix: "prefix".into(),
                    },
                    true,
                    HistoryMode::Off,
                ),
            ])
            .unwrap(),
        );
        let policies: IndexMap<_, _> = roots
            .iter()
            .map(|&root| (root.clone(), ContentPathPolicy::all()))
            .collect();
        let manifests = Arc::new(RecordingManifests {
            manifest: ObjectManifest {
                binding: RootBinding::new("test|bucket|prefix"),
                listed: HashSet::from([TreePath::require("docs/object.md").unwrap()]),
                rows_at_start: IndexSet::new(),
                binding_epoch: BindingEpoch::new(0),
            },
            reads: AtomicUsize::new(0),
        });
        let manifest_hook: Arc<dyn ObjectManifestProvider> = manifests.clone();
        // Both input maps deliberately differ from registry order, so building sources from either map
        // instead of the registry fails the source-order assertion.
        let stores = RootStores::new(IndexMap::from([
            (
                object.clone(),
                RootStoreEntry {
                    store: object_store.clone(),
                    manifests: Some(Arc::clone(&manifest_hook)),
                },
            ),
            (
                primary.clone(),
                RootStoreEntry {
                    store: primary_store.clone(),
                    manifests: None,
                },
            ),
            (
                down.clone(),
                RootStoreEntry {
                    store: down_store.clone(),
                    manifests: None,
                },
            ),
        ]));
        let down_history = Arc::new(RecordingHistory::new("down"));
        let primary_history = Arc::new(RecordingHistory::new("primary"));
        let object_history = Arc::new(RecordingHistory::new("object"));
        let expected_histories: [Arc<dyn HistoryProvider>; 3] = [
            down_history.clone(),
            primary_history.clone(),
            object_history.clone(),
        ];
        let histories = IndexMap::from([
            (object.clone(), Arc::clone(&expected_histories[2])),
            (primary.clone(), Arc::clone(&expected_histories[1])),
            (down.clone(), Arc::clone(&expected_histories[0])),
        ]);

        let db = Arc::new(DatabaseFactory::create_in_memory_driver().unwrap());
        let repos = ContentRepositories::new(Arc::clone(&db));
        let retirements = Arc::new(RecordingRetirements {
            delegate: Arc::clone(&repos.retirements),
            calls: Mutex::default(),
        });
        let checkpoint = Arc::new(CountingCheckpoint {
            delegate: Arc::clone(&repos.checkpoints),
            manifests: Arc::clone(&manifests),
            loads: AtomicUsize::new(0),
            writes: Mutex::default(),
        });
        let ids: Arc<dyn IdProvider> = Arc::new(TestIds(AtomicUsize::new(1)));
        let identity = IndexRuntimeFactory::identity(Arc::clone(&ids));
        let aliases = IndexRuntimeFactory::alias_registry(Arc::clone(&repos.aliases)).unwrap();
        let inputs = |search_indexer| IndexRuntimeInputs {
            registry: Arc::clone(&registry),
            policies: policies.clone(),
            stores: stores.clone(),
            support: IndexSupport {
                id_provider: Arc::clone(&ids),
                identity: Arc::clone(&identity),
                frontmatter_parser: IndexRuntimeFactory::frontmatter_parser(),
                patcher: IndexRuntimeFactory::patcher(),
                id_map: Arc::clone(&repos.id_map),
                alias_registry: Arc::clone(&aliases),
                checkpoint: checkpoint.clone(),
                citations: IndexRuntimeFactory::citations(),
            },
            retirements: retirements.clone(),
            search_indexer,
        };
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let convergence = Arc::new(RootConvergence::new());
        let epochs = Arc::new(ObservationEpoch::new(
            retirements.clone(),
            Arc::clone(&convergence),
        ));
        let limbo = Arc::new(RootLimbo::default());
        let startup_limbo = limbo.current();
        let topology = Arc::new(RecordingTopology {
            delegate: Arc::clone(&repos.topology),
            reads: Mutex::default(),
        });
        let bindings = Arc::new(BindingLatch::new(topology.clone()));
        let page_signals = Arc::new(RecordingPageListener::default());
        availability.mark_unavailable(&down, UnavailableCause::Vanished);
        epochs.observing(&primary).unwrap();
        retirements.take_calls();

        let mut observed_source_hook_called = false;
        let observed = IndexRuntimeFactory::observed(
            inputs(None),
            ObservedIndexInputs {
                histories,
                availability: Arc::clone(&availability),
                convergence,
                limbo: Arc::clone(&limbo),
                epochs: Arc::clone(&epochs),
                bindings,
                listeners: Vec::new(),
                page_listeners: vec![page_signals.clone()],
            },
            Some(&mut |sources, configured, rank| {
                observed_source_hook_called = true;
                assert_sources(sources, configured, rank, &stores, roots);
                for (source, history) in sources.iter().zip(&expected_histories) {
                    assert!(Arc::ptr_eq(&source.history, history));
                }
                assert!(sources[0].manifests.is_none());
                assert!(sources[1].manifests.is_none());
                assert!(Arc::ptr_eq(
                    sources[2].manifests.as_ref().unwrap(),
                    &manifest_hook
                ));
            }),
        )
        .unwrap();
        assert!(observed_source_hook_called);
        assert!(Arc::ptr_eq(&observed.identity, &identity));
        assert!(Arc::ptr_eq(&observed.id_provider, &ids));
        assert!(Arc::ptr_eq(&observed.alias_registry, &aliases));
        assert!(Arc::ptr_eq(&limbo.current(), &startup_limbo));

        let stores_tapped = [&down_store, &primary_store, &object_store];
        let histories_tapped = [&down_history, &primary_history, &object_history];
        let assert_idle = || {
            assert!(stores_tapped.iter().all(|store| store.total_calls() == 0));
            assert!(
                histories_tapped
                    .iter()
                    .all(|history| history.total_calls() == 0)
            );
            assert_eq!(manifests.reads.load(Relaxed), 0);
            assert_eq!(checkpoint.loads.load(Relaxed), 0);
            assert!(checkpoint.writes.lock().unwrap().is_empty());
            assert!(retirements.calls.lock().unwrap().is_empty());
            assert!(topology.reads.lock().unwrap().is_empty());
        };
        assert_idle();

        let observed_snapshot = observed.builder.rebuild().unwrap();
        assert_eq!(
            observed_snapshot
                .sections()
                .iter()
                .map(|section| &section.root)
                .collect::<Vec<_>>(),
            [&primary, &object]
        );
        assert_eq!(page_roots(&observed_snapshot), [&primary, &object]);
        assert_eq!(
            observed_snapshot
                .pages()
                .iter()
                .map(|page| page.commit.as_deref())
                .collect::<Vec<_>>(),
            [
                Some(primary_history.commit.sha.as_str()),
                Some(object_history.commit.sha.as_str()),
            ]
        );
        assert_eq!(
            observed_snapshot
                .by_rooted_id()
                .keys()
                .cloned()
                .collect::<IndexSet<_>>(),
            IndexSet::from([
                RootedPageId {
                    root: primary.clone(),
                    id: observed_snapshot.pages()[0].id
                },
                RootedPageId {
                    root: object.clone(),
                    id: observed_snapshot.pages()[1].id
                },
            ])
        );
        assert_eq!(
            repos
                .id_map
                .bindings()
                .unwrap()
                .into_iter()
                .map(|binding| binding.path.root)
                .collect::<HashSet<_>>(),
            HashSet::from([primary.clone(), object.clone()])
        );
        assert_eq!(
            stores_tapped.map(|store| store.scans.load(Relaxed)),
            [0, 1, 1]
        );
        assert_eq!(
            histories_tapped.map(|history| history.last_commits.load(Relaxed)),
            [0, 1, 1]
        );
        assert_eq!(manifests.reads.load(Relaxed), 1);
        // The live latch consults the durable binding once for the manifest and once for displacement protection.
        assert_eq!(
            std::mem::take(&mut *topology.reads.lock().unwrap()),
            [object.clone(), object.clone()]
        );
        assert!(!Arc::ptr_eq(&limbo.current(), &startup_limbo));
        assert!(checkpoint.writes.lock().unwrap().is_empty());
        assert!(epochs.is_open(&primary).unwrap());
        let observed_calls = retirements.take_calls();
        assert_eq!(binding_reads(&observed_calls), [&down, &primary]);
        assert_eq!(
            observation_reads(&observed_calls)
                .into_iter()
                .filter(|root| **root != primary)
                .collect::<Vec<_>>(),
            [&down, &object]
        );
        assert_eq!(applications(&observed_calls), [(0, 0)]);
        assert!(observed_calls.contains(&RetirementCall::Revoke(primary.clone())));

        let observation_baseline = repos.retirements.observations().unwrap();
        let epochs_before = roots.map(|root| repos.retirements.binding_epoch(root).unwrap());
        let topology_before = roots.map(|root| repos.topology.topology(root).unwrap());
        for store in stores_tapped {
            store.reset();
        }
        for history in histories_tapped {
            history.reset();
        }
        manifests.reads.store(0, Relaxed);
        checkpoint.loads.store(0, Relaxed);

        let search = Arc::new(RecordingSearch::default());
        let retired_ids = Arc::clone(&repos.id_map);
        let is_retired = Arc::clone(&repos.id_map);
        let indexer = Arc::new(SearchIndexer::new(
            search.clone(),
            SectionSplitter,
            move || retired_ids.retired_unbound_ids(),
            move |id| is_retired.is_retired_unbound(id),
            policies.clone(),
        ));
        let mut offline_manifest_sources = None;
        let offline = IndexRuntimeFactory::offline_reindex(
            inputs(Some(indexer)),
            Some(&mut |sources, configured, rank| {
                assert_sources(sources, configured, rank, &stores, roots);
                offline_manifest_sources = Some(
                    sources
                        .iter()
                        .filter(|source| source.manifests.is_some())
                        .count(),
                );
                let object_path = TreePath::require("docs/object.md").unwrap();
                for source in sources {
                    assert!(!source.history.enabled());
                    assert!(
                        source
                            .history
                            .last_commits(std::slice::from_ref(&object_path))
                            .unwrap()
                            .is_empty()
                    );
                    assert_eq!(source.history.current_head(), None);
                }
            }),
        )
        .unwrap();
        assert_idle();
        assert_eq!(search.indexed.load(Relaxed), 0);
        assert_eq!(search.rebuilds.load(Relaxed), 0);
        let offline_snapshot = offline.rebuild().unwrap();
        assert_eq!(page_roots(&offline_snapshot), roots);
        assert!(
            offline_snapshot
                .pages()
                .iter()
                .all(|page| page.commit.is_none())
        );
        assert_eq!(checkpoint.loads.load(Relaxed), 2);
        let checkpoint_rows: IndexMap<_, _> = offline_snapshot
            .pages()
            .iter()
            .map(|page| (page.rooted(), page.url_path.clone()))
            .collect();
        assert_eq!(repos.checkpoints.load(), checkpoint_rows);
        assert_eq!(
            stores_tapped.map(|store| store.scans.load(Relaxed)),
            [1, 1, 1]
        );
        assert!(
            histories_tapped
                .iter()
                .all(|history| history.total_calls() == 0)
        );
        // Check both seams together so a bad source cannot prevent the checkpoint boundary from being exercised.
        assert_eq!(
            (
                offline_manifest_sources,
                checkpoint.writes.lock().unwrap().as_slice(),
                manifests.reads.load(Relaxed)
            ),
            (Some(0), &[CheckpointWrite { manifest_reads: 0 }][..], 0),
            "offline manifest sources, manifest reads at durable checkpoint replacement, total manifest reads"
        );
        let offline_calls = retirements.take_calls();
        assert_eq!(observation_reads(&offline_calls), roots);
        assert_eq!(binding_reads(&offline_calls), [&down, &primary]);
        assert_eq!(applications(&offline_calls), [(0, 0)]);
        assert!(
            !offline_calls
                .iter()
                .any(|call| matches!(call, RetirementCall::Revoke(_) | RetirementCall::GitHead))
        );
        assert_eq!(
            repos.retirements.observations().unwrap(),
            observation_baseline
        );
        assert_eq!(
            roots.map(|root| repos.topology.topology(root).unwrap()),
            topology_before
        );
        assert!(topology.reads.lock().unwrap().is_empty());
        assert_eq!(
            roots.map(|root| repos.retirements.binding_epoch(root).unwrap()),
            epochs_before.map(|epoch| BindingEpoch::new(epoch.value() + 1))
        );

        assert_eq!(offline.rebuild_search_index().unwrap(), 3);
        assert_eq!(search.indexed.load(Relaxed), 0);
        assert_eq!(search.rebuilds.load(Relaxed), 1);
        let page = &observed_snapshot.pages()[0];
        observed
            .builder
            .reindex(&RootedPath {
                root: primary.clone(),
                path: page.path.clone(),
            })
            .unwrap();
        assert_eq!(*page_signals.0.lock().unwrap(), [(primary, page.id)]);

        drop(offline);
        drop(observed);
        db.close().unwrap();
    }

    fn assert_sources(
        sources: &[IndexBuilderSource],
        configured: &IndexSet<RootName>,
        rank: &dyn Fn(&RootName) -> i32,
        stores: &RootStores,
        roots: [&RootName; 3],
    ) {
        assert_eq!(
            sources
                .iter()
                .map(|source| &source.root.name)
                .collect::<Vec<_>>(),
            roots
        );
        assert_eq!(configured.iter().collect::<Vec<_>>(), roots);
        assert_eq!(roots.map(rank), [0, 1, 2]);
        for source in sources {
            assert!(Arc::ptr_eq(
                &source.store,
                stores.find(&source.root.name).unwrap()
            ));
        }
    }

    fn page_roots(snapshot: &PageIndex) -> Vec<&RootName> {
        snapshot.pages().iter().map(|page| &page.root).collect()
    }

    fn seeded_store(
        base: &Path,
        data: &Path,
        root: &RootName,
        name: &str,
        content: &str,
    ) -> Arc<CountingStore> {
        let path = base.join(root.value());
        std::fs::create_dir_all(path.join("docs")).unwrap();
        std::fs::write(path.join("docs").join(name), content).unwrap();
        let store = LocalContentStore::with_options(
            path,
            IgnoreRules::default(),
            &[data.to_owned()],
            ContentPathPolicy::all(),
        )
        .unwrap()
        .with_root_name(root.clone());
        Arc::new(CountingStore {
            delegate: store,
            scans: AtomicUsize::new(0),
            other_reads: AtomicUsize::new(0),
        })
    }

    struct TestIds(AtomicUsize);

    impl IdProvider for TestIds {
        fn next(&self) -> PageId {
            let number = self.0.fetch_add(1, Relaxed);
            PageId::require(&format!("01900000-0000-7000-8000-{number:012}")).unwrap()
        }
    }

    struct CountingStore {
        delegate: LocalContentStore,
        scans: AtomicUsize,
        other_reads: AtomicUsize,
    }

    impl CountingStore {
        fn total_calls(&self) -> usize {
            self.scans.load(Relaxed) + self.other_reads.load(Relaxed)
        }

        fn reset(&self) {
            self.scans.store(0, Relaxed);
            self.other_reads.store(0, Relaxed);
        }
    }

    impl ContentStore for CountingStore {
        fn available(&self) -> Result<bool, RootStoreError> {
            self.other_reads.fetch_add(1, Relaxed);
            self.delegate.available()
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            self.scans.fetch_add(1, Relaxed);
            self.delegate.scan()
        }

        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            self.other_reads.fetch_add(1, Relaxed);
            self.delegate.read(path)
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.other_reads.fetch_add(1, Relaxed);
            self.delegate.read_classified(path)
        }

        fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
            self.delegate.list(dir)
        }

        fn stat(&self, path: &TreePath) -> Option<ContentStat> {
            self.delegate.stat(path)
        }

        fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
            self.delegate.write(path, bytes)
        }

        fn compare_and_swap_write(
            &self,
            path: &TreePath,
            base_hash: &str,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            self.delegate
                .compare_and_swap_write(path, base_hash, bytes, hasher)
        }

        fn create_exclusive(
            &self,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.delegate.create_exclusive(path, bytes, hasher)
        }

        fn write_asset_exclusive(
            &self,
            grant: &EditGrant,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.delegate
                .write_asset_exclusive(grant, path, bytes, hasher)
        }

        fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            self.delegate.watch(callbacks)
        }
    }

    struct RecordingManifests {
        manifest: ObjectManifest,
        reads: AtomicUsize,
    }

    impl ObjectManifestProvider for RecordingManifests {
        fn latest_manifest(&self) -> Option<ObjectManifest> {
            self.reads.fetch_add(1, Relaxed);
            Some(self.manifest.clone())
        }
    }

    struct RecordingHistory {
        commit: Commit,
        heads: AtomicUsize,
        last_commits: AtomicUsize,
    }

    impl RecordingHistory {
        fn new(label: &str) -> Self {
            let identity = CommitIdentity {
                name: "runtime-test".into(),
                email: "runtime@test".into(),
            };
            let first = label.chars().next().unwrap();
            Self {
                commit: Commit {
                    sha: format!("{label}{}", first.to_string().repeat(40 - label.len())),
                    author: identity.clone(),
                    committer: identity,
                    author_time: OffsetDateTime::UNIX_EPOCH,
                    committer_time: OffsetDateTime::UNIX_EPOCH,
                    message: "runtime-test".into(),
                },
                heads: AtomicUsize::new(0),
                last_commits: AtomicUsize::new(0),
            }
        }

        fn total_calls(&self) -> usize {
            self.heads.load(Relaxed) + self.last_commits.load(Relaxed)
        }

        fn reset(&self) {
            self.heads.store(0, Relaxed);
            self.last_commits.store(0, Relaxed);
        }
    }

    impl HistoryProvider for RecordingHistory {
        fn enabled(&self) -> bool {
            true
        }

        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            panic!("rebuild must never commit");
        }

        fn commit_changes(
            &self,
            _: &[HistoryChange],
            _: &str,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            panic!("rebuild must never commit changes");
        }

        fn last_commits(
            &self,
            paths: &[TreePath],
        ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            self.last_commits.fetch_add(1, Relaxed);
            Ok(paths
                .iter()
                .map(|path| (path.clone(), self.commit.clone()))
                .collect())
        }

        fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            Ok(Vec::new())
        }

        fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
            Ok(FileDiff {
                from: from.into(),
                to: to.into(),
                path: path.clone(),
                unified_diff: String::new(),
            })
        }

        fn prepare(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn current_head(&self) -> Option<String> {
            self.heads.fetch_add(1, Relaxed);
            None
        }

        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            false
        }

        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            None
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct CheckpointWrite {
        manifest_reads: usize,
    }

    struct CountingCheckpoint {
        delegate: Arc<dyn PageCheckpointRepository>,
        manifests: Arc<RecordingManifests>,
        loads: AtomicUsize,
        writes: Mutex<Vec<CheckpointWrite>>,
    }

    impl PageCheckpointRepository for CountingCheckpoint {
        fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
            self.loads.fetch_add(1, Relaxed);
            self.delegate.load()
        }

        fn replace(
            &self,
            rows: &IndexMap<RootedPageId, Option<TreePath>>,
        ) -> Result<(), StoreError> {
            self.delegate.replace(rows)?;
            self.writes.lock().unwrap().push(CheckpointWrite {
                manifest_reads: self.manifests.reads.load(Relaxed),
            });
            Ok(())
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum RetirementCall {
        Observation(RootName),
        BindingEpoch(RootName),
        Revoke(RootName),
        GitHead,
        Apply { proofs: usize, advances: usize },
    }

    struct RecordingRetirements {
        delegate: Arc<dyn RetirementRepository>,
        calls: Mutex<Vec<RetirementCall>>,
    }

    impl RecordingRetirements {
        fn record(&self, call: RetirementCall) {
            self.calls.lock().unwrap().push(call);
        }

        fn take_calls(&self) -> Vec<RetirementCall> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    impl RetirementRepository for RecordingRetirements {
        fn apply_proofs(
            &self,
            proofs: &[AbsenceProof],
            witnessed: &HashSet<RootedPageId>,
            unavailable_now: &dyn Fn() -> HashSet<RootName>,
            advances: &[GitCheckpointAdvance],
        ) -> Result<IndexSet<RootedPageId>, StoreError> {
            self.record(RetirementCall::Apply {
                proofs: proofs.len(),
                advances: advances.len(),
            });
            self.delegate
                .apply_proofs(proofs, witnessed, unavailable_now, advances)
        }

        fn git_head(&self, root: &RootName) -> Result<Option<String>, StoreError> {
            self.record(RetirementCall::GitHead);
            self.delegate.git_head(root)
        }

        fn observation(&self, root: &RootName) -> Result<ObservationId, StoreError> {
            self.record(RetirementCall::Observation(root.clone()));
            self.delegate.observation(root)
        }

        fn binding_epoch(&self, root: &RootName) -> Result<BindingEpoch, StoreError> {
            self.record(RetirementCall::BindingEpoch(root.clone()));
            self.delegate.binding_epoch(root)
        }

        fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError> {
            self.delegate.observations()
        }

        fn revoke(&self, root: &RootName) -> Result<ObservationId, StoreError> {
            self.record(RetirementCall::Revoke(root.clone()));
            self.delegate.revoke(root)
        }
    }

    fn observation_reads(calls: &[RetirementCall]) -> Vec<&RootName> {
        calls
            .iter()
            .filter_map(|call| match call {
                RetirementCall::Observation(root) => Some(root),
                _ => None,
            })
            .collect()
    }

    fn binding_reads(calls: &[RetirementCall]) -> Vec<&RootName> {
        calls
            .iter()
            .filter_map(|call| match call {
                RetirementCall::BindingEpoch(root) => Some(root),
                _ => None,
            })
            .collect()
    }

    fn applications(calls: &[RetirementCall]) -> Vec<(usize, usize)> {
        calls
            .iter()
            .filter_map(|call| match call {
                RetirementCall::Apply { proofs, advances } => Some((*proofs, *advances)),
                _ => None,
            })
            .collect()
    }

    struct RecordingTopology {
        delegate: Arc<dyn RootTopologyRepository>,
        reads: Mutex<Vec<RootName>>,
    }

    impl RootTopologyRepository for RecordingTopology {
        fn topology(&self, root: &RootName) -> Result<Option<RootTopology>, StoreError> {
            self.reads.lock().unwrap().push(root.clone());
            self.delegate.topology(root)
        }

        fn observe_binding(
            &self,
            root: &RootName,
            binding: &RootBinding,
        ) -> Result<RootTopology, StoreError> {
            self.delegate.observe_binding(root, binding)
        }

        fn trust(&self, root: &RootName) -> Result<(), StoreError> {
            self.delegate.trust(root)
        }
    }

    #[derive(Default)]
    struct RecordingSearch {
        indexed: AtomicUsize,
        rebuilds: AtomicUsize,
    }

    impl SearchProvider for RecordingSearch {
        fn index(&self, _: &[PageDocuments]) -> Result<(), StoreError> {
            self.indexed.fetch_add(1, Relaxed);
            Ok(())
        }

        fn delete(&self, _: &[RootedPageId]) -> Result<(), StoreError> {
            Ok(())
        }

        fn search(&self, _: &SearchQuery) -> Result<SearchResults, StoreError> {
            Ok(SearchResults {
                total: 0,
                hits: Vec::new(),
            })
        }

        fn rebuild(
            &self,
            pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
            _: Option<IndexSet<RootedPageId>>,
        ) -> Result<(), RebuildError> {
            self.rebuilds.fetch_add(1, Relaxed);
            for page in pages {
                page.map_err(RebuildError::Producer)?;
            }
            Ok(())
        }

        fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
            Ok(IndexMap::new())
        }
    }

    #[derive(Default)]
    struct RecordingPageListener(Mutex<Vec<(RootName, PageId)>>);

    impl PageReindexListener for RecordingPageListener {
        fn reindexed(&self, root: &RootName, page: &Arc<IndexedPage>) {
            self.0.lock().unwrap().push((root.clone(), page.id));
        }
    }
}
