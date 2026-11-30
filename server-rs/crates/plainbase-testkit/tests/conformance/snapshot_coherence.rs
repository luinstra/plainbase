//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SnapshotCoherenceTest.kt`.
//!
//! Page payloads and their citations come from one published snapshot. Mixing a fresh disk
//! hash with HTML from an older snapshot would identify content the reader never received. Assets stay live.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use axum::Router;
use http::{Method, StatusCode};
use plainbase_testkit::{with_temp_tree, write_page};

use super::read_golden::content_hash_of;
use super::rest_golden::{field, primitive_content, request, response_json};
use crate::support::liveness::runtime;
use crate::support::rest::{BoxError, RestHarness, TestRouteOptions};
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::finish_rest_fixture;

const ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/snapshot-coherence/original.md"
));
const EDITED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/snapshot-coherence/edited.md"
));

pub(super) fn with_rest(
    root: &Path,
    block: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let (harness, parts) = RestHarness::new(root, |_| Ok(()), TestRouteOptions::default())?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(parts)?;
        runtime().block_on(block(client))
    }));
    finish_rest_fixture(outcome, [harness.close()])
}

#[test]
fn an_on_disk_edit_after_the_index_build_changes_nothing_until_rescan_markdown_html_and_hash_stay_matched()
-> Result<(), BoxError> {
    with_temp_tree(
        |root| Ok(write_page(root, "coherent.md", ORIGINAL)?),
        |root| {
            with_rest(root, async |client| {
                let before = response_json(
                    request(&client, Method::GET, "/api/v1/pages/by-path/docs/coherent").await?,
                )
                .await?;
                let id = primitive_content(field(&before, "id")?)?;
                let page_url = format!("/api/v1/pages/{id}");
                let html_url = format!("{page_url}/html");
                let original_hash = content_hash_of(ORIGINAL);
                let edited_hash = content_hash_of(EDITED);

                // Bypass the server so the new bytes are on disk while the published world is still old.
                write_page(root, "coherent.md", EDITED)?;

                let page = response_json(request(&client, Method::GET, &page_url).await?).await?;
                assert_eq!(primitive_content(field(&page, "markdown")?)?, ORIGINAL);
                assert_eq!(
                    primitive_content(field(&page, "content_hash")?)?,
                    original_hash
                );
                assert_eq!(
                    primitive_content(field(field(&page, "citation")?, "content_hash")?)?,
                    original_hash
                );

                let html = response_json(request(&client, Method::GET, &html_url).await?).await?;
                assert!(primitive_content(field(&html, "html")?)?.contains("Original body."));
                assert_eq!(
                    primitive_content(field(&html, "content_hash")?)?,
                    original_hash
                );
                assert_eq!(
                    primitive_content(field(field(&html, "citation")?, "content_hash")?)?,
                    original_hash
                );

                // The synchronous rescan publishes one new world for both endpoints.
                assert_eq!(
                    request(&client, Method::POST, "/api/v1/admin/rescan")
                        .await?
                        .status(),
                    StatusCode::OK
                );
                let rescanned =
                    response_json(request(&client, Method::GET, &page_url).await?).await?;
                assert_eq!(primitive_content(field(&rescanned, "markdown")?)?, EDITED);
                assert_eq!(
                    primitive_content(field(&rescanned, "content_hash")?)?,
                    edited_hash
                );

                let rescanned_html =
                    response_json(request(&client, Method::GET, &html_url).await?).await?;
                assert!(
                    primitive_content(field(&rescanned_html, "html")?)?.contains("Edited body")
                );
                assert_eq!(
                    primitive_content(field(&rescanned_html, "content_hash")?)?,
                    edited_hash
                );
                Ok(())
            })
        },
    )
}
