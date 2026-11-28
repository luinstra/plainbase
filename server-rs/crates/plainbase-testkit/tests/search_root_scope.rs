//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SearchRootScopeTest.kt`.

use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
};

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode};
use plainbase_domain::root::{HistoryMode, RootName, UnavailableCause};
use plainbase_testkit::write_page;
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::{RawObject, primitive_long, raw_primitive_content};
use support::rest::{BoxError, TestRouteOptions, test_route_context};
use support::rest_module::rest_module_client;
use support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};

const NEEDLE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search-root-scope/needle.md"
));
const TARGET: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search-root-scope/target.md"
));

async fn get(client: &Router, query: &str) -> Result<Response, BoxError> {
    let request = Request::get(format!("/api/v1/search?{query}")).body(Body::empty())?;
    Ok(client.clone().oneshot(request).await?)
}

async fn json_object(response: Response) -> Result<RawObject, BoxError> {
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX).await?,
    )?)
}

#[test]
fn root_scope_reaches_the_real_engine_before_pagination_and_authorization_precedes_root_disclosure()
-> Result<(), BoxError> {
    let dir = tempfile::Builder::new()
        .prefix("plainbase-search-scope")
        .tempdir()?;
    let docs = dir.path().join("docs");
    let extra = dir.path().join("extra");
    fs::create_dir(&docs)?;
    fs::create_dir(&extra)?;
    let pages = (1..=24)
        .map(|n| (docs.as_path(), format!("page-{n}.md"), NEEDLE))
        .chain(std::iter::once((
            extra.as_path(),
            "target.md".into(),
            TARGET,
        )));
    assert_eq!(pages.clone().count(), 25);
    for (root, path, source) in pages {
        write_page(root, &path, source)?;
    }
    let mut harness = MultiRootRestHarness::new(vec![
        test_root("docs", &docs, true, HistoryMode::Off)?,
        test_root("extra", &extra, true, HistoryMode::Off)?,
    ])?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // Publication populates the real FTS database over both roots before the requests run.
        let parts = harness.boot(MultiRootRestOptions::default())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let client = rest_module_client(parts)?;
            let global = json_object(get(&client, "q=needle&limit=20").await?).await?;
            assert!(primitive_long(&global["total"]).expect("global total") > 20);

            let scoped = get(&client, "q=needle&root=extra&limit=1").await?;
            assert_eq!(scoped.status(), StatusCode::OK);
            let scoped = json_object(scoped).await?;
            assert_eq!(primitive_long(&scoped["total"]), Some(1));
            let hits: Vec<RawObject> = serde_json::from_str(scoped["hits"].get())?;
            assert_eq!(hits.len(), 1);
            assert_eq!(raw_primitive_content(&hits[0]["root"]), "extra");

            let past =
                json_object(get(&client, "q=needle&root=extra&limit=1&offset=1").await?).await?;
            assert_eq!(primitive_long(&past["total"]), Some(1));
            let hits: Vec<RawObject> = serde_json::from_str(past["hits"].get())?;
            assert!(hits.is_empty());

            harness
                .availability()
                .mark_unavailable(&RootName::require("extra")?, UnavailableCause::Vanished);
            assert_eq!(
                get(&client, "q=needle&root=extra").await?.status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
            drop(client);

            // Preserve the unavailable root and reuse the same published index under enforcement.
            let protected = rest_module_client(test_route_context(
                harness.index(),
                harness.search_provider().clone(),
                TestRouteOptions {
                    enforced: true,
                    ..TestRouteOptions::default()
                },
            )?)?;
            assert_eq!(
                get(&protected, "q=needle&root=missing-space")
                    .await?
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                get(&protected, "q=needle&root=extra").await?.status(),
                StatusCode::UNAUTHORIZED
            );
            Ok(())
        })
    }));
    finish_rest_fixture(outcome, [harness.close()])
}
