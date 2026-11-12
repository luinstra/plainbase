//! Port of `server/src/main/kotlin/com/plainbase/domain/render/MarkdownRenderer.kt`.

use crate::content::TreePath;
use crate::model::PageLink;
use crate::page::Heading;

/// The render port: raw Markdown bytes for a page at a known `TreePath` become a `RenderedPage` (HTML with PB-SLUG-1
/// anchor ids and PB-LINK-1-rewritten links, the document-order heading list, the resolved link outcomes, and the
/// rendered source blocks). `render_fragment` renders a fragment without page frontmatter, page anchors, or source
/// ranges.
///
/// Pure domain code: the port speaks only domain types. The Markdown adapter is the single implementation; nothing
/// else in the tree imports a Markdown library (single-renderer rule).
pub trait MarkdownRenderer: Send + Sync {
    /// Renders the page whose raw file bytes are `source` and whose content-relative path is `source_path` (the link
    /// resolver needs it to resolve relative hrefs). The shared frontmatter detector finds the frontmatter BOUNDARY so
    /// only the body region renders to HTML. Frontmatter VALUE extraction is the `FrontmatterParser`'s job: exactly one
    /// parse per page, owned by the `IndexBuilder`, never re-run here.
    // No Result: the Kotlin signature declares no failure. An internal invariant violation (the adapter's `error()`
    // at FlexmarkRenderer.kt:306) is a bug, and a bug is a panic.
    fn render(&self, source_path: &TreePath, source: &[u8]) -> RenderedPage;

    /// Renders a Markdown fragment without page frontmatter handling, page anchors, or source ranges.
    fn render_fragment(&self, source_path: &TreePath, markdown: &str) -> String;
}

/// The frozen-shape product of rendering a page. The `/html` payload is built from it.
///
/// - `html`: body HTML, raw HTML escaped, anchor ids from PB-SLUG-1, hrefs and srcs rewritten per PB-LINK-1 (a resolved
///   link becomes a `/{root}` or `/assets` URL; a broken or blocked one is inert, see `links`).
/// - `headings`: document order, each carrying its allocated id, level, and text.
/// - `links`: every link and image occurrence as a `PageLink` (raw target, text, resolved outcome). This is the
///   link checker's input.
/// - `sections`: the plain-text section stream for search, produced by the SAME render pass's AST walk. No second
///   Markdown parser ever runs (single-renderer rule).
/// - `blocks`: one half-open UTF-8 byte range for each attributed rendered block in the raw page file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RenderedPage {
    pub html: String,
    pub headings: Vec<Heading>,
    pub links: Vec<PageLink>,
    pub sections: Vec<RenderedSection>,
    pub blocks: Vec<SourceBlock>,
}

/// The supported source-bearing Markdown block types.
// The variants follow the declaration order of the Kotlin constants, which is the order Kotlin's `Enum` compares by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceBlockKind {
    Heading,
    Paragraph,
    Blockquote,
    List,
    ListItem,
    Code,
    Table,
    ThematicBreak,
    HtmlBlock,
}

/// A rendered Markdown block's half-open UTF-8 byte range in the original page file. This is the AST node span, not
/// the rendered text: heading and fenced-code spans end before the trailing EOL, while paragraph and indented-code
/// spans include it. `data-pb-src` values are not unique per element: an indented code block that is a container's
/// sole content can share its range, so consumers should use the nearest attributed ancestor. HTML block ranges cover
/// `HtmlBlock` and `HtmlCommentBlock` nodes.
// hazard 1: the bounds are UTF-8 byte offsets, not UTF-16 units. The Kotlin KDoc defines them as byte ranges, so the
// port keeps the numbers as Kotlin `Int`s and does no conversion.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceBlock {
    pub start: i32,
    pub end: i32,
    pub kind: SourceBlockKind,
}

/// One plain-text slice of a page body: the text strictly between `heading_id`'s heading and the NEXT heading of ANY
/// level. Every body character belongs to exactly one section, so concatenating the stream reproduces the whole body
/// text with no loss and no duplication (ancestors never double-index; `heading_path` carries ancestry instead).
///
/// `heading_id` is `None` ONLY for the preamble, the text before the first heading, which feeds the page-level search
/// document's body. A preamble section is present only when it has text, while a heading's section is always present:
/// an empty `text` is meaningful, because the heading itself is still searchable. The heading's OWN text is NOT part
/// of `text`. It travels as the section document's `heading` field.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RenderedSection {
    /// The PB-SLUG-1 id of the heading that opens this section; `None` for the preamble.
    pub heading_id: Option<String>,
    /// Plain text (AST text collection, blocks joined by `\n`): never HTML, never Markdown.
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_is_object_safe_and_send_sync() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}
        assert_send_sync::<dyn MarkdownRenderer>();
        let _unused: Option<Box<dyn MarkdownRenderer>> = None;
    }

    #[test]
    fn source_block_kind_orders_by_declaration() {
        assert!(SourceBlockKind::Heading < SourceBlockKind::Paragraph);
        assert!(SourceBlockKind::ListItem < SourceBlockKind::Code);
        assert!(SourceBlockKind::Code < SourceBlockKind::HtmlBlock);
    }
}
