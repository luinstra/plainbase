//! Port of `server/src/test/kotlin/com/plainbase/frameworks/markdown/ProductFixtureRenderTest.kt`.
//! Render the native driver's actual Markdown references against its content-root topology.

use std::{error::Error, fs, path::Path};

use plainbase_domain::{render::MarkdownRenderer, root::RootName};
use plainbase_markdown::PulldownRenderer;
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

#[test]
fn should_render_the_rooted_asset_url_when_the_product_fixture_in_scripts_local_product_run_mjs_is_indexed()
-> TestResult {
    assert_rooted_fixture_asset("scripts/local-product-run.mjs")
}

#[test]
fn should_render_the_rooted_asset_url_when_the_product_fixture_in_src_shell_product_fixture_rs_is_indexed()
-> TestResult {
    assert_rooted_fixture_asset("src/shell/product_fixture.rs")
}

fn assert_rooted_fixture_asset(source_path: &str) -> TestResult {
    let desktop = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../desktop");
    let source = fs::read_to_string(desktop.join(source_path))?;
    let Some((reference, rest)) = find_owned_fixture_reference(&source) else {
        panic!("expected an owned fixture image reference in {source_path}");
    };
    assert!(
        find_owned_fixture_reference(rest).is_none(),
        "expected only one owned fixture image reference in {source_path}"
    );

    with_temp_tree(
        |root| {
            write_page(
                root,
                "product.md",
                &format!("---\ntitle: Product fixture\n---\n{reference}\n"),
            )?;
            Ok(write_page(
                root,
                "fixture.svg",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"/>"#,
            )?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            let snapshot = harness.builder.rebuild()?;
            let [page] = snapshot.pages() else {
                panic!("expected exactly one indexed page for {source_path}");
            };
            let view = snapshot.view(&RootName::PRIMARY);
            let html = PulldownRenderer::new(view.as_ref())
                .render(&page.path, page.markdown.as_bytes())
                .html;
            harness.close()?;

            // The JVM pattern uses ASCII whitespace before the attribute, so a prefixed name cannot match.
            let src = html.match_indices("src=\"").find_map(|(start, marker)| {
                if start == 0 || html[..start].ends_with([' ', '\t', '\n', '\x0B', '\x0C', '\r']) {
                    html[start + marker.len()..]
                        .split_once('"')
                        .map(|(url, _)| url)
                } else {
                    None
                }
            });
            assert_eq!(
                src,
                Some("/assets/docs/fixture.svg"),
                "{source_path}: {html}"
            );
            assert!(
                !html.contains("data-pb-link-error"),
                "{source_path}: {html}"
            );
            Ok(())
        },
    )
}

fn find_owned_fixture_reference(source: &str) -> Option<(&str, &str)> {
    source
        .match_indices("![Owned fixture](")
        .find_map(|(start, marker)| {
            let (target, rest) = source[start + marker.len()..].split_once(')')?;
            // Require a nonempty destination and resume after the closing parenthesis.
            (!target.is_empty()).then(|| (&source[start..source.len() - rest.len()], rest))
        })
}
