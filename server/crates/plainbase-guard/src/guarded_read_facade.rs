//! Policy-checked reads of content and derived indexes.

use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_domain::content::{
    ContentPathPolicy, ContentRead, ContentStore, TreePath, allows_root_file,
};
use plainbase_domain::history::{Commit, FileDiff, HistoryProvider};
use plainbase_domain::page::{IndexedPage, PageId, PageIndex};
use plainbase_domain::principal::Principal;
use plainbase_domain::render::RenderedPage;
use plainbase_domain::root::{
    RootAvailability, RootName, RootRegistry, RootStores, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, AmbiguousPageId, AssetReadOutcome, CurrentIndex, IdResolution, IndexBuilder,
    LinkChecker, LinkReport, Outcome as SearchOutcome, PageHtmlPayload, PagePayload,
    PageRootResolver, PageService, PermalinkResolution, PolicyService, ReadFacade, Retired,
    RootLossClassifier, RootStatus, RootUnavailable, RootedResource, SearchService, ServiceError,
    UrlAliasRegistry,
};
use plainbase_domain::theming::ThemeCatalog;

use crate::tree_json_cache::TreeJsonCache;

/// Guards reads while keeping the raw services private to the facade.
/// Authorization precedes topology so denied callers cannot infer page existence or root health.
/// The transport maps the typed errors to its own responses.
pub struct GuardedReadFacade {
    ports: GuardedReadFacadePorts,
    current_index: CurrentIndex,
    tree_json: TreeJsonCache,
    root_loss: RootLossClassifier,
}

impl fmt::Debug for GuardedReadFacade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedReadFacade").finish_non_exhaustive()
    }
}

/// Inputs for the guarded read surface.
pub struct GuardedReadFacadePorts {
    pub policy: Arc<PolicyService>,
    pub page_service: Arc<PageService>,
    /// Supplies the published index and renders previews against it.
    pub index_builder: Arc<IndexBuilder>,
    pub search_service: Arc<SearchService>,
    pub alias_registry: Arc<UrlAliasRegistry>,
    pub link_checker: LinkChecker,
    pub registry: Arc<RootRegistry>,
    pub availability: Arc<RootAvailability>,
    /// Owns durable page identity and root serving status. Use it for both decisions so the facade
    /// does not reconstruct them from raw id map or registry lookups.
    pub resolver: Arc<PageRootResolver>,
    /// Shares the same absence decision as the write and index paths.
    pub absence: Arc<AbsenceClassifier>,
    /// Supplies the classified asset read and the root probe for Git failures.
    pub stores: Arc<RootStores>,
    /// The provider for each registered root, including roots with Git disabled.
    pub histories: IndexMap<RootName, Arc<dyn HistoryProvider>>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    /// Public read-only mode, reported on the tree so the client can close screens it does not serve.
    pub public: bool,
    /// The configured theme pairs, reported on the tree so the client can apply them.
    pub themes: ThemeCatalog,
}

impl fmt::Debug for GuardedReadFacadePorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedReadFacadePorts")
            .finish_non_exhaustive()
    }
}

impl GuardedReadFacade {
    /// Wires the guarded read services and their shared index and availability sources.
    pub fn new(ports: GuardedReadFacadePorts) -> Self {
        let index_builder = Arc::clone(&ports.index_builder);
        let tree_json = TreeJsonCache::new(
            Arc::clone(&index_builder),
            Arc::clone(&ports.registry),
            Arc::clone(&ports.availability),
            ports.public,
        )
        .with_themes(ports.themes.clone());
        let root_loss = RootLossClassifier::new(Arc::clone(&ports.availability));
        Self {
            ports,
            current_index: Box::new(move || index_builder.current()),
            tree_json,
            root_loss,
        }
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
        let snapshot = (self.current_index)();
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

    fn permalink_for_page(page: &IndexedPage) -> PermalinkResolution {
        page.url().map_or(PermalinkResolution::LoserNoUrl, |url| {
            PermalinkResolution::Found { url }
        })
    }

    fn store_for(&self, root: &RootName) -> Result<&dyn ContentStore, ServiceError> {
        self.ports.stores.find(root).map(Arc::as_ref).ok_or_else(|| {
            ServiceError::Internal(format!(
                "no store for root '{root}': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first"
            ).into())
        })
    }

    fn history_for(&self, root: &RootName) -> Result<&dyn HistoryProvider, ServiceError> {
        // The capability query can name a root without first running the serving gate.
        self.ports.histories.get(root).map(Arc::as_ref).ok_or_else(|| {
            ServiceError::Internal(format!(
                "no history provider for root '{root}': a per-root lookup ran on an unregistered root"
            ).into())
        })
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

impl ReadFacade for GuardedReadFacade {
    #[doc(hidden)]
    fn shares_read_services_for_tests(&self, page: &PageService, search: &SearchService) -> bool {
        std::ptr::eq(self.ports.page_service.as_ref(), page)
            && std::ptr::eq(self.ports.search_service.as_ref(), search)
    }

    /// Reads a page from one published snapshot using the optional root pin.
    fn page_by_id(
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
    fn page_html(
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
    fn validate_links(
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
    fn page_metadata(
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

    /// Reads a canonical URL path or alias after gating the route root and the served root.
    fn page_by_url_path(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<Option<PagePayload>, ServiceError> {
        self.check_path_read(principal, root, path)?;
        self.require_available(root)?;
        let snapshot = (self.current_index)();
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
                && !snapshot.is_live_folder_url(&rooted)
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

    fn search(
        &self,
        principal: &Principal,
        q: Option<&str>,
        limit: Option<&str>,
        offset: Option<&str>,
        root: Option<&RootName>,
    ) -> Result<SearchOutcome, ServiceError> {
        self.ports.policy.check_read(principal, "search")?;
        if let Some(root) = root {
            if self.ports.registry.by_name(root).is_none() {
                return Ok(SearchOutcome::InvalidRoot(format!(
                    "Unknown root: '{root}'"
                )));
            }
            self.require_available(root)?;
        }
        self.ports
            .search_service
            .search(q, limit, offset, root.cloned())
    }

    fn tree(&self, principal: &Principal) -> Result<String, ServiceError> {
        self.ports.policy.check_read(principal, "tree")?;
        self.tree_json
            .current()
            .map(|json| json.as_ref().to_owned())
            .map_err(|error| ServiceError::Internal(Box::new(error)))
    }

    fn preview(
        &self,
        principal: &Principal,
        root: &RootName,
        source_path: &TreePath,
        bytes: &[u8],
    ) -> Result<RenderedPage, ServiceError> {
        self.ports.policy.check_read(
            principal,
            &RootedResource {
                root: Some(root.clone()),
                resource: "preview".into(),
            }
            .audit(),
        )?;
        self.require_available(root)?;
        Ok(self
            .ports
            .index_builder
            .render_preview(root, source_path, bytes))
    }

    fn history(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
        limit: i32,
    ) -> Result<Vec<Commit>, ServiceError> {
        self.check_path_read(principal, root, path)?;
        self.require_available(root)?;
        let store = self.store_for(root)?;
        let history = self.history_for(root)?;
        // The serving gate only knows about losses already recorded. Git can fail when its work
        // tree vanishes during the call. Re-probe and mark it so this read returns a 503 and later
        // reads cannot serve carried bytes. A failure on a live root keeps its original cause.
        self.root_loss
            .guarding(root, store, || history.log(path, Some(limit)))
    }

    fn diff(
        &self,
        principal: &Principal,
        root: &RootName,
        from: &str,
        to: &str,
        path: &TreePath,
    ) -> Result<FileDiff, ServiceError> {
        self.check_path_read(principal, root, path)?;
        self.require_available(root)?;
        let store = self.store_for(root)?;
        let history = self.history_for(root)?;
        // As with history, the work tree can vanish after the gate. On a live root the original
        // cause also lets the transport distinguish an unknown revision from an operational fault.
        self.root_loss
            .guarding(root, store, || history.diff(from, to, path))
    }

    fn git_enabled(&self, _principal: &Principal, root: &RootName) -> Result<bool, ServiceError> {
        // This capability flag reveals no content. The caller has already authorized the page read
        // and needs the flag from the same root that supplied the history or diff.
        Ok(self.history_for(root)?.enabled())
    }

    fn asset_read(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<AssetReadOutcome, ServiceError> {
        self.check_path_read(principal, root, path)?;
        self.require_available(root)?;
        let snapshot = (self.current_index)();
        if !snapshot.section(root).assets.contains(path) || !self.allows_file(root, path) {
            return Ok(AssetReadOutcome::NotContentAsset);
        }
        let target = RootedPath {
            root: root.clone(),
            path: path.clone(),
        };
        // A vanished indexed file is a content miss that must not uncover a shadowed static name.
        // Assets have no durable page binding to prove more. A root can vanish after the gate,
        // though, so the store classifies and marks that loss before this read answers 503.
        match self.ports.absence.read(self.store_for(root)?, &target)? {
            ContentRead::Bytes(bytes) => Ok(AssetReadOutcome::Found { bytes }),
            ContentRead::ConfirmedAbsent | ContentRead::AbsenceUnknown => {
                Ok(AssetReadOutcome::IndexedButMissing)
            }
            ContentRead::RootDown => Err(RootUnavailable {
                root: root.clone(),
                reason: UnavailableCause::Vanished,
            }
            .into()),
        }
    }

    fn current_snapshot(
        &self,
        principal: &Principal,
        resource: &str,
    ) -> Result<Arc<PageIndex>, ServiceError> {
        self.ports.policy.check_read(principal, resource)?;
        // The caller owns the per-root gate because the whole snapshot includes carried sections.
        Ok((self.current_index)())
    }

    /// Resolves a rooted file path to its canonical URL or permalink for the browse redirect.
    fn browse_target(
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
        let snapshot = (self.current_index)();
        Ok(snapshot
            .by_path()
            .get(&rooted)
            .filter(|page| self.allows_page(page))
            .map(|page| page.url().unwrap_or_else(|| page.permalink())))
    }

    /// Resolves a bare permalink from one ranked durable claimant snapshot.
    fn permalink(
        &self,
        principal: &Principal,
        id: PageId,
    ) -> Result<PermalinkResolution, ServiceError> {
        self.ports.policy.check_read(principal, &id.value())?;
        let snapshot = (self.current_index)();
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
    fn permalink_at(
        &self,
        principal: &Principal,
        root: &RootName,
        id: PageId,
    ) -> Result<PermalinkResolution, ServiceError> {
        self.ports.policy.check_read(principal, &id.value())?;
        if self.ports.registry.by_name(root).is_none() {
            return Ok(PermalinkResolution::Unknown);
        }
        let snapshot = (self.current_index)();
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

    /// Finds the public root-content alias redirect, or lets the caller serve the shell on a miss.
    fn resolve_root_content_redirect(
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
        let snapshot = (self.current_index)();
        let rooted = RootedPath {
            root: root.clone(),
            path: path.clone(),
        };
        // A live canonical page or folder takes precedence over an alias at the same address.
        if snapshot.by_url_path().contains_key(&rooted) {
            return Ok(None);
        }
        let Some(target) = self.ports.alias_registry.find(&rooted) else {
            return Ok(None);
        };
        if snapshot.is_live_folder_url(&rooted) {
            return Ok(None);
        }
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
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use arc_swap::ArcSwap;
    use indexmap::IndexSet;
    use plainbase_domain::compat::SystemClock;
    use plainbase_domain::content::{
        CasResult, ContentEntry, ContentStat, CreateResult, ScanResult, StoreRead, WatchCallbacks,
        WatchHandle,
    };
    use plainbase_domain::history::{
        CommitIdentity, CommitOutcome, HistoryChange, HistoryCommandException, HistoryError,
    };
    use plainbase_domain::model::{BrokenReason, LinkOutcome, PageLink};
    use plainbase_domain::page::{Frontmatter, PageIndexView, RootSection};
    use plainbase_domain::principal::{EditGrant, Human};
    use plainbase_domain::render::MarkdownRenderer;
    use plainbase_domain::repository::{
        AuditRepository, IdMapRepository, NoRetirements, NoTopology, StoreError,
    };
    use plainbase_domain::root::{
        BindingLatch, HistoryMode, ObservationEpoch, Root, RootBackend, RootConvergence, RootLimbo,
        RootStoreEntry,
    };
    use plainbase_domain::search::{
        PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
        SearchResults,
    };
    use plainbase_domain::service::{
        CitationFactory, FrontmatterPatcher, IndexBuilderPorts, PageIdentityService,
        RootStoreError, UuidV7IdProvider,
    };
    use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
    use plainbase_store::app_db::{
        AppDb, PageIdColumnAdapter, SQL_SOURCES, SqliteApiTokenRepository, SqliteAuditRepository,
        SqliteIdMapRepository, SqlitePageCheckpointRepository, SqliteRoleRepository,
        SqliteUrlAliasRepository, query,
    };
    use rusqlite::{Connection, named_params};

    use super::*;

    const ANON: Principal = Principal::Anonymous;

    #[derive(Default)]
    struct SearchProbe(Mutex<Vec<SearchQuery>>);

    impl SearchProvider for SearchProbe {
        fn search(&self, query: &SearchQuery) -> Result<SearchResults, StoreError> {
            self.0.lock().unwrap().push(query.clone());
            Ok(SearchResults {
                total: 0,
                hits: vec![],
            })
        }

        fn index(&self, _: &[PageDocuments]) -> Result<(), StoreError> {
            panic!("read tried to index")
        }

        fn delete(&self, _: &[RootedPageId]) -> Result<(), StoreError> {
            panic!("read tried to delete from search")
        }

        fn rebuild(
            &self,
            _: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
            _: Option<IndexSet<RootedPageId>>,
        ) -> Result<(), RebuildError> {
            panic!("read tried to rebuild search")
        }

        fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
            panic!("read tried to reconcile search")
        }
    }

    type ClassifiedRead = dyn Fn(&TreePath) -> Result<StoreRead, RootStoreError> + Send + Sync;

    #[derive(Default)]
    struct StoreProbe {
        gone: Arc<AtomicBool>,
        probes: AtomicUsize,
        classified: Option<Box<ClassifiedRead>>,
    }

    impl ContentStore for StoreProbe {
        fn available(&self) -> Result<bool, RootStoreError> {
            self.probes.fetch_add(1, Ordering::SeqCst);
            Ok(!self.gone.load(Ordering::SeqCst))
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.classified
                .as_ref()
                .expect("unexpected classified read")(path)
        }

        fn read(&self, _: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            panic!("asset read skipped classification")
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            panic!("read tried to scan")
        }

        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("read tried to list")
        }

        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("read tried to stat")
        }

        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            panic!("read tried to write")
        }

        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            panic!("read tried to replace content")
        }

        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("read tried to create content")
        }

        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("read tried to write an asset")
        }

        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            panic!("read tried to watch")
        }
    }

    type HistoryLog =
        dyn Fn(&TreePath, Option<i32>) -> Result<Vec<Commit>, HistoryError> + Send + Sync;
    type HistoryDiff =
        dyn Fn(&str, &str, &TreePath) -> Result<FileDiff, HistoryError> + Send + Sync;

    #[derive(Default)]
    struct HistoryProbe {
        enabled: bool,
        log: Option<Box<HistoryLog>>,
        diff: Option<Box<HistoryDiff>>,
    }

    impl HistoryProvider for HistoryProbe {
        fn enabled(&self) -> bool {
            self.enabled
        }

        fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            self.log.as_ref().expect("unexpected history read")(path, limit)
        }

        fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
            self.diff.as_ref().expect("unexpected diff read")(from, to, path)
        }

        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            panic!("read tried to commit")
        }

        fn commit_changes(
            &self,
            _: &[HistoryChange],
            _: &str,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            panic!("read tried to commit multiple files")
        }

        fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            panic!("read tried to fetch the last commits")
        }

        fn prepare(&self) -> Result<(), HistoryError> {
            panic!("read tried to initialize history")
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            panic!("read tried to check the startup gate")
        }

        fn current_head(&self) -> Option<String> {
            panic!("read tried to resolve HEAD")
        }

        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            panic!("read tried to check ancestry")
        }

        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            panic!("read tried to check deletions")
        }
    }

    struct Fixture {
        facade: GuardedReadFacade,
        db: Arc<AppDb>,
        pages: Arc<ArcSwap<PageIndex>>,
        search: Arc<SearchProbe>,
        docs: RootName,
        archive: RootName,
        id: PageId,
    }

    impl Fixture {
        fn new(enforced: bool) -> Self {
            let mut fixture = Self::with_live_index(enforced);
            let pages = Arc::clone(&fixture.pages);
            fixture.facade.current_index = Box::new(move || pages.load_full());
            fixture
        }

        fn with_live_index(enforced: bool) -> Self {
            let db = Arc::new(AppDb::new(
                || {
                    let connection = Connection::open_in_memory()?;
                    // Use only the tables exercised by the facade.
                    for (source, first_query) in
                        [("IdMap", "selectBinding:"), ("AuditLog", "insert:")]
                    {
                        let source = SQL_SOURCES
                            .iter()
                            .find(|(name, _)| *name == source)
                            .unwrap()
                            .1;
                        let ddl = source.split_once(first_query).unwrap().0;
                        connection.execute_batch(&ddl[ddl.find("CREATE TABLE").unwrap()..])?;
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
                Arc::new(SqliteIdMapRepository::new(Arc::clone(&db)));
            let alias_registry = Arc::new(
                UrlAliasRegistry::new(Arc::new(SqliteUrlAliasRepository::new(Arc::clone(&db))))
                    .unwrap(),
            );
            let policy = Arc::new(PolicyService::new(
                Arc::new(SqliteRoleRepository::new(Arc::clone(&db))),
                Arc::new(SqliteApiTokenRepository::new(Arc::clone(&db))),
                Arc::new(SqliteAuditRepository::new(Arc::clone(&db))),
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
                        checkpoint: Arc::new(SqlitePageCheckpointRepository::new(Arc::clone(&db))),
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
            let search = Arc::new(SearchProbe::default());
            let facade = GuardedReadFacade::new(GuardedReadFacadePorts {
                policy,
                page_service: Arc::new(PageService::new(
                    Arc::clone(&index_builder),
                    Arc::clone(&alias_registry),
                    CitationFactory,
                )),
                search_service: Arc::new(SearchService::with_availability(
                    search.clone(),
                    Arc::clone(&index_builder),
                    Arc::clone(&availability),
                    policies.clone(),
                )),
                index_builder,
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
                stores: Arc::new(RootStores::new(IndexMap::new())),
                histories: IndexMap::new(),
                policies,
                public: false,
                themes: Default::default(),
            });
            let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap();
            Self {
                facade,
                db,
                pages,
                search,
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

        fn wire_archive_store(&mut self, store: Arc<dyn ContentStore>) {
            self.facade.ports.stores = Arc::new(RootStores::new(IndexMap::from([(
                self.archive.clone(),
                RootStoreEntry {
                    store,
                    manifests: None,
                },
            )])));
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
            headings: vec![],
            links: vec![],
            render: plainbase_domain::page::IndexedRender::Prepared {
                html: format!("<h1>{root}</h1>"),
                sections: vec![],
            },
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
        assert!(
            matches!(error, ServiceError::RootUnavailable(ref unavailable)
            if unavailable.root == *root && unavailable.reason == reason),
            "expected {root} to be unavailable because of {reason:?}, got {error:?}"
        );
    }

    #[test]
    fn history_reprobes_after_a_command_failure_and_marks_a_root_lost_during_the_call() {
        let mut f = Fixture::new(false);
        let store = Arc::new(StoreProbe::default());
        f.wire_archive_store(store.clone());
        let file = path("guide.md");
        f.pages.store(snapshot(vec![page(
            &f.archive,
            f.id,
            "guide.md",
            Some("guide"),
        )]));
        f.facade.ports.histories.insert(
            f.archive.clone(),
            Arc::new(HistoryProbe {
                enabled: true,
                log: Some(Box::new({
                    let gone = Arc::clone(&store.gone);
                    move |file, limit| {
                        assert_eq!(file.value(), "guide.md");
                        assert_eq!(limit, Some(7));
                        assert!(!gone.swap(true, Ordering::SeqCst));
                        Err(HistoryError::Command(HistoryCommandException::new(
                            "git exited 128",
                        )))
                    }
                })),
                ..HistoryProbe::default()
            }),
        );
        let read: &dyn ReadFacade = &f.facade;
        assert!(
            read.page_by_id(&ANON, f.id, Some(&f.archive))
                .unwrap()
                .is_some()
        );
        let error = read.history(&ANON, &f.archive, &file, 7).unwrap_err();
        assert_unavailable(error, &f.archive, UnavailableCause::Vanished);
        assert_eq!(store.probes.load(Ordering::SeqCst), 1);
        assert_unavailable(
            read.page_by_id(&ANON, f.id, Some(&f.archive)).unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
    }

    #[test]
    fn remaining_guarded_reads_authorize_before_availability_or_backend_access() {
        let mut f = Fixture::new(true);
        let file = path("guide.md");
        let unknown = RootName::require("ghost").unwrap();
        f.down(&f.archive, UnavailableCause::Vanished);
        f.facade.current_index = Box::new(|| panic!("denied read loaded the index"));
        let read: &dyn ReadFacade = &f.facade;
        let rooted = format!("{}:{file}", f.archive);
        let preview = format!("{}:preview", f.archive);
        for (result, resource) in [
            (
                read.search(&ANON, None, None, None, Some(&unknown))
                    .map(drop),
                "search",
            ),
            (read.tree(&ANON).map(drop), "tree"),
            (
                read.preview(&ANON, &f.archive, &file, b"draft").map(drop),
                preview.as_str(),
            ),
            (
                read.history(&ANON, &f.archive, &file, 7).map(drop),
                rooted.as_str(),
            ),
            (
                read.diff(&ANON, &f.archive, "before", "after", &file)
                    .map(drop),
                rooted.as_str(),
            ),
            (
                read.asset_read(&ANON, &f.archive, &file).map(drop),
                rooted.as_str(),
            ),
            (
                read.current_snapshot(&ANON, "creation lookup").map(drop),
                "creation lookup",
            ),
        ] {
            assert!(
                matches!(result, Err(ServiceError::Denied(denied)) if denied.resource == resource)
            );
        }
        assert!(f.search.0.lock().unwrap().is_empty());
    }

    #[test]
    fn pinned_search_checks_registration_and_availability_before_query_parsing() {
        let f = Fixture::with_live_index(false);
        let unknown = RootName::require("ghost").unwrap();
        assert_eq!(
            f.facade
                .search(&ANON, None, None, None, Some(&unknown))
                .unwrap(),
            SearchOutcome::InvalidRoot("Unknown root: 'ghost'".into())
        );
        f.down(&f.archive, UnavailableCause::Vanished);
        assert_unavailable(
            f.facade
                .search(&ANON, None, None, None, Some(&f.archive))
                .unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
        assert!(f.search.0.lock().unwrap().is_empty());

        let outcome = f
            .facade
            .search(
                &ANON,
                Some("\u{001c}needle\u{001f}"),
                Some("+٧"),
                Some("2"),
                Some(&f.docs),
            )
            .unwrap();
        assert!(
            matches!(outcome, SearchOutcome::Results(payload) if payload.query == "needle"
            && payload.limit == 7 && payload.offset == 2)
        );
        assert!(matches!(
            f.facade
                .search(&ANON, Some("needle"), None, None, None)
                .unwrap(),
            SearchOutcome::Results(_)
        ));
        let queries = f.search.0.lock().unwrap();
        assert_eq!(queries.len(), 2);
        assert_eq!(queries[0].root_filter.as_ref(), Some(&f.docs));
        assert_eq!(queries[1].root_filter, None);
    }

    #[test]
    fn tree_keeps_its_ranked_roots_and_refreshes_when_only_availability_changes() {
        let f = Fixture::with_live_index(false);
        let before: serde_json::Value =
            serde_json::from_str(&f.facade.tree(&ANON).unwrap()).unwrap();
        assert_eq!(before["roots"][0]["root"], f.archive.value());
        assert_eq!(before["roots"][0]["available"], true);
        assert_eq!(before["roots"][1]["root"], f.docs.value());

        f.down(&f.archive, UnavailableCause::Vanished);
        let after: serde_json::Value =
            serde_json::from_str(&f.facade.tree(&ANON).unwrap()).unwrap();
        assert_eq!(after["roots"][0]["root"], f.archive.value());
        assert_eq!(after["roots"][0]["available"], false);
        assert_eq!(after["roots"][1], before["roots"][1]);
    }

    #[test]
    fn preview_renders_submitted_bytes_without_publishing_and_refuses_an_unavailable_root() {
        let f = Fixture::with_live_index(false);
        let file = path("guides/preview.md");
        let before = f.facade.ports.index_builder.current();
        let preview = f
            .facade
            .preview(&ANON, &f.archive, &file, b"# Unpublished draft\n")
            .unwrap();
        assert_eq!(preview.headings[0].text, "Unpublished draft");
        assert!(preview.html.contains("Unpublished draft"));
        assert!(Arc::ptr_eq(
            &before,
            &f.facade.current_snapshot(&ANON, "preview check").unwrap()
        ));

        f.down(&f.archive, UnavailableCause::WatcherFailed);
        assert_unavailable(
            f.facade
                .preview(&ANON, &f.archive, &file, b"draft")
                .unwrap_err(),
            &f.archive,
            UnavailableCause::WatcherFailed,
        );
    }

    #[test]
    fn current_snapshot_leaves_per_root_gating_to_the_caller() {
        let f = Fixture::new(false);
        let carried = snapshot(vec![page(&f.archive, f.id, "guide.md", Some("guide"))]);
        f.pages.store(Arc::clone(&carried));
        f.down(&f.archive, UnavailableCause::Vanished);
        assert!(Arc::ptr_eq(
            &f.facade.current_snapshot(&ANON, "create lookup").unwrap(),
            &carried,
        ));
    }

    #[test]
    fn history_diff_and_capability_use_the_requested_roots_provider() {
        let mut f = Fixture::new(false);
        let store = Arc::new(StoreProbe::default());
        f.wire_archive_store(store.clone());
        let commits = vec![commit("newer"), commit("older")];
        f.facade
            .ports
            .histories
            .insert(f.docs.clone(), Arc::new(HistoryProbe::default()));
        f.facade.ports.histories.insert(
            f.archive.clone(),
            Arc::new(HistoryProbe {
                enabled: true,
                log: Some(Box::new({
                    let commits = commits.clone();
                    move |file, limit| {
                        assert_eq!(file.value(), "guide.md");
                        assert_eq!(limit, Some(3));
                        Ok(commits.clone())
                    }
                })),
                diff: Some(Box::new(|from, to, file| {
                    Ok(FileDiff {
                        from: from.into(),
                        to: to.into(),
                        path: file.clone(),
                        unified_diff: "+updated\n".into(),
                    })
                })),
            }),
        );
        let file = path("guide.md");
        assert_eq!(
            f.facade.history(&ANON, &f.archive, &file, 3).unwrap(),
            commits
        );
        assert_eq!(
            f.facade
                .diff(&ANON, &f.archive, "older", "newer", &file)
                .unwrap(),
            FileDiff {
                from: "older".into(),
                to: "newer".into(),
                path: file,
                unified_diff: "+updated\n".into(),
            },
        );
        assert_eq!(store.probes.load(Ordering::SeqCst), 0);
        f.facade.ports.policy = Arc::clone(&Fixture::new(true).facade.ports.policy);
        f.down(&f.archive, UnavailableCause::WatcherFailed);
        assert!(f.facade.git_enabled(&ANON, &f.archive).unwrap());
        assert!(!f.facade.git_enabled(&ANON, &f.docs).unwrap());
    }

    #[test]
    fn history_and_diff_refuse_an_unavailable_root_before_backend_access() {
        let mut f = Fixture::new(false);
        let store = Arc::new(StoreProbe::default());
        f.wire_archive_store(store.clone());
        f.facade
            .ports
            .histories
            .insert(f.archive.clone(), Arc::new(HistoryProbe::default()));
        let file = path("guide.md");
        f.down(&f.archive, UnavailableCause::WatcherFailed);

        assert_unavailable(
            f.facade.history(&ANON, &f.archive, &file, 3).unwrap_err(),
            &f.archive,
            UnavailableCause::WatcherFailed,
        );
        assert_unavailable(
            f.facade
                .diff(&ANON, &f.archive, "older", "newer", &file)
                .unwrap_err(),
            &f.archive,
            UnavailableCause::WatcherFailed,
        );
        assert_eq!(store.probes.load(Ordering::SeqCst), 0);
    }

    fn commit(sha: &str) -> Commit {
        let author = CommitIdentity {
            name: "Writer".into(),
            email: "writer@example.test".into(),
        };
        Commit {
            sha: sha.into(),
            author: author.clone(),
            committer: author,
            author_time: time::OffsetDateTime::UNIX_EPOCH,
            committer_time: time::OffsetDateTime::UNIX_EPOCH,
            message: "Edit guide".into(),
        }
    }

    #[test]
    fn diff_preserves_the_live_root_failure_source_and_marks_a_gone_root() {
        let mut f = Fixture::new(false);
        let store = Arc::new(StoreProbe::default());
        f.wire_archive_store(store.clone());
        f.facade.ports.histories.insert(
            f.archive.clone(),
            Arc::new(HistoryProbe {
                diff: Some(Box::new(|_, _, _| {
                    Err(HistoryError::Command(HistoryCommandException::with_source(
                        "unknown revision",
                        std::io::Error::new(std::io::ErrorKind::NotFound, "unknown ref detail"),
                    )))
                })),
                ..HistoryProbe::default()
            }),
        );
        let file = path("guide.md");
        let err = f
            .facade
            .diff(&ANON, &f.archive, "unknown", "known", &file)
            .unwrap_err();
        let ServiceError::Internal(cause) = err else {
            panic!("expected Internal, got {err:?}")
        };
        assert_eq!(cause.to_string(), "unknown revision");
        assert_eq!(
            cause
                .source()
                .and_then(|source| source.downcast_ref::<std::io::Error>())
                .unwrap()
                .kind(),
            std::io::ErrorKind::NotFound,
        );
        assert!(
            f.facade
                .ports
                .availability
                .current()
                .is_available(&f.archive)
        );

        store.gone.store(true, Ordering::SeqCst);
        assert_unavailable(
            f.facade
                .diff(&ANON, &f.archive, "unknown", "known", &file)
                .unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
        assert!(
            !f.facade
                .ports
                .availability
                .current()
                .is_available(&f.archive)
        );
        assert_eq!(store.probes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn assets_distinguish_policy_membership_missing_bytes_live_io_and_root_loss() {
        let mut f = Fixture::new(false);
        let store = Arc::new(StoreProbe {
            classified: Some(Box::new({
                let availability = Arc::clone(&f.facade.ports.availability);
                let archive = f.archive.clone();
                move |file| match file.value().as_str() {
                    "found.png" => Ok(StoreRead::Bytes(b"fresh asset".to_vec())),
                    "missing.png" => Ok(StoreRead::NoBytes),
                    "unreadable.png" => Err(RootStoreError::Io(std::io::Error::other("asset EIO"))),
                    "gone.png" => {
                        availability.mark_unavailable(&archive, UnavailableCause::Vanished);
                        Ok(StoreRead::RootDown)
                    }
                    _ => panic!("read attempted for an unindexed or excluded asset"),
                }
            })),
            ..StoreProbe::default()
        });
        f.wire_archive_store(store);
        f.pages.store(Arc::new(
            PageIndex::new(vec![RootSection {
                root: f.archive.clone(),
                pages: vec![],
                folders: vec![],
                assets: [
                    "found.png",
                    "missing.png",
                    "unreadable.png",
                    "gone.png",
                    ".private/asset.png",
                ]
                .into_iter()
                .map(path)
                .collect(),
            }])
            .unwrap(),
        ));
        let read = |root, file| f.facade.asset_read(&ANON, root, &path(file));
        assert_eq!(
            read(&f.docs, "found.png").unwrap(),
            AssetReadOutcome::NotContentAsset
        );
        assert_eq!(
            read(&f.archive, "unindexed.png").unwrap(),
            AssetReadOutcome::NotContentAsset
        );
        assert_eq!(
            read(&f.archive, ".private/asset.png").unwrap(),
            AssetReadOutcome::NotContentAsset
        );
        assert_eq!(
            read(&f.archive, "found.png").unwrap(),
            AssetReadOutcome::Found {
                bytes: b"fresh asset".to_vec()
            },
        );
        assert_eq!(
            read(&f.archive, "missing.png").unwrap(),
            AssetReadOutcome::IndexedButMissing
        );
        f.seed_claim(&f.archive, "missing.png", false);
        assert_eq!(
            read(&f.archive, "missing.png").unwrap(),
            AssetReadOutcome::IndexedButMissing
        );
        assert!(
            matches!(read(&f.archive, "unreadable.png"), Err(ServiceError::Internal(cause))
            if cause.to_string() == "asset EIO")
        );
        assert_unavailable(
            read(&f.archive, "gone.png").unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
        assert_unavailable(
            read(&f.archive, "found.png").unwrap_err(),
            &f.archive,
            UnavailableCause::Vanished,
        );
    }

    #[test]
    fn missing_history_wiring_preserves_the_failure_as_a_typed_error() {
        let f = Fixture::new(false);
        let unknown = RootName::require("ghost").unwrap();
        assert!(matches!(f.facade.git_enabled(&ANON, &unknown),
            Err(ServiceError::Internal(cause))
                if cause.to_string() == "no history provider for root 'ghost': a per-root lookup ran on an unregistered root"));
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
        f.facade.current_index = Box::new(|| panic!("denied read loaded the index"));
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
            SqliteAuditRepository::new(f.db)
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
        f.facade.current_index = Box::new({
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
        let snapshot = snapshot(vec![loser.clone()]);
        let expected_html = snapshot.render_html(&loser);
        f.pages.store(snapshot);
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
                .html,
            expected_html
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
        f.facade.current_index = Box::new(|| panic!("denied read loaded the index"));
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
            Arc::new(SqliteIdMapRepository::new(Arc::clone(&f.db))),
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
        f.facade.current_index = Box::new({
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
            Arc::new(SqliteIdMapRepository::new(Arc::clone(&f.db))),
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
            Arc::new(SqliteIdMapRepository::new(Arc::clone(&f.db))),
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
        f.facade.current_index = Box::new({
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
