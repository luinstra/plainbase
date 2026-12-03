use super::*;
use plainbase_domain::{
    compat,
    content::TreePath,
    page::{FrontmatterBlock, PageIndexView},
    render::{MarkdownRenderer, RenderedPage},
};
use std::sync::OnceLock;

use crate::FrontmatterReader;
use indexmap::IndexMap;
use plainbase_domain::{
    content::{Nfc, PercentCoding},
    model::{BrokenReason, LinkOutcome},
    page::{EntryKind, Frontmatter, FrontmatterParser},
    render::{HeadingSlugger, SourceBlockKind},
};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};

const INPUTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/renderer/inputs.tsv"
));
const INVALID: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/renderer/invalid.tsv"
));
const HEADING_IDS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../server/src/test/resources/golden/heading-ids.tsv"
));
const LINK_RESOLUTION: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../server/src/test/resources/golden/link-resolution.tsv"
));
const RANGES_INPUTS: &str = include_str!("../tests/fixtures/renderer/ranges-inputs.tsv");

fn range_input(name: &str) -> String {
    assert_eq!(rows(RANGES_INPUTS).count(), 3);
    unhex(rows(RANGES_INPUTS).find(|r| r[0] == name).unwrap()[2])
}

fn range_page(source: &[u8]) -> RenderedPage {
    renderer().render(
        &TreePath::require("discussions/source-ranges.md").unwrap(),
        source,
    )
}

fn block_values(page: &RenderedPage) -> Vec<String> {
    page.blocks
        .iter()
        .map(|b| format!("{}-{}", b.start, b.end))
        .collect()
}

fn assert_parser_blocks(name: &str, page: &RenderedPage) {
    assert_eq!(
        rows(include_str!("../tests/fixtures/renderer/blocks.tsv")).count(),
        2
    );
    let expected = rows(include_str!("../tests/fixtures/renderer/blocks.tsv"))
        .find(|r| r[0] == name)
        .unwrap();
    let actual = page
        .blocks
        .iter()
        .map(|b| format!("{}-{}-{:?}", b.start, b.end, b.kind).to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(actual, expected[1], "{name}");
}

fn rows(data: &str) -> impl Iterator<Item = Vec<&str>> {
    data.split('\n')
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split('\t').collect())
}

fn bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn unhex(hex: &str) -> String {
    String::from_utf8(bytes(hex)).unwrap()
}

fn input(name: &str) -> String {
    assert_eq!(rows(INPUTS).count(), 35);
    unhex(rows(INPUTS).find(|row| row[0] == name).unwrap()[1])
}

fn unescape(s: &str) -> String {
    let mut text = String::new();
    let mut rest = s;
    while let Some(pos) = rest.find("\\u{") {
        text.push_str(&rest[..pos]);
        let tail = &rest[pos + 3..];
        let end = tail.find('}').unwrap();
        text.push(char::from_u32(u32::from_str_radix(&tail[..end], 16).unwrap()).unwrap());
        rest = &tail[end + 1..];
    }
    text.push_str(rest);
    text.replace("\\t", "\t")
}

#[derive(Debug)]
struct FixtureIndex {
    kinds: HashMap<String, EntryKind>,
    urls: HashMap<String, String>,
}

impl FixtureIndex {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/demo-docs");
        let mut pending = vec![root.clone()];
        let mut kinds = HashMap::new();
        let mut urls = HashMap::new();
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let rel = Nfc::normalize(path.strip_prefix(&root).unwrap().to_str().unwrap());
                let kind = if entry.file_type().unwrap().is_dir() {
                    pending.push(path);
                    EntryKind::Directory
                } else if rel.ends_with(".md") {
                    let source = std::fs::read(path).unwrap();
                    let fm = FrontmatterReader.parse(&source);
                    let mut segments: Vec<_> = rel.split('/').collect();
                    let file = segments.pop().unwrap();
                    let stem = file.strip_suffix(".md").unwrap();
                    let mut slugged: Vec<_> = segments
                        .iter()
                        .map(|segment| {
                            PercentCoding::encode_segment(&HeadingSlugger::slugify(
                                segment,
                                HeadingSlugger::FOLDER_FALLBACK,
                            ))
                        })
                        .collect();
                    slugged.push(PercentCoding::encode_segment(&HeadingSlugger::slugify(
                        fm.scalar("slug").unwrap_or(stem),
                        HeadingSlugger::PAGE_FALLBACK,
                    )));
                    urls.insert(rel.clone(), format!("/docs/{}", slugged.join("/")));
                    EntryKind::Page
                } else {
                    EntryKind::Asset
                };
                kinds.insert(rel, kind);
            }
        }
        Self { kinds, urls }
    }
}

impl PageIndexView for FixtureIndex {
    fn kind_of(&self, path: &TreePath) -> Option<EntryKind> {
        self.kinds.get(&path.value()).copied()
    }
    fn page_url(&self, path: &TreePath) -> Option<String> {
        self.urls.get(&path.value()).cloned()
    }
    fn asset_url(&self, path: &TreePath) -> String {
        format!("/assets/docs/{}", PercentCoding::encode_path(&path.value()))
    }
    fn case_insensitive_matches(&self, path: &TreePath) -> Vec<TreePath> {
        let target = compat::lowercase(&path.value());
        self.kinds
            .keys()
            .filter(|key| compat::lowercase(key) == target && **key != path.value())
            .map(|key| TreePath::require(key).unwrap())
            .collect()
    }
}

fn renderer() -> PulldownRenderer<'static> {
    static INDEX: OnceLock<FixtureIndex> = OnceLock::new();
    PulldownRenderer::new(INDEX.get_or_init(FixtureIndex::new))
}
fn path() -> TreePath {
    TreePath::require("guides/deploy-guide.md").unwrap()
}
fn page(name: &str) -> RenderedPage {
    let source_path = match name {
        "heading-markup" | "frontmatter-space" | "frontmatter-dot" | "frontmatter-bom" => {
            "notes/just-text.md"
        }
        "callouts" | "callout-marker" | "callout-lazy" | "callout-stable" | "ordinary"
        | "tasks" | "integrated" | "duplicate" => "callouts/tasks.md",
        "broken-ranges" => "discussions/source-ranges.md",
        _ => "guides/deploy-guide.md",
    };
    renderer().render(
        &TreePath::require(source_path).unwrap(),
        input(name).as_bytes(),
    )
}
fn attr<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    html.split_once(&format!(" {name}=\""))?
        .1
        .split_once('"')
        .map(|(value, _)| value)
}
fn attrs<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    html.split(&format!(" {name}=\""))
        .skip(1)
        .map(|part| part.split_once('"').unwrap().0)
        .collect()
}
fn sections(page: &RenderedPage) -> String {
    page.sections
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("|")
}
fn ids(page: &RenderedPage) -> String {
    page.headings
        .iter()
        .map(|h| h.id.as_str())
        .collect::<Vec<_>>()
        .join("|")
}

fn heading_id_groups() -> IndexMap<String, Vec<Vec<String>>> {
    let mut groups: IndexMap<String, Vec<Vec<String>>> = IndexMap::new();
    for row in rows(HEADING_IDS) {
        groups
            .entry(row[0].to_owned())
            .or_default()
            .push(row.into_iter().map(unescape).collect());
    }
    groups
}

#[test]
fn heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens() {
    let groups = heading_id_groups();
    assert_eq!(groups.len(), 23);
    assert_eq!(groups.values().map(Vec::len).sum::<usize>(), 27);
    let renderer = renderer();
    for (group, rows) in groups {
        let markdown = rows
            .iter()
            .map(|r| r[1].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let page = renderer.render(&path(), markdown.as_bytes());
        let expected: Vec<_> = rows.iter().map(|r| Nfc::normalize(&r[3])).collect();
        assert_eq!(
            page.headings.iter().map(|h| &h.id).collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>(),
            "{group}"
        );
        assert_eq!(attrs(&page.html, "id"), expected, "{group}");
        assert_eq!(
            page.headings
                .iter()
                .map(|h| h.text.as_str())
                .collect::<Vec<_>>(),
            rows.iter().map(|r| r[2].as_str()).collect::<Vec<_>>(),
            "{group}"
        );
    }
}

#[test]
fn link_bridge_row_row_no_link_renders_as_outcome_class() {
    let renderer = renderer();
    let mut count = 0;
    for row in rows(LINK_RESOLUTION) {
        let target = row[2];
        if target.is_empty() || target.contains(' ') {
            continue;
        }
        let image = row[3] == "asset";
        let markdown = format!(
            "{}[{}]({target})",
            if image { "!" } else { "" },
            if image { "alt" } else { "text" }
        );
        let page = renderer.render(&TreePath::require(row[1]).unwrap(), markdown.as_bytes());
        assert_eq!(page.links.len(), 1, "row {}", row[0]);
        match &page.links[0].outcome {
            LinkOutcome::Broken { reason } => {
                assert_eq!(reason.wire_value(), row[3], "row {}", row[0]);
                assert_eq!(attr(&page.html, "data-pb-link-error"), Some(row[3]));
                assert!(!page.html.contains("href="));
                assert_eq!(attr(&page.html, "src"), None);
                let escaped = target
                    .replace('&', "&amp;")
                    .replace('"', "&quot;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                assert_eq!(
                    attr(&page.html, "data-pb-link-target"),
                    Some(escaped.as_str())
                );
            }
            _ => {
                assert_eq!(
                    attr(&page.html, if image { "src" } else { "href" }),
                    Some(row[4]),
                    "row {}",
                    row[0]
                );
                assert!(!page.html.contains("data-pb-link-error"));
            }
        }
        count += 1;
    }
    assert_eq!(count, 32);
}

#[test]
fn reference_destinations_remain_inert_and_escaped_without_changing_source_markers() {
    let page = page("reference-hostile");
    assert_eq!(
        attr(&page.html, "data-pb-link-error"),
        Some("broken_missing")
    );
    assert_eq!(
        attr(&page.html, "data-pb-link-target"),
        Some("missing&quot;&lt;draft&gt;&amp;.md")
    );
    assert!(!page.html.contains("href="));
    assert_eq!(attr(&page.html, "onclick"), None);
    assert!(attr(&page.html, "data-pb-src").is_some());
}

#[test]
fn deploy_guide_md_headings_document_order_levels_and_pb_slug_1_ids() {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs/guides/deploy-guide.md"
    ));
    let page = renderer().render(&path(), source.as_bytes());
    let headings = page
        .headings
        .iter()
        .map(|h| format!("{}:{}:{}", h.id, h.level, h.text))
        .collect::<Vec<_>>()
        .join("|");
    assert_eq!(
        headings,
        "deploy-guide:1:Deploy Guide|prerequisites:2:Prerequisites|rolling-deploy:2:Rolling deploy|rollback:2:Rollback"
    );
}

#[test]
fn pb_slug_1_text_extraction_keeps_code_span_link_emphasis_text_and_strips_markup() {
    let page = page("heading-markup");
    assert_eq!(page.headings.len(), 1);
    let h = &page.headings[0];
    assert_eq!(h.id, "use-git-status-with-bold-and-a-link");
    assert_eq!(h.level, 1);
    assert_eq!(h.text, "Use git status with bold and a link");
    assert_eq!((h.byte_start, h.byte_end), (Some(0), Some(62)));
}

#[test]
fn trailing_space_opener_is_not_frontmatter_the_head_is_body_content_no_values_parsed() {
    let source = input("frontmatter-space");
    assert_eq!(
        FrontmatterReader.parse(source.as_bytes()),
        Frontmatter::empty()
    );
    let page = page("frontmatter-space");
    assert!(page.html.contains("<hr"));
    assert!(page.html.contains("title: Not Frontmatter"));
}

#[test]
fn closer_is_accepted_by_the_detector_and_values_still_parse() {
    let source = input("frontmatter-dot");
    let fm = FrontmatterReader.parse(source.as_bytes());
    assert_eq!(fm.scalar("title"), Some("Dotted Close"));
    assert_eq!(fm.scalar("slug"), Some("dotted"));
    assert!(page("frontmatter-dot").html.contains("<h1"));
}

#[test]
fn bom_prefixed_opener_is_detected_after_byte_3_and_frontmatter_is_recognized() {
    let source = input("frontmatter-bom");
    assert_eq!(
        FrontmatterReader.parse(source.as_bytes()).scalar("title"),
        Some("With BOM")
    );
    let page = page("frontmatter-bom");
    assert!(page.html.contains("<h1"));
    assert!(!page.html.contains("title: With BOM"));
}

fn blocked(name: &str) {
    let page = page(name);
    assert_eq!(page.links.len(), 1);
    assert_eq!(
        page.links[0].outcome,
        LinkOutcome::Broken {
            reason: BrokenReason::BlockedScheme
        }
    );
    assert_eq!(
        attr(&page.html, "data-pb-link-error"),
        Some("blocked_scheme")
    );
    assert!(!page.html.contains("href="));
    assert_eq!(attr(&page.html, "src"), None);
}

macro_rules! blocked_test {
    ($name:ident, $fixture:literal) => {
        #[test]
        fn $name() {
            blocked($fixture);
        }
    };
}
blocked_test!(
    javascript_link_renders_inert_blocked_scheme_no_href,
    "javascript"
);
blocked_test!(data_link_renders_inert_blocked_scheme_no_href, "data");
blocked_test!(
    ftp_link_renders_inert_allowlist_not_blocklist_a_non_dangerous_scheme_is_still_blocked,
    "ftp"
);
blocked_test!(
    core_autolink_javascript_is_routed_through_the_allowlist_and_rendered_inert,
    "auto-javascript"
);
blocked_test!(
    reference_style_javascript_link_renders_inert_no_live_href,
    "ref-javascript"
);
blocked_test!(
    reference_style_data_link_renders_inert_no_live_href,
    "ref-data"
);
blocked_test!(
    reference_style_image_with_javascript_target_renders_inert_no_live_src,
    "ref-image"
);
blocked_test!(
    inline_markdown_image_with_javascript_target_drops_src_inert,
    "image-javascript"
);

#[test]
fn raw_script_in_markdown_is_escaped_to_visible_text_not_live_markup() {
    let html = page("script").html;
    assert!(html.contains("&lt;script&gt;"));
    assert!(!html.contains("<script>"));
}
#[test]
fn raw_img_onerror_in_markdown_is_escaped_to_visible_text() {
    let html = page("onerror").html;
    assert!(html.contains("&lt;img"));
    assert!(!html.contains("<img src=x"));
    assert!(!html.contains("onerror=\"alert"));
}
#[test]
fn mailto_autolink_stays_a_live_link_allowlist_permits_mailto() {
    let html = page("mailto").html;
    assert_eq!(attr(&html, "href"), Some("mailto:user@example.com"));
    assert!(!html.contains("data-pb-link-error"));
}
#[test]
fn undefined_reference_todo_is_literal_text_not_a_routed_broken_link() {
    let page = page("undefined");
    assert!(page.links.is_empty());
    assert!(page.html.contains("[TODO]"));
    assert!(!page.html.contains("data-pb-link-error"));
}
#[test]
fn allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out() {
    let html = page("allowed-quote").html;
    assert!(attr(&html, "href").is_some());
    assert!(!html.contains("\"onmouseover=y"));
    assert!(html.contains("&quot;onmouseover=y"));
}
#[test]
fn http_s_autolink_https_example_com_stays_live() {
    let html = page("auto-https").html;
    assert_eq!(attr(&html, "href"), Some("https://example.com"));
    assert!(!html.contains("data-pb-link-error"));
}

#[test]
fn renders_every_supported_callout_with_a_fixed_accessible_title() {
    let page = page("callouts");
    for kind in "note tip important warning".split(' ') {
        assert!(page.html.contains(&format!("data-pb-callout=\"{kind}\"")));
    }
    assert!(page.html.contains("<p class=\"pb-callout-title\">NOTE</p>"));
    assert!(page.html.contains("[!CAUTION]<br />"));
    assert!(!page.html.contains("[!NOTE]"));
    assert_eq!(
        sections(&page),
        "note body\ntip body\nimportant body\nwarning body\n[!CAUTION]\ncaution body"
    );
}
#[test]
fn recognizes_marker_only_crlf_and_lazy_continuation_callouts() {
    let marker = page("callout-marker");
    assert!(marker.html.contains("data-pb-callout=\"note\""));
    assert!(
        marker
            .html
            .contains("<p class=\"pb-callout-title\">NOTE</p>")
    );
    assert!(marker.sections.is_empty());
    let lazy = page("callout-lazy");
    assert!(lazy.html.contains("data-pb-callout=\"tip\""));
    assert!(lazy.html.contains("continued after a lazy continuation"));
    assert_eq!(
        sections(&lazy),
        "first line\ncontinued after a lazy continuation"
    );
}
#[test]
fn keeps_ordinary_markers_and_recognizes_case_insensitive_shadowed_alerts() {
    let html = page("ordinary").html;
    assert_eq!(attrs(&html, "data-pb-callout"), vec!["note", "note"]);
    for text in "[!UNKNOWN]|[!TIP]|[!WARNING]|[!CAUTION] same line stays ordinary".split('|') {
        assert!(html.contains(text), "{text}");
    }
}
#[test]
fn renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once() {
    let page = page("tasks");
    for text in [
        "class=\"task-list-item-checkbox\"",
        "aria-label=\"Completed task\"",
        "aria-label=\"Incomplete task\"",
        "checked=\"checked\"",
        "disabled=\"disabled\"",
        "outer open",
        "nested done",
        "nested uppercase",
        "inline [x] prose",
        "- [ ] code",
    ] {
        assert!(page.html.contains(text), "{text}");
    }
    assert_eq!(
        sections(&page),
        "outer open\nnested done\nnested uppercase\nordered done\nordered open\nloose open\ncontinuation\ninline [x] prose and - [ ] code"
    );
}
#[test]
fn preserves_headings_links_nested_callouts_and_blocked_link_behavior_in_one_ast() {
    let page = page("integrated");
    assert_eq!(ids(&page), "before|after");
    assert!(page.html.contains("href=\"https://example.test\""));
    assert!(page.html.contains("data-pb-link-error=\"blocked_scheme\""));
    assert!(page.html.contains("data-pb-callout=\"tip\""));
    assert_eq!(
        page.sections
            .iter()
            .map(|s| s.heading_id.as_deref().unwrap())
            .collect::<Vec<_>>()
            .join("|"),
        "before|after"
    );
    assert_eq!(sections(&page), "See after and blocked.\nNested body|");
}
#[test]
fn keeps_duplicate_heading_ids_body_text_references_and_hostile_html_exact_across_callout_containers()
 {
    let page = page("duplicate");
    assert_eq!(ids(&page), "duplicate|duplicate-1|duplicate-2");
    assert_eq!(
        page.sections
            .iter()
            .map(|s| s.heading_id.as_deref().unwrap())
            .collect::<Vec<_>>()
            .join("|"),
        "duplicate|duplicate-1|duplicate-2"
    );
    assert_eq!(sections(&page), "|Body once\nblocked|");
    for id in page.headings.iter().map(|h| &h.id) {
        assert!(page.html.contains(&format!("id=\"{id}\"")));
    }
    assert_eq!(page.html.matches("Body once").count(), 1);
    assert!(page.html.contains("data-pb-link-error=\"blocked_scheme\""));
    assert!(page.html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
}
#[test]
fn renders_the_same_callout_deterministically_on_repeated_renders() {
    let renderer = renderer();
    let markdown = input("callout-stable");
    assert_eq!(
        renderer.render(
            &TreePath::require("callouts/tasks.md").unwrap(),
            markdown.as_bytes()
        ),
        renderer.render(
            &TreePath::require("callouts/tasks.md").unwrap(),
            markdown.as_bytes()
        )
    );
}
#[test]
fn native_renderer_handles_callout_task_list_and_blocked_link() {
    let index = FixtureIndex {
        kinds: HashMap::from([("page.md".to_owned(), EntryKind::Page)]),
        urls: HashMap::from([("page.md".to_owned(), "/docs/page".to_owned())]),
    };
    let renderer = PulldownRenderer::new(&index);
    let page = renderer.render(
        &TreePath::require("page.md").unwrap(),
        input("native").as_bytes(),
    );
    for text in [
        "data-pb-callout=\"note\"",
        "class=\"task-list-item-checkbox\"",
        "checked=\"checked\"",
        "data-pb-link-error=\"blocked_scheme\"",
    ] {
        assert!(page.html.contains(text), "{text}");
    }
}

#[test]
fn fragment_rendering_keeps_leading_thematic_breaks_and_setext_headings_as_body_markdown() {
    let html = renderer().render_fragment(&path(), &input("fragment-delimiters"));
    assert_eq!(html, "<hr />\n<h2>text</h2>\n");
    assert!(!html.contains("id=\""));
    assert!(!html.contains("data-pb-src"));
}
#[test]
fn fragment_rendering_escapes_html_and_keeps_link_rewriting() {
    let html = renderer().render_fragment(&path(), &input("fragment-blocked"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(html.contains("data-pb-link-error=\"blocked_scheme\""));
    assert!(!html.contains("href=\"javascript:"));
    assert!(!html.contains("id=\""));
    assert!(!html.contains("data-pb-src"));
}

#[test]
fn broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition()
 {
    let source = input("broken-ranges");
    let page = page("broken-ranges");
    let slices = attrs(&page.html, "data-pb-link-src")
        .into_iter()
        .map(|value| {
            let (start, end) = value.split_once('-').unwrap();
            &source[start.parse::<usize>().unwrap()..end.parse::<usize>().unwrap()]
        })
        .collect::<Vec<_>>()
        .join("|");
    assert_eq!(
        slices,
        "[first](missing.md)|[again][missing]|![image](absent.png)"
    );
    assert!(page.html.contains("data-pb-src="));
    assert!(
        !renderer()
            .render_fragment(&path(), "[first](missing.md)")
            .contains("data-pb-link-src")
    );
    let mut invalid = vec![0xff];
    invalid.extend_from_slice(source.as_bytes());
    assert!(
        !renderer()
            .render(&path(), &invalid)
            .html
            .contains("data-pb-link-src")
    );
}

#[test]
fn malformed_utf8_keeps_the_recorded_replacements_and_suppresses_every_source_range() {
    assert_eq!(rows(INVALID).count(), 3);
    let renderer = renderer();
    for row in rows(INVALID) {
        let source = bytes(row[1]);
        let decoded = unhex(row[2]);
        let page = renderer.render(&path(), &source);
        let expected = renderer.render(&path(), decoded.as_bytes());
        assert_eq!(page.links, expected.links, "{}", row[0]);
        assert_eq!(page.sections, expected.sections, "{}", row[0]);
        if row[0] == "bad-frontmatter-only" {
            assert!(!page.blocks.is_empty());
        } else {
            assert!(page.blocks.is_empty());
            assert!(
                page.headings
                    .iter()
                    .all(|h| h.byte_start.is_none() && h.byte_end.is_none())
            );
            assert!(!page.html.contains("data-pb-src"));
            assert!(!page.html.contains("data-pb-link-src"));
            let mut html = expected.html.clone();
            for name in "data-pb-src data-pb-link-src".split(' ') {
                for value in attrs(&expected.html, name) {
                    html = html.replace(&format!(" {name}=\"{value}\""), "");
                }
            }
            assert_eq!(page.html, html);
        }
    }
}

#[test]
fn malformed_utf8_disables_ranges_while_replacement_rendering_remains_available() {
    let source = [b"before ".as_slice(), &[0xc3, 0x28], b" after"].concat();
    let page = renderer().render(&TreePath::require("malformed.md").unwrap(), &source);
    assert!(page.html.contains('\u{fffd}'));
    assert!(page.blocks.is_empty());
    assert!(!page.html.contains("data-pb-src"));
}

#[test]
fn broken_link_occurrence_uses_strict_utf8_byte_boundaries() {
    let source =
        "\u{feff}---\r\ntitle: Café\r\n---\r\n😀\r[first][missing]\n\n[missing]: lost.md\n";
    let renderer = renderer();
    let path = TreePath::require("links.md").unwrap();
    let page = renderer.render(&path, source.as_bytes());
    let range = attr(&page.html, "data-pb-link-src").unwrap();
    let (start, end) = range.split_once('-').unwrap();
    assert_eq!(
        &source[start.parse::<usize>().unwrap()..end.parse::<usize>().unwrap()],
        "[first][missing]"
    );
    let invalid = [&[0xc3, 0x28], source.as_bytes()].concat();
    assert!(
        !renderer
            .render(&path, &invalid)
            .html
            .contains("data-pb-link-src")
    );
}

#[test]
fn task_item_selection_text_starts_after_checkbox_without_whitespace() {
    let pages = [
        range_page(b"- [ ] Task selection source.\n"),
        range_page(b"- [x] Task selection source.\n"),
    ];
    let text = pages.each_ref().map(|page| {
        let item = page
            .blocks
            .iter()
            .find(|block| block.kind == SourceBlockKind::ListItem)
            .expect("task list-item source block");
        assert_eq!((item.start, item.end), (0, 29));

        let (_, item_html) = page.html.split_once("<li").unwrap();
        let (tag, body) = item_html.split_once('>').unwrap();
        assert_eq!(attr(tag, "data-pb-src"), Some("0-29"));

        let checkbox = body.strip_prefix("<input ").unwrap();
        let (_, after_checkbox) = checkbox.split_once("/>").unwrap();
        after_checkbox.split_once("</li>").unwrap().0
    });
    assert_eq!(text, ["Task selection source."; 2]);
}

#[test]
fn source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes() {
    let source = range_input("source-ranges");
    let body_start = FrontmatterBlock::detect(source.as_bytes()).body_start();
    assert_eq!(body_start, 34);
    let page = range_page(source.as_bytes());
    assert!(!page.blocks.is_empty());
    assert_parser_blocks("source-ranges", &page);
    assert_eq!(
        page.headings
            .iter()
            .filter(|h| h.text == "Duplicate")
            .count(),
        2
    );
    for heading in &page.headings {
        let (start, end) = (heading.byte_start.unwrap(), heading.byte_end.unwrap());
        assert_eq!(
            page.blocks
                .iter()
                .filter(|b| b.kind == SourceBlockKind::Heading
                    && b.start as usize == start
                    && b.end as usize == end)
                .count(),
            1
        );
        assert!(
            source[start..end]
                .trim_end_matches(['\r', '\n'])
                .contains(&heading.text)
        );
    }
    let values = block_values(&page);
    let emitted = attrs(&page.html, "data-pb-src");
    assert_eq!(emitted.len(), page.blocks.len());
    assert_eq!(
        emitted
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        values
            .iter()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>()
    );
    for block in &page.blocks {
        assert!(block.start as usize >= body_start);
        assert!(block.end > block.start);
        assert!(block.end as usize <= source.len());
    }
    for (kind, snippet) in [
        (SourceBlockKind::Heading, "# First 😀"),
        (SourceBlockKind::Paragraph, "Decomposed e\u{301}"),
        (SourceBlockKind::List, "- [ ] task item"),
        (SourceBlockKind::Table, "| left | right |"),
        (SourceBlockKind::Blockquote, "> [!NOTE]"),
        (SourceBlockKind::Code, "```mermaid"),
        (SourceBlockKind::Code, "indented code"),
        (SourceBlockKind::ThematicBreak, "---\n\n"),
    ] {
        let starts: Vec<_> = source
            .match_indices(snippet)
            .map(|(i, _)| i)
            .filter(|&i| i >= body_start)
            .collect();
        assert!(!starts.is_empty(), "{snippet}");
        for start in starts {
            assert_eq!(
                page.blocks
                    .iter()
                    .filter(|b| b.kind == kind && b.start as usize == start)
                    .count(),
                1,
                "{snippet}"
            );
        }
    }
    let slices = page
        .blocks
        .iter()
        .map(|b| &source[b.start as usize..b.end as usize])
        .collect::<Vec<_>>()
        .join("\n");
    for text in [
        "# First 😀",
        "Decomposed e\u{301}",
        "CJK 漢字",
        "NUL \0",
        "task item",
        "table cell",
        "[!NOTE]",
        "callout body 😀",
        "ordinary blockquote",
        "graph TD",
        "indented code",
        "Escaped <script>",
        "[reference][target]",
    ] {
        assert!(slices.contains(text), "{text}");
    }
    for text in [
        "data-pb-callout=\"note\"",
        "task-list-item-checkbox",
        "<table",
        "<hr",
        "href=\"https://example.test\"",
        "&lt;script&gt;",
    ] {
        assert!(page.html.contains(text), "{text}");
    }
    let pre_tags: Vec<_> = page
        .html
        .split("<pre")
        .skip(1)
        .map(|s| s.split_once('>').unwrap().0)
        .collect();
    for snippet in ["```mermaid", "indented code"] {
        let code: Vec<_> = page
            .blocks
            .iter()
            .filter(|b| {
                b.kind == SourceBlockKind::Code
                    && source[b.start as usize..b.end as usize].starts_with(snippet)
            })
            .collect();
        assert_eq!(code.len(), 1);
        let value = format!("data-pb-src=\"{}-{}\"", code[0].start, code[0].end);
        assert_eq!(
            pre_tags.iter().filter(|tag| tag.contains(&value)).count(),
            1
        );
    }
}

#[test]
fn each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus() {
    let source = range_input("block-corpus");
    let page = range_page(source.as_bytes());
    assert_parser_blocks("block-corpus", &page);
    assert_eq!(attrs(&page.html, "data-pb-src"), block_values(&page));
    for kind in [
        SourceBlockKind::Heading,
        SourceBlockKind::Paragraph,
        SourceBlockKind::List,
        SourceBlockKind::ListItem,
        SourceBlockKind::HtmlBlock,
        SourceBlockKind::Blockquote,
        SourceBlockKind::Code,
        SourceBlockKind::Table,
    ] {
        assert!(page.blocks.iter().any(|b| b.kind == kind), "{kind:?}");
    }
    assert!(page.html.split("<p ").skip(1).any(|p| {
        let (tag, body) = p.split_once('>').unwrap();
        attr(&format!(" {tag}"), "data-pb-src").is_some()
            && body.trim_start().starts_with("&lt;div&gt;")
    }));
    assert!(page.html.contains("<p class=\"pb-callout-title\">TIP</p>"));
    assert!(
        page.html
            .split("<p class=\"pb-callout-title\"")
            .skip(1)
            .all(|p| !p.split_once('>').unwrap().0.contains("data-pb-src="))
    );
    assert_eq!(
        page.blocks
            .iter()
            .filter(|b| b.kind == SourceBlockKind::ListItem)
            .count(),
        7
    );
    assert_eq!(
        page.blocks
            .iter()
            .filter(|b| b.kind == SourceBlockKind::HtmlBlock)
            .count(),
        2
    );
}

#[test]
fn escaped_html_blocks_map_container_source_spans() {
    let cases =
        rows(include_str!("../tests/fixtures/renderer/html-blocks.tsv")).collect::<Vec<_>>();
    assert_eq!(cases.len(), 6);
    for row in cases {
        let source = unhex(row[0]);
        let page = range_page(source.as_bytes());
        let blocks = slices(&source, &page, SourceBlockKind::HtmlBlock);
        assert_eq!(blocks, vec![unhex(row[1])]);
        assert!(!page.html.contains("&gt; "));
        let mut html = page.html.clone();
        for value in attrs(&page.html, "data-pb-src") {
            html = html.replace(&format!(" data-pb-src=\"{value}\""), "");
        }
        assert_eq!(html, unhex(row[2]));
    }
}

#[test]
fn callout_wrapper_range_retains_its_removed_marker_line() {
    let source = "> [!TIP]\r\n> callout text\r\n";
    let page = range_page(source.as_bytes());
    let blocks: Vec<_> = page
        .blocks
        .iter()
        .filter(|b| b.kind == SourceBlockKind::Blockquote)
        .collect();
    assert_eq!(blocks.len(), 1);
    let block = blocks[0];
    let callout_tag = page
        .html
        .split_once("<div")
        .unwrap()
        .1
        .split_once('>')
        .unwrap()
        .0;
    assert_eq!(
        attr(callout_tag, "data-pb-src"),
        Some(format!("{}-{}", block.start, block.end).as_str())
    );
    let raw = &source[block.start as usize..block.end as usize];
    assert!(raw.contains("> [!TIP]"));
    assert!(raw.contains("callout text"));
}

#[test]
fn trailing_atx_heading_tab_stays_out_of_heading_html_and_text() {
    let source = range_input("TW-atx-heading-tab");
    let page = range_page(source.as_bytes());
    assert_eq!(page.headings[0].text, "a");
    assert_eq!(page.headings[0].byte_end, Some(4));
    assert_eq!(page.html, "<h1 id=\"a\" data-pb-src=\"0-4\">a</h1>\n");
    assert!(page.html.contains(">a</h1>"));
}

#[test]
fn valid_utf8_offsets_include_frontmatter_and_multibyte_prefixes() {
    let source = input("broken-ranges");
    let page = page("broken-ranges");
    let start = FrontmatterBlock::detect(source.as_bytes()).body_start();
    assert!(
        page.blocks
            .iter()
            .all(|b| b.start as usize >= start && b.end as usize <= source.len())
    );
    assert_eq!(
        attrs(&page.html, "data-pb-src"),
        page.blocks
            .iter()
            .map(|b| format!("{}-{}", b.start, b.end))
            .collect::<Vec<_>>()
    );
}

#[test]
fn sections_split_at_nested_headings_and_trim_section_end_whitespace() {
    let page = page("whitespace");
    assert_eq!(ids(&page), "nested|empty");
    assert_eq!(sections(&page), "Preamble\u{1c}|body|");
    assert_eq!(page.sections[0].heading_id, None);
}

#[test]
fn tab_cr_lf_in_destinations_stay_inert_without_changing_the_resolver() {
    for name in "control-tab control-cr control-lf".split(' ') {
        let page = page(name);
        assert!(
            page.links
                .iter()
                .all(|link| matches!(link.outcome, LinkOutcome::Broken { .. }))
        );
        assert_eq!(attr(&page.html, "href"), None, "{name}");
    }
}

#[test]
fn nested_images_render_on_a_small_stack_in_bounded_time() {
    #[derive(Debug)]
    struct Empty;
    impl PageIndexView for Empty {
        fn kind_of(&self, _: &TreePath) -> Option<EntryKind> {
            None
        }
        fn page_url(&self, _: &TreePath) -> Option<String> {
            None
        }
        fn asset_url(&self, _: &TreePath) -> String {
            String::new()
        }
    }
    let renderer = PulldownRenderer::new(&Empty);
    let worker = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let n = 30_000;
            let source = format!("{}a{}", "![".repeat(n), "](u)".repeat(n));
            let start = Instant::now();
            let page = renderer.render(&path(), source.as_bytes());
            assert_eq!(page.links.len(), 1);
            assert!(page.links.iter().all(|link| link.text == "a"));
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{:?}",
                start.elapsed()
            );
        })
        .unwrap();
    worker.join().unwrap();
}
mod pipeline_tests {
    use super::*;
    use plainbase_domain::discussion::{
        AnchorSelection, SelectionRequest, SelectionResolver, SelectionResult, Spa,
    };
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    const SELECTION: &str = include_str!("../tests/fixtures/renderer/selection.md");
    #[derive(Debug)]
    enum Token {
        Words(Vec<String>),
        // A heading closes the current section and opens the next; its words belong to no body.
        Boundary,
    }

    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn element() -> impl Strategy<Value = (String, Vec<Token>)> {
        let text = prop::collection::vec("[a-z]{3,8}", 1..=5);
        (
            0u8..16,
            1usize..=4,
            text.clone(),
            prop::option::weighted(0.6, text.clone()),
            prop::option::weighted(0.6, text),
        )
            .prop_map(|(kind, level, heading, lead, tail)| {
                let body = heading.join(" ");
                let title = format!("{} {body}", "#".repeat(level));
                let mut tokens = Vec::new();
                let markdown = match kind {
                    0 => {
                        tokens.push(Token::Boundary);
                        title
                    }
                    // One blockquote or list item whose heading has optional sibling text in the same container,
                    // so the section boundary must split the container's own text exactly at the heading.
                    1 | 2 => {
                        let (prefix, continuation) = if kind == 1 {
                            ("> ", "> ")
                        } else {
                            ("- ", "  ")
                        };
                        let mut s = prefix.to_owned();
                        if let Some(w) = lead {
                            s.push_str(&w.join(" "));
                            s.push('\n');
                            s.push_str(continuation);
                            tokens.push(Token::Words(w));
                        }
                        s.push_str(&title);
                        tokens.push(Token::Boundary);
                        if let Some(w) = tail {
                            s.push('\n');
                            s.push_str(continuation);
                            s.push_str(&w.join(" "));
                            tokens.push(Token::Words(w));
                        }
                        s
                    }
                    8..=15 => {
                        let nested_words = lead.unwrap_or_else(|| vec!["nested".to_owned()]);
                        let nested = nested_words.join(" ");
                        tokens.push(Token::Words(heading));
                        tokens.push(Token::Words(nested_words));
                        match kind {
                            8 => format!("- {body}\n  - {nested}"),
                            9 => format!("- {body}\n  1. {nested}"),
                            10 => format!("- {body}\n  ```\n  {nested}\n  ```"),
                            11 => format!("- {body}\n  > {nested}"),
                            12 => format!("- {body}\n  ***\n  {nested}"),
                            13 | 15 => {
                                let row_words = tail.unwrap_or_else(|| vec!["row".to_owned()]);
                                let row = row_words.join(" ");
                                tokens.push(Token::Words(row_words));
                                if kind == 13 {
                                    format!("- {body}\n  | {nested} |\n  | --- |\n  | {row} |")
                                } else {
                                    // A light table cannot interrupt the item's paragraph.
                                    format!("- {body}\n  {nested} | {row}\n  --- | ---")
                                }
                            }
                            // Indentation alone cannot interrupt the item's paragraph.
                            _ => format!("- {body}\n      {nested}"),
                        }
                    }
                    _ => {
                        tokens.push(Token::Words(heading));
                        match kind {
                            3 => body,
                            4 => format!("> {body}"),
                            5 => format!("- {body}"),
                            6 => format!("```\n{body}\n```"),
                            _ => format!("*{body}*"),
                        }
                    }
                };
                (markdown, tokens)
            })
    }

    #[test]
    fn sections_partition_the_body_per_section_word_sequences_match_the_oracle_exactly() {
        let renderer = renderer();
        let source_path = TreePath::require("prop/page.md").unwrap();
        let mut runner = TestRunner::new(Config {
            cases: 1000,
            rng_seed: RngSeed::Fixed(0x50424d44),
            failure_persistence: None,
            ..Config::default()
        });
        runner
            .run(&prop::collection::vec(element(), 0..=15), |elements| {
                let source = elements
                    .iter()
                    .map(|e| e.0.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let mut expected = Vec::new();
                let mut current = Vec::new();
                // A heading section is emitted even when empty; the preamble only when it has words.
                let mut open = false;
                let mut boundaries = 0;
                for (_, tokens) in &elements {
                    for token in tokens {
                        match token {
                            Token::Words(w) => current.extend(w.iter().cloned()),
                            Token::Boundary => {
                                if open || !current.is_empty() {
                                    expected.push(std::mem::take(&mut current));
                                }
                                open = true;
                                boundaries += 1;
                            }
                        }
                    }
                }
                if open || !current.is_empty() {
                    expected.push(current);
                }
                let page = renderer.render(&source_path, source.as_bytes());
                // Word equality excludes presentation separators and catches loss, duplication and heading leakage.
                prop_assert_eq!(
                    page.sections
                        .iter()
                        .map(|s| words(&s.text))
                        .collect::<Vec<_>>(),
                    expected,
                    "{}",
                    source
                );
                // The section ids are the page's heading ids in document order, nested headings included.
                prop_assert_eq!(
                    page.sections
                        .iter()
                        .filter_map(|s| s.heading_id.as_ref())
                        .collect::<Vec<_>>(),
                    page.headings.iter().map(|h| &h.id).collect::<Vec<_>>()
                );
                prop_assert_eq!(page.headings.len(), boundaries);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn determinism_rel_renders_byte_identical_warm_renderer_vs_a_fresh_one() {
        let index = FixtureIndex::new();
        let warm = PulldownRenderer::new(&index);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/demo-docs");
        let mut pages: Vec<_> = index
            .kinds
            .iter()
            .filter(|(_, k)| **k == EntryKind::Page)
            .map(|(p, _)| p)
            .collect();
        pages.sort();
        assert_eq!(pages.len(), 41);
        // Render every page once first, so any leaked state differs from a fresh instance's empty state.
        for path in &pages {
            warm.render(
                &TreePath::require(path).unwrap(),
                &std::fs::read(root.join(path)).unwrap(),
            );
        }
        for path in pages {
            let raw = std::fs::read(root.join(path)).unwrap();
            let path = TreePath::require(path).unwrap();
            // A fresh instance cannot accumulate the same leaked state as the warmed renderer. Whole-page
            // equality covers the HTML, headings with their byte fields, links, sections and blocks.
            let fresh = PulldownRenderer::new(&index);
            assert_eq!(
                warm.render(&path, &raw),
                fresh.render(&path, &raw),
                "{path:?}"
            );
        }
    }

    fn selection(selected: &str) -> plainbase_domain::discussion::QuoteCapture {
        let renderer = renderer();
        let raw = SELECTION.as_bytes();
        let page = renderer.render(&TreePath::require("selection.md").unwrap(), raw);
        let block = page
            .blocks
            .iter()
            .find(|b| b.kind == SourceBlockKind::Paragraph)
            .unwrap();
        let result = SelectionResolver::resolve(
            raw,
            &page.blocks,
            &page.headings,
            &SelectionRequest::Spa(Spa {
                block_start: i64::from(block.start),
                block_end: i64::from(block.end),
                selected_text: selected.to_owned(),
            }),
        )
        .unwrap();
        match result {
            SelectionResult::Resolved(capture) => capture,
            SelectionResult::Refused(r) => panic!("expected resolved quote, got {}", r.code()),
        }
    }

    #[test]
    fn rendered_block_offsets_narrow_a_multibyte_selection() {
        let capture = selection("é 漢 😀");
        let capture = capture.fields();
        assert_eq!(capture.selection, AnchorSelection::Narrowed);
        // Public offsets index authoritative UTF-8 bytes, including the BOM and frontmatter.
        assert_eq!(
            &SELECTION[capture.byte_start as usize..capture.byte_end as usize],
            "é 漢 😀"
        );
        assert_eq!(
            capture.body_start as usize,
            FrontmatterBlock::detect(SELECTION.as_bytes()).body_start()
        );
    }

    #[test]
    fn snapping_to_a_rendered_paragraph_keeps_its_crlf() {
        let capture = selection("not present");
        assert_eq!(capture.fields().selection, AnchorSelection::Snapped);
        assert!(capture.fields().quote.ends_with("\r\n"));
    }

    #[test]
    fn rendered_block_offsets_narrow_multibyte_selection() {
        // Rust runs the same byte-selection path natively, without a separate image runner.
        rendered_block_offsets_narrow_a_multibyte_selection();
    }
}

fn slices<'a>(source: &'a str, page: &RenderedPage, kind: SourceBlockKind) -> Vec<&'a str> {
    page.blocks
        .iter()
        .filter(|b| b.kind == kind)
        .map(|b| &source[b.start as usize..b.end as usize])
        .collect()
}

#[test]
fn literal_source_slices_keep_paragraph_endings_and_distinguish_fenced_from_indented_code_endings()
{
    let source = include_str!("../tests/fixtures/renderer/literal-slices.md");
    let page = range_page(source.as_bytes());
    assert_eq!(
        slices(source, &page, SourceBlockKind::Paragraph),
        vec!["paragraph with a newline\n"]
    );
    let code = slices(source, &page, SourceBlockKind::Code);
    assert_eq!(code.len(), 4);
    assert!(code.contains(&"```kotlin\nval fenced = true\n```"));
    assert!(code.contains(&"top-level indented code\n"));
    assert!(code.contains(&"blockquote indented code\n"));
    assert!(code.contains(&"nested list indented code\n"));
}

#[test]
fn callout_body_paragraph_range_starts_after_the_note_marker_line() {
    let source = include_str!("../tests/fixtures/renderer/callout-note-body.md");
    let page = range_page(source.as_bytes());
    let paragraphs = slices(source, &page, SourceBlockKind::Paragraph);
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(paragraphs, vec!["callout body\n"]);
}

#[test]
fn leading_indented_blockquote_code_starts_no_earlier_than_its_blockquote() {
    let source = include_str!("../tests/fixtures/renderer/indented-quote-code.md");
    let page = range_page(source.as_bytes());
    let blockquotes = page
        .blocks
        .iter()
        .filter(|b| b.kind == SourceBlockKind::Blockquote)
        .collect::<Vec<_>>();
    let codes = page
        .blocks
        .iter()
        .filter(|b| b.kind == SourceBlockKind::Code)
        .collect::<Vec<_>>();
    assert_eq!(blockquotes.len(), 1);
    assert_eq!(codes.len(), 1);
    let blockquote = blockquotes[0];
    let code = codes[0];
    assert!(code.start >= blockquote.start);
}

#[test]
fn leading_indented_list_item_code_starts_no_earlier_than_its_list_item() {
    let source = include_str!("../tests/fixtures/renderer/indented-item-code.md");
    let page = range_page(source.as_bytes());
    let items = page
        .blocks
        .iter()
        .filter(|b| b.kind == SourceBlockKind::ListItem)
        .collect::<Vec<_>>();
    let codes = page
        .blocks
        .iter()
        .filter(|b| b.kind == SourceBlockKind::Code)
        .collect::<Vec<_>>();
    assert_eq!(items.len(), 1);
    assert_eq!(codes.len(), 1);
    let item = items[0];
    let code = codes[0];
    assert!(code.start >= item.start);
    assert!(code.end <= item.end);
}

#[test]
fn valid_multibyte_utf8_range_uses_byte_offsets() {
    let source = include_str!("../tests/fixtures/renderer/native-multibyte.md");
    let page = range_page(source.as_bytes());
    assert_eq!(page.blocks.len(), 1);
    let block = &page.blocks[0];
    assert_eq!(
        (block.start as usize, block.end as usize),
        (0, source.len())
    );
    assert_eq!(
        slices(source, &page, SourceBlockKind::Paragraph),
        vec![source]
    );
}

#[test]
fn escaped_html_comments_carry_source_ranges_across_line_endings_and_containers() {
    let cases =
        rows(include_str!("../tests/fixtures/renderer/html-comments.tsv")).collect::<Vec<_>>();
    assert_eq!(cases.len(), 6);
    for row in cases {
        let source = unhex(row[0]);
        let page = range_page(source.as_bytes());
        let comments = page
            .blocks
            .iter()
            .filter(|b| b.kind == SourceBlockKind::HtmlBlock)
            .collect::<Vec<_>>();
        assert_eq!(comments.len(), 1);
        let b = comments[0];
        assert_eq!(&source[b.start as usize..b.end as usize], unhex(row[1]));
        let range = format!("{}-{}", b.start, b.end);
        assert_eq!(
            attrs(&page.html, "data-pb-src")
                .iter()
                .filter(|&&value| value == range)
                .count(),
            1
        );
        assert!(page.html.contains(&format!("<p data-pb-src=\"{range}\">")));
        assert!(page.html.contains("&lt;!--"));
        let mut html = page.html.clone();
        for value in attrs(&page.html, "data-pb-src") {
            html = html.replace(&format!(" data-pb-src=\"{value}\""), "");
        }
        assert_eq!(html, unhex(row[2]));
    }
}

#[test]
fn heading_supplement_keeps_realistic_text_levels_and_ids() {
    let cases = rows(include_str!("../tests/fixtures/renderer/headings.tsv")).collect::<Vec<_>>();
    assert_eq!(cases.len(), 22);
    for row in cases {
        let page = range_page(unhex(row[0]).as_bytes());
        assert_eq!(page.headings.len(), 1);
        let heading = &page.headings[0];
        assert_eq!(
            (heading.level, heading.text.as_str(), heading.id.as_str()),
            (
                row[1].parse::<i32>().unwrap(),
                unhex(row[2]).as_str(),
                row[3]
            )
        );
    }
}

#[test]
fn extended_autolinks_follow_url_email_boundary_and_trimming_rules() {
    let cases = rows(include_str!("../tests/fixtures/renderer/autolinks.tsv")).collect::<Vec<_>>();
    assert_eq!(cases.len(), 43);
    for row in cases {
        let input = unhex(row[0]);
        let expected = unhex(row[1]);
        let found = crate::autolink::find(&input)
            .into_iter()
            .map(|link| format!("{}{}", link.prefix, &input[link.range]))
            .collect::<Vec<_>>();
        assert_eq!(
            found,
            if expected.is_empty() {
                vec![]
            } else {
                vec![expected]
            },
            "{input}"
        );
    }
}

fn hook(name: &str) -> String {
    let cases = rows(include_str!("../tests/fixtures/renderer/hooks.tsv")).collect::<Vec<_>>();
    assert_eq!(cases.len(), 12);
    unhex(cases.iter().find(|r| r[0] == name).unwrap()[1])
}

#[test]
fn footnotes_use_case_folded_labels_and_do_not_enter_link_reports() {
    let page = range_page(hook("footnotes").as_bytes());
    assert!(page.links.is_empty());
    assert_eq!(attrs(&page.html, "href"), vec!["#fn:1"]);
    assert_eq!(attrs(&page.html, "id"), vec!["fn:1"]);
    assert!(
        page.html
            .contains("class=\"footnote-definition-label\">1</sup>")
    );
    let page = range_page(hook("footnote-heading").as_bytes());
    assert_eq!(page.headings[0].text, "Intro");
    assert_eq!(page.headings[0].id, "intro");
}

#[test]
fn definition_lists_single_tilde_and_caution_keep_their_hooks() {
    let page = range_page(hook("definitions").as_bytes());
    assert!(page.html.contains("<dl data-pb-src="));
    assert!(page.html.contains("<dt data-pb-src="));
    assert!(page.html.contains("<dd data-pb-src="));
    assert!(page.html.contains("<del>strike</del>"));
    let page = range_page(hook("caution").as_bytes());
    assert!(
        page.html
            .contains("data-pb-callout=\"caution\" role=\"note\" data-pb-src=")
    );
    assert!(
        page.html
            .contains("<p class=\"pb-callout-title\">CAUTION</p>")
    );
    assert!(page.html.contains(">===</p>"));
}

#[test]
fn fragment_footnotes_stay_literal_without_page_ids() {
    let html = renderer().render_fragment(&path(), &hook("fragment-footnote"));
    assert!(html.contains("[^1]"));
    assert!(!html.contains("fn:"));
    assert!(!html.contains(" id="));
    assert!(!html.contains("data-pb-src"));
    assert!(!html.contains("data-pb-link-src"));
}

#[test]
fn autolinks_skip_code_links_images_and_html_and_keep_heading_text() {
    let page = range_page(hook("exclusions").as_bytes());
    assert_eq!(
        page.links
            .iter()
            .map(|l| l.target.as_str())
            .collect::<Vec<_>>(),
        vec!["y", "i.png"]
    );
    let page = range_page(hook("nested-link").as_bytes());
    assert_eq!(
        page.links
            .iter()
            .map(|l| l.target.as_str())
            .collect::<Vec<_>>(),
        vec!["e", "https://b.c"]
    );
    assert_eq!(page.links[0].text, "a https://b.c d and www.x.io");
    assert_eq!(page.links[1].text, "https://b.c");
    let page = range_page(hook("bare-heading").as_bytes());
    assert_eq!(page.headings[0].text, "See https://x.io for docs");
    assert_eq!(page.headings[0].id, "see-httpsxio-for-docs");
    assert_eq!(page.links[0].target, "https://x.io");
}

#[test]
fn image_alt_swallows_child_links_and_reports_outer_links_in_start_order() {
    let page = range_page(hook("nested-alt").as_bytes());
    assert_eq!(page.links.len(), 1);
    assert_eq!(page.links[0].text, "outer inner link");
    assert_eq!(attr(&page.html, "alt"), Some("outer inner link"));
    assert_eq!(page.html.matches("<img").count(), 1);
    let page = range_page(hook("link-order").as_bytes());
    assert_eq!(
        page.links
            .iter()
            .map(|l| (l.target.as_str(), l.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("page.md", "badge"), ("badge.png", "badge")]
    );
}

#[test]
fn rendered_sections_pass_through_the_domain_splitter() {
    use plainbase_domain::{
        page::{IndexedPage, PageId},
        root::RootName,
        service::SectionSplitter,
    };
    let golden = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../server/src/test/resources/golden/search/sections.tsv"
    ));
    let expected = rows(golden).collect::<Vec<_>>();
    assert_eq!(expected.len(), 7);
    let mut count = 0;
    let mut extracted_count = 0;
    for rel in ["guides/deploy-guide.md", "index.md"] {
        let raw = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../fixtures/demo-docs")
                .join(rel),
        )
        .unwrap();
        let path = TreePath::require(rel).unwrap();
        let rendered = renderer().render(&path, &raw);
        let extracted = renderer().sections(&path, &raw);
        let frontmatter = FrontmatterReader.parse(&raw);
        let page = IndexedPage {
            id: PageId::require(include_str!("../tests/fixtures/renderer/page-id.txt").trim_end())
                .unwrap(),
            root: RootName::PRIMARY,
            path,
            slug: String::new(),
            url_path: None,
            title: frontmatter.scalar("title").unwrap().to_owned(),
            frontmatter,
            materialized: false,
            markdown: String::new(),
            content_hash: String::new(),
            commit: None,
            headings: rendered.headings,
            links: rendered.links,
            render: Default::default(),
        };
        let expected = expected
            .iter()
            .filter(|row| row[0] == rel)
            .collect::<Vec<_>>();
        for (sections, count) in [
            (&rendered.sections, &mut count),
            (&extracted, &mut extracted_count),
        ] {
            let documents = SectionSplitter.split(&page, sections).unwrap();
            assert_eq!(documents.sections.len(), expected.len());
            for (document, row) in documents.sections.iter().zip(&expected) {
                assert_eq!(document.heading_id.as_deref().unwrap_or("-"), row[1]);
                assert_eq!(document.heading_path.join("|"), row[2]);
                assert_eq!(document.body, unescape(row[3]), "{rel} {}", row[1]);
                *count += 1;
            }
        }
    }
    assert_eq!(count, 7);
    assert_eq!(extracted_count, 7);
}

#[test]
fn section_extraction_matches_fixture_renders_across_line_endings() {
    let index = FixtureIndex::new();
    let renderer = PulldownRenderer::new(&index);
    let check = |name: &str, path: &TreePath, source: &[u8]| {
        let compare = |variant: &str, source: &[u8]| {
            assert_eq!(
                renderer.sections(path, source),
                renderer.render(path, source).sections,
                "{name} ({variant})"
            );
        };
        compare("original", source);
        for (variant, ending) in [("CRLF", b"\r\n".as_slice()), ("CR", b"\r".as_slice())] {
            let mut rewritten = Vec::new();
            for line in source.split_inclusive(|&byte| byte == b'\n') {
                if let Some(line) = line.strip_suffix(b"\n") {
                    rewritten.extend_from_slice(line.strip_suffix(b"\r").unwrap_or(line));
                    rewritten.extend_from_slice(ending);
                } else {
                    rewritten.extend_from_slice(line);
                }
            }
            compare(variant, &rewritten);
        }
    };

    let demo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/demo-docs");
    let mut demo_pages: Vec<_> = index.urls.keys().collect();
    demo_pages.sort_unstable();
    for rel in demo_pages {
        let source = std::fs::read(demo_root.join(rel)).unwrap();
        check(rel, &TreePath::require(rel).unwrap(), &source);
    }

    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/renderer");
    let fixture_path = path();
    for (file, data, source_column) in [
        ("inputs.tsv", INPUTS, 1),
        ("invalid.tsv", INVALID, 1),
        (
            "hooks.tsv",
            include_str!("../tests/fixtures/renderer/hooks.tsv"),
            1,
        ),
        (
            "headings.tsv",
            include_str!("../tests/fixtures/renderer/headings.tsv"),
            0,
        ),
        (
            "autolinks.tsv",
            include_str!("../tests/fixtures/renderer/autolinks.tsv"),
            0,
        ),
        (
            "html-blocks.tsv",
            include_str!("../tests/fixtures/renderer/html-blocks.tsv"),
            0,
        ),
        (
            "html-comments.tsv",
            include_str!("../tests/fixtures/renderer/html-comments.tsv"),
            0,
        ),
        ("ranges-inputs.tsv", RANGES_INPUTS, 2),
    ] {
        for (row_index, row) in rows(data).enumerate() {
            let path = if file == "ranges-inputs.tsv" {
                &TreePath::require(row[1]).unwrap()
            } else {
                &fixture_path
            };
            check(
                &format!("{file} row {}", row_index + 1),
                path,
                &bytes(row[source_column]),
            );
        }
    }
    for entry in std::fs::read_dir(fixture_root).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_str().unwrap();
        if name.ends_with(".md") {
            check(
                name,
                &TreePath::require(name).unwrap(),
                &std::fs::read(entry.path()).unwrap(),
            );
        }
    }
    for (group, rows) in heading_id_groups() {
        let markdown = rows
            .iter()
            .map(|row| row[1].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        check(&group, &fixture_path, markdown.as_bytes());
    }
}

#[test]
fn decoded_destinations_titles_and_image_alt_are_escaped_once() {
    let page = range_page(hook("decoded-target").as_bytes());
    assert_eq!(page.links.len(), 1);
    assert_eq!(page.links[0].target, "a*b&c.md");
    assert_eq!(
        attr(&page.html, "data-pb-link-target"),
        Some("a*b&amp;c.md")
    );
    assert_eq!(attr(&page.html, "title"), Some("title &lt;&amp;&gt;"));
    let page = range_page(hook("escaped-alt").as_bytes());
    assert_eq!(page.links.len(), 1);
    assert_eq!(page.links[0].text, "a & \"b\" c");
    assert_eq!(attr(&page.html, "alt"), Some("a &amp; &quot;b&quot; c"));
    assert_eq!(attr(&page.html, "title"), Some("title &lt;&amp;&gt;"));
    assert!(!page.html.contains("<tag>"));
    assert!(attr(&page.html, "src").is_none());
}
