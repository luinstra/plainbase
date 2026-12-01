//! Frontmatter and link acceptance over the published demo-docs index.

use std::error::Error;
use std::path::Path;

use plainbase_domain::page::{FrontmatterParser, PageIndex};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::root::RootName;
use plainbase_domain::service::LinkChecker;
use plainbase_http::routes::compose_document;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_testkit::IndexHarness;
use serde_json::Value;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

#[test]
fn compose_document_escapes_newline_cr_tab_in_a_scalar_so_the_reader_round_trips_it_exactly()
-> TestResult {
    let title = "Line one\nLine two";
    let slug = "tab\tand\rcr";
    let utf16 = |value: &str| value.encode_utf16().collect::<Vec<_>>();
    let document = compose_document(
        &utf16("01900000-0000-7000-8000-000000000000"),
        &utf16(title),
        Some(&utf16(slug)),
        Some(&utf16("# body\n")),
        None,
    )?;
    let fm = FrontmatterReader.parse(&document);
    assert_eq!(fm.scalar("title"), Some(title));
    assert_eq!(fm.scalar("slug"), Some(slug));
    Ok(())
}

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

fn assert_broken_link_manifest(snapshot: &PageIndex) -> TestResult {
    let manifest: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../server/src/test/resources/golden/known-broken-links.json"
    )))?;
    let expected: Vec<_> = manifest["broken"]
        .as_array()
        .expect("broken link rows")
        .iter()
        .map(|row| ["page", "text", "target", "class"].map(|key| row[key].as_str().unwrap()))
        .collect();
    // A nonempty manifest makes a missing or empty index fail the ordered comparison.
    assert_eq!(expected.len(), 3);

    let report = LinkChecker.check(snapshot)?;
    let paths: Vec<_> = report
        .broken
        .iter()
        .map(|link| link.page.path.value())
        .collect();
    let actual: Vec<_> = report
        .broken
        .iter()
        .zip(&paths)
        .map(|(link, path)| {
            [
                path.as_str(),
                &link.text,
                &link.target,
                link.reason.wire_value(),
            ]
        })
        .collect();
    // Keep the report's page order and each page's document order, including duplicate failures.
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn link_gate_zero_broken_links_across_the_fixture_tree_except_the_pinned_manifest_set() -> TestResult
{
    let harness = IndexHarness::new(demo_docs())?;
    let snapshot = harness.builder.rebuild()?;
    let result = assert_broken_link_manifest(&snapshot);
    result.and(harness.close())
}

#[test]
fn link_gate_inside_the_image_zero_broken_links_except_the_pinned_manifest_set() -> TestResult {
    let harness = IndexHarness::new(demo_docs())?;
    let snapshot = harness.builder.rebuild()?;
    let result = assert_broken_link_manifest(&snapshot).and_then(|()| {
        renderer_determinism_inside_the_image_warm_renderer_matches_a_fresh_one_on_every_fixture_page(
            &harness, &snapshot,
        )
    });
    result.and(harness.close())
}

fn renderer_determinism_inside_the_image_warm_renderer_matches_a_fresh_one_on_every_fixture_page(
    harness: &IndexHarness,
    snapshot: &PageIndex,
) -> TestResult {
    // Reads are gated by the scan, so use the very store that published these paths.
    let store = harness.stores(&RootName::PRIMARY)?;
    let view = snapshot.view(&RootName::PRIMARY);
    let warm = PulldownRenderer::new(view.as_ref());
    assert_eq!(snapshot.pages().len(), 41);
    for page in snapshot.pages() {
        let bytes = store
            .read(&page.path)?
            .unwrap_or_else(|| panic!("fixture page vanished: {}", page.path));
        let fresh = PulldownRenderer::new(view.as_ref());
        assert_eq!(
            warm.render(&page.path, &bytes).html,
            fresh.render(&page.path, &bytes).html,
            "non-deterministic render for {}",
            page.path,
        );
    }
    Ok(())
}
