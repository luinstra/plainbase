//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/RestRoutingTest.kt`.
//!
//! Covers permalink dispatch, SPA landings, by-path alias resolution, collision losers and the
//! snapshot boundary for tree JSON memoization.

use std::path::Path;

use axum::Router;
use http::{StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::{Map, Value};

#[path = "rest_routing/client.rs"]
pub mod browser_client;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use browser_client::{body_as_text, get, get_following_redirects};
use read_assertions::primitive_content;
use support::rest::{BoxError, RestHarness, TestRouteOptions, rest_test};
use support::rest_module::{assert_shell_cache_policy, rest_module_client};

const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const DEPLOY_GUIDE_URL: &str = "/docs/guides/deploy-guide";

fn seed_deploy_guide(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("guides/deploy-guide.md")?,
        },
        PageId::require(DEPLOY_GUIDE_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

fn demo_rest_test(
    run: impl AsyncFnOnce(Router, &RestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let demo_docs = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ));
    rest_test(
        demo_docs,
        seed_deploy_guide,
        TestRouteOptions::default(),
        rest_module_client,
        run,
    )
}

fn error_code(body: &str) -> Result<String, BoxError> {
    let body: Map<String, Value> = serde_json::from_str(body)?;
    let code = body
        .get("error")
        .and_then(|error| error.get("code"))
        .ok_or("expected an error code")?;
    Ok(primitive_content(code).into_owned())
}

#[test]
fn the_shared_permalink_dispatcher_classifies_bare_rooted_decorative_trailing_and_malformed_paths()
-> Result<(), BoxError> {
    demo_rest_test(async |client, _| {
        let bare = format!("/p/{DEPLOY_GUIDE_ID}");
        let rooted = format!("/p/docs/{DEPLOY_GUIDE_ID}");
        for path in [&bare, &rooted] {
            let response = get(&client, path).await?;
            assert_eq!(response.status(), StatusCode::FOUND, "{path}");
            assert_eq!(
                response.headers()[header::LOCATION],
                DEPLOY_GUIDE_URL,
                "{path}"
            );
        }

        let bad_id = get(&client, "/p/docs/not-a-uuid").await?;
        assert_eq!(bad_id.status(), StatusCode::BAD_REQUEST);
        assert!(body_as_text(bad_id).await?.contains("not-a-uuid"));

        for path in [format!("{bare}/stale-slug"), format!("{rooted}/stale-slug")] {
            assert_eq!(
                get(&client, &path).await?.status(),
                StatusCode::FOUND,
                "{path}"
            );
        }
        for path in [
            format!("{bare}/"),
            format!("{bare}//"),
            format!("{bare}///"),
            format!("{rooted}//"),
        ] {
            let response = get(&client, &path).await?;
            assert_eq!(response.status(), StatusCode::FOUND, "{path}");
            assert_eq!(
                response.headers()[header::LOCATION],
                DEPLOY_GUIDE_URL,
                "{path}"
            );
        }
        for path in [
            format!("/p/docs//{DEPLOY_GUIDE_ID}"),
            format!("/p//{DEPLOY_GUIDE_ID}"),
            format!("{rooted}//extra"),
        ] {
            let response = get(&client, &path).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
            assert_eq!(
                error_code(&body_as_text(response).await?)?,
                "invalid_page_id",
                "{path}"
            );
        }
        Ok(())
    })
}

#[test]
fn the_shared_permalink_dispatcher_pins_invalid_mount_deleted_and_raw_canonical_cases()
-> Result<(), BoxError> {
    demo_rest_test(async |client, _| {
        let invalid = get(&client, "/p/not-a-uuid").await?;
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        let body = body_as_text(invalid).await?;
        assert_eq!(error_code(&body)?, "invalid_page_id");
        assert!(body.contains("not-a-uuid"));

        assert_eq!(
            get(&client, "/p/a3bb189e-8bf9-4888-9912-ace4e6543002")
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
        let uppercase = get(
            &client,
            &format!("/p/{}", DEPLOY_GUIDE_ID.to_ascii_uppercase()),
        )
        .await?;
        assert_eq!(uppercase.headers()[header::LOCATION], DEPLOY_GUIDE_URL);

        for path in ["/p", "/p/"] {
            let response = get(&client, path).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
            assert_eq!(
                error_code(&body_as_text(response).await?)?,
                "invalid_page_id",
                "{path}"
            );
        }

        // The removed form starts with a single-character segment, which fails the root grammar.
        let deleted = get(&client, &format!("/p/r/main/{DEPLOY_GUIDE_ID}")).await?;
        assert_eq!(deleted.status(), StatusCode::BAD_REQUEST);
        assert_eq!(error_code(&body_as_text(deleted).await?)?, "invalid_root");

        // Match the raw target: an encoded slash cannot split it and an escaped UUID is noncanonical.
        let encoded_slash = format!("/p/docs%2F{DEPLOY_GUIDE_ID}");
        let encoded_id = format!("/p/%30{}", &DEPLOY_GUIDE_ID[1..]);
        for path in [encoded_slash, encoded_id] {
            let response = get(&client, &path).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
            assert_eq!(
                error_code(&body_as_text(response).await?)?,
                "invalid_page_id",
                "{path}"
            );
        }
        Ok(())
    })
}

#[test]
fn get_docs_guides_deploy_guide_serves_the_spa_shell_with_200_the_spa_fetches_via_by_path()
-> Result<(), BoxError> {
    demo_rest_test(async |client, _| {
        let response = get_following_redirects(&client, DEPLOY_GUIDE_URL).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(body_as_text(response).await?.contains(r#"<div id="root">"#));

        // The SPA owns the page-not-found view under a known root.
        assert_eq!(
            get_following_redirects(&client, "/docs/no/such/page")
                .await?
                .status(),
            StatusCode::OK
        );
        Ok(())
    })
}

#[test]
fn by_path_resolves_canonical_and_alias_paths_the_alias_response_carries_the_current_canonical_url()
-> Result<(), BoxError> {
    demo_rest_test(async |client, _| {
        // The fixture's redirect_from declaration registers the extensionless alias.
        let aliased =
            get_following_redirects(&client, "/api/v1/pages/by-path/docs/old/deployment").await?;
        assert_eq!(aliased.status(), StatusCode::OK);
        let body: Map<String, Value> = serde_json::from_str(&body_as_text(aliased).await?)?;
        assert_eq!(primitive_content(&body["id"]), DEPLOY_GUIDE_ID);
        assert_eq!(primitive_content(&body["url"]), DEPLOY_GUIDE_URL);

        // By-path requires a root segment and has no primary-root fallback.
        assert_eq!(
            get_following_redirects(&client, "/api/v1/pages/by-path/docs/guides/deploy-guide")
                .await?
                .status(),
            StatusCode::OK
        );
        for path in [
            "/api/v1/pages/by-path/guides/deploy-guide",
            "/api/v1/pages/by-path/docs/no/such/page",
        ] {
            assert_eq!(
                get_following_redirects(&client, path).await?.status(),
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
        Ok(())
    })
}

#[test]
fn a_folders_url_prefix_stays_out_of_by_path_space_adr_0003_landing_views_are_client_rendered()
-> Result<(), BoxError> {
    demo_rest_test(async |client, _| {
        // A by-path 404 lets the client render the folder landing from the shell.
        assert_eq!(
            get_following_redirects(&client, "/api/v1/pages/by-path/docs/guides")
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get_following_redirects(&client, "/docs/guides")
                .await?
                .status(),
            StatusCode::OK
        );
        Ok(())
    })
}

#[test]
fn a_slug_collision_loser_keeps_url_null_yet_stays_reachable_at_the_bare_p_id_serves_the_shell()
-> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            // Both names slugify to a-b. The space sorts before the hyphen in raw-byte order.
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
                    "/tests/fixtures/rest-routing/a-b.md"
                )),
            )?;
            Ok(())
        },
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                rest_module_client,
                async |client, harness| {
                    let snapshot = harness.index.builder.current();
                    let loser = &snapshot.by_path()[&RootedPath {
                        root: RootName::PRIMARY,
                        path: TreePath::require("a-b.md")?,
                    }];
                    assert!(loser.url().is_none());

                    // With no canonical URL, the bare permalink is a shell entry point.
                    let permalink = get(&client, &format!("/p/{}", loser.id)).await?;
                    assert_eq!(permalink.status(), StatusCode::OK);
                    assert_shell_cache_policy(&permalink);
                    assert!(
                        body_as_text(permalink)
                            .await?
                            .contains(r#"<div id="root">"#)
                    );

                    let api = get(&client, &format!("/api/v1/pages/{}", loser.id)).await?;
                    let api: Map<String, Value> = serde_json::from_str(&body_as_text(api).await?)?;
                    assert!(api.contains_key("url"));
                    assert_eq!(api["url"], Value::Null);

                    // Browsing the exact file can redirect to the loser's durable rooted URL.
                    let browse = get(&client, "/browse/docs/a-b.md").await?;
                    assert_eq!(browse.status(), StatusCode::FOUND);
                    assert_eq!(
                        browse.headers()[header::LOCATION],
                        format!("/p/docs/{}", loser.id)
                    );

                    let winner = &snapshot.by_path()[&RootedPath {
                        root: RootName::PRIMARY,
                        path: TreePath::require("a b.md")?,
                    }];
                    assert!(winner.url().is_some());
                    Ok(())
                },
            )
        },
    )
}
