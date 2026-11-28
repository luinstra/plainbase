//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/GuardedDiscussionFacade.kt`.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use plainbase_domain::content::{ContentRead, ContentStore};
use plainbase_domain::discussion::{
    Actor, Anchor, Author, AuthorKind, CommentId, DiscussionId, DiscussionPageSource,
    DiscussionStatus, PageRef, Quote as QuoteAnchor, SelectionResolver, SelectionResult,
};
use plainbase_domain::page::{IndexedPage, PageId, PageIndex};
use plainbase_domain::principal::{DiscussionGrant, Principal, SubjectKey};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::root::{
    RootAvailability, RootName, RootRegistry, RootStores, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, AbsenceUnverified, AddComment, CitationFactory, DenyReason,
    DiscussionAction, DiscussionAnchorRequest, DiscussionClaim, DiscussionCommand,
    DiscussionFacade, DiscussionFacts, DiscussionReads, DiscussionRefusal, DiscussionWriteOutcome,
    DiscussionWriter, EditComment, IdResolution, IndexBuilder, PageRootResolver, PolicyService,
    ProposalAuthor, ProposalAuthorLabeler, PurgeComment, Quote, Reattach, RetractComment,
    RootStoreError, RootUnavailable, RootedResource, ServiceError, SetStatus, Start,
};
use plainbase_markdown::PulldownRenderer;
use plainbase_protocol::{
    DiscussionDetailDto, DiscussionListDto, DiscussionPreviewDto, DiscussionTransportFacade,
    ErrorCodes,
};

use crate::DiscussionReadProjection;

/// The services the guarded discussion facade wires together.
pub struct GuardedDiscussionFacadePorts {
    pub policy: Arc<PolicyService>,
    pub writer: Arc<DiscussionWriter>,
    pub reads: Arc<DiscussionReads>,
    pub registry: Arc<RootRegistry>,
    pub availability: Arc<RootAvailability>,
    pub resolver: Arc<PageRootResolver>,
    pub absence: Arc<AbsenceClassifier>,
    pub index_builder: Arc<IndexBuilder>,
    /// Looks up the page store the anchor bytes are read from.
    pub stores: Arc<RootStores>,
    pub labeler: Arc<ProposalAuthorLabeler>,
    pub projection: Arc<DiscussionReadProjection>,
}

impl fmt::Debug for GuardedDiscussionFacadePorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedDiscussionFacadePorts")
            .finish_non_exhaustive()
    }
}

/// The discussion surface behind the policy gate: every operation authorizes, and audits a write, before a result
/// can disclose a discussion, a page or root health, and before a command reaches the writer.
pub struct GuardedDiscussionFacade {
    policy: Arc<PolicyService>,
    writer: Arc<dyn DiscussionWrites>,
    reads: Arc<dyn DiscussionClaims>,
    registry: Arc<RootRegistry>,
    availability: Arc<RootAvailability>,
    resolver: Arc<dyn PageRoots>,
    absence: Arc<dyn PageAbsence>,
    index_builder: Arc<dyn PageSnapshots>,
    stores: Arc<RootStores>,
    labeler: Arc<dyn AuthorLabels>,
    projection: Arc<dyn ReadProjection>,
}

impl fmt::Debug for GuardedDiscussionFacade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedDiscussionFacade")
            .finish_non_exhaustive()
    }
}

impl GuardedDiscussionFacade {
    #[doc(hidden)]
    pub fn page_source_for_tests(&self) -> Option<&dyn DiscussionPageSource> {
        (self.writer.as_ref() as &dyn Any)
            .downcast_ref::<DiscussionWriter>()
            .map(DiscussionWriter::page_source_for_tests)
    }

    /// Wires the policy gate, the discussion reads and writer, root authority and the read projection.
    pub fn new(ports: GuardedDiscussionFacadePorts) -> Self {
        Self {
            policy: ports.policy,
            writer: ports.writer,
            reads: ports.reads,
            registry: ports.registry,
            availability: ports.availability,
            resolver: ports.resolver,
            absence: ports.absence,
            index_builder: ports.index_builder,
            stores: ports.stores,
            labeler: ports.labeler,
            projection: ports.projection,
        }
    }

    fn resolution(
        &self,
        pin: Option<&RootName>,
        page_id: PageId,
    ) -> Result<IdResolution, ServiceError> {
        match pin {
            Some(pin) => self.resolver.resolve_pinned(pin, page_id),
            None => self.resolver.resolve(page_id),
        }
    }

    fn preview_root(
        &self,
        resolution: IdResolution,
        pin: Option<&RootName>,
    ) -> Result<RootName, ServiceError> {
        if pin.is_some_and(|pin| self.registry.by_name(pin).is_none()) {
            return Err(read_refused(400, "invalid_root"));
        }
        match resolution {
            IdResolution::One { root } => Ok(root),
            IdResolution::Ambiguous { candidates, .. } => Err(ServiceError::DiscussionRefused(
                ambiguous_page_id(candidates),
            )),
            IdResolution::None => Err(read_refused(404, "page_not_found")),
        }
    }

    fn mutate(
        &self,
        principal: &Principal,
        request: Mutation<'_>,
        command: impl FnOnce(RootName, Author) -> DiscussionCommand,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let target = self.target(request.id, request.pin, request.comment)?;
        let grant = self.policy.check_discussion(
            principal,
            request.operation,
            &target.facts,
            &RootedResource {
                root: target.root.clone(),
                resource: request.resource,
            },
        )?;
        if let Some(root) = &target.root {
            self.require_available(root)?;
        }
        self.require_unknown_roots_available(&target.unknown_roots)?;
        if let Some(refusal) = target.refusal {
            return Ok(DiscussionWriteOutcome::Refused(refusal));
        }
        let Some(owner) = target.root else {
            return Ok(refused(503, "content_unreadable"));
        };
        if request.operation != DiscussionAction::Purge
            && let Some(refusal) = facts_refusal(request.operation, &target.facts, &grant)
        {
            return Ok(refusal);
        }
        let next = command(owner, self.author(principal)?);
        self.writer.write(&grant, next)
    }

    fn target(
        &self,
        id: &DiscussionId,
        pin: Option<&RootName>,
        comment: Option<&CommentId>,
    ) -> Result<Target, ServiceError> {
        if let Some(pin) = pin {
            let Some(declared) = self.registry.by_name(pin) else {
                return Ok(Target::refused(
                    DiscussionFacts::Unknown,
                    refusal(400, "invalid_root"),
                    Vec::new(),
                ));
            };
            if !declared.supports_discussions() {
                return Ok(Target::owned(pin.clone(), DiscussionFacts::Unknown));
            }
            return Ok(match self.reads.claim(pin, id, comment)? {
                DiscussionClaim::Present(facts) => Target::owned(pin.clone(), facts),
                DiscussionClaim::Absent => Target::refused(
                    DiscussionFacts::Missing,
                    refusal(404, ErrorCodes::DISCUSSION_NOT_FOUND),
                    Vec::new(),
                ),
                DiscussionClaim::Unknown => Target::refused(
                    DiscussionFacts::Unknown,
                    refusal(503, "content_unreadable"),
                    vec![pin.clone()],
                ),
            });
        }
        let claims = self
            .registry
            .roots()
            .iter()
            .filter(|root| root.supports_discussions())
            .map(|root| {
                Ok((
                    root.name.clone(),
                    self.reads.claim(&root.name, id, comment)?,
                ))
            })
            .collect::<Result<Vec<_>, ServiceError>>()?;
        let unknown: Vec<RootName> = claims
            .iter()
            .filter(|(_, claim)| *claim == DiscussionClaim::Unknown)
            .map(|(root, _)| root.clone())
            .collect();
        if !unknown.is_empty() {
            return Ok(Target::refused(
                DiscussionFacts::Unknown,
                refusal(503, "content_unreadable"),
                unknown,
            ));
        }
        let mut present: Vec<(RootName, DiscussionFacts)> = claims
            .into_iter()
            .filter_map(|(root, claim)| match claim {
                DiscussionClaim::Present(facts) => Some((root, facts)),
                DiscussionClaim::Absent | DiscussionClaim::Unknown => None,
            })
            .collect();
        if present.len() > 1 {
            return Ok(Target::refused(
                DiscussionFacts::Unknown,
                DiscussionRefusal {
                    status: 409,
                    code: ErrorCodes::AMBIGUOUS_DISCUSSION_ID.to_owned(),
                    candidate_roots: present.into_iter().map(|(root, _)| root).collect(),
                },
                Vec::new(),
            ));
        }
        Ok(match present.pop() {
            Some((root, facts)) => Target::owned(root, facts),
            None => Target::refused(
                DiscussionFacts::Missing,
                refusal(404, ErrorCodes::DISCUSSION_NOT_FOUND),
                Vec::new(),
            ),
        })
    }

    fn page(
        &self,
        snapshot: &PageIndex,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<Arc<IndexedPage>>, ServiceError> {
        self.absence.require_verified_absence(root, id, snapshot)?;
        Ok(snapshot
            .page_at(&RootedPageId {
                root: root.clone(),
                id,
            })
            .cloned())
    }

    /// The indexed page and its bytes, or `None` when the snapshot lacks the page or the read confirms it is gone.
    fn page_bytes(
        &self,
        snapshot: &PageIndex,
        root: &RootName,
        page_id: PageId,
    ) -> Result<Option<PageWithBytes>, ServiceError> {
        let Some(page) = self.page(snapshot, root, page_id)? else {
            return Ok(None);
        };
        let store = self.stores.get(&page.root)?;
        let read = self.absence.read(
            store.as_ref(),
            &RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            },
        )?;
        match read {
            ContentRead::Bytes(bytes) => Ok(Some((page, bytes))),
            ContentRead::ConfirmedAbsent => Ok(None),
            ContentRead::AbsenceUnknown => Err(AbsenceUnverified {
                root: root.clone(),
                subject: page_id.value(),
            }
            .into()),
            ContentRead::RootDown => Err(RootUnavailable {
                root: root.clone(),
                reason: UnavailableCause::Vanished,
            }
            .into()),
        }
    }

    fn resolve_anchor(
        &self,
        page: &IndexedPage,
        bytes: &[u8],
        request: &DiscussionAnchorRequest,
        snapshot: &PageIndex,
    ) -> Result<AnchorResolution<Anchor>, ServiceError> {
        match request {
            DiscussionAnchorRequest::Page { content_hash } => {
                Ok(
                    anchor_commit(page, bytes, content_hash).map(|commit| Anchor::Page {
                        content_hash: content_hash.clone(),
                        commit,
                    }),
                )
            }
            DiscussionAnchorRequest::Quote(quote) => Ok(self
                .resolve_quote(page, bytes, quote, snapshot)?
                .map(Anchor::Quote)),
        }
    }

    fn resolve_quote(
        &self,
        page: &IndexedPage,
        bytes: &[u8],
        request: &Quote,
        snapshot: &PageIndex,
    ) -> Result<AnchorResolution<QuoteAnchor>, ServiceError> {
        let commit = match anchor_commit(page, bytes, &request.content_hash) {
            Ok(commit) => commit,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let view = snapshot.view(&page.root);
        let rendered = PulldownRenderer::new(view.as_ref()).render(&page.path, bytes);
        let selected = SelectionResolver::resolve(
            bytes,
            &rendered.blocks,
            &rendered.headings,
            &request.selection,
        )
        .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
        Ok(match selected {
            SelectionResult::Resolved(capture) => Ok(QuoteAnchor {
                content_hash: request.content_hash.clone(),
                commit,
                capture,
            }),
            SelectionResult::Refused(refusal) => Err(DiscussionRefusal {
                status: 422,
                code: refusal.code().to_owned(),
                candidate_roots: Vec::new(),
            }),
        })
    }

    fn author(&self, principal: &Principal) -> Result<Author, ServiceError> {
        let label = self.labeler.resolve(principal)?;
        let kind = match principal {
            Principal::Human(_) => AuthorKind::Human,
            Principal::Agent(_) => AuthorKind::Agent,
            Principal::Anonymous => AuthorKind::Anonymous,
        };
        // A blank subject part reaches the HTTP catch-all as 500 `internal_error`, or MCP as `internal`.
        let subject = SubjectKey::of(principal)
            .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
        Ok(Author {
            actor: Actor {
                subject,
                label: label.label,
            },
            kind,
        })
    }

    fn require_available(&self, root: &RootName) -> Result<(), ServiceError> {
        match self.availability.current().unavailable().get(root) {
            Some(unavailable) => Err(RootUnavailable {
                root: root.clone(),
                reason: unavailable.cause,
            }
            .into()),
            None => Ok(()),
        }
    }

    /// Reports root loss for the first uninspectable claimant whose root is marked unavailable.
    fn require_unknown_roots_available(&self, roots: &[RootName]) -> Result<(), ServiceError> {
        match roots
            .iter()
            .find(|root| !self.availability.current().is_available(root))
        {
            Some(root) => self.require_available(root),
            None => Ok(()),
        }
    }
}

impl DiscussionTransportFacade for GuardedDiscussionFacade {
    fn page_list(
        &self,
        principal: &Principal,
        page_id: PageId,
        pin: Option<&RootName>,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<DiscussionListDto, ServiceError> {
        let snapshot = self.index_builder.current();
        let resolution = self.resolution(pin, page_id)?;
        let topology = self.policy.check_discussion_read(
            principal,
            &RootedResource {
                root: one_root(&resolution),
                resource: format!("{}/discussions", page_id.value()),
            },
            false,
        )?;
        if pin.is_some_and(|pin| self.registry.by_name(pin).is_none()) {
            return Err(read_refused(400, "invalid_root"));
        }
        let owner = match resolution {
            IdResolution::One { root } => root,
            IdResolution::Ambiguous { candidates, .. } => {
                return Err(ServiceError::DiscussionRefused(ambiguous_page_id(
                    candidates,
                )));
            }
            IdResolution::None => return Err(read_refused(404, "page_not_found")),
        };
        if let Some(reason) = topology {
            return Ok(DiscussionListDto {
                discussions: Vec::new(),
                next: None,
                discussions_available: false,
                reason: Some(unavailable_reason(reason)?),
            });
        }
        let page = self
            .page(&snapshot, &owner, page_id)?
            .ok_or_else(|| read_refused(404, "page_not_found"))?;
        self.projection
            .page_list(&owner, &page, &snapshot, after, limit)
    }

    fn root_list(
        &self,
        principal: &Principal,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
        state: Option<&str>,
    ) -> Result<DiscussionListDto, ServiceError> {
        let snapshot = self.index_builder.current();
        let topology = self.policy.check_discussion_read(
            principal,
            &RootedResource {
                root: Some(root.clone()),
                resource: "discussions".to_owned(),
            },
            false,
        )?;
        if self.registry.by_name(root).is_none() {
            return Err(read_refused(400, "invalid_root"));
        }
        if let Some(reason) = topology {
            return Ok(DiscussionListDto {
                discussions: Vec::new(),
                next: None,
                discussions_available: false,
                reason: Some(unavailable_reason(reason)?),
            });
        }
        self.projection
            .root_list(root, &snapshot, after, limit, state)
    }

    fn detail(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        pin: Option<&RootName>,
        after: Option<&CommentId>,
        limit: i32,
    ) -> Result<DiscussionDetailDto, ServiceError> {
        let snapshot = self.index_builder.current();
        let resource = format!("discussion/{}", id.value());
        if let Some(pin) = pin.filter(|pin| self.registry.by_name(pin).is_some()) {
            let topology = self.policy.check_discussion_read(
                principal,
                &RootedResource {
                    root: Some(pin.clone()),
                    resource: resource.clone(),
                },
                false,
            )?;
            if let Some(reason) = topology {
                return unavailable_detail(reason);
            }
        }
        let target = self.target(id, pin, None)?;
        // Deliberate defense after resolution. Immutable production topology normally refuses an
        // ineligible pin above and scans only eligible unpinned roots; retain the actual reason mapping.
        let topology = self.policy.check_discussion_read(
            principal,
            &RootedResource {
                root: target.root.clone(),
                resource,
            },
            false,
        )?;
        if let Some(reason) = topology {
            return unavailable_detail(reason);
        }
        self.require_unknown_roots_available(&target.unknown_roots)?;
        if let Some(refusal) = target.refusal {
            return Err(ServiceError::DiscussionRefused(refusal));
        }
        let root = target
            .root
            .ok_or_else(|| read_refused(503, "content_unreadable"))?;
        self.projection.detail(&root, id, &snapshot, after, limit)
    }

    fn preview(
        &self,
        principal: &Principal,
        page_id: PageId,
        pin: Option<&RootName>,
        request: &Quote,
    ) -> Result<DiscussionPreviewDto, ServiceError> {
        let snapshot = self.index_builder.current();
        let resolution = self.resolution(pin, page_id)?;
        // With `preview` set, a topology refusal is already the returned denial, so the answer carries nothing.
        self.policy.check_discussion_read(
            principal,
            &RootedResource {
                root: one_root(&resolution),
                resource: format!("{}/discussions", page_id.value()),
            },
            true,
        )?;
        let root = self.preview_root(resolution, pin)?;
        let (page, bytes) = self
            .page_bytes(&snapshot, &root, page_id)?
            .ok_or_else(|| read_refused(404, "page_not_found"))?;
        let answer = self
            .resolve_quote(&page, &bytes, request, &snapshot)?
            .map_err(ServiceError::DiscussionRefused)?;
        let capture = answer.capture.fields();
        Ok(DiscussionPreviewDto {
            content_hash: answer.content_hash,
            byte_start: capture.byte_start,
            byte_end: capture.byte_end,
            selection: capture.selection.wire().to_owned(),
            quote_text: capture.quote.clone(),
        })
    }
}

impl DiscussionFacade for GuardedDiscussionFacade {
    fn start(
        &self,
        principal: &Principal,
        page_id: PageId,
        root: Option<&RootName>,
        anchor: &DiscussionAnchorRequest,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let snapshot = self.index_builder.current();
        let resolution = self.resolution(root, page_id)?;
        let chosen = one_root(&resolution);
        let resource = RootedResource {
            root: chosen.clone(),
            resource: format!("{}/discussions", page_id.value()),
        };
        let grant = self.policy.check_discussion(
            principal,
            DiscussionAction::Start,
            &DiscussionFacts::Missing,
            &resource,
        )?;
        if let Some(chosen) = &chosen {
            self.require_available(chosen)?;
        }
        if root.is_some_and(|root| self.registry.by_name(root).is_none()) {
            return Ok(refused(400, "invalid_root"));
        }
        let owner = match resolution {
            IdResolution::One { root } => root,
            IdResolution::Ambiguous { candidates, .. } => {
                return Ok(DiscussionWriteOutcome::Refused(ambiguous_page_id(
                    candidates,
                )));
            }
            IdResolution::None => return Ok(refused(404, "page_not_found")),
        };
        let Some((page, bytes)) = self.page_bytes(&snapshot, &owner, page_id)? else {
            return Ok(refused(404, "page_not_found"));
        };
        let resolved = match self.resolve_anchor(&page, &bytes, anchor, &snapshot)? {
            Ok(anchor) => anchor,
            Err(refusal) => return Ok(DiscussionWriteOutcome::Refused(refusal)),
        };
        let command = DiscussionCommand::Start(Start {
            root: owner,
            actor: self.author(principal)?,
            page: PageRef {
                page_id,
                path: page.path.clone(),
            },
            anchor: resolved,
            body: body.to_owned(),
        });
        self.writer.write(&grant, command)
    }

    fn comment(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let request = Mutation {
            id,
            pin: root,
            operation: DiscussionAction::Comment,
            resource: format!("discussion/{}/comment", id.value()),
            comment: None,
        };
        self.mutate(principal, request, |owner, actor| {
            DiscussionCommand::AddComment(AddComment {
                root: owner,
                actor,
                id: id.clone(),
                body: body.to_owned(),
            })
        })
    }

    fn edit(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment_id: &CommentId,
        body: &str,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let request = Mutation::comment(id, root, DiscussionAction::Edit, comment_id);
        self.mutate(principal, request, |owner, actor| {
            DiscussionCommand::EditComment(EditComment {
                root: owner,
                actor,
                id: id.clone(),
                comment_id: comment_id.clone(),
                body: body.to_owned(),
            })
        })
    }

    fn retract(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment_id: &CommentId,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let request = Mutation::comment(id, root, DiscussionAction::Retract, comment_id);
        self.mutate(principal, request, |owner, actor| {
            DiscussionCommand::RetractComment(RetractComment {
                root: owner,
                actor,
                id: id.clone(),
                comment_id: comment_id.clone(),
            })
        })
    }

    fn resolve(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let request = Mutation::status(id, root, DiscussionAction::Resolve);
        self.mutate(principal, request, |owner, actor| {
            DiscussionCommand::SetStatus(SetStatus {
                root: owner,
                actor,
                id: id.clone(),
                target: DiscussionStatus::Resolved,
            })
        })
    }

    fn reopen(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let request = Mutation::status(id, root, DiscussionAction::Reopen);
        self.mutate(principal, request, |owner, actor| {
            DiscussionCommand::SetStatus(SetStatus {
                root: owner,
                actor,
                id: id.clone(),
                target: DiscussionStatus::Open,
            })
        })
    }

    fn reattach(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        anchor: &Quote,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let target = self.target(id, root, None)?;
        let grant = self.policy.check_discussion(
            principal,
            DiscussionAction::Reattach,
            &target.facts,
            &RootedResource {
                root: target.root.clone(),
                resource: format!("discussion/{}", id.value()),
            },
        )?;
        if let Some(root) = &target.root {
            self.require_available(root)?;
        }
        self.require_unknown_roots_available(&target.unknown_roots)?;
        if let Some(refusal) = target.refusal {
            return Ok(DiscussionWriteOutcome::Refused(refusal));
        }
        let Some(owner) = target.root else {
            return Ok(refused(503, "content_unreadable"));
        };
        if let Some(refusal) = facts_refusal(DiscussionAction::Reattach, &target.facts, &grant) {
            return Ok(refusal);
        }
        let DiscussionFacts::Known {
            page_id: Some(page_id),
            ..
        } = target.facts
        else {
            return Ok(refused(503, "content_unreadable"));
        };
        let snapshot = self.index_builder.current();
        let Some((page, bytes)) = self.page_bytes(&snapshot, &owner, page_id)? else {
            return Ok(refused(404, "page_not_found"));
        };
        let resolved = match self.resolve_quote(&page, &bytes, anchor, &snapshot)? {
            Ok(anchor) => anchor,
            Err(refusal) => return Ok(DiscussionWriteOutcome::Refused(refusal)),
        };
        let command = DiscussionCommand::Reattach(Reattach {
            root: owner,
            actor: self.author(principal)?,
            id: id.clone(),
            anchor: resolved,
        });
        self.writer.write(&grant, command)
    }

    fn purge(
        &self,
        principal: &Principal,
        id: &DiscussionId,
        root: Option<&RootName>,
        comment_id: &CommentId,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        let request = Mutation::comment(id, root, DiscussionAction::Purge, comment_id);
        self.mutate(principal, request, |owner, actor| {
            DiscussionCommand::PurgeComment(PurgeComment {
                root: owner,
                actor,
                id: id.clone(),
                comment_id: comment_id.clone(),
            })
        })
    }
}

/// One id-addressed write: the discussion, its optional pin and comment, the gate action and the audited resource.
struct Mutation<'a> {
    id: &'a DiscussionId,
    pin: Option<&'a RootName>,
    operation: DiscussionAction,
    resource: String,
    comment: Option<&'a CommentId>,
}

impl<'a> Mutation<'a> {
    fn comment(
        id: &'a DiscussionId,
        pin: Option<&'a RootName>,
        operation: DiscussionAction,
        comment: &'a CommentId,
    ) -> Self {
        Self {
            id,
            pin,
            operation,
            resource: format!("discussion/{}/comment/{}", id.value(), comment.value()),
            comment: Some(comment),
        }
    }

    fn status(
        id: &'a DiscussionId,
        pin: Option<&'a RootName>,
        operation: DiscussionAction,
    ) -> Self {
        Self {
            id,
            pin,
            operation,
            resource: format!("discussion/{}", id.value()),
            comment: None,
        }
    }
}

/// The root a write targets, the facts its gate relies on, a refusal to answer after the gate, and the claimants
/// whose roots could not be inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    root: Option<RootName>,
    facts: DiscussionFacts,
    refusal: Option<DiscussionRefusal>,
    unknown_roots: Vec<RootName>,
}

impl Target {
    fn owned(root: RootName, facts: DiscussionFacts) -> Self {
        Self {
            root: Some(root),
            facts,
            refusal: None,
            unknown_roots: Vec::new(),
        }
    }

    fn refused(
        facts: DiscussionFacts,
        refusal: DiscussionRefusal,
        unknown_roots: Vec<RootName>,
    ) -> Self {
        Self {
            root: None,
            facts,
            refusal: Some(refusal),
            unknown_roots,
        }
    }
}

/// A resolved anchor, or the refusal the caller answers with.
type AnchorResolution<A> = Result<A, DiscussionRefusal>;

/// An indexed page and the bytes read for it from the same snapshot.
type PageWithBytes = (Arc<IndexedPage>, Vec<u8>);

/// The anchor's commit, kept only while the snapshot still indexes the hashed revision, or the `page_changed`
/// refusal when the bytes read no longer hash to the request's.
fn anchor_commit(
    page: &IndexedPage,
    bytes: &[u8],
    content_hash: &str,
) -> AnchorResolution<Option<String>> {
    if CitationFactory.content_hash(bytes) != content_hash {
        return Err(refusal(409, "page_changed"));
    }
    Ok(page
        .commit
        .clone()
        .filter(|_| page.content_hash == content_hash))
}

/// The refusal the claim facts force after an allowed gate, or `None` when the write may proceed.
#[must_use]
fn facts_refusal(
    operation: DiscussionAction,
    facts: &DiscussionFacts,
    grant: &DiscussionGrant,
) -> Option<DiscussionWriteOutcome> {
    match facts {
        DiscussionFacts::Missing => Some(refused(404, ErrorCodes::DISCUSSION_NOT_FOUND)),
        DiscussionFacts::Unknown => Some(refused(503, "content_unreadable")),
        DiscussionFacts::Known { state, .. } => match state.as_str() {
            "unreadable" => Some(refused(409, "discussion_unreadable")),
            "incomplete" => Some(refused(404, ErrorCodes::DISCUSSION_NOT_FOUND)),
            "ok" => {
                let relied_on = grant.relied_on();
                if grant.ownership_required()
                    && relied_on.author.is_none()
                    && relied_on.starter.is_none()
                {
                    if matches!(
                        operation,
                        DiscussionAction::Edit | DiscussionAction::Retract
                    ) {
                        Some(refused(404, ErrorCodes::COMMENT_NOT_FOUND))
                    } else {
                        Some(refused(503, "content_unreadable"))
                    }
                } else {
                    None
                }
            }
            _ => Some(refused(503, "content_unreadable")),
        },
    }
}

fn unavailable_reason(reason: DenyReason) -> Result<String, ServiceError> {
    let reason = match reason {
        DenyReason::RootNotEditable => "read_only_root",
        DenyReason::DiscussionsUnsupported => "object_storage",
        DenyReason::DiscussionsDisabled => "disabled_by_config",
        // The read gate never returns this; reaching it is a wiring fault for the HTTP catch-all.
        DenyReason::Policy => {
            return Err(ServiceError::Internal(
                "Authorization refusal is not discussion topology".into(),
            ));
        }
    };
    Ok(reason.to_owned())
}

fn unavailable_detail(reason: DenyReason) -> Result<DiscussionDetailDto, ServiceError> {
    Ok(DiscussionDetailDto {
        discussion: None,
        comments: Vec::new(),
        next: None,
        discussions_available: false,
        reason: Some(unavailable_reason(reason)?),
    })
}

fn one_root(resolution: &IdResolution) -> Option<RootName> {
    match resolution {
        IdResolution::One { root } => Some(root.clone()),
        IdResolution::Ambiguous { .. } | IdResolution::None => None,
    }
}

fn ambiguous_page_id(candidates: Vec<RootName>) -> DiscussionRefusal {
    DiscussionRefusal {
        status: 409,
        code: "ambiguous_page_id".to_owned(),
        candidate_roots: candidates,
    }
}

fn refusal(status: i32, code: &str) -> DiscussionRefusal {
    DiscussionRefusal {
        status,
        code: code.to_owned(),
        candidate_roots: Vec::new(),
    }
}

fn refused(status: i32, code: &str) -> DiscussionWriteOutcome {
    DiscussionWriteOutcome::Refused(refusal(status, code))
}

fn read_refused(status: i32, code: &str) -> ServiceError {
    ServiceError::DiscussionRefused(refusal(status, code))
}

/// The claim read behind each write's authorization facts.
trait DiscussionClaims: Send + Sync {
    fn claim(
        &self,
        root: &RootName,
        id: &DiscussionId,
        comment: Option<&CommentId>,
    ) -> Result<DiscussionClaim, ServiceError>;
}

impl DiscussionClaims for DiscussionReads {
    fn claim(
        &self,
        root: &RootName,
        id: &DiscussionId,
        comment: Option<&CommentId>,
    ) -> Result<DiscussionClaim, ServiceError> {
        DiscussionReads::claim(self, root, id, comment)
    }
}

/// The raw writer, reached only with a grant the gate minted.
trait DiscussionWrites: Any + Send + Sync {
    fn write(
        &self,
        grant: &DiscussionGrant,
        command: DiscussionCommand,
    ) -> Result<DiscussionWriteOutcome, ServiceError>;
}

impl DiscussionWrites for DiscussionWriter {
    fn write(
        &self,
        grant: &DiscussionGrant,
        command: DiscussionCommand,
    ) -> Result<DiscussionWriteOutcome, ServiceError> {
        DiscussionWriter::write(self, grant, command)
    }
}

/// The durable page id to root resolution.
trait PageRoots: Send + Sync {
    fn resolve(&self, id: PageId) -> Result<IdResolution, ServiceError>;
    fn resolve_pinned(&self, pin: &RootName, id: PageId) -> Result<IdResolution, ServiceError>;
}

impl PageRoots for PageRootResolver {
    fn resolve(&self, id: PageId) -> Result<IdResolution, ServiceError> {
        PageRootResolver::resolve(self, id)
    }

    fn resolve_pinned(&self, pin: &RootName, id: PageId) -> Result<IdResolution, ServiceError> {
        PageRootResolver::resolve_pinned(self, pin, id)
    }
}

/// The shared rule separating proven page absence from bytes that are only unavailable.
trait PageAbsence: Send + Sync {
    fn require_verified_absence(
        &self,
        root: &RootName,
        id: PageId,
        snapshot: &PageIndex,
    ) -> Result<(), ServiceError>;
    fn read(
        &self,
        store: &dyn ContentStore,
        target: &RootedPath,
    ) -> Result<ContentRead, RootStoreError>;
}

impl PageAbsence for AbsenceClassifier {
    fn require_verified_absence(
        &self,
        root: &RootName,
        id: PageId,
        snapshot: &PageIndex,
    ) -> Result<(), ServiceError> {
        AbsenceClassifier::require_verified_absence(self, root, id, snapshot)
    }

    fn read(
        &self,
        store: &dyn ContentStore,
        target: &RootedPath,
    ) -> Result<ContentRead, RootStoreError> {
        AbsenceClassifier::read(self, store, target)
    }
}

/// The published page snapshot each operation reads once.
trait PageSnapshots: Send + Sync {
    fn current(&self) -> Arc<PageIndex>;
}

impl PageSnapshots for IndexBuilder {
    fn current(&self) -> Arc<PageIndex> {
        IndexBuilder::current(self)
    }
}

/// The author label snapshotted into a write.
trait AuthorLabels: Send + Sync {
    fn resolve(&self, principal: &Principal) -> Result<ProposalAuthor, ServiceError>;
}

impl AuthorLabels for ProposalAuthorLabeler {
    fn resolve(&self, principal: &Principal) -> Result<ProposalAuthor, ServiceError> {
        ProposalAuthorLabeler::resolve(self, principal)
    }
}

/// The read projection, reached only after the gate and target checks.
trait ReadProjection: Send + Sync {
    fn page_list(
        &self,
        root: &RootName,
        page: &IndexedPage,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<DiscussionListDto, ServiceError>;

    fn root_list(
        &self,
        root: &RootName,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
        state: Option<&str>,
    ) -> Result<DiscussionListDto, ServiceError>;

    fn detail(
        &self,
        root: &RootName,
        id: &DiscussionId,
        snapshot: &PageIndex,
        after: Option<&CommentId>,
        limit: i32,
    ) -> Result<DiscussionDetailDto, ServiceError>;
}

impl ReadProjection for DiscussionReadProjection {
    fn page_list(
        &self,
        root: &RootName,
        page: &IndexedPage,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<DiscussionListDto, ServiceError> {
        DiscussionReadProjection::page_list(self, root, page, snapshot, after, limit)
    }

    fn root_list(
        &self,
        root: &RootName,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
        state: Option<&str>,
    ) -> Result<DiscussionListDto, ServiceError> {
        DiscussionReadProjection::root_list(self, root, snapshot, after, limit, state)
    }

    fn detail(
        &self,
        root: &RootName,
        id: &DiscussionId,
        snapshot: &PageIndex,
        after: Option<&CommentId>,
        limit: i32,
    ) -> Result<DiscussionDetailDto, ServiceError> {
        DiscussionReadProjection::detail(self, root, id, snapshot, after, limit)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use indexmap::{IndexMap, IndexSet};
    use plainbase_domain::content::{
        CasResult, ContentEntry, ContentStat, CreateResult, ScanResult, StoreRead, TreePath,
        WatchCallbacks, WatchHandle,
    };
    use plainbase_domain::discussion::{Agent as AgentSelection, SelectionRequest};
    use plainbase_domain::kt;
    use plainbase_domain::page::{Frontmatter, RootSection};
    use plainbase_domain::principal::{EditGrant, Human};
    use plainbase_domain::repository::{
        AgentMode, ApiTokenMeta, ApiTokenRepository, ApiTokenRow, AuditEntry, AuditRepository,
        Role, RoleRepository, StoreError, SubjectRoleRow,
    };
    use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootStoreEntry};
    use plainbase_domain::service::IdProvider;
    use time::OffsetDateTime;

    use super::*;

    type ClaimKey = (RootName, DiscussionId, Option<CommentId>);

    /// MockK's strict `DiscussionReads`: answers only scripted claims and records every call.
    #[derive(Default)]
    struct Claims {
        answers: Mutex<Vec<(ClaimKey, DiscussionClaim)>>,
        calls: Mutex<Vec<ClaimKey>>,
    }

    impl Claims {
        fn answer(&self, root: &RootName, comment: Option<&CommentId>, claim: DiscussionClaim) {
            let key = (root.clone(), id(), comment.cloned());
            self.answers.lock().unwrap().push((key, claim));
        }

        fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    impl DiscussionClaims for Claims {
        fn claim(
            &self,
            root: &RootName,
            id: &DiscussionId,
            comment: Option<&CommentId>,
        ) -> Result<DiscussionClaim, ServiceError> {
            let key = (root.clone(), id.clone(), comment.cloned());
            self.calls.lock().unwrap().push(key.clone());
            let answers = self.answers.lock().unwrap();
            let answer = answers.iter().find(|(scripted, _)| *scripted == key);
            Ok(answer
                .unwrap_or_else(|| panic!("unexpected claim {key:?}"))
                .1
                .clone())
        }
    }

    /// MockK's strict `DiscussionWriter`: records every command and answers only when scripted.
    #[derive(Default)]
    struct Writer {
        answer: Mutex<Option<DiscussionWriteOutcome>>,
        commands: Mutex<Vec<DiscussionCommand>>,
    }

    impl Writer {
        fn commands(&self) -> Vec<DiscussionCommand> {
            self.commands.lock().unwrap().clone()
        }
    }

    impl DiscussionWrites for Writer {
        fn write(
            &self,
            _grant: &DiscussionGrant,
            command: DiscussionCommand,
        ) -> Result<DiscussionWriteOutcome, ServiceError> {
            self.commands.lock().unwrap().push(command);
            Ok(self
                .answer
                .lock()
                .unwrap()
                .clone()
                .expect("unexpected discussion write"))
        }
    }

    /// MockK's strict `PageRootResolver`: only the scripted bare and pinned resolutions answer.
    #[derive(Default)]
    struct Resolver {
        bare: Mutex<Vec<(PageId, IdResolution)>>,
        pinned: Mutex<Vec<((RootName, PageId), IdResolution)>>,
    }

    impl PageRoots for Resolver {
        fn resolve(&self, id: PageId) -> Result<IdResolution, ServiceError> {
            let bare = self.bare.lock().unwrap();
            let answer = bare.iter().find(|(scripted, _)| *scripted == id);
            Ok(answer
                .unwrap_or_else(|| panic!("unexpected resolve {id:?}"))
                .1
                .clone())
        }

        fn resolve_pinned(&self, pin: &RootName, id: PageId) -> Result<IdResolution, ServiceError> {
            let pinned = self.pinned.lock().unwrap();
            let answer = pinned
                .iter()
                .find(|((root, scripted), _)| root == pin && *scripted == id);
            Ok(answer
                .unwrap_or_else(|| panic!("unexpected pinned resolve {pin:?} {id:?}"))
                .1
                .clone())
        }
    }

    /// MockK's strict `AbsenceClassifier`. Like the Kotlin stubs, it matches the snapshot and the store by identity:
    /// the facade must check absence against the snapshot it reads the page from, and read the fixture's store.
    struct Absence {
        store: Arc<dyn ContentStore>,
        verified: Mutex<Vec<(RootName, PageId, Arc<PageIndex>)>>,
        reads: Mutex<Vec<(RootedPath, ContentRead)>>,
        read_calls: AtomicUsize,
    }

    impl Absence {
        fn verify(&self, root: &RootName, id: PageId, snapshot: &Arc<PageIndex>) {
            let scripted = (root.clone(), id, Arc::clone(snapshot));
            self.verified.lock().unwrap().push(scripted);
        }

        fn answer(&self, target: RootedPath, read: ContentRead) {
            self.reads.lock().unwrap().push((target, read));
        }

        fn read_calls(&self) -> usize {
            self.read_calls.load(Ordering::SeqCst)
        }
    }

    impl PageAbsence for Absence {
        fn require_verified_absence(
            &self,
            root: &RootName,
            id: PageId,
            snapshot: &PageIndex,
        ) -> Result<(), ServiceError> {
            let verified = self.verified.lock().unwrap();
            let scripted =
                verified
                    .iter()
                    .any(|(scripted_root, scripted_id, scripted_snapshot)| {
                        scripted_root == root
                            && *scripted_id == id
                            && std::ptr::eq(snapshot, Arc::as_ptr(scripted_snapshot))
                    });
            assert!(scripted, "unexpected absence check {root:?} {id:?}");
            Ok(())
        }

        fn read(
            &self,
            store: &dyn ContentStore,
            target: &RootedPath,
        ) -> Result<ContentRead, RootStoreError> {
            self.read_calls.fetch_add(1, Ordering::SeqCst);
            assert!(
                std::ptr::addr_eq(store, Arc::as_ptr(&self.store)),
                "read through another store"
            );
            let reads = self.reads.lock().unwrap();
            let answer = reads.iter().find(|(scripted, _)| scripted == target);
            Ok(answer
                .unwrap_or_else(|| panic!("unexpected page read {target:?}"))
                .1
                .clone())
        }
    }

    /// MockK's strict `IndexBuilder`: `current` answers only once scripted.
    #[derive(Default)]
    struct Snapshots(Mutex<Option<Arc<PageIndex>>>);

    impl Snapshots {
        fn publish(&self, snapshot: &Arc<PageIndex>) {
            *self.0.lock().unwrap() = Some(Arc::clone(snapshot));
        }
    }

    impl PageSnapshots for Snapshots {
        fn current(&self) -> Arc<PageIndex> {
            self.0
                .lock()
                .unwrap()
                .clone()
                .expect("unexpected snapshot read")
        }
    }

    /// The Kotlin fixture's labeler mock, which answers every principal with the owner's label.
    struct Labels;

    impl AuthorLabels for Labels {
        fn resolve(&self, _principal: &Principal) -> Result<ProposalAuthor, ServiceError> {
            Ok(ProposalAuthor {
                issuer: "builtin".to_owned(),
                external_id: "owner".to_owned(),
                label: "Owner".to_owned(),
            })
        }
    }

    /// The projection, recorded so a test can show the facade answered before projecting anything.
    #[derive(Default)]
    struct Projections(Mutex<Vec<&'static str>>);

    impl Projections {
        fn called(&self, method: &'static str) -> ServiceError {
            self.0.lock().unwrap().push(method);
            ServiceError::Internal(format!("unexpected projection {method}").into())
        }

        fn calls(&self) -> Vec<&'static str> {
            self.0.lock().unwrap().clone()
        }
    }

    impl ReadProjection for Projections {
        fn page_list(
            &self,
            _root: &RootName,
            _page: &IndexedPage,
            _snapshot: &PageIndex,
            _after: Option<&DiscussionId>,
            _limit: i32,
        ) -> Result<DiscussionListDto, ServiceError> {
            Err(self.called("page_list"))
        }

        fn root_list(
            &self,
            _root: &RootName,
            _snapshot: &PageIndex,
            _after: Option<&DiscussionId>,
            _limit: i32,
            _state: Option<&str>,
        ) -> Result<DiscussionListDto, ServiceError> {
            Err(self.called("root_list"))
        }

        fn detail(
            &self,
            _root: &RootName,
            _id: &DiscussionId,
            _snapshot: &PageIndex,
            _after: Option<&CommentId>,
            _limit: i32,
        ) -> Result<DiscussionDetailDto, ServiceError> {
            Err(self.called("detail"))
        }
    }

    /// MockK's strict `ContentStore`: the absence stub answers every read, so the facade never calls the store.
    struct Unread;

    impl ContentStore for Unread {
        fn available(&self) -> Result<bool, RootStoreError> {
            panic!("unexpected availability probe")
        }
        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            panic!("unexpected content scan")
        }
        fn read(&self, _: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            panic!("unexpected unclassified read")
        }
        fn read_classified(&self, _: &TreePath) -> Result<StoreRead, RootStoreError> {
            panic!("unexpected classified read")
        }
        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("unexpected content list")
        }
        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("unexpected content stat")
        }
        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            panic!("unexpected content write")
        }
        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            panic!("unexpected content replacement")
        }
        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("unexpected content creation")
        }
        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            panic!("unexpected asset creation")
        }
        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            panic!("unexpected watcher launch")
        }
    }

    /// The Kotlin role mock: only the fixture's human has a role.
    struct Roles(Role);

    impl RoleRepository for Roles {
        fn role_of(&self, issuer: &str, external_id: &str) -> Result<Option<Role>, StoreError> {
            assert_eq!(
                (issuer, external_id),
                ("builtin", "owner"),
                "unexpected role lookup"
            );
            Ok(Some(self.0))
        }
        fn upsert(&self, _: &str, _: &str, _: Role, _: OffsetDateTime) -> Result<(), StoreError> {
            panic!("unexpected role upsert")
        }
        fn all(&self) -> Result<Vec<SubjectRoleRow>, StoreError> {
            panic!("unexpected role listing")
        }
    }

    /// The Kotlin token mock, which no human or anonymous decision consults.
    struct Tokens;

    impl ApiTokenRepository for Tokens {
        fn insert(&self, _: ApiTokenRow) -> Result<(), StoreError> {
            panic!("unexpected token insert")
        }
        fn find_by_id(&self, _: &str) -> Result<Option<ApiTokenRow>, StoreError> {
            panic!("unexpected token lookup")
        }
        fn mode_of(&self, _: &str, _: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
            panic!("unexpected token mode lookup")
        }
        fn agent_label_by_id(&self, _: &str) -> Result<Option<String>, StoreError> {
            panic!("unexpected token label lookup")
        }
        fn touch_if_active(&self, _: &str, _: OffsetDateTime) -> Result<bool, StoreError> {
            panic!("unexpected token touch")
        }
        fn revoke(&self, _: &str, _: OffsetDateTime) -> Result<(), StoreError> {
            panic!("unexpected token revoke")
        }
        fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
            panic!("unexpected token listing")
        }
    }

    /// Keeps every decision row in recording order, as the Kotlin audit mock does.
    #[derive(Default)]
    struct Audits(Mutex<Vec<AuditEntry>>);

    impl AuditRepository for Audits {
        fn record(&self, entry: AuditEntry) -> Result<(), StoreError> {
            self.0.lock().unwrap().push(entry);
            Ok(())
        }
        fn recent(&self, _: i32) -> Result<Vec<AuditEntry>, StoreError> {
            panic!("unexpected audit listing")
        }
    }

    struct FixedClock;

    impl kt::Clock for FixedClock {
        fn now(&self) -> OffsetDateTime {
            OffsetDateTime::from_unix_timestamp_nanos(1_700_000_000_000_000_000).unwrap()
        }
    }

    struct Fixture {
        facade: GuardedDiscussionFacade,
        claims: Arc<Claims>,
        writer: Arc<Writer>,
        resolver: Arc<Resolver>,
        absence: Arc<Absence>,
        snapshots: Arc<Snapshots>,
        projections: Arc<Projections>,
        audits: Arc<Audits>,
        availability: Arc<RootAvailability>,
    }

    impl Fixture {
        fn audits(&self) -> Vec<AuditEntry> {
            self.audits.0.lock().unwrap().clone()
        }

        /// The only audit row, asserting there is exactly one.
        fn audit(&self) -> AuditEntry {
            let audits = self.audits();
            assert_eq!(audits.len(), 1, "{audits:?}");
            audits[0].clone()
        }
    }

    /// The Kotlin fixture: a real enforced `PolicyService` whose topology predicates read the registry, real
    /// availability, and strict stubs for the other collaborators. Kotlin defaults `role` to VIEWER.
    fn fixture(roots: Vec<Root>, role: Role) -> Fixture {
        fixture_with(roots, role, None)
    }

    type RootPredicate = Box<dyn Fn(&RootName) -> bool + Send + Sync>;

    /// [`fixture`] whose policy asks `discussions_enabled_of`, when given, instead of the registry's flag.
    fn fixture_with(
        roots: Vec<Root>,
        role: Role,
        discussions_enabled_of: Option<RootPredicate>,
    ) -> Fixture {
        let registry = Arc::new(RootRegistry::of(roots).unwrap());
        let store: Arc<dyn ContentStore> = Arc::new(Unread);
        let stores = Arc::new(RootStores::new(
            registry
                .roots()
                .iter()
                .map(|root| {
                    let entry = RootStoreEntry {
                        store: Arc::clone(&store),
                        manifests: None,
                    };
                    (root.name.clone(), entry)
                })
                .collect::<IndexMap<_, _>>(),
        ));
        let audits = Arc::new(Audits::default());
        let next_id = AtomicUsize::new(0);
        let ids: Arc<dyn IdProvider> = Arc::new(move || {
            let n = next_id.fetch_add(1, Ordering::SeqCst);
            PageId::require(&format!("0190aaaa-bbbb-7ccc-8ddd-{n:012}")).unwrap()
        });
        let (editable, object, enabled) = (
            Arc::clone(&registry),
            Arc::clone(&registry),
            Arc::clone(&registry),
        );
        let discussions_enabled_of = discussions_enabled_of.unwrap_or_else(|| {
            Box::new(move |root| {
                enabled
                    .by_name(root)
                    .is_some_and(|root| root.discussions_enabled)
            })
        });
        let policy = PolicyService::new(
            Arc::new(Roles(role)),
            Arc::new(Tokens),
            audits.clone(),
            ids,
            Arc::new(FixedClock),
            true,
            discussions_enabled_of,
        )
        .with_editable_of(move |root| editable.by_name(root).is_some_and(|root| root.editable))
        .with_object_backend_of(move |root| {
            object
                .by_name(root)
                .is_some_and(|root| matches!(root.backend, RootBackend::Object { .. }))
        });
        let claims = Arc::new(Claims::default());
        let writer = Arc::new(Writer::default());
        let resolver = Arc::new(Resolver::default());
        let absence = Arc::new(Absence {
            store,
            verified: Mutex::default(),
            reads: Mutex::default(),
            read_calls: AtomicUsize::new(0),
        });
        let snapshots = Arc::new(Snapshots::default());
        let projections = Arc::new(Projections::default());
        let availability = Arc::new(RootAvailability::new(Arc::new(FixedClock)));
        let facade = GuardedDiscussionFacade {
            policy: Arc::new(policy),
            writer: writer.clone(),
            reads: claims.clone(),
            registry,
            availability: availability.clone(),
            resolver: resolver.clone(),
            absence: absence.clone(),
            index_builder: snapshots.clone(),
            stores,
            labeler: Arc::new(Labels),
            projection: projections.clone(),
        };
        Fixture {
            facade,
            claims,
            writer,
            resolver,
            absence,
            snapshots,
            projections,
            audits,
            availability,
        }
    }

    fn root() -> RootName {
        RootName::PRIMARY
    }

    fn other_root() -> RootName {
        RootName::require("shared").unwrap()
    }

    fn id() -> DiscussionId {
        DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap()
    }

    fn comment() -> CommentId {
        CommentId::require("01900000-0000-7000-8000-000000000002").unwrap()
    }

    fn page_id() -> PageId {
        PageId::require("01900000-0000-7000-8000-000000000010").unwrap()
    }

    fn human() -> Principal {
        Principal::Human(Human {
            issuer: "builtin".to_owned(),
            external_id: "owner".to_owned(),
        })
    }

    fn local_root(root: RootName, editable: bool) -> Root {
        Root::new(
            root,
            RootBackend::Local {
                path: PathBuf::from("/private/tmp"),
            },
            editable,
            HistoryMode::Off,
        )
    }

    /// Kotlin `DiscussionFacts.Known(state, null, status, null, null)`: no page id and no identity digests.
    fn known(state: &str, status: Option<&str>) -> DiscussionFacts {
        DiscussionFacts::Known {
            state: state.to_owned(),
            page_id: None,
            status: status.map(str::to_owned),
            starter_key: None,
            author_key: None,
        }
    }

    fn agent_quote(content_hash: String, selected_text: &str) -> Quote {
        Quote {
            content_hash,
            selection: SelectionRequest::Agent(AgentSelection {
                selected_text: selected_text.to_owned(),
            }),
        }
    }

    /// The page at `guides/current.md` with these bytes, alone in its snapshot.
    fn current_page(source: &str) -> Arc<PageIndex> {
        let path = TreePath::require("guides/current.md").unwrap();
        let page = IndexedPage {
            id: page_id(),
            root: root(),
            path: path.clone(),
            slug: "current".to_owned(),
            url_path: Some(path),
            title: "Current".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: source.to_owned(),
            content_hash: CitationFactory.content_hash(source.as_bytes()),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        };
        Arc::new(
            PageIndex::new(vec![RootSection {
                root: root(),
                pages: vec![Arc::new(page)],
                folders: Vec::new(),
                assets: IndexSet::new(),
            }])
            .unwrap(),
        )
    }

    /// Scripts the published snapshot indexing `indexed`, the bare resolution to `root`, the verified absence check,
    /// and a page read answering `on_disk`.
    fn serve_current_page(fixture: &Fixture, indexed: &str, on_disk: &str) {
        let snapshot = current_page(indexed);
        fixture.snapshots.publish(&snapshot);
        fixture
            .resolver
            .bare
            .lock()
            .unwrap()
            .push((page_id(), IdResolution::One { root: root() }));
        fixture.absence.verify(&root(), page_id(), &snapshot);
        let target = RootedPath {
            root: root(),
            path: TreePath::require("guides/current.md").unwrap(),
        };
        fixture
            .absence
            .answer(target, ContentRead::Bytes(on_disk.as_bytes().to_vec()));
    }

    fn refusal_of(outcome: Result<DiscussionWriteOutcome, ServiceError>) -> DiscussionRefusal {
        match outcome {
            Ok(DiscussionWriteOutcome::Refused(refusal)) => refusal,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn preview_checks_read_only_topology_before_page_or_discussion_i_o_without_an_audit() {
        let fixture = fixture(vec![local_root(root(), false)], Role::Viewer);
        fixture.snapshots.publish(&PageIndex::empty());
        fixture
            .resolver
            .bare
            .lock()
            .unwrap()
            .push((page_id(), IdResolution::One { root: root() }));

        let failure = fixture.facade.preview(
            &human(),
            page_id(),
            None,
            &agent_quote(format!("sha256:{}", "a".repeat(64)), "quote"),
        );
        match failure {
            Err(ServiceError::Denied(denied)) => {
                assert_eq!(denied.reason, DenyReason::RootNotEditable);
            }
            other => panic!("expected the read-only denial, got {other:?}"),
        }
        assert_eq!(fixture.audits(), Vec::new());
        assert_eq!(fixture.absence.read_calls(), 0);
        assert_eq!(fixture.claims.calls(), 0);
    }

    #[test]
    fn preview_resolves_a_quote_from_the_same_page_snapshot_without_an_audit() {
        let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
        let source = "# Current\n\nA stable sentence.\n";
        let hash = CitationFactory.content_hash(source.as_bytes());
        serve_current_page(&fixture, source, source);

        let preview = fixture
            .facade
            .preview(
                &human(),
                page_id(),
                None,
                &agent_quote(hash.clone(), "stable"),
            )
            .unwrap();
        assert_eq!(preview.content_hash, hash);
        // The page text is ASCII, so this byte offset equals the JVM test's UTF-16 index.
        let start = i64::try_from(source.find("stable").unwrap()).unwrap();
        assert_eq!(preview.byte_start, start);
        assert_eq!(preview.byte_end, preview.byte_start + 6);
        assert_eq!(preview.selection, "narrowed");
        assert_eq!(preview.quote_text, "stable");
        assert_eq!(fixture.audits(), Vec::new());
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn start_audits_the_resolved_page_root_and_uses_its_current_indexed_path() {
        let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
        let source = "# Current\n";
        let hash = CitationFactory.content_hash(source.as_bytes());
        serve_current_page(&fixture, source, source);
        *fixture.writer.answer.lock().unwrap() = Some(DiscussionWriteOutcome::Done {
            id: id(),
            comment_id: Some(comment()),
            commit: None,
        });

        let outcome = fixture.facade.start(
            &human(),
            page_id(),
            None,
            &DiscussionAnchorRequest::Page { content_hash: hash },
            "body",
        );
        assert!(
            matches!(outcome, Ok(DiscussionWriteOutcome::Done { .. })),
            "{outcome:?}"
        );
        assert_eq!(
            fixture.audit().resource,
            format!("{}:{}/discussions", root().value(), page_id().value())
        );
        let commands = fixture.writer.commands();
        assert_eq!(commands.len(), 1);
        let DiscussionCommand::Start(command) = &commands[0] else {
            panic!("expected a start command, got {:?}", commands[0]);
        };
        assert_eq!(
            command.page.path,
            TreePath::require("guides/current.md").unwrap()
        );
        assert_eq!(command.page.page_id, page_id());
    }

    #[test]
    fn missing_ownership_facts_allow_an_audit_but_never_call_the_writer() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/guarded_discussion_facade/missing_ownership_facts.tsv"
        ));
        let mut count = 0;
        for line in cases.lines() {
            let (facts, code) = line.split_once('\t').unwrap();
            let facts = match facts {
                "known_ok" => known("ok", Some("open")),
                "unknown" => DiscussionFacts::Unknown,
                other => panic!("unknown facts {other}"),
            };
            let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
            fixture
                .claims
                .answer(&root(), Some(&comment()), DiscussionClaim::Present(facts));

            let outcome =
                fixture
                    .facade
                    .edit(&human(), &id(), Some(&root()), &comment(), "changed");
            assert_eq!(refusal_of(outcome).code, code);
            assert_eq!(fixture.writer.commands(), Vec::new());
            let audit = fixture.audit();
            assert_eq!(audit.decision, "allowed");
            assert_eq!(
                audit.resource,
                format!(
                    "{}:discussion/{}/comment/{}",
                    root().value(),
                    id().value(),
                    comment().value()
                )
            );
            count += 1;
        }
        assert_eq!(count, 2);
    }

    #[test]
    fn a_known_holder_and_an_uninspectable_second_claimant_use_a_bare_audit_and_refuse() {
        let fixture = fixture(
            vec![local_root(root(), true), local_root(other_root(), true)],
            Role::Viewer,
        );
        fixture.claims.answer(
            &root(),
            None,
            DiscussionClaim::Present(known("ok", Some("open"))),
        );
        fixture
            .claims
            .answer(&other_root(), None, DiscussionClaim::Unknown);

        let outcome = fixture.facade.comment(&human(), &id(), None, "reply");
        assert_eq!(refusal_of(outcome).code, "content_unreadable");
        assert_eq!(
            fixture.audit().resource,
            format!("discussion/{}/comment", id().value())
        );
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn two_confirmed_holders_require_a_pin_and_never_choose_a_root_by_order() {
        let fixture = fixture(
            vec![local_root(root(), true), local_root(other_root(), true)],
            Role::Viewer,
        );
        let known_claim = DiscussionClaim::Present(known("ok", Some("open")));
        fixture.claims.answer(&root(), None, known_claim.clone());
        fixture.claims.answer(&other_root(), None, known_claim);

        let refusal = refusal_of(fixture.facade.comment(&human(), &id(), None, "reply"));
        assert_eq!(refusal.code, "ambiguous_discussion_id");
        assert_eq!(refusal.candidate_roots, vec![root(), other_root()]);
        assert_eq!(
            fixture.audit().resource,
            format!("discussion/{}/comment", id().value())
        );
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn an_unknown_third_claimant_keeps_precedence_over_two_confirmed_holders() {
        let third = RootName::require("archive").unwrap();
        let fixture = fixture(
            vec![
                local_root(root(), true),
                local_root(other_root(), true),
                local_root(third.clone(), true),
            ],
            Role::Viewer,
        );
        let known_claim = DiscussionClaim::Present(known("ok", Some("open")));
        fixture.claims.answer(&root(), None, known_claim.clone());
        fixture.claims.answer(&other_root(), None, known_claim);
        fixture
            .claims
            .answer(&third, None, DiscussionClaim::Unknown);

        let refusal = refusal_of(fixture.facade.comment(&human(), &id(), None, "reply"));
        assert_eq!(refusal.code, "content_unreadable");
        assert_eq!(
            fixture.audit().resource,
            format!("discussion/{}/comment", id().value())
        );
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn invalid_and_unbound_pins_are_refused_only_after_a_bare_allowed_decision() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/guarded_discussion_facade/invalid_and_unbound_pins.tsv"
        ));
        let mut count = 0;
        for line in cases.lines() {
            let (pin, code) = line.split_once('\t').unwrap();
            let pin = RootName::require(pin).unwrap();
            let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
            if pin == root() {
                fixture
                    .claims
                    .answer(&root(), None, DiscussionClaim::Absent);
            }

            let outcome = fixture.facade.comment(&human(), &id(), Some(&pin), "reply");
            assert_eq!(refusal_of(outcome).code, code);
            let audit = fixture.audit();
            assert_eq!(
                audit.resource,
                format!("discussion/{}/comment", id().value())
            );
            assert_eq!(audit.decision, "allowed");
            assert_eq!(fixture.writer.commands(), Vec::new());
            count += 1;
        }
        assert_eq!(count, 2);
    }

    #[test]
    fn missing_author_and_starter_facts_refuse_after_an_allowed_gate() {
        let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
        let no_digest = DiscussionClaim::Present(known("ok", Some("open")));
        fixture
            .claims
            .answer(&root(), Some(&comment()), no_digest.clone());
        fixture.claims.answer(&root(), None, no_digest);

        let edit = fixture
            .facade
            .edit(&human(), &id(), Some(&root()), &comment(), "edit");
        assert_eq!(refusal_of(edit).code, "comment_not_found");
        let resolve = fixture.facade.resolve(&human(), &id(), Some(&root()));
        assert_eq!(refusal_of(resolve).code, "content_unreadable");
        let decisions: Vec<String> = fixture
            .audits()
            .into_iter()
            .map(|audit| audit.decision)
            .collect();
        assert_eq!(decisions, ["allowed", "allowed"]);
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn known_unreadable_and_incomplete_facts_refuse_after_one_allowed_decision() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/guarded_discussion_facade/known_degraded_facts.tsv"
        ));
        let mut count = 0;
        for line in cases.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let [state, status, code] = fields[..] else {
                panic!("malformed case {line:?}");
            };
            let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
            fixture
                .claims
                .answer(&root(), None, DiscussionClaim::Present(known(state, None)));

            let refusal = refusal_of(fixture.facade.comment(
                &human(),
                &id(),
                Some(&root()),
                "reply",
            ));
            assert_eq!(refusal.status, status.parse::<i32>().unwrap());
            assert_eq!(refusal.code, code);
            assert_eq!(fixture.audit().decision, "allowed");
            assert_eq!(fixture.writer.commands(), Vec::new());
            count += 1;
        }
        assert_eq!(count, 2);
    }

    // Not in the Kotlin suite: no ported case sends a hash the page bytes no longer match. The request cites the
    // revision the snapshot still indexes while the file has moved on, so only the hash of the bytes just read can
    // refuse it.
    #[test]
    fn a_stale_content_hash_refuses_preview_and_start_with_page_changed() {
        let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
        let indexed = "# Current\n\nA stable sentence.\n";
        serve_current_page(
            &fixture,
            indexed,
            "# Current\n\nA stable sentence, edited.\n",
        );
        let stale = CitationFactory.content_hash(indexed.as_bytes());

        let preview = fixture.facade.preview(
            &human(),
            page_id(),
            None,
            &agent_quote(stale.clone(), "stable"),
        );
        match preview {
            Err(ServiceError::DiscussionRefused(refusal)) => {
                assert_eq!(
                    (refusal.status, refusal.code.as_str()),
                    (409, "page_changed")
                );
            }
            other => panic!("expected page_changed, got {other:?}"),
        }
        assert_eq!(fixture.audits(), Vec::new());

        let start = fixture.facade.start(
            &human(),
            page_id(),
            None,
            &DiscussionAnchorRequest::Page {
                content_hash: stale,
            },
            "body",
        );
        let refusal = refusal_of(start);
        assert_eq!(
            (refusal.status, refusal.code.as_str()),
            (409, "page_changed")
        );
        assert_eq!(fixture.absence.read_calls(), 2);
        assert_eq!(fixture.audit().decision, "allowed");
        assert_eq!(fixture.writer.commands(), Vec::new());
        assert_eq!(fixture.projections.calls(), Vec::<&str>::new());
    }

    fn denial_of<T: fmt::Debug>(outcome: Result<T, ServiceError>) -> DenyReason {
        match outcome {
            Err(ServiceError::Denied(denied)) => denied.reason,
            other => panic!("expected a denial, got {other:?}"),
        }
    }

    fn done() -> DiscussionWriteOutcome {
        DiscussionWriteOutcome::Done {
            id: id(),
            comment_id: Some(comment()),
            commit: None,
        }
    }

    /// Kotlin `localRoot(root).copy(discussionsEnabled = false)`.
    fn disabled_root(root: RootName) -> Root {
        Root {
            discussions_enabled: false,
            ..local_root(root, true)
        }
    }

    type FacadeCall<'a> = &'a dyn Fn() -> Result<DiscussionWriteOutcome, ServiceError>;

    #[test]
    fn enforced_anonymous_receives_one_denied_audit_before_a_target_refusal() {
        let fixture = fixture(vec![local_root(root(), true)], Role::Viewer);
        fixture.claims.answer(
            &root(),
            None,
            DiscussionClaim::Present(DiscussionFacts::Unknown),
        );

        let outcome = fixture
            .facade
            .comment(&Principal::Anonymous, &id(), Some(&root()), "reply");
        assert_eq!(denial_of(outcome), DenyReason::Policy);
        let audit = fixture.audit();
        assert_eq!(audit.decision, "denied");
        assert_eq!(
            audit.resource,
            format!("{}:discussion/{}/comment", root().value(), id().value())
        );
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn availability_is_checked_after_the_bare_decision_on_uncertain_claimants() {
        let fixture = fixture(
            vec![local_root(root(), true), local_root(other_root(), true)],
            Role::Viewer,
        );
        fixture.claims.answer(
            &root(),
            None,
            DiscussionClaim::Present(DiscussionFacts::Unknown),
        );
        fixture
            .claims
            .answer(&other_root(), None, DiscussionClaim::Unknown);
        fixture
            .availability
            .mark_unavailable(&other_root(), UnavailableCause::Vanished);

        match fixture.facade.comment(&human(), &id(), None, "reply") {
            Err(ServiceError::RootUnavailable(unavailable)) => {
                assert_eq!(unavailable.root, other_root());
            }
            other => panic!("expected root loss, got {other:?}"),
        }
        let audit = fixture.audit();
        assert_eq!(
            audit.resource,
            format!("discussion/{}/comment", id().value())
        );
        assert_eq!(audit.decision, "allowed");
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn a_pinned_failed_row_retains_its_root_and_a_purge_may_use_the_raw_writer() {
        let fixture = fixture(vec![local_root(root(), true)], Role::Admin);
        fixture.claims.answer(
            &root(),
            Some(&comment()),
            DiscussionClaim::Present(DiscussionFacts::Unknown),
        );
        *fixture.writer.answer.lock().unwrap() = Some(done());

        let outcome = fixture
            .facade
            .purge(&human(), &id(), Some(&root()), &comment());
        assert!(
            matches!(outcome, Ok(DiscussionWriteOutcome::Done { .. })),
            "{outcome:?}"
        );
        let audit = fixture.audit();
        assert_eq!(audit.action, "PURGE");
        assert_eq!(
            audit.resource,
            format!(
                "{}:discussion/{}/comment/{}",
                root().value(),
                id().value(),
                comment().value()
            )
        );
        assert_eq!(fixture.writer.commands().len(), 1);
    }

    #[test]
    fn read_only_and_object_topology_deny_before_an_unavailable_root_or_store_lookup() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/guarded_discussion_facade/read_only_and_object_topology.tsv"
        ));
        let mut count = 0;
        for line in cases.lines() {
            let (declared, expected) = line.split_once('\t').unwrap();
            let declared = match declared {
                "read_only" => local_root(root(), false),
                "object" => Root::new(
                    root(),
                    RootBackend::Object {
                        bucket: "bucket".to_owned(),
                        prefix: String::new(),
                    },
                    true,
                    HistoryMode::Off,
                ),
                other => panic!("unknown root {other}"),
            };
            let expected = match expected {
                "ROOT_NOT_EDITABLE" => DenyReason::RootNotEditable,
                "DISCUSSIONS_UNSUPPORTED" => DenyReason::DiscussionsUnsupported,
                other => panic!("unknown reason {other}"),
            };
            let fixture = fixture(vec![declared], Role::Viewer);
            fixture
                .availability
                .mark_unavailable(&root(), UnavailableCause::Vanished);

            let outcome = fixture
                .facade
                .comment(&human(), &id(), Some(&root()), "reply");
            assert_eq!(denial_of(outcome), expected);
            assert_eq!(fixture.audit().decision, "denied");
            assert_eq!(fixture.claims.calls(), 0);
            assert_eq!(fixture.writer.commands(), Vec::new());
            count += 1;
        }
        assert_eq!(count, 2);
    }

    #[test]
    fn disabled_pins_deny_every_write_and_preview_before_claims_author_or_bytes() {
        let fixture = fixture(vec![disabled_root(root())], Role::Admin);
        let quote = agent_quote(format!("sha256:{}", "a".repeat(64)), "quote");
        fixture.snapshots.publish(&PageIndex::empty());
        fixture
            .resolver
            .pinned
            .lock()
            .unwrap()
            .push(((root(), page_id()), IdResolution::One { root: root() }));
        let (facade, pinned) = (&fixture.facade, root());
        let pin = Some(&pinned);
        let page_anchor = DiscussionAnchorRequest::Page {
            content_hash: quote.content_hash.clone(),
        };
        let writes: [FacadeCall<'_>; 8] = [
            &|| facade.start(&human(), page_id(), pin, &page_anchor, "body"),
            &|| facade.comment(&human(), &id(), pin, "body"),
            &|| facade.edit(&human(), &id(), pin, &comment(), "body"),
            &|| facade.retract(&human(), &id(), pin, &comment()),
            &|| facade.resolve(&human(), &id(), pin),
            &|| facade.reopen(&human(), &id(), pin),
            &|| facade.reattach(&human(), &id(), pin, &quote),
            &|| facade.purge(&human(), &id(), pin, &comment()),
        ];
        for write in writes {
            assert_eq!(denial_of(write()), DenyReason::DiscussionsDisabled);
        }
        let audits = fixture.audits();
        assert_eq!(audits.len(), 8);
        let rooted = format!("{}:", root().value());
        assert!(
            audits
                .iter()
                .all(|audit| audit.decision == "denied" && audit.resource.starts_with(&rooted)),
            "{audits:?}"
        );
        let listed = facade.root_list(&human(), &root(), None, 50, None).unwrap();
        assert_eq!(listed.reason.as_deref(), Some("disabled_by_config"));
        let paged = facade
            .page_list(&human(), page_id(), pin, None, 50)
            .unwrap();
        assert!(paged.discussions.is_empty(), "{paged:?}");
        let detail = facade.detail(&human(), &id(), pin, None, 50).unwrap();
        assert_eq!(detail.reason.as_deref(), Some("disabled_by_config"));
        assert!(detail.discussion.is_none(), "{detail:?}");
        assert!(detail.comments.is_empty(), "{detail:?}");
        assert_eq!(detail.next, None);
        let preview = facade.preview(&human(), page_id(), pin, &quote);
        assert_eq!(denial_of(preview), DenyReason::DiscussionsDisabled);
        assert_eq!(fixture.audits().len(), 8);
        assert_eq!(fixture.claims.calls(), 0);
        // The page resolver is reached only through the projection, so no projection call is also no page lookup.
        assert_eq!(fixture.projections.calls(), Vec::<&str>::new());
        assert_eq!(fixture.writer.commands(), Vec::new());
        assert_eq!(fixture.absence.read_calls(), 0);
    }

    #[test]
    fn disabled_only_unpinned_id_operations_keep_allowed_null_root_audit_then_missing() {
        let fixture = fixture(vec![disabled_root(root())], Role::Admin);
        fixture.snapshots.publish(&PageIndex::empty());
        let quote = agent_quote(format!("sha256:{}", "a".repeat(64)), "quote");
        let facade = &fixture.facade;
        let writes: [FacadeCall<'_>; 7] = [
            &|| facade.comment(&human(), &id(), None, "body"),
            &|| facade.edit(&human(), &id(), None, &comment(), "body"),
            &|| facade.retract(&human(), &id(), None, &comment()),
            &|| facade.resolve(&human(), &id(), None),
            &|| facade.reopen(&human(), &id(), None),
            &|| facade.reattach(&human(), &id(), None, &quote),
            &|| facade.purge(&human(), &id(), None, &comment()),
        ];
        for write in writes {
            let refusal = refusal_of(write());
            assert_eq!(
                (refusal.status, refusal.code.as_str()),
                (404, "discussion_not_found")
            );
        }
        let audits = fixture.audits();
        assert_eq!(audits.len(), 7);
        let rooted = format!("{}:", root().value());
        assert!(
            audits
                .iter()
                .all(|audit| audit.decision == "allowed" && !audit.resource.starts_with(&rooted)),
            "{audits:?}"
        );
        match facade.detail(&human(), &id(), None, None, 50) {
            Err(ServiceError::DiscussionRefused(refusal)) => assert_eq!(refusal.status, 404),
            other => panic!("expected a read refusal, got {other:?}"),
        }
        assert_eq!(fixture.audits().len(), 7);
        assert_eq!(fixture.claims.calls(), 0);
        assert_eq!(fixture.writer.commands(), Vec::new());
    }

    #[test]
    fn disabled_claimant_cannot_add_ambiguity_or_unknown_root_refusal_to_enabled_id_lookup() {
        let fixture = fixture(
            vec![local_root(root(), true), disabled_root(other_root())],
            Role::Admin,
        );
        fixture.claims.answer(
            &root(),
            None,
            DiscussionClaim::Present(known("ok", Some("open"))),
        );
        *fixture.writer.answer.lock().unwrap() = Some(done());

        let outcome = fixture.facade.comment(&human(), &id(), None, "reply");
        assert!(
            matches!(outcome, Ok(DiscussionWriteOutcome::Done { .. })),
            "{outcome:?}"
        );
        assert_eq!(
            fixture.audit().resource,
            format!("{}:discussion/{}/comment", root().value(), id().value())
        );
        let claimed = fixture.claims.calls.lock().unwrap().clone();
        assert!(
            claimed
                .iter()
                .all(|(claimant, _, _)| *claimant != other_root()),
            "{claimed:?}"
        );
    }

    #[test]
    fn synthetic_topology_change_exercises_the_defensive_second_detail_check_before_projection() {
        let checks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&checks);
        // Enabled for the pinned check before resolution only, so the check after resolution sees the root disabled.
        let fixture = fixture_with(
            vec![local_root(root(), true)],
            Role::Viewer,
            Some(Box::new(move |_| {
                counted.fetch_add(1, Ordering::SeqCst) == 0
            })),
        );
        fixture.snapshots.publish(&PageIndex::empty());
        fixture.claims.answer(
            &root(),
            None,
            DiscussionClaim::Present(known("ok", Some("open"))),
        );

        let detail = fixture
            .facade
            .detail(&human(), &id(), Some(&root()), None, 50)
            .unwrap();
        assert_eq!(checks.load(Ordering::SeqCst), 2);
        assert_eq!(detail.reason.as_deref(), Some("disabled_by_config"));
        assert!(!detail.discussions_available);
        assert!(detail.discussion.is_none(), "{detail:?}");
        assert!(detail.comments.is_empty(), "{detail:?}");
        assert_eq!(detail.next, None);
        assert_eq!(fixture.audits(), Vec::new());
        assert_eq!(fixture.writer.commands(), Vec::new());
        assert_eq!(fixture.projections.calls(), Vec::<&str>::new());
    }
}
