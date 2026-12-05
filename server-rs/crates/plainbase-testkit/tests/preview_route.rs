//! Preview renders a submitted buffer against a private copy of the content tree, using the same
//! write-route harness as asset upload. Preview stays outside the forever wire contract.
//! The live buffer and the indexed page share a renderer. Their output can be compared byte for
//! byte with content independent of the index. Link resolution uses the published snapshot and
//! the decoded buffer folder, so clients can percent-encode slashes in the path query parameter.

use std::borrow::Cow;
use std::path::Path;
use std::{fs, io};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{HeaderValue, Request, StatusCode, header, request};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_testkit::{with_temp_tree, write_page};
use regex::Regex;
use serde_json::{Map, Value};
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_module::rest_module_client;
use support::rest_write::{WriteRestHarness, WriteRestOptions, write_rest_test};

const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const DEPLOY_GUIDE: &str = "guides/deploy-guide.md";

pub fn markdown() -> HeaderValue {
    HeaderValue::from_static("text/markdown")
}

pub async fn obj(response: Response) -> Result<Map<String, Value>, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub async fn error_json(response: Response) -> Result<Map<String, Value>, BoxError> {
    match obj(response).await?.remove("error") {
        Some(Value::Object(error)) => Ok(error),
        _ => Err("response must contain an error object".into()),
    }
}

/// Count regular files to detect writes. File symlinks count without following directory symlinks.
pub fn count_files(root: &Path) -> io::Result<i32> {
    let kind = root.symlink_metadata()?.file_type();
    if kind.is_dir() {
        fs::read_dir(root)?.try_fold(0_i32, |count, entry| {
            Ok(count.wrapping_add(count_files(&entry?.path())?))
        })
    } else {
        Ok(i32::from(
            kind.is_file() || (kind.is_symlink() && root.is_file()),
        ))
    }
}

/// Stream the whole buffer independently of the length the request advertises.
pub fn lying_length_markdown_content(
    request: request::Builder,
    bytes: Vec<u8>,
    advertised_length: u64,
) -> Result<Request<Body>, http::Error> {
    request
        .header(header::CONTENT_TYPE, markdown())
        .header(header::CONTENT_LENGTH, advertised_length)
        .body(Body::from_stream(Body::from(bytes).into_data_stream()))
}

fn bind_page(id_map: &dyn IdMapRepository, path: &str, materialized: bool) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(path)?,
        },
        PageId::require(PAGE_ID)?,
        materialized,
        &Supersession::none(),
    )?;
    Ok(())
}

fn demo_preview(
    seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    write_rest_test(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/demo-docs"
        )),
        seed,
        WriteRestOptions::default(),
        rest_module_client,
        block,
    )
}

async fn preview(client: &Router, uri: &str, body: impl Into<Body>) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(
            Request::post(uri)
                .header(header::CONTENT_TYPE, markdown())
                .body(body.into())?,
        )
        .await?)
}

async fn get_page(client: &Router, suffix: &str) -> Result<Map<String, Value>, BoxError> {
    let request = Request::get(format!("/api/v1/pages/{PAGE_ID}{suffix}")).body(Body::empty())?;
    obj(client.clone().oneshot(request).await?).await
}

fn html(body: &Map<String, Value>) -> Result<&str, BoxError> {
    body.get("html")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing HTML".into())
}

fn primitive_content(value: &Value) -> Cow<'_, str> {
    value
        .as_str()
        .map_or_else(|| Cow::Owned(value.to_string()), Cow::Borrowed)
}

#[test]
fn preview_carries_absolute_occurrence_ranges_for_broken_reference_links_without_changing_source_blocks()
-> Result<(), BoxError> {
    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/broken-reference.md"
    ));
    demo_preview(
        |_| Ok(()),
        async |client, _| {
            let response =
                preview(&client, "/api/v1/preview?path=guides/preview.md", SOURCE).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = obj(response).await?;
            let html = html(&body)?;
            let occurrence = Regex::new(r#"data-pb-link-src="([0-9]+)-([0-9]+)""#)?;
            let captures = occurrence
                .captures(html)
                .ok_or("missing link occurrence range")?;
            let start = captures[1].parse::<usize>()?;
            let end = captures[2].parse::<usize>()?;
            // The BOM, mixed line endings and multibyte text all count toward the wire byte offsets.
            assert_eq!(
                SOURCE.as_bytes().get(start..end),
                Some(b"[first][missing]".as_slice())
            );
            assert!(html.contains("data-pb-src="));
            assert!(html.contains("data-pb-link-target=\"not-present.md\""));
            Ok(())
        },
    )
}

#[test]
fn preview_renders_the_body_allocates_heading_ids_and_escapes_raw_html_c3_sanitization()
-> Result<(), BoxError> {
    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/raw-html.md"
    ));
    demo_preview(
        |_| Ok(()),
        async |client, _| {
            let response = preview(&client, "/api/v1/preview", SOURCE).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = obj(response).await?;
            let html = html(&body)?;
            assert!(html.contains("id=\"hi\""));
            assert!(html.contains("&lt;script&gt;"));
            assert!(!html.contains("<script>"));

            let headings = body["headings"].as_array().ok_or("missing headings")?;
            assert_eq!(headings.len(), 1);
            assert_eq!(headings[0]["id"], "hi");
            assert_eq!(primitive_content(&headings[0]["level"]), "1");
            assert_eq!(headings[0]["text"], "Hi");
            Ok(())
        },
    )
}

#[test]
fn preview_html_is_byte_identical_to_get_html_for_index_independent_content_single_renderer()
-> Result<(), BoxError> {
    const ORIGINAL: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/parity.md"
    ));
    with_temp_tree(
        |tree| write_page(tree, "parity.md", ORIGINAL).map_err(Into::into),
        |tree| {
            write_rest_test(
                tree,
                |id_map| bind_page(id_map, "parity.md", true),
                WriteRestOptions::default(),
                rest_module_client,
                async |client, _| {
                    // The document has no links, so the synthetic preview path cannot affect it.
                    let indexed = get_page(&client, "/html").await?;
                    let live = obj(preview(&client, "/api/v1/preview", ORIGINAL).await?).await?;
                    assert_eq!(html(&live)?.as_bytes(), html(&indexed)?.as_bytes());
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn preview_rewrites_a_link_to_an_existing_page_and_marks_a_link_to_a_missing_page_inert()
-> Result<(), BoxError> {
    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/existing-and-missing.md"
    ));
    demo_preview(
        |id_map| bind_page(id_map, DEPLOY_GUIDE, false),
        async |client, _| {
            let response =
                preview(&client, "/api/v1/preview?path=guides/preview.md", SOURCE).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = obj(response).await?;
            let html = html(&body)?;
            assert!(html.contains("/docs/guides/deploy-guide"));
            assert!(html.contains("data-pb-link-error"));
            Ok(())
        },
    )
}

#[test]
fn a_2f_encoded_path_resolves_a_relative_link_against_the_buffers_folder_eager_decode_fix()
-> Result<(), BoxError> {
    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/sibling.md"
    ));
    demo_preview(
        |_| Ok(()),
        async |client, _| {
            let response =
                preview(&client, "/api/v1/preview?path=guides%2Fpreview.md", SOURCE).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = obj(response).await?;
            let html = html(&body)?;
            assert!(html.contains("\"/docs/guides/getting-started\""));
            assert!(!html.contains("data-pb-link-error"));
            Ok(())
        },
    )
}

#[test]
fn preview_is_read_only_no_file_written_no_snapshot_swap_the_page_still_reads_its_old_bytes()
-> Result<(), BoxError> {
    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/unsaved.md"
    ));
    demo_preview(
        |id_map| bind_page(id_map, DEPLOY_GUIDE, false),
        async |client, harness| {
            let before = count_files(harness.root())?;
            let original_bytes = harness.disk_bytes(DEPLOY_GUIDE)?;
            let original_get = get_page(&client, "").await?;

            let response = preview(&client, "/api/v1/preview", SOURCE).await?;
            assert_eq!(response.status(), StatusCode::OK);

            assert_eq!(count_files(harness.root())?, before);
            assert_eq!(harness.disk_bytes(DEPLOY_GUIDE)?, original_bytes);
            let after_get = get_page(&client, "").await?;
            for field in ["content_hash", "markdown"] {
                let original = original_get[field].as_str().ok_or(field)?;
                assert_eq!(after_get[field].as_str(), Some(original), "{field}");
            }
            Ok(())
        },
    )
}

#[test]
fn an_over_cap_preview_body_is_413_body_too_large_lying_length_and_streamed() -> Result<(), BoxError>
{
    demo_preview(
        |_| Ok(()),
        async |client, _| {
            let cap = PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES;
            let oversize = vec![b'a'; usize::try_from(cap + 1)?];
            let lying = lying_length_markdown_content(
                Request::post("/api/v1/preview"),
                oversize.clone(),
                100,
            )?;
            let lying = client.clone().oneshot(lying).await?;
            assert_eq!(lying.status(), StatusCode::PAYLOAD_TOO_LARGE);
            let error = error_json(lying).await?;
            assert_eq!(error["code"], "body_too_large");
            assert_eq!(primitive_content(&error["max_bytes"]).parse::<i64>()?, cap);

            let chunked = Body::from_stream(Body::from(oversize).into_data_stream());
            let response = preview(&client, "/api/v1/preview", chunked).await?;
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
            Ok(())
        },
    )
}

#[test]
fn a_preview_without_text_markdown_is_415_unsupported_media_type() -> Result<(), BoxError> {
    const JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/wrong-media-type.json"
    ));
    const PLAIN_TEXT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/preview-route/plain-text-body.md"
    ));
    demo_preview(
        |_| Ok(()),
        async |client, _| {
            let request = Request::post("/api/v1/preview")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(JSON))?;
            let json = client.clone().oneshot(request).await?;
            assert_eq!(json.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
            assert_eq!(error_json(json).await?["code"], "unsupported_media_type");

            let request = Request::post("/api/v1/preview")
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from(PLAIN_TEXT))?;
            let plain_text = client.oneshot(request).await?;
            assert_eq!(plain_text.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
            Ok(())
        },
    )
}

#[test]
fn no_preview_golden_exists_in_the_forever_suite_preview_is_private_non_contractual()
-> Result<(), BoxError> {
    // Every directory that holds REST wire goldens.
    let golden_dirs = [
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rest-golden"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/read-golden"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/write-golden"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/search-golden"),
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_routes"
        ),
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../plainbase-protocol/tests/fixtures/rest-golden"
        ),
    ];
    let (mut scanned, mut private_goldens) = (0, 0);
    for dir in golden_dirs {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.as_encoded_bytes();
            scanned += 1;
            private_goldens +=
                usize::from(name.starts_with(b"preview-") || name.starts_with(b"asset-"));
        }
    }
    // A scan that saw nothing would pass vacuously.
    assert!(scanned > 50, "scanned only {scanned} golden files");
    assert_eq!(private_goldens, 0);
    Ok(())
}
