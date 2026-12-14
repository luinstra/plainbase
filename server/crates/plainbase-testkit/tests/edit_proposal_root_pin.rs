//! Edit proposals resolve page identity through explicit root pins or durable bare-ID claims.

pub mod support;

use std::{fs, sync::Arc};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::root::{HistoryMode, RootName, RootedPath};
use plainbase_domain::service::{AbsenceClassifier, PageRootResolver};
use plainbase_testkit::write_page;
use tower::ServiceExt;

use support::ambiguous_id_map::AmbiguousIdMap;
use support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use support::rest::BoxError;
use support::rest_auth::primitive_content;
use support::rest_module::rest_module_client;
use support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};

const ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/edit-proposal-root-pin/original.md"
));
const PROPOSED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/edit-proposal-root-pin/proposed.md"
));

fn two_roots(
    options: MultiRootRestOptions,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let parent = tempfile::Builder::new()
        .prefix("pb-editproposal")
        .tempdir()?;
    let main = parent.path().join("main-root");
    let notes = parent.path().join("notes-root");
    fs::create_dir(&main)?;
    fs::create_dir(&notes)?;
    write_page(&main, "a.md", ORIGINAL)?;
    let mut harness = MultiRootRestHarness::new(vec![
        test_root("docs", &main, true, HistoryMode::Off)?,
        test_root("notes", &notes, true, HistoryMode::Off)?,
    ])?;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let client = rest_module_client(harness.boot(options)?)?;
        runtime().block_on(block(client, &harness))
    }));
    finish_rest_fixture(outcome, [harness.close()])
}

async fn propose_edit(
    client: Router,
    harness: &MultiRootRestHarness,
    root: Option<&str>,
) -> Result<Response, BoxError> {
    let snapshot = harness.builder().current();
    let target = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("a.md")?,
    };
    let base = &snapshot
        .by_path()
        .get(&target)
        .ok_or("missing fixture page")?
        .content_hash;
    let root_field = root.map_or_else(String::new, |root| format!(r#""root":"{root}","#));
    let proposed = serde_json::to_string(PROPOSED)?;
    let body = format!(
        r#"{{"operation":"edit","page_id":"{ID}",{root_field}"base_hash":"{base}","proposed_content":{proposed},"rationale":"r"}}"#,
    );
    let request = Request::post("/api/v1/changes")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))?;
    Ok(request_watchdog(client.oneshot(request), REQUEST_DEADLINE).await??)
}

async fn code(response: Response) -> Result<String, BoxError> {
    let bytes =
        request_watchdog(to_bytes(response.into_body(), usize::MAX), REQUEST_DEADLINE).await??;
    let text = plainbase_domain::compat::decode_to_string(&bytes);
    Ok(primitive_content(text.as_bytes(), &["error"], "code")?)
}

#[test]
fn edit_proposal_root_docs_holds_it_proceeds_201_created() -> Result<(), BoxError> {
    two_roots(MultiRootRestOptions::default(), async |client, harness| {
        let response = propose_edit(client, harness, Some("docs")).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        Ok(())
    })
}

#[test]
fn edit_proposal_root_notes_does_not_hold_the_id_stale_base_durable_validated_after_check_edit()
-> Result<(), BoxError> {
    two_roots(MultiRootRestOptions::default(), async |client, harness| {
        // The pin passes the edit policy before the resolver checks the durable owner.
        let response = propose_edit(client, harness, Some("notes")).await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(code(response).await?, "stale_base");
        Ok(())
    })
}

#[test]
fn omitting_root_resolves_id_map_first_and_proceeds_201() -> Result<(), BoxError> {
    two_roots(MultiRootRestOptions::default(), async |client, harness| {
        assert_eq!(
            propose_edit(client, harness, None).await?.status(),
            StatusCode::CREATED
        );
        Ok(())
    })
}

#[test]
fn a_fake_ambiguous_id_with_no_root_409_ambiguous_page_id() -> Result<(), BoxError> {
    let id = PageId::require(ID)?;
    let notes = RootName::require("notes")?;
    let fake = move |index: &plainbase_testkit::IndexHarness| {
        Arc::new(AmbiguousIdMap::new(
            index.id_map.clone(),
            id,
            vec![RootName::PRIMARY, notes.clone()],
            Vec::new(),
        ))
    };
    let options = MultiRootRestOptions {
        resolver_factory: Some(Box::new({
            let fake = fake.clone();
            move |index| {
                Arc::new(PageRootResolver::new(
                    fake(index),
                    index.root_registry.clone(),
                    index.policies.clone(),
                ))
            }
        })),
        absence_factory: Some(Box::new(move |index| {
            Arc::new(AbsenceClassifier::new(fake(index), index.policies.clone()))
        })),
        ..MultiRootRestOptions::default()
    };
    two_roots(options, async |client, harness| {
        let response = propose_edit(client, harness, None).await?;
        assert_eq!(
            response.status(),
            StatusCode::CONFLICT,
            "no pin leaves the id ambiguous"
        );
        // Ambiguity uses the same nested error envelope as every REST error.
        assert_eq!(code(response).await?, "ambiguous_page_id");
        Ok(())
    })
}
