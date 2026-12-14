//! The immutable page index snapshot and its per-root views.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use indexmap::{IndexMap, IndexSet};

use crate::compat;
use crate::content::{ContentFolder, DiagramAsset, PercentCoding, TreePath};
use crate::model::PageLink;
use crate::page::{EntryKind, Frontmatter, Heading, PageId, PageIndexView};
use crate::render::{RenderedPage, RenderedSection, RendererFactory};
use crate::root::{RootName, RootedPageId, RootedPath};
use crate::service::CanonicalUrlBuilder;

/// One root's slice of a snapshot, in the builder's per-root scan order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootSection {
    pub root: RootName,
    /// The snapshot's flat page list and lookup maps share these same pages.
    pub pages: Vec<Arc<IndexedPage>>,
    pub folders: Vec<ContentFolder>,
    // Insertion order reaches case-insensitive asset rescue lists and diagram leaves built by TreeBuilder.
    pub assets: IndexSet<TreePath>,
}

/// Why snapshot construction was refused. Topology errors keep Plainbase 0.7's messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PageIndexError {
    #[error("duplicate root section in snapshot")]
    DuplicateRootSection,
    #[error("page under a foreign root in section '{root}'")]
    ForeignRoot { root: RootName },
    /// Two pages of one root share a canonical URL path: the builder's collision policy is broken.
    #[error("duplicate canonical URL path in snapshot")]
    DuplicateUrlPath,
    /// Two pages of one root share a page id: the builder's identity assignment is broken.
    #[error("duplicate (root, page id) in snapshot")]
    DuplicateRootedId,
    #[error("deferred pages require a renderer factory")]
    MissingRendererFactory,
}

/// The immutable page-index snapshot (keyed (root, path) since multi-root, ADR-0011): every page with its stable
/// identity, canonical URL, and render metadata, plus the lookup maps the read path serves from:
/// [`PageIndex::by_rooted_id`], [`PageIndex::by_path`], and [`PageIndex::by_url_path`].
///
/// **Deeply immutable, by construction:** every collection is built once here and never mutated; there is no
/// post-publication mutation path. That is what makes the index builder's atomic snapshot swap safe: a reader
/// holding a snapshot always sees a complete, internally consistent index, never a torn one. [`PageIndex::new`]
/// takes the sections by value and nothing outside can reach them mutably.
///
/// **Per-root keying:** the snapshot is a list of per-root [`PageIndex::sections`] in registry order;
/// `by_path`/`by_url_path` key on [`RootedPath`] and `by_rooted_id` keys on [`RootedPageId`] (one page id may live
/// in several roots under per-root identity; a within-root duplicate is checked here). Folders and assets are
/// deliberately NOT flattened across roots (a cross-root union of root-relative paths is a semantic trap); every
/// consumer goes through [`PageIndex::section`] or [`PageIndex::view`], both total (an unknown root yields the empty
/// section/view, so readers of the empty snapshot stay total from startup).
///
/// **URL emission is root-qualified:** [`IndexedPage::url`] is `/{root}/{path}` and asset URLs are
/// `/assets/{root}/{path}`, so two roots holding the same relative URL path can no longer emit identical `url`
/// strings. `by_url_path` stays keyed (root, url_path): the root segment on the wire and the composite key agree by
/// construction.
///
/// The index does not implement [`PageIndexView`]; it vends per-root views instead. [`PageIndex::view`] is the
/// render/link seam, one [`PageIndexView`] per root, so the link resolver, the renderer factory, and the
/// [`PageIndexView`] shape are untouched. All path keys are [`TreePath`]s (file paths for `by_path`, URL-slug
/// segment paths for `by_url_path`), root-qualified via [`RootedPath`].
// Preserve insertion order in all exposed lookup maps. IndexBuilder persists
// shadowed-alias issues in by_url_path key order; by_path and by_rooted_id currently serve only lookups.
pub struct PageIndex {
    sections: Vec<RootSection>,
    pages: Vec<Arc<IndexedPage>>,
    by_rooted_id: IndexMap<RootedPageId, Arc<IndexedPage>>,
    by_path: IndexMap<RootedPath, Arc<IndexedPage>>,
    by_url_path: IndexMap<RootedPath, Arc<IndexedPage>>,
    // These private maps are only looked up, so order is irrelevant. sections_by_root stores positions in sections.
    sections_by_root: HashMap<RootName, usize>,
    views_by_root: HashMap<RootName, Arc<SectionView>>,
    live_folder_urls: HashSet<RootedPath>,
    renderer_factory: Option<RendererFactory>,
}

impl std::fmt::Debug for PageIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageIndex")
            .field("sections", &self.sections)
            .finish_non_exhaustive()
    }
}

impl PageIndex {
    /// Builds a snapshot of prepared pages over `sections` in registry order.
    ///
    /// The checks run in a fixed order, and when several fail the first one's failure is reported: a duplicate
    /// root section, then a page under a foreign root (the first such section in order), then a duplicate URL
    /// path, then a duplicate (root, page id). Deferred pages are refused after those checks.
    pub fn new(sections: Vec<RootSection>) -> Result<PageIndex, PageIndexError> {
        Self::build(sections, None)
    }

    pub(crate) fn new_with_renderer(
        sections: Vec<RootSection>,
        renderer_factory: RendererFactory,
    ) -> Result<PageIndex, PageIndexError> {
        Self::build(sections, Some(renderer_factory))
    }

    // Validation failures return Err, including broken-builder states: panicking during a rebuild
    // could wedge a background worker or poison a lock. Full and targeted rebuilds propagate these failures.
    // RebuildScheduler logs watcher rebuild failures; page create/save and asset writes report
    // WrittenButUnindexed. Asset operations with best-effort rebuilds discard the failure.
    // Admin rescan, startup rebuild and CLI reindex also call this constructor; their error handling is not
    // established here.
    fn build(
        sections: Vec<RootSection>,
        renderer_factory: Option<RendererFactory>,
    ) -> Result<PageIndex, PageIndexError> {
        let pages: Vec<Arc<IndexedPage>> = sections
            .iter()
            .flat_map(|section| section.pages.iter().cloned())
            .collect();
        // Collecting into an IndexMap keeps a duplicate key at its first position with its last value, so
        // the maps are complete before the size checks below run.
        let by_rooted_id: IndexMap<RootedPageId, Arc<IndexedPage>> = pages
            .iter()
            .map(|page| (page.rooted(), Arc::clone(page)))
            .collect();
        let by_path: IndexMap<RootedPath, Arc<IndexedPage>> = pages
            .iter()
            .map(|page| {
                let key = RootedPath {
                    root: page.root.clone(),
                    path: page.path.clone(),
                };
                (key, Arc::clone(page))
            })
            .collect();
        // Page by rooted canonical URL path (the root-relative slug segments, decoded: the tail after `/{root}/`),
        // the `by-path` lookup. Collision losers have no URL path and are absent: reachable by id only. URL
        // uniqueness is per root (the composite key).
        let by_url_path: IndexMap<RootedPath, Arc<IndexedPage>> = pages
            .iter()
            .filter_map(|page| {
                let key = RootedPath {
                    root: page.root.clone(),
                    path: page.url_path.clone()?,
                };
                Some((key, Arc::clone(page)))
            })
            .collect();
        let sections_by_root: HashMap<RootName, usize> = sections
            .iter()
            .enumerate()
            .map(|(at, section)| (section.root.clone(), at))
            .collect();

        if sections_by_root.len() != sections.len() {
            return Err(PageIndexError::DuplicateRootSection);
        }
        if let Some(section) = sections
            .iter()
            .find(|section| section.pages.iter().any(|page| page.root != section.root))
        {
            return Err(PageIndexError::ForeignRoot {
                root: section.root.clone(),
            });
        }
        // Per root, per-parent segment uniqueness (the canonical URL builder's collision policy) implies FULL
        // URL-path uniqueness within one tree. The composite (root, url_path) key makes this exact check per root; a
        // duplicate means the builder is broken.
        let with_url_path = pages.iter().filter(|page| page.url_path.is_some()).count();
        if by_url_path.len() != with_url_path {
            return Err(PageIndexError::DuplicateUrlPath);
        }
        // Per-root identity: a cross-root duplicate id is LEGAL and must NOT trip; a WITHIN-root duplicate (a genuine
        // builder bug) still collides on (root, id) and fails as loudly as the URL check.
        if by_rooted_id.len() != pages.len() {
            return Err(PageIndexError::DuplicateRootedId);
        }
        if renderer_factory.is_none()
            && pages
                .iter()
                .any(|page| matches!(page.render, IndexedRender::Deferred { .. }))
        {
            return Err(PageIndexError::MissingRendererFactory);
        }

        // Built after the checks: building a view cannot fail and has no side effect.
        let views_by_root = sections
            .iter()
            .map(|section| (section.root.clone(), Arc::new(SectionView::new(section))))
            .collect();
        let live_folder_urls = sections
            .iter()
            .flat_map(|section| {
                CanonicalUrlBuilder::live_folder_urls(section)
                    .into_iter()
                    .map(|path| RootedPath {
                        root: section.root.clone(),
                        path,
                    })
            })
            .collect();
        Ok(PageIndex {
            sections,
            pages,
            by_rooted_id,
            by_path,
            by_url_path,
            sections_by_root,
            views_by_root,
            live_folder_urls,
            renderer_factory,
        })
    }

    /// The pre-first-build snapshot: empty but fully usable, so readers are total from startup.
    // The index builder recognizes this startup sentinel by identity. Share one Arc so ptr_eq distinguishes
    // it from a fresh PageIndex::new(Vec::new()) snapshot.
    pub fn empty() -> Arc<PageIndex> {
        static EMPTY: LazyLock<Arc<PageIndex>> = LazyLock::new(|| {
            Arc::new(PageIndex {
                sections: Vec::new(),
                pages: Vec::new(),
                by_rooted_id: IndexMap::new(),
                by_path: IndexMap::new(),
                by_url_path: IndexMap::new(),
                sections_by_root: HashMap::new(),
                views_by_root: HashMap::new(),
                live_folder_urls: HashSet::new(),
                renderer_factory: None,
            })
        });
        Arc::clone(&EMPTY)
    }

    /// The per-root slices, in the builder's registry order.
    pub fn sections(&self) -> &[RootSection] {
        &self.sections
    }

    /// Every indexed page: section order, then each section's file-path scan order.
    pub fn pages(&self) -> &[Arc<IndexedPage>] {
        &self.pages
    }

    /// Page by rooted stable id ([`RootedPageId`]): the permalink and citation lookup, per root.
    pub fn by_rooted_id(&self) -> &IndexMap<RootedPageId, Arc<IndexedPage>> {
        &self.by_rooted_id
    }

    /// Page by rooted content file path.
    pub fn by_path(&self) -> &IndexMap<RootedPath, Arc<IndexedPage>> {
        &self.by_path
    }

    /// Page by rooted canonical URL path; collision losers are absent.
    pub fn by_url_path(&self) -> &IndexMap<RootedPath, Arc<IndexedPage>> {
        &self.by_url_path
    }

    /// The page at `rooted`'s exact (root, id) identity, or `None`: a direct read of the total per-root map.
    pub fn page_at(&self, rooted: &RootedPageId) -> Option<&Arc<IndexedPage>> {
        self.by_rooted_id.get(rooted)
    }

    /// `root`'s slice; TOTAL: an unknown root yields an empty section under that root's name, mirroring
    /// [`PageIndex::view`].
    pub fn section(&self, root: &RootName) -> Cow<'_, RootSection> {
        match self.sections_by_root.get(root) {
            Some(&at) => Cow::Borrowed(&self.sections[at]),
            None => Cow::Owned(empty_section(root.clone())),
        }
    }

    /// `root`'s lookup/URL seam (the render/link view); TOTAL: an unknown root yields the empty view.
    ///
    /// A shared handle, so a renderer can keep it; repeated calls for one root return the same view.
    pub fn view(&self, root: &RootName) -> Arc<dyn PageIndexView> {
        match self.views_by_root.get(root) {
            Some(view) => Arc::clone(view) as Arc<dyn PageIndexView>,
            None => empty_view(),
        }
    }

    /// Whether a folder with a page or browser-addressable diagram beneath it owns this URL.
    pub fn is_live_folder_url(&self, path: &RootedPath) -> bool {
        self.live_folder_urls.contains(path)
    }

    /// Renders the HTML of a page belonging to this snapshot.
    pub fn render_html(&self, page: &IndexedPage) -> String {
        match &page.render {
            IndexedRender::Prepared { html, .. } => html.clone(),
            IndexedRender::Deferred { raw } => self.replay(page, raw.as_deref()).html,
        }
    }

    /// Returns search sections for a page belonging to this snapshot.
    pub fn render_sections<'a>(&self, page: &'a IndexedPage) -> Cow<'a, [RenderedSection]> {
        match &page.render {
            IndexedRender::Prepared { sections, .. } => Cow::Borrowed(sections),
            IndexedRender::Deferred { raw } => {
                let factory = self
                    .renderer_factory
                    .as_ref()
                    .expect("snapshots with deferred pages have a renderer factory");
                let view = self.view(&page.root);
                let source = raw.as_deref().unwrap_or(page.markdown.as_bytes());
                Cow::Owned(factory(&*view).sections(&page.path, source))
            }
        }
    }

    fn replay(&self, page: &IndexedPage, raw: Option<&[u8]>) -> RenderedPage {
        let factory = self
            .renderer_factory
            .as_ref()
            .expect("snapshots with deferred pages have a renderer factory");
        let view = self.view(&page.root);
        factory(&*view).render(&page.path, raw.unwrap_or(page.markdown.as_bytes()))
    }
}

fn empty_section(root: RootName) -> RootSection {
    RootSection {
        root,
        pages: Vec::new(),
        folders: Vec::new(),
        assets: IndexSet::new(),
    }
}

/// [`PageIndex::view`]'s unknown-root answer: a [`SectionView`] over nothing. Its lookups are root-independent, but
/// its asset URLs name the primary root.
fn empty_view() -> Arc<dyn PageIndexView> {
    static EMPTY_VIEW: LazyLock<Arc<SectionView>> =
        LazyLock::new(|| Arc::new(SectionView::new(&empty_section(RootName::PRIMARY))));
    Arc::clone(&*EMPTY_VIEW) as Arc<dyn PageIndexView>
}

/// One root's [`PageIndexView`]: every lookup (and the lowercase rescue) scoped to that section.
#[derive(Debug)]
struct SectionView {
    root: RootName,
    // Private lookup-only maps need no insertion order.
    by_path: HashMap<TreePath, Arc<IndexedPage>>,
    assets: IndexSet<TreePath>,
    // Directory insertion order determines their order in rescue lists.
    directories: IndexSet<TreePath>,
    /// Case-insensitive value to indexed paths, for the rescue scan (never crosses roots). Only looked up, but each
    /// list keeps insertion order: pages, then assets, then directories.
    by_lowercase_value: HashMap<String, Vec<TreePath>>,
}

impl SectionView {
    fn rescue_candidates<'a>(&'a self, path: &'a TreePath) -> impl Iterator<Item = &'a TreePath> {
        self.by_lowercase_value
            .get(&compat::lowercase(&path.value()))
            .into_iter()
            .flatten()
            .filter(move |candidate| *candidate != path)
    }

    fn new(section: &RootSection) -> SectionView {
        let by_path = section
            .pages
            .iter()
            .map(|page| (page.path.clone(), Arc::clone(page)))
            .collect();
        let directories: IndexSet<TreePath> = section
            .folders
            .iter()
            .map(|folder| folder.path.clone())
            .collect();
        let mut by_lowercase_value: HashMap<String, Vec<TreePath>> = HashMap::new();
        let candidates = section
            .pages
            .iter()
            .map(|page| &page.path)
            .chain(&section.assets)
            .chain(&directories);
        for path in candidates {
            // Full Unicode lowercase (`compat::lowercase`), despite the ASCII wording in
            // PageIndexView::case_insensitive_matches.
            by_lowercase_value
                .entry(compat::lowercase(&path.value()))
                .or_default()
                .push(path.clone());
        }
        SectionView {
            root: section.root.clone(),
            by_path,
            assets: section.assets.clone(),
            directories,
            by_lowercase_value,
        }
    }
}

impl PageIndexView for SectionView {
    fn kind_of(&self, path: &TreePath) -> Option<EntryKind> {
        if self.by_path.contains_key(path) {
            Some(EntryKind::Page)
        } else if self.assets.contains(path) {
            Some(EntryKind::Asset)
        } else if self.directories.contains(path) {
            Some(EntryKind::Directory)
        } else {
            None
        }
    }

    fn page_url(&self, page: &TreePath) -> Option<String> {
        let indexed = self.by_path.get(page)?;
        // A collision loser is excluded from path space; rendered links emit its permalink.
        Some(indexed.url().unwrap_or_else(|| indexed.permalink()))
    }

    fn asset_url(&self, asset: &TreePath) -> String {
        DiagramAsset::source_url(&self.root, asset)
    }

    fn asset_display_url(&self, asset: &TreePath) -> String {
        if DiagramAsset::is_browser_addressable(asset) {
            DiagramAsset::browser_url(&self.root, asset)
        } else {
            self.asset_url(asset)
        }
    }

    fn case_insensitive_matches(&self, path: &TreePath) -> Vec<TreePath> {
        self.rescue_candidates(path).cloned().collect()
    }

    fn case_insensitive_match_count(&self, path: &TreePath) -> usize {
        self.rescue_candidates(path).take(2).count()
    }
}

/// One indexed page: identity, its root (multi-root), canonical URL, render metadata, and the read payload
/// (`markdown` + `content_hash`) captured from the same bytes the render saw.
///
/// `url_path` is the canonical URL as a [`TreePath`] of DECODED slug segments (e.g. `notes/release-notes-2026`), the
/// form the alias registry stores, root-relative; `None` marks a same-parent slug-collision loser, excluded from path
/// space but fully reachable via its [`IndexedPage::permalink`]. [`IndexedPage::url`] is the wire form: `/{root}/` +
/// the RFC 3986 percent-encoded segments (unicode slugs are legal and encoded on emit; the root slug is URL-safe by
/// construction and never encoded, ADR-0011).
///
/// Carrying `markdown` and `content_hash` here is what makes every page response internally coherent: markdown,
/// html, hash, and citation all come from ONE published snapshot, so an on-disk edit between rescans can never pair
/// stale html with a fresh hash (the citation invariant heading citations lean on).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedPage {
    pub id: PageId,
    pub root: RootName,
    pub path: TreePath,
    /// The page-slug component of the URL construction (frontmatter `slug` else filename stem, slugified).
    pub slug: String,
    pub url_path: Option<TreePath>,
    /// Frontmatter `title`, then the first H1 text, then the filename stem.
    pub title: String,
    pub frontmatter: Frontmatter,
    /// True iff the id also lives in the file's frontmatter.
    pub materialized: bool,
    /// The `markdown` payload, VERBATIM: a plain (lenient) UTF-8 decode of the raw file bytes, BOM char included,
    /// frontmatter included, invalid sequences as U+FFFD. Deliberately unlike the patcher's strict decode: what an
    /// agent reads must be exactly what `base_hash` hashes, ever after.
    pub markdown: String,
    /// The frozen content hash (`CitationFactory::content_hash`) over the same raw bytes.
    pub content_hash: String,
    /// The last commit touching this file in Git mode, captured at index time and served disk-free exactly like
    /// `content_hash`; `None` off Git or for an as-yet-uncommitted page.
    ///
    /// **As-of-the-last-reindex invariant:** `commit` reflects the page's history at the moment of its last
    /// (re)index, never a request-time Git read. During an in-flight save a citation may momentarily pair a NEW
    /// `content_hash` with the PRIOR `commit` (a watcher rebuild slipping into the post-CAS/pre-commit window) until
    /// the save's own reindex republishes a coherent snapshot: bounded, self-healing, sub-second, never a durable
    /// mismatch.
    pub commit: Option<String>,
    pub headings: Vec<Heading>,
    pub links: Vec<PageLink>,
    pub render: IndexedRender,
}

/// How the owning snapshot supplies HTML and search sections for this page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexedRender {
    /// Output from a renderer that cannot promise replay, including synthetic fixtures.
    Prepared {
        html: String,
        sections: Vec<RenderedSection>,
    },
    /// Render from the stored source against the owning snapshot's root view. Use `raw` when decoding
    /// would change offsets or body validity. Otherwise `IndexedPage::markdown` contains the exact source.
    Deferred { raw: Option<Box<[u8]>> },
}

impl Default for IndexedRender {
    fn default() -> Self {
        Self::Prepared {
            html: String::new(),
            sections: Vec::new(),
        }
    }
}

impl IndexedRender {
    /// Takes ownership of the source and returns Markdown plus call-local sections for replayable pages.
    pub(crate) fn capture(
        supports_replay: bool,
        source: Vec<u8>,
        html: String,
        sections: Vec<RenderedSection>,
    ) -> (Self, String, Vec<RenderedSection>) {
        let (markdown, raw) = match String::from_utf8(source) {
            Ok(mut markdown) => {
                markdown.shrink_to_fit();
                (markdown, None)
            }
            Err(error) => {
                let source = error.into_bytes();
                let markdown = compat::decode_to_string(&source);
                let raw = supports_replay.then(|| source.into_boxed_slice());
                (markdown, raw)
            }
        };
        if supports_replay {
            (Self::Deferred { raw }, markdown, sections)
        } else {
            (Self::Prepared { html, sections }, markdown, Vec::new())
        }
    }
}

impl IndexedPage {
    /// The canonical path URL on the wire, or `None` for a collision loser (REST `url` field).
    // A method rather than a field, so it cannot go stale after a struct update that changes `root` or `url_path`.
    pub fn url(&self) -> Option<String> {
        self.url_path.as_ref().map(|url_path| {
            format!(
                "/{}/{}",
                self.root.value(),
                PercentCoding::encode_path(&url_path.value())
            )
        })
    }

    /// This page's real identity: the [`RootedPageId`] seam every id-bearing surface funnels through.
    pub fn rooted(&self) -> RootedPageId {
        RootedPageId {
            root: self.root.clone(),
            id: self.id,
        }
    }

    /// The permanent ID permalink, the durability layer, unaffected by any path change.
    pub fn permalink(&self) -> String {
        self.rooted().permalink()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::FolderMeta;

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b";
    const Z: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c";
    const W: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d";
    const U: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5e";
    const V: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5f";

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn root(raw: &str) -> RootName {
        RootName::require(raw).unwrap()
    }

    fn id(raw: &str) -> PageId {
        PageId::require(raw).unwrap()
    }

    fn paths(raws: &[&str]) -> Vec<TreePath> {
        raws.iter().map(|raw| path(raw)).collect()
    }

    /// A page whose URL path is the file path without `.md`.
    fn page(id: PageId, root: &RootName, raw: &str) -> Arc<IndexedPage> {
        page_with_url(id, root, raw, Some(raw.strip_suffix(".md").unwrap_or(raw)))
    }

    fn page_with_url(
        id: PageId,
        root: &RootName,
        raw: &str,
        url_path: Option<&str>,
    ) -> Arc<IndexedPage> {
        let name = raw.rsplit('/').next().unwrap_or(raw);
        Arc::new(IndexedPage {
            id,
            root: root.clone(),
            path: path(raw),
            slug: name.strip_suffix(".md").unwrap_or(name).to_owned(),
            url_path: url_path.map(path),
            title: "T".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: "h".to_owned(),
            commit: None,
            headings: Vec::new(),
            links: Vec::new(),
            render: IndexedRender::Prepared {
                html: String::new(),
                sections: vec![RenderedSection {
                    heading_id: None,
                    text: "body".to_owned(),
                }],
            },
        })
    }

    fn section(root: &RootName, pages: Vec<Arc<IndexedPage>>) -> RootSection {
        section_with(root, pages, &[], &[])
    }

    fn section_with(
        root: &RootName,
        pages: Vec<Arc<IndexedPage>>,
        folders: &[&str],
        assets: &[&str],
    ) -> RootSection {
        RootSection {
            root: root.clone(),
            pages,
            folders: folders
                .iter()
                .map(|raw| ContentFolder::new(path(raw)))
                .collect(),
            assets: assets.iter().map(|raw| path(raw)).collect(),
        }
    }

    fn rooted_path(root: &RootName, raw: &str) -> RootedPath {
        RootedPath {
            root: root.clone(),
            path: path(raw),
        }
    }

    // ---- Per-root ids ----

    #[test]
    fn the_same_id_in_two_different_roots_constructs_and_page_at_returns_each_roots_own_page() {
        let extra = root("extra");
        let x = id(X);
        let index = PageIndex::new(vec![
            section(
                &RootName::PRIMARY,
                vec![page(x, &RootName::PRIMARY, "guides/a.md")],
            ),
            section(&extra, vec![page(x, &extra, "notes/b.md")]),
        ])
        .unwrap();

        let primary = RootedPageId {
            root: RootName::PRIMARY,
            id: x,
        };
        let in_extra = RootedPageId {
            root: extra.clone(),
            id: x,
        };
        assert_eq!(
            index.page_at(&primary).expect("primary page").path,
            path("guides/a.md")
        );
        assert_eq!(
            index.page_at(&in_extra).expect("extra page").path,
            path("notes/b.md")
        );
        // A root nobody indexed.
        let ghost = RootedPageId {
            root: root("ghost"),
            id: x,
        };
        assert!(index.page_at(&ghost).is_none());
    }

    #[test]
    fn the_same_id_twice_in_one_root_still_throws_the_per_root_by_rooted_id_uniqueness_check() {
        let x = id(X);
        let failure = PageIndex::new(vec![section(
            &RootName::PRIMARY,
            vec![
                page(x, &RootName::PRIMARY, "guides/a.md"),
                page(x, &RootName::PRIMARY, "guides/b.md"),
            ],
        )])
        .unwrap_err();
        assert_eq!(failure, PageIndexError::DuplicateRootedId);
        assert!(failure.to_string().contains("duplicate (root, page id)"));
    }

    // ---- The PageIndex halves of IndexBuilder tests: the snapshot each test's tree publishes ----

    /// Per-root URL space: identical slugs in two roots BOTH keep their URL path and emit DISTINCT root-qualified
    /// URLs.
    #[test]
    fn identical_url_paths_in_two_roots_emit_distinct_root_qualified_urls() {
        let docs = RootName::PRIMARY;
        let extra = root("extra");
        let index = PageIndex::new(vec![
            section(
                &docs,
                vec![
                    page(id(X), &docs, "guides/setup.md"),
                    page_with_url(id(Y), &docs, "guides/zz-clash.md", None),
                ],
            ),
            section(&extra, vec![page(id(Z), &extra, "guides/setup.md")]),
        ])
        .unwrap();
        let main_setup = &index.by_path()[&rooted_path(&docs, "guides/setup.md")];
        let extra_setup = &index.by_path()[&rooted_path(&extra, "guides/setup.md")];
        assert_eq!(main_setup.url_path, extra_setup.url_path);
        assert_eq!(main_setup.url().as_deref(), Some("/docs/guides/setup"));
        assert_eq!(extra_setup.url().as_deref(), Some("/extra/guides/setup"));
        let main_clash = &index.by_path()[&rooted_path(&docs, "guides/zz-clash.md")];
        assert_eq!(main_clash.url(), None);
    }

    /// Lowercase rescue is scoped per root: a case-variant in one root never rescues in the other.
    #[test]
    fn the_lowercase_rescue_is_scoped_per_root() {
        let extra = root("extra");
        let index = PageIndex::new(vec![
            section(
                &RootName::PRIMARY,
                vec![page(id(X), &RootName::PRIMARY, "Docs/Page.md")],
            ),
            section(&extra, vec![page(id(Y), &extra, "other.md")]),
        ])
        .unwrap();
        let probe = path("docs/page.md");
        assert_eq!(
            index
                .view(&RootName::PRIMARY)
                .case_insensitive_matches(&probe),
            paths(&["Docs/Page.md"])
        );
        assert!(
            index
                .view(&extra)
                .case_insensitive_matches(&probe)
                .is_empty()
        );
    }

    /// Slug collision: the raw-byte-order winner owns the path and the loser is id-only with a persisted issue.
    /// A page and a sibling folder sharing a slug both resolve with no collision (ADR-0002).
    #[test]
    fn a_collision_loser_is_id_only_and_links_to_its_permalink() {
        let docs = RootName::PRIMARY;
        let index = PageIndex::new(vec![section(
            &docs,
            vec![
                page_with_url(id(X), &docs, "a b.md", Some("a-b")),
                page_with_url(id(Y), &docs, "a-b.md", None),
                page(id(Z), &docs, "docs/setup.md"),
                page(id(W), &docs, "docs/setup/intro.md"),
            ],
        )])
        .unwrap();

        let winner = &index.by_path()[&rooted_path(&docs, "a b.md")];
        let loser = &index.by_path()[&rooted_path(&docs, "a-b.md")];
        assert_eq!(winner.url().as_deref(), Some("/docs/a-b"));
        assert_eq!(loser.url(), None);
        assert_eq!(index.page_at(&loser.rooted()), Some(loser));
        assert_eq!(
            index.by_url_path().get(&rooted_path(&docs, "a-b")),
            Some(winner)
        );
        assert_eq!(
            index.view(&docs).page_url(&loser.path),
            Some(format!("/p/docs/{}", loser.id.value()))
        );

        let setup = &index.by_path()[&rooted_path(&docs, "docs/setup.md")];
        let intro = &index.by_path()[&rooted_path(&docs, "docs/setup/intro.md")];
        assert_eq!(setup.url().as_deref(), Some("/docs/docs/setup"));
        assert_eq!(intro.url().as_deref(), Some("/docs/docs/setup/intro"));
    }

    // ---- Expected values recorded from Plainbase 0.7's page index ----

    #[test]
    fn the_rescue_folds_with_compat_lowercase_and_lists_pages_then_assets_then_directories() {
        let docs = RootName::PRIMARY;
        let index = PageIndex::new(vec![section_with(
            &docs,
            vec![
                page_with_url(id(X), &docs, "x/Guide.md", Some("x/guide")),
                page_with_url(id(Y), &docs, "\u{0391}\u{03A3}-\u{0392}.md", Some("as-b")),
                page_with_url(id(Z), &docs, "\u{0130}ndex.md", Some("index")),
            ],
            &["x/guide.MD", "\u{00C4}"],
            &["x/GUIDE.md", "b/Z.png", "b/z.PNG"],
        )])
        .unwrap();
        let view = index.view(&docs);
        let cases: &[(&str, &[&str])] = &[
            ("x/guide.md", &["x/Guide.md", "x/GUIDE.md", "x/guide.MD"]),
            // The probe itself is left out.
            ("x/GUIDE.md", &["x/Guide.md", "x/guide.MD"]),
            // A capital sigma stays medial before a joining hyphen; Unicode's Final_Sigma would make it final.
            (
                "\u{03B1}\u{03C3}-\u{03B2}.md",
                &["\u{0391}\u{03A3}-\u{0392}.md"],
            ),
            ("\u{03B1}\u{03C2}-\u{03B2}.md", &[]),
            // U+0130 lowercases to i plus U+0307, so plain `index.md` does not match.
            ("i\u{0307}ndex.md", &["\u{0130}ndex.md"]),
            ("index.md", &[]),
            // Full Unicode folding, not the ASCII folding the trait doc describes.
            ("\u{00E4}", &["\u{00C4}"]),
            ("b/z.png", &["b/Z.png", "b/z.PNG"]),
            ("B/Z.PNG", &["b/Z.png", "b/z.PNG"]),
        ];
        for (probe, expected) in cases {
            assert_eq!(
                view.case_insensitive_matches(&path(probe)),
                paths(expected),
                "{probe:?}"
            );
        }
    }

    #[test]
    fn rescue_match_count_is_capped_scoped_and_excludes_the_probe() {
        let docs = RootName::PRIMARY;
        let index = PageIndex::new(vec![section_with(
            &docs,
            vec![page(id(X), &docs, "Guide.md")],
            &["guide.MD"],
            &["GUIDE.md", "\u{00C4}.png"],
        )])
        .unwrap();
        let view = index.view(&docs);
        for (probe, expected) in [
            ("missing.md", 0),
            ("Guide.md", 2),
            ("guide.md", 2),
            ("\u{00E4}.png", 1),
            ("\u{00C4}.png", 0),
        ] {
            assert_eq!(
                view.case_insensitive_match_count(&path(probe)),
                expected,
                "{probe}"
            );
        }
        assert_eq!(
            index
                .view(&root("extra"))
                .case_insensitive_match_count(&path("guide.md")),
            0
        );
    }

    #[test]
    fn kind_of_prefers_page_then_asset_then_directory_and_the_rescue_keeps_each_entry() {
        let docs = RootName::PRIMARY;
        let index = PageIndex::new(vec![section_with(
            &docs,
            vec![page(id(X), &docs, "p.md")],
            &["p.md", "a.png", "d"],
            &["p.md", "a.png"],
        )])
        .unwrap();
        let view = index.view(&docs);
        assert_eq!(view.kind_of(&path("p.md")), Some(EntryKind::Page));
        assert_eq!(view.kind_of(&path("a.png")), Some(EntryKind::Asset));
        assert_eq!(view.kind_of(&path("d")), Some(EntryKind::Directory));
        assert_eq!(view.kind_of(&path("nope.md")), None);
        assert_eq!(
            view.case_insensitive_matches(&path("P.MD")),
            paths(&["p.md", "p.md", "p.md"])
        );
    }

    #[test]
    fn urls_percent_encode_the_url_path_under_the_root() {
        let docs = RootName::PRIMARY;
        let extra = root("extra");
        let index = PageIndex::new(vec![
            section_with(
                &docs,
                vec![
                    page_with_url(
                        id(X),
                        &docs,
                        "caf\u{00E9} notes/a b.md",
                        Some("caf\u{00E9} notes/a b"),
                    ),
                    page_with_url(id(Y), &docs, "loser.md", None),
                ],
                &[],
                &[
                    "diagrams/flow.mmd",
                    "img/a b.png",
                    "a\\b.mmd",
                    "diagrams/FLOW.MMD",
                ],
            ),
            section_with(
                &extra,
                vec![page(id(X), &extra, "guides/setup.md")],
                &[],
                &["diagrams/flow.mmd"],
            ),
        ])
        .unwrap();
        let urls: Vec<(Option<String>, String)> = index
            .pages()
            .iter()
            .map(|page| (page.url(), page.permalink()))
            .collect();
        assert_eq!(
            urls,
            [
                (
                    Some("/docs/caf%C3%A9%20notes/a%20b".to_owned()),
                    format!("/p/docs/{X}")
                ),
                (None, format!("/p/docs/{Y}")),
                (
                    Some("/extra/guides/setup".to_owned()),
                    format!("/p/extra/{X}")
                ),
            ]
        );
        let view = index.view(&docs);
        assert_eq!(
            view.page_url(&path("caf\u{00E9} notes/a b.md")).as_deref(),
            Some("/docs/caf%C3%A9%20notes/a%20b")
        );
        assert_eq!(
            view.page_url(&path("loser.md")),
            Some(format!("/p/docs/{Y}"))
        );
        let assets: &[(&str, &str, &str)] = &[
            (
                "diagrams/flow.mmd",
                "/assets/docs/diagrams/flow.mmd",
                "/browse/docs/diagrams/flow.mmd",
            ),
            (
                "img/a b.png",
                "/assets/docs/img/a%20b.png",
                "/assets/docs/img/a%20b.png",
            ),
            (
                "a\\b.mmd",
                "/assets/docs/a%5Cb.mmd",
                "/assets/docs/a%5Cb.mmd",
            ),
            (
                "diagrams/FLOW.MMD",
                "/assets/docs/diagrams/FLOW.MMD",
                "/assets/docs/diagrams/FLOW.MMD",
            ),
        ];
        for (asset, url, display) in assets {
            assert_eq!(view.asset_url(&path(asset)), *url);
            assert_eq!(view.asset_display_url(&path(asset)), *display);
        }
        let flow = path("diagrams/flow.mmd");
        let extra_view = index.view(&extra);
        assert_eq!(
            extra_view.asset_url(&flow),
            "/assets/extra/diagrams/flow.mmd"
        );
        assert_eq!(
            extra_view.asset_display_url(&flow),
            "/browse/extra/diagrams/flow.mmd"
        );
    }

    #[test]
    fn by_url_path_skips_losers_and_keeps_page_order() {
        let docs = RootName::PRIMARY;
        let extra = root("extra");
        let index = PageIndex::new(vec![
            section(
                &docs,
                vec![
                    page_with_url(id(X), &docs, "z.md", Some("z")),
                    page_with_url(id(Y), &docs, "loser.md", None),
                    page_with_url(id(Z), &docs, "a.md", Some("a")),
                ],
            ),
            section(
                &extra,
                vec![page_with_url(id(X), &extra, "m.md", Some("m"))],
            ),
        ])
        .unwrap();
        let keys: Vec<String> = index
            .by_url_path()
            .keys()
            .map(|key| format!("{}:{}", key.root, key.path))
            .collect();
        assert_eq!(keys, ["docs:z", "docs:a", "extra:m"]);
        let pages: Vec<String> = index.pages().iter().map(|page| page.path.value()).collect();
        assert_eq!(pages, ["z.md", "loser.md", "a.md", "m.md"]);
        let by_path: Vec<String> = index.by_path().keys().map(|key| key.path.value()).collect();
        assert_eq!(by_path, pages);
        let by_id: Vec<String> = index
            .by_rooted_id()
            .keys()
            .map(|key| format!("{}:{}", key.root, key.id))
            .collect();
        assert_eq!(
            by_id,
            [
                format!("docs:{X}"),
                format!("docs:{Y}"),
                format!("docs:{Z}"),
                format!("extra:{X}")
            ]
        );
    }

    #[test]
    fn an_unknown_root_gets_an_empty_section_under_its_name_and_the_primary_rooted_empty_view() {
        let docs = RootName::PRIMARY;
        let ghost = root("ghost");
        let index = PageIndex::new(vec![section_with(
            &docs,
            vec![page(id(X), &docs, "loser.md")],
            &["dir"],
            &["img/a b.png"],
        )])
        .unwrap();
        let unknown = index.section(&ghost);
        assert!(matches!(unknown, Cow::Owned(_)));
        assert_eq!(*unknown, empty_section(ghost.clone()));
        assert!(matches!(index.section(&docs), Cow::Borrowed(_)));

        let view = index.view(&ghost);
        assert_eq!(
            view.asset_url(&path("img/a b.png")),
            "/assets/docs/img/a%20b.png"
        );
        assert_eq!(
            view.asset_display_url(&path("diagrams/flow.mmd")),
            "/browse/docs/diagrams/flow.mmd"
        );
        assert_eq!(view.kind_of(&path("loser.md")), None);
        assert!(view.case_insensitive_matches(&path("loser.md")).is_empty());
        assert!(Arc::ptr_eq(&view, &PageIndex::empty().view(&root("other"))));
        assert!(Arc::ptr_eq(&index.view(&docs), &index.view(&docs)));
    }

    #[test]
    fn non_page_path_page_url_returns_none() {
        let docs = RootName::PRIMARY;
        let index =
            PageIndex::new(vec![section_with(&docs, Vec::new(), &[], &["x/GUIDE.md"])]).unwrap();
        assert_eq!(index.view(&docs).page_url(&path("x/GUIDE.md")), None);
    }

    #[test]
    fn empty_view_page_url_returns_none() {
        assert_eq!(
            PageIndex::empty()
                .view(&root("ghost"))
                .page_url(&path("loser.md")),
            None
        );
    }

    #[test]
    fn construction_refusals_keep_their_order_and_messages() {
        let docs = RootName::PRIMARY;
        let extra = root("extra");
        let duplicate_root =
            PageIndex::new(vec![section(&docs, Vec::new()), section(&docs, Vec::new())])
                .unwrap_err();
        assert_eq!(duplicate_root, PageIndexError::DuplicateRootSection);
        assert_eq!(
            duplicate_root.to_string(),
            "duplicate root section in snapshot"
        );

        let foreign = PageIndex::new(vec![
            section(&docs, Vec::new()),
            section(&extra, vec![page(id(X), &docs, "a.md")]),
        ])
        .unwrap_err();
        assert_eq!(
            foreign.to_string(),
            "page under a foreign root in section 'extra'"
        );

        // A duplicate root is reported before a foreign page.
        let both = PageIndex::new(vec![
            section(&extra, vec![page(id(X), &docs, "a.md")]),
            section(&extra, Vec::new()),
        ])
        .unwrap_err();
        assert_eq!(both, PageIndexError::DuplicateRootSection);

        // The first foreign section in order is named, and a foreign page wins over a duplicate URL path.
        let first = PageIndex::new(vec![
            section(
                &docs,
                vec![
                    page_with_url(id(X), &docs, "a.md", Some("a")),
                    page_with_url(id(Y), &docs, "b.md", Some("a")),
                ],
            ),
            section(&extra, vec![page_with_url(id(X), &docs, "a.md", Some("z"))]),
            section(
                &root("more"),
                vec![page_with_url(id(X), &docs, "q.md", Some("q"))],
            ),
        ])
        .unwrap_err();
        assert_eq!(
            first,
            PageIndexError::ForeignRoot {
                root: extra.clone()
            }
        );

        // The same URL path in two roots, and two losers in one root, are legal.
        let same_url = PageIndex::new(vec![
            section(&docs, vec![page(id(X), &docs, "a.md")]),
            section(&extra, vec![page(id(Y), &extra, "a.md")]),
        ]);
        assert!(same_url.is_ok());
        let two_losers = PageIndex::new(vec![section(
            &docs,
            vec![
                page_with_url(id(X), &docs, "a.md", None),
                page_with_url(id(Y), &docs, "b.md", None),
            ],
        )]);
        assert!(two_losers.is_ok());
    }

    #[test]
    fn a_duplicate_url_path_is_refused_before_a_duplicate_id() {
        let docs = RootName::PRIMARY;
        let both = PageIndex::new(vec![section(
            &docs,
            vec![
                page_with_url(id(X), &docs, "a.md", Some("a")),
                page_with_url(id(X), &docs, "b.md", Some("a")),
            ],
        )])
        .unwrap_err();
        assert_eq!(both, PageIndexError::DuplicateUrlPath);
        assert_eq!(both.to_string(), "duplicate canonical URL path in snapshot");

        let id_only = PageIndex::new(vec![section(
            &docs,
            vec![
                page_with_url(id(X), &docs, "a.md", Some("a")),
                page_with_url(id(X), &docs, "b.md", Some("b")),
            ],
        )])
        .unwrap_err();
        assert_eq!(id_only.to_string(), "duplicate (root, page id) in snapshot");
    }

    #[test]
    fn construction_refuses_deferred_pages_without_a_renderer_factory() {
        let docs = RootName::PRIMARY;
        let mut deferred = page(id(X), &docs, "a.md");
        Arc::make_mut(&mut deferred).render = IndexedRender::Deferred { raw: None };
        assert_eq!(
            PageIndex::new(vec![section(
                &docs,
                vec![Arc::clone(&deferred), page(id(X), &docs, "b.md")],
            )])
            .unwrap_err(),
            PageIndexError::DuplicateRootedId
        );
        assert_eq!(
            PageIndex::new(vec![section(&docs, vec![deferred])]).unwrap_err(),
            PageIndexError::MissingRendererFactory
        );
    }

    #[test]
    fn empty_is_one_shared_snapshot_and_a_new_empty_index_is_another() {
        let empty = PageIndex::empty();
        assert!(Arc::ptr_eq(&empty, &PageIndex::empty()));
        let fresh = Arc::new(PageIndex::new(Vec::new()).unwrap());
        assert!(!Arc::ptr_eq(&empty, &fresh));
        assert!(empty.pages().is_empty());
        assert!(empty.sections().is_empty());
        assert!(empty.by_url_path().is_empty());
    }

    /// The per-call scan that defines a live folder URL: the oracle for the per-snapshot set.
    fn oracle(snapshot: &PageIndex, path: &RootedPath) -> bool {
        let section = snapshot.section(&path.root);
        let urls = CanonicalUrlBuilder::folder_url_paths(&section.folders);
        let Some((folder, _)) = urls
            .iter()
            .find(|(_, url)| url.as_ref() == Some(&path.path))
        else {
            return false;
        };
        let prefix = folder.segments();
        let under_folder = |candidate: &TreePath| {
            let segments = candidate.segments();
            segments.len() > prefix.len() && segments.starts_with(prefix)
        };
        section.pages.iter().any(|page| under_folder(&page.path))
            || section
                .assets
                .iter()
                .any(|asset| under_folder(asset) && DiagramAsset::is_browser_addressable(asset))
    }

    #[test]
    fn live_folder_urls_agree_with_the_scan_definition() {
        let docs = RootName::PRIMARY;
        let ops = root("ops");
        let mut docs_section = section_with(
            &docs,
            vec![
                page_with_url(id(X), &docs, "a-b/lost.md", None),
                page_with_url(id(Y), &docs, "deep/mid/leaf.md", Some("deep/mid/leaf")),
                page_with_url(id(Z), &docs, "v2 docs/setup.md", Some("version-two/setup")),
                page_with_url(id(W), &docs, "c/lost.md", None),
                page_with_url(id(U), &docs, "x/x/p.md", Some("x/x/p")),
            ],
            &[
                // "a b" sorts first by raw bytes, so it wins the shared "a-b" segment.
                "a-b",
                "a b",
                "diagrams",
                "charts",
                "charts/sub",
                "images",
                "odd",
                "deep",
                "deep/mid",
                "c",
                // Without "X" or "x" folders both slugify to "x/x"; the empty first one decides.
                "X/x",
                "x/x",
            ],
            &[
                "diagrams/flow.mmd",
                "charts/sub/flow.mmd",
                "images/pixel.png",
                "odd/x\\y.mmd",
            ],
        );
        docs_section.folders.push(ContentFolder {
            meta: Some(FolderMeta {
                slug: Some("Version Two".to_owned()),
                ..FolderMeta::default()
            }),
            ..ContentFolder::new(path("v2 docs"))
        });
        let ops_section = section_with(
            &ops,
            vec![page_with_url(
                id(V),
                &ops,
                "runbooks/r.md",
                Some("runbooks/r"),
            )],
            &["runbooks"],
            &[],
        );
        let index = PageIndex::new(vec![docs_section, ops_section]).unwrap();

        let mut probes: IndexSet<TreePath> = IndexSet::new();
        for section in index.sections() {
            let folder_urls = CanonicalUrlBuilder::folder_url_paths(&section.folders);
            probes.extend(folder_urls.into_values().flatten());
            probes.extend(section.folders.iter().map(|folder| folder.path.clone()));
            for page in &section.pages {
                probes.extend(page.url_path.clone());
                probes.insert(page.path.clone());
            }
        }
        probes.insert(path("nowhere"));
        for root in [&docs, &ops, &root("ghost")] {
            for probe in &probes {
                let rooted = RootedPath {
                    root: root.clone(),
                    path: probe.clone(),
                };
                assert_eq!(
                    index.is_live_folder_url(&rooted),
                    oracle(&index, &rooted),
                    "{root}:{probe}"
                );
            }
        }

        let expected: HashSet<RootedPath> = [
            "diagrams",
            "charts",
            "charts/sub",
            "deep",
            "deep/mid",
            "version-two",
            "c",
        ]
        .into_iter()
        .map(|raw| rooted_path(&docs, raw))
        .chain([rooted_path(&ops, "runbooks")])
        .collect();
        assert_eq!(index.live_folder_urls, expected);
    }
}
