//! Bare page IDs fail closed when live and retired root claims cannot be resolved uniquely.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::request::Builder;
use http::{Request, StatusCode, header};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::Supersession;
use plainbase_domain::root::{HistoryMode, RootName, RootedPath};
use plainbase_domain::service::{IdProvider, UuidV7IdProvider};
use plainbase_testkit::write_page;
use serde_json::value::RawValue;
use tower::ServiceExt;

use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use crate::support::rest::BoxError;
use crate::support::rest_auth::primitive_content;
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};

const ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const LIVE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/bare-arm-fail-closed/live.md"
));
const EDIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/bare-arm-fail-closed/edit.md"
));
const BARE_PROPOSAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/bare-arm-fail-closed/bare-proposal.json"
));
const PINNED_PROPOSAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/bare-arm-fail-closed/pinned-proposal.json"
));
const ACCEPTS: [Option<&str>; 2] = [None, Some("text/markdown")];

// A foreign registered tombstone does not block a root-scoped bind, but makes a bare read
// ambiguous beside a live claim. Detached tombstones are filtered out by the resolver.
fn fail_closed(
    seed_notes_live: bool,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness, PageId) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let parent = tempfile::Builder::new()
        .prefix("pb-fail-closed")
        .tempdir()?;
    let notes = parent.path().join("notes-root");
    let main = parent.path().join("main-root");
    fs::create_dir(&notes)?;
    fs::create_dir(&main)?;
    if seed_notes_live {
        write_page(&notes, "live.md", LIVE)?;
    }
    // Registry rank deliberately disagrees with lexical order.
    let mut harness = MultiRootRestHarness::new(vec![
        test_root("notes", &notes, true, HistoryMode::Off)?,
        test_root("docs", &main, true, HistoryMode::Off)?,
    ])?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let parts = harness.boot(MultiRootRestOptions::default())?;
        let client = rest_module_client(parts)?;
        runtime().block_on(block(client, &harness, PageId::require(ID)?))
    }));
    // Request work joins before either database closes or the content roots are removed.
    finish_rest_fixture(outcome, [harness.close()])
}

fn registered_tombstone(
    harness: &MultiRootRestHarness,
    name: &str,
    path: &str,
    id: PageId,
) -> Result<(), BoxError> {
    let root = RootName::require(name)?;
    if harness.registry().by_name(&root).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("'{name}' must be REGISTERED for a registered tombstone"),
        )
        .into());
    }
    let target = RootedPath {
        root,
        path: TreePath::require(path)?,
    };
    harness
        .id_map()
        .bind(&target, id, false, &Supersession::none())?;
    // Exercise real displacement through the public bind path.
    harness.id_map().bind(
        &target,
        UuidV7IdProvider.next(),
        false,
        &Supersession::none(),
    )?;
    if harness.id_map().retired_at(&target.root, id)?.is_none() {
        return Err(io::Error::other(format!("expected '{id}' tombstoned in '{name}'")).into());
    }
    Ok(())
}

async fn request(client: &Router, request: Builder, body: Body) -> Result<Response, BoxError> {
    // An in-process request returns the first response without following redirects.
    Ok(request_watchdog(
        client.clone().oneshot(request.body(body)?),
        REQUEST_DEADLINE,
    )
    .await??)
}

async fn get(client: &Router, uri: &str, accept: Option<&str>) -> Result<Response, BoxError> {
    let mut builder = Request::get(uri);
    if let Some(accept) = accept {
        builder = builder.header(header::ACCEPT, accept);
    }
    request(client, builder, Body::empty()).await
}

async fn propose_edit(client: &Router, fixture: &'static str) -> Result<Response, BoxError> {
    request(
        client,
        Request::post("/api/v1/changes").header(header::CONTENT_TYPE, "application/json"),
        Body::from(fixture.strip_suffix('\n').unwrap_or(fixture)),
    )
    .await
}

async fn put_edit(client: &Router, uri: &str, zero_hash: &str) -> Result<Response, BoxError> {
    request(
        client,
        Request::put(uri)
            .header(header::CONTENT_TYPE, "text/markdown")
            .header(header::IF_MATCH, format!("\"{zero_hash}\"")),
        Body::from(EDIT),
    )
    .await
}

async fn body_text(response: Response) -> Result<String, BoxError> {
    let bytes =
        request_watchdog(to_bytes(response.into_body(), usize::MAX), REQUEST_DEADLINE).await??;
    Ok(compat::decode_to_string(&bytes))
}

fn error_code(body: &str) -> Result<String, BoxError> {
    Ok(primitive_content(body.as_bytes(), &["error"], "code")?)
}

fn error_message(body: &str) -> Result<String, BoxError> {
    Ok(primitive_content(body.as_bytes(), &["error"], "message")?)
}

fn candidates(body: &str, field: &'static str) -> Result<Vec<String>, BoxError> {
    let envelope: BTreeMap<String, &RawValue> = serde_json::from_str(body)?;
    let error: BTreeMap<String, &RawValue> =
        serde_json::from_str(envelope.get("error").ok_or("missing error")?.get())?;
    let candidates: Vec<&RawValue> =
        serde_json::from_str(error.get("candidates").ok_or("missing candidates")?.get())?;
    candidates
        .into_iter()
        .map(|candidate| Ok(primitive_content(candidate.get().as_bytes(), &[], field)?))
        .collect()
}

#[test]
fn r31_a_single_registered_tombstone_no_live_bare_p_410_bare_rest_read_404_bare_propose_stale_base()
-> Result<(), BoxError> {
    fail_closed(false, async |client, harness, id| {
        registered_tombstone(harness, "docs", "guides/gone.md", id)?;

        // The permalink names the last-known path even with no live claimant.
        for accept in ACCEPTS {
            let response = get(&client, &format!("/p/{ID}"), accept).await?;
            assert_eq!(response.status(), StatusCode::GONE);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            assert!(body_text(response).await?.contains("guides/gone.md"));
        }

        let read = get(&client, &format!("/api/v1/pages/{ID}"), None).await?;
        assert_eq!(read.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_code(&body_text(read).await?)?, "page_not_found");

        let proposal = propose_edit(&client, BARE_PROPOSAL).await?;
        assert_eq!(proposal.status(), StatusCode::BAD_REQUEST);
        assert_eq!(error_code(&body_text(proposal).await?)?, "stale_base");
        Ok(())
    })
}

#[test]
fn r31_two_registered_tombstones_no_live_bare_p_300_disambiguating_which_tombstone_d7_rank_order()
-> Result<(), BoxError> {
    fail_closed(false, async |client, harness, id| {
        // Insertion order and lexical order both start with docs, opposite registry rank.
        registered_tombstone(harness, "docs", "m/gone.md", id)?;
        registered_tombstone(harness, "notes", "n/gone.md", id)?;

        for accept in ACCEPTS {
            let response = get(&client, &format!("/p/{ID}"), accept).await?;
            assert_eq!(response.status(), StatusCode::MULTIPLE_CHOICES);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let body = body_text(response).await?;
            assert_eq!(candidates(&body, "root")?, ["notes", "docs"]);
            assert_eq!(
                candidates(&body, "url")?,
                [format!("/p/notes/{ID}"), format!("/p/docs/{ID}")]
            );
        }
        Ok(())
    })
}

#[test]
fn r20_r21_r22_r22b_live_in_notes_a_registered_tombstone_in_main_the_fail_closed_mixed_arms()
-> Result<(), BoxError> {
    fail_closed(true, async |client, harness, id| {
        registered_tombstone(harness, "docs", "m/gone.md", id)?;
        let bare_page = format!("/api/v1/pages/{ID}");
        let pinned_page = format!("{bare_page}?root=notes");

        for accept in ACCEPTS {
            let response = get(&client, &format!("/p/{ID}"), accept).await?;
            assert_eq!(response.status(), StatusCode::MULTIPLE_CHOICES);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let body = body_text(response).await?;
            assert_eq!(candidates(&body, "root")?, ["notes", "docs"]);
            let message = error_message(&body)?;
            // A multiple-choice response must leave other surfaces' statuses unspecified.
            assert!(
                message.contains("some candidate roots have retired this id"),
                "{message}"
            );
            assert!(!message.contains("410"), "{message}");
        }

        for accept in ACCEPTS {
            let response = get(&client, &bare_page, accept).await?;
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body = body_text(response).await?;
            assert_eq!(error_code(&body)?, "ambiguous_page_id");
            assert_eq!(candidates(&body, "root")?, ["notes", "docs"]);
        }
        let pinned = get(&client, &pinned_page, Some("text/markdown")).await?;
        assert_eq!(pinned.status(), StatusCode::OK);
        assert!(body_text(pinned).await?.contains("# Live"));

        let zero_hash = format!("sha256:{}", "0".repeat(64));
        let bare = put_edit(&client, &bare_page, &zero_hash).await?;
        assert_eq!(bare.status(), StatusCode::CONFLICT);
        assert_eq!(error_code(&body_text(bare).await?)?, "ambiguous_page_id");
        // The pin lets the stale compare-and-swap reach the real page in notes.
        let pinned = put_edit(&client, &pinned_page, &zero_hash).await?;
        assert_eq!(error_code(&body_text(pinned).await?)?, "conflict");

        let bare = propose_edit(&client, BARE_PROPOSAL).await?;
        assert_eq!(bare.status(), StatusCode::CONFLICT);
        let body = body_text(bare).await?;
        assert_eq!(error_code(&body)?, "ambiguous_page_id");
        let message = error_message(&body)?;
        assert!(
            message.contains("\"root\" field in your request body"),
            "{message}"
        );

        // The body pin also bypasses ambiguity so the submitted base can be checked in notes.
        let pinned = propose_edit(&client, PINNED_PROPOSAL).await?;
        assert_ne!(pinned.status(), StatusCode::CONFLICT);
        Ok(())
    })
}
