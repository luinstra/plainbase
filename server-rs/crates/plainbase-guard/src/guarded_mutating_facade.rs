//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/GuardedMutatingFacade.kt`.

use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use indexmap::IndexMap;
use plainbase_domain::content::{
    ContentPathPolicy, ContentRead, ContentStore, CreateResult, DiagramAsset, TreePath,
    allows_root_file,
};
use plainbase_domain::history::CommitIdentity;
use plainbase_domain::kt::error_chain;
use plainbase_domain::model::{Conflict, WriteOutcome};
use plainbase_domain::page::{IndexedPage, PageId, PageIndex};
use plainbase_domain::principal::{EditGrant, Principal};
use plainbase_domain::repository::AgentMode;
use plainbase_domain::root::{
    RootAvailability, RootName, RootStores, RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, AbsenceUnverified, AgentWriteDecision, AmbiguousPageId, AssetWriteOutcome,
    CommitGlob, Create, CreateIntent, CreateOutcome, Edit, FrontmatterPatcher, IdResolution,
    IndexBuilder, MutatingFacade, PageRootResolver, PolicyService, ProposalAuthorLabeler,
    ProposalFacade, ProposeCommand, ProposeOutcome, ReindexResult, ResolvedClaimants, RootStatus,
    RootUnavailable, RootedResource, SaveRequest, SaveResult, ServiceError, WriteClass,
    WriteIntent, WriteOrigin, WritePipeline, agent_write_decision, synthetic_email,
};
use plainbase_protocol::WriteConflictReason;

/// The stable, single-line rationale persisted for an automatically downgraded save or create.
const DEGRADE_RATIONALE: &str = "Auto-degraded: an agent direct commit fell outside agentDirectCommit.globs and was filed as a proposal for review.";

/// Resolves the guarded proposal facade at request time so the two facades can refer to each other.
pub type ProposalFacadeLookup = Box<dyn Fn() -> Option<Arc<dyn ProposalFacade>> + Send + Sync>;

/// Inputs for the guarded mutation surface.
pub struct GuardedMutatingFacadePorts {
    pub policy: Arc<PolicyService>,
    pub write_pipeline: Arc<WritePipeline>,
    pub index_builder: Arc<IndexBuilder>,
    /// Looks up the authorized page's backing store for asset writes.
    pub stores: Arc<RootStores>,
    pub availability: Arc<RootAvailability>,
    /// Owns durable claimant and root status decisions for reads and writes.
    pub resolver: Arc<PageRootResolver>,
    /// Shares the read-side rule for distinguishing proven absence from unavailable bytes.
    pub absence: Arc<AbsenceClassifier>,
    pub proposals: ProposalFacadeLookup,
    /// Each glob grants direct commits only for paths in the root that declared it.
    pub agent_direct_commit_globs: Vec<CommitGlob>,
    /// Needed when a direct agent commit must be attributed in Git.
    pub proposal_labeler: Option<Arc<ProposalAuthorLabeler>>,
    /// Content eligibility for the root named by a mutation.
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for GuardedMutatingFacadePorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedMutatingFacadePorts")
            .finish_non_exhaustive()
    }
}

/// Keeps raw mutators private and passes only audited grants to them.
/// Root selection derives the resource for the gate. The gate runs before any result can disclose
/// page existence or root health, and before any write can reach the pipeline.
pub struct GuardedMutatingFacade {
    ports: GuardedMutatingFacadePorts,
    reindex_in_flight: AtomicBool,
}

impl fmt::Debug for GuardedMutatingFacade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedMutatingFacade")
            .finish_non_exhaustive()
    }
}

impl GuardedMutatingFacade {
    /// Wires the write pipeline, root authority, and guarded proposal lookup.
    pub fn new(ports: GuardedMutatingFacadePorts) -> Self {
        Self {
            ports,
            reindex_in_flight: AtomicBool::new(false),
        }
    }

    /// Saves to the durable owner or validated pin, or files a guarded proposal for an agent PUT.
    pub fn save(
        &self,
        principal: &Principal,
        request: SaveRequest,
    ) -> Result<SaveResult, ServiceError> {
        // The server-set origin lets proposal apply take the direct path even when an agent
        // approves in open mode. It must not file a second proposal for an already reviewed edit.
        let agent_put = matches!(principal, Principal::Agent(_))
            && request.origin != WriteOrigin::ProposalApply;
        // This lookup has no audit effect. An agent PUT audits only its selected branch:
        // the page gate for a direct commit or a miss, and the proposal gate for a downgrade.
        let mode = if agent_put {
            self.ports.policy.agent_mode_for(principal)?
        } else {
            None
        };

        // Use one published snapshot for the page used by both the decision and the pipeline.
        let snapshot = self.ports.index_builder.current();
        let page_id = request.page_id;
        // Returning a 404 from root resolution before the gate would turn the anonymous 401
        // into an existence oracle and drop the denied audit row.
        let (resolution, claims) = match &request.expected_root {
            // A pin names the already selected root. It still has to bind the id durably:
            // re-resolving here could send an approved edit to an unreviewed repository.
            Some(root) => (self.ports.resolver.resolve_pinned(root, page_id)?, None),
            None => {
                // Keep the tombstone decision on the same durable read as ownership. A reclaim
                // between separate reads could otherwise turn a proven deletion into a 404.
                let claims = self.ports.resolver.claimants(page_id)?;
                (claims.resolution(), Some(claims))
            }
        };

        let root = match resolution {
            IdResolution::One { root } => root,
            IdResolution::Ambiguous {
                candidates,
                has_retired_candidate,
            } => {
                self.check_page_edit(principal, page_id, None)?;
                return Err(AmbiguousPageId {
                    id: page_id,
                    candidates,
                    has_retired_candidate,
                }
                .into());
            }
            IdResolution::None => {
                // RootedResource carries authority as well as audit context. Putting a rejected
                // pin in it would change the result to a topology denial; the audit omits that pin.
                self.check_page_edit(principal, page_id, None)?;
                return Ok(gone_or_not_found(claims.as_ref()));
            }
        };
        let rooted = RootedPageId { root, id: page_id };

        if agent_put && let Some(current) = snapshot.page_at(&rooted) {
            return self.save_agent_put(principal, request, mode, current);
        }

        let grant = self.check_page_edit(principal, page_id, Some(&rooted.root))?;
        self.require_available(&rooted.root)?;
        if let Some(current) = snapshot.page_at(&rooted) {
            return self.direct_write_resolved(&grant, request, current);
        }

        // The rooted lookup cannot pick up a page carrying the same id elsewhere. An owner whose
        // bytes the snapshot lacks may still be in limbo. Only a verified absence can be reported
        // as gone, and a fresh bare claimant read can now see a concurrent unbind's tombstone.
        self.missing_snapshot_page(&rooted, &request, &snapshot)
    }

    fn check_page_edit(
        &self,
        principal: &Principal,
        page_id: PageId,
        root: Option<&RootName>,
    ) -> Result<EditGrant, ServiceError> {
        self.ports.policy.check_edit(
            principal,
            WriteClass::PageEdit,
            &RootedResource {
                root: root.cloned(),
                resource: page_id.value(),
            },
        )
    }

    fn missing_snapshot_page(
        &self,
        rooted: &RootedPageId,
        request: &SaveRequest,
        snapshot: &PageIndex,
    ) -> Result<SaveResult, ServiceError> {
        self.ports
            .absence
            .require_verified_absence(&rooted.root, rooted.id, snapshot)?;
        let claims = if request.expected_root.is_none() {
            Some(self.ports.resolver.claimants(rooted.id)?)
        } else {
            None
        };
        Ok(gone_or_not_found(claims.as_ref()))
    }

    fn save_agent_put(
        &self,
        principal: &Principal,
        mut request: SaveRequest,
        mode: Option<AgentMode>,
        current: &IndexedPage,
    ) -> Result<SaveResult, ServiceError> {
        // Match the same server-resolved path and root the pipeline would write.
        match self.decide_agent_write(mode, &current.root, &current.path) {
            AgentWriteDecision::DirectCommit { .. } => {
                let identity = self.agent_commit_identity(principal)?;
                let grant =
                    self.check_page_edit(principal, request.page_id, Some(&current.root))?;
                self.require_available(&current.root)?;
                request.author = Some(identity.clone());
                request.committer = Some(identity);
                self.direct_write_resolved(&grant, request, current)
            }
            AgentWriteDecision::DegradeToProposal { .. } => {
                self.degrade_to_proposal(principal, request, &current.root)
            }
        }
    }

    fn decide_agent_write<'path>(
        &self,
        mode: Option<AgentMode>,
        root: &RootName,
        path: &'path TreePath,
    ) -> AgentWriteDecision<'path> {
        // Missing mode may mean the token was revoked or expired. Keep the agent principal and
        // choose the guarded proposal path, which can recheck its authority without a page audit.
        mode.map_or(
            AgentWriteDecision::DegradeToProposal { target_path: path },
            |mode| agent_write_decision(mode, &self.ports.agent_direct_commit_globs, root, path),
        )
    }

    /// Resolves the snapshot label and synthetic email used for both Git identities on agent
    /// direct saves and creates so the commit and audit row attribute the same agent.
    fn agent_commit_identity(&self, principal: &Principal) -> Result<CommitIdentity, ServiceError> {
        let labeler = self.ports.proposal_labeler.as_ref().ok_or_else(|| {
            ServiceError::Internal(
                "an agent direct commit needs the ProposalAuthorLabeler for git attribution (wire it in buildGuardedApplication)"
                    .into(),
            )
        })?;
        let author = labeler.resolve(principal)?;
        Ok(CommitIdentity {
            email: synthetic_email(&author.issuer, &author.external_id),
            name: author.label,
        })
    }

    fn direct_write_resolved(
        &self,
        grant: &EditGrant,
        request: SaveRequest,
        current: &IndexedPage,
    ) -> Result<SaveResult, ServiceError> {
        // Compare the file's honored id so a duplicate or adopted page whose assigned id differs
        // can still take a body edit. Both buffers use the same lenient frontmatter grammar. The
        // honored id line is ASCII, so re-encoding the captured Markdown preserves that value.
        // Adding, changing or removing the honored id is a rename. Refuse it before the pipeline,
        // in line with the pipeline's edit classification.
        let patcher = FrontmatterPatcher::default();
        let submitted = patcher.read_id_value(&request.bytes);
        let honored = patcher.read_id_value(current.markdown.as_bytes());
        if !same_identity(submitted.as_deref(), honored.as_deref()) {
            return Ok(SaveResult::IdMismatch);
        }

        // The root and path come from the page we authorized and glob-matched, even if another
        // snapshot has since been published. Pass the pipeline's durable outcomes through intact.
        self.ports
            .write_pipeline
            .write(
                grant,
                &WriteIntent {
                    page_id: request.page_id,
                    root: current.root.clone(),
                    path: current.path.clone(),
                    base_hash: request.base_hash,
                    bytes: request.bytes,
                    author: request.author,
                    committer: request.committer,
                },
            )
            .map(SaveResult::Written)
    }

    /// Checks the serving status after the corresponding mutation gate has authorized the root.
    fn require_available(&self, root: &RootName) -> Result<(), ServiceError> {
        // An editability or policy denial takes precedence over an outage. After authorization,
        // use one availability snapshot so status and its recorded cause cannot disagree.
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
                            format!("unavailable root '{root}' has no recorded cause").into(),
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

    /// Obtains the guarded proposal entry point for downgrading saves and creates.
    fn proposal_facade(&self) -> Result<Arc<dyn ProposalFacade>, ServiceError> {
        (self.ports.proposals)().ok_or_else(|| {
            ServiceError::Internal("ProposalFacade not wired for this GuardedMutatingFacade".into())
        })
    }

    fn degrade_to_proposal(
        &self,
        principal: &Principal,
        request: SaveRequest,
        root: &RootName,
    ) -> Result<SaveResult, ServiceError> {
        // The proposal gate owns authorization, availability and authorship. Pin the root that
        // the direct write would have used and let that gate revalidate it before persisting.
        // A changed id stays in the submitted bytes for human review on this path.
        let outcome = self.proposal_facade()?.propose(
            principal,
            ProposeCommand::Edit(Edit {
                page_id: request.page_id,
                root: Some(root.clone()),
                base_hash: request.base_hash,
                client_target_path: None,
                proposed_content: request.bytes,
                rationale: DEGRADE_RATIONALE.into(),
            }),
        )?;
        match outcome {
            ProposeOutcome::Created { id, unified_diff } => Ok(SaveResult::DegradedToProposal {
                proposal_id: id,
                unified_diff,
            }),
            ProposeOutcome::StaleBase => Ok(SaveResult::DegradeStaleBase),
            // These outcomes signal a broken proposal port contract. The outer error handler
            // reports an internal failure, preserving the diagnostic for operators.
            ProposeOutcome::InvalidRequest { .. } => Err(ServiceError::Internal(
                "degrade passes no client target_path; InvalidRequest is impossible".into(),
            )),
            ProposeOutcome::InvalidCreateContent { .. } => Err(ServiceError::Internal(
                "an edit degrade files ProposeCommand.Edit; InvalidCreateContent is impossible"
                    .into(),
            )),
        }
    }

    /// Creates at the server-composed path, or files a guarded create proposal for an agent write.
    pub fn create(
        &self,
        principal: &Principal,
        mut intent: CreateIntent,
        origin: WriteOrigin,
    ) -> Result<CreateOutcome, ServiceError> {
        // An agent can approve in open mode. The server-set origin keeps reviewed content on
        // the direct path with its supplied identities, while the execution gates still apply.
        if matches!(principal, Principal::Agent(_)) && origin != WriteOrigin::ProposalApply {
            let mode = self.ports.policy.agent_mode_for(principal)?;
            // Match the server-composed path in the requested root. Only the selected branch
            // audits: the create gate below or the guarded proposal gate.
            match self.decide_agent_write(mode, &intent.root, &intent.path) {
                AgentWriteDecision::DirectCommit { .. } => {
                    let identity = self.agent_commit_identity(principal)?;
                    intent.author = Some(identity.clone());
                    intent.committer = Some(identity);
                }
                AgentWriteDecision::DegradeToProposal { .. } => {
                    return self.degrade_create_to_proposal(principal, intent);
                }
            }
        }

        // The route validates the explicitly requested root before building the intent, so
        // the create audit is always rooted. Authorize before reporting availability or refusals.
        let grant = self.ports.policy.check_create(
            principal,
            WriteClass::PageCreate,
            &RootedResource {
                root: Some(intent.root.clone()),
                resource: intent.path.value(),
            },
        )?;
        self.require_available(&intent.root)?;
        if DiagramAsset::is_standalone(&intent.path) {
            return Ok(CreateOutcome::DirectCreated(
                WriteOutcome::InvalidLocation {
                    reason: "standalone Mermaid diagram document writes are unsupported".into(),
                },
            ));
        }
        if !allows_root_file(&self.ports.policies, &intent.root, &intent.path) {
            return Ok(CreateOutcome::DirectCreated(
                WriteOutcome::InvalidLocation {
                    reason: "target_path is excluded by the root content policy.".into(),
                },
            ));
        }
        self.ports
            .write_pipeline
            .create(&grant, &intent)
            .map(CreateOutcome::DirectCreated)
    }

    fn degrade_create_to_proposal(
        &self,
        principal: &Principal,
        intent: CreateIntent,
    ) -> Result<CreateOutcome, ServiceError> {
        // Use the same gate as an explicit proposal so revoked and read-only agents are
        // rechecked there and the audit names the proposal. The intent already carries a legal
        // root and an id baked into the bytes. Pin that id so the stored row and blob agree.
        let outcome = self.proposal_facade()?.propose(
            principal,
            ProposeCommand::Create(Create {
                root: intent.root,
                target_path: intent.path,
                proposed_content: intent.bytes,
                rationale: DEGRADE_RATIONALE.into(),
                page_id: Some(intent.page_id),
            }),
        )?;
        match outcome {
            ProposeOutcome::Created { id, unified_diff } => Ok(CreateOutcome::DegradedToProposal {
                proposal_id: id,
                unified_diff,
            }),
            ProposeOutcome::InvalidCreateContent { message } => {
                Ok(CreateOutcome::InvalidContent(message))
            }
            ProposeOutcome::InvalidRequest { message } => Ok(CreateOutcome::DirectCreated(
                WriteOutcome::InvalidLocation { reason: message },
            )),
            // A create has no base to become stale. Report the bad proposal outcome to the
            // outer error handler with its diagnostic intact.
            ProposeOutcome::StaleBase => Err(ServiceError::Internal(
                "a create degrade has no base; StaleBase is impossible".into(),
            )),
        }
    }

    fn resolve_asset_page<'snapshot>(
        &self,
        resolution: IdResolution,
        page_id: PageId,
        snapshot: &'snapshot PageIndex,
    ) -> Result<Option<&'snapshot IndexedPage>, ServiceError> {
        match resolution {
            IdResolution::Ambiguous {
                candidates,
                has_retired_candidate,
            } => Err(AmbiguousPageId {
                id: page_id,
                candidates,
                has_retired_candidate,
            }
            .into()),
            // Assets have no page-content conflict payload, so even a retired id is a page miss.
            IdResolution::None => Ok(None),
            IdResolution::One { root } => {
                self.require_available(&root)?;
                // A live binding without witnessed bytes is a temporary failure, not a 404.
                self.ports
                    .absence
                    .require_verified_absence(&root, page_id, snapshot)?;
                Ok(snapshot
                    .page_at(&RootedPageId { root, id: page_id })
                    .map(Arc::as_ref))
            }
        }
    }

    fn verify_asset_page_on_disk(
        &self,
        store: &dyn ContentStore,
        target: &RootedPath,
    ) -> Result<Option<AssetWriteOutcome>, ServiceError> {
        // The indexed page can disappear before its folder does. This read runs before the
        // store's write guard, so use a classified read to distinguish a stale page from a lost
        // mount. Keep classification outside the read error arm to preserve its typed refusals.
        match self.ports.absence.read(store, target) {
            Ok(ContentRead::Bytes(_)) => Ok(None),
            Ok(ContentRead::ConfirmedAbsent) => Ok(Some(AssetWriteOutcome::PageMissing)),
            Ok(ContentRead::AbsenceUnknown) => Err(AbsenceUnverified::at(target).into()),
            Ok(ContentRead::RootDown) => Err(RootUnavailable {
                root: target.root.clone(),
                reason: UnavailableCause::Vanished,
            }
            .into()),
            Err(failure) => {
                tracing::warn!(
                    error = %error_chain(&failure),
                    "stale-page re-check failed reading '{}'; treating as unreadable",
                    target.path
                );
                Ok(Some(AssetWriteOutcome::Unreadable))
            }
        }
    }

    fn finish_asset_write(
        &self,
        root: &RootName,
        asset_path: TreePath,
        result: CreateResult,
    ) -> Result<AssetWriteOutcome, ServiceError> {
        match result {
            CreateResult::Created { new_hash } => {
                let failure = match self.rebuild_assets() {
                    Ok(Ok(_)) => None,
                    Ok(Err(failure)) => Some(error_chain(&failure)),
                    Err(payload) => {
                        let message = payload
                            .downcast_ref::<String>()
                            .map(String::as_str)
                            .or_else(|| payload.downcast_ref::<&str>().copied())
                            .unwrap_or("a panic without a message");
                        Some(message.to_owned())
                    }
                };
                if let Some(failure) = failure {
                    tracing::error!(
                        error = %failure,
                        "asset written but rebuild failed for '{asset_path}'; bytes are durable"
                    );
                    return Ok(AssetWriteOutcome::WrittenButUnindexed(asset_path));
                }
                // A rebuild can mark a root lost, carry its old section, and return successfully.
                // Read the mark again so a durable write never claims a reachable URL or suggests
                // that nothing was written.
                if !self.ports.availability.current().is_available(root) {
                    return Ok(AssetWriteOutcome::WrittenButUnindexed(asset_path));
                }
                let url = self
                    .ports
                    .index_builder
                    .current()
                    .view(root)
                    .asset_url(&asset_path);
                Ok(AssetWriteOutcome::Created {
                    path: asset_path,
                    url,
                    content_hash: new_hash,
                })
            }
            CreateResult::Exists { path } => {
                // Repair a prior write whose bytes landed but whose asset entry was never
                // published. A failed repair should still report the duplicate if the root serves.
                if !self
                    .ports
                    .index_builder
                    .current()
                    .section(root)
                    .assets
                    .contains(&path)
                {
                    let _ = self.rebuild_assets();
                }
                // Nothing landed on this request. A lost root takes precedence over a duplicate.
                self.require_available(root)?;
                Ok(AssetWriteOutcome::Exists(path))
            }
            CreateResult::ParentMissing => Ok(AssetWriteOutcome::PageMissing),
            CreateResult::Rejected { reason } => Ok(AssetWriteOutcome::Rejected(reason)),
            CreateResult::Unreadable {
                target_mutated: true,
                ..
            } => {
                // The authority may already hold the bytes even though the mirror failed.
                // Try to publish a recovered mirror, and keep the durable outcome so the caller
                // can distinguish this from an atomic failure that wrote nothing.
                let _ = self.rebuild_assets();
                Ok(AssetWriteOutcome::WrittenButUnindexed(asset_path))
            }
            CreateResult::Unreadable {
                target_mutated: false,
                ..
            } => Ok(AssetWriteOutcome::Unreadable),
        }
    }

    fn rebuild_assets(&self) -> std::thread::Result<Result<Arc<PageIndex>, ServiceError>> {
        // Publishing the asset is part of the EDIT operation. Contain a failed or panicking
        // rebuild here so it cannot erase the outcome of the write that already ran.
        panic::catch_unwind(AssertUnwindSafe(|| self.ports.index_builder.rebuild()))
    }
}

impl MutatingFacade for GuardedMutatingFacade {
    #[doc(hidden)]
    fn shares_write_pipeline_for_tests(&self, pipeline: &WritePipeline) -> bool {
        std::ptr::eq(self.ports.write_pipeline.as_ref(), pipeline)
    }

    fn save(
        &self,
        principal: &Principal,
        request: SaveRequest,
    ) -> Result<SaveResult, ServiceError> {
        GuardedMutatingFacade::save(self, principal, request)
    }

    fn create(
        &self,
        principal: &Principal,
        intent: CreateIntent,
        origin: WriteOrigin,
    ) -> Result<CreateOutcome, ServiceError> {
        GuardedMutatingFacade::create(self, principal, intent, origin)
    }

    fn write_asset(
        &self,
        principal: &Principal,
        page_id: PageId,
        filename: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        expected_root: Option<&RootName>,
    ) -> Result<AssetWriteOutcome, ServiceError> {
        // Select the owner or validate the pin against durable bindings. Keep one page snapshot
        // across the gate, and disclose neither the resolution nor availability before the audit.
        let snapshot = self.ports.index_builder.current();
        let resolution = match expected_root {
            Some(root) => self.ports.resolver.resolve_pinned(root, page_id)?,
            None => self.ports.resolver.resolve(page_id)?,
        };
        let root = match &resolution {
            IdResolution::One { root } => Some(root.clone()),
            _ => None,
        };
        let grant = self.ports.policy.check_edit(
            principal,
            WriteClass::AssetWrite,
            &RootedResource {
                root,
                resource: page_id.value(),
            },
        )?;
        let Some(page) = self.resolve_asset_page(resolution, page_id, &snapshot)? else {
            return Ok(AssetWriteOutcome::PageMissing);
        };
        let store = self.ports.stores.find(&page.root).ok_or_else(|| {
            ServiceError::Internal(
                format!("no store for root '{}': a per-root lookup ran on an unregistered root - resolve PageRootResolver.statusOf first", page.root).into(),
            )
        })?;
        let target = RootedPath {
            root: page.root.clone(),
            path: page.path.clone(),
        };
        if let Some(outcome) = self.verify_asset_page_on_disk(store.as_ref(), &target)? {
            return Ok(outcome);
        }
        // The route validates the filename segment. A failed composition from a direct caller
        // carries the path error to the outer handler, just like the JVM argument error.
        let asset_path = TreePath::child_of(page.path.parent().as_ref(), filename)
            .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
        let result = store.write_asset_exclusive(&grant, &asset_path, bytes, hasher)?;
        self.finish_asset_write(&page.root, asset_path, result)
    }

    fn rescan(&self, principal: &Principal) -> Result<Arc<PageIndex>, ServiceError> {
        let grant = self.ports.policy.check_manage(principal)?;
        self.ports.index_builder.rebuild_managed(&grant)
    }

    fn reindex(&self, principal: &Principal) -> Result<ReindexResult, ServiceError> {
        // Even while reindex is busy, authorize and audit before revealing that it is in flight.
        let grant = self.ports.policy.check_manage(principal)?;
        let flag = &self.reindex_in_flight;
        if flag
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(ReindexResult::InFlight);
        }
        let _release = ReindexFlight(flag);
        self.ports
            .index_builder
            .rebuild_search_index_managed(&grant)
            .map(ReindexResult::Done)
    }
}

struct ReindexFlight<'a>(&'a AtomicBool);

impl Drop for ReindexFlight<'_> {
    fn drop(&mut self) {
        // Reindex can fail or unwind. Either way, the next authorized call must be able to run.
        self.0.store(false, Ordering::SeqCst);
    }
}

fn gone_or_not_found(claims: Option<&ResolvedClaimants>) -> SaveResult {
    // Only bare saves supply claims. A registered tombstone proves the page existed; for a pin,
    // the answer is whether that specific root still holds it.
    // A 404 for a proven deletion would tell an agent the page never existed, so it could discard
    // live citations.
    if claims.is_some_and(|claims| !claims.retired.is_empty()) {
        SaveResult::Written(WriteOutcome::Conflict(Conflict {
            reason: WriteConflictReason::PAGE_DELETED.to_owned(),
            current_content: None,
            current_hash: None,
            current_path: None,
        }))
    } else {
        SaveResult::PageNotFound
    }
}

#[must_use]
fn same_identity(submitted: Option<&str>, honored: Option<&str>) -> bool {
    // The JVM compares accepted bare UUID forms canonically. Quoted or malformed values retain
    // their raw text, so distinct unparseable values do not become equal.
    match (submitted.and_then(PageId::of), honored.and_then(PageId::of)) {
        (Some(submitted), Some(honored)) => submitted == honored,
        _ => submitted == honored,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    use indexmap::{IndexSet, map::Entry};
    use plainbase_domain::content::{
        CasResult, ContentEntry, ContentFile, ContentStat, ScanResult, StoreRead, WatchCallbacks,
        WatchHandle,
    };
    use plainbase_domain::history::{
        Commit, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
    };
    use plainbase_domain::kt::{Clock, SystemClock};
    use plainbase_domain::page::{PageIndexView, ProposalId};
    use plainbase_domain::principal::{Agent, Human};
    use plainbase_domain::render::MarkdownRenderer;
    use plainbase_domain::repository::{
        ApiTokenRepository, ApiTokenRow, AuditEntry, AuditRepository, BindOutcome,
        DirtyPageRepository, IdMapRepository, NoRetirements, NoTopology, Role, RoleRepository,
        StoreError, Supersession,
    };
    use plainbase_domain::root::{
        BindingLatch, HistoryMode, ObservationEpoch, Root, RootBackend, RootConvergence, RootLimbo,
        RootRegistry, RootStoreEntry,
    };
    use plainbase_domain::service::{
        ApplyOutcome, CitationFactory, ContentWriteMonitor, DenyReason, IndexBuilderPorts,
        IndexBuilderSource, MissingRootStore, PageIdentityService, ProposalCommandResource,
        ProposalSummaryView, ProposalView, RebaseOutcome, RejectOutcome, RootStoreError,
        SearchIndexer, SectionSplitter, UrlAliasRegistry, UuidV7IdProvider, WriteHistoryHook,
        WritePipelinePorts,
    };
    use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
    use plainbase_store::search::{Fts5SearchProvider, SearchDb};
    use plainbase_store::sqldelight::{
        DatabaseFactory, SqlDelightApiTokenRepository, SqlDelightAuditRepository,
        SqlDelightDirtyPageRepository, SqlDelightIdMapRepository,
        SqlDelightPageCheckpointRepository, SqlDelightRoleRepository, SqlDelightUrlAliasRepository,
        SqlDelightUserRepository,
    };

    use super::*;

    const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const OTHER_ID: &str = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
    const AGENT_ID: &str = "test-bot";

    fn human() -> Principal {
        Principal::Human(Human {
            issuer: "proxy".into(),
            external_id: AGENT_ID.into(),
        })
    }

    fn document(id: &str, heading: &str) -> Vec<u8> {
        format!("---\nid: {id}\n---\n# {heading}\n").into_bytes()
    }

    type ScanFault = Box<dyn FnOnce() -> Result<ScanResult, RootStoreError> + Send>;

    #[derive(Default)]
    struct Content(Mutex<IndexMap<TreePath, Vec<u8>>>, ContentControls);

    #[derive(Default)]
    struct ContentControls {
        reads: AtomicUsize,
        scans: AtomicUsize,
        read_override: Mutex<Option<Result<StoreRead, RootStoreError>>>,
        scan_fault: Mutex<Option<ScanFault>>,
        asset_override: Mutex<Option<Result<CreateResult, RootStoreError>>>,
    }

    impl ContentStore for Content {
        fn available(&self) -> Result<bool, RootStoreError> {
            Ok(true)
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            self.1.scans.fetch_add(1, Ordering::SeqCst);
            let fault = self.1.scan_fault.lock().unwrap().take();
            if let Some(fault) = fault {
                return fault();
            }
            let files = self.0.lock().unwrap();
            Ok(ScanResult {
                files: files
                    .keys()
                    .map(|path| ContentFile {
                        path: path.clone(),
                        raw_name: path.name().to_owned(),
                    })
                    .collect(),
                folders: vec![],
                issues: vec![],
                complete: true,
            })
        }

        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            Ok(self.0.lock().unwrap().get(path).cloned())
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.1.reads.fetch_add(1, Ordering::SeqCst);
            if let Some(read) = self.1.read_override.lock().unwrap().take() {
                return read;
            }
            Ok(self
                .read(path)?
                .map_or(StoreRead::NoBytes, StoreRead::Bytes))
        }

        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("a write unexpectedly listed content")
        }

        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("a write unexpectedly checked stat")
        }

        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            panic!("a write bypassed compare and swap")
        }

        fn compare_and_swap_write(
            &self,
            path: &TreePath,
            base_hash: &str,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            let mut files = self.0.lock().unwrap();
            let Some(current) = files.get_mut(path) else {
                return Ok(CasResult::Deleted);
            };
            let current_hash = hasher(current);
            if current_hash != base_hash {
                return Ok(CasResult::Mismatch {
                    current_bytes: Some(current.clone()),
                    current_hash: Some(current_hash),
                });
            }
            *current = bytes.to_vec();
            Ok(CasResult::Written {
                new_hash: hasher(bytes),
            })
        }

        fn create_exclusive(
            &self,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            match self.0.lock().unwrap().entry(path.clone()) {
                Entry::Occupied(_) => Ok(CreateResult::Exists { path: path.clone() }),
                Entry::Vacant(entry) => {
                    entry.insert(bytes.to_vec());
                    Ok(CreateResult::Created {
                        new_hash: hasher(bytes),
                    })
                }
            }
        }

        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            if let Some(result) = self.1.asset_override.lock().unwrap().take() {
                return result;
            }
            self.create_exclusive(path, bytes, hasher)
        }

        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            panic!("a write unexpectedly started a watcher")
        }
    }

    type CommitCall = (
        RootName,
        TreePath,
        Option<CommitIdentity>,
        Option<CommitIdentity>,
    );

    #[derive(Default)]
    struct History {
        fail_commit: AtomicBool,
        calls: Mutex<Vec<CommitCall>>,
    }

    impl HistoryProvider for History {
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
            panic!("a write bypassed its history hook")
        }

        fn commit_changes(
            &self,
            _: &[HistoryChange],
            _: &str,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            panic!("a write unexpectedly committed a group of changes")
        }

        fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            Ok(IndexMap::new())
        }

        fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            Ok(Vec::new())
        }

        fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
            panic!("a write unexpectedly queried a history diff")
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

    impl WriteHistoryHook for History {
        fn commit(
            &self,
            root: &RootName,
            path: &TreePath,
            _: &[u8],
            author: Option<&CommitIdentity>,
            committer: Option<&CommitIdentity>,
        ) -> Result<Option<String>, HistoryError> {
            self.calls.lock().unwrap().push((
                root.clone(),
                path.clone(),
                author.cloned(),
                committer.cloned(),
            ));
            if self.fail_commit.load(Ordering::SeqCst) {
                return Err(HistoryError::Other("commit failed after write".into()));
            }
            Ok(Some("test-commit".into()))
        }
    }

    struct Proposals {
        policy: Arc<PolicyService>,
        outcome: Mutex<ProposeOutcome>,
        edits: Mutex<Vec<Edit>>,
        creates: Mutex<Vec<Create>>,
    }

    impl ProposalFacade for Proposals {
        fn propose(
            &self,
            principal: &Principal,
            command: ProposeCommand,
        ) -> Result<ProposeOutcome, ServiceError> {
            match command {
                ProposeCommand::Edit(edit) => {
                    self.policy.check_edit(
                        principal,
                        WriteClass::PageEdit,
                        &RootedResource {
                            root: edit.root.clone(),
                            resource: ProposalCommandResource::PROPOSE.into(),
                        },
                    )?;
                    self.edits.lock().unwrap().push(edit);
                }
                ProposeCommand::Create(create) => {
                    self.policy.check_create(
                        principal,
                        WriteClass::PageCreate,
                        &RootedResource {
                            root: Some(create.root.clone()),
                            resource: ProposalCommandResource::PROPOSE.into(),
                        },
                    )?;
                    self.creates.lock().unwrap().push(create);
                }
            }
            Ok(self.outcome.lock().unwrap().clone())
        }

        fn reject(
            &self,
            _: &Principal,
            _: ProposalId,
            _: Option<&str>,
        ) -> Result<RejectOutcome, ServiceError> {
            panic!("a write unexpectedly rejected a proposal")
        }

        fn approve(&self, _: &Principal, _: ProposalId) -> Result<ApplyOutcome, ServiceError> {
            panic!("a write unexpectedly approved a proposal")
        }

        fn rebase(&self, _: &Principal, _: ProposalId) -> Result<RebaseOutcome, ServiceError> {
            panic!("a write unexpectedly rebased a proposal")
        }

        fn list(&self, _: &Principal) -> Result<Vec<ProposalSummaryView>, ServiceError> {
            panic!("a write unexpectedly listed proposals")
        }

        fn get(&self, _: &Principal, _: ProposalId) -> Result<Option<ProposalView>, ServiceError> {
            panic!("a write unexpectedly loaded a proposal")
        }
    }

    fn renderer(view: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
        Box::new(PulldownRenderer::new(view))
    }

    struct World {
        facade: GuardedMutatingFacade,
        id_map: Arc<dyn IdMapRepository>,
        audit: Arc<dyn AuditRepository>,
        tokens: Arc<dyn ApiTokenRepository>,
        dirty: Arc<dyn DirtyPageRepository>,
        proposals: Arc<Proposals>,
        history: Arc<History>,
        main: Arc<Content>,
        notes: Arc<Content>,
        notes_root: RootName,
        file: TreePath,
        id: PageId,
    }

    impl World {
        fn new(enforced: bool) -> Self {
            Self::with_editable(enforced, |_, _| true)
        }

        fn with_editable(
            enforced: bool,
            editable: impl Fn(&RootName, &dyn IdMapRepository) -> bool + Send + Sync + 'static,
        ) -> Self {
            Self::with_policy_and_search(enforced, Role::Editor, editable, None)
        }

        fn with_policy_and_search(
            enforced: bool,
            role: Role,
            editable: impl Fn(&RootName, &dyn IdMapRepository) -> bool + Send + Sync + 'static,
            search_indexer: Option<Arc<SearchIndexer>>,
        ) -> Self {
            let db = Arc::new(DatabaseFactory::create_in_memory_driver().unwrap());
            let roles = Arc::new(SqlDelightRoleRepository::new(db.clone()));
            roles
                .upsert("proxy", AGENT_ID, role, SystemClock.now())
                .unwrap();
            let tokens: Arc<dyn ApiTokenRepository> =
                Arc::new(SqlDelightApiTokenRepository::new(db.clone()));
            let audit: Arc<dyn AuditRepository> =
                Arc::new(SqlDelightAuditRepository::new(db.clone()));
            let id_map: Arc<dyn IdMapRepository> =
                Arc::new(SqlDelightIdMapRepository::new(db.clone()));
            let dirty: Arc<dyn DirtyPageRepository> =
                Arc::new(SqlDelightDirtyPageRepository::new(db.clone()));
            let aliases = Arc::new(
                UrlAliasRegistry::new(Arc::new(SqlDelightUrlAliasRepository::new(db.clone())))
                    .unwrap(),
            );
            let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
            let edit_id_map = id_map.clone();
            let policy = Arc::new(
                PolicyService::new(
                    roles,
                    tokens.clone(),
                    audit.clone(),
                    Arc::new(UuidV7IdProvider),
                    Arc::new(SystemClock),
                    enforced,
                    |_| true,
                )
                .with_editable_of(move |root| editable(root, edit_id_map.as_ref())),
            );
            let proposals = Arc::new(Proposals {
                policy: policy.clone(),
                outcome: Mutex::new(ProposeOutcome::StaleBase),
                edits: Mutex::default(),
                creates: Mutex::default(),
            });
            let history = Arc::new(History::default());
            let main = Arc::new(Content::default());
            let notes = Arc::new(Content::default());
            let notes_root = RootName::require("notes").unwrap();
            let root = |name| {
                Root::new(
                    name,
                    RootBackend::Local {
                        path: "/unused".into(),
                    },
                    true,
                    HistoryMode::Off,
                )
            };
            let main_def = root(RootName::PRIMARY);
            let notes_def = root(notes_root.clone());
            let registry =
                Arc::new(RootRegistry::of(vec![main_def.clone(), notes_def.clone()]).unwrap());
            let policies = IndexMap::from([
                (RootName::PRIMARY, ContentPathPolicy::all()),
                (notes_root.clone(), ContentPathPolicy::all()),
            ]);
            let builder = Arc::new(
                IndexBuilder::new(
                    vec![
                        IndexBuilderSource::new(main_def, main.clone(), history.clone()),
                        IndexBuilderSource::new(notes_def, notes.clone(), history.clone()),
                    ],
                    &|root| i32::try_from(registry.rank(root).unwrap()).unwrap(),
                    IndexBuilderPorts {
                        frontmatter_parser: Arc::new(FrontmatterReader),
                        renderer_factory: Arc::new(renderer),
                        identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                        patcher: Arc::new(FrontmatterPatcher::default()),
                        id_map: id_map.clone(),
                        alias_registry: aliases.clone(),
                        checkpoint: Arc::new(SqlDelightPageCheckpointRepository::new(db.clone())),
                        citations: CitationFactory,
                        registered_roots: policies.keys().cloned().collect(),
                        listeners: vec![],
                        page_listeners: vec![],
                        search_indexer,
                        availability: availability.clone(),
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
            let stores: IndexMap<_, Arc<dyn ContentStore>> = IndexMap::from([
                (RootName::PRIMARY, main.clone() as Arc<dyn ContentStore>),
                (notes_root.clone(), notes.clone() as Arc<dyn ContentStore>),
            ]);
            let root_stores = Arc::new(RootStores::new(
                stores
                    .iter()
                    .map(|(root, store)| {
                        (
                            root.clone(),
                            RootStoreEntry {
                                store: Arc::clone(store),
                                manifests: None,
                            },
                        )
                    })
                    .collect(),
            ));
            let pipeline = Arc::new(WritePipeline::new(WritePipelinePorts {
                stores: Arc::new(move |root| {
                    stores
                        .get(root)
                        .cloned()
                        .ok_or_else(|| MissingRootStore(root.clone()))
                }),
                index_builder: builder.clone(),
                citations: CitationFactory,
                frontmatter_parser: Arc::new(FrontmatterReader),
                dirty_pages: dirty.clone(),
                id_map: id_map.clone(),
                alias_registry: aliases,
                availability: availability.clone(),
                history_hook: history.clone(),
                policies: policies.clone(),
                monitor: Arc::new(ContentWriteMonitor::default()),
            }));
            let proposal_lookup = proposals.clone();
            let facade = GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
                policy,
                write_pipeline: pipeline,
                index_builder: builder,
                stores: root_stores,
                availability,
                resolver: Arc::new(PageRootResolver::new(
                    id_map.clone(),
                    registry,
                    policies.clone(),
                )),
                absence: Arc::new(AbsenceClassifier::new(id_map.clone(), policies.clone())),
                proposals: Box::new(move || Some(proposal_lookup.clone())),
                agent_direct_commit_globs: vec![
                    CommitGlob::parse("page.md", RootName::PRIMARY).unwrap(),
                ],
                proposal_labeler: Some(Arc::new(ProposalAuthorLabeler::new(
                    tokens.clone(),
                    Arc::new(SqlDelightUserRepository::new(db)),
                ))),
                policies,
            });
            Self {
                facade,
                id_map,
                audit,
                tokens,
                dirty,
                proposals,
                history,
                main,
                notes,
                notes_root,
                file: TreePath::require("page.md").unwrap(),
                id: PageId::require(PAGE_ID).unwrap(),
            }
        }

        fn index_page(&self, store: &Content, heading: &str) -> Vec<u8> {
            let original = document(PAGE_ID, heading);
            store
                .0
                .lock()
                .unwrap()
                .insert(self.file.clone(), original.clone());
            self.facade.ports.index_builder.rebuild().unwrap();
            original
        }

        fn agent(&self, mode: AgentMode) -> Principal {
            self.tokens
                .insert(ApiTokenRow {
                    id: AGENT_ID.into(),
                    secret_hash: vec![0; 32],
                    agent_label: "Test Bot".into(),
                    issuer: "agent".into(),
                    external_id: AGENT_ID.into(),
                    mode,
                    created_at: SystemClock.now(),
                    last_used_at: None,
                    expires_at: None,
                    revoked_at: None,
                })
                .unwrap();
            Principal::Agent(Agent {
                token_id: AGENT_ID.into(),
            })
        }

        fn request(&self, original: &[u8], bytes: Vec<u8>, root: Option<RootName>) -> SaveRequest {
            SaveRequest::new(self.id, CitationFactory.content_hash(original), bytes, root)
        }

        fn upload(
            &self,
            principal: &Principal,
            root: Option<&RootName>,
            bytes: &[u8],
        ) -> Result<AssetWriteOutcome, ServiceError> {
            self.facade.write_asset(
                principal,
                self.id,
                "image test.png",
                bytes,
                &|bytes| CitationFactory.content_hash(bytes),
                root,
            )
        }

        fn bind(&self, root: RootName, id: PageId) {
            assert_eq!(
                self.id_map
                    .bind(
                        &RootedPath {
                            root,
                            path: self.file.clone()
                        },
                        id,
                        true,
                        &Supersession::none(),
                    )
                    .unwrap(),
                BindOutcome::Bound
            );
        }

        fn assert_one_audit(&self, kind: &str, resource: &str, decision: &str) {
            self.assert_audit_action(kind, "EDIT", resource, decision);
        }

        fn assert_audit_action(
            &self,
            kind: &str,
            expected_action: &str,
            resource: &str,
            decision: &str,
        ) {
            let rows = self.audit.recent(10).unwrap();
            let [
                AuditEntry {
                    principal_kind,
                    action,
                    resource: name,
                    decision: verdict,
                    ..
                },
            ] = rows.as_slice()
            else {
                panic!("expected one audit row, got {rows:?}")
            };
            assert_eq!(principal_kind, kind);
            assert_eq!(action, expected_action);
            assert_eq!(name, resource);
            assert_eq!(verdict, decision);
        }
    }

    #[test]
    fn asset_authorization_precedes_ambiguity_availability_and_absence() {
        let world = World::new(true);
        world.bind(RootName::PRIMARY, world.id);
        world.bind(world.notes_root.clone(), world.id);
        for root in [None, Some(&world.notes_root)] {
            assert!(matches!(
                world.upload(&Principal::Anonymous, root, b"image"),
                Err(ServiceError::Denied(denied)) if denied.reason == DenyReason::Policy
            ));
        }
        assert!(matches!(
            world.upload(&human(), None, b"image"),
            Err(ServiceError::AmbiguousPageId(ambiguous))
                if ambiguous.id == world.id
                    && ambiguous.candidates == [RootName::PRIMARY, world.notes_root.clone()]
        ));
        assert!(matches!(
            world.upload(&human(), Some(&world.notes_root), b"image"),
            Err(ServiceError::AbsenceUnverified(absence))
                if absence.root == world.notes_root && absence.subject == world.id.value()
        ));
        world
            .facade
            .ports
            .availability
            .mark_unavailable(&world.notes_root, UnavailableCause::Vanished);
        assert!(matches!(
            world.upload(&human(), Some(&world.notes_root), b"image"),
            Err(ServiceError::RootUnavailable(unavailable))
                if unavailable.root == world.notes_root && unavailable.reason == UnavailableCause::Vanished
        ));
        assert!(matches!(
            world.upload(&Principal::Anonymous, Some(&world.notes_root), b"image"),
            Err(ServiceError::Denied(denied)) if denied.reason == DenyReason::Policy
        ));
        assert_eq!(world.notes.1.reads.load(Ordering::SeqCst), 0);
        let rows = world.audit.recent(10).unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(
            rows.iter()
                .filter(|row| row.action == "EDIT" && row.decision == "denied")
                .count(),
            3
        );
    }

    #[test]
    fn asset_revalidates_pins_and_preserves_the_agent_edit_gate() {
        let world = World::new(true);
        world.index_page(&world.notes, "Attachment owner");
        let agent = world.agent(AgentMode::ReadOnly);
        let reads = world.notes.1.reads.load(Ordering::SeqCst);
        assert!(matches!(
            world.upload(&agent, Some(&world.notes_root), b"image"),
            Err(ServiceError::Denied(denied)) if denied.principal == agent
        ));
        world.assert_one_audit("agent", &format!("notes:{PAGE_ID}"), "denied");
        assert_eq!(
            world
                .upload(&human(), Some(&RootName::PRIMARY), b"image")
                .unwrap(),
            AssetWriteOutcome::PageMissing,
        );
        world.bind(world.notes_root.clone(), PageId::require(OTHER_ID).unwrap());
        assert_eq!(
            world.upload(&human(), None, b"image").unwrap(),
            AssetWriteOutcome::PageMissing,
        );
        assert_eq!(world.notes.1.reads.load(Ordering::SeqCst), reads);
    }

    #[test]
    fn asset_recheck_distinguishes_a_bound_miss_a_lost_root_and_a_read_failure() {
        let world = World::new(true);
        world.index_page(&world.main, "Attachment owner");
        world.main.0.lock().unwrap().shift_remove(&world.file);
        assert!(matches!(
            world.upload(&human(), None, b"image"),
            Err(ServiceError::AbsenceUnverified(absence))
                if absence.root == RootName::PRIMARY && absence.subject == world.file.value()
        ));
        *world.main.1.read_override.lock().unwrap() = Some(Ok(StoreRead::RootDown));
        assert!(matches!(
            world.upload(&human(), None, b"image"),
            Err(ServiceError::RootUnavailable(unavailable))
                if unavailable.root == RootName::PRIMARY && unavailable.reason == UnavailableCause::Vanished
        ));
        *world.main.1.read_override.lock().unwrap() = Some(Err(RootStoreError::Io(
            std::io::Error::other("read failed"),
        )));
        assert_eq!(
            world.upload(&human(), None, b"image").unwrap(),
            AssetWriteOutcome::Unreadable,
        );
        assert!(world.main.0.lock().unwrap().is_empty());
    }

    #[test]
    fn asset_publishes_exact_bytes_with_one_edit_audit_and_skips_rebuild_for_a_duplicate() {
        let mut world = World::new(true);
        world.file = TreePath::require("guides/page.md").unwrap();
        world.index_page(&world.notes, "Attachment owner");
        world.bind(RootName::PRIMARY, world.id);
        let asset = TreePath::require("guides/image test.png").unwrap();
        let bytes = b"image";
        assert_eq!(
            world
                .upload(&human(), Some(&world.notes_root), bytes)
                .unwrap(),
            AssetWriteOutcome::Created {
                path: asset.clone(),
                url: "/assets/notes/guides/image%20test.png".into(),
                content_hash: CitationFactory.content_hash(bytes),
            },
        );
        world.assert_one_audit("human", &format!("notes:{PAGE_ID}"), "allowed");
        assert_eq!(
            world.notes.read(&asset).unwrap().as_deref(),
            Some(bytes.as_slice())
        );
        assert_eq!(world.main.read(&asset).unwrap(), None);
        assert!(world.history.calls.lock().unwrap().is_empty());
        let scans = world.notes.1.scans.load(Ordering::SeqCst);
        assert_eq!(
            world
                .upload(&human(), Some(&world.notes_root), b"replacement")
                .unwrap(),
            AssetWriteOutcome::Exists(asset.clone()),
        );
        assert_eq!(world.notes.1.scans.load(Ordering::SeqCst), scans);
        assert_eq!(
            world.notes.read(&asset).unwrap().as_deref(),
            Some(bytes.as_slice())
        );
    }

    #[test]
    fn asset_keeps_durable_bytes_on_rebuild_error_or_panic_and_repairs_an_orphan() {
        let world = World::new(true);
        world.index_page(&world.main, "Attachment owner");
        let asset = TreePath::require("image test.png").unwrap();
        let bytes = b"original";
        *world.main.1.scan_fault.lock().unwrap() = Some(Box::new(|| {
            Err(RootStoreError::Other("asset rebuild failed".into()))
        }));
        assert_eq!(
            world.upload(&human(), None, bytes).unwrap(),
            AssetWriteOutcome::WrittenButUnindexed(asset.clone()),
        );
        assert!(
            !world
                .facade
                .ports
                .index_builder
                .current()
                .section(&RootName::PRIMARY)
                .assets
                .contains(&asset)
        );
        *world.main.1.scan_fault.lock().unwrap() =
            Some(Box::new(|| panic!("orphan rebuild panicked")));
        assert_eq!(
            world.upload(&human(), None, b"replacement").unwrap(),
            AssetWriteOutcome::Exists(asset.clone()),
        );
        assert!(
            !world
                .facade
                .ports
                .index_builder
                .current()
                .section(&RootName::PRIMARY)
                .assets
                .contains(&asset)
        );
        assert_eq!(
            world.upload(&human(), None, b"replacement").unwrap(),
            AssetWriteOutcome::Exists(asset.clone()),
        );
        assert!(
            world
                .facade
                .ports
                .index_builder
                .current()
                .section(&RootName::PRIMARY)
                .assets
                .contains(&asset)
        );
        assert_eq!(
            world.main.read(&asset).unwrap().as_deref(),
            Some(bytes.as_slice())
        );

        world.main.0.lock().unwrap().shift_remove(&asset);
        *world.main.1.scan_fault.lock().unwrap() =
            Some(Box::new(|| panic!("post-write rebuild panicked")));
        assert_eq!(
            world.upload(&human(), None, bytes).unwrap(),
            AssetWriteOutcome::WrittenButUnindexed(asset.clone()),
        );
        assert_eq!(
            world.main.read(&asset).unwrap().as_deref(),
            Some(bytes.as_slice())
        );
    }

    #[test]
    fn root_loss_after_asset_write_preserves_whether_this_request_wrote_bytes() {
        let asset = TreePath::require("image test.png").unwrap();
        for duplicate in [false, true] {
            let world = World::new(true);
            world.index_page(&world.main, "Attachment owner");
            if duplicate {
                world
                    .main
                    .0
                    .lock()
                    .unwrap()
                    .insert(asset.clone(), b"original".to_vec());
            }
            *world.main.1.scan_fault.lock().unwrap() = Some(Box::new(|| {
                Err(RootUnavailable {
                    root: RootName::PRIMARY,
                    reason: UnavailableCause::Vanished,
                }
                .into())
            }));
            let result = world.upload(&human(), None, b"new bytes");
            if duplicate {
                assert!(
                    matches!(result, Err(ServiceError::RootUnavailable(unavailable))
                    if unavailable.reason == UnavailableCause::Vanished)
                );
                assert_eq!(world.main.read(&asset).unwrap().unwrap(), b"original");
            } else {
                assert_eq!(
                    result.unwrap(),
                    AssetWriteOutcome::WrittenButUnindexed(asset.clone())
                );
                assert_eq!(world.main.read(&asset).unwrap().unwrap(), b"new bytes");
            }
        }
    }

    #[test]
    fn asset_preserves_store_refusals_and_rebuilds_only_when_the_authority_may_have_written() {
        let world = World::new(true);
        world.index_page(&world.main, "Attachment owner");
        let scans = world.main.1.scans.load(Ordering::SeqCst);
        for (stored, expected) in [
            (CreateResult::ParentMissing, AssetWriteOutcome::PageMissing),
            (
                CreateResult::Rejected {
                    reason: "path excluded".into(),
                },
                AssetWriteOutcome::Rejected("path excluded".into()),
            ),
            (
                CreateResult::unreadable("atomic write failed"),
                AssetWriteOutcome::Unreadable,
            ),
        ] {
            *world.main.1.asset_override.lock().unwrap() = Some(Ok(stored));
            assert_eq!(world.upload(&human(), None, b"image").unwrap(), expected);
        }
        *world.main.1.asset_override.lock().unwrap() = Some(Err(RootUnavailable {
            root: RootName::PRIMARY,
            reason: UnavailableCause::Vanished,
        }
        .into()));
        assert!(matches!(world.upload(&human(), None, b"image"),
            Err(ServiceError::RootUnavailable(unavailable))
                if unavailable.root == RootName::PRIMARY && unavailable.reason == UnavailableCause::Vanished));
        assert_eq!(world.main.1.scans.load(Ordering::SeqCst), scans);
        assert_eq!(world.main.0.lock().unwrap().len(), 1);
        *world.main.1.asset_override.lock().unwrap() = Some(Ok(CreateResult::Unreadable {
            cause: "mirror failed after PUT".into(),
            target_mutated: true,
        }));
        let asset = TreePath::require("image test.png").unwrap();
        assert_eq!(
            world.upload(&human(), None, b"image").unwrap(),
            AssetWriteOutcome::WrittenButUnindexed(asset),
        );
        assert_eq!(world.main.1.scans.load(Ordering::SeqCst), scans + 1);
    }

    #[test]
    fn rescan_audits_manage_before_rebuild_and_publishes_the_snapshot_for_an_admin() {
        let viewer = World::with_policy_and_search(true, Role::Viewer, |_, _| true, None);
        assert!(matches!(
            viewer.facade.rescan(&human()),
            Err(ServiceError::Denied(_))
        ));
        viewer.assert_audit_action("human", "MANAGE", "admin", "denied");
        assert_eq!(viewer.main.1.scans.load(Ordering::SeqCst), 0);

        let admin = World::with_policy_and_search(true, Role::Admin, |_, _| true, None);
        admin
            .main
            .0
            .lock()
            .unwrap()
            .insert(admin.file.clone(), document(PAGE_ID, "Rescanned"));
        let snapshot = admin.facade.rescan(&human()).unwrap();
        assert!(Arc::ptr_eq(
            &snapshot,
            &admin.facade.ports.index_builder.current()
        ));
        assert!(
            snapshot
                .page_at(&RootedPageId {
                    root: RootName::PRIMARY,
                    id: admin.id
                })
                .is_some()
        );
        admin.assert_audit_action("human", "MANAGE", "admin", "allowed");
    }

    fn reindex_world(
        retired_unbound_ids: impl Fn() -> Result<IndexSet<RootedPageId>, StoreError>
        + Send
        + Sync
        + 'static,
    ) -> (tempfile::TempDir, World) {
        let directory = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let db = Arc::new(SearchDb::new(&directory.path().join("search.db")).unwrap());
        let indexer = Arc::new(SearchIndexer::new(
            Arc::new(Fts5SearchProvider::new(db)),
            SectionSplitter,
            retired_unbound_ids,
            |_| Ok(false),
            IndexMap::from([(RootName::PRIMARY, ContentPathPolicy::all())]),
        ));
        let world = World::with_policy_and_search(true, Role::Admin, |_, _| true, Some(indexer));
        world.index_page(&world.main, "Published page");
        (directory, world)
    }

    #[test]
    fn reindex_releases_latch_after_an_error() {
        let fault = AtomicBool::new(true);
        let (_directory, world) = reindex_world(move || {
            if fault.swap(false, Ordering::SeqCst) {
                return Err(StoreError::new("retirement authority failed"));
            }
            Ok(IndexSet::new())
        });
        let err = world.facade.reindex(&human()).unwrap_err();
        assert_eq!(err.to_string(), "retirement authority failed");
        assert_eq!(
            world.facade.reindex(&human()).unwrap(),
            ReindexResult::Done(1)
        );
    }

    #[test]
    fn reindex_releases_latch_after_a_panic() {
        let fault = AtomicBool::new(true);
        let (_directory, world) = reindex_world(move || {
            assert!(
                !fault.swap(false, Ordering::SeqCst),
                "retirement authority panicked"
            );
            Ok(IndexSet::new())
        });
        let unwind = panic::catch_unwind(AssertUnwindSafe(|| world.facade.reindex(&human())));
        assert_eq!(
            unwind.unwrap_err().downcast_ref::<&str>(),
            Some(&"retirement authority panicked"),
        );
        assert_eq!(
            world.facade.reindex(&human()).unwrap(),
            ReindexResult::Done(1)
        );
    }

    #[test]
    fn reindex_audits_before_reporting_overlap_and_releases_on_success() {
        let timeout = Duration::from_secs(5);
        let (entered, wait_for_entry) = mpsc::channel();
        let (release, wait_for_release) = mpsc::channel();
        let wait_for_release = Mutex::new(Some(wait_for_release));
        let (_directory, world) = reindex_world(move || {
            let wait_for_release = wait_for_release.lock().unwrap().take();
            if let Some(wait_for_release) = wait_for_release {
                entered.send(()).unwrap();
                wait_for_release.recv_timeout(timeout).unwrap();
            }
            Ok(IndexSet::new())
        });
        std::thread::scope(|scope| {
            let first = scope.spawn(|| world.facade.reindex(&human()));
            wait_for_entry.recv_timeout(timeout).unwrap();
            let denied = world.facade.reindex(&Principal::Anonymous);
            let overlap = world.facade.reindex(&human());
            assert_eq!(
                world.facade.reindex(&human()).unwrap(),
                ReindexResult::InFlight,
                "second authorized overlap"
            );
            release.send(()).unwrap();
            assert!(matches!(denied, Err(ServiceError::Denied(_))));
            assert_eq!(overlap.unwrap(), ReindexResult::InFlight);
            assert_eq!(first.join().unwrap().unwrap(), ReindexResult::Done(1));
        });
        assert_eq!(
            world.facade.reindex(&human()).unwrap(),
            ReindexResult::Done(1)
        );
        let rows = world.audit.recent(10).unwrap();
        assert_eq!(rows.len(), 5);
        assert!(
            rows.iter()
                .all(|row| row.action == "MANAGE" && row.resource == "admin")
        );
        assert_eq!(
            rows.iter().filter(|row| row.decision == "denied").count(),
            1
        );
    }

    fn create_intent(root: RootName, path: &str) -> CreateIntent {
        CreateIntent {
            page_id: PageId::require(PAGE_ID).unwrap(),
            root,
            path: TreePath::require(path).unwrap(),
            bytes: document(PAGE_ID, "New page"),
            author: None,
            committer: None,
        }
    }

    #[test]
    fn proposal_apply_create_bypasses_agent_downgrade_and_preserves_attribution() {
        let world = World::new(false);
        let principal = world.agent(AgentMode::Propose);
        *world.proposals.outcome.lock().unwrap() = ProposeOutcome::Created {
            id: ProposalId::require(OTHER_ID).unwrap(),
            unified_diff: "second proposal".into(),
        };
        let author = CommitIdentity {
            name: "Proposer".into(),
            email: "author@example.test".into(),
        };
        let committer = CommitIdentity {
            name: "Approver".into(),
            email: "committer@example.test".into(),
        };
        let mut intent = create_intent(world.notes_root.clone(), "page.md");
        intent.author = Some(author.clone());
        intent.committer = Some(committer.clone());
        let bytes = intent.bytes.clone();

        let result = world
            .facade
            .create(&principal, intent, WriteOrigin::ProposalApply);

        assert_eq!(
            result.unwrap(),
            CreateOutcome::DirectCreated(WriteOutcome::Written {
                new_hash: CitationFactory.content_hash(&bytes),
                commit: Some("test-commit".into()),
            })
        );
        assert_eq!(world.notes.read(&world.file).unwrap(), Some(bytes));
        assert_eq!(world.main.read(&world.file).unwrap(), None);
        assert_eq!(
            *world.history.calls.lock().unwrap(),
            [(
                world.notes_root.clone(),
                world.file.clone(),
                Some(author),
                Some(committer)
            )]
        );
        assert!(world.proposals.creates.lock().unwrap().is_empty());
        world.assert_audit_action("agent", "CREATE", "notes:page.md", "allowed");
    }

    #[test]
    fn direct_agent_create_writes_verbatim_with_agent_author_and_committer() {
        let world = World::new(true);
        let principal = world.agent(AgentMode::Commit);
        let intent = create_intent(RootName::PRIMARY, "page.md");
        let bytes = intent.bytes.clone();

        let result = world
            .facade
            .create(&principal, intent, WriteOrigin::DirectPut);

        assert_eq!(
            result.unwrap(),
            CreateOutcome::DirectCreated(WriteOutcome::Written {
                new_hash: CitationFactory.content_hash(&bytes),
                commit: Some("test-commit".into()),
            })
        );
        assert_eq!(world.main.read(&world.file).unwrap(), Some(bytes));
        let identity = CommitIdentity {
            name: "Test Bot".into(),
            email: "test-bot@agent.plainbase.local".into(),
        };
        assert_eq!(
            *world.history.calls.lock().unwrap(),
            [(
                RootName::PRIMARY,
                world.file.clone(),
                Some(identity.clone()),
                Some(identity)
            )]
        );
        assert!(world.proposals.creates.lock().unwrap().is_empty());
        world.assert_audit_action("agent", "CREATE", "docs:page.md", "allowed");
    }

    #[test]
    fn create_downgrade_pins_the_requested_root_and_baked_id_and_bytes() {
        let world = World::new(true);
        let principal = world.agent(AgentMode::Commit);
        let intent = create_intent(world.notes_root.clone(), "page.md");
        let bytes = intent.bytes.clone();
        let proposal_id = ProposalId::require(OTHER_ID).unwrap();
        *world.proposals.outcome.lock().unwrap() = ProposeOutcome::Created {
            id: proposal_id,
            unified_diff: "stored create diff".into(),
        };

        let result = world
            .facade
            .create(&principal, intent, WriteOrigin::DirectPut);

        assert_eq!(
            result.unwrap(),
            CreateOutcome::DegradedToProposal {
                proposal_id,
                unified_diff: "stored create diff".into(),
            }
        );
        let creates = world.proposals.creates.lock().unwrap();
        let [create] = creates.as_slice() else {
            panic!("expected one create proposal, got {creates:?}");
        };
        assert_eq!(create.root, world.notes_root);
        assert_eq!(create.target_path, world.file);
        assert_eq!(create.page_id, Some(world.id));
        assert_eq!(create.proposed_content, bytes);
        assert_eq!(
            create.rationale,
            "Auto-degraded: an agent direct commit fell outside agentDirectCommit.globs and was filed as a proposal for review."
        );
        assert_eq!(world.notes.read(&world.file).unwrap(), None);
        assert_eq!(world.main.read(&world.file).unwrap(), None);
        assert!(world.history.calls.lock().unwrap().is_empty());
        world.assert_audit_action("agent", "CREATE", "notes:proposal", "allowed");
    }

    #[test]
    fn read_only_and_revoked_agents_are_denied_at_the_create_proposal_gate() {
        for (mode, revoked) in [(AgentMode::ReadOnly, false), (AgentMode::Commit, true)] {
            let world = World::new(true);
            let principal = world.agent(mode);
            if revoked {
                world.tokens.revoke(AGENT_ID, SystemClock.now()).unwrap();
            }
            let intent = create_intent(RootName::PRIMARY, "page.md");

            let result = world
                .facade
                .create(&principal, intent, WriteOrigin::DirectPut);

            assert!(
                matches!(result, Err(ServiceError::Denied(denied)) if denied.principal == principal)
            );
            world.assert_audit_action("agent", "CREATE", "docs:proposal", "denied");
            assert_eq!(world.main.read(&world.file).unwrap(), None);
            assert!(world.proposals.creates.lock().unwrap().is_empty());
            assert!(world.history.calls.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn create_downgrade_preserves_proposal_refusals_and_reports_stale_base_as_internal() {
        let world = World::new(true);
        let principal = world.agent(AgentMode::Propose);
        let create = || {
            world.facade.create(
                &principal,
                create_intent(RootName::PRIMARY, "page.md"),
                WriteOrigin::DirectPut,
            )
        };
        assert!(matches!(create(), Err(ServiceError::Internal(cause))
            if cause.to_string() == "a create degrade has no base; StaleBase is impossible"));

        *world.proposals.outcome.lock().unwrap() = ProposeOutcome::InvalidCreateContent {
            message: "blob refused".into(),
        };
        assert_eq!(
            create().unwrap(),
            CreateOutcome::InvalidContent("blob refused".into())
        );

        *world.proposals.outcome.lock().unwrap() = ProposeOutcome::InvalidRequest {
            message: "location refused".into(),
        };
        assert_eq!(
            create().unwrap(),
            CreateOutcome::DirectCreated(WriteOutcome::InvalidLocation {
                reason: "location refused".into(),
            })
        );
        assert_eq!(world.main.read(&world.file).unwrap(), None);
        assert!(world.history.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn direct_create_authorization_precedes_availability_and_availability_precedes_diagram_refusal()
    {
        for editable in [false, true] {
            let world = World::with_editable(true, move |_, _| editable);
            let intent = create_intent(RootName::PRIMARY, "flow.mmd");
            let path = intent.path.clone();
            world
                .facade
                .ports
                .availability
                .mark_unavailable(&intent.root, UnavailableCause::Vanished);

            let result = world
                .facade
                .create(&human(), intent, WriteOrigin::DirectPut);

            if editable {
                assert!(
                    matches!(result, Err(ServiceError::RootUnavailable(unavailable))
                    if unavailable.root == RootName::PRIMARY && unavailable.reason == UnavailableCause::Vanished)
                );
                world.assert_audit_action("human", "CREATE", "docs:flow.mmd", "allowed");

                let principal = world.agent(AgentMode::Propose);
                let result = world.facade.create(
                    &principal,
                    create_intent(RootName::PRIMARY, "page.md"),
                    WriteOrigin::ProposalApply,
                );
                assert!(
                    matches!(&result, Err(ServiceError::RootUnavailable(unavailable))
                    if unavailable.root == RootName::PRIMARY && unavailable.reason == UnavailableCause::Vanished),
                    "expected RootUnavailable on proposal apply, got {result:?}"
                );
            } else {
                assert!(matches!(result, Err(ServiceError::Denied(denied))
                    if denied.reason == DenyReason::RootNotEditable));
                world.assert_audit_action("human", "CREATE", "docs:flow.mmd", "denied");
            }
            assert_eq!(world.main.read(&path).unwrap(), None);
            assert!(world.history.calls.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn authorized_creates_refuse_standalone_diagrams_before_root_policy_and_enforce_policy_on_apply()
     {
        let mut world = World::new(false);
        world.facade.ports.policies.insert(
            world.notes_root.clone(),
            Arc::new(ContentPathPolicy::create(|_| false, |_| true, |_| true)),
        );
        let principal = world.agent(AgentMode::Commit);
        world.facade.ports.agent_direct_commit_globs =
            vec![CommitGlob::parse("*.mmd", world.notes_root.clone()).unwrap()];
        let diagram = create_intent(world.notes_root.clone(), "flow.mmd");
        let diagram_path = diagram.path.clone();
        assert_eq!(
            world
                .facade
                .create(&principal, diagram, WriteOrigin::DirectPut)
                .unwrap(),
            CreateOutcome::DirectCreated(WriteOutcome::InvalidLocation {
                reason: "standalone Mermaid diagram document writes are unsupported".into(),
            })
        );
        assert_eq!(
            world
                .facade
                .create(
                    &principal,
                    create_intent(world.notes_root.clone(), "flow.mmd"),
                    WriteOrigin::ProposalApply
                )
                .unwrap(),
            CreateOutcome::DirectCreated(WriteOutcome::InvalidLocation {
                reason: "standalone Mermaid diagram document writes are unsupported".into(),
            })
        );
        assert_eq!(
            world
                .facade
                .create(
                    &principal,
                    create_intent(world.notes_root.clone(), "page.md"),
                    WriteOrigin::ProposalApply
                )
                .unwrap(),
            CreateOutcome::DirectCreated(WriteOutcome::InvalidLocation {
                reason: "target_path is excluded by the root content policy.".into(),
            })
        );
        assert_eq!(world.notes.read(&diagram_path).unwrap(), None);
        assert_eq!(world.notes.read(&world.file).unwrap(), None);
        assert!(world.proposals.creates.lock().unwrap().is_empty());
        assert!(world.history.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn revoked_agent_keeps_agent_identity_and_cannot_save_or_file_a_proposal() {
        let world = World::new(true);
        let before = world.index_page(&world.main, "Before");
        let principal = world.agent(AgentMode::Commit);
        world.tokens.revoke(AGENT_ID, SystemClock.now()).unwrap();
        let result = world.facade.save(
            &principal,
            world.request(&before, document(PAGE_ID, "After"), None),
        );
        assert!(
            matches!(&result, Err(ServiceError::Denied(denied)) if denied.principal == principal),
            "expected the revoked agent to be denied, got {result:?}"
        );
        world.assert_one_audit("agent", "docs:proposal", "denied");
        assert_eq!(world.main.read(&world.file).unwrap(), Some(before));
        assert!(world.proposals.edits.lock().unwrap().is_empty());
        assert!(world.history.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn revoked_agent_downgrades_to_a_proposal_when_auth_is_off() {
        let world = World::new(false);
        let before = world.index_page(&world.main, "Before");
        let principal = world.agent(AgentMode::Commit);
        world.tokens.revoke(AGENT_ID, SystemClock.now()).unwrap();
        let result = world.facade.save(
            &principal,
            world.request(&before, document(PAGE_ID, "After"), None),
        );

        assert_eq!(result.unwrap(), SaveResult::DegradeStaleBase);
        assert_eq!(world.main.read(&world.file).unwrap(), Some(before));
        assert!(world.history.calls.lock().unwrap().is_empty());
        let edits = world.proposals.edits.lock().unwrap();
        let [edit] = edits.as_slice() else {
            panic!("expected one proposal, got {edits:?}");
        };
        assert_eq!(edit.root.as_ref(), Some(&RootName::PRIMARY));
        world.assert_one_audit("agent", "docs:proposal", "allowed");
    }

    #[test]
    fn anonymous_denial_precedes_ambiguity_absence_and_availability_disclosure() {
        let world = World::new(true);
        let before = world.index_page(&world.main, "Before");
        world.bind(world.notes_root.clone(), world.id);
        world
            .facade
            .ports
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);

        let bare = world.request(&before, before.clone(), None);
        let pinned = world.request(&before, before.clone(), Some(RootName::PRIMARY));
        let mut unknown = world.request(&before, before.clone(), None);
        unknown.page_id = PageId::require(OTHER_ID).unwrap();
        for request in [bare, pinned, unknown] {
            assert!(matches!(world.facade.save(&Principal::Anonymous, request),
                Err(ServiceError::Denied(denied)) if denied.reason == DenyReason::Policy));
        }
        let rows = world.audit.recent(10).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter()
                .all(|row| row.principal_kind == "anonymous" && row.decision == "denied")
        );
        assert!(world.history.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn authorized_save_preserves_ambiguity_unverified_absence_and_root_loss() {
        let world = World::new(true);
        world.bind(RootName::PRIMARY, world.id);
        world.bind(world.notes_root.clone(), world.id);
        let request = |root| world.request(b"", document(PAGE_ID, "After"), root);
        assert!(matches!(world.facade.save(&human(), request(None)),
            Err(ServiceError::AmbiguousPageId(ambiguous))
            if ambiguous.candidates == [RootName::PRIMARY, world.notes_root.clone()]
                && !ambiguous.has_retired_candidate));
        assert!(
            matches!(world.facade.save(&human(), request(Some(world.notes_root.clone()))),
            Err(ServiceError::AbsenceUnverified(absence)) if absence.root == world.notes_root)
        );
        world
            .facade
            .ports
            .availability
            .mark_unavailable(&world.notes_root, UnavailableCause::Vanished);
        assert!(
            matches!(world.facade.save(&human(), request(Some(world.notes_root.clone()))),
            Err(ServiceError::RootUnavailable(unavailable))
            if unavailable.root == world.notes_root && unavailable.reason == UnavailableCause::Vanished)
        );
        assert!(world.history.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn editability_denial_precedes_a_known_root_outage() {
        let world = World::with_editable(true, |_, _| false);
        world.bind(RootName::PRIMARY, world.id);
        world
            .facade
            .ports
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);
        let request = world.request(b"", document(PAGE_ID, "After"), Some(RootName::PRIMARY));
        assert!(matches!(world.facade.save(&human(), request),
            Err(ServiceError::Denied(denied)) if denied.reason == DenyReason::RootNotEditable));
        world.assert_one_audit("human", &format!("docs:{PAGE_ID}"), "denied");
    }

    #[test]
    fn bare_tombstone_reports_page_deleted_and_an_unbound_pin_reports_page_not_found() {
        let world = World::new(true);
        world.bind(RootName::PRIMARY, world.id);
        world.bind(RootName::PRIMARY, PageId::require(OTHER_ID).unwrap());
        let request = |root| world.request(b"", document(PAGE_ID, "After"), root);
        assert_eq!(
            world.facade.save(&human(), request(None)).unwrap(),
            SaveResult::Written(WriteOutcome::Conflict(Conflict {
                reason: "page_deleted".into(),
                current_content: None,
                current_hash: None,
                current_path: None,
            }))
        );
        let notes = world.index_page(&world.notes, "Same id in another root");
        let pinned = world.request(&notes, document(PAGE_ID, "After"), Some(RootName::PRIMARY));
        assert_eq!(
            world.facade.save(&human(), pinned).unwrap(),
            SaveResult::PageNotFound
        );
        assert_eq!(world.notes.read(&world.file).unwrap(), Some(notes));
        assert!(
            world
                .audit
                .recent(10)
                .unwrap()
                .iter()
                .all(|row| row.resource == PAGE_ID)
        );
    }

    #[test]
    fn a_snapshot_miss_rechecks_a_bare_claim_retired_during_authorization() {
        let world = World::with_editable(true, |root, id_map| {
            // Replace the binding after root resolution but before the absence classifier runs.
            let path = RootedPath {
                root: root.clone(),
                path: TreePath::require("page.md").unwrap(),
            };
            let replacement = PageId::require(OTHER_ID).unwrap();
            assert_eq!(
                id_map
                    .bind(&path, replacement, true, &Supersession::none())
                    .unwrap(),
                BindOutcome::Bound
            );
            true
        });
        world.bind(RootName::PRIMARY, world.id);
        let request = world.request(b"", document(PAGE_ID, "After"), None);
        assert_eq!(
            world.facade.save(&human(), request).unwrap(),
            SaveResult::Written(WriteOutcome::Conflict(Conflict {
                reason: "page_deleted".into(),
                current_content: None,
                current_hash: None,
                current_path: None,
            }))
        );
        world.assert_one_audit("human", &format!("docs:{PAGE_ID}"), "allowed");
    }

    #[test]
    fn direct_agent_save_validates_the_pin_and_uses_its_page_path_and_agent_identity() {
        let world = World::new(true);
        let before = world.index_page(&world.main, "Main");
        let notes = world.index_page(&world.notes, "Notes");
        let principal = world.agent(AgentMode::Commit);
        let after = document(PAGE_ID, "Edited");
        let request = world.request(&before, after.clone(), Some(RootName::PRIMARY));
        assert_eq!(
            world.facade.save(&principal, request).unwrap(),
            SaveResult::Written(WriteOutcome::Written {
                new_hash: CitationFactory.content_hash(&after),
                commit: Some("test-commit".into()),
            })
        );
        assert_eq!(world.main.read(&world.file).unwrap(), Some(after));
        assert_eq!(world.notes.read(&world.file).unwrap(), Some(notes));
        let identity = CommitIdentity {
            name: "Test Bot".into(),
            email: "test-bot@agent.plainbase.local".into(),
        };
        assert_eq!(
            *world.history.calls.lock().unwrap(),
            [(
                RootName::PRIMARY,
                world.file.clone(),
                Some(identity.clone()),
                Some(identity)
            )]
        );
        assert!(world.proposals.edits.lock().unwrap().is_empty());
        world.assert_one_audit("agent", &format!("docs:{PAGE_ID}"), "allowed");
    }

    #[test]
    fn direct_agent_save_refuses_an_unavailable_root_without_writing() {
        let world = World::new(true);
        let before = world.index_page(&world.main, "Before");
        let principal = world.agent(AgentMode::Commit);
        world
            .facade
            .ports
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);
        let request = world.request(&before, document(PAGE_ID, "After"), Some(RootName::PRIMARY));

        let result = world.facade.save(&principal, request);

        assert_eq!(
            world.main.read(&world.file).unwrap(),
            Some(before),
            "save returned {result:?}"
        );
        assert!(matches!(result,
            Err(ServiceError::RootUnavailable(unavailable))
            if unavailable.root == RootName::PRIMARY && unavailable.reason == UnavailableCause::Vanished));
        assert!(world.history.calls.lock().unwrap().is_empty());
        assert!(world.proposals.edits.lock().unwrap().is_empty());
        world.assert_one_audit("agent", &format!("docs:{PAGE_ID}"), "allowed");
    }

    #[test]
    fn agent_save_reports_unverified_absence_for_a_bound_page_missing_from_the_snapshot() {
        let world = World::new(true);
        world.bind(RootName::PRIMARY, world.id);
        let before = document(PAGE_ID, "Before");
        world
            .main
            .0
            .lock()
            .unwrap()
            .insert(world.file.clone(), before.clone());
        let principal = world.agent(AgentMode::Commit);
        let request = world.request(&before, document(PAGE_ID, "After"), None);

        let result = world.facade.save(&principal, request);

        assert!(
            matches!(&result, Err(ServiceError::AbsenceUnverified(absence))
                if absence.root == RootName::PRIMARY && absence.subject == PAGE_ID),
            "expected AbsenceUnverified, got {result:?}"
        );
        assert_eq!(world.main.read(&world.file).unwrap(), Some(before));
        assert!(world.history.calls.lock().unwrap().is_empty());
        assert!(world.proposals.edits.lock().unwrap().is_empty());
        world.assert_one_audit("agent", &format!("docs:{PAGE_ID}"), "allowed");
    }

    #[test]
    fn a_glob_in_another_root_downgrades_with_the_resolved_pin_and_exact_edit_bytes() {
        let world = World::new(true);
        let before = world.index_page(&world.notes, "Notes");
        let principal = world.agent(AgentMode::Commit);
        let after = document(OTHER_ID, "Changed identity for review");
        let created = ProposalId::require(OTHER_ID).unwrap();
        *world.proposals.outcome.lock().unwrap() = ProposeOutcome::Created {
            id: created,
            unified_diff: "stored diff".into(),
        };
        let result = world
            .facade
            .save(&principal, world.request(&before, after.clone(), None));
        assert_eq!(
            result.unwrap(),
            SaveResult::DegradedToProposal {
                proposal_id: created,
                unified_diff: "stored diff".into(),
            }
        );
        let edits = world.proposals.edits.lock().unwrap();
        let [edit] = edits.as_slice() else {
            panic!("expected one proposal, got {edits:?}")
        };
        assert_eq!(edit.page_id, world.id);
        assert_eq!(edit.root.as_ref(), Some(&world.notes_root));
        assert_eq!(edit.base_hash, CitationFactory.content_hash(&before));
        assert_eq!(edit.client_target_path, None);
        assert_eq!(edit.proposed_content, after);
        assert_eq!(
            edit.rationale,
            "Auto-degraded: an agent direct commit fell outside agentDirectCommit.globs and was filed as a proposal for review."
        );
        assert_eq!(world.notes.read(&world.file).unwrap(), Some(before));
        assert!(world.history.calls.lock().unwrap().is_empty());
        world.assert_one_audit("agent", "notes:proposal", "allowed");
    }

    #[test]
    fn proposal_mode_downgrade_preserves_stale_base_and_proposal_apply_preserves_attribution() {
        let world = World::new(false);
        let before = world.index_page(&world.main, "Before");
        let principal = world.agent(AgentMode::Propose);
        let after = document(PAGE_ID, "Reviewed");
        assert_eq!(
            world
                .facade
                .save(&principal, world.request(&before, after.clone(), None))
                .unwrap(),
            SaveResult::DegradeStaleBase
        );
        world.assert_one_audit("agent", "docs:proposal", "allowed");

        let author = CommitIdentity {
            name: "Proposer".into(),
            email: "author@example.test".into(),
        };
        let committer = CommitIdentity {
            name: "Approver".into(),
            email: "committer@example.test".into(),
        };
        let mut request = world.request(&before, after.clone(), Some(RootName::PRIMARY));
        request.origin = WriteOrigin::ProposalApply;
        request.author = Some(author.clone());
        request.committer = Some(committer.clone());
        assert!(matches!(
            world.facade.save(&principal, request).unwrap(),
            SaveResult::Written(WriteOutcome::Written { .. })
        ));
        assert_eq!(world.main.read(&world.file).unwrap(), Some(after));
        assert_eq!(
            *world.history.calls.lock().unwrap(),
            [(
                RootName::PRIMARY,
                world.file.clone(),
                Some(author),
                Some(committer)
            )]
        );
        assert_eq!(world.proposals.edits.lock().unwrap().len(), 1);
    }

    #[test]
    fn direct_save_checks_honored_id_and_preserves_written_but_unindexed() {
        let world = World::new(true);
        let before = world.index_page(&world.main, "Before");
        let mismatch = world.request(&before, document(OTHER_ID, "After"), None);
        assert_eq!(
            world.facade.save(&human(), mismatch).unwrap(),
            SaveResult::IdMismatch
        );
        assert_eq!(world.main.read(&world.file).unwrap(), Some(before.clone()));

        world.history.fail_commit.store(true, Ordering::SeqCst);
        let after = document(PAGE_ID, "Saved before the commit fault");
        let after_hash = CitationFactory.content_hash(&after);
        let request = world.request(&before, after.clone(), None);
        assert_eq!(
            world.facade.save(&human(), request).unwrap(),
            SaveResult::Written(WriteOutcome::WrittenButUnindexed {
                new_hash: after_hash.clone(),
                cause: "commit failed after write".into(),
            })
        );
        assert_eq!(world.main.read(&world.file).unwrap(), Some(after));
        let dirty = world
            .dirty
            .get(&RootedPageId {
                root: RootName::PRIMARY,
                id: world.id,
            })
            .unwrap()
            .expect("post-write failure must retain the recovery row");
        assert_eq!(dirty.expected_hash, after_hash);
    }

    #[test]
    fn accepted_uuid_spellings_compare_canonically_and_non_uuids_compare_as_raw_values() {
        let upper = PAGE_ID.to_ascii_uppercase();
        let compact = PAGE_ID.replace('-', "");
        assert!(same_identity(Some(&upper), Some(&compact)));
        let quoted = format!("\"{PAGE_ID}\"");
        assert!(same_identity(Some(&quoted), Some(&quoted)));
        assert!(!same_identity(Some(&quoted), Some(PAGE_ID)));
        assert!(!same_identity(Some("invalid"), Some("Invalid")));
        assert!(!same_identity(None, Some("invalid")));
        assert!(same_identity(None, None));
    }
}
