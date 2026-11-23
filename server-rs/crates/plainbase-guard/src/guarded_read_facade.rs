//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/GuardedReadFacade.kt`.

use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_domain::content::{ContentPathPolicy, TreePath, allows_root_file};
use plainbase_domain::page::{IndexedPage, PageId, PageIndex};
use plainbase_domain::principal::Principal;
use plainbase_domain::root::{
    RootAvailability, RootName, RootRegistry, RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, AmbiguousPageId, CurrentIndex, IdResolution, LinkChecker, LinkReport,
    PageHtmlPayload, PagePayload, PageRootResolver, PageService, PermalinkResolution,
    PolicyService, Retired, RootStatus, RootUnavailable, RootedResource, ServiceError,
    UrlAliasRegistry,
};

/// Guards page reads while keeping the raw services private to the facade.
/// Authorization precedes topology so denied callers cannot infer page existence or root health.
/// The transport maps the typed errors to its own responses.
pub struct GuardedReadFacade {
    ports: GuardedReadFacadePorts,
}

impl fmt::Debug for GuardedReadFacade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedReadFacade").finish_non_exhaustive()
    }
}

/// Inputs for guarded page, alias, and permalink reads.
pub struct GuardedReadFacadePorts {
    pub policy: Arc<PolicyService>,
    pub page_service: Arc<PageService>,
    /// Reads the currently published immutable index from the index builder.
    pub current_index: CurrentIndex,
    pub alias_registry: Arc<UrlAliasRegistry>,
    pub link_checker: LinkChecker,
    pub registry: Arc<RootRegistry>,
    pub availability: Arc<RootAvailability>,
    /// Owns durable page identity and root serving status. Use it for both decisions so the facade
    /// does not reconstruct them from raw id map or registry lookups.
    pub resolver: Arc<PageRootResolver>,
    /// Shares the same absence decision as the write and index paths.
    pub absence: Arc<AbsenceClassifier>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for GuardedReadFacadePorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedReadFacadePorts")
            .finish_non_exhaustive()
    }
}

impl GuardedReadFacade {
    /// Wires the services for guarded page reads.
    pub fn new(ports: GuardedReadFacadePorts) -> Self {
        Self { ports }
    }

    /// Reads a page from one published snapshot using the optional root pin.
    pub fn page_by_id(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<PagePayload>, ServiceError> {
        Ok(self
            .gated_snapshot(principal, id, root)?
            .and_then(|(snapshot, rooted)| self.ports.page_service.page_at(&snapshot, &rooted)))
    }

    /// Reads a page's published HTML using the optional root pin.
    pub fn page_html(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<PageHtmlPayload>, ServiceError> {
        Ok(self
            .gated_snapshot(principal, id, root)?
            .and_then(|(snapshot, rooted)| self.ports.page_service.html_at(&snapshot, &rooted)))
    }

    /// Reports published link and anchor failures for the selected page.
    pub fn validate_links(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<LinkReport>, ServiceError> {
        let Some((snapshot, rooted)) = self.gated_snapshot(principal, id, root)? else {
            return Ok(None);
        };
        let Some(page) = snapshot.page_at(&rooted) else {
            return Ok(None);
        };
        // Keep one resolution model by filtering the existing whole-index check. The full sweep is
        // acceptable for an infrequent agent operation and can be optimized behind this API.
        // Comparing both root and path keeps identical paths in different roots separate.
        let mut report = self.ports.link_checker.check(&snapshot)?;
        report
            .broken
            .retain(|broken| broken.page.root == page.root && broken.page.path == page.path);
        Ok(Some(report))
    }

    /// Reads a page's published metadata using the optional root pin.
    pub fn page_metadata(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<IndexedPage>, ServiceError> {
        Ok(self
            .gated_snapshot(principal, id, root)?
            .and_then(|(snapshot, rooted)| {
                snapshot.page_at(&rooted).map(|page| page.as_ref().clone())
            }))
    }

    // One immutable snapshot travels through root selection and the final lookup. A concurrent
    // rebuild could otherwise remove the authorized page or publish carried bytes for a down root.
    fn gated_snapshot(
        &self,
        principal: &Principal,
        id: PageId,
        pinned_root: Option<&RootName>,
    ) -> Result<Option<(Arc<PageIndex>, RootedPageId)>, ServiceError> {
        self.ports.policy.check_read(principal, &id.value())?;
        let snapshot = (self.ports.current_index)();
        let rooted = match pinned_root {
            Some(root) => self.pinned_id(root, id, &snapshot)?,
            None => self.unpinned_id(id, &snapshot)?,
        };
        Ok(rooted.map(|rooted| (snapshot, rooted)))
    }

    fn pinned_id(
        &self,
        root: &RootName,
        id: PageId,
        snapshot: &PageIndex,
    ) -> Result<Option<RootedPageId>, ServiceError> {
        // The id-level read check has already passed, so an unregistered pin can return a 404.
        if self.ports.registry.by_name(root).is_none() {
            return Ok(None);
        }
        let rooted = RootedPageId {
            root: root.clone(),
            id,
        };
        // The id-level read check makes it safe to use the eligible bytes from the current snapshot
        // while a binding changes. The next publish refreshes them. Only misses need a durable
        // check to distinguish 404 from 503. This path never answers 410.
        // Only permalinks do.
        if snapshot
            .page_at(&rooted)
            .is_some_and(|page| self.allows_page(page))
        {
            self.require_available(root)?;
        } else if self.ports.resolver.binds_live(root, id)? {
            self.require_available(root)?;
            self.ports
                .absence
                .require_verified_absence(root, id, snapshot)?;
        } else {
            return Ok(None);
        }
        Ok(Some(rooted))
    }

    fn unpinned_id(
        &self,
        id: PageId,
        snapshot: &PageIndex,
    ) -> Result<Option<RootedPageId>, ServiceError> {
        // Durable ownership can name a root that has never appeared in the published index.
        // Ambiguity preserves the resolver's ranked candidates without choosing or probing one.
        let root = match self.ports.resolver.resolve(id)? {
            IdResolution::None => return Ok(None),
            IdResolution::Ambiguous {
                candidates,
                has_retired_candidate,
            } => {
                return Err(AmbiguousPageId {
                    id,
                    candidates,
                    has_retired_candidate,
                }
                .into());
            }
            IdResolution::One { root } => root,
        };
        self.require_available(&root)?;
        // A live binding lacking witnessed bytes on a serving root merits its own 503.
        self.ports
            .absence
            .require_verified_absence(&root, id, snapshot)?;
        Ok(Some(RootedPageId { root, id }))
    }

    /// Reads a canonical URL path or alias after gating the route root and the served root.
    pub fn page_by_url_path(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<Option<PagePayload>, ServiceError> {
        self.check_path_read(principal, root, path)?;
        self.require_available(root)?;
        let snapshot = (self.ports.current_index)();
        let Some(payload) = self.ports.page_service.by_url_path(&snapshot, root, path) else {
            // Recheck the alias only when the read would otherwise return 404. Its target may be
            // in a root that has never published. An alias can outlive its target, so confirm the
            // binding before checking availability in the target's own root. Check unverified
            // absence only after that root passes the availability check.
            let rooted = RootedPath {
                root: root.clone(),
                path: path.clone(),
            };
            if let Some(target) = self.ports.alias_registry.find(&rooted)
                && self.ports.registry.by_name(&target.root).is_some()
                && self.ports.resolver.binds_live(&target.root, target.id)?
            {
                self.require_available(&target.root)?;
                self.ports
                    .absence
                    .require_verified_absence(&target.root, target.id, &snapshot)?;
            }
            return Ok(None);
        };
        // A cross-root alias can hit a vanished root's carried snapshot. Gate the actual page's
        // root after checking path eligibility, so neither carried bytes nor hidden paths leak.
        if !self.allows_page(&payload.page) {
            return Ok(None);
        }
        self.require_available(&payload.page.root)?;
        Ok(Some(payload))
    }

    /// Resolves a rooted file path to its canonical URL or permalink for the browse redirect.
    pub fn browse_target(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<Option<String>, ServiceError> {
        self.check_path_read(principal, root, path)?;
        self.require_available(root)?;
        let rooted = RootedPath {
            root: root.clone(),
            path: path.clone(),
        };
        let snapshot = (self.ports.current_index)();
        Ok(snapshot
            .by_path()
            .get(&rooted)
            .filter(|page| self.allows_page(page))
            .map(|page| page.url().unwrap_or_else(|| page.permalink())))
    }

    /// Resolves a bare permalink from one ranked durable claimant snapshot.
    pub fn permalink(
        &self,
        principal: &Principal,
        id: PageId,
    ) -> Result<PermalinkResolution, ServiceError> {
        self.ports.policy.check_read(principal, &id.value())?;
        let snapshot = (self.ports.current_index)();
        // A live claim alongside a foreign tombstone cannot safely redirect. With only retired
        // claims, the same durable read distinguishes unknown, gone, and multiple choices.
        let claims = self.ports.resolver.claimants(id)?;
        match claims.resolution() {
            IdResolution::One { root } => {
                self.require_available(&root)?;
                // A live binding missing from the snapshot can be in limbo, for example after an
                // empty mount. Check for unverified absence before answering Unknown.
                self.ports
                    .absence
                    .require_verified_absence(&root, id, &snapshot)?;
                Ok(snapshot
                    .page_at(&RootedPageId { root, id })
                    .map_or(PermalinkResolution::Unknown, |page| {
                        Self::permalink_for_page(page)
                    }))
            }
            IdResolution::Ambiguous {
                candidates,
                has_retired_candidate,
            } => Ok(PermalinkResolution::Ambiguous {
                candidates,
                has_retired_candidate,
            }),
            IdResolution::None => Ok(match claims.retired.as_slice() {
                [] => PermalinkResolution::Unknown,
                [retired] => PermalinkResolution::Retired(Retired {
                    last_known_path: retired.path.clone(),
                    live_elsewhere: Vec::new(),
                }),
                _ => PermalinkResolution::Ambiguous {
                    candidates: claims.retired_roots(),
                    has_retired_candidate: true,
                },
            }),
        }
    }

    /// Resolves a root-pinned permalink, including its retirement and ranked live alternates.
    pub fn permalink_at(
        &self,
        principal: &Principal,
        root: &RootName,
        id: PageId,
    ) -> Result<PermalinkResolution, ServiceError> {
        self.ports.policy.check_read(principal, &id.value())?;
        if self.ports.registry.by_name(root).is_none() {
            return Ok(PermalinkResolution::Unknown);
        }
        let snapshot = (self.ports.current_index)();
        // A published hit is coherent without a durable consult, just as for a pinned page read.
        let rooted = RootedPageId {
            root: root.clone(),
            id,
        };
        if let Some(page) = snapshot
            .page_at(&rooted)
            .filter(|page| self.allows_page(page))
        {
            self.require_available(root)?;
            return Ok(Self::permalink_for_page(page));
        }
        // Use the same absence classifier as pinned page reads so both apply the same rule.
        // A separate claimant read after classification can see a newly retired binding. Reusing
        // the earlier live read would miss that tombstone and turn its 410 into a 404.
        if self.ports.resolver.binds_live(root, id)? {
            self.require_available(root)?;
            self.ports
                .absence
                .require_verified_absence(root, id, &snapshot)?;
        }
        // Read the tombstone and the live alternates together after the absence gate so they agree.
        let claims = self.ports.resolver.claimants(id)?;
        let Some(last_known_path) = claims.retirement_at(root).cloned() else {
            return Ok(PermalinkResolution::Unknown);
        };
        Ok(PermalinkResolution::Retired(Retired {
            last_known_path,
            live_elsewhere: claims
                .live
                .into_iter()
                .filter(|live| live != root)
                .collect(),
        }))
    }

    fn permalink_for_page(page: &IndexedPage) -> PermalinkResolution {
        page.url().map_or(PermalinkResolution::LoserNoUrl, |url| {
            PermalinkResolution::Found { url }
        })
    }

    /// Finds the public root-content alias redirect, or lets the caller serve the shell on a miss.
    pub fn resolve_root_content_redirect(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<Option<String>, ServiceError> {
        // Pass only a denial through to the public shell so it is indistinguishable from a miss.
        // A failed policy lookup still reaches the edge's internal-error handler.
        match self.check_path_read(principal, root, path) {
            Err(ServiceError::Denied(_)) => return Ok(None),
            result => result?,
        }
        self.require_available(root)?;
        let snapshot = (self.ports.current_index)();
        let rooted = RootedPath {
            root: root.clone(),
            path: path.clone(),
        };
        let target = self.ports.alias_registry.find(&rooted);
        // A live canonical path takes precedence over an alias at the same address.
        if snapshot.by_url_path().contains_key(&rooted) {
            return Ok(None);
        }
        let Some(target) = target else {
            return Ok(None);
        };
        if let Some(page) = snapshot
            .page_at(&target)
            .filter(|page| self.allows_page(page))
        {
            // The redirect still fires for a carried cross-root target. Its destination reports
            // the target root's 503 on the follow-up request.
            return Ok(Some(page.url().unwrap_or_else(|| page.permalink())));
        }
        // A root unavailable since boot cannot offer a canonical URL. Its permalink still leads
        // to an honest 503, provided the alias is backed by a live binding. Stale aliases fall
        // through to the shell instead of redirecting to a 404.
        if self.ports.registry.by_name(&target.root).is_some()
            && self
                .ports
                .resolver
                .status_of(&target.root, &self.ports.availability.current())
                == RootStatus::Unavailable
            && self.ports.resolver.binds_live(&target.root, target.id)?
        {
            return Ok(Some(target.permalink()));
        }
        Ok(None)
    }

    fn check_path_read(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<(), ServiceError> {
        let resource = RootedResource {
            root: Some(root.clone()),
            resource: path.value(),
        };
        self.ports.policy.check_read(principal, &resource.audit())
    }

    /// Checks the serving status of a resolved root after the caller has passed the read gate.
    fn require_available(&self, root: &RootName) -> Result<(), ServiceError> {
        // Use the same immutable snapshot so status and cause agree across a concurrent update.
        let snapshot = self.ports.availability.current();
        let reason = match self.ports.resolver.status_of(root, &snapshot) {
            RootStatus::Available => return Ok(()),
            // A detached root was never probed, so the registry alone supplies its cause.
            RootStatus::Detached => UnavailableCause::Detached,
            RootStatus::Unavailable => {
                snapshot
                    .unavailable()
                    .get(root)
                    .ok_or_else(|| {
                        ServiceError::Internal(
                            format!("unavailable root '{}' has no recorded cause", root.value())
                                .into(),
                        )
                    })?
                    .cause
            }
        };
        Err(RootUnavailable {
            root: root.clone(),
            reason,
        }
        .into())
    }

    #[must_use]
    fn allows_page(&self, page: &IndexedPage) -> bool {
        self.allows_file(&page.root, &page.path)
    }

    /// Applies the root's file visibility policy before serving indexed content.
    #[must_use]
    fn allows_file(&self, root: &RootName, path: &TreePath) -> bool {
        allows_root_file(&self.ports.policies, root, path)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use arc_swap::ArcSwap;
    use plainbase_domain::kt::SystemClock;
    use plainbase_domain::model::{BrokenReason, LinkOutcome, PageLink};
    use plainbase_domain::page::{Frontmatter, PageIndexView, RootSection};
    use plainbase_domain::principal::Human;
    use plainbase_domain::render::MarkdownRenderer;
    use plainbase_domain::repository::{
        AuditRepository, IdMapRepository, NoRetirements, NoTopology, StoreError,
    };
    use plainbase_domain::root::{
        BindingLatch, HistoryMode, ObservationEpoch, Root, RootBackend, RootConvergence, RootLimbo,
    };
    use plainbase_domain::service::{
        CitationFactory, FrontmatterPatcher, IndexBuilder, IndexBuilderPorts, PageIdentityService,
        UuidV7IdProvider,
    };
    use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
    use plainbase_store::sqldelight::{
        AppDb, PageIdColumnAdapter, SQL_SOURCES, SqlDelightApiTokenRepository,
        SqlDelightAuditRepository, SqlDelightIdMapRepository, SqlDelightPageCheckpointRepository,
        SqlDelightRoleRepository, SqlDelightUrlAliasRepository, query,
    };
    use rusqlite::{Connection, named_params};

    use super::*;

    const ANON: Principal = Principal::Anonymous;

    struct Fixture {
        facade: GuardedReadFacade,
        db: Arc<AppDb>,
        pages: Arc<ArcSwap<PageIndex>>,
        docs: RootName,
        archive: RootName,
        id: PageId,
    }

    impl Fixture {
        fn new(enforced: bool) -> Self {
            let db = Arc::new(AppDb::new(
                || {
                    let connection = Connection::open_in_memory()?;
                    // Use only the tables exercised by the facade and remove the SQLDelight type annotations.
                    for (source, first_query) in
                        [("IdMap", "selectBinding:"), ("AuditLog", "insert:")]
                    {
                        let source = SQL_SOURCES
                            .iter()
                            .find(|(name, _)| *name == source)
                            .unwrap()
                            .1;
                        let ddl = source.split_once(first_query).unwrap().0;
                        let ddl = &ddl[ddl.find("CREATE TABLE").unwrap()..];
                        connection.execute_batch(
                            &ddl.replace(" AS RootName", "")
                                .replace(" AS TreePath", "")
                                .replace(" AS PageId", "")
                                .replace(" AS Boolean", ""),
                        )?;
                    }
                    Ok(connection)
                },
                Duration::from_millis(3000),
            ));
            let docs = RootName::PRIMARY;
            let archive = RootName::require("zeta").unwrap();
            let registry = Arc::new(
                RootRegistry::of(vec![root(archive.clone()), root(docs.clone())]).unwrap(),
            );
            let policies = IndexMap::from([
                (docs.clone(), ContentPathPolicy::all()),
                (archive.clone(), Arc::new(ContentPathPolicy::legacy())),
            ]);
            let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
            let id_map: Arc<dyn IdMapRepository> =
                Arc::new(SqlDelightIdMapRepository::new(Arc::clone(&db)));
            let alias_registry = Arc::new(
                UrlAliasRegistry::new(Arc::new(SqlDelightUrlAliasRepository::new(Arc::clone(&db))))
                    .unwrap(),
            );
            let policy = Arc::new(PolicyService::new(
                Arc::new(SqlDelightRoleRepository::new(Arc::clone(&db))),
                Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(&db))),
                Arc::new(SqlDelightAuditRepository::new(Arc::clone(&db))),
                Arc::new(UuidV7IdProvider),
                Arc::new(SystemClock),
                enforced,
                |_| true,
            ));
            let index_builder = Arc::new(
                IndexBuilder::new(
                    vec![],
                    &|_| 0,
                    IndexBuilderPorts {
                        frontmatter_parser: Arc::new(FrontmatterReader),
                        renderer_factory: Arc::new(renderer),
                        identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                        patcher: Arc::new(FrontmatterPatcher::default()),
                        id_map: Arc::clone(&id_map),
                        alias_registry: Arc::clone(&alias_registry),
                        checkpoint: Arc::new(SqlDelightPageCheckpointRepository::new(Arc::clone(
                            &db,
                        ))),
                        citations: CitationFactory,
                        registered_roots: policies.keys().cloned().collect(),
                        listeners: vec![],
                        page_listeners: vec![],
                        search_indexer: None,
                        availability: Arc::clone(&availability),
                        retirements: Arc::new(NoRetirements),
                        limbo: Arc::new(RootLimbo::default()),
                        epochs: Arc::new(ObservationEpoch::new(
                            Arc::new(NoRetirements),
                            Arc::new(RootConvergence::default()),
                        )),
                        bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
                        policies: policies.clone(),
                    },
                )
                .unwrap(),
            );
            let pages = Arc::new(ArcSwap::from(index_builder.current()));
            let current_index = {
                let pages = Arc::clone(&pages);
                Box::new(move || pages.load_full())
            };
            let facade = GuardedReadFacade::new(GuardedReadFacadePorts {
                policy,
                page_service: Arc::new(PageService::new(
                    index_builder,
                    Arc::clone(&alias_registry),
                    CitationFactory,
                )),
                current_index,
                alias_registry,
                link_checker: LinkChecker,
                registry: Arc::clone(&registry),
                availability,
                resolver: Arc::new(PageRootResolver::new(
                    Arc::clone(&id_map),
                    registry,
                    policies.clone(),
                )),
                absence: Arc::new(AbsenceClassifier::new(id_map, policies.clone())),
                policies,
            });
            let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap();
            Self {
                facade,
                db,
                pages,
                docs,
                archive,
                id,
            }
        }

        fn seed_claim(&self, root: &RootName, file: &str, retired: bool) {
            let id = PageIdColumnAdapter::encode(self.id);
            self.db
                .autocommit::<_, StoreError>(|connection| {
                    let label = if retired { "retire" } else { "upsertBinding" };
                    let mut statement = connection.prepare_cached(query("IdMap", label)?).unwrap();
                    if retired {
                        statement
                            .execute(named_params! { ":root": root.value(), ":path": file,
                            ":id": id, ":materialized": true, ":retiredAt": 1 })
                            .unwrap();
                    } else {
                        statement
                            .execute(named_params! { ":root": root.value(), ":path": file,
                            ":id": id, ":materialized": true })
                            .unwrap();
                    }
                    Ok(())
                })
                .unwrap();
        }

        fn down(&self, root: &RootName, cause: UnavailableCause) {
            self.facade.ports.availability.mark_unavailable(root, cause);
        }

        fn alias(&self, from: &TreePath) -> RootedPageId {
            let target = RootedPageId {
                root: self.archive.clone(),
                id: self.id,
            };
            let from = RootedPath {
                root: self.docs.clone(),
                path: from.clone(),
            };
            self.facade
                .ports
                .alias_registry
                .register(&from, &target)
                .unwrap();
            target
        }
    }

    fn renderer(index: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
        Box::new(PulldownRenderer::new(index))
    }

    fn root(name: RootName) -> Root {
        Root::new(
            name,
            RootBackend::Local {
                path: "/unused".into(),
            },
            true,
            HistoryMode::Off,
        )
    }

    fn path(value: &str) -> TreePath {
        TreePath::require(value).unwrap()
    }

    fn page(root: &RootName, id: PageId, file: &str, url_path: Option<&str>) -> IndexedPage {
        let markdown = format!("# {root}\n");
        IndexedPage {
            root: root.clone(),
            id,
            path: path(file),
            slug: "page".into(),
            url_path: url_path.map(path),
            title: root.value().into(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            content_hash: CitationFactory.content_hash(markdown.as_bytes()),
            markdown,
            commit: None,
            html: format!("<h1>{root}</h1>"),
            headings: vec![],
            links: vec![],
            sections: vec![],
        }
    }

    fn snapshot(pages: Vec<IndexedPage>) -> Arc<PageIndex> {
        // Every synthetic page belongs to a distinct root.
        Arc::new(
            PageIndex::new(
                pages
                    .into_iter()
                    .map(|page| RootSection {
                        root: page.root.clone(),
                        pages: vec![Arc::new(page)],
                        folders: vec![],
                        assets: Default::default(),
                    })
                    .collect(),
            )
            .unwrap(),
        )
    }

    fn assert_unavailable(error: ServiceError, root: &RootName, reason: UnavailableCause) {
        assert!(matches!(error, ServiceError::RootUnavailable(unavailable)
            if unavailable.root == *root && unavailable.reason == reason));
    }

    #[test]
    fn ambiguous_bare_page_id_does_not_select_the_first_root() {
        let f = Fixture::new(false);
        f.seed_claim(&f.docs, "guide.md", false);
        f.seed_claim(&f.archive, "guide.md", false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        let error = f.facade.page_by_id(&ANON, f.id, None).unwrap_err();
        assert!(matches!(error, ServiceError::AmbiguousPageId(ambiguous)
            if ambiguous.id == f.id && ambiguous.candidates == [f.archive.clone(), f.docs.clone()]
            && !ambiguous.has_retired_candidate));
        assert_eq!(
            f.facade.permalink(&ANON, f.id).unwrap(),
            PermalinkResolution::Ambiguous {
                candidates: vec![f.archive, f.docs],
                has_retired_candidate: false,
            }
        );
    }

    #[test]
    fn denied_reads_do_not_consult_topology_and_keep_the_requested_resource() {
        let mut f = Fixture::new(true);
        f.facade.ports.current_index = Box::new(|| panic!("denied read loaded the index"));
        f.down(&f.docs, UnavailableCause::Vanished);
        let path = path("guide");
        for result in [
            f.facade.page_by_id(&ANON, f.id, None).map(|_| ()),
            f.facade.page_html(&ANON, f.id, Some(&f.docs)).map(|_| ()),
            f.facade
                .page_metadata(&ANON, f.id, Some(&f.docs))
                .map(|_| ()),
            f.facade
                .validate_links(&ANON, f.id, Some(&f.docs))
                .map(|_| ()),
            f.facade.permalink(&ANON, f.id).map(|_| ()),
            f.facade.permalink_at(&ANON, &f.docs, f.id).map(|_| ()),
        ] {
            assert!(
                matches!(result, Err(ServiceError::Denied(denied)) if denied.resource == f.id.value())
            );
        }
        let resource = format!("{}:guide", f.docs);
        for result in [
            f.facade.page_by_url_path(&ANON, &f.docs, &path).map(|_| ()),
            f.facade.browse_target(&ANON, &f.docs, &path).map(|_| ()),
        ] {
            assert!(
                matches!(result, Err(ServiceError::Denied(denied)) if denied.resource == resource)
            );
        }
        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &path)
                .unwrap(),
            None
        );
        assert!(
            SqlDelightAuditRepository::new(f.db)
                .recent(1)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn redirect_hides_only_denial_and_propagates_policy_lookup_failure() {
        let f = Fixture::new(true);
        let human = Principal::Human(Human {
            issuer: "proxy".into(),
            external_id: "reader".into(),
        });
        // This database has no role table, so the lookup fails before the down-root gate can run.
        f.down(&f.docs, UnavailableCause::Vanished);
        let result = f
            .facade
            .resolve_root_content_redirect(&human, &f.docs, &path("guide"));
        assert!(matches!(result, Err(ServiceError::Internal(_))));
    }

    #[test]
    fn a_pinned_hit_uses_one_snapshot_and_needs_no_durable_lookup() {
        let mut f = Fixture::new(false);
        let page = page(&f.docs, f.id, "guide.md", Some("guide"));
        let first = snapshot(vec![page.clone()]);
        let reads = Arc::new(AtomicUsize::new(0));
        f.facade.ports.current_index = Box::new({
            let reads = Arc::clone(&reads);
            move || {
                if reads.fetch_add(1, Ordering::Relaxed) == 0 {
                    Arc::clone(&first)
                } else {
                    PageIndex::empty()
                }
            }
        });
        f.db.autocommit::<_, StoreError>(|c| {
            c.execute_batch("DROP TABLE id_map").unwrap();
            Ok(())
        })
        .unwrap();
        let result = f
            .facade
            .page_by_id(&ANON, f.id, Some(&f.docs))
            .unwrap()
            .unwrap();
        assert_eq!(result.page.as_ref(), &page);
        assert_eq!(reads.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn page_and_permalink_distinguish_detached_pins_root_loss_and_limbo() {
        let f = Fixture::new(false);
        let detached = RootName::require("detached").unwrap();
        f.seed_claim(&f.docs, "guide.md", false);
        f.seed_claim(&detached, "guide.md", false);
        assert_eq!(
            f.facade.page_by_id(&ANON, f.id, Some(&detached)).unwrap(),
            None
        );
        assert_eq!(
            f.facade.permalink_at(&ANON, &detached, f.id).unwrap(),
            PermalinkResolution::Unknown
        );
        for root in [None, Some(&f.docs)] {
            assert!(matches!(
                f.facade.page_by_id(&ANON, f.id, root),
                Err(ServiceError::AbsenceUnverified(e)) if e.root == f.docs && e.subject == f.id.value()
            ));
        }
        assert!(matches!(
            f.facade.permalink_at(&ANON, &f.docs, f.id),
            Err(ServiceError::AbsenceUnverified(e)) if e.root == f.docs && e.subject == f.id.value()
        ));
        f.down(&f.docs, UnavailableCause::MissingAtBoot);
        for root in [None, Some(&f.docs)] {
            assert_unavailable(
                f.facade.page_by_id(&ANON, f.id, root).unwrap_err(),
                &f.docs,
                UnavailableCause::MissingAtBoot,
            );
        }
        assert_unavailable(
            f.facade.permalink(&ANON, f.id).unwrap_err(),
            &f.docs,
            UnavailableCause::MissingAtBoot,
        );
        assert_unavailable(
            f.facade
                .browse_target(&ANON, &detached, &path("guide.md"))
                .unwrap_err(),
            &detached,
            UnavailableCause::Detached,
        );
    }

    #[test]
    fn an_alias_miss_checks_durable_target_ownership_before_disclosing_target_status() {
        let f = Fixture::new(false);
        let old = path("old");
        let target = f.alias(&old);
        f.seed_claim(&f.archive, "guide.md", false);
        assert!(matches!(
            f.facade.page_by_url_path(&ANON, &f.docs, &old),
            Err(ServiceError::AbsenceUnverified(e)) if e.root == f.archive && e.subject == f.id.value()
        ));
        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap(),
            None
        );
        f.down(&f.archive, UnavailableCause::MissingAtBoot);
        assert_unavailable(
            f.facade.page_by_url_path(&ANON, &f.docs, &old).unwrap_err(),
            &f.archive,
            UnavailableCause::MissingAtBoot,
        );
        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap(),
            Some(target.permalink())
        );
        f.db.autocommit::<_, StoreError>(|c| {
            c.execute_batch("DELETE FROM id_map").unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            f.facade.page_by_url_path(&ANON, &f.docs, &old).unwrap(),
            None
        );
        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap(),
            None
        );
    }

    #[test]
    fn alias_reads_gate_the_served_root_but_redirects_can_point_to_its_carried_page() {
        let f = Fixture::new(false);
        let old = path("old");
        f.alias(&old);
        let target = page(&f.archive, f.id, "guide.md", Some("guide"));
        f.pages.store(snapshot(vec![target.clone()]));
        assert_eq!(
            f.facade
                .page_by_url_path(&ANON, &f.docs, &old)
                .unwrap()
                .unwrap()
                .page
                .as_ref(),
            &target
        );
        f.down(&f.archive, UnavailableCause::Vanished);
        assert_unavailable(
            f.facade.page_by_url_path(&ANON, &f.docs, &old).unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap(),
            target.url()
        );

        let canonical = page(&f.docs, f.id, "old.md", Some("old"));
        f.pages.store(snapshot(vec![canonical.clone(), target]));
        assert_eq!(
            f.facade
                .page_by_url_path(&ANON, &f.docs, &old)
                .unwrap()
                .unwrap()
                .page
                .as_ref(),
            &canonical
        );
        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap(),
            None
        );
    }

    #[test]
    fn an_ineligible_alias_hit_does_not_disclose_target_availability() {
        let f = Fixture::new(false);
        let old = path("old");
        f.alias(&old);
        f.seed_claim(&f.archive, ".private/guide.md", false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            ".private/guide.md",
            Some("guide"),
        )]));
        f.down(&f.archive, UnavailableCause::Vanished);
        assert_eq!(
            f.facade.page_by_url_path(&ANON, &f.docs, &old).unwrap(),
            None
        );
        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap(),
            None
        );
    }

    #[test]
    fn permalink_keeps_ranked_tombstones_and_pinned_live_alternates() {
        let f = Fixture::new(false);
        let archived = RootedPath {
            root: f.archive.clone(),
            path: path("gone.md"),
        };
        assert_eq!(
            f.facade.permalink(&ANON, f.id).unwrap(),
            PermalinkResolution::Unknown
        );
        f.seed_claim(&f.archive, "gone.md", true);
        f.down(&f.archive, UnavailableCause::Vanished);
        assert_eq!(f.facade.page_by_id(&ANON, f.id, None).unwrap(), None);
        assert_eq!(
            f.facade.permalink(&ANON, f.id).unwrap(),
            PermalinkResolution::Retired(Retired {
                last_known_path: archived.clone(),
                live_elsewhere: vec![],
            })
        );
        f.seed_claim(&f.docs, "gone.md", true);
        let ambiguous = PermalinkResolution::Ambiguous {
            candidates: vec![f.archive.clone(), f.docs.clone()],
            has_retired_candidate: true,
        };
        assert_eq!(f.facade.permalink(&ANON, f.id).unwrap(), ambiguous);
        f.db.autocommit::<_, StoreError>(|c| {
            c.execute(
                "DELETE FROM retired_binding WHERE root = ?1",
                [f.docs.value()],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        f.seed_claim(&f.docs, "guide.md", false);
        assert_eq!(f.facade.permalink(&ANON, f.id).unwrap(), ambiguous);
        assert!(
            matches!(f.facade.page_by_id(&ANON, f.id, None), Err(ServiceError::AmbiguousPageId(ambiguous))
            if ambiguous.has_retired_candidate)
        );
        assert_eq!(
            f.facade.permalink_at(&ANON, &f.archive, f.id).unwrap(),
            PermalinkResolution::Retired(Retired {
                last_known_path: archived,
                live_elsewhere: vec![f.docs],
            })
        );
    }

    #[test]
    fn browse_and_pinned_permalink_use_the_permalink_for_a_collision_loser() {
        let f = Fixture::new(false);
        let loser = page(&f.docs, f.id, "guide.md", None);
        f.pages.store(snapshot(vec![loser.clone()]));
        assert_eq!(
            f.facade.browse_target(&ANON, &f.docs, &loser.path).unwrap(),
            Some(loser.permalink())
        );
        assert_eq!(
            f.facade.permalink_at(&ANON, &f.docs, f.id).unwrap(),
            PermalinkResolution::LoserNoUrl
        );
        assert_eq!(
            f.facade
                .page_html(&ANON, f.id, Some(&f.docs))
                .unwrap()
                .unwrap()
                .page
                .html,
            loser.html
        );
        assert_eq!(
            f.facade.page_metadata(&ANON, f.id, Some(&f.docs)).unwrap(),
            Some(loser)
        );
    }

    #[test]
    fn link_validation_filters_by_root_as_well_as_relative_path() {
        let f = Fixture::new(false);
        let broken_page = |root: &RootName| {
            let mut page = page(root, f.id, "guide.md", Some("guide"));
            page.links.push(PageLink {
                target: format!("missing-{root}.md"),
                text: "broken".into(),
                outcome: LinkOutcome::Broken {
                    reason: BrokenReason::Missing,
                },
            });
            page
        };
        f.pages.store(snapshot(vec![
            broken_page(&f.archive),
            broken_page(&f.docs),
        ]));
        let report = f
            .facade
            .validate_links(&ANON, f.id, Some(&f.docs))
            .unwrap()
            .unwrap();
        assert_eq!(report.broken.len(), 1);
        assert_eq!(report.broken[0].page.root, f.docs);
        assert_eq!(report.broken[0].target, format!("missing-{}.md", f.docs));
    }

    #[test]
    fn pinned_id_reads_reject_a_carried_page_from_an_unavailable_root() {
        let f = Fixture::new(false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        f.down(&f.archive, UnavailableCause::Vanished);
        let pin = Some(&f.archive);
        for result in [
            f.facade.page_by_id(&ANON, f.id, pin).map(|_| ()),
            f.facade.page_html(&ANON, f.id, pin).map(|_| ()),
            f.facade.validate_links(&ANON, f.id, pin).map(|_| ()),
            f.facade.page_metadata(&ANON, f.id, pin).map(|_| ()),
        ] {
            assert_unavailable(result.unwrap_err(), &f.archive, UnavailableCause::Vanished);
        }
    }

    #[test]
    fn url_path_reads_reject_an_unavailable_route_root_for_misses_and_alias_hits() {
        let f = Fixture::new(false);
        f.alias(&path("old"));
        f.seed_claim(&f.archive, "guide.md", false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        f.down(&f.docs, UnavailableCause::Vanished);

        let results = ["missing", "old"].map(|route| {
            f.facade
                .page_by_url_path(&ANON, &f.docs, &path(route))
                .map(|payload| payload.map(|payload| payload.page.root.clone()))
        });
        assert!(
            results.iter().all(
                |result| matches!(result, Err(ServiceError::RootUnavailable(error))
                if error.root == f.docs && error.reason == UnavailableCause::Vanished)
            ),
            "expected route root unavailable for missing path and alias, got {results:?}"
        );
    }

    #[test]
    fn bare_permalink_reports_unverified_absence_for_a_live_claim_without_a_page() {
        let f = Fixture::new(false);
        f.seed_claim(&f.archive, "guide.md", false);

        let result = f.facade.permalink(&ANON, f.id);
        assert!(
            matches!(&result, Err(ServiceError::AbsenceUnverified(error))
                if error.root == f.archive && error.subject == f.id.value()),
            "expected unverified absence for the live claim, got {result:?}"
        );
    }

    #[test]
    fn pinned_permalink_rejects_a_carried_page_from_an_unavailable_root() {
        let f = Fixture::new(false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        f.down(&f.archive, UnavailableCause::Vanished);

        assert_unavailable(
            f.facade.permalink_at(&ANON, &f.archive, f.id).unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
    }

    #[test]
    fn pinned_permalink_reports_root_loss_before_unverified_absence() {
        let f = Fixture::new(false);
        f.seed_claim(&f.archive, "guide.md", false);
        f.down(&f.archive, UnavailableCause::MissingAtBoot);

        let result = f.facade.permalink_at(&ANON, &f.archive, f.id);
        assert!(
            matches!(&result, Err(ServiceError::RootUnavailable(error))
                if error.root == f.archive && error.reason == UnavailableCause::MissingAtBoot),
            "expected root unavailability for the unpublished live claim, got {result:?}"
        );
    }

    #[test]
    fn root_content_redirect_rejects_an_alias_from_an_unavailable_route_root() {
        let f = Fixture::new(false);
        let old = path("old");
        f.alias(&old);
        f.seed_claim(&f.archive, "guide.md", false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        f.down(&f.docs, UnavailableCause::Vanished);

        assert_unavailable(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap_err(),
            &f.docs,
            UnavailableCause::Vanished,
        );
    }

    #[test]
    fn bare_id_and_permalink_reject_a_carried_page_from_an_unavailable_root() {
        let f = Fixture::new(false);
        f.seed_claim(&f.archive, "guide.md", false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        f.down(&f.archive, UnavailableCause::Vanished);

        assert_unavailable(
            f.facade.page_by_id(&ANON, f.id, None).unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
        assert_unavailable(
            f.facade.permalink(&ANON, f.id).unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
    }

    #[test]
    fn pinned_page_read_misses_when_only_another_root_binds_the_id() {
        let f = Fixture::new(false);
        f.seed_claim(&f.archive, "guide.md", false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));

        let read = || f.facade.page_by_id(&ANON, f.id, Some(&f.docs));
        assert_eq!(read().unwrap(), None);

        f.down(&f.docs, UnavailableCause::Vanished);
        assert_eq!(read().unwrap(), None);
    }

    #[test]
    fn pinned_page_read_hides_an_ineligible_snapshot_page() {
        let f = Fixture::new(false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            ".private/guide.md",
            Some("guide"),
        )]));

        assert_eq!(
            f.facade.page_by_id(&ANON, f.id, Some(&f.archive)).unwrap(),
            None
        );
    }

    #[test]
    fn pinned_permalink_hides_an_ineligible_snapshot_page() {
        let f = Fixture::new(false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            ".private/guide.md",
            Some("guide"),
        )]));

        assert_eq!(
            f.facade.permalink_at(&ANON, &f.archive, f.id).unwrap(),
            PermalinkResolution::Unknown
        );
    }

    #[test]
    fn browse_target_hides_an_ineligible_snapshot_page() {
        let f = Fixture::new(false);
        let hidden = page(&f.archive, f.id, ".private/guide.md", Some("guide"));
        let path = hidden.path.clone();
        f.pages.store(snapshot(vec![hidden]));

        assert_eq!(
            f.facade.browse_target(&ANON, &f.archive, &path).unwrap(),
            None
        );
    }

    #[test]
    fn pinned_permalink_ignores_another_roots_tombstone() {
        let f = Fixture::new(false);
        f.seed_claim(&f.archive, "gone.md", true);

        assert_eq!(
            f.facade.permalink_at(&ANON, &f.docs, f.id).unwrap(),
            PermalinkResolution::Unknown
        );
    }

    #[test]
    fn anonymous_reads_are_denied_before_registry_index_or_durable_lookups() {
        let mut f = Fixture::new(true);
        let detached = RootName::require("detached").unwrap();
        let pin = Some(&detached);
        let route = path("guide");
        f.facade.ports.current_index = Box::new(|| panic!("denied read loaded the index"));
        f.db.autocommit::<_, StoreError>(|connection| {
            connection.execute_batch("DROP TABLE id_map").unwrap();
            Ok(())
        })
        .unwrap();

        let (reads, docs, id) = (&f.facade, &f.docs, f.id);
        let results = [
            ("page_by_id", reads.page_by_id(&ANON, id, pin).map(drop)),
            ("page_html", reads.page_html(&ANON, id, pin).map(drop)),
            (
                "validate_links",
                reads.validate_links(&ANON, id, pin).map(drop),
            ),
            (
                "page_metadata",
                reads.page_metadata(&ANON, id, pin).map(drop),
            ),
            ("permalink", reads.permalink(&ANON, id).map(drop)),
            (
                "permalink_at detached",
                reads.permalink_at(&ANON, &detached, id).map(drop),
            ),
            (
                "permalink_at registered",
                reads.permalink_at(&ANON, docs, id).map(drop),
            ),
            (
                "page_by_url_path",
                reads.page_by_url_path(&ANON, docs, &route).map(drop),
            ),
            (
                "browse_target",
                reads.browse_target(&ANON, docs, &route).map(drop),
            ),
        ];
        assert!(
            results
                .iter()
                .all(|(_, result)| matches!(result, Err(ServiceError::Denied(_)))),
            "expected denial before topology lookup, got {results:?}"
        );
        assert_eq!(
            reads
                .resolve_root_content_redirect(&ANON, docs, &route)
                .unwrap(),
            None
        );
    }

    #[test]
    fn page_browse_and_permalink_reads_propagate_role_lookup_failure() {
        let f = Fixture::new(true);
        let human = Principal::Human(Human {
            issuer: "proxy".into(),
            external_id: "reader".into(),
        });
        let indexed = page(&f.docs, f.id, "guide.md", Some("guide"));
        let file = indexed.path.clone();
        f.seed_claim(&f.docs, "guide.md", false);
        f.pages.store(snapshot(vec![indexed]));
        let pin = Some(&f.docs);
        let route = path("guide");

        let (reads, docs, id) = (&f.facade, &f.docs, f.id);
        let results = [
            ("page_by_id", reads.page_by_id(&human, id, pin).map(drop)),
            ("page_html", reads.page_html(&human, id, pin).map(drop)),
            (
                "validate_links",
                reads.validate_links(&human, id, pin).map(drop),
            ),
            (
                "page_metadata",
                reads.page_metadata(&human, id, pin).map(drop),
            ),
            ("permalink", reads.permalink(&human, id).map(drop)),
            (
                "permalink_at",
                reads.permalink_at(&human, docs, id).map(drop),
            ),
            (
                "page_by_url_path",
                reads.page_by_url_path(&human, docs, &route).map(drop),
            ),
            (
                "browse_target",
                reads.browse_target(&human, docs, &file).map(drop),
            ),
        ];
        assert!(
            results
                .iter()
                .all(|(_, result)| matches!(result, Err(ServiceError::Internal(_)))),
            "expected failed role lookup for every read, got {results:?}"
        );
    }

    #[test]
    fn enforced_reads_serve_the_authorized_human() {
        let f = Fixture::new(true);
        let reader = Human {
            issuer: "proxy".into(),
            external_id: "reader".into(),
        };
        let role_schema = SQL_SOURCES
            .iter()
            .find(|(name, _)| *name == "SubjectRole")
            .unwrap()
            .1;
        f.db.autocommit::<_, StoreError>(|connection| {
            connection
                .execute_batch(role_schema.split_once("selectByIdentity:").unwrap().0)
                .unwrap();
            connection
                .execute(
                    query("SubjectRole", "upsert")?,
                    named_params! {
                        ":issuer": &reader.issuer, ":externalId": &reader.external_id,
                        ":role": "VIEWER", ":createdAt": 0,
                    },
                )
                .unwrap();
            Ok(())
        })
        .unwrap();
        let human = Principal::Human(reader);
        let old = path("old");
        f.alias(&old);
        f.seed_claim(&f.archive, "guide.md", false);
        let indexed = page(&f.archive, f.id, "guide.md", Some("guide"));
        let url = indexed.url().unwrap();
        let file = indexed.path.clone();
        f.pages.store(snapshot(vec![indexed]));
        let (reads, archive, id) = (&f.facade, &f.archive, f.id);
        let pin = Some(archive);

        assert!(reads.page_by_id(&human, id, pin).unwrap().is_some());
        assert!(reads.page_html(&human, id, pin).unwrap().is_some());
        assert!(reads.validate_links(&human, id, pin).unwrap().is_some());
        assert!(reads.page_metadata(&human, id, pin).unwrap().is_some());
        assert_eq!(
            reads.permalink(&human, id).unwrap(),
            PermalinkResolution::Found { url: url.clone() }
        );
        assert_eq!(
            reads.permalink_at(&human, archive, id).unwrap(),
            PermalinkResolution::Found { url: url.clone() }
        );
        assert!(
            reads
                .page_by_url_path(&human, archive, &path("guide"))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            reads.browse_target(&human, archive, &file).unwrap(),
            Some(url.clone())
        );
        assert_eq!(
            reads
                .resolve_root_content_redirect(&human, &f.docs, &old)
                .unwrap(),
            Some(url)
        );
    }

    #[test]
    fn detached_bindings_remain_unresolved_for_pins_and_alias_misses() {
        let mut f = Fixture::new(false);
        let detached = RootName::require("detached").unwrap();
        let old = path("old");
        f.seed_claim(&detached, "guide.md", false);
        let mut policies = f.facade.ports.policies.clone();
        policies.insert(detached.clone(), ContentPathPolicy::all());
        f.facade.ports.resolver = Arc::new(PageRootResolver::new(
            Arc::new(SqlDelightIdMapRepository::new(Arc::clone(&f.db))),
            Arc::clone(&f.facade.ports.registry),
            policies,
        ));
        assert!(f.facade.ports.resolver.binds_live(&detached, f.id).unwrap());
        f.facade
            .ports
            .alias_registry
            .register(
                &RootedPath {
                    root: f.docs.clone(),
                    path: old.clone(),
                },
                &RootedPageId {
                    root: detached.clone(),
                    id: f.id,
                },
            )
            .unwrap();

        let (reads, id) = (&f.facade, f.id);
        let pin = Some(&detached);
        let results = [
            (
                "page_by_id",
                reads.page_by_id(&ANON, id, pin).map(|page| page.is_none()),
            ),
            (
                "page_html",
                reads.page_html(&ANON, id, pin).map(|page| page.is_none()),
            ),
            (
                "validate_links",
                reads
                    .validate_links(&ANON, id, pin)
                    .map(|report| report.is_none()),
            ),
            (
                "page_metadata",
                reads
                    .page_metadata(&ANON, id, pin)
                    .map(|page| page.is_none()),
            ),
        ];
        assert!(
            results.iter().all(|(_, result)| matches!(result, Ok(true))),
            "expected detached pin to miss, got {results:?}"
        );
        assert_eq!(
            reads.permalink_at(&ANON, &detached, id).unwrap(),
            PermalinkResolution::Unknown
        );
        assert_eq!(reads.page_by_url_path(&ANON, &f.docs, &old).unwrap(), None);
    }

    #[test]
    fn bare_id_serves_the_only_live_claimants_page() {
        let f = Fixture::new(false);
        let indexed = page(&f.archive, f.id, "guide.md", Some("guide"));
        f.seed_claim(&f.archive, "guide.md", false);
        f.pages.store(snapshot(vec![indexed.clone()]));

        let result = f.facade.page_by_id(&ANON, f.id, None).unwrap();
        assert_eq!(
            result.as_ref().map(|payload| payload.page.as_ref()),
            Some(&indexed)
        );
    }

    #[test]
    fn bare_permalink_finds_a_collision_loser_with_one_live_claim() {
        let f = Fixture::new(false);
        f.seed_claim(&f.archive, "guide.md", false);
        f.pages
            .store(snapshot(vec![page(&f.archive, f.id, "guide.md", None)]));

        assert_eq!(
            f.facade.permalink(&ANON, f.id).unwrap(),
            PermalinkResolution::LoserNoUrl
        );
    }

    #[test]
    fn bare_and_pinned_permalinks_resolve_the_canonical_url() {
        let f = Fixture::new(false);
        f.seed_claim(&f.archive, "guides/Start Here.md", false);
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guides/Start Here.md",
            Some("guides/start here"),
        )]));

        let expected = PermalinkResolution::Found {
            url: "/zeta/guides/start%20here".into(),
        };
        assert_eq!(f.facade.permalink(&ANON, f.id).unwrap(), expected);
        assert_eq!(
            f.facade.permalink_at(&ANON, &f.archive, f.id).unwrap(),
            expected
        );
    }

    #[test]
    fn browse_target_prefers_the_canonical_url_when_present() {
        let f = Fixture::new(false);
        f.pages.store(snapshot(vec![page(
            &f.docs,
            f.id,
            "guide.md",
            Some("getting-started"),
        )]));

        assert_eq!(
            f.facade
                .browse_target(&ANON, &f.docs, &path("guide.md"))
                .unwrap()
                .as_deref(),
            Some("/docs/getting-started")
        );
    }

    #[test]
    fn root_content_alias_redirects_to_a_collision_losers_permalink() {
        let f = Fixture::new(false);
        let old = path("old");
        let target = f.alias(&old);
        f.pages
            .store(snapshot(vec![page(&f.archive, f.id, "guide.md", None)]));

        assert_eq!(
            f.facade
                .resolve_root_content_redirect(&ANON, &f.docs, &old)
                .unwrap(),
            Some(target.permalink())
        );
    }

    #[test]
    fn link_validation_keeps_only_the_selected_path_in_document_order() {
        let f = Fixture::new(false);
        let broken = |target: &str| PageLink {
            target: target.into(),
            text: "broken".into(),
            outcome: LinkOutcome::Broken {
                reason: BrokenReason::Missing,
            },
        };
        let mut selected = page(&f.docs, f.id, "guide.md", Some("guide"));
        selected.links = vec![broken("z-missing.md"), broken("a-missing.md")];
        let other_id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b").unwrap();
        let mut other = page(&f.docs, other_id, "other.md", Some("other"));
        other.links = vec![broken("other-missing.md")];
        f.pages.store(Arc::new(
            PageIndex::new(vec![RootSection {
                root: f.docs.clone(),
                pages: vec![Arc::new(selected), Arc::new(other)],
                folders: vec![],
                assets: Default::default(),
            }])
            .unwrap(),
        ));

        let report = f
            .facade
            .validate_links(&ANON, f.id, Some(&f.docs))
            .unwrap()
            .unwrap();
        let targets: Vec<_> = report
            .broken
            .iter()
            .map(|link| link.target.as_str())
            .collect();
        assert_eq!(targets, ["z-missing.md", "a-missing.md"]);
    }

    #[test]
    fn each_read_uses_one_published_index_snapshot() {
        let mut f = Fixture::new(false);
        let first = snapshot(vec![page(&f.archive, f.id, "guide.md", Some("guide"))]);
        let reads = Arc::new(AtomicUsize::new(0));
        f.facade.ports.current_index = Box::new({
            let reads = Arc::clone(&reads);
            move || {
                if reads.fetch_add(1, Ordering::Relaxed) == 0 {
                    Arc::clone(&first)
                } else {
                    PageIndex::empty()
                }
            }
        });
        f.seed_claim(&f.archive, "guide.md", false);
        f.alias(&path("old"));

        type Read = fn(&Fixture) -> bool;
        let calls: [(&str, Read); 9] = [
            ("page_by_id", |f| {
                f.facade.page_by_id(&ANON, f.id, None).unwrap().is_some()
            }),
            ("page_html", |f| {
                f.facade
                    .page_html(&ANON, f.id, Some(&f.archive))
                    .unwrap()
                    .is_some()
            }),
            ("validate_links", |f| {
                f.facade
                    .validate_links(&ANON, f.id, Some(&f.archive))
                    .unwrap()
                    .is_some()
            }),
            ("page_metadata", |f| {
                f.facade
                    .page_metadata(&ANON, f.id, Some(&f.archive))
                    .unwrap()
                    .is_some()
            }),
            ("page_by_url_path", |f| {
                f.facade
                    .page_by_url_path(&ANON, &f.archive, &path("guide"))
                    .unwrap()
                    .is_some()
            }),
            ("browse_target", |f| {
                f.facade
                    .browse_target(&ANON, &f.archive, &path("guide.md"))
                    .unwrap()
                    .is_some()
            }),
            ("permalink", |f| {
                matches!(
                    f.facade.permalink(&ANON, f.id).unwrap(),
                    PermalinkResolution::Found { .. }
                )
            }),
            ("permalink_at", |f| {
                matches!(
                    f.facade.permalink_at(&ANON, &f.archive, f.id).unwrap(),
                    PermalinkResolution::Found { .. }
                )
            }),
            ("resolve_root_content_redirect", |f| {
                f.facade
                    .resolve_root_content_redirect(&ANON, &f.docs, &path("old"))
                    .unwrap()
                    .is_some()
            }),
        ];
        for (method, call) in calls {
            let found = call(&f);
            assert_eq!(reads.swap(0, Ordering::Relaxed), 1, "{method} index reads");
            assert!(
                found,
                "{method} should find the page from the first snapshot"
            );
        }
    }

    #[test]
    fn pinned_permalink_hits_the_snapshot_without_reading_the_id_map() {
        let f = Fixture::new(false);
        f.pages.store(snapshot(vec![page(
            &f.docs,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        f.db.autocommit::<_, StoreError>(|connection| {
            connection.execute_batch("DROP TABLE id_map").unwrap();
            Ok(())
        })
        .unwrap();

        assert_eq!(
            f.facade.permalink_at(&ANON, &f.docs, f.id).unwrap(),
            PermalinkResolution::Found {
                url: "/docs/guide".into()
            }
        );
    }

    #[test]
    fn pinned_permalink_finds_the_tombstone_after_the_live_check() {
        use std::sync::atomic::AtomicBool;

        let mut f = Fixture::new(false);
        f.seed_claim(&f.docs, "guide.md", false);
        let db = Arc::clone(&f.db);
        let docs = f.docs.clone();
        let id = PageIdColumnAdapter::encode(f.id);
        let retired = AtomicBool::new(false);
        let mut policies = f.facade.ports.policies.clone();
        policies.insert(
            f.docs.clone(),
            Arc::new(ContentPathPolicy::create(
                move |file| {
                    // The binding read has returned and released the connection before this policy runs.
                    if !retired.swap(true, Ordering::Relaxed) {
                        db.write::<_, StoreError>(|connection| {
                            connection
                                .execute(
                                    query("IdMap", "retire")?,
                                    named_params! {
                                        ":root": docs.value(), ":path": file.value(), ":id": id,
                                        ":materialized": true, ":retiredAt": 1,
                                    },
                                )
                                .unwrap();
                            connection
                                .execute(
                                    query("IdMap", "deleteBinding")?,
                                    named_params! {
                                        ":root": docs.value(), ":path": file.value(),
                                    },
                                )
                                .unwrap();
                            Ok(())
                        })
                        .unwrap();
                    }
                    true
                },
                |_| true,
                |_| true,
            )),
        );
        f.facade.ports.resolver = Arc::new(PageRootResolver::new(
            Arc::new(SqlDelightIdMapRepository::new(Arc::clone(&f.db))),
            Arc::clone(&f.facade.ports.registry),
            policies,
        ));

        assert_eq!(
            f.facade.permalink_at(&ANON, &f.docs, f.id).unwrap(),
            PermalinkResolution::Retired(Retired {
                last_known_path: RootedPath {
                    root: f.docs,
                    path: path("guide.md")
                },
                live_elsewhere: vec![],
            })
        );
    }

    #[test]
    fn pinned_tombstone_keeps_live_alternates_in_registry_order() {
        let mut f = Fixture::new(false);
        let retired = RootName::require("retired").unwrap();
        let registry = Arc::new(
            RootRegistry::of(vec![
                root(f.archive.clone()),
                root(f.docs.clone()),
                root(retired.clone()),
            ])
            .unwrap(),
        );
        let mut policies = f.facade.ports.policies.clone();
        policies.insert(retired.clone(), ContentPathPolicy::all());
        f.facade.ports.registry = Arc::clone(&registry);
        f.facade.ports.resolver = Arc::new(PageRootResolver::new(
            Arc::new(SqlDelightIdMapRepository::new(Arc::clone(&f.db))),
            registry,
            policies,
        ));
        f.seed_claim(&f.docs, "guide.md", false);
        f.seed_claim(&f.archive, "guide.md", false);
        f.seed_claim(&retired, "gone.md", true);

        assert_eq!(
            f.facade.permalink_at(&ANON, &retired, f.id).unwrap(),
            PermalinkResolution::Retired(Retired {
                last_known_path: RootedPath {
                    root: retired,
                    path: path("gone.md")
                },
                live_elsewhere: vec![f.archive, f.docs],
            })
        );
    }

    #[test]
    fn absence_gates_use_the_snapshot_that_missed_the_bound_page() {
        let mut f = Fixture::new(false);
        let old = path("old");
        f.seed_claim(&f.archive, "guide.md", false);
        f.alias(&old);
        let published = snapshot(vec![page(&f.archive, f.id, "guide.md", Some("guide"))]);
        // Publish the bound page as the first read takes the empty snapshot.
        f.facade.ports.current_index = Box::new({
            let pages = Arc::clone(&f.pages);
            move || pages.swap(Arc::clone(&published))
        });

        f.pages.store(PageIndex::empty());
        let result = f.facade.page_by_id(&ANON, f.id, Some(&f.archive));
        assert!(
            matches!(&result, Err(ServiceError::AbsenceUnverified(e))
                if e.root == f.archive && e.subject == f.id.value()),
            "pinned page read should report unverified absence, got {result:?}"
        );

        f.pages.store(PageIndex::empty());
        let result = f.facade.page_by_url_path(&ANON, &f.docs, &old);
        assert!(
            matches!(&result, Err(ServiceError::AbsenceUnverified(e))
                if e.root == f.archive && e.subject == f.id.value()),
            "alias page read should report unverified absence, got {result:?}"
        );

        f.pages.store(PageIndex::empty());
        let result = f.facade.permalink_at(&ANON, &f.archive, f.id);
        assert!(
            matches!(&result, Err(ServiceError::AbsenceUnverified(e))
                if e.root == f.archive && e.subject == f.id.value()),
            "pinned permalink should report unverified absence, got {result:?}"
        );
    }
}
