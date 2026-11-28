//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/VerbatimMarkdownTest.kt`.
//!
//! Proposals hash the same raw bytes the agent reads, including frontmatter, BOM and CRLF.

use http::{Method, StatusCode};
use plainbase_testkit::{with_temp_tree, write_page};

use super::read_golden::content_hash_of;
use super::rest_golden::{field, primitive_content, request, response_json};
use super::snapshot_coherence::with_rest;
use crate::support::rest::BoxError;

const CRLF: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/verbatim-markdown/crlf.json"
));

#[test]
fn markdown_round_trips_a_bom_crlf_file_verbatim_and_content_hash_covers_the_raw_bytes()
-> Result<(), BoxError> {
    let [text]: [String; 1] = serde_json::from_str(CRLF)?;
    // JSON escapes keep the fixture's CRLF independent of Git checkout line endings.
    let markdown = format!("\u{feff}{text}");
    with_temp_tree(
        |root| Ok(write_page(root, "crlf.md", &markdown)?),
        |root| {
            with_rest(root, async |client| {
                let response =
                    request(&client, Method::GET, "/api/v1/pages/by-path/docs/crlf").await?;
                assert_eq!(response.status(), StatusCode::OK);
                let body = response_json(response).await?;
                assert_eq!(primitive_content(field(&body, "markdown")?)?, markdown);
                assert_eq!(
                    primitive_content(field(&body, "content_hash")?)?,
                    content_hash_of(&markdown)
                );
                assert_eq!(primitive_content(field(&body, "title")?)?, "CRLF Page");
                Ok(())
            })
        },
    )
}
