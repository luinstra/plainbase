//! Port of `server/src/main/kotlin/com/plainbase/domain/service/PageService.kt`.

use std::sync::Arc;

use crate::content::TreePath;
use crate::page::{Citation, IndexedPage, PageIndex};
use crate::root::{RootName, RootedPageId, RootedPath};
use crate::service::{CitationFactory, IndexBuilder, UrlAliasRegistry};

/// The read service behind the page endpoints, and behind the `read_page` MCP tool: an id or URL path in, a complete page
/// payload out. Pure domain code over the published [`PageIndex`] snapshot, and only the snapshot: no disk read at request
/// time. Every payload is internally coherent (markdown, html, hash and citation all come from one published world), and
/// an on-disk edit between rescans can never produce stale html under a fresh hash, nor a torn old-index/new-store mismatch
/// mid-rescan. (Assets are the deliberate opposite: content assets stay live disk reads.)
///
/// Lookup semantics (frozen):
/// - [`PageService::page_at`]: the exact `(root, id)` identity in the snapshot. A shape-valid unknown id is the caller's
///   `page_not_found`.
/// - [`PageService::by_url_path`]: the decoded, NFC root-relative slug path (the tail after `/{root}/`; the route parses
///   the root segment off first), matched case-sensitively against canonical paths first, then the alias registry. An alias
///   hit returns the page whose payload carries the CURRENT canonical `url`, so clients self-correct.
pub struct PageService {
    index_builder: Arc<IndexBuilder>,
    alias_registry: Arc<UrlAliasRegistry>,
    citations: CitationFactory,
}

impl PageService {
    pub fn new(
        index_builder: Arc<IndexBuilder>,
        alias_registry: Arc<UrlAliasRegistry>,
        citations: CitationFactory,
    ) -> Self {
        Self {
            index_builder,
            alias_registry,
            citations,
        }
    }

    /// The published index snapshot, freshly read. Kept for callers that want the CURRENT truth. The gated read paths do
    /// not use it: they thread the one snapshot their facade already read, through the `snapshot` parameters below.
    pub fn index(&self) -> Arc<PageIndex> {
        self.index_builder.current()
    }

    /// The full page payload at `rooted`'s exact identity in `snapshot`, or `None`.
    ///
    /// `snapshot` is a parameter, not a fresh `index_builder.current()` read. The facade resolved the root, gated on it and
    /// classified availability against its snapshot. A second read here could disagree with all three: the same rooted id
    /// may be gone, or carry different bytes, or sit in a section carried forward from a root that went down since the
    /// gate. Taking the snapshot as a parameter makes the gate's answer and the served answer one object's answer by
    /// construction. `rooted` is already root-qualified, so a different root's page can never match.
    pub fn page_at(&self, snapshot: &PageIndex, rooted: &RootedPageId) -> Option<PagePayload> {
        snapshot.page_at(rooted).map(|page| self.payload(page))
    }

    /// The full page payload at `root`'s canonical-or-alias URL `path` in `snapshot`, or `None`.
    pub fn by_url_path(
        &self,
        snapshot: &PageIndex,
        root: &RootName,
        path: &TreePath,
    ) -> Option<PagePayload> {
        let rooted = RootedPath {
            root: root.clone(),
            path: path.clone(),
        };
        let page = snapshot.by_url_path().get(&rooted).or_else(|| {
            // hazard 7: not a regex match; `find` is the alias registry lookup (PageService.kt:56 is `aliasRegistry.find`).
            self.alias_registry
                .find(&rooted)
                .and_then(|target| snapshot.page_at(&target))
        })?;
        Some(self.payload(page))
    }

    /// The rendered-html payload at `rooted`'s exact identity in `snapshot`, or `None` (the [`PageService::page_at`] twin).
    pub fn html_at(&self, snapshot: &PageIndex, rooted: &RootedPageId) -> Option<PageHtmlPayload> {
        snapshot.page_at(rooted).map(|page| PageHtmlPayload {
            page: Arc::clone(page),
            citation: self.citations.page_level(page, &page.content_hash),
        })
    }

    fn payload(&self, page: &Arc<IndexedPage>) -> PagePayload {
        PagePayload {
            page: Arc::clone(page),
            citation: self.citations.page_level(page, &page.content_hash),
        }
    }
}

/// One page's full read payload (the `GET /pages/{id}` and by-path shape, before DTO mapping).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePayload {
    pub page: Arc<IndexedPage>,
    pub citation: Citation,
}

/// One page's rendered payload (the `GET /pages/{id}/html` shape, before DTO mapping).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageHtmlPayload {
    pub page: Arc<IndexedPage>,
    pub citation: Citation,
}
