//! Rust-only wire half of `server/src/test/kotlin/com/plainbase/domain/service/IndexBuilderCheckpointTest.kt`.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use axum::body::Body;
use http::{Request, StatusCode, header};
use indexmap::IndexMap;
use plainbase_cli::runtime::{
    IndexRuntimeFactory, IndexRuntimeInputs, IndexSupport, ObservedIndexInputs,
};
use plainbase_cli::{checkpoint_module, index_module};
use plainbase_domain::history::HistoryProvider;
use plainbase_domain::kt::SystemClock;
use plainbase_domain::repository::{NoRetirements, NoTopology};
use plainbase_domain::root::{
    BindingLatch, ObservationEpoch, RootAvailability, RootConvergence, RootLimbo, RootStoreEntry,
    RootStores,
};
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::ObservedIndexRuntime;
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
use tower::ServiceExt;

#[path = "browser_support/noop_search.rs"]
mod noop_search;
pub mod support;

use support::rest::{BoxError, TestRouteOptions, test_route_context};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

const START_MD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index-builder/start.md"
));

fn start_process(harness: &IndexHarness) -> Result<ObservedIndexRuntime, BoxError> {
    let root = harness.root_registry.primary().name.clone();
    let stores = RootStores::new(IndexMap::from([(
        root.clone(),
        RootStoreEntry {
            store: harness.stores(&root)?,
            manifests: None,
        },
    )]));
    let histories = IndexMap::from([(
        root,
        Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
    )]);
    let convergence = Arc::new(RootConvergence::new());
    let retirements = Arc::new(NoRetirements);
    let id_provider = IndexRuntimeFactory::id_provider();

    // The database survives a restart. The published snapshot and alias cache start afresh.
    Ok(index_module(
        IndexRuntimeInputs {
            registry: harness.root_registry.clone(),
            policies: harness.policies.clone(),
            stores,
            support: IndexSupport {
                identity: IndexRuntimeFactory::identity(id_provider.clone()),
                id_provider,
                frontmatter_parser: IndexRuntimeFactory::frontmatter_parser(),
                patcher: IndexRuntimeFactory::patcher(),
                id_map: harness.id_map.clone(),
                alias_registry: IndexRuntimeFactory::alias_registry(harness.aliases.clone())?,
                checkpoint: harness.checkpoints.clone(),
                citations: IndexRuntimeFactory::citations(),
            },
            retirements: retirements.clone(),
            search_indexer: None,
        },
        ObservedIndexInputs {
            histories,
            availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
            limbo: Arc::new(RootLimbo::default()),
            epochs: Arc::new(ObservationEpoch::new(retirements, convergence.clone())),
            convergence,
            bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
            listeners: Vec::new(),
            page_listeners: Vec::new(),
        },
        Some(checkpoint_module(harness.checkpoints.clone())),
        None,
    )?)
}

mod rust_only {
    use super::*;

    #[test]
    fn an_offline_move_answers_the_old_url_301_with_the_exact_location() -> Result<(), BoxError> {
        with_temp_tree(
            |root| Ok(write_page(root, "docs/start.md", START_MD)?),
            |root| {
                let mut harness = IndexHarness::new(root)?;
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    start_process(&harness)?.builder.rebuild()?;
                    // A new sibling directory gives the offline move an unoccupied destination.
                    fs::create_dir(root.join("archive"))?;
                    fs::rename(root.join("docs/start.md"), root.join("archive/start.md"))?;

                    let restarted = start_process(&harness)?;
                    restarted.builder.rebuild()?;
                    harness.builder = restarted.builder;
                    harness.registry = restarted.alias_registry;
                    harness.availability = restarted.availability;
                    harness.convergence = restarted.convergence;
                    harness.limbo = restarted.limbo;
                    harness.epochs = restarted.epochs;
                    harness.bindings = restarted.bindings;
                    harness.identity = restarted.identity;

                    let parts = test_route_context(
                        &harness,
                        noop_search::noop_search_provider(),
                        TestRouteOptions {
                            id_provider: Some(restarted.id_provider),
                            ..TestRouteOptions::default()
                        },
                    )?;
                    let router = rest_module_client(parts)?;
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    // Inspect the first response so redirect following cannot hide a wrong Location.
                    let response = runtime.block_on(
                        router.oneshot(Request::get("/docs/docs/start").body(Body::empty())?),
                    )?;
                    assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
                    assert_eq!(
                        response.headers().get(header::LOCATION),
                        Some(&header::HeaderValue::from_static("/docs/archive/start"))
                    );
                    Ok(())
                }));
                finish_rest_fixture(outcome, [harness.close()])
            },
        )
    }
}
