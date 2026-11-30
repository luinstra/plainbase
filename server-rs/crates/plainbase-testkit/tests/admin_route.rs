//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AdminRouteTest.kt`.
//!
//! Reindex swaps the search generation in loopback development mode. The manage gate and
//! single-flight belong to the guarded facade, which must release the flag on search failure.

use std::collections::HashSet;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode};
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, RetirementRepository, StoreError};
use plainbase_domain::root::{AbsenceProof, AcceptedSource, BindingRef, RootName, RootedPageId};
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
    SearchResults,
};
use plainbase_domain::service::{SearchIndexer, SectionSplitter};
use plainbase_http::RouteParts;
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, allow_all_policies, write_page};
use tokio::sync::oneshot;
use tokio::time::timeout;
use tower::ServiceExt;
use tracing::instrument::WithSubscriber;

pub mod support;
use support::rest::{BoxError, TestRouteOptions, rest_test, test_route_context};
use support::rest_auth::primitive_content;
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

const DEMO_DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/demo-docs");
const RETIREMENT_PAGES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/admin-route/retirement-pages.json"
));

fn reindex_request() -> Result<Request<Body>, http::Error> {
    Request::post("/api/v1/admin/reindex").body(Body::empty())
}

fn rescan_request() -> Result<Request<Body>, http::Error> {
    Request::post("/api/v1/admin/rescan").body(Body::empty())
}

async fn body_text(response: Response) -> Result<String, BoxError> {
    Ok(kt::decode_to_string(
        &to_bytes(response.into_body(), usize::MAX).await?,
    ))
}

fn page_count(body: &str) -> Result<i32, BoxError> {
    let count = primitive_content(body.as_bytes(), &[], "pages")?;
    kt::to_int_or_null(&count).ok_or_else(|| format!("invalid reindex pages: {count}").into())
}

#[test]
fn reindex_succeeds_200_status_ok_pages_n_and_a_known_term_is_still_searchable_afterward()
-> Result<(), BoxError> {
    rest_test(
        Path::new(DEMO_DOCS),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, harness| {
            let response = client.oneshot(reindex_request()?).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_text(response).await?;
            assert_eq!(primitive_content(body.as_bytes(), &[], "status")?, "ok");
            assert_eq!(
                page_count(&body)?,
                i32::try_from(harness.index.builder.current().pages().len())?
            );

            // A known search term must still hit after the full generation swap.
            let query = SearchQuery::new("blameless".to_owned(), 20, 0);
            assert!(harness.search_provider().search(&query)?.total > 0);
            Ok(())
        },
    )
}

#[test]
fn reindex_reports_accepted_pages_and_removes_a_proven_victim_without_changing_the_holder()
-> Result<(), BoxError> {
    let content = tempfile::Builder::new()
        .prefix("pb-admin-retirement-content")
        .tempdir()?;
    let pages: [(String, String); 2] = serde_json::from_str(RETIREMENT_PAGES)?;
    for (path, body) in pages {
        write_page(content.path(), &path, &body)?;
    }
    let victim_id = PageId::require("01900000-0000-7000-8000-000000005001")?;
    let anchor_id = PageId::require("01900000-0000-7000-8000-000000005002")?;
    rest_test(
        content.path(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, harness| {
            let root = RootName::PRIMARY;
            let victim = RootedPageId {
                root: root.clone(),
                id: victim_id,
            };
            let retirements = &harness.index.retirements;
            let observation = retirements.observation(&root)?;
            let binding_epoch = retirements.binding_epoch(&root)?;
            let binding = harness
                .index
                .id_map
                .binding_in_root(&root, victim_id)?
                .ok_or("victim must have an indexed binding")?;
            let proof = AbsenceProof::accepted(
                root.clone(),
                AcceptedSource::Operator,
                observation,
                binding_epoch,
                IndexSet::from([BindingRef {
                    path: binding.path.path,
                    id: victim_id,
                }]),
            )?;
            let applied =
                retirements.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;
            assert_eq!(applied, IndexSet::from([victim.clone()]));

            let builder = &harness.index.builder;
            let holder_before = builder.current();
            let checkpoints = &harness.index.checkpoints;
            let checkpoints_before = checkpoints.load();
            let old_bytes = fs::read(content.path().join("victim.md"))?;
            let search = harness.search_provider();
            let victim_query = SearchQuery::new("adminvictimterm".to_owned(), 20, 0);
            assert!(search.indexed_state()?.contains_key(&victim));
            assert_eq!(search.search(&victim_query)?.total, 1);

            let response = client.oneshot(reindex_request()?).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(page_count(&body_text(response).await?)?, 1);
            assert_eq!(
                search.indexed_state()?.into_keys().collect::<IndexSet<_>>(),
                IndexSet::from([RootedPageId {
                    root,
                    id: anchor_id
                }])
            );
            assert!(!search.indexed_state()?.contains_key(&victim));
            assert_eq!(search.search(&victim_query)?.total, 0);
            let anchor_query = SearchQuery::new("adminanchorterm".to_owned(), 20, 0);
            assert_eq!(search.search(&anchor_query)?.total, 1);
            assert!(Arc::ptr_eq(&builder.current(), &holder_before));
            assert_eq!(builder.current().pages().len(), 2);
            assert_eq!(checkpoints.load(), checkpoints_before);
            assert_eq!(fs::read(content.path().join("victim.md"))?, old_bytes);
            Ok(())
        },
    )
}

#[test]
fn the_single_flight_returns_in_flight_to_a_concurrent_reindex_the_flag_releases_for_the_next_call()
-> Result<(), BoxError> {
    static COMPLETIONS: AtomicUsize = AtomicUsize::new(0);
    let (started, first_started) = oneshot::channel();
    let (release, released) = mpsc::channel();
    let exchange = Mutex::new(Some((started, released)));
    let engine = Arc::new(RebuildProvider(move || {
        let first = exchange
            .lock()
            .map_err(|_| StoreError::new("rebuild rendezvous poisoned"))?
            .take();
        if let Some((started, release)) = first {
            // Dropping the test's sender also releases the worker if an assertion unwinds.
            let _ = started.send(());
            let _ = release.recv();
        }
        Ok(())
    }));

    with_reindex_facade(engine, async move |parts| {
        let client = rest_module_client(parts.with_admin_rebuild_completed(|| {
            COMPLETIONS.fetch_add(1, Ordering::SeqCst);
        }))?;
        let first = tokio::spawn(
            client
                .clone()
                .oneshot(reindex_request()?)
                .with_current_subscriber(),
        );

        let wait = Duration::from_secs(5);
        timeout(wait, first_started).await??;
        let overlap = timeout(wait, client.clone().oneshot(reindex_request()?)).await??;
        assert_eq!(overlap.status(), StatusCode::CONFLICT);
        assert_eq!(COMPLETIONS.load(Ordering::SeqCst), 0);

        release.send(())?;
        let first = timeout(wait, first).await???;
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(COMPLETIONS.load(Ordering::SeqCst), 1);

        let next = timeout(wait, client.oneshot(reindex_request()?)).await??;
        assert_eq!(next.status(), StatusCode::OK);
        assert_eq!(COMPLETIONS.load(Ordering::SeqCst), 2);
        Ok(())
    })
}

#[test]
fn a_thrown_rebuild_yields_a_500_envelope_but_releases_the_flag_a_follow_up_post_succeeds()
-> Result<(), BoxError> {
    static COMPLETIONS: AtomicUsize = AtomicUsize::new(0);
    let fail = Arc::new(AtomicBool::new(false));
    let failing = fail.clone();
    let engine = Arc::new(RebuildProvider(move || {
        if failing.load(Ordering::SeqCst) {
            return Err(StoreError::new("rebuild blew up (deliberately)"));
        }
        Ok(())
    }));
    with_reindex_facade(engine, async |parts| {
        let client = rest_module_client(parts.with_admin_rebuild_completed(|| {
            COMPLETIONS.fetch_add(1, Ordering::SeqCst);
        }))?;
        fail.store(true, Ordering::SeqCst);
        let response = client.clone().oneshot(reindex_request()?).await?;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = body_text(response).await?;
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "code")?,
            "internal_error"
        );
        assert_eq!(COMPLETIONS.load(Ordering::SeqCst), 0);

        // An engine failure releases the single-flight flag before the next request.
        fail.store(false, Ordering::SeqCst);
        let reindex = client.clone().oneshot(reindex_request()?).await?;
        assert_eq!(reindex.status(), StatusCode::OK);
        assert_eq!(COMPLETIONS.load(Ordering::SeqCst), 1);

        let rescan = client.oneshot(rescan_request()?).await?;
        assert_eq!(rescan.status(), StatusCode::OK);
        assert_eq!(COMPLETIONS.load(Ordering::SeqCst), 2);
        Ok(())
    })
}

/// Both fixture engines leave reads and incremental writes empty and control only the full swap.
struct RebuildProvider<F>(F);

impl<F: Fn() -> Result<(), StoreError> + Send + Sync> SearchProvider for RebuildProvider<F> {
    fn index(&self, _: &[PageDocuments]) -> Result<(), StoreError> {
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
        _: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        _: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        Ok((self.0)()?)
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        Ok(IndexMap::new())
    }
}

/// Runs the real index build and route assembly with a controllable search generation swap.
fn with_reindex_facade(
    engine: Arc<dyn SearchProvider>,
    block: impl AsyncFnOnce(RouteParts) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let id_map = Arc::new(OnceLock::<Arc<dyn IdMapRepository>>::new());
    let for_full_rebuild = id_map.clone();
    let for_page_update = id_map.clone();
    let missing_id_map =
        || StoreError::new("reindex fixture identity repository was not installed");
    let indexer = SearchIndexer::new(
        engine.clone(),
        SectionSplitter,
        move || {
            for_full_rebuild
                .get()
                .ok_or_else(missing_id_map)?
                .retired_unbound_ids()
        },
        move |id| {
            for_page_update
                .get()
                .ok_or_else(missing_id_map)?
                .is_retired_unbound(id)
        },
        allow_all_policies([RootName::PRIMARY]),
    );
    let index = IndexHarness::with_options(
        Path::new(DEMO_DOCS),
        IndexHarnessOptions {
            search_indexer: Some(Arc::new(indexer)),
            ..IndexHarnessOptions::default()
        },
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        id_map
            .set(index.id_map.clone())
            .map_err(|_| "reindex fixture identity repository was already installed")?;
        index.builder.rebuild()?;
        let parts = test_route_context(&index, engine, TestRouteOptions::default())?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(block(parts))
    }));
    finish_rest_fixture(outcome, [index.close()])
}

#[cfg(test)]
mod rust_only {
    use super::*;

    #[test]
    fn enforced_anonymous_reindex_returns_401() -> Result<(), BoxError> {
        rest_test(
            Path::new(DEMO_DOCS),
            |_| Ok(()),
            TestRouteOptions {
                enforced: true,
                ..TestRouteOptions::default()
            },
            |parts| {
                rest_module_client(parts.with_admin_rebuild_completed(|| {
                    panic!("an unauthorized admin rebuild reached the completion callback");
                }))
            },
            async |client, _| {
                for request in [reindex_request()?, rescan_request()?] {
                    let response = client.clone().oneshot(request).await?;
                    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                }
                Ok(())
            },
        )
    }
}
