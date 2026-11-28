//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProposalContentPolicyTest.kt`.

mod rust_only {
    use std::collections::HashSet;
    use std::fs::File;
    use std::io::Write;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;

    use axum::{Router, body::Body};
    use http::{Request, StatusCode, header};
    use indexmap::{IndexMap, IndexSet};
    use plainbase_domain::content::ContentPathPolicy;
    use plainbase_domain::page::IndexedPage;
    use plainbase_domain::repository::RetirementRepository;
    use plainbase_domain::root::{AbsenceProof, AcceptedSource, BindingRef, RootName};
    use plainbase_fs::close_file;
    use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
    use tower::ServiceExt;

    use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
    use crate::support::rest::{BoxError, TestRouteOptions, test_route_context};
    use crate::support::rest_module::rest_module_client;
    use crate::support::rest_multiroot::finish_rest_fixture;

    const PAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-content-policy-wire/page.md"
    ));
    const ASSET: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-content-policy-wire/asset.txt"
    ));

    #[test]
    fn hidden_page_and_asset_are_404_no_store_before_and_after_retirement() -> Result<(), BoxError>
    {
        with_temp_tree(
            |root| {
                write_page(root, "private/page.md", PAGE)?;
                let mut asset = File::create(root.join("private/diagram.bin"))?;
                let write = asset.write_all(ASSET.as_bytes());
                Ok(write.and(close_file(asset))?)
            },
            |root| {
                let harness = IndexHarness::new(root)?;
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    harness.builder.rebuild()?;
                    let snapshot = harness.builder.current();
                    let [page] = snapshot.pages() else {
                        return Err("expected one indexed fixture page".into());
                    };
                    let hidden = Arc::new(ContentPathPolicy::create(
                        |path| !path.value().starts_with("private/"),
                        |_| true,
                        |_| true,
                    ));
                    let parts = test_route_context(
                        &harness,
                        harness.search_provider.clone(),
                        TestRouteOptions {
                            policies: Some(IndexMap::from([(RootName::PRIMARY, hidden)])),
                            ..TestRouteOptions::default()
                        },
                    )?;
                    let client = rest_module_client(parts)?;
                    runtime().block_on(assert_hidden_wire(&client, page))?;

                    // Keep the same published snapshot and route graph. Only the durable binding retires.
                    let proof = AbsenceProof::accepted(
                        page.root.clone(),
                        AcceptedSource::Operator,
                        harness.retirements.observation(&page.root)?,
                        harness.retirements.binding_epoch(&page.root)?,
                        IndexSet::from([BindingRef {
                            path: page.path.clone(),
                            id: page.id,
                        }]),
                    )?;
                    harness.retirements.apply_proofs(
                        &[proof],
                        &HashSet::new(),
                        &HashSet::new,
                        &[],
                    )?;
                    runtime().block_on(assert_hidden_wire(&client, page))
                }));
                finish_rest_fixture(outcome, [harness.close()])
            },
        )
    }

    async fn assert_hidden_wire(client: &Router, page: &IndexedPage) -> Result<(), BoxError> {
        let id = page.id.value();
        let bare = format!("/api/v1/pages/{id}");
        let pinned = format!("{bare}?root=docs");
        let permalink = format!("/p/{id}");
        let rooted_permalink = format!("/p/docs/{id}");
        for path in [
            bare.as_str(),
            &pinned,
            &permalink,
            &rooted_permalink,
            "/assets/docs/private/diagram.bin",
        ] {
            let request = Request::get(path).body(Body::empty())?;
            let response =
                request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
        for path in [
            bare.as_str(),
            &pinned,
            "/api/v1/pages/by-path/docs/private/page",
            "/docs/private/page",
            &permalink,
            &rooted_permalink,
        ] {
            let request = Request::get(path)
                .header(header::ACCEPT, "text/markdown")
                .body(Body::empty())?;
            let response =
                request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            let cache_control = response
                .headers()
                .get(header::CACHE_CONTROL)
                .ok_or("missing Cache-Control")?
                .to_str()?;
            assert!(
                cache_control.contains("no-store"),
                "{path}: {cache_control}"
            );
        }
        Ok(())
    }
}
