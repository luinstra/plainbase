//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/RestRedirectTest.kt`.
//!
//! Aliases are one hop under a named root, including the durable permalink for a collision loser.
//! Browse redirects resolve the exact file path after a single decode and NFC normalization.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_http::PrincipalExtraction;
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
use serde_json::Value;
use tower::ServiceExt;

use support::rest::{BoxError, RestHarness, TestRouteOptions, rest_test, test_route_context};
use support::rest_multiroot::finish_rest_fixture;

#[path = "rest_routing/client.rs"]
pub mod browser_client;
#[path = "browser_support/noop_search.rs"]
mod noop_search;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
pub use noop_search::noop_search_provider as redirect_noop_search_provider;
use support::rest_module::rest_module_client;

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
    rest_test(root, |_| Ok(()), options, rest_module_client, block)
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
fn moving_a_page_301s_its_old_docs_url_to_the_new_one_one_hop_recorded_at_rescan()
-> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            // Only a frontmatter identity survives a move and can own its old URL.
            write_page(
                root,
                "guides/movable.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/rest-redirect/movable.md"
                )),
            )?;
            Ok(())
        },
        |root| {
            redirect_test(root, TestRouteOptions::default(), async |client, _| {
                let old_path = "/docs/guides/movable";
                assert_eq!(get(&client, old_path, None).await?.status(), StatusCode::OK);

                // The new directory gives the move a destination that cannot replace a file.
                fs::create_dir(root.join("archive"))?;
                fs::rename(
                    root.join("guides/movable.md"),
                    root.join("archive/movable.md"),
                )?;
                let rescan = client
                    .clone()
                    .oneshot(Request::post("/api/v1/admin/rescan").body(Body::empty())?)
                    .await?;
                assert_eq!(rescan.status(), StatusCode::OK);

                let old = get(&client, old_path, None).await?;
                assert_eq!(old.status(), StatusCode::MOVED_PERMANENTLY);
                assert_eq!(old.headers()[header::LOCATION], "/docs/archive/movable");

                // A cold edit URL must still open the editor after the one redirect.
                let edit = get(&client, "/docs/guides/movable?mode=edit", None).await?;
                assert_eq!(edit.status(), StatusCode::MOVED_PERMANENTLY);
                assert_eq!(
                    edit.headers()[header::LOCATION],
                    "/docs/archive/movable?mode=edit"
                );
                Ok(())
            })
        },
    )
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

fn refused_transport_test(
    seed: impl FnOnce(&Path) -> Result<(), BoxError>,
    block: impl AsyncFnOnce(Router, &IndexHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_temp_tree(seed, |root| {
        let index = IndexHarness::new(root)?;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            index.builder.rebuild()?;
            let client = rest_module_client(test_route_context(
                &index,
                redirect_noop_search_provider(),
                TestRouteOptions {
                    enforced: true,
                    extract: Some(Box::new(|_, _| {
                        Ok(PrincipalExtraction::InsecureTransportRefused)
                    })),
                    ..TestRouteOptions::default()
                },
            )?)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(block(client, &index))
        }));
        finish_rest_fixture(outcome, [index.close()])
    })
}

#[test]
fn an_insecure_transport_credential_is_refused_421_on_docs_browse_p_never_downgraded_to_the_shell_redirect()
-> Result<(), BoxError> {
    refused_transport_test(
        |root| {
            write_page(
                root,
                "guides/deploy-guide.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/rest-redirect/deploy-guide.md"
                )),
            )?;
            Ok(())
        },
        async |client, index| {
            let snapshot = index.builder.current();
            let [page] = snapshot.pages() else {
                return Err("expected one indexed page for the refused permalink".into());
            };

            // An insecure credential must be refused even when an ordinary denial serves a shell.
            for path in ["/docs/guides/deploy-guide", "/docs/anything"] {
                let response = get(&client, path, None).await?;
                assert_eq!(response.status(), StatusCode::MISDIRECTED_REQUEST, "{path}");
            }
            // The primary redirect and shell entry points run the guard before choosing a response.
            for path in ["/docs", "/", "/admin", "/index.html"] {
                let response = get(&client, path, None).await?;
                assert_eq!(response.status(), StatusCode::MISDIRECTED_REQUEST, "{path}");
                assert!(
                    !response.headers().contains_key(header::CACHE_CONTROL),
                    "{path}"
                );
            }
            for path in ["/browse/guides/deploy-guide.md", &format!("/p/{}", page.id)] {
                let response = get(&client, path, None).await?;
                assert_eq!(response.status(), StatusCode::MISDIRECTED_REQUEST, "{path}");
            }

            // The login view needs these installation-wide assets even when the request is refused.
            for path in [
                "/favicon.svg",
                "/plainbase-theme-generic.css",
                "/fonts/ibm-plex-sans-400.woff2",
            ] {
                assert_eq!(
                    get(&client, path, None).await?.status(),
                    StatusCode::OK,
                    "{path}"
                );
            }
            Ok(())
        },
    )
}

#[test]
fn path_stays_public_under_a_refused_transport_credential() -> Result<(), BoxError> {
    for path in refused_transport_theme_paths() {
        refused_transport_test(
            |_| Ok(()),
            async |client, _| {
                assert_eq!(
                    get(&client, path, None).await?.status(),
                    StatusCode::OK,
                    "{path}"
                );
                Ok(())
            },
        )?;
    }
    Ok(())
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
fn a_valid_rooted_mmd_address_returns_the_shell_while_source_bytes_stay_on_the_guarded_asset_route()
-> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            write_page(root, "doc.md", DOC)?;
            let diagram = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/rest-redirect/flow.mmd"
            ));
            write_page(root, "diagrams/flow.mmd", &diagram.replace('\n', "\r\n"))?;
            Ok(())
        },
        |root| {
            redirect_test(root, TestRouteOptions::default(), async |client, _| {
                use browser_client::{body_as_text, get_following_redirects};

                let shell =
                    get_following_redirects(&client, "/browse/docs/diagrams/flow.mmd").await?;
                assert_eq!(shell.status(), StatusCode::OK);
                assert_eq!(
                    body_as_text(shell).await?,
                    body_as_text(get_following_redirects(&client, "/docs").await?).await?
                );

                // The shell validates an address. The guarded asset request owns file membership.
                assert_eq!(
                    get_following_redirects(&client, "/browse/docs/no/such.mmd")
                        .await?
                        .status(),
                    StatusCode::OK
                );
                assert_eq!(
                    body_as_text(
                        get_following_redirects(&client, "/assets/docs/diagrams/flow.mmd").await?
                    )
                    .await?,
                    "graph TD\r\n  A --> B\r\n"
                );
                for path in [
                    "/browse/unknown/diagrams/flow.mmd",
                    "/browse/docs/a%2Fb.mmd",
                ] {
                    assert_eq!(
                        get_following_redirects(&client, path).await?.status(),
                        StatusCode::NOT_FOUND,
                        "{path}"
                    );
                }
                Ok(())
            })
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

mod rust_only {
    use plainbase_config::AuthMode;

    use super::*;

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
}
