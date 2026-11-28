//! Port of `frameworks/koin/IndexModuleWiringTest.kt`.
//!
//! Verifies index-only resolution and the serving projection's shared runtime provenance.

#[path = "support/ids.rs"]
mod ids;

use std::cell::Cell;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use axum::extract::{FromRequestParts, State};
use axum::http::Request;
use indexmap::IndexMap;
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{
    IndexRuntimeFactory, IndexRuntimeInputs, IndexSupport, ObservedIndexInputs, RootBootInputs,
    ServerOpeners, prepare_root_boot_inputs,
};
use plainbase_cli::{
    DiscussionFacades, DiscussionListeners, HistoryModule, RepositoryModule, RestModuleInputs,
    ServingDependencies, ServingGraph, checkpoint_module, content_module, create_repository_module,
    create_rest_module, discussion_module, history_module, index_module, index_support,
    proxy_csrf_for_serving, repository_module, search_module, security_module, serving_absence,
};
use plainbase_config::{ConfigLoader, ConfigValuePolicy, PlainbaseConfig};
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{Agent, PageRef, SelectionRequest};
use plainbase_domain::page::{IndexedPage, PageId, PageIndex, ProposalId};
use plainbase_domain::principal::{Principal, grant_for_tests};
use plainbase_domain::repository::{ProposalOperation, ProposalRow, ProposalStatus};
use plainbase_domain::root::{RootName, RootedPageId, RootedPath};
use plainbase_domain::service::{
    ContentWriteMonitor, DiscussionAnchorRequest, IdProvider, IndexBuilder, PageReindexListener,
    PublicationListener, Quote, SearchIndexer, WriteIntent,
};
use plainbase_guard::ObservedIndexRuntime;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{HttpAdmission, RouteState, Services};
use plainbase_lifecycle::ServerResources;
use plainbase_store::sqldelight::{AppDb, DatabaseFactory};
use plainbase_testkit::write_page;
use time::OffsetDateTime;

const REINDEX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_module_wiring/reindex.md"
));
const RUNTIME: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_module_wiring/runtime.md"
));
const GHOST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_module_wiring/ghost.md"
));

#[derive(Debug, Default)]
struct Reindexed(Mutex<Vec<(RootName, PageId)>>);

impl PageReindexListener for Reindexed {
    fn reindexed(&self, root: &RootName, page: &Arc<IndexedPage>) {
        self.0.lock().unwrap().push((root.clone(), page.id));
    }
}

#[test]
fn index_module_passes_page_reindex_listeners() {
    with_content_and_state(|root, config, owner| {
        write_page(root, "docs/reindex.md", REINDEX).unwrap();
        let repositories = memory_repositories(config, owner);
        let content = repositories.content_repositories();
        let openers = ServerOpeners::new();
        let boot = prepare(config, &openers);
        let observed = Arc::new(Reindexed::default());
        let (index, _) = build_index(
            config,
            owner,
            &repositories,
            (&openers, boot),
            index_support(content).unwrap(),
            None,
            (vec![], vec![observed.clone()]),
        );
        let snapshot = index.builder.rebuild().unwrap();
        let expected = only_page(&snapshot, "docs/reindex.md");
        index
            .builder
            .reindex(&RootedPath {
                root: RootName::PRIMARY,
                path: expected.path.clone(),
            })
            .unwrap();

        assert_eq!(
            *observed.0.lock().unwrap(),
            [(RootName::PRIMARY, expected.id)]
        );
    });
}

#[test]
fn the_production_module_set_resolves_index_builder_index_module_is_installed() {
    with_content_and_state(|_, config, owner| {
        let repositories = memory_repositories(config, owner);
        let openers = ServerOpeners::new();
        let (index, _) = build_index(
            config,
            owner,
            &repositories,
            (&openers, prepare(config, &openers)),
            index_support(repositories.content_repositories()).unwrap(),
            None,
            (vec![], vec![]),
        );
        // Successful typed construction resolves the builder before the serving modules exist.
        let _: &IndexBuilder = &index.builder;
    });
}

#[test]
fn the_serving_projection_keeps_the_observed_graph_shared_and_defers_request_time_root_status() {
    with_content_and_state(|root, config, owner| {
        write_page(root, "docs/runtime.md", RUNTIME).unwrap();
        let repositories = repository_module(config, owner).unwrap();
        let content = repositories.content_repositories();
        let credentials = security_module(Arc::clone(&repositories.api_tokens));
        let openers = ServerOpeners::new();
        let boot = prepare(config, &openers);
        let search = search_module(
            config,
            owner,
            Arc::clone(&content.id_map),
            boot.policies.clone(),
        )
        .unwrap();
        let mut support = index_support(content).unwrap();
        let deterministic_ids: Arc<dyn IdProvider> = Arc::new(ids::TestIdProvider::default());
        support.id_provider = Arc::clone(&deterministic_ids);
        support.identity = IndexRuntimeFactory::identity(Arc::clone(&deterministic_ids));
        let frontmatter_parser = Arc::clone(&support.frontmatter_parser);
        let citations = support.citations;
        let discussion_listeners = DiscussionListeners::default();
        let (index, history) = build_index(
            config,
            owner,
            &repositories,
            (&openers, boot),
            support,
            Some(Arc::clone(&search.indexer)),
            (
                vec![discussion_listeners.publication_listener()],
                vec![discussion_listeners.page_reindex_listener()],
            ),
        );
        let monitor = Arc::new(ContentWriteMonitor::default());
        let dependencies = ServingDependencies::new(
            config,
            &repositories,
            &index.registry,
            &index.policies,
            &index.id_provider,
        );
        let discussion = discussion_module(
            config,
            Arc::clone(&index.registry),
            Arc::clone(&index.availability),
            Arc::clone(&history.providers),
            Arc::clone(&monitor),
            dependencies,
            owner,
        )
        .unwrap();
        discussion.run_boot().unwrap();
        let snapshot = index.builder.rebuild().unwrap();
        let seeded = only_page(&snapshot, "docs/runtime.md");
        assert_eq!(
            seeded.rooted(),
            RootedPageId {
                root: RootName::PRIMARY,
                id: PageId::require("01900000-0000-7000-8000-000000000001").unwrap(),
            }
        );
        let absence = serving_absence(&repositories, &index);
        let facades = discussion.facades(&index, Arc::clone(&absence));
        let planted = PageRef {
            page_id: seeded.id,
            path: TreePath::require("planted/marker-path.md").unwrap(),
        };
        let source = facades.guarded.page_source_for_tests().unwrap();
        assert_eq!(
            source.read(&seeded.root, &planted).unwrap(),
            ContentRead::Bytes(RUNTIME.as_bytes().to_vec())
        );
        let quote = Quote {
            content_hash: citations.content_hash(RUNTIME.as_bytes()),
            selection: SelectionRequest::Agent(Agent {
                selected_text: "serving graph".to_owned(),
            }),
        };
        assert_waits_for_monitor(&monitor, || {
            facades
                .domain
                .start(
                    &Principal::Anonymous,
                    seeded.id,
                    Some(&seeded.root),
                    &DiscussionAnchorRequest::Quote(quote),
                    "Runtime wiring",
                )
                .unwrap()
        });

        let builder = Arc::clone(&index.builder);
        let registry = Arc::clone(&index.registry);
        let availability = Arc::clone(&index.availability);
        let convergence = Arc::clone(&index.convergence);
        let limbo = Arc::clone(&index.limbo);
        let epochs = Arc::clone(&index.epochs);
        let bindings = Arc::clone(&index.bindings);
        let identity = Arc::clone(&index.identity);
        let aliases = Arc::clone(&index.alias_registry);
        let store = Arc::clone(index.stores.get(&RootName::PRIMARY).unwrap());
        let graph = ServingGraph::from(RestModuleInputs {
            config,
            repositories: &repositories,
            credentials: &credentials,
            index,
            search: &search,
            frontmatter_parser,
            citations,
            write_history: history.write_hook,
            absence: Arc::clone(&absence),
            discussion: &discussion,
            proxy_csrf: proxy_csrf_for_serving(&repositories).unwrap(),
        });
        assert!(Arc::ptr_eq(
            &facades.guarded,
            &graph.discussion_facades().guarded
        ));
        let collected = Cell::new(0);
        let mut collected_services = None;
        let parts = create_rest_module(
            graph,
            EmbeddedFrontend::embedded(),
            |build| build(),
            |serving, _| {
                collected.set(collected.get() + 1);
                collected_services = Some((
                    Arc::clone(&serving.page_service),
                    Arc::clone(&serving.search_service),
                    Arc::clone(&serving.write_pipeline),
                    Arc::clone(&serving.proposal_service),
                ));
                assert!(Arc::ptr_eq(&serving.index.builder, &builder));
                assert!(Arc::ptr_eq(&serving.index.registry, &registry));
                assert!(Arc::ptr_eq(&serving.index.availability, &availability));
                assert!(Arc::ptr_eq(&serving.index.convergence, &convergence));
                assert!(Arc::ptr_eq(&serving.index.limbo, &limbo));
                assert!(Arc::ptr_eq(&serving.index.epochs, &epochs));
                assert!(Arc::ptr_eq(&serving.index.bindings, &bindings));
                assert!(Arc::ptr_eq(&serving.index.identity, &identity));
                assert!(Arc::ptr_eq(&serving.index.alias_registry, &aliases));
                assert!(Arc::ptr_eq(&serving.index.id_provider, &deterministic_ids));
                assert!(Arc::ptr_eq(&serving.absence, &absence));
                assert!(Arc::ptr_eq(
                    serving.index.stores.get(&seeded.root).unwrap(),
                    &store
                ));
                assert!(Arc::ptr_eq(
                    serving.index.histories.get(&seeded.root).unwrap(),
                    history.providers.get(&seeded.root).unwrap(),
                ));
                assert!(Arc::ptr_eq(
                    serving.discussion_facade.as_ref().unwrap(),
                    &facades.transport
                ));
                let globs = ConfigValuePolicy::agent_direct_commit_globs(config).unwrap();
                // CommitGlob's derived Debug exposes both the root and every pattern segment.
                assert_eq!(
                    format!("{:?}", serving.agent_direct_commit_globs),
                    format!("{globs:?}")
                );
                // A stale edit reaches the write monitor without changing the discussion's page bytes.
                assert_waits_for_monitor(&monitor, || {
                    serving
                        .write_pipeline
                        .write(
                            &grant_for_tests(),
                            &WriteIntent {
                                page_id: seeded.id,
                                root: seeded.root.clone(),
                                path: seeded.path.clone(),
                                base_hash: String::new(),
                                bytes: RUNTIME.as_bytes().to_vec(),
                                author: None,
                                committer: None,
                            },
                        )
                        .unwrap()
                });
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(collected.get(), 1);
        let (page, search, pipeline, proposals) = collected_services.unwrap();
        let routes = parts.seal();
        assert!(Arc::ptr_eq(&routes.inputs().registry, &registry));
        assert!(Arc::ptr_eq(&routes.inputs().availability, &availability));
        assert!(Arc::ptr_eq(&routes.inputs().convergence, &convergence));
        assert!(Arc::ptr_eq(&routes.inputs().limbo, &limbo));
        let detached = detached_proposal();
        let proposal_id = detached.id;
        repositories.proposals.insert(detached).unwrap();
        assert!(repositories.proposals.claim_applying(proposal_id).unwrap());
        proposals.reconcile_applying().unwrap();
        assert_eq!(
            repositories
                .proposals
                .find_by_id(proposal_id)
                .unwrap()
                .unwrap()
                .status,
            ProposalStatus::Applying,
        );
        assert_route_services(&routes, &deterministic_ids, &facades, move |services| {
            assert!(
                services
                    .read()
                    .shares_read_services_for_tests(&page, &search)
            );
            assert!(services.mutate().shares_write_pipeline_for_tests(&pipeline));
            assert!(
                services
                    .proposals()
                    .shares_proposal_service_for_tests(&proposals)
            );
        });
    });
}

fn with_content_and_state(check: impl FnOnce(&Path, &PlainbaseConfig, &mut ServerResources)) {
    let base = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = base.path().join("content");
    fs::create_dir(&root).unwrap();
    let env = IndexMap::from([
        ("CONTENT_DIR".to_owned(), root.to_str().unwrap().to_owned()),
        (
            "DATA_DIR".to_owned(),
            base.path().join("state").to_str().unwrap().to_owned(),
        ),
    ]);
    let config = ConfigLoader::from_env(&env, base.path()).unwrap();
    let mut owner = ServerResources::new();
    let result = catch_unwind(AssertUnwindSafe(|| check(&root, &config, &mut owner)));
    let report = owner.shutdown();
    if let Err(failure) = result {
        resume_unwind(failure);
    }
    assert!(report.is_clean(), "{:?}", report.failures());
    base.close().unwrap();
}

fn memory_repositories(config: &PlainbaseConfig, owner: &mut ServerResources) -> RepositoryModule {
    create_repository_module(
        config,
        owner,
        |_| DatabaseFactory::create_in_memory_driver(),
        AppDb::close,
    )
    .unwrap()
}

fn prepare(config: &PlainbaseConfig, openers: &ServerOpeners) -> RootBootInputs {
    prepare_root_boot_inputs(
        config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .unwrap()
}

type Listeners = (
    Vec<Arc<dyn PublicationListener>>,
    Vec<Arc<dyn PageReindexListener>>,
);

fn build_index(
    config: &PlainbaseConfig,
    owner: &mut ServerResources,
    repositories: &RepositoryModule,
    (openers, boot): (&ServerOpeners, RootBootInputs),
    support: IndexSupport,
    search: Option<Arc<SearchIndexer>>,
    (listeners, page_listeners): Listeners,
) -> (ObservedIndexRuntime, HistoryModule) {
    let content_repositories = repositories.content_repositories();
    let content = content_module(
        config,
        &boot,
        content_repositories,
        &*openers.open_object,
        owner,
    )
    .unwrap();
    let history = history_module(&boot.history);
    let histories = boot
        .registry
        .roots()
        .iter()
        .map(|root| {
            (
                root.name.clone(),
                Arc::clone(history.providers.get(&root.name).unwrap()),
            )
        })
        .collect();
    let checkpoint = search
        .as_ref()
        .map(|_| checkpoint_module(Arc::clone(&content_repositories.checkpoints)));
    let index = index_module(
        IndexRuntimeInputs {
            registry: Arc::new(boot.registry),
            policies: boot.policies,
            stores: content.stores,
            support,
            retirements: Arc::clone(&content_repositories.retirements),
            search_indexer: search,
        },
        ObservedIndexInputs {
            histories,
            availability: content.availability,
            convergence: content.convergence,
            limbo: content.limbo,
            epochs: content.epoch,
            bindings: content.binding_latch,
            listeners,
            page_listeners,
        },
        checkpoint,
        None,
    )
    .unwrap();
    (index, history)
}

fn only_page<'a>(snapshot: &'a PageIndex, path: &str) -> &'a Arc<IndexedPage> {
    let path = TreePath::require(path).unwrap();
    let mut matches = snapshot.pages().iter().filter(|page| page.path == path);
    let page = matches.next().expect("seeded page is indexed");
    assert!(matches.next().is_none(), "indexed page path occurs twice");
    page
}

fn assert_waits_for_monitor<T: Send>(
    monitor: &ContentWriteMonitor,
    operation: impl FnOnce() -> T + Send,
) -> T {
    let deadline = Duration::from_secs(5);
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    thread::scope(|scope| {
        let (started_tx, started_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let (worker, while_held) = monitor.with_lock(|| {
            let worker = scope.spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    started_tx.send(()).unwrap();
                    finished_tx
                        .send(operation())
                        .unwrap_or_else(|_| panic!("write result receiver closed"));
                });
            });
            started_rx.recv_timeout(deadline).unwrap();
            (worker, finished_rx.recv_timeout(Duration::from_millis(250)))
        });
        assert!(
            matches!(while_held, Err(RecvTimeoutError::Timeout)),
            "write finished while the shared monitor was held"
        );
        let result = finished_rx
            .recv_timeout(deadline)
            .expect("write did not finish after monitor release");
        worker.join().unwrap();
        result
    })
}

fn assert_route_services(
    routes: &RouteState,
    ids: &Arc<dyn IdProvider>,
    facades: &DiscussionFacades,
    check_services: impl FnOnce(&Services) + Send + 'static,
) {
    let admission = Arc::new(HttpAdmission::new());
    assert!(admission.arm().unwrap());
    let ticket = admission.try_admit().unwrap();
    let ids = Arc::clone(ids);
    let discussions = Arc::clone(&facades.transport);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (mut first_request, ()) = Request::new(()).into_parts();
        let (mut second_request, ()) = Request::new(()).into_parts();
        let State(first) = State::<RouteState>::from_request_parts(&mut first_request, routes)
            .await
            .unwrap();
        let State(second) = State::<RouteState>::from_request_parts(&mut second_request, routes)
            .await
            .unwrap();
        assert!(std::ptr::eq(first.inputs(), second.inputs()));

        let first_services = first
            .blocking()
            .run(&ticket, move |services| {
                assert!(std::ptr::addr_eq(services.id_provider(), ids.as_ref()));
                assert!(std::ptr::addr_eq(
                    services.discussions().unwrap(),
                    discussions.as_ref()
                ));
                check_services(services);
                std::ptr::from_ref(services).addr()
            })
            .await
            .unwrap();
        let second_services = second
            .blocking()
            .run(&ticket, |services| std::ptr::from_ref(services).addr())
            .await
            .unwrap();
        assert_eq!(first_services, second_services);
    });
}

fn detached_proposal() -> ProposalRow {
    assert_eq!(GHOST.lines().count(), 1);
    ProposalRow {
        id: ProposalId::require("01900000-0000-7000-8000-000000000701").unwrap(),
        operation: ProposalOperation::Create,
        page_id: Some(PageId::require("01900000-0000-7000-8000-000000000702").unwrap()),
        root: RootName::require("ghost").unwrap(),
        base_hash: None,
        target_path: TreePath::require("ghost.md").unwrap(),
        proposed_content: GHOST.as_bytes().to_vec(),
        rationale: "runtime wiring".to_owned(),
        diff_artifact: String::new(),
        status: ProposalStatus::Pending,
        author_issuer: "agent".to_owned(),
        author_external_id: "runtime-test".to_owned(),
        author_label: "runtime-test".to_owned(),
        approver_issuer: None,
        approver_external_id: None,
        decision_comment: None,
        created_at: OffsetDateTime::UNIX_EPOCH,
        decided_at: None,
        applied_commit: None,
        status_reason: None,
    }
}
