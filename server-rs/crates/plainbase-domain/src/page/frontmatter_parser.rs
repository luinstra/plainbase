//! Port of `server/src/main/kotlin/com/plainbase/domain/page/FrontmatterParser.kt`.

use super::Frontmatter;

/// The frontmatter-only parse port: raw page bytes to the [`Frontmatter`] subset, without rendering the
/// body.
///
/// This is the only frontmatter value-extraction site in the tree: exactly one parse per page, in the
/// index builder. It runs there because URL construction needs every page's `slug` and
/// `redirect_from` before any page can be rendered: link resolution embeds other pages' canonical URLs
/// into the HTML, so URL assignment must complete tree-wide first. The renderer shares only the cheap
/// [`FrontmatterBlock`](super::FrontmatterBlock) detection (the body boundary); it never re-extracts
/// values (a rendered page carries no frontmatter).
///
/// The single implementation is the markdown adapter's frontmatter reader, over the same
/// `FrontmatterBlock` detection grammar the renderer slices the body with, so there is exactly one
/// frontmatter grammar in the tree.
pub trait FrontmatterParser: Send + Sync {
    /// Parses `source`'s frontmatter block ([`Frontmatter::empty`] when absent), never touching the body.
    fn parse(&self, source: &[u8]) -> Frontmatter;
}
