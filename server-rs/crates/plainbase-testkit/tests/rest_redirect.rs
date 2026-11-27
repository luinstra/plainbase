//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/RestRedirectTest.kt`.
//!
//! Aliases are one hop under a named root, including the durable permalink for a collision loser.
//! Browse redirects resolve the exact file path after a single decode and NFC normalization.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use indexmap::{IndexMap, IndexSet};
use plainbase_config::AuthMode;
use plainbase_domain::content::TreePath;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{RootName, RootedPageId, RootedPath};
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
    SearchResults,
};
use plainbase_http::routes::{EmbeddedFrontend, browser_a_test_routes};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::Value;
use tower::ServiceExt;

use rest::{BoxError, RestHarness, TestRouteOptions, rest_test};

#[path = "support/rest.rs"]
pub mod rest;

const DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/rest-redirect/doc.md"
));

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

fn redirect_test(
    root: &Path,
    options: TestRouteOptions,
    block: impl AsyncFnOnce(Router, &RestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    rest_test(
        root,
        |_| Ok(()),
        options,
        |parts| browser_a_test_routes(EmbeddedFrontend::embedded()).with_state(parts.seal()),
        block,
    )
}

async fn get(client: &Router, path: &str, accept: Option<&str>) -> Result<Response, BoxError> {
    let mut request = Request::get(path);
    if let Some(accept) = accept {
        request = request.header(header::ACCEPT, accept);
    }
    // Read the first response so an extra redirect cannot hide a wrong Location.
    Ok(client.clone().oneshot(request.body(Body::empty())?).await?)
}

async fn body_as_text(response: Response) -> Result<String, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(String::from_utf8(bytes.to_vec())?)
}

#[test]
fn redirect_from_a_root_qualified_alias_url_is_one_301_hop_to_the_canonical_url_the_rootless_form_is_a_miss()
-> Result<(), BoxError> {
    redirect_test(
        demo_docs(),
        TestRouteOptions::default(),
        async |client, _| {
            let alias = get(&client, "/docs/old/deployment", None).await?;
            assert_eq!(alias.status(), StatusCode::MOVED_PERMANENTLY);
            assert_eq!(
                alias.headers()[header::LOCATION],
                "/docs/guides/deploy-guide"
            );

            // Alias lookup belongs to the addressed root. Guessing under the primary would add a hop.
            let rootless = get(&client, "/nope/old/deployment", None).await?;
            assert_eq!(rootless.status(), StatusCode::NOT_FOUND);
            Ok(())
        },
    )
}

#[test]
fn an_alias_to_a_collision_loser_301s_to_its_p_root_id_permalink_its_one_durable_url()
-> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            // The space sorts before the hyphen for the same slug, leaving the loser with only its permalink.
            write_page(
                root,
                "a b.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/rest-redirect/a b.md"
                )),
            )?;
            write_page(
                root,
                "a-b.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/rest-redirect/a-b.md"
                )),
            )?;
            Ok(())
        },
        |root| {
            redirect_test(
                root,
                TestRouteOptions::default(),
                async |client, harness| {
                    let snapshot = harness.index.builder.current();
                    let loser = snapshot
                        .by_path()
                        .get(&RootedPath {
                            root: RootName::PRIMARY,
                            path: TreePath::require("a-b.md")?,
                        })
                        .ok_or("expected the collision loser in the published snapshot")?;
                    let bare = format!("/p/{}", loser.id);
                    let rooted = format!("/p/docs/{}", loser.id);

                    let response = get(&client, "/docs/old/loser", None).await?;
                    assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
                    assert_eq!(response.headers()[header::LOCATION], rooted);

                    // The same hop carries the query so a cold edit link still opens the editor.
                    let edit = get(&client, "/docs/old/loser?mode=edit", None).await?;
                    assert_eq!(edit.status(), StatusCode::MOVED_PERMANENTLY);
                    assert_eq!(
                        edit.headers()[header::LOCATION],
                        format!("{rooted}?mode=edit")
                    );

                    for path in [&bare, &rooted] {
                        let markdown = get(&client, path, Some("text/markdown")).await?;
                        assert_eq!(markdown.status(), StatusCode::OK, "{path}");
                        assert!(body_as_text(markdown).await?.contains("# Loser"), "{path}");
                    }
                    let html = get(&client, &bare, None).await?;
                    assert_eq!(html.status(), StatusCode::OK);
                    assert!(body_as_text(html).await?.contains("<div id=\"root\">"));
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn browse_file_path_302s_the_exact_content_relative_file_path_to_the_canonical_url()
-> Result<(), BoxError> {
    redirect_test(
        demo_docs(),
        TestRouteOptions::default(),
        async |client, _| {
            // A query cannot make a rootless address resolve under the primary.
            let rootless = get(&client, "/browse/guides/deploy-guide.md", None).await?;
            assert_eq!(rootless.status(), StatusCode::NOT_FOUND);
            let rootless_edit =
                get(&client, "/browse/guides/deploy-guide.md?mode=edit", None).await?;
            assert_eq!(rootless_edit.status(), StatusCode::NOT_FOUND);

            let rooted = get(&client, "/browse/docs/guides/deploy-guide.md", None).await?;
            assert_eq!(rooted.status(), StatusCode::FOUND);
            assert_eq!(
                rooted.headers()[header::LOCATION],
                "/docs/guides/deploy-guide"
            );

            // Preserve the original query when present and omit its delimiter otherwise.
            let edit = get(
                &client,
                "/browse/docs/guides/deploy-guide.md?mode=edit",
                None,
            )
            .await?;
            assert_eq!(edit.status(), StatusCode::FOUND);
            assert_eq!(
                edit.headers()[header::LOCATION],
                "/docs/guides/deploy-guide?mode=edit"
            );

            // Decode the whole tail before splitting off the root so spaces reach the on-disk name.
            let spaced = get(
                &client,
                "/browse/docs/notes/release%20notes%202026.md",
                None,
            )
            .await?;
            assert_eq!(spaced.status(), StatusCode::FOUND);
            assert_eq!(
                spaced.headers()[header::LOCATION],
                "/docs/notes/release-notes-2026"
            );

            // The Unicode path is decoded once to NFC. Its canonical Location is encoded again.
            let unicode = get(
                &client,
                "/browse/docs/notes/%E6%97%A5%E6%9C%AC%E8%AA%9E%E3%82%AC%E3%82%A4%E3%83%89.md",
                None,
            )
            .await?;
            assert_eq!(unicode.status(), StatusCode::FOUND);
            assert_eq!(
                unicode.headers()[header::LOCATION],
                "/docs/notes/%E6%97%A5%E6%9C%AC%E8%AA%9E%E3%82%AC%E3%82%A4%E3%83%89"
            );

            let missing = get(&client, "/browse/docs/no/such/file.md", None).await?;
            assert_eq!(missing.status(), StatusCode::NOT_FOUND);
            let traversal = get(&client, "/browse/%2e%2e/escape.md", None).await?;
            assert_eq!(traversal.status(), StatusCode::BAD_REQUEST);
            Ok(())
        },
    )
}

#[test]
fn the_diagram_browser_arm_follows_the_shared_decode_once_path_corpus() -> Result<(), BoxError> {
    let cases: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rest-redirect/diagram-paths.json"
    )))?;
    assert_eq!(cases.len(), 15);
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", DOC)?),
        |root| {
            redirect_test(root, TestRouteOptions::default(), async |client, _| {
                for case in cases {
                    let raw = case["raw"].as_str().ok_or("diagram case is missing raw")?;
                    if raw == "docs/flow%ZZ.mmd" {
                        // The Ktor client throws URLDecodeException before dispatch for this input.
                        continue;
                    }
                    let valid = case["valid"]
                        .as_bool()
                        .ok_or("diagram case is missing valid")?;
                    let known_root = case["root"].as_str() == Some("docs");
                    let response = get(&client, &format!("/browse/{raw}"), None).await?;
                    let expected = if valid && known_root {
                        StatusCode::OK
                    } else if matches!(raw, "docs" | "docs/") {
                        StatusCode::BAD_REQUEST
                    } else {
                        StatusCode::NOT_FOUND
                    };
                    assert_eq!(response.status(), expected, "{raw}");
                }
                Ok(())
            })
        },
    )
}

#[test]
fn rust_only_malformed_browse_escape_returns_invalid_path() -> Result<(), BoxError> {
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", DOC)?),
        |root| {
            redirect_test(root, TestRouteOptions::default(), async |client, _| {
                let response = get(&client, "/browse/docs/flow%ZZ.mmd", None).await?;
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                let body: Value = serde_json::from_str(&body_as_text(response).await?)?;
                assert_eq!(body["error"]["code"], "invalid_path");
                Ok(())
            })
        },
    )
}

#[test]
fn enforced_anonymous_markdown_permalink_returns_401() -> Result<(), BoxError> {
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", DOC)?),
        |root| {
            let options = TestRouteOptions {
                enforced: true,
                auth_mode: AuthMode::Builtin,
                ..TestRouteOptions::default()
            };
            redirect_test(root, options, async |client, harness| {
                let snapshot = harness.index.builder.current();
                let [page] = snapshot.pages() else {
                    return Err("expected one indexed page for the permalink".into());
                };
                let response =
                    get(&client, &format!("/p/{}", page.id), Some("text/markdown")).await?;
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                let body: Value = serde_json::from_str(&body_as_text(response).await?)?;
                assert_eq!(body["error"]["code"], "unauthorized");
                assert_eq!(body["error"]["message"], "Authentication required");
                Ok(())
            })
        },
    )
}

/// Public theme paths exercised by the refused-transport cases.
pub fn refused_transport_theme_paths() -> impl Iterator<Item = &'static str> {
    let paths = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rest-redirect/refused-transport-themes.txt"
    ))
    .lines();
    assert_eq!(paths.clone().count(), 3);
    paths
}

/// The transport-refusal fixture needs no FTS engine because it never searches.
pub fn redirect_noop_search_provider() -> Arc<dyn SearchProvider> {
    Arc::new(RedirectNoopSearchProvider)
}

struct RedirectNoopSearchProvider;

impl SearchProvider for RedirectNoopSearchProvider {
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
        Ok(())
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        Ok(IndexMap::new())
    }
}
