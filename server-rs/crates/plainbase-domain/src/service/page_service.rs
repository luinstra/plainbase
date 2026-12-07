//! Page reads by id or URL path over the published index snapshot.

use std::sync::Arc;

use crate::content::TreePath;
use crate::page::{Citation, IndexedPage, PageIndex};
use crate::root::{RootName, RootedPageId, RootedPath};
use crate::service::{CanonicalUrlBuilder, CitationFactory, IndexBuilder, UrlAliasRegistry};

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
///   the root segment off first), matched case-sensitively. Canonical page paths and live folder URLs take precedence over
///   aliases. An alias hit returns the page whose payload carries the current canonical `url`, so clients self-correct.
pub struct PageService {
    index_builder: Arc<IndexBuilder>,
    alias_registry: Arc<UrlAliasRegistry>,
    citations: CitationFactory,
}

impl std::fmt::Debug for PageService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageService").finish_non_exhaustive()
    }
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
            self.alias_registry
                .find(&rooted)
                .filter(|_| !CanonicalUrlBuilder::is_live_folder_url(snapshot, &rooted))
                .and_then(|target| snapshot.page_at(&target))
        })?;
        Some(self.payload(page))
    }

    /// The rendered-html payload at `rooted`'s exact identity in `snapshot`, or `None` (the [`PageService::page_at`] twin).
    pub fn html_at(&self, snapshot: &PageIndex, rooted: &RootedPageId) -> Option<PageHtmlPayload> {
        snapshot.page_at(rooted).map(|page| PageHtmlPayload {
            page: Arc::clone(page),
            html: snapshot.render_html(page),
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
    pub html: String,
    pub citation: Citation,
}

#[cfg(test)]
mod tests {
    use super::*;
    use indexmap::{IndexMap, IndexSet};

    use crate::compat;
    use crate::content::{ContentPathPolicy, ContentStore};
    use crate::history::{
        Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError,
        HistoryProvider,
    };
    use crate::page::{Frontmatter, FrontmatterParser, PageId, PageIndexView, RootSection};
    use crate::render::{MarkdownRenderer, RenderedPage};
    use crate::repository::{
        NoRetirements, NoTopology, PageCheckpointRepository, RetirementRepository, StoreError,
        UrlAlias, UrlAliasRepository,
    };
    use crate::root::{
        BindingLatch, HistoryMode, ObservationEpoch, Root, RootAvailability, RootBackend,
        RootConvergence, RootLimbo,
    };
    use crate::service::absence_classifier::tests::{FakeContentStore, FakeRead, MemIdMap};
    use crate::service::{
        FrontmatterPatcher, IndexBuilderPorts, IndexBuilderSource, PageIdentityService,
        UuidV7IdProvider,
    };
    struct NoHistory;
    impl HistoryProvider for NoHistory {
        fn enabled(&self) -> bool {
            false
        }
        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            unreachable!("history is off")
        }
        fn commit_changes(
            &self,
            _: &[HistoryChange],
            _: &str,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            unreachable!("history is off")
        }
        fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            Ok(IndexMap::new())
        }
        fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            Ok(Vec::new())
        }
        fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
            unreachable!("history is off")
        }
        fn prepare(&self) -> Result<(), HistoryError> {
            Ok(())
        }
        fn gate_check(&self) -> Result<(), HistoryError> {
            Ok(())
        }
        fn current_head(&self) -> Option<String> {
            None
        }
        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            false
        }
        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            None
        }
    }

    struct NoAliases;
    impl UrlAliasRepository for NoAliases {
        fn register(&self, _: &RootedPath, _: &RootedPageId) -> Result<(), StoreError> {
            Ok(())
        }
        fn find(&self, _: &RootedPath) -> Result<Option<RootedPageId>, StoreError> {
            Ok(None)
        }
        fn aliases(&self) -> Result<Vec<UrlAlias>, StoreError> {
            Ok(Vec::new())
        }
        fn drop_shadowed(&self, _: &RootedPath) -> Result<Option<UrlAlias>, StoreError> {
            Ok(None)
        }
    }

    struct NoCheckpoints;
    impl PageCheckpointRepository for NoCheckpoints {
        fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
            IndexMap::new()
        }
        fn replace(&self, _: &IndexMap<RootedPageId, Option<TreePath>>) -> Result<(), StoreError> {
            Ok(())
        }
    }

    struct NoFrontmatter;
    impl FrontmatterParser for NoFrontmatter {
        fn parse(&self, _: &[u8]) -> Frontmatter {
            Frontmatter::empty()
        }
    }

    struct Plain;
    impl MarkdownRenderer for Plain {
        fn render(&self, _: &TreePath, _: &[u8]) -> RenderedPage {
            RenderedPage {
                html: String::new(),
                headings: Vec::new(),
                links: Vec::new(),
                sections: Vec::new(),
                blocks: Vec::new(),
            }
        }
        fn render_fragment(&self, _: &TreePath, markdown: &str) -> String {
            markdown.to_owned()
        }
    }

    fn plain<'v>(_: &'v dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'v> {
        Box::new(Plain)
    }

    fn index_builder(aliases: Arc<UrlAliasRegistry>) -> Arc<IndexBuilder> {
        let store: Arc<dyn ContentStore> = Arc::new(
            FakeContentStore::new().with("alpha.md", FakeRead::Bytes(b"# Alpha\n".to_vec())),
        );
        let root = Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: std::path::PathBuf::from("/roots/docs"),
            },
            true,
            HistoryMode::Off,
        );
        let retirements: Arc<dyn RetirementRepository> = Arc::new(NoRetirements);
        let ports = IndexBuilderPorts {
            frontmatter_parser: Arc::new(NoFrontmatter),
            renderer_factory: Arc::new(plain),
            identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
            patcher: Arc::new(FrontmatterPatcher::default()),
            id_map: Arc::new(MemIdMap::default()),
            alias_registry: aliases,
            checkpoint: Arc::new(NoCheckpoints),
            citations: CitationFactory,
            registered_roots: std::collections::HashSet::from([RootName::PRIMARY]),
            listeners: Vec::new(),
            page_listeners: Vec::new(),
            search_indexer: None,
            availability: Arc::new(RootAvailability::new(Arc::new(compat::SystemClock))),
            retirements: retirements.clone(),
            limbo: Arc::new(RootLimbo::default()),
            epochs: Arc::new(ObservationEpoch::new(
                retirements,
                Arc::new(RootConvergence::new()),
            )),
            bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
            policies: IndexMap::from([(RootName::PRIMARY, ContentPathPolicy::all())]),
        };
        let rank = |name: &RootName| if *name == RootName::PRIMARY { 0 } else { -1 };
        let sources = vec![IndexBuilderSource::new(root, store, Arc::new(NoHistory))];
        Arc::new(IndexBuilder::new(sources, &rank, ports).expect("one registered root"))
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn page(root: RootName, id: &str, name: &str) -> Arc<IndexedPage> {
        Arc::new(IndexedPage {
            id: PageId::require(id).unwrap(),
            root,
            path: path(&format!("{name}.md")),
            slug: name.to_owned(),
            url_path: Some(path(name)),
            title: name.to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: format!("# {name}\n"),
            content_hash: CitationFactory.content_hash(format!("# {name}\n").as_bytes()),
            commit: None,
            headings: Vec::new(),
            links: Vec::new(),
            render: crate::page::IndexedRender::Prepared {
                html: format!("<h1>{name}</h1>"),
                sections: Vec::new(),
            },
        })
    }

    fn snapshot(pages: &[Arc<IndexedPage>]) -> PageIndex {
        let mut sections: IndexMap<RootName, RootSection> = IndexMap::new();
        for page in pages {
            sections
                .entry(page.root.clone())
                .or_insert_with(|| RootSection {
                    root: page.root.clone(),
                    pages: Vec::new(),
                    folders: Vec::new(),
                    assets: IndexSet::new(),
                })
                .pages
                .push(page.clone());
        }
        PageIndex::new(sections.into_values().collect()).unwrap()
    }

    fn service() -> PageService {
        let aliases = Arc::new(UrlAliasRegistry::new(Arc::new(NoAliases)).unwrap());
        PageService::new(index_builder(aliases.clone()), aliases, CitationFactory)
    }

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197b555-1111-7222-8333-444455556666";

    #[test]
    fn a_live_canonical_path_wins_over_an_alias() {
        let service = service();
        let canonical = page(RootName::PRIMARY, X, "live");
        let target = page(RootName::PRIMARY, Y, "elsewhere");
        let snapshot = snapshot(&[canonical.clone(), target.clone()]);
        let alias = RootedPath {
            root: RootName::PRIMARY,
            path: path("live"),
        };
        service
            .alias_registry
            .register(&alias, &target.rooted())
            .unwrap();
        assert_eq!(service.alias_registry.find(&alias), Some(target.rooted()));
        // The read contract uses the supplied snapshot, even while the builder's current snapshot is empty.
        assert!(service.index().pages().is_empty());
        let expected = PagePayload {
            page: canonical.clone(),
            citation: CitationFactory.page_level(&canonical, &canonical.content_hash),
        };
        assert_eq!(
            service.by_url_path(&snapshot, &alias.root, &alias.path),
            Some(expected.clone())
        );
        assert_eq!(
            service.page_at(&snapshot, &canonical.rooted()),
            Some(expected.clone())
        );
        assert_eq!(
            service.html_at(&snapshot, &canonical.rooted()),
            Some(PageHtmlPayload {
                page: canonical,
                html: "<h1>live</h1>".to_owned(),
                citation: expected.citation,
            })
        );
    }

    #[test]
    fn an_alias_uses_the_targets_root_and_id() {
        let service = service();
        let local = page(RootName::PRIMARY, X, "local");
        let target = page(RootName::require("extra").unwrap(), X, "current");
        let snapshot = snapshot(&[local.clone(), target.clone()]);
        let alias = RootedPath {
            root: RootName::PRIMARY,
            path: path("old"),
        };
        service
            .alias_registry
            .register(&alias, &target.rooted())
            .unwrap();
        let expected = PagePayload {
            page: target.clone(),
            citation: CitationFactory.page_level(&target, &target.content_hash),
        };
        let resolved = service
            .by_url_path(&snapshot, &alias.root, &alias.path)
            .unwrap();
        assert_eq!(resolved.page.url().as_deref(), Some("/extra/current"));
        assert_eq!(resolved, expected);
        assert_eq!(
            service.page_at(&snapshot, &target.rooted()),
            Some(expected.clone())
        );
        assert_eq!(
            service.page_at(&snapshot, &local.rooted()).unwrap().page,
            local
        );
        assert_eq!(
            service.html_at(&snapshot, &target.rooted()),
            Some(PageHtmlPayload {
                page: target,
                html: "<h1>current</h1>".to_owned(),
                citation: expected.citation,
            })
        );
    }
}
