//! Port of `server/src/main/kotlin/com/plainbase/frameworks/markdown/FlexmarkRenderer.kt`.

use crate::{CalloutAdapter, HtmlLink, HtmlResolution, NodeKind, SourceTree, write_html};
use plainbase_domain::{
    content::TreePath,
    kt,
    model::PageLink,
    page::{FrontmatterBlock, Heading, PageIndexView},
    render::{HeadingIdAllocator, MarkdownRenderer, RenderedPage, RenderedSection, SourceBlock},
    service::{LinkContext, LinkResolver},
};
use std::{borrow::Cow, fmt, ops::Range, sync::Arc};

/// The single Markdown adapter: one body parse supplies HTML, anchors, links, search text and ranges.
/// The index is root-scoped; all mutable state belongs to an individual render call.
pub struct FlexmarkRenderer {
    index: Arc<dyn PageIndexView>,
}

impl fmt::Debug for FlexmarkRenderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlexmarkRenderer").finish_non_exhaustive()
    }
}

impl FlexmarkRenderer {
    pub fn new(index: Arc<dyn PageIndexView>) -> Self {
        Self { index }
    }

    fn resolve(
        &self,
        tree: &mut SourceTree<'_>,
        source_path: &TreePath,
        body_start: Option<usize>,
        page_anchors: bool,
    ) -> (
        HtmlResolution,
        Vec<Heading>,
        Vec<PageLink>,
        Vec<SourceBlock>,
    ) {
        let mut resolution = HtmlResolution::default();
        let mut allocator = HeadingIdAllocator::new();
        let resolver = LinkResolver::new(self.index.as_ref());
        let mut headings = Vec::new();
        let mut links = Vec::new();
        let mut blocks = Vec::new();
        let order = tree.preorder();
        let mut link_text = link_texts(tree, &order);
        // Arena identities give constant-time lookups; output vectors preserve document order.
        for id in order {
            if let Some(range) = body_start.and_then(|start| absolute(tree.block_range(id), start))
            {
                let node = &tree.nodes[id];
                // The source tree already uses UTF-8 bytes. Never narrow a range by wrapping its bounds.
                if let (Some(kind), Ok(start), Ok(end)) = (
                    node.kind.block_kind(),
                    i32::try_from(range.start),
                    i32::try_from(range.end),
                ) {
                    blocks.push(SourceBlock { start, end, kind });
                    resolution.source_ranges.insert(id, range);
                }
            }
            if let NodeKind::Heading(level) = tree.nodes[id].kind {
                let text = tree.collect_text(id).unwrap_or_default();
                let anchor = allocator.allocate(&text);
                let range = resolution.source_ranges.get(&id);
                headings.push(Heading {
                    id: anchor.clone(),
                    level: i32::from(level),
                    text,
                    byte_start: range.map(|r| r.start),
                    byte_end: range.map(|r| r.end),
                });
                if page_anchors {
                    resolution.heading_ids.insert(id, anchor);
                }
            }
            // Undefined references are prose, not phantom broken links. Every navigable node is routed.
            if let Some(target) = tree.raw_target(id) {
                let context = if matches!(tree.nodes[id].kind, NodeKind::Link { image: true, .. }) {
                    LinkContext::Image
                } else {
                    LinkContext::Ordinary
                };
                // Preserve authored escapes, entities and controls. The domain resolver alone owns schemes.
                let outcome = resolver.resolve(source_path, &target, context);
                resolution.links.insert(
                    id,
                    HtmlLink {
                        outcome: outcome.clone(),
                        target: Some(target.clone()),
                        source_range: body_start
                            .and_then(|start| absolute(tree.link_range(id), start))
                            .filter(|range| {
                                i32::try_from(range.start).is_ok()
                                    && i32::try_from(range.end).is_ok()
                            }),
                    },
                );
                // Keep text and target with the outcome so diagnostics never need to resolve again.
                links.push(PageLink {
                    target,
                    text: link_text[id].take().unwrap_or_default(),
                    outcome,
                });
            }
        }
        (resolution, headings, links, blocks)
    }
}

impl MarkdownRenderer for FlexmarkRenderer {
    fn render(&self, source_path: &TreePath, source: &[u8]) -> RenderedPage {
        // Only the authoritative byte detector handles frontmatter. Values are parsed by the indexer.
        // The body parser has no frontmatter extension that could reinterpret the sliced body.
        let start = FrontmatterBlock::detect(source).body_start();
        let valid = std::str::from_utf8(&source[start..]).ok();
        // Malformed bodies retain the JVM replacement behavior but cannot claim original byte ranges.
        let body = valid.map_or_else(
            || Cow::Owned(kt::decode_to_string(&source[start..])),
            Cow::Borrowed,
        );
        let mut tree = SourceTree::parse(&body);
        let callouts = CalloutAdapter::apply(&mut tree);
        let (resolution, headings, links, blocks) =
            self.resolve(&mut tree, source_path, valid.map(|_| start), true);
        let html = write_html(&tree, &resolution, &callouts);
        // Search slices reuse the same heading identities and parse, including headings inside containers.
        let sections = tree
            .sections()
            .into_iter()
            .map(|section| RenderedSection {
                heading_id: section
                    .heading
                    .and_then(|id| resolution.heading_ids.get(&id).cloned()),
                text: section.text,
            })
            .collect();
        RenderedPage {
            html,
            headings,
            links,
            sections,
            blocks,
        }
    }

    fn render_fragment(&self, source_path: &TreePath, markdown: &str) -> String {
        // Fragments keep leading delimiters as Markdown and emit neither page anchors nor source ranges.
        let mut tree = SourceTree::parse(markdown);
        let callouts = CalloutAdapter::apply(&mut tree);
        let (resolution, _, _, _) = self.resolve(&mut tree, source_path, None, false);
        write_html(&tree, &resolution, &callouts)
    }
}

#[must_use]
fn absolute(range: Option<Range<usize>>, start: usize) -> Option<Range<usize>> {
    let range = range?;
    Some(range.start.checked_add(start)?..range.end.checked_add(start)?)
}

fn link_texts(tree: &mut SourceTree<'_>, order: &[usize]) -> Vec<Option<String>> {
    let mut saved = Vec::new();
    // Collapse completed child links to their collected text, then restore the exact tree before rendering.
    // Each edge is visited once, rather than rescanning every nested image's descendants. Copying the
    // resulting text costs only the bytes that the PageLink output itself must own.
    for &id in order.iter().rev() {
        if matches!(tree.nodes[id].kind, NodeKind::Link { .. }) && !tree.is_undefined_ref(id) {
            let text = tree.collect_text(id).unwrap_or_default();
            let node = &mut tree.nodes[id];
            let kind = std::mem::replace(&mut node.kind, NodeKind::Text(text));
            saved.push((id, kind, std::mem::take(&mut node.children)));
        }
    }
    let mut texts = vec![None; tree.nodes.len()];
    for (id, kind, children) in saved {
        let node = &mut tree.nodes[id];
        if let NodeKind::Text(text) = std::mem::replace(&mut node.kind, kind) {
            texts[id] = Some(text);
        }
        node.children = children;
    }
    texts
}

#[cfg(test)]
mod tests {
    use super::*;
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
        "/tests/fixtures/render/inputs.tsv"
    ));
    const ORACLE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/render/oracle.tsv"
    ));
    const DEPARTURES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/render/departures.tsv"
    ));
    const INVALID: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/render/invalid-oracle.tsv"
    ));
    const HEADING_IDS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../server/src/test/resources/golden/heading-ids.tsv"
    ));
    const LINK_RESOLUTION: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../server/src/test/resources/golden/link-resolution.tsv"
    ));
    const RANGES_INPUTS: &str = include_str!("../tests/fixtures/render/ranges-inputs.tsv");
    const RANGES_ORACLE: &str = include_str!("../tests/fixtures/render/ranges-oracle.tsv");
    const CORE_ORACLE: &str = include_str!("../tests/fixtures/render/core-oracle.tsv");
    const SOURCE_TREE_DEPARTURES: &str =
        include_str!("../tests/fixtures/render/source-tree-departures.tsv");

    fn range_input(name: &str) -> String {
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

    fn assert_jvm_blocks(name: &str, page: &RenderedPage) {
        let expected = rows(RANGES_ORACLE).find(|r| r[0] == name).unwrap();
        let actual = page
            .blocks
            .iter()
            .map(|b| format!("{}-{}-{:?}", b.start, b.end, b.kind).to_ascii_uppercase())
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(actual, expected[6].replace('_', ""), "{name}");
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
        fn page_url(&self, path: &TreePath) -> String {
            self.urls[&path.value()].clone()
        }
        fn asset_url(&self, path: &TreePath) -> String {
            format!("/assets/docs/{}", PercentCoding::encode_path(&path.value()))
        }
        fn case_insensitive_matches(&self, path: &TreePath) -> Vec<TreePath> {
            let target = kt::lowercase(&path.value());
            self.kinds
                .keys()
                .filter(|key| kt::lowercase(key) == target && **key != path.value())
                .map(|key| TreePath::require(key).unwrap())
                .collect()
        }
    }

    fn renderer() -> FlexmarkRenderer {
        FlexmarkRenderer::new(Arc::new(FixtureIndex::new()))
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

    #[test]
    fn heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens() {
        let mut groups: IndexMap<String, Vec<Vec<String>>> = IndexMap::new();
        for row in rows(HEADING_IDS) {
            groups
                .entry(row[0].to_owned())
                .or_default()
                .push(row.into_iter().map(unescape).collect());
        }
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
    fn reference_destinations_rejected_by_commonmark_remain_inert_literal_text() {
        let page = page("reference-hostile");
        // CommonMark rejects an unescaped `<` in an angle destination; it stays prose, without a link.
        assert!(page.links.is_empty());
        assert!(!page.html.contains("href="));
        assert_eq!(attr(&page.html, "onclick"), None);
        assert!(attr(&page.html, "data-pb-src").is_some());
        assert!(page.html.contains("[Missing][target]"));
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
        assert_eq!((h.byte_start, h.byte_end), (Some(0), Some(61)));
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
        for kind in "note tip important warning caution".split(' ') {
            assert!(page.html.contains(&format!("data-pb-callout=\"{kind}\"")));
        }
        assert!(page.html.contains("<p class=\"pb-callout-title\">NOTE</p>"));
        assert!(
            page.html
                .contains("<p class=\"pb-callout-title\">CAUTION</p>")
        );
        assert!(!page.html.contains("[!NOTE]"));
        assert_eq!(
            sections(&page),
            "note body\ntip body\nimportant body\nwarning body\ncaution body"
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
    fn keeps_ordinary_unknown_later_escaped_entity_code_and_defined_reference_markers_ordinary() {
        let html = page("ordinary").html;
        assert!(!html.contains("data-pb-callout"));
        for text in "[!UNKNOWN]|[!TIP]|[!WARNING]|[!CAUTION] same line stays ordinary|href=\"https://example.test\"".split('|') {
            assert!(html.contains(text), "{text}");
        }
    }
    #[test]
    fn renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once() {
        let page = page("tasks");
        for text in "class=\"task-list-item-checkbox\"|aria-label=\"Completed task\"|aria-label=\"Incomplete task\"|checked=\"checked\"|disabled=\"disabled\"|outer open|nested done|nested uppercase|inline [x] prose|- [ ] code".split('|') {
            assert!(page.html.contains(text), "{text}");
        }
        assert_eq!(
            sections(&page),
            "outer open\n\n\nnested done\n\nnested uppercase\nordered done\n\nordered open\nloose open\n\ncontinuation\ninline x prose and - [ ] code"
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
        assert_eq!(sections(&page), "See after and blocked.\n\n\nNested body|");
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
        let renderer = FlexmarkRenderer::new(Arc::new(FixtureIndex {
            kinds: HashMap::from([("page.md".to_owned(), EntryKind::Page)]),
            urls: HashMap::from([("page.md".to_owned(), "/docs/page".to_owned())]),
        }));
        let page = renderer.render(
            &TreePath::require("page.md").unwrap(),
            input("native").as_bytes(),
        );
        for text in "data-pb-callout=\"note\"|class=\"task-list-item-checkbox\"|checked=\"checked\"|data-pb-link-error=\"blocked_scheme\"".split('|') {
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
    fn malformed_utf8_keeps_jvm_replacements_and_suppresses_every_source_range() {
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
    fn source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes() {
        let source = range_input("source-ranges");
        let body_start = FrontmatterBlock::detect(source.as_bytes()).body_start();
        assert_eq!(body_start, 34);
        let page = range_page(source.as_bytes());
        assert!(!page.blocks.is_empty());
        assert_jvm_blocks("source-ranges", &page);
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
            (SourceBlockKind::Code, "    indented code"),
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
        for snippet in ["```mermaid", "    indented code"] {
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
        assert_jvm_blocks("block-corpus", &page);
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
    fn escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans() {
        let slices = include_str!("../tests/fixtures/source-tree/html-slices.tsv");
        assert_eq!(rows(CORE_ORACLE).count(), 6);
        for (core, raw) in rows(CORE_ORACLE).zip(rows(slices).take(6)) {
            let source = range_input(core[0]);
            assert_eq!(source, unhex(raw[0]));
            let page = range_page(source.as_bytes());
            assert_jvm_blocks(core[0], &page);
            let blocks: Vec<_> = page
                .blocks
                .iter()
                .filter(|b| b.kind == SourceBlockKind::HtmlBlock)
                .collect();
            assert_eq!(blocks.len(), 1);
            assert_eq!(
                &source[blocks[0].start as usize..blocks[0].end as usize],
                unhex(raw[1])
            );
            assert!(!page.html.contains("&gt; "));
            let mut html = page.html.clone();
            for value in attrs(&page.html, "data-pb-src") {
                html = html.replace(&format!(" data-pb-src=\"{value}\""), "");
            }
            assert_eq!(html, unhex(core[1]), "{}", core[0]);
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

    /// The page value a source-tree text field names, beside the JVM page projection's value.
    fn source_tree_field(name: &str, field: &str) -> (String, String) {
        let page = range_page(range_input(name).as_bytes());
        let oracle = rows(RANGES_ORACLE).find(|r| r[0] == name).unwrap();
        let (actual, column, part) = match field {
            "heading-id" => (page.headings[0].id.as_str(), 3, 0),
            "heading-text" => (page.headings[0].text.as_str(), 3, 2),
            "link-text" => (page.links[0].text.as_str(), 4, 1),
            "section-text" => (page.sections[0].text.as_str(), 5, 1),
            other => panic!("unknown field {other}"),
        };
        let jvm = unhex(oracle[column].split(',').next().unwrap());
        (
            actual.to_owned(),
            jvm.split('\u{1}').nth(part).unwrap().to_owned(),
        )
    }

    #[test]
    fn inherited_source_tree_departures_are_pinned_to_their_owner() {
        assert_eq!(rows(SOURCE_TREE_DEPARTURES).count(), 5);
        for row in rows(SOURCE_TREE_DEPARTURES) {
            assert_eq!(row[5], "source-tree");
            assert_eq!(range_input(row[0]), unhex(row[1]), "{} input", row[0]);
            let (actual, jvm) = source_tree_field(row[0], row[2]);
            assert_eq!(unhex(row[3]), jvm, "{} JVM", row[0]);
            assert_ne!(row[3], row[4], "{} no longer differs", row[0]);
            assert_eq!(actual, unhex(row[4]), "{} {}", row[0], row[2]);
        }
    }

    #[test]
    fn corrected_source_tree_text_matches_the_jvm_page_projection() {
        for (name, field) in [
            ("A-quote", "heading-id"),
            ("A-quote", "heading-text"),
            ("A-list", "section-text"),
            ("B-image-text", "link-text"),
            ("C-image", "section-text"),
            ("C-heading", "heading-text"),
            ("D-empty-cell", "section-text"),
        ] {
            let (actual, jvm) = source_tree_field(name, field);
            assert_eq!(actual, jvm, "{name} {field}");
        }
    }

    #[test]
    fn trailing_atx_heading_tab_stays_out_of_heading_html_and_text() {
        let source = range_input("TW-atx-heading-tab");
        let page = range_page(source.as_bytes());
        let oracle = rows(RANGES_ORACLE)
            .find(|r| r[0] == "TW-atx-heading-tab")
            .unwrap();
        assert_eq!(page.headings[0].text, "a");
        assert_eq!(page.headings[0].byte_end, Some(3));
        assert_eq!(page.html, unhex(oracle[1]));
        assert!(page.html.contains(">a</h1>"));
        assert_eq!(unhex(oracle[3]).split('\u{1}').next_back().unwrap(), "3");
    }

    #[test]
    fn link_source_ranges_obey_the_same_i32_limit_as_block_ranges() {
        let source = "[x](missing.md)";
        let renderer = renderer();
        let mut tree = SourceTree::parse(source);
        let callouts = CalloutAdapter::apply(&mut tree);
        let limit = i32::MAX as usize;
        for start in [limit - source.len(), limit - source.len() + 1, limit + 1] {
            let (resolution, _, _, blocks) =
                renderer.resolve(&mut tree, &path(), Some(start), true);
            let ranges: Vec<_> = resolution
                .links
                .values()
                .filter_map(|link| link.source_range.as_ref())
                .collect();
            if start == limit - source.len() {
                assert_eq!(ranges, vec![&(start..limit)]);
                assert_eq!(blocks.len(), 1);
            } else {
                assert!(ranges.is_empty(), "{start}: {ranges:?}");
                assert!(blocks.is_empty());
                assert!(resolution.source_ranges.is_empty());
                assert!(!write_html(&tree, &resolution, &callouts).contains("data-pb-link-src"));
            }
        }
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
    fn sections_split_at_nested_headings_and_keep_jvm_whitespace_rules() {
        let page = page("whitespace");
        assert_eq!(ids(&page), "nested|empty");
        assert_eq!(sections(&page), "Preamble|body\u{85}|");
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
    fn link_collection_matches_the_jvm_visitor_and_restores_tree_identity() {
        assert!(INPUTS.len() < 1_000_000);
        assert!(ORACLE.len() < 1_000_000);
        assert!(INVALID.len() < 1_000_000);
        assert!(DEPARTURES.len() < 1_000_000);
        assert_eq!(rows(INPUTS).count(), 39);
        assert_eq!(rows(ORACLE).count(), 39);
        assert_eq!(rows(DEPARTURES).count(), 4);
        let renderer = renderer();
        let mut mismatches = Vec::new();
        for row in rows(ORACLE) {
            let page = renderer.render(&path(), input(row[0]).as_bytes());
            let departure = rows(DEPARTURES).find(|d| d[0] == row[0]);
            if let Some(ref d) = departure {
                assert_ne!(
                    (&d[1], &d[2]),
                    (&row[1], &row[2]),
                    "{} no longer differs",
                    row[0]
                );
                assert!(!d[3].is_empty());
            }
            let expected = departure.as_ref().unwrap_or(&row);
            let targets: Vec<_> = if expected[1].is_empty() {
                vec![]
            } else {
                expected[1].split(',').map(unhex).collect()
            };
            let texts: Vec<_> = if expected[2].is_empty() {
                vec![]
            } else {
                expected[2]
                    .split(',')
                    .map(|v| unhex(v.strip_prefix("s:").unwrap()))
                    .collect()
            };
            if page.links.iter().map(|l| &l.target).collect::<Vec<_>>()
                != targets.iter().collect::<Vec<_>>()
                || page.links.iter().map(|l| &l.text).collect::<Vec<_>>()
                    != texts.iter().collect::<Vec<_>>()
            {
                mismatches.push(format!(
                    "{}: {:?} expected targets {:?}, texts {:?}",
                    row[0], page.links, targets, texts
                ));
            }
        }
        assert!(mismatches.is_empty(), "{mismatches:#?}");
    }

    #[test]
    fn cached_link_text_matches_direct_collection_on_the_fixture_corpus_without_changing_the_tree()
    {
        for row in rows(INPUTS) {
            let source = unhex(row[1]);
            let mut tree = SourceTree::parse(&source);
            CalloutAdapter::apply(&mut tree);
            let order = tree.preorder();
            let expected: Vec<_> = order
                .iter()
                .filter(|&&id| tree.raw_target(id).is_some())
                .map(|&id| (id, tree.collect_text(id)))
                .collect();
            let texts = link_texts(&mut tree, &order);
            assert_eq!(tree.preorder(), order);
            for (id, text) in expected {
                assert_eq!(texts[id], text, "{} node {id}", row[0]);
                assert_eq!(tree.collect_text(id), text, "{} restored node {id}", row[0]);
            }
        }
    }

    #[test]
    fn cached_nested_image_link_text_matches_the_jvm_and_restores_the_tree() {
        let source = range_input("cached-nested-image");
        let mut tree = SourceTree::parse(&source);
        let order = tree.preorder();
        let direct: Vec<_> = order
            .iter()
            .filter(|&&id| tree.raw_target(id).is_some())
            .map(|&id| (id, tree.collect_text(id)))
            .collect();
        let before: Vec<_> = tree
            .nodes
            .iter()
            .map(|n| (n.kind.clone(), n.children.clone()))
            .collect();
        let texts = link_texts(&mut tree, &order);
        assert_eq!(tree.preorder(), order);
        assert_eq!(
            tree.nodes
                .iter()
                .map(|n| (n.kind.clone(), n.children.clone()))
                .collect::<Vec<_>>(),
            before
        );
        let oracle = rows(RANGES_ORACLE)
            .find(|r| r[0] == "cached-nested-image")
            .unwrap();
        let expected: Vec<_> = oracle[4]
            .split(',')
            .map(|l| unhex(l).split('\u{1}').nth(1).unwrap().to_owned())
            .collect();
        assert_eq!(expected, ["a  b", "a  b"]);
        assert_eq!(direct.len(), expected.len());
        for ((id, original), jvm) in direct.iter().zip(expected) {
            assert_eq!(texts[*id].as_deref(), Some(jvm.as_str()));
            assert_eq!(&tree.collect_text(*id), original);
            // direct collection drops the blank reference inside the image too
            assert_eq!(original.as_deref(), Some(jvm.as_str()));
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
            fn page_url(&self, _: &TreePath) -> String {
                String::new()
            }
            fn asset_url(&self, _: &TreePath) -> String {
                String::new()
            }
        }
        let renderer = FlexmarkRenderer::new(Arc::new(Empty));
        let worker = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let n = 30_000;
                let source = format!("{}a{}", "![".repeat(n), "](u)".repeat(n));
                let start = Instant::now();
                let page = renderer.render(&path(), source.as_bytes());
                assert_eq!(page.links.len(), n);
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
}
