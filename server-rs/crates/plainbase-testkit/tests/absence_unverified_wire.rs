//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AbsenceUnverifiedWireTest.kt`.
//!
//! A root probe can succeed after a mount is replaced, even while the real corpus is missing.
//! The composed routes use the durable index to distinguish an unknown ID from an unreadable
//! binding, a root outage, and an absence that was proven.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode, header};
use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{RetirementRepository, Supersession};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingRef, RootName, RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::{Map, Value};
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::{body_as_text, primitive_content};
use support::rest::{BoxError, RestHarness, TestRouteOptions, live_path_of, rest_test};
use support::rest_module::rest_module_client;

const DOC_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const DOC_PATH: &str = "doc.md";
const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/absence-unverified-wire/doc.md"
));
const MATERIALIZED_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/absence-unverified-wire/materialized.md"
));

async fn get(client: &Router, path: &str) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(Request::get(path).body(Body::empty())?)
        .await?)
}

async fn json_object(response: Response) -> Result<Map<String, Value>, BoxError> {
    let text = if response.headers().contains_key(header::CONTENT_TYPE) {
        body_as_text(response).await?
    } else {
        kt::decode_to_string(&to_bytes(response.into_body(), usize::MAX).await?)
    };
    Ok(serde_json::from_str(&text)?)
}

async fn error(response: Response) -> Result<Map<String, Value>, BoxError> {
    match json_object(response).await?.remove("error") {
        Some(Value::Object(error)) => Ok(error),
        _ => Err("expected an error object".into()),
    }
}

async fn code(response: Response) -> Result<String, BoxError> {
    Ok(primitive_content(&error(response).await?["code"]).into_owned())
}

/// Index the corpus before removing its file so a later scan can leave its durable binding in limbo.
fn limboed(
    block: impl AsyncFnOnce(Router, &RestHarness, &Path) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let rooted_id = RootedPageId {
        root: RootName::PRIMARY,
        id: PageId::require(DOC_ID)?,
    };
    let doc_path = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require(DOC_PATH)?,
    };
    with_temp_tree(
        |root| Ok(write_page(root, DOC_PATH, PAGE)?),
        |root| {
            rest_test(
                root,
                |id_map| {
                    id_map.bind(&doc_path, rooted_id.id, false, &Supersession::none())?;
                    Ok(())
                },
                TestRouteOptions::default(),
                rest_module_client,
                async |client, harness| {
                    assert!(
                        harness
                            .index
                            .builder
                            .current()
                            .page_at(&rooted_id)
                            .is_some()
                    );
                    fs::remove_file(root.join(DOC_PATH))?;
                    harness.index.builder.rebuild()?;
                    block(client, harness, root).await
                },
            )
        },
    )
}

#[test]
fn a_read_for_an_indexed_page_whose_bytes_are_unavailable_is_503_absence_unverified_never_404()
-> Result<(), BoxError> {
    limboed(async |client, harness, _| {
        let id = PageId::require(DOC_ID)?;
        let rooted_id = RootedPageId {
            root: RootName::PRIMARY,
            id,
        };
        assert!(
            harness
                .index
                .builder
                .current()
                .page_at(&rooted_id)
                .is_none(),
            "the page left the snapshot"
        );
        assert_eq!(
            live_path_of(harness.index.id_map.as_ref(), id)?,
            Some(RootedPath {
                root: RootName::PRIMARY,
                path: TreePath::require(DOC_PATH)?,
            }),
            "the durable index still binds the page"
        );

        let response = get(&client, &format!("/api/v1/pages/{DOC_ID}")).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let retry_after = response.headers().get(header::RETRY_AFTER).cloned();
        assert_eq!(code(response).await?, "absence_unverified");
        assert_eq!(
            retry_after.as_ref().and_then(|value| value.to_str().ok()),
            Some("30"),
            "limbo can heal without an operator"
        );
        Ok(())
    })
}

#[test]
fn absence_unverified_is_not_root_unavailable_two_503s_two_facts_two_remedies()
-> Result<(), BoxError> {
    limboed(async |client, harness, _| {
        let url = format!("/api/v1/pages/{DOC_ID}");
        let limbo = get(&client, &url).await?;
        assert_eq!(limbo.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = error(limbo).await?;
        assert_eq!(primitive_content(&body["code"]), "absence_unverified");
        assert!(
            harness
                .index
                .availability
                .current()
                .is_available(&RootName::PRIMARY),
            "the operator should not be sent to remount a healthy root"
        );
        // Primitive content is always a string, including the text "null" for JSON null.
        let _ = primitive_content(&body["message"]);

        // The same missing bytes need a different recovery when the root itself goes down.
        harness
            .index
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);
        let down = get(&client, &url).await?;
        assert_eq!(down.status(), StatusCode::SERVICE_UNAVAILABLE);
        let retry_after = down.headers().get(header::RETRY_AFTER).cloned();
        assert_eq!(code(down).await?, "root_unavailable");
        assert_eq!(
            retry_after.as_ref().and_then(|value| value.to_str().ok()),
            Some("300"),
            "root recovery waits for an operator restart"
        );
        Ok(())
    })
}

#[test]
fn an_id_the_index_does_not_bind_is_still_an_honest_404_the_classifier_narrows_the_404_it_does_not_abolish_it()
-> Result<(), BoxError> {
    limboed(async |client, _, _| {
        let unknown = get(
            &client,
            "/api/v1/pages/0190aaaa-bbbb-7ccc-8ddd-00000000dead",
        )
        .await?;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        assert_eq!(code(unknown).await?, "page_not_found");
        Ok(())
    })
}

#[test]
fn the_permalink_of_a_limbo_page_is_503_not_the_404_that_tells_an_agent_its_citation_was_never_real()
-> Result<(), BoxError> {
    limboed(async |client, _, _| {
        let response = get(&client, &format!("/p/{DOC_ID}")).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(code(response).await?, "absence_unverified");
        Ok(())
    })
}

#[test]
fn a_retired_permalink_is_an_uncached_410_and_same_root_reappearance_reclaims_it_as_a_302()
-> Result<(), BoxError> {
    limboed(async |client, harness, root| {
        let retirements = &harness.index.retirements;
        // Only proven absence can name where the page lived and return a reversible 410.
        // An operator's proof does not infer absence from a scan, so there are no scan witnesses.
        let proof = AbsenceProof::accepted(
            RootName::PRIMARY,
            AcceptedSource::Operator,
            retirements.observation(&RootName::PRIMARY)?,
            retirements.binding_epoch(&RootName::PRIMARY)?,
            IndexSet::from([BindingRef {
                path: TreePath::require(DOC_PATH)?,
                id: PageId::require(DOC_ID)?,
            }]),
        )?;
        retirements.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;

        // In-process requests leave redirects visible, like the redirect-disabled client.
        let url = format!("/p/docs/{DOC_ID}");
        let response = get(&client, &url).await?;
        assert_eq!(response.status(), StatusCode::GONE);
        let cache_control = response.headers().get(header::CACHE_CONTROL).cloned();
        let body = error(response).await?;
        assert_eq!(primitive_content(&body["code"]), "page_retired");
        assert_eq!(
            cache_control.as_ref().and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
        assert!(
            primitive_content(&body["message"]).contains("doc.md"),
            "the last known path explains what happened"
        );

        write_page(root, DOC_PATH, MATERIALIZED_PAGE)?;
        harness.index.builder.rebuild()?;
        assert_eq!(get(&client, &url).await?.status(), StatusCode::FOUND);
        Ok(())
    })
}

#[test]
fn limbo_self_heals_on_reappearance_the_503_becomes_a_200_with_no_operator_action_and_no_code_run()
-> Result<(), BoxError> {
    limboed(async |client, harness, root| {
        let url = format!("/api/v1/pages/{DOC_ID}");
        assert_eq!(
            get(&client, &url).await?.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        // A new witness clears derived limbo without a restart or reconciliation.
        write_page(root, DOC_PATH, PAGE)?;
        harness.index.builder.rebuild()?;

        let healed = get(&client, &url).await?;
        assert_eq!(healed.status(), StatusCode::OK);
        assert_eq!(primitive_content(&json_object(healed).await?["id"]), DOC_ID);
        assert_eq!(harness.index.limbo.count(&RootName::PRIMARY), 0);
        Ok(())
    })
}

#[test]
fn healthz_reports_the_per_root_limbo_count_on_a_root_that_is_otherwise_perfectly_healthy()
-> Result<(), BoxError> {
    limboed(async |client, harness, root| {
        async fn only_root(client: &Router) -> Result<Map<String, Value>, BoxError> {
            let health = json_object(get(client, "/healthz").await?).await?;
            let Some([Value::Object(root)]) = health["roots"].as_array().map(Vec::as_slice) else {
                return Err("expected one root object".into());
            };
            Ok(root.clone())
        }

        let main = only_root(&client).await?;
        // One unknown page on an available root is the whole diagnosis.
        assert_eq!(primitive_content(&main["available"]), "true");
        assert_eq!(primitive_content(&main["limbo"]), "1");

        write_page(root, DOC_PATH, PAGE)?;
        harness.index.builder.rebuild()?;
        assert_eq!(primitive_content(&only_root(&client).await?["limbo"]), "0");
        assert_eq!(harness.index.limbo.count(&RootName::PRIMARY), 0);
        Ok(())
    })
}
