//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ReadAuthzRouteTest.kt`.
//!
//! The default auth-off smoke path permits every read. These cases use the real enforced
//! facade policy so a denial can demonstrate that the route does not disclose existence.
//! Once authorized, metadata and link validation share the bare page route's invalid-ID and
//! unknown-page outcomes. Each suffix has its own response shape, and the bare route serves
//! the verbatim file.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode, header, request::Builder};
use plainbase_domain::{
    page::PageId,
    principal::{Agent, Principal},
    repository::AgentMode,
    root::{RootName, RootedPageId},
};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
use serde_json::Value;
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::body_as_text;
use support::rest::{BoxError, TestRouteOptions, fixed_principal, test_route_context};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

// Frontmatter, a link target, and a fence make this a witness for the whole verbatim file.
pub const DOC_SOURCE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/read-authz-route/doc.md"
));
// A canonical UUIDv7 that was never indexed gives a denied request an absent page to probe.
pub const ABSENT_ID: &str = "0197dead-beef-7000-8000-000000000abc";

pub fn with_app<T>(
    enforced: bool,
    principal: Option<Principal>,
    seed_agent_mode: Option<AgentMode>,
    run: impl AsyncFnOnce(Router, &IndexHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", DOC_SOURCE)?),
        |root| {
            let search_root = tempfile::Builder::new()
                .prefix("read-authz-search")
                .tempdir()?;
            let harness = IndexHarness::new(root)?;
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                harness.builder.rebuild()?;
                let resolved = match seed_agent_mode {
                    Some(mode) => Principal::Agent(Agent {
                        token_id: harness.api_tokens.mint("ci", mode, None)?.id,
                    }),
                    None => principal.unwrap_or(Principal::Anonymous),
                };
                // The route uses a real FTS provider with an independently owned temporary search DB.
                let search_db = Arc::new(SearchDb::new(&search_root.path().join("search.db"))?);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let parts = test_route_context(
                        &harness,
                        Arc::new(Fts5SearchProvider::new(search_db.clone())),
                        TestRouteOptions {
                            enforced,
                            extract: Some(Box::new(fixed_principal(resolved))),
                            ..TestRouteOptions::default()
                        },
                    )?;
                    let client = rest_module_client(parts)?;
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?
                        .block_on(run(client, &harness))
                }));
                finish_rest_fixture(result, [search_db.close().map_err(Into::into)])
            }));
            // Join the request runtime before closing the index or removing either temporary tree.
            finish_rest_fixture(outcome, [harness.close()])
        },
    )
}

pub async fn doc_id(client: &Router) -> Result<String, BoxError> {
    let response = get(client, Request::get("/api/v1/pages/by-path/docs/doc")).await?;
    let body = json_body(response).await?;
    Ok(body["id"]
        .as_str()
        .ok_or("expected a page ID from the by-path read")?
        .to_owned())
}

async fn get(client: &Router, request: Builder) -> Result<Response, BoxError> {
    Ok(client.clone().oneshot(request.body(Body::empty())?).await?)
}

async fn json_body(response: Response) -> Result<Value, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn snapshot_doc_id(harness: &IndexHarness) -> Result<String, BoxError> {
    let snapshot = harness.builder.current();
    let [page] = snapshot.pages() else {
        return Err("expected exactly one indexed document".into());
    };
    Ok(page.id.value())
}

fn read_suffixes() -> Result<[&'static str; 2], BoxError> {
    Ok(serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/read-authz-route/suffixes.json"
    )))?)
}

#[test]
fn enforced_markdown_reads_deny_anonymous_present_and_absent_pages_before_validators_on_every_document_surface()
-> Result<(), BoxError> {
    with_app(
        true,
        Some(Principal::Anonymous),
        None,
        async |client, harness| {
            let id = snapshot_doc_id(harness)?;
            let validator = format!("\"sha256:{}\"", "0".repeat(64));
            for path in [
                format!("/api/v1/pages/{id}"),
                format!("/api/v1/pages/{ABSENT_ID}"),
                "/api/v1/pages/by-path/docs/doc".into(),
                "/api/v1/pages/by-path/docs/missing".into(),
                "/docs/doc".into(),
                "/docs/missing".into(),
            ] {
                let response = get(
                    &client,
                    Request::get(&path)
                        .header(header::ACCEPT, "text/markdown")
                        .header(header::IF_NONE_MATCH, &validator),
                )
                .await?;
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
                assert_eq!(
                    json_body(response).await?["error"]["code"],
                    "unauthorized",
                    "{path}"
                );
            }
            Ok(())
        },
    )
}

#[test]
fn an_enforced_read_only_agent_receives_the_same_markdown_source_through_id_by_path_and_canonical_urls()
-> Result<(), BoxError> {
    with_app(true, None, Some(AgentMode::ReadOnly), async |client, _| {
        let id = doc_id(&client).await?;
        for path in [
            format!("/api/v1/pages/{id}"),
            "/api/v1/pages/by-path/docs/doc".into(),
            "/docs/doc".into(),
        ] {
            let response = get(
                &client,
                Request::get(&path).header(header::ACCEPT, "text/markdown"),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert!(
                response.headers()[header::CONTENT_TYPE]
                    .to_str()?
                    .contains("text/markdown"),
                "{path}"
            );
            assert_eq!(body_as_text(response).await?, DOC_SOURCE, "{path}");
        }
        Ok(())
    })
}

#[test]
fn markdown_body_text_uses_the_declared_charset() -> Result<(), BoxError> {
    let source = "# Déploiement 🚀";
    let bytes: Vec<_> = source.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let response = Response::builder()
        .header(header::CONTENT_TYPE, "text/markdown;charset=\"UTF-16LE\"")
        .body(Body::from(bytes))?;
    let text = tokio::runtime::Builder::new_current_thread()
        .build()?
        .block_on(body_as_text(response))?;
    assert_eq!(text, source);
    Ok(())
}

#[test]
fn enforced_permalink_auth_defers_registered_and_unregistered_root_lookup_until_after_check_read()
-> Result<(), BoxError> {
    with_app(
        true,
        Some(Principal::Anonymous),
        None,
        async |client, harness| {
            let id = snapshot_doc_id(harness)?;
            let rooted = get(&client, Request::get(format!("/p/docs/{id}"))).await?;
            let unregistered = get(&client, Request::get(format!("/p/ghost/{id}"))).await?;
            let bare = get(&client, Request::get(format!("/p/{id}"))).await?;

            assert_eq!(rooted.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(unregistered.status(), rooted.status());
            assert_eq!(bare.status(), StatusCode::UNAUTHORIZED);
            Ok(())
        },
    )
}

#[test]
fn enforced_an_unauthorized_suffix_read_denies_present_and_absent_alike_no_existence_leak()
-> Result<(), BoxError> {
    for suffix in read_suffixes()? {
        with_app(
            true,
            Some(Principal::Anonymous),
            None,
            async |client, harness| {
                // An anonymous HTTP read cannot discover the present ID because the same gate denies it.
                let id = snapshot_doc_id(harness)?;
                let present = get(
                    &client,
                    Request::get(format!("/api/v1/pages/{id}/{suffix}")),
                )
                .await?;
                let absent = get(
                    &client,
                    Request::get(format!("/api/v1/pages/{ABSENT_ID}/{suffix}")),
                )
                .await?;

                // A 404 would disclose that the route tried looking up the page before authorizing it.
                assert_eq!(present.status(), absent.status(), "{suffix}");
                assert_eq!(present.status(), StatusCode::UNAUTHORIZED, "{suffix}");
                assert_ne!(present.status(), StatusCode::NOT_FOUND, "{suffix}");
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn enforced_a_read_only_agent_is_allowed_the_suffix_read_200() -> Result<(), BoxError> {
    for suffix in read_suffixes()? {
        with_app(true, None, Some(AgentMode::ReadOnly), async |client, _| {
            let id = doc_id(&client).await?;
            let response = get(
                &client,
                Request::get(format!("/api/v1/pages/{id}/{suffix}")),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::OK, "{suffix}");
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn enforced_an_allowed_suffix_read_of_a_shape_valid_unknown_id_is_404_page_not_found()
-> Result<(), BoxError> {
    for suffix in read_suffixes()? {
        with_app(true, None, Some(AgentMode::ReadOnly), async |client, _| {
            let response = get(
                &client,
                Request::get(format!("/api/v1/pages/{ABSENT_ID}/{suffix}")),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{suffix}");
            assert_eq!(
                json_body(response).await?["error"]["code"],
                "page_not_found",
                "{suffix}"
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn enforced_an_allowed_suffix_read_of_a_malformed_id_is_400_invalid_page_id() -> Result<(), BoxError>
{
    for suffix in read_suffixes()? {
        with_app(true, None, Some(AgentMode::ReadOnly), async |client, _| {
            let response = get(
                &client,
                Request::get(format!("/api/v1/pages/1-1-1-1-1/{suffix}")),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{suffix}");
            assert_eq!(
                json_body(response).await?["error"]["code"],
                "invalid_page_id",
                "{suffix}"
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn read_file_get_id_markdown_is_the_verbatim_file_frontmatter_fence_and_raw_body_markup()
-> Result<(), BoxError> {
    with_app(true, None, Some(AgentMode::ReadOnly), async |client, _| {
        let id = doc_id(&client).await?;
        let response = get(&client, Request::get(format!("/api/v1/pages/{id}"))).await?;
        let body = json_body(response).await?;
        let markdown = body["markdown"]
            .as_str()
            .ok_or("expected a Markdown string")?;

        // The JSON projection preserves both the frontmatter and the original body markup.
        assert!(markdown.starts_with("---"));
        assert!(markdown.contains("title: Doc"));
        assert!(markdown.contains("(/target)"));
        assert!(markdown.contains("```kotlin"));
        Ok(())
    })
}

#[test]
fn get_page_metadata_happy_path_id_path_url_permalink_content_hash_commit_title_headings_headings_document_order()
-> Result<(), BoxError> {
    with_app(
        true,
        None,
        Some(AgentMode::ReadOnly),
        async |client, harness| {
            let id = doc_id(&client).await?;
            let response = get(
                &client,
                Request::get(format!("/api/v1/pages/{id}/metadata")),
            )
            .await?;
            let meta = json_body(response).await?;
            assert_eq!(meta["id"], id);
            assert_eq!(meta["path"], "doc.md");

            // The canonical URL and permalink must agree with the published index.
            let snapshot = harness.builder.current();
            let page = snapshot
                .page_at(&RootedPageId {
                    root: RootName::PRIMARY,
                    id: PageId::require(&id)?,
                })
                .ok_or("expected the document in the published index")?;
            let url = page.url().ok_or("expected a canonical document URL")?;
            assert_eq!(meta["url"], url);
            assert_eq!(meta["permalink"], format!("/p/docs/{id}"));
            assert_eq!(meta["permalink"], page.permalink());
            assert_eq!(meta["title"], "Doc");
            assert!(
                meta["content_hash"]
                    .as_str()
                    .is_some_and(|hash| hash.contains("sha256:"))
            );
            assert!(meta.get("commit").is_some());

            let headings = meta["headings"]
                .as_array()
                .ok_or("expected a headings array")?;
            assert_eq!(headings.len(), 1);
            assert_eq!(headings[0]["id"], "doc");
            Ok(())
        },
    )
}

#[test]
fn routing_precedence_get_id_metadata_id_validate_links_are_not_shadowed_by_get_id()
-> Result<(), BoxError> {
    with_app(true, None, Some(AgentMode::ReadOnly), async |client, _| {
        let id = doc_id(&client).await?;
        // Each suffix has its own projection. A full page response includes Markdown.
        let response = get(
            &client,
            Request::get(format!("/api/v1/pages/{id}/metadata")),
        )
        .await?;
        let meta = json_body(response).await?;
        assert!(meta.get("markdown").is_none());
        assert!(meta["headings"].is_array());

        let response = get(
            &client,
            Request::get(format!("/api/v1/pages/{id}/validate-links")),
        )
        .await?;
        let links = json_body(response).await?;
        assert!(links["broken"].is_array());
        assert!(links.get("markdown").is_none());
        Ok(())
    })
}
