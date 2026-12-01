//! Port of `server/src/main/kotlin/com/plainbase/domain/render/MarkdownRenderer.kt`.

use std::sync::Arc;

use crate::content::TreePath;
use crate::model::PageLink;
use crate::page::{Heading, PageIndexView};

/// Builds a renderer borrowing one root's view for the duration of a render pass.
pub type RendererFactory =
    Arc<dyn for<'v> Fn(&'v dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'v> + Send + Sync>;

/// The render port: raw Markdown bytes for a page at a known `TreePath` become a `RenderedPage` (HTML with PB-SLUG-1
/// anchor ids and PB-LINK-1-rewritten links, the document-order heading list, the resolved link outcomes, and the
/// rendered source blocks). `render_fragment` renders a fragment without page frontmatter, page anchors, or source
/// ranges.
///
/// Pure domain code: the port speaks only domain types. The Markdown adapter is the single implementation; nothing
/// else in the tree imports a Markdown library (single-renderer rule).
pub trait MarkdownRenderer: Send + Sync {
    /// Whether a new renderer over the same root lookups can reproduce this renderer's output from the same bytes.
    fn supports_replay(&self) -> bool {
        false
    }

    /// Renders the page whose raw file bytes are `source` and whose content-relative path is `source_path` (the link
    /// resolver needs it to resolve relative hrefs). The shared frontmatter detector finds the frontmatter BOUNDARY so
    /// only the body region renders to HTML. Frontmatter VALUE extraction is the `FrontmatterParser`'s job: exactly one
    /// parse per page, owned by the `IndexBuilder`, never re-run here.
    // Rendering is total, so the port declares no recoverable failure.
    fn render(&self, source_path: &TreePath, source: &[u8]) -> RenderedPage;

    /// Extracts the same search sections as `render(source_path, source).sections`.
    fn sections(&self, source_path: &TreePath, source: &[u8]) -> Vec<RenderedSection> {
        self.render(source_path, source).sections
    }

    /// Renders a Markdown fragment without page frontmatter handling, page anchors, or source ranges.
    fn render_fragment(&self, source_path: &TreePath, markdown: &str) -> String;
}

/// The frozen-shape product of rendering a page. The `/html` payload is built from it.
///
/// - `html`: body HTML, raw HTML escaped, anchor ids from PB-SLUG-1, hrefs and srcs rewritten per PB-LINK-1 (a resolved
///   link becomes a `/{root}` or `/assets` URL; a broken or blocked one is inert, see `links`).
/// - `headings`: document order, each carrying its allocated id, level, and text.
/// - `links`: every link and image occurrence as a `PageLink` (CommonMark-decoded destination, text, resolved outcome).
///   This is the link checker's input.
/// - `sections`: the plain-text section stream for search, produced by the render pass's event walk.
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
    /// Footnote definitions deliberately share this container kind for source attribution.
    Blockquote,
    List,
    ListItem,
    Code,
    Table,
    ThematicBreak,
    HtmlBlock,
}

/// A rendered Markdown block's half-open UTF-8 byte range in the original page file. This is the parser's span for
/// the element, not the rendered text. A container and its sole child can share a `data-pb-src` range, so consumers
/// should use the nearest attributed ancestor.
// The bounds are UTF-8 byte offsets, not UTF-16 units. The Kotlin KDoc defines them as byte ranges, so the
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
    /// Plain text (event text collection, blocks joined by `\n`): never HTML, never Markdown.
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
