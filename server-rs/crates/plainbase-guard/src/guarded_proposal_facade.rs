//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/GuardedProposalFacade.kt`.

use std::{fmt, sync::Arc};

use indexmap::IndexMap;
use plainbase_domain::content::{ContentPathPolicy, DiagramAsset, allows_rooted_file};
use plainbase_domain::page::ProposalId;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::{
    RootAvailability, RootName, RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, AmbiguousPageId, Create, CurrentIndex, Edit, FrontmatterPatcher, IdProvider,
    IdResolution, PageRootResolver, PatchResult, PolicyService, ProposalApprover,
    ProposalAuthorLabeler, ProposalCommandResource, ProposalGuard, ProposalService,
    ProposalSummaryView, ProposalView, ProposeCommand, ProposeOutcome, ProposedChange,
    RejectOutcome, RootStatus, RootUnavailable, RootedResource, ServiceError, WriteClass,
};

const STANDALONE_DIAGRAM_MESSAGE: &str =
    "standalone Mermaid diagram document writes are unsupported";

/// Inputs for the guarded proposal surface.
pub struct GuardedProposalFacadePorts {
    pub policy: Arc<PolicyService>,
    pub proposals: Arc<ProposalService>,
    pub labeler: Arc<ProposalAuthorLabeler>,
    pub id_provider: Arc<dyn IdProvider>,
    /// Gives the facade its own snapshot source so it can gate and select an edit target using one snapshot.
    pub current_index: CurrentIndex,
    pub resolver: Arc<PageRootResolver>,
    pub availability: Arc<RootAvailability>,
    /// Shares the absence decision used by the read and write surfaces.
    pub absence: Arc<AbsenceClassifier>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for GuardedProposalFacadePorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedProposalFacadePorts")
            .finish_non_exhaustive()
    }
}

/// Keeps policy, proposal persistence and author lookup behind the grant checks.
/// Denials and serving failures remain distinct for the transport. Unexpected errors keep their
/// causes for logs, and the transport returns a generic client message.
pub struct GuardedProposalFacade {
    ports: GuardedProposalFacadePorts,
    patcher: FrontmatterPatcher,
}

impl fmt::Debug for GuardedProposalFacade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedProposalFacade")
            .finish_non_exhaustive()
    }
}

impl GuardedProposalFacade {
    /// Wires the proposal service to the shared root authority and published index.
    pub fn new(ports: GuardedProposalFacadePorts) -> Self {
        Self {
            ports,
            patcher: FrontmatterPatcher::default(),
        }
    }

    /// Checks the matching write policy before resolving the durable author label.
    pub fn propose(
        &self,
        principal: &Principal,
        command: ProposeCommand,
    ) -> Result<ProposeOutcome, ServiceError> {
        match command {
            ProposeCommand::Edit(command) => self.propose_edit(principal, command),
            ProposeCommand::Create(command) => self.propose_create(principal, command),
        }
    }

    fn propose_edit(
        &self,
        principal: &Principal,
        command: Edit,
    ) -> Result<ProposeOutcome, ServiceError> {
        let snapshot = (self.ports.current_index)();
        let id = command.page_id;
        // A pin must still bind the id durably. A bare edit also derives ownership from the id map.
        // Resolve only to name the root for the first authorization and audit. The gate runs before
        // disclosing the resolution or root health, and denies read-only roots at propose time.
        let resolution = match &command.root {
            Some(pin) => self.ports.resolver.resolve_pinned(pin, id)?,
            None => self.ports.resolver.resolve(id)?,
        };
        let grant = self.ports.policy.check_edit(
            principal,
            WriteClass::PageEdit,
            &RootedResource {
                root: match &resolution {
                    IdResolution::One { root } => Some(root.clone()),
                    _ => None,
                },
                resource: ProposalCommandResource::PROPOSE.to_owned(),
            },
        )?;
        let root = match resolution {
            IdResolution::One { root } => root,
            IdResolution::Ambiguous {
                candidates,
                has_retired_candidate,
            } => {
                // A bare proposal for an id held by several roots fails closed with a 409.
                return Err(AmbiguousPageId {
                    id,
                    candidates,
                    has_retired_candidate,
                }
                .into());
            }
            // Skip the service so it cannot re-resolve a target the gate never saw.
            // Propose has no page_deleted outcome, so retired ids and rejected pins return stale base.
            IdResolution::None => return Ok(ProposeOutcome::StaleBase),
        };
        self.require_available(&root)?;
        // A live binding with no readable snapshot entry needs a retry when the bytes return.
        self.ports
            .absence
            .require_verified_absence(&root, id, &snapshot)?;
        let Some(page) = snapshot.page_at(&RootedPageId { root, id }) else {
            return Ok(ProposeOutcome::StaleBase);
        };
        // Pass the gated target from this same snapshot. A fresh lookup after a rebuild could
        // file against a path or a root the caller was never authorized to use.
        self.ports.proposals.propose_edit(
            &grant,
            id,
            RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            },
            &command.base_hash,
            command.client_target_path.as_ref(),
            ProposedChange {
                proposed_content: command.proposed_content,
                rationale: command.rationale,
                author: self.ports.labeler.resolve(principal)?,
            },
        )
    }

    fn propose_create(
        &self,
        principal: &Principal,
        command: Create,
    ) -> Result<ProposeOutcome, ServiceError> {
        // The command parser has validated the declared root. Audit it before minting an id,
        // patching content, or looking up the author, so denied requests do none of that work.
        let grant = self.ports.policy.check_create(
            principal,
            WriteClass::PageCreate,
            &RootedResource {
                root: Some(command.root.clone()),
                resource: ProposalCommandResource::PROPOSE.to_owned(),
            },
        )?;
        self.require_available(&command.root)?;
        if DiagramAsset::is_standalone(&command.target_path) {
            return Ok(ProposeOutcome::InvalidRequest {
                message: STANDALONE_DIAGRAM_MESSAGE.to_owned(),
            });
        }
        let target = RootedPath {
            root: command.root,
            path: command.target_path,
        };
        if !allows_rooted_file(&self.ports.policies, &target) {
            return Ok(ProposeOutcome::InvalidRequest {
                message: "target_path is excluded by the root content policy.".to_owned(),
            });
        }
        let (page_id, proposed_content) = match command.page_id {
            // A downgraded create already baked in its server-minted id. Preserve the blob exactly.
            Some(id) => (id, command.proposed_content),
            None => {
                // The server owns identity. The patcher splices just the id into the supplied
                // document, leaving title, slug, line endings and body bytes intact.
                let minted = self.ports.id_provider.next();
                match self.patcher.patch(&command.proposed_content, minted) {
                    PatchResult::Patched { bytes } => (minted, bytes),
                    PatchResult::AlreadyPresent => {
                        // Reject caller-supplied ids because the server is the sole identity authority.
                        return Ok(ProposeOutcome::InvalidCreateContent {
                            message: "a create proposal must not supply its own frontmatter id; the server mints it"
                                .to_owned(),
                        });
                    }
                    PatchResult::Refused { message, .. } => {
                        // Pass the patcher's stable rule string through to the client.
                        return Ok(ProposeOutcome::InvalidCreateContent { message });
                    }
                }
            }
        };
        self.ports.proposals.propose_create(
            &grant,
            page_id,
            target,
            ProposedChange {
                proposed_content,
                rationale: command.rationale,
                author: self.ports.labeler.resolve(principal)?,
            },
        )
    }

    /// Authorizes the reviewer before looking up the proposal or its eligibility.
    pub fn reject(
        &self,
        principal: &Principal,
        id: ProposalId,
        comment: Option<&str>,
    ) -> Result<RejectOutcome, ServiceError> {
        let grant = self
            .ports
            .policy
            .check_approve(principal, &ProposalCommandResource::approve(id))?;
        let Some(row) = self.ports.proposals.guard_of(id)? else {
            return Ok(RejectOutcome::NotFound);
        };
        if !self.allows_proposal(&row)? {
            return Ok(RejectOutcome::NotFound);
        }
        // A rejection only changes proposal state, so an unavailable root does not block it.
        let author = self.ports.labeler.resolve(principal)?;
        let approver = ProposalApprover {
            issuer: author.issuer,
            external_id: author.external_id,
            label: author.label,
        };
        self.ports.proposals.reject(&grant, id, &approver, comment)
    }

    fn require_available(&self, root: &RootName) -> Result<(), ServiceError> {
        // Read status and its cause from one snapshot so an availability update cannot split them.
        let snapshot = self.ports.availability.current();
        let reason = match self.ports.resolver.status_of(root, &snapshot) {
            RootStatus::Available => return Ok(()),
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

    /// Lists eligible proposals in repository order, with live drift information.
    pub fn list(&self, principal: &Principal) -> Result<Vec<ProposalSummaryView>, ServiceError> {
        self.ports
            .policy
            .check_read(principal, ProposalCommandResource::LIST)?;
        self.ports.proposals.list(&|row| self.allows_proposal(row))
    }

    /// Returns a proposal only after the read gate and its content-scope check pass.
    pub fn get(
        &self,
        principal: &Principal,
        id: ProposalId,
    ) -> Result<Option<ProposalView>, ServiceError> {
        self.ports
            .policy
            .check_read(principal, &ProposalCommandResource::detail(id))?;
        self.ports
            .proposals
            .get(id, &|row| self.allows_proposal(row))
    }

    // Missing policy hides a proposal without rewriting it. A restored root and policy can make
    // it visible again.
    #[must_use = "proposal eligibility must be checked before disclosure or rejection"]
    fn allows_proposal(&self, row: &ProposalGuard) -> Result<bool, ServiceError> {
        self.ports.resolver.proposal_eligible(row)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use arc_swap::ArcSwap;
    use plainbase_domain::content::{
        CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
        TreePath, WatchCallbacks, WatchHandle,
    };
    use plainbase_domain::kt::SystemClock;
    use plainbase_domain::page::{Frontmatter, IndexedPage, PageId, PageIndex, RootSection};
    use plainbase_domain::principal::{EditGrant, Human};
    use plainbase_domain::repository::{
        AuditRepository, IdMapRepository, ProposalRepository, ProposalStatus, Supersession,
    };
    use plainbase_domain::root::{
        HistoryMode, Root, RootBackend, RootRegistry, RootStoreEntry, RootStores,
    };
    use plainbase_domain::service::{
        Action, CitationFactory, DenyReason, RootStoreError, UuidV7IdProvider,
        UuidV7ProposalIdProvider,
    };
    use plainbase_store::sqldelight::{
        AppDb, DatabaseFactory, SqlDelightApiTokenRepository, SqlDelightAuditRepository,
        SqlDelightIdMapRepository, SqlDelightProposalRepository, SqlDelightRoleRepository,
        SqlDelightUserRepository,
    };

    use crate::IndexProposalBaseReader;

    use super::*;

    const ANON: Principal = Principal::Anonymous;
    const BASE: &[u8] = b"# Current body\n";
    const INDEXED_BODY: &str = "# Previously indexed body\n";
    const RAW_IO_CAUSE: &str = "read failed at /private/content/guide.md";

    struct ReadOnlyStore;

    impl ContentStore for ReadOnlyStore {
        fn available(&self) -> Result<bool, RootStoreError> {
            panic!("proposal unexpectedly probed the store")
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            panic!("proposal unexpectedly scanned the store")
        }

        fn read(&self, _: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            panic!("proposal skipped the classified read")
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            match path.name() {
                "guide.md" => Ok(StoreRead::Bytes(BASE.to_vec())),
                "unreadable.md" => Err(RootStoreError::Io(std::io::Error::other(RAW_IO_CAUSE))),
                _ => Ok(StoreRead::NoBytes),
            }
        }

        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("proposal unexpectedly listed content")
        }

        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("proposal unexpectedly checked content stat")
        }

        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            panic!("proposal wrote content")
        }

        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            panic!("proposal replaced content")
        }

        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("proposal created content")
        }

        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("proposal wrote an asset")
        }

        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            panic!("proposal unexpectedly watched content")
        }
    }

    struct Fixture {
        facade: GuardedProposalFacade,
        pages: Arc<ArcSwap<PageIndex>>,
        id_map: Arc<dyn IdMapRepository>,
        registry: Arc<RootRegistry>,
        rows: Arc<SqlDelightProposalRepository>,
        audit: Arc<SqlDelightAuditRepository>,
        mints: Arc<AtomicUsize>,
    }

    impl Fixture {
        fn new(enforced: bool) -> Self {
            let db = Arc::new(DatabaseFactory::create_in_memory_driver().unwrap());
            let clock = Arc::new(SystemClock);
            let id_map: Arc<dyn IdMapRepository> =
                Arc::new(SqlDelightIdMapRepository::new(Arc::clone(&db)));
            let rows = Arc::new(SqlDelightProposalRepository::new(Arc::clone(&db)));
            let tokens = Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(&db)));
            let audit = Arc::new(SqlDelightAuditRepository::new(Arc::clone(&db)));
            let registry = Arc::new(
                RootRegistry::of(vec![
                    root(RootName::PRIMARY, true),
                    root(archive(), true),
                    root(read_only(), false),
                ])
                .unwrap(),
            );
            let policies = registry
                .roots()
                .iter()
                .map(|root| (root.name.clone(), Arc::new(ContentPathPolicy::legacy())))
                .collect::<IndexMap<_, _>>();
            let availability = Arc::new(RootAvailability::new(clock.clone()));
            let resolver = Arc::new(PageRootResolver::new(
                Arc::clone(&id_map),
                Arc::clone(&registry),
                policies.clone(),
            ));
            let absence = Arc::new(AbsenceClassifier::new(
                Arc::clone(&id_map),
                policies.clone(),
            ));
            let pages = Arc::new(ArcSwap::new(PageIndex::empty()));
            let stores = Arc::new(RootStores::new(
                policies
                    .keys()
                    .cloned()
                    .map(|root| {
                        (
                            root,
                            RootStoreEntry {
                                store: Arc::new(ReadOnlyStore),
                                manifests: None,
                            },
                        )
                    })
                    .collect(),
            ));
            let index = Arc::clone(&pages);
            let reader = IndexProposalBaseReader::new(
                Box::new(move || index.load_full()),
                stores,
                Arc::clone(&absence),
                policies.clone(),
            );
            let proposal_resolver = Arc::clone(&resolver);
            let serving = Arc::clone(&availability);
            let eligibility = Arc::clone(&resolver);
            let proposals = Arc::new(ProposalService::new(
                rows.clone(),
                CitationFactory,
                Arc::new(reader),
                Arc::new(UuidV7ProposalIdProvider),
                clock.clone(),
                Box::new(move |root| proposal_resolver.status_of(root, &serving.current())),
                Box::new(move |row| eligibility.proposal_eligible(row)),
            ));
            let policy_registry = Arc::clone(&registry);
            let policy = Arc::new(
                PolicyService::new(
                    Arc::new(SqlDelightRoleRepository::new(Arc::clone(&db))),
                    tokens.clone(),
                    audit.clone(),
                    Arc::new(UuidV7IdProvider),
                    clock,
                    enforced,
                    |_| true,
                )
                .with_editable_of(move |root| {
                    policy_registry
                        .by_name(root)
                        .is_some_and(|root| root.editable)
                }),
            );
            let mints = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&mints);
            let index = Arc::clone(&pages);
            let facade = GuardedProposalFacade::new(GuardedProposalFacadePorts {
                policy,
                proposals,
                labeler: Arc::new(ProposalAuthorLabeler::new(
                    tokens,
                    Arc::new(SqlDelightUserRepository::new(db)),
                )),
                id_provider: Arc::new(move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    page_id()
                }),
                current_index: Box::new(move || index.load_full()),
                resolver,
                availability,
                absence,
                policies,
            });
            Self {
                facade,
                pages,
                id_map,
                registry,
                rows,
                audit,
                mints,
            }
        }

        fn bind(&self, root: RootName, path: &str) {
            self.id_map
                .bind(
                    &RootedPath {
                        root,
                        path: tree_path(path),
                    },
                    page_id(),
                    true,
                    &Supersession::none(),
                )
                .unwrap();
        }
    }

    fn tree_path(path: &str) -> TreePath {
        TreePath::require(path).unwrap()
    }

    fn page_id() -> PageId {
        PageId::require("018f60f0-d80c-7461-8cc0-f51a0fcd2f41").unwrap()
    }

    fn archive() -> RootName {
        RootName::require("archive").unwrap()
    }

    fn read_only() -> RootName {
        RootName::require("read-only").unwrap()
    }

    fn root(name: RootName, editable: bool) -> Root {
        Root::new(
            name,
            RootBackend::Local {
                path: "/unused".into(),
            },
            editable,
            HistoryMode::Off,
        )
    }

    fn section(root: RootName, path: &str) -> RootSection {
        RootSection {
            root: root.clone(),
            pages: vec![Arc::new(IndexedPage {
                root,
                id: page_id(),
                path: tree_path(path),
                slug: "guide".into(),
                url_path: Some(tree_path("guide")),
                title: "Guide".into(),
                frontmatter: Frontmatter::empty(),
                materialized: true,
                content_hash: CitationFactory.content_hash(INDEXED_BODY.as_bytes()),
                markdown: INDEXED_BODY.into(),
                commit: None,
                html: String::new(),
                headings: Vec::new(),
                links: Vec::new(),
                sections: Vec::new(),
            })],
            folders: Vec::new(),
            assets: Default::default(),
        }
    }

    fn create(path: &str, content: &[u8], id: Option<PageId>) -> ProposeCommand {
        ProposeCommand::Create(Create {
            root: RootName::PRIMARY,
            target_path: tree_path(path),
            proposed_content: content.to_vec(),
            rationale: "Review this addition".into(),
            page_id: id,
        })
    }

    fn edit(root: Option<RootName>, client_path: Option<&str>) -> ProposeCommand {
        ProposeCommand::Edit(Edit {
            page_id: page_id(),
            base_hash: CitationFactory.content_hash(BASE),
            client_target_path: client_path.map(tree_path),
            proposed_content: b"# New body\n".to_vec(),
            rationale: "Review this change".into(),
            root,
        })
    }

    fn created_id(outcome: ProposeOutcome) -> ProposalId {
        let ProposeOutcome::Created { id, .. } = outcome else {
            panic!("expected a created proposal, got {outcome:?}");
        };
        id
    }

    #[test]
    fn standalone_mermaid_cannot_reserve_content() {
        let f = Fixture::new(false);
        let outcome = f
            .facade
            .propose(&ANON, create("diagrams/flow.mmd", b"graph LR\n", None))
            .unwrap();
        assert_eq!(
            outcome,
            ProposeOutcome::InvalidRequest {
                message: "standalone Mermaid diagram document writes are unsupported".into(),
            }
        );
        assert_eq!(
            f.facade
                .propose(&ANON, create(".hidden/flow.mmd", b"graph LR\n", None))
                .unwrap(),
            ProposeOutcome::InvalidRequest {
                message: "standalone Mermaid diagram document writes are unsupported".into(),
            }
        );
        assert!(f.rows.all().unwrap().is_empty());
        assert_eq!(f.mints.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn create_patches_only_the_minted_id_and_keeps_prebaked_bytes() {
        let f = Fixture::new(false);
        let frontmatter_and_body = "title: Keep this\r\nslug: keep-this\r\n---\r\n# Café\r\n";
        let original = format!("---\r\n{frontmatter_and_body}");
        let id = created_id(
            f.facade
                .propose(&ANON, create("new.md", original.as_bytes(), None))
                .unwrap(),
        );
        let row = f.rows.find_by_id(id).unwrap().unwrap();
        let baked = format!("---\r\nid: {}\r\n{frontmatter_and_body}", page_id());
        assert_eq!(row.proposed_content, baked.as_bytes());
        assert_eq!(row.page_id, Some(page_id()));
        assert_eq!(row.root, RootName::PRIMARY);
        assert_eq!(row.target_path, tree_path("new.md"));
        assert_eq!(row.author_label, "anonymous");

        let id = created_id(
            f.facade
                .propose(&ANON, create("baked.md", baked.as_bytes(), Some(page_id())))
                .unwrap(),
        );
        let row = f.rows.find_by_id(id).unwrap().unwrap();
        assert_eq!(row.proposed_content, baked.as_bytes());
        assert_eq!(row.page_id, Some(page_id()));
        assert_eq!(f.mints.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn create_refuses_excluded_paths_and_invalid_identity_without_a_row() {
        let f = Fixture::new(false);
        assert_eq!(
            f.facade
                .propose(&ANON, create(".hidden/new.md", b"# New\n", None))
                .unwrap(),
            ProposeOutcome::InvalidRequest {
                message: "target_path is excluded by the root content policy.".into()
            }
        );
        assert_eq!(f.mints.load(Ordering::Relaxed), 0);
        let with_id = format!("---\nid: {}\n---\n# New\n", page_id());
        assert_eq!(
            f.facade
                .propose(&ANON, create("new.md", with_id.as_bytes(), None))
                .unwrap(),
            ProposeOutcome::InvalidCreateContent {
                message:
                    "a create proposal must not supply its own frontmatter id; the server mints it"
                        .into(),
            }
        );
        assert_eq!(
            f.facade
                .propose(&ANON, create("new.md", b"---\ninvalid: \xff\n---\n", None))
                .unwrap(),
            ProposeOutcome::InvalidCreateContent {
                message: "frontmatter block is not valid UTF-8".into()
            }
        );
        assert!(f.rows.all().unwrap().is_empty());
    }

    #[test]
    fn edit_checks_durable_ties_and_keeps_the_pinned_snapshot_target() {
        let mut f = Fixture::new(false);
        f.bind(RootName::PRIMARY, "other.md");
        f.bind(archive(), "guide.md");
        f.pages.store(Arc::new(
            PageIndex::new(vec![
                section(RootName::PRIMARY, "other.md"),
                section(archive(), "guide.md"),
            ])
            .unwrap(),
        ));

        assert!(matches!(f.facade.propose(&ANON, edit(None, None)),
            Err(ServiceError::AmbiguousPageId(error)) if error.id == page_id() && error.candidates.len() == 2));
        assert_eq!(
            f.facade
                .propose(&ANON, edit(Some(read_only()), None))
                .unwrap(),
            ProposeOutcome::StaleBase
        );
        assert_eq!(f.facade.propose(&ANON, edit(Some(archive()), Some("other.md"))).unwrap(),
            ProposeOutcome::InvalidRequest {
                message: "target_path disagrees with the page_id-resolved path; the server resolves the path from page_id.".into(),
            });
        let ProposeCommand::Edit(mut stale) = edit(Some(archive()), Some("guide.md")) else {
            panic!("fixture did not supply an edit");
        };
        stale.base_hash = CitationFactory.content_hash(INDEXED_BODY.as_bytes());
        assert_eq!(
            f.facade
                .propose(&ANON, ProposeCommand::Edit(stale))
                .unwrap(),
            ProposeOutcome::StaleBase
        );
        assert!(f.rows.all().unwrap().is_empty());

        let next = Arc::new(PageIndex::new(vec![section(archive(), "moved.md")]).unwrap());
        let pages = Arc::clone(&f.pages);
        f.facade.ports.current_index = Box::new(move || pages.swap(Arc::clone(&next)));
        let id = created_id(
            f.facade
                .propose(&ANON, edit(Some(archive()), Some("guide.md")))
                .unwrap(),
        );
        let row = f.rows.find_by_id(id).unwrap().unwrap();
        assert_eq!(row.root, archive());
        assert_eq!(row.target_path, tree_path("guide.md"));
        assert_eq!(row.proposed_content, b"# New body\n");
        assert!(f.facade.get(&ANON, id).unwrap().unwrap().base_drifted);
        let summaries = f.facade.list(&ANON).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].row.id, id);
        assert!(summaries[0].base_drifted);
        let audit = f.audit.recent(10).unwrap();
        assert_eq!(audit.len(), 5);
        assert_eq!(
            audit
                .iter()
                .filter(|entry| entry.resource == "archive:proposal")
                .count(),
            3
        );
        assert_eq!(
            audit
                .iter()
                .filter(|entry| entry.resource == "proposal")
                .count(),
            2
        );
    }

    #[test]
    fn edit_distinguishes_unwitnessed_bytes_root_health_and_diagnostic_errors() {
        let f = Fixture::new(false);
        f.bind(RootName::PRIMARY, "unreadable.md");
        assert!(matches!(f.facade.propose(&ANON, edit(None, None)),
            Err(ServiceError::AbsenceUnverified(error)) if error.root == RootName::PRIMARY && error.subject == page_id().value()));

        f.pages.store(Arc::new(
            PageIndex::new(vec![section(RootName::PRIMARY, "unreadable.md")]).unwrap(),
        ));
        // A diagnostic source takes the generic transport error path, not a client-facing refusal.
        assert!(matches!(f.facade.propose(&ANON, edit(None, None)),
            Err(ServiceError::Internal(source)) if source.to_string() == RAW_IO_CAUSE));

        f.facade
            .ports
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::WatcherFailed);
        assert!(matches!(f.facade.propose(&ANON, edit(None, None)),
            Err(ServiceError::RootUnavailable(error)) if error.root == RootName::PRIMARY && error.reason == UnavailableCause::WatcherFailed));
        assert!(f.rows.all().unwrap().is_empty());
    }

    #[test]
    fn authorization_precedes_author_lookup_and_proposal_disclosure() {
        let mut f = Fixture::new(true);
        let unavailable_labels = Arc::new(AppDb::new(
            || Err(rusqlite::Error::InvalidQuery),
            std::time::Duration::ZERO,
        ));
        f.facade.ports.labeler = Arc::new(ProposalAuthorLabeler::new(
            Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(
                &unavailable_labels,
            ))),
            Arc::new(SqlDelightUserRepository::new(unavailable_labels)),
        ));
        let reader = Principal::Human(Human {
            issuer: "builtin".into(),
            external_id: "unprivileged".into(),
        });
        f.bind(RootName::PRIMARY, "guide.md");
        f.pages.store(Arc::new(
            PageIndex::new(vec![section(RootName::PRIMARY, "guide.md")]).unwrap(),
        ));
        let id = ProposalId::require("0190a000-0000-4000-8000-000000000001").unwrap();

        assert!(
            matches!(f.facade.propose(&reader, edit(None, None)), Err(ServiceError::Denied(denied))
            if denied.action == Action::Edit && denied.resource == "docs:proposal")
        );
        assert!(
            matches!(f.facade.propose(&reader, create("new.md", b"# New\n", None)), Err(ServiceError::Denied(denied))
            if denied.action == Action::Create && denied.resource == "docs:proposal")
        );
        assert!(
            matches!(f.facade.list(&reader), Err(ServiceError::Denied(denied))
            if denied.action == Action::Read && denied.resource == "proposal:list")
        );
        assert!(
            matches!(f.facade.get(&reader, id), Err(ServiceError::Denied(denied))
            if denied.action == Action::Read && denied.resource == ProposalCommandResource::detail(id))
        );
        assert!(
            matches!(f.facade.reject(&reader, id, None), Err(ServiceError::Denied(denied))
            if denied.action == Action::Approve && denied.resource == ProposalCommandResource::approve(id))
        );
        assert_eq!(f.mints.load(Ordering::Relaxed), 0);
        assert!(f.rows.all().unwrap().is_empty());
        let audit = f.audit.recent(10).unwrap();
        // Read decisions do not write audit rows. Each denied mutation writes one.
        assert_eq!(audit.len(), 3);
        assert!(audit.iter().all(|entry| entry.decision == "denied"));
    }

    #[test]
    fn editability_denial_precedes_availability() {
        let f = Fixture::new(false);
        f.bind(read_only(), "guide.md");
        f.facade
            .ports
            .availability
            .mark_unavailable(&read_only(), UnavailableCause::Vanished);
        let mut create = Create {
            root: read_only(),
            target_path: tree_path("new.md"),
            proposed_content: b"# New\n".to_vec(),
            rationale: "New page".into(),
            page_id: None,
        };
        assert!(matches!(f.facade.propose(&ANON, edit(None, None)),
            Err(ServiceError::Denied(error)) if error.reason == DenyReason::RootNotEditable && error.resource == "read-only:proposal"));
        assert!(
            matches!(f.facade.propose(&ANON, ProposeCommand::Create(create.clone())),
            Err(ServiceError::Denied(error)) if error.reason == DenyReason::RootNotEditable && error.resource == "read-only:proposal")
        );
        create.root = RootName::PRIMARY;
        f.facade
            .ports
            .availability
            .mark_unavailable(&create.root, UnavailableCause::Vanished);
        assert!(
            matches!(f.facade.propose(&ANON, ProposeCommand::Create(create)),
            Err(ServiceError::RootUnavailable(error)) if error.reason == UnavailableCause::Vanished)
        );
        let outcome = f
            .facade
            .propose(&ANON, self::create("flow.mmd", b"graph LR\n", None));
        assert!(
            matches!(&outcome, Err(ServiceError::RootUnavailable(error))
                if error.root == RootName::PRIMARY && error.reason == UnavailableCause::Vanished),
            "expected RootUnavailable, got {outcome:?}"
        );
        assert_eq!(f.mints.load(Ordering::Relaxed), 0);
        assert!(f.rows.all().unwrap().is_empty());
    }

    #[test]
    fn missing_policy_hides_rows_and_reject_only_updates_an_eligible_pending_row() {
        let mut f = Fixture::new(false);
        let id = created_id(
            f.facade
                .propose(&ANON, create("new.md", b"# New\n", None))
                .unwrap(),
        );
        let resolver = Arc::clone(&f.facade.ports.resolver);
        f.facade.ports.resolver = Arc::new(PageRootResolver::new(
            Arc::clone(&f.id_map),
            Arc::clone(&f.registry),
            IndexMap::new(),
        ));

        assert!(f.facade.list(&ANON).unwrap().is_empty());
        assert!(f.facade.get(&ANON, id).unwrap().is_none());
        assert!(matches!(
            f.facade.reject(&ANON, id, None).unwrap(),
            RejectOutcome::NotFound
        ));
        assert_eq!(
            f.rows.find_by_id(id).unwrap().unwrap().status,
            ProposalStatus::Pending
        );

        f.facade.ports.resolver = resolver;
        f.facade
            .ports
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);
        assert_eq!(f.facade.list(&ANON).unwrap()[0].row.id, id);
        let reviewer = Principal::Human(Human {
            issuer: "proxy".into(),
            external_id: "reviewer".into(),
        });
        let RejectOutcome::Rejected { view } =
            f.facade.reject(&reviewer, id, Some("revise it")).unwrap()
        else {
            panic!("eligible pending proposal was not rejected");
        };
        assert_eq!(view.row.status, ProposalStatus::Rejected);
        assert_eq!(view.row.decision_comment.as_deref(), Some("revise it"));
        assert_eq!(view.row.approver_issuer.as_deref(), Some("proxy"));
        assert_eq!(view.row.approver_external_id.as_deref(), Some("reviewer"));
        assert_eq!(
            view.row.proposed_content,
            format!("---\nid: {}\n---\n# New\n", page_id()).as_bytes()
        );
        assert!(!view.base_drifted);
        assert!(matches!(
            f.facade.reject(&reviewer, id, None).unwrap(),
            RejectOutcome::NotPending
        ));
        assert_eq!(
            f.facade
                .get(&ANON, id)
                .unwrap()
                .unwrap()
                .row
                .decision_comment
                .as_deref(),
            Some("revise it")
        );
    }
}
