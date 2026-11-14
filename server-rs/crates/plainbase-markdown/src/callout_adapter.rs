//! Port of `server/src/main/kotlin/com/plainbase/frameworks/markdown/CalloutAdapter.kt`.

use crate::{NodeKind, SourceTree};
use indexmap::IndexMap;
use std::{fmt::Write, ops::Range};

/// The five deliberately narrow, fixed-format GitHub-style alert types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CalloutType {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutType {
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Tip => "tip",
            Self::Important => "important",
            Self::Warning => "warning",
            Self::Caution => "caution",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }

    #[must_use]
    fn marker(line: &str) -> Option<Self> {
        // Only ASCII spaces/tabs and one final backslash are accepted after the literal marker.
        let line = line.strip_suffix('\\').unwrap_or(line);
        match line.trim_end_matches([' ', '\t']) {
            "[!NOTE]" => Some(Self::Note),
            "[!TIP]" => Some(Self::Tip),
            "[!IMPORTANT]" => Some(Self::Important),
            "[!WARNING]" => Some(Self::Warning),
            "[!CAUTION]" => Some(Self::Caution),
            _ => None,
        }
    }
}

/// Callout types keyed by stable blockquote node identities, in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalloutMetadata {
    types: IndexMap<usize, CalloutType>,
}

impl CalloutMetadata {
    pub fn of(types: IndexMap<usize, CalloutType>) -> Self {
        Self { types }
    }

    #[must_use]
    pub fn type_of(&self, node: usize) -> Option<CalloutType> {
        self.types.get(&node).copied()
    }
}

/// Removes only the first literal marker line of a parsed blockquote. The body stays in the same
/// tree so links, headings, nested containers, source slices and collected text share one parse.
/// No modified Markdown is reparsed and no generated body HTML is trusted as raw HTML.
#[derive(Debug)]
pub struct CalloutAdapter;

impl CalloutAdapter {
    pub fn apply(document: &mut SourceTree<'_>) -> CalloutMetadata {
        let mut recognized = IndexMap::new();
        // Heap-backed traversal handles arbitrarily deep quotes without consuming the thread stack.
        for quote in document.preorder() {
            if document.nodes[quote].kind == NodeKind::Blockquote
                && let Some(kind) = Self::recognize(document, quote)
            {
                recognized.insert(quote, kind);
            }
        }
        CalloutMetadata::of(recognized)
    }

    fn recognize(document: &mut SourceTree<'_>, quote: usize) -> Option<CalloutType> {
        let paragraph = *document.nodes[quote].children.first()?;
        if !matches!(document.nodes[paragraph].kind, NodeKind::Paragraph { .. })
            || document.has_definition_start_in(
                document.nodes[quote].range.start..document.nodes[paragraph].range.start,
            )
        {
            return None;
        }
        let range = document.nodes[paragraph].range.clone();
        let chars = &document.source[range.clone()];
        // Both lone CR and LF end the marker line; CRLF consumes both bytes.
        let line_break = chars.find(['\r', '\n']);
        let line_end = line_break.unwrap_or(chars.len());
        let kind = CalloutType::marker(&chars[..line_end])?;
        // These offsets stay internal and index UTF-8 source bytes, not JVM UTF-16 units.
        let boundary = range.start
            + line_break.map_or(chars.len(), |i| {
                i + 1
                    + usize::from(
                        chars.as_bytes()[i] == b'\r' && chars.as_bytes().get(i + 1) == Some(&b'\n'),
                    )
            });
        if document.nodes[paragraph].children.iter().any(|&child| {
            document.nodes[child].range.start < boundary && document.is_defined_ref(child)
        }) {
            return None;
        }

        // Unlink inline nodes, retaining the original paragraph and wrapper source ranges.
        let mut children = std::mem::take(&mut document.nodes[paragraph].children);
        children.retain(|&child| document.nodes[child].range.start >= boundary);
        let empty = children.is_empty();
        document.nodes[paragraph].children = children;
        if empty {
            document.nodes[quote]
                .children
                .retain(|&child| child != paragraph);
        }
        Some(kind)
    }
}

/// Writes recognized callouts. An ordinary quote is left to the caller's core blockquote renderer.
#[derive(Debug)]
pub struct CalloutNodeRenderer<'a> {
    metadata: &'a CalloutMetadata,
}

impl<'a> CalloutNodeRenderer<'a> {
    pub fn new(metadata: &'a CalloutMetadata) -> Self {
        Self { metadata }
    }

    /// Returns false without writing or visiting children when the caller should render an ordinary quote.
    /// The caller supplies the resolved source range and renders children from the existing tree.
    #[must_use]
    pub fn render(
        &self,
        node: usize,
        source_range: Option<Range<usize>>,
        html: &mut String,
        render_children: impl FnOnce(&mut String),
    ) -> bool {
        if !self.open(node, source_range, html) {
            return false;
        }
        render_children(html);
        Self::close(html);
        true
    }

    /// Writes a recognized callout's opening markup and fixed title, or nothing for an ordinary quote.
    /// Iterative callers write the children themselves, then call [`Self::close`].
    #[must_use]
    pub fn open(&self, node: usize, source_range: Option<Range<usize>>, html: &mut String) -> bool {
        let Some(kind) = self.metadata.type_of(node) else {
            return false;
        };
        html.push_str("<div class=\"pb-callout\" data-pb-callout=\"");
        html.push_str(kind.wire_value());
        html.push_str("\" role=\"note\"");
        if let Some(range) = source_range {
            // Writing to a String cannot fail.
            let _ = write!(html, " data-pb-src=\"{}-{}\"", range.start, range.end);
        }
        html.push_str(">\n");
        // This fixed title is generated, not source text, so it deliberately has no source attribute.
        html.push_str("<p class=\"pb-callout-title\">");
        html.push_str(kind.title());
        html.push_str("</p>\n");
        true
    }

    /// Ends a callout after its children. The wrapper closes without a trailing newline.
    pub fn close(html: &mut String) {
        if !html.ends_with('\n') {
            html.push('\n');
        }
        html.push_str("</div>");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::render::SourceBlockKind;
    use std::time::{Duration, Instant};

    macro_rules! fixture {
        ($name:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/",
                $name
            ))
        };
    }

    fn unhex(value: &str) -> String {
        let bytes: Vec<_> = (0..value.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
            .collect();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn marker_acceptance_matches_jvm_oracle_and_corrected_text() {
        let corrections: Vec<_> = fixture!("callout/corrected-text.tsv")
            .lines()
            .filter(|row| !row.starts_with('#'))
            .map(|row| row.split('\t').collect::<Vec<_>>())
            .collect();
        assert_eq!(corrections.len(), 11);
        let departures: Vec<_> = fixture!("callout/text-departures.tsv")
            .lines()
            .filter(|row| !row.starts_with('#'))
            .map(|row| row.split('\t').collect::<Vec<_>>())
            .collect();
        assert_eq!(departures.len(), 4);
        let mut count = 0;
        let mut mismatches = Vec::new();
        for row in fixture!("callout/oracle.tsv")
            .lines()
            .filter(|r| !r.starts_with('#'))
        {
            let fields: Vec<_> = row.split('\t').collect();
            let source = unhex(fields[1]);
            let mut tree = SourceTree::parse(&source);
            let metadata = CalloutAdapter::apply(&mut tree);
            let types = metadata
                .types
                .iter()
                .map(|(&id, kind)| format!("{}:{}", tree.nodes[id].range.start, kind.wire_value()))
                .collect::<Vec<_>>()
                .join(",");
            if types != fields[2] {
                mismatches.push(format!(
                    "{}: types {types:?}, expected {:?}",
                    fields[0], fields[2]
                ));
            }
            let correction = corrections
                .iter()
                .chain(&departures)
                .find(|r| r[0] == fields[0]);
            let expected = if let Some(row) = correction {
                assert_eq!(row[2], fields[3], "{} JVM snapshot changed", fields[0]);
                unhex(row[1])
            } else {
                unhex(fields[3])
            };
            let actual = tree.collect_text(0).unwrap();
            if actual != expected {
                mismatches.push(format!(
                    "{}: actual {actual:?}, expected {expected:?}",
                    fields[0]
                ));
            }
            count += 1;
        }
        assert_eq!(count, 58);
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    #[test]
    fn source_tree_reference_text_departures_keep_flexmark_values_beside_rust_values() {
        let rows: Vec<_> = fixture!("source-tree/reference-text-departures.tsv")
            .lines()
            .filter(|row| !row.starts_with('#'))
            .collect();
        assert_eq!(rows.len(), 1);
        for row in rows {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(fields.len(), 6);
            assert_eq!(fields[4], "dialect");
            let source = unhex(fields[1]);
            let tree = SourceTree::parse(&source);
            assert_eq!(
                tree.collect_text(0).unwrap(),
                unhex(fields[2]),
                "{}",
                fields[0]
            );
            assert!(!fields[3].is_empty());
        }
    }

    #[test]
    fn marker_line_inline_nodes_are_unlinked_before_collecting_body_text() {
        let source = fixture!("source-tree/callout-note-body.md");
        let mut tree = SourceTree::parse(source);
        let metadata = CalloutAdapter::apply(&mut tree);
        let (&quote, _) = metadata.types.first().unwrap();
        let paragraph = tree.nodes[quote].children[0];
        assert!(
            tree.nodes[paragraph]
                .children
                .iter()
                .all(|&id| { tree.nodes[id].range.start > source.find('\n').unwrap() })
        );
        assert_eq!(tree.collect_text(0).unwrap(), "callout body");
    }

    #[test]
    fn callout_wrapper_range_retains_its_removed_marker_line() {
        let source = fixture!("source-tree/callout-tip-crlf.md");
        let mut tree = SourceTree::parse(source);
        let metadata = CalloutAdapter::apply(&mut tree);
        let (&quote, _) = metadata.types.first().unwrap();
        let range = tree.block_range(quote).unwrap();
        let mut html = String::new();
        assert!(CalloutNodeRenderer::new(&metadata).render(
            quote,
            Some(range.clone()),
            &mut html,
            |_| {}
        ));
        assert!(html.contains(&format!("data-pb-src=\"{}-{}\"", range.start, range.end)));
        assert!(source[range.clone()].contains("> [!TIP]"));
        assert!(source[range].contains("callout text"));
        assert_eq!(tree.collect_text(quote).unwrap(), "callout text");
    }

    #[test]
    fn callout_body_paragraph_range_retains_the_removed_note_marker_line() {
        let source = fixture!("source-tree/callout-note-body.md");
        let mut tree = SourceTree::parse(source);
        CalloutAdapter::apply(&mut tree);
        let paragraphs: Vec<_> = tree
            .preorder()
            .into_iter()
            .filter(|&id| tree.nodes[id].kind.block_kind() == Some(SourceBlockKind::Paragraph))
            .collect();
        assert_eq!(paragraphs.len(), 1);
        let paragraph = paragraphs[0];
        assert!(source[tree.block_range(paragraph).unwrap()].contains("[!NOTE]"));
        assert_eq!(tree.collect_text(paragraph).unwrap(), "callout body");
    }

    #[test]
    fn source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes() {
        let source = fixture!("source-tree/source-ranges.md");
        let mut tree = SourceTree::parse(source);
        let metadata = CalloutAdapter::apply(&mut tree);
        assert_eq!(metadata.types.len(), 1);
        let (&quote, &kind) = metadata.types.first().unwrap();
        assert_eq!(kind, CalloutType::Note);
        let range = tree.block_range(quote).unwrap();
        assert!(source[range].starts_with("> [!NOTE]"));
        let body = tree.collect_text(quote).unwrap();
        assert!(body.contains("callout body 😀"));
        assert!(!body.contains("!NOTE"));
    }

    #[test]
    fn each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus() {
        let mut tree = SourceTree::parse(fixture!("source-tree/block-corpus.md"));
        let metadata = CalloutAdapter::apply(&mut tree);
        assert_eq!(metadata.types.len(), 1);
        let (&quote, _) = metadata.types.first().unwrap();
        let mut html = String::new();
        assert!(CalloutNodeRenderer::new(&metadata).render(
            quote,
            tree.block_range(quote),
            &mut html,
            |_| {}
        ));
        assert!(html.contains("<p class=\"pb-callout-title\">TIP</p>"));
        assert_eq!(html.matches("data-pb-src=").count(), 1);
    }

    #[test]
    fn callout_html_blocks_and_comments_keep_the_same_nodes_and_slices() {
        let mut count = 0;
        for row in fixture!("source-tree/html-slices.tsv").lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let source = unhex(fields[0]);
            if !source.starts_with("> [!NOTE]") {
                continue;
            }
            let mut tree = SourceTree::parse(&source);
            let html = tree
                .preorder()
                .into_iter()
                .find(|&id| tree.nodes[id].kind == NodeKind::HtmlBlock)
                .unwrap();
            let range = tree.block_range(html).unwrap();
            let raw = source[range.clone()].to_owned();
            let metadata = CalloutAdapter::apply(&mut tree);
            assert_eq!(metadata.types.len(), 1);
            assert!(tree.preorder().contains(&html));
            assert_eq!(tree.block_range(html), Some(range));
            assert_eq!(raw, unhex(fields[1]));
            count += 1;
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn empty_marker_paragraph_is_unlinked_without_renumbering_body_nodes() {
        let source = fixture!("callout/heading-and-links.md");
        let mut tree = SourceTree::parse(source);
        let old_nodes = tree.preorder();
        let marker_paragraphs: Vec<_> = old_nodes
            .iter()
            .filter(|&&id| tree.nodes[id].kind == NodeKind::Blockquote)
            .map(|&id| tree.nodes[id].children[0])
            .collect();
        let body: Vec<_> = old_nodes
            .iter()
            .copied()
            .filter(|&id| {
                matches!(
                    tree.nodes[id].kind,
                    NodeKind::Heading(_) | NodeKind::Link { .. }
                )
            })
            .collect();
        let ranges: Vec<_> = body
            .iter()
            .map(|&id| tree.nodes[id].range.clone())
            .collect();
        let before_blocks: Vec<_> = old_nodes
            .iter()
            .filter_map(|&id| tree.block_range(id).map(|r| (id, r)))
            .collect();
        let metadata = CalloutAdapter::apply(&mut tree);
        assert_eq!(metadata.types.len(), 2);
        let order = tree.preorder();
        assert_eq!(
            body.iter()
                .map(|&id| tree.nodes[id].range.clone())
                .collect::<Vec<_>>(),
            ranges
        );
        assert!(body.iter().all(|id| order.contains(id)));
        for (id, range) in before_blocks {
            assert_eq!(tree.block_range(id), Some(range));
        }
        assert!(marker_paragraphs.iter().all(|id| !order.contains(id)));
        let sections = tree.sections();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].text, fixture!("callout/heading-and-links.txt"));
    }

    #[test]
    fn callout_titles_are_fixed_accessible_and_have_no_source_attribute() {
        let source = fixture!("callout/supported.md");
        let mut tree = SourceTree::parse(source);
        let metadata = CalloutAdapter::apply(&mut tree);
        assert_eq!(metadata.types.len(), 5);
        let renderer = CalloutNodeRenderer::new(&metadata);
        let mut html = String::new();
        for &quote in metadata.types.keys() {
            assert!(renderer.render(quote, tree.block_range(quote), &mut html, |_| {}));
        }
        assert_eq!(html, fixture!("callout/supported-wrappers.html"));
        assert_eq!(
            tree.sections()[0].text,
            "note body\ntip body\nimportant body\nwarning body\ncaution body"
        );
    }

    #[test]
    fn ordinary_quotes_delegate_without_writing_or_visiting_children() {
        let metadata = CalloutMetadata::of(IndexMap::new());
        let mut html = String::new();
        assert!(
            !CalloutNodeRenderer::new(&metadata).render(0, None, &mut html, |_| panic!(
                "ordinary quote must delegate"
            ))
        );
        assert!(html.is_empty());
    }

    #[test]
    fn fragment_callout_wrapper_has_no_source_attribute_and_preserves_child_output() {
        let mut tree = SourceTree::parse(fixture!("source-tree/callout-note-body.md"));
        let metadata = CalloutAdapter::apply(&mut tree);
        let (&quote, _) = metadata.types.first().unwrap();
        let mut html = String::new();
        assert!(
            CalloutNodeRenderer::new(&metadata).render(quote, None, &mut html, |out| {
                out.push_str(fixture!("callout/rendered-body.html"));
            })
        );
        assert_eq!(html, fixture!("callout/fragment.html"));
    }

    #[test]
    fn fifty_thousand_nested_quotes_work_on_a_two_mib_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let source = format!("{}[!NOTE]\n", "> ".repeat(50_000));
                let mut tree = SourceTree::parse(&source);
                let metadata = CalloutAdapter::apply(&mut tree);
                assert_eq!(metadata.types.len(), 1);
                let (&quote, &kind) = metadata.types.first().unwrap();
                assert_eq!(kind, CalloutType::Note);
                assert!(tree.nodes[quote].children.is_empty());
                assert_eq!(tree.preorder().len(), 50_001);
                assert_eq!(tree.collect_text(0).unwrap(), "");
                assert!(tree.sections().is_empty());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn document_full_of_callouts_is_processed_in_linear_time() {
        let source = "> [!TIP]\n> body\n\n".repeat(50_000);
        let mut tree = SourceTree::parse(&source);
        let start = Instant::now();
        let metadata = CalloutAdapter::apply(&mut tree);
        assert_eq!(metadata.types.len(), 50_000);
        let order = tree.preorder();
        assert_eq!(
            order
                .iter()
                .filter(|&&id| matches!(tree.nodes[id].kind, NodeKind::Text(_)))
                .count(),
            50_000
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "callout adaptation took {:?}",
            start.elapsed()
        );
    }
}
