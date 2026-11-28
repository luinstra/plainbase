//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ReadGoldenTest.kt`.
//!
//! The read goldens pin parsed JSON trees shared by REST and MCP. The blocked-scheme fixture
//! lives in its own root so renderer goldens for the demo corpus stay independent.

use std::fmt::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};

use axum::Router;
use http::{Method, StatusCode};
use plainbase_domain::{
    content::TreePath,
    page::PageId,
    repository::Supersession,
    root::{RootName, RootedPath},
};
use plainbase_protocol::JsonTree;
use plainbase_testkit::write_page;
use sha2::{Digest, Sha256};

use crate::rest_golden::{golden_with_hash, request, response_json};
use crate::support::liveness::runtime;
use crate::support::rest::{BoxError, RestHarness, TestRouteOptions};
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::finish_rest_fixture;

pub const BROKEN_ID: &str = "0197c000-0000-7000-8000-00000000b00c";
pub const CLEAN_ID: &str = "0197c000-0000-7000-8000-00000000c1ea";

// Two unresolved links and one broken anchor share a page with a working link and anchor.
// The real Intro heading lets the same-page control resolve.
pub const BROKEN_SOURCE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/read-golden/broken.md"
));
const CLEAN_SOURCE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/read-golden/clean.md"
));
const BROKEN_GOLDEN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/read-golden/validate-links-broken.json"
));
const CLEAN_GOLDEN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/read-golden/validate-links-clean.json"
));
const METADATA_GOLDEN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/read-golden/page-metadata.json"
));

pub fn with_corpus(
    block: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-read-golden")
        .tempdir()?;
    let corpus = [
        ("broken.md", BROKEN_SOURCE, BROKEN_ID),
        ("clean.md", CLEAN_SOURCE, CLEAN_ID),
    ];
    assert_eq!(corpus.len(), 2);
    for (path, source, _) in corpus {
        write_page(root.path(), path, source)?;
    }
    let (harness, parts) = RestHarness::new(
        root.path(),
        |id_map| {
            for (path, _, id) in corpus {
                let target = RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require(path)?,
                };
                id_map.bind(&target, PageId::require(id)?, false, &Supersession::none())?;
            }
            Ok(())
        },
        TestRouteOptions::default(),
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(parts)?;
        runtime().block_on(block(client))
    }));
    // Close the index after request work joins and while the temporary content still exists.
    finish_rest_fixture(outcome, [harness.close()])
}

/// Recompute the golden's hash independently over the verbatim UTF-8 fixture bytes.
pub fn content_hash_of(source: &str) -> String {
    let mut hash = String::from("sha256:");
    for byte in Sha256::digest(source.as_bytes()) {
        write!(hash, "{byte:02x}").expect("formatting a byte into a String cannot fail");
    }
    hash
}

#[test]
fn validate_links_broken_json_the_pinned_2_unresolved_1_broken_anchor_gate_master_2_6_acceptance_3()
-> Result<(), BoxError> {
    with_corpus(async |client| {
        let path = format!("/api/v1/pages/{BROKEN_ID}/validate-links");
        let response = request(&client, Method::GET, &path).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response_json(response).await?,
            JsonTree::parse(BROKEN_GOLDEN)?
        );
        Ok(())
    })
}

#[test]
fn validate_links_clean_json_a_page_whose_every_link_anchor_resolves_reports_broken()
-> Result<(), BoxError> {
    with_corpus(async |client| {
        let path = format!("/api/v1/pages/{CLEAN_ID}/validate-links");
        let response = request(&client, Method::GET, &path).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response_json(response).await?,
            JsonTree::parse(CLEAN_GOLDEN)?
        );
        Ok(())
    })
}

#[test]
fn page_metadata_json_a_get_page_metadata_projection_id_path_url_content_hash_commit_title_headings()
-> Result<(), BoxError> {
    with_corpus(async |client| {
        let path = format!("/api/v1/pages/{BROKEN_ID}/metadata");
        let response = request(&client, Method::GET, &path).await?;
        assert_eq!(response.status(), StatusCode::OK);
        // The golden derives its expected hash directly from the verbatim source used by the index.
        let expected = golden_with_hash(METADATA_GOLDEN, &content_hash_of(BROKEN_SOURCE))?;
        assert_eq!(response_json(response).await?, expected);
        Ok(())
    })
}
