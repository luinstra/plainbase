//! Port of `server/src/main/kotlin/com/plainbase/domain/search/SectionDocument.kt`.

use crate::content::TreePath;
use crate::page::PageId;
use crate::root::RootName;

/// One page's complete search-document set: the unit `SearchProvider::index` replaces atomically (per-page
/// atomicity: a concurrent query sees a page's documents entirely old or entirely new, never half). `content_hash`
/// and `path` are what `SearchProvider::indexed_state` echoes back for engine-truth diffing (the root rides the
/// key): the hash covers every in-file change, the path covers a within-root move without a content change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageDocuments {
    pub page_id: PageId,
    pub content_hash: String,
    pub root: RootName,
    pub path: TreePath,
    pub sections: Vec<SectionDocument>,
}

/// One search document: a heading section of a page, or the page-level title/metadata document (`heading_id`
/// `None`) whose `body` is the pre-first-heading preamble. This is the frozen search document shape.
///
/// - `heading` carries the section's OWN heading text ONLY, never the joined breadcrumb, which would double-index
///   ancestor text (engine note). It is `None` exactly for the page-level document.
/// - `heading_path` is the display breadcrumb (ancestor texts, own text last; empty for the page-level document).
///   It rides the document shape, but display values are always recomputed from the published snapshot at
///   assembly, never read back from an engine.
/// - `tags` and `aliases` are the scalar-or-list collapse of the frontmatter keys. `status` defaults to `active`
///   when the frontmatter has none.
/// - Every text field is free of C0 control characters except `\t` and `\n`. That invariant is also what makes the
///   sentinel-marker snippet conversion safe.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SectionDocument {
    pub page_id: PageId,
    pub heading_id: Option<String>,
    pub title: String,
    pub heading: Option<String>,
    pub heading_path: Vec<String>,
    pub body: String,
    pub tags: Vec<String>,
    pub owner: Option<String>,
    pub aliases: Vec<String>,
    pub path: TreePath,
    pub status: String,
}
