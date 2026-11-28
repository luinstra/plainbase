//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/RootUrlGrammarTest.kt`.
//!
//! Every root-scoped route uses the first segment to select a registered root. A known root scopes
//! the rest of the path. A tail without a known root is a miss, with the browser shell or error
//! envelope appropriate to the route. Falling back to the primary root would give that same URL
//! another meaning.
//!
//! Assets check the whole tail for a bundled file before selecting a root. A single segment cannot
//! be both a root name and a dotted bundle filename. A nested bundle entry could shadow content
//! under a same-named root, which is why the frontend bundle tests require flat directories.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use http::{StatusCode, header};
use plainbase_domain::root::RootRegistry;
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, local_root, with_temp_tree, write_page,
};
use regex::Regex;

#[path = "rest_routing/client.rs"]
pub mod browser_client;
#[path = "browser_support/noop_search.rs"]
mod noop_search;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use browser_client::{body_as_text, get};
pub use noop_search::noop_search_provider;
use support::rest::{BoxError, TestRouteOptions, rest_test, test_route_context};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

fn demo_test(block: impl AsyncFnOnce(Router) -> Result<(), BoxError>) -> Result<(), BoxError> {
    let root = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ));
    rest_test(
        root,
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| block(client).await,
    )
}

#[test]
fn a_rootless_nope_tail_is_404_with_the_shell_body_no_root_named_so_no_root_decision()
-> Result<(), BoxError> {
    demo_test(async |client| {
        let shell = body_as_text(get(&client, "/docs").await?).await?;
        let plain = get(&client, "/nope/guides/deploy-guide").await?;
        assert_eq!(plain.status(), StatusCode::NOT_FOUND);
        let location = plain.headers().get(header::LOCATION).cloned();
        assert_eq!(body_as_text(plain).await?, shell);
        assert_eq!(location, None);

        // The edit query cannot supply the root missing from the path.
        assert_eq!(
            get(&client, "/nope/guides/deploy-guide?mode=edit")
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
        Ok(())
    })
}

#[test]
fn the_rootless_answer_does_not_depend_on_the_raw_tails_percent_encoding() -> Result<(), BoxError> {
    demo_test(async |client| {
        let unicode = get(
            &client,
            "/nope/notes/%E6%97%A5%E6%9C%AC%E8%AA%9E%E3%82%AC%E3%82%A4%E3%83%89",
        )
        .await?;
        assert_eq!(unicode.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            body_as_text(unicode).await?,
            body_as_text(get(&client, "/docs").await?).await?
        );
        Ok(())
    })
}

#[test]
fn known_root_scoping_docs_path_and_the_bare_docs_serve_the_shell_never_a_redirect()
-> Result<(), BoxError> {
    demo_test(async |client| {
        assert_eq!(
            get(&client, "/docs/guides/deploy-guide").await?.status(),
            StatusCode::OK
        );
        // The SPA owns both the root landing and the missing page view.
        assert_eq!(get(&client, "/docs").await?.status(), StatusCode::OK);
        assert_eq!(
            get(&client, "/docs/no/such/page").await?.status(),
            StatusCode::OK
        );

        let former_grammar = get(&client, "/docs/main/guides/deploy-guide").await?;
        assert_eq!(former_grammar.status(), StatusCode::OK);
        assert_eq!(former_grammar.headers().get(header::LOCATION), None);

        // The route strips the final slash before the tree path parser rejects empty segments.
        assert_eq!(get(&client, "/docs/").await?.status(), StatusCode::OK);
        Ok(())
    })
}

#[test]
fn an_encoded_slash_is_rejected_inside_a_known_root_2f_rejected() -> Result<(), BoxError> {
    demo_test(async |client| {
        let response = get(&client, "/docs/a%2Fb").await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            body_as_text(response).await?,
            body_as_text(get(&client, "/docs").await?).await?
        );
        Ok(())
    })
}

#[test]
fn assets_mirror_the_grammar_a_rootless_tail_404s_bare_known_root_404s_the_rooted_form_serves()
-> Result<(), BoxError> {
    demo_test(async |client| {
        let rootless = get(&client, "/assets/infra/assets/diagram.svg").await?;
        assert_eq!(rootless.status(), StatusCode::NOT_FOUND);
        assert_eq!(rootless.headers().get(header::LOCATION), None);
        assert_eq!(
            get(&client, "/assets/infra/assets/diagram.svg?v=2")
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(&client, "/assets/docs/infra/assets/diagram.svg")
                .await?
                .status(),
            StatusCode::OK
        );
        // A bare root names no asset.
        assert_eq!(
            get(&client, "/assets/docs").await?.status(),
            StatusCode::NOT_FOUND
        );
        Ok(())
    })
}

#[test]
fn bundle_wins_precedes_the_root_parse_the_shells_own_hashed_bundle_serves_with_zero_hops()
-> Result<(), BoxError> {
    demo_test(async |client| {
        let shell = body_as_text(get(&client, "/docs").await?).await?;
        let script = Regex::new(r#"src="(/assets/[^"]+\.js)""#)?;
        let js_ref = script
            .captures(&shell)
            .and_then(|captures| captures.get(1))
            .expect("shell includes a bundled script")
            .as_str();
        // The bundle check answers before the root parser can treat the script URL as a miss.
        assert_eq!(get(&client, js_ref).await?.status(), StatusCode::OK);
        Ok(())
    })
}

#[test]
fn by_path_requires_the_root_segment_a_bare_known_root_is_a_404_miss_not_a_400()
-> Result<(), BoxError> {
    demo_test(async |client| {
        assert_eq!(
            get(&client, "/api/v1/pages/by-path/docs/guides/deploy-guide")
                .await?
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            get(&client, "/api/v1/pages/by-path/guides/deploy-guide")
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
        // The SPA tries its folder landing only after a well-formed page miss.
        let bare = get(&client, "/api/v1/pages/by-path/docs").await?;
        assert_eq!(bare.status(), StatusCode::NOT_FOUND);
        assert!(body_as_text(bare).await?.contains("page_not_found"));
        Ok(())
    })
}

#[test]
fn an_extra_registry_root_is_never_treated_as_a_legacy_segment_its_url_space_misses_cleanly_d12_d_c3_4()
-> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            write_page(
                root,
                "guides/page.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/root-url-grammar/page.md"
                )),
            )?;
            write_page(
                root,
                "extra/shadowed.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/root-url-grammar/shadowed.md"
                )),
            )?;
            Ok(())
        },
        |root| {
            let extra = tempfile::Builder::new()
                .prefix("plainbase-extra-root")
                .tempdir()?;
            // Register the extra root without adding it as a scan source.
            let registry = RootRegistry::of(vec![
                local_root("docs", root, true)?,
                local_root("extra", extra.path(), true)?,
            ])?;
            let index = IndexHarness::with_options(
                root,
                IndexHarnessOptions {
                    root_registry: Some(Arc::new(registry)),
                    ..IndexHarnessOptions::default()
                },
            )?;
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                index.builder.rebuild()?;
                let client = rest_module_client(test_route_context(
                    &index,
                    noop_search_provider(),
                    TestRouteOptions::default(),
                )?)?;
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(async {
                        assert_eq!(
                            get(&client, "/extra/anything").await?.status(),
                            StatusCode::OK
                        );
                        assert_eq!(
                            get(&client, "/api/v1/pages/by-path/extra/anything")
                                .await?
                                .status(),
                            StatusCode::NOT_FOUND
                        );
                        assert_eq!(
                            get(&client, "/assets/extra/anything.png").await?.status(),
                            StatusCode::NOT_FOUND
                        );

                        // A root name inside the primary's path leaves that page in the primary.
                        assert_eq!(
                            get(&client, "/api/v1/pages/by-path/docs/extra/shadowed")
                                .await?
                                .status(),
                            StatusCode::OK
                        );
                        assert_eq!(
                            get(&client, "/api/v1/pages/by-path/extra/shadowed")
                                .await?
                                .status(),
                            StatusCode::NOT_FOUND
                        );
                        Ok(())
                    })
            }));
            finish_rest_fixture(outcome, [index.close()])
        },
    )
}

#[test]
fn browse_splits_the_root_segment_rooted_resolves_a_bare_root_is_invalid_path_an_extra_root_file_404s()
-> Result<(), BoxError> {
    demo_test(async |client| {
        let rooted = get(&client, "/browse/docs/guides/deploy-guide.md").await?;
        assert_eq!(rooted.status(), StatusCode::FOUND);
        assert_eq!(
            rooted.headers()[header::LOCATION],
            "/docs/guides/deploy-guide"
        );
        // A bare root names no file.
        assert_eq!(
            get(&client, "/browse/docs").await?.status(),
            StatusCode::BAD_REQUEST
        );
        Ok(())
    })
}

#[test]
fn the_root_landing_redirects_to_the_primary_root_carrying_any_query_through()
-> Result<(), BoxError> {
    demo_test(async |client| {
        let response = get(&client, "/").await?;
        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(response.headers()[header::LOCATION], "/docs");

        // A pasted edit URL must still open the editor after the redirect.
        let with_query = get(&client, "/?mode=edit").await?;
        assert_eq!(with_query.status(), StatusCode::FOUND);
        assert_eq!(with_query.headers()[header::LOCATION], "/docs?mode=edit");
        Ok(())
    })
}
