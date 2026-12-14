//! `PolicyService`, the authorization choke point and the only production grant mint, with its private
//! `DiscussionOwnership`; the authorization vocabulary `Action`, `DiscussionAction`, `DenyReason`, `AccessDenied` and
//! `RootUnavailable`; and `ServiceError`, `RootStoreError` and `GrantMint` (the grant-mint capability).

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use crate::compat::Clock;
use crate::discussion::{
    DiscussionCountError, DiscussionPersistenceFailure, IdentityDigest, IdentityDigestError,
    RowReadError,
};
use crate::history::HistoryError;
use crate::principal::{
    ApproveGrant, CreateGrant, CredentialError, DiscussionGrant, EditGrant, ManageGrant, Principal,
    SubjectKey,
};
use crate::repository::{
    AgentMode, ApiTokenRepository, AuditEntry, AuditRepository, Role, RoleRepository, StoreError,
};
use crate::root::{RootName, UnavailableCause};
use crate::service::{
    AbsenceUnverified, AmbiguousPageId, DiscussionFacts, DiscussionReadFailed, DiscussionRefusal,
    IdProvider, ReliedOn, RootedResource, WriteClass,
};

/// The audit resource of the MANAGE gate, which has no per-target resource.
const MANAGE_RESOURCE: &str = "admin";
/// The audit `issuer` of an agent decision row.
const AGENT_ISSUER: &str = "agent";

/// A per-root topology predicate, wired from the root registry.
type RootPredicate = Box<dyn Fn(&RootName) -> bool + Send + Sync>;

#[derive(Debug, PartialEq, Eq)]
enum PolicyMode {
    Open,
    Enforced,
    ReadOnly,
}

/// The authorization choke point. Pure domain: it depends on the role, token and audit repository PORTS, an injectable
/// [`Clock`] and an [`IdProvider`] (all domain ports), never a framework type. The guarded facades call `check_*`
/// FIRST, then delegate with the minted grant; the [`AccessDenied`] to HTTP-status mapping is the FACADE's concern,
/// keeping this service transport-free.
///
/// Two structural guarantees:
///  - **Non-escalation:** the role is read ONLY from the DB or token row (a human's `subject_role`, an agent's token
///    `mode`), NEVER a header, claim or frontmatter. The role x action matrix is hardcoded (no data-driven escalation:
///    `subject_role` stores only WHICH role, never what a role may do).
///  - **Compile-time floor:** mutating checks mint typed grants required by their writers. `PolicyService` is the only
///    production mint site.
///
/// In open and enforced modes, audit is PRE-EFFECT and MUTATING-only: `check_edit`, `check_create`, `check_manage`,
/// `check_approve` and `check_discussion` write ONE `audit_log` row (allowed AND denied) BEFORE returning the grant
/// or denial. The filesystem effect and the audit row cannot be one transaction, so the guaranteed row is the
/// DECISION. [`PolicyService::check_read`] does not audit.
///
/// **Rooted resource strings.** The WRITE gates take a [`RootedResource`] and audit through its ONE formatting rule
/// (`{root}:{resource}`, or the bare resource when no registered root owns the target). `check_read`, `check_approve`
/// and `check_manage` keep their plain-string resource: a rooted CALL SITE formats it via [`RootedResource::audit`]
/// (URL-space and path resources gain the root prefix), while an ID-addressed resource stays the bare id. That is NOT
/// because an id is unique across roots - since ADR-0012 it may name a page in several roots at once - but because read
/// policy is global and does not audit; the rooted context that a decision has to be recorded against arrives through
/// the WRITE gates.
///
/// Under `auth.mode = off` (loopback-dev), the open policy skips the role matrix. Discussion checks for agents
/// still require a live token and discussion mode capability. Under `builtin` or `proxy`, the enforced policy
/// consults the matrix. Public mode allows content reads and denies mutations without writing audit rows.
/// The operator's configuration selects the mode.
pub struct PolicyService {
    roles: Arc<dyn RoleRepository + Send + Sync>,
    api_tokens: Arc<dyn ApiTokenRepository>,
    audit: Arc<dyn AuditRepository>,
    id_provider: Arc<dyn IdProvider>,
    clock: Arc<dyn Clock>,
    mode: PolicyMode,
    editable_of: RootPredicate,
    object_backend_of: RootPredicate,
    discussions_enabled_of: RootPredicate,
}

impl std::fmt::Debug for PolicyService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PolicyService")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl PolicyService {
    /// `discussions_enabled_of` is required so every composition explicitly wires the registry flag; a default could
    /// silently bypass configuration. The other two root predicates start at their defaults (every root editable,
    /// none object-backed); [`PolicyService::with_editable_of`] and [`PolicyService::with_object_backend_of`] replace
    /// them.
    pub fn new(
        roles: Arc<dyn RoleRepository + Send + Sync>,
        api_tokens: Arc<dyn ApiTokenRepository>,
        audit: Arc<dyn AuditRepository>,
        id_provider: Arc<dyn IdProvider>,
        clock: Arc<dyn Clock>,
        enforced: bool,
        discussions_enabled_of: impl Fn(&RootName) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            roles,
            api_tokens,
            audit,
            id_provider,
            clock,
            mode: if enforced {
                PolicyMode::Enforced
            } else {
                PolicyMode::Open
            },
            editable_of: Box::new(|_| true),
            object_backend_of: Box::new(|_| false),
            discussions_enabled_of: Box::new(discussions_enabled_of),
        }
    }

    /// Whether a root permits page-mutation writes (ADR-0011): the registry's `editable` flag, wired as a narrow
    /// function so this domain service never holds the registry. Fails CLOSED on an unknown name (defense in depth
    /// behind the wire-level `invalid_root` check). It defaults to always-true, the single-root semantics, so a
    /// single-root construction stays terse and inert.
    pub fn with_editable_of(
        self,
        editable_of: impl Fn(&RootName) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            editable_of: Box::new(editable_of),
            ..self
        }
    }

    /// Whether a root is object-backed, where discussions are unsupported. It defaults to always-false.
    pub fn with_object_backend_of(
        self,
        object_backend_of: impl Fn(&RootName) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            object_backend_of: Box::new(object_backend_of),
            ..self
        }
    }

    /// Allow content reads and refuse mutations without auditing public requests.
    pub fn with_read_only(self) -> Self {
        Self {
            mode: PolicyMode::ReadOnly,
            ..self
        }
    }

    /// READ gate: fails with [`AccessDenied`] on deny (no grant type for reads, per the owner decision). Not audited.
    pub fn check_read(&self, principal: &Principal, resource: &str) -> Result<(), ServiceError> {
        if !self.allows(principal, Action::Read)? {
            // HTTP maps a denial to 401 or 403; MCP returns a denied result. The guarded read facade turns
            // only `Denied` into a null answer, so repository failures must remain `Internal`.
            return Err(AccessDenied {
                action: Action::Read,
                resource: resource.to_owned(),
                principal: principal.clone(),
                reason: DenyReason::Policy,
            }
            .into());
        }
        Ok(())
    }

    /// EDIT gate: mints and returns an [`EditGrant`] on success; records the decision row and fails on deny. Serves
    /// BOTH EDIT-action write classes, [`WriteClass::PageEdit`] and [`WriteClass::AssetWrite`], and the caller passes
    /// the one it means, because a per-root policy discriminates on the CLASS, not the action.
    pub fn check_edit(
        &self,
        principal: &Principal,
        write_class: WriteClass,
        resource: &RootedResource,
    ) -> Result<EditGrant, ServiceError> {
        self.gate(
            principal,
            Action::Edit,
            Some(write_class),
            resource,
            EditGrant::new,
        )
    }

    /// CREATE gate: mints and returns a [`CreateGrant`] on success; records the decision row and fails on deny.
    pub fn check_create(
        &self,
        principal: &Principal,
        write_class: WriteClass,
        resource: &RootedResource,
    ) -> Result<CreateGrant, ServiceError> {
        self.gate(
            principal,
            Action::Create,
            Some(write_class),
            resource,
            CreateGrant::new,
        )
    }

    /// MANAGE gate (rescan and reindex): mints and returns a [`ManageGrant`]; records the decision row and fails on deny.
    pub fn check_manage(&self, principal: &Principal) -> Result<ManageGrant, ServiceError> {
        let resource = RootedResource {
            root: None,
            resource: MANAGE_RESOURCE.to_owned(),
        };
        self.gate(principal, Action::Manage, None, &resource, ManageGrant::new)
    }

    /// APPROVE gate (the proposal status transition): mints and returns an [`ApproveGrant`]; records the decision row
    /// and fails on deny. ADMIN-only via the role x action matrix (ADMIN permits everything already; VIEWER and EDITOR
    /// exclude it, so an agent, whose PROPOSE or COMMIT mode maps to EDITOR, can never approve its own proposal).
    pub fn check_approve(
        &self,
        principal: &Principal,
        resource: &str,
    ) -> Result<ApproveGrant, ServiceError> {
        let resource = RootedResource {
            root: None,
            resource: resource.to_owned(),
        };
        self.gate(
            principal,
            Action::Approve,
            None,
            &resource,
            ApproveGrant::new,
        )
    }

    /// The discussion gate: authorizes `operation` and mints a [`DiscussionGrant`] carrying the identity facts its
    /// ownership check relied on. Records one decision row in open and enforced modes.
    pub fn check_discussion(
        &self,
        principal: &Principal,
        operation: DiscussionAction,
        facts: &DiscussionFacts,
        resource: &RootedResource,
    ) -> Result<DiscussionGrant, ServiceError> {
        let action = operation.audit_action();
        let audited = resource.audit();
        if self.mode == PolicyMode::ReadOnly {
            return Err(self.denied(principal, action, &audited, DenyReason::Policy));
        }
        let enforced = self.mode == PolicyMode::Enforced;
        let write_class = if operation == DiscussionAction::Purge {
            WriteClass::DiscussionPurge
        } else {
            WriteClass::Discussion
        };
        let is_agent = matches!(principal, Principal::Agent(_));
        let mode = self.agent_mode_for(principal)?;
        let role = if is_agent {
            mode.map(to_role)
        } else {
            self.role_for(principal)?
        };
        if (enforced && role.is_none()) || (is_agent && mode.is_none()) {
            return Err(self.denied(principal, action, &audited, DenyReason::Policy));
        }
        let topology =
            (resource.root.as_ref()).and_then(|root| self.discussion_topology(root, write_class));
        if let Some(reason) = topology {
            return Err(self.denied(principal, action, &audited, reason));
        }
        if is_agent && !agent_can_discuss(mode, operation) {
            return Err(self.denied(principal, action, &audited, DenyReason::Policy));
        }
        if enforced && !permits(role, action) {
            return Err(self.denied(principal, action, &audited, DenyReason::Policy));
        }
        let bypass = !enforced && *principal == Principal::Anonymous;
        let ownership = ownership_for(operation, role, bypass);
        let relied_on = self.discussion_relied_on(principal, action, &audited, ownership, facts)?;
        self.audit
            .record(self.decision_row(principal, action, &audited, true))?;
        Ok(DiscussionGrant::new(
            &GrantMint { _private: () },
            resource.root.clone(),
            operation,
            relied_on,
            ownership != DiscussionOwnership::None,
        ))
    }

    fn discussion_topology(&self, root: &RootName, write_class: WriteClass) -> Option<DenyReason> {
        if write_class.gated_by_editable() && !(self.editable_of)(root) {
            Some(DenyReason::RootNotEditable)
        } else if (self.object_backend_of)(root) {
            Some(DenyReason::DiscussionsUnsupported)
        } else if !(self.discussions_enabled_of)(root) {
            Some(DenyReason::DiscussionsDisabled)
        } else {
            None
        }
    }

    fn discussion_relied_on(
        &self,
        principal: &Principal,
        action: Action,
        resource: &str,
        ownership: DiscussionOwnership,
        facts: &DiscussionFacts,
    ) -> Result<ReliedOn, ServiceError> {
        let DiscussionFacts::Known {
            state,
            starter_key,
            author_key,
            ..
        } = facts
        else {
            return Ok(ReliedOn::default());
        };
        if state != "ok" || ownership == DiscussionOwnership::None {
            return Ok(ReliedOn::default());
        }
        // A blank subject part fails before any decision row. The guarded facade and discussion routes let
        // this reach the HTTP catch-all as 500 `internal_error`, or MCP as `internal`.
        let subject = SubjectKey::of(principal)
            .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
        let expected = IdentityDigest::of(&subject)?;
        let (key, relied_on) = match ownership {
            DiscussionOwnership::None => return Ok(ReliedOn::default()),
            DiscussionOwnership::Author => (
                author_key,
                ReliedOn {
                    author: Some(subject),
                    starter: None,
                },
            ),
            DiscussionOwnership::Starter => (
                starter_key,
                ReliedOn {
                    author: None,
                    starter: Some(subject),
                },
            ),
        };
        match key {
            None => Ok(ReliedOn::default()),
            Some(key) if *key != expected => {
                Err(self.denied(principal, action, resource, DenyReason::Policy))
            }
            Some(_) => Ok(relied_on),
        }
    }

    /// The discussion read gate. Not audited. Returns the root's topology refusal, if any, for the caller to apply;
    /// with `preview`, fails with it instead.
    pub fn check_discussion_read(
        &self,
        principal: &Principal,
        resource: &RootedResource,
        preview: bool,
    ) -> Result<Option<DenyReason>, ServiceError> {
        if matches!(principal, Principal::Agent(_)) && self.agent_mode_for(principal)?.is_none() {
            // The guarded discussion facade propagates this denial to HTTP as 401 or 403, or MCP as a denied result.
            return Err(AccessDenied {
                action: Action::Read,
                resource: resource.audit(),
                principal: principal.clone(),
                reason: DenyReason::Policy,
            }
            .into());
        }
        self.check_read(principal, &resource.audit())?;
        let Some(root) = &resource.root else {
            return Ok(None);
        };
        let reason = self.discussion_topology(root, WriteClass::Discussion);
        if preview && let Some(reason) = reason {
            // The discussion preview route maps this topology denial to the reason-specific 403.
            return Err(AccessDenied {
                action: Action::Read,
                resource: resource.audit(),
                principal: principal.clone(),
                reason,
            }
            .into());
        }
        Ok(reason)
    }

    /// Read-only, NON-auditing: the live [`AgentMode`] for an agent principal (`None` for a non-agent OR a revoked or
    /// expired token at the clock's now), so the guarded mutating facade can decide direct-vs-degrade WITHOUT an audit
    /// side effect; the audit fires later via `check_edit` on the chosen branch. Reuses the SAME live revoked/expired
    /// re-check the role lookup rides; does NOT touch the audit log.
    pub fn agent_mode_for(&self, principal: &Principal) -> Result<Option<AgentMode>, ServiceError> {
        match principal {
            Principal::Agent(agent) => {
                Ok(self.api_tokens.mode_of(&agent.token_id, self.clock.now())?)
            }
            Principal::Human(_) | Principal::Anonymous => Ok(None),
        }
    }

    /// Refuse a facade-level check without consulting the role matrix or minting a grant. In open and enforced
    /// modes, the denial records one audit row for `principal` and `resource`, like a matrix denial.
    ///
    /// Returns `Denied`, or `Internal` when a required audit row could not be written.
    // The guarded proposal facade propagates this failure from its editable check during approval.
    // The proposal route maps the denial to 403 `root_not_editable`; the caller must return it, not drop it.
    #[must_use]
    pub fn deny(
        &self,
        principal: &Principal,
        action: Action,
        resource: &str,
        reason: DenyReason,
    ) -> ServiceError {
        self.denied(principal, action, resource, reason)
    }

    /// Whether `root` permits page-mutation writes: the gate's EDITABLE arm as a read-only PREDICATE, minting nothing
    /// and auditing nothing.
    ///
    /// It exists so a caller can ORDER the editable answer ahead of an availability failure without paying for a grant
    /// it is not ready to use yet. `editable = false` is TOPOLOGY and is knowable with the disk face-down; "the root is
    /// not serving" is a RETRYABLE condition. A surface that checks availability first would answer a permanently
    /// read-only root with "try again once it is back", which is a promise no retry can keep.
    pub fn editable(&self, root: &RootName) -> bool {
        (self.editable_of)(root)
    }

    /// The shared mutating gate refuses read-only requests before consulting roles or root topology.
    /// In open and enforced modes it records the pre-effect decision row, then mints the grant or fails with
    /// [`AccessDenied`]. The agent decide-first path and proposal degrade depend on this row.
    ///
    /// Open and enforced policy evaluate in this order (ADR-0011):
    ///  1. **AUTHN/ROLE** (enforced modes only): an Anonymous caller, or one with no subject-role or token row, denies
    ///     with [`DenyReason::Policy`]. Authn precedes topology, so a root's `editable` bit can never leak to an
    ///     unauthenticated prober and anonymous semantics do not change.
    ///  2. **EDITABLE** (open and enforced): `editable = false` is TOPOLOGY, not authorization - gating it
    ///     behind `enforced` would leave the flag unexercised in the loopback-dev default and in CI, which runs
    ///     auth-off. A `None` root SKIPS this arm (no registered root owns the target, so there is no topology to
    ///     consult - and every unrooted arm 404s before it can write).
    ///  3. **MATRIX** (enforced modes only): the role x action grid, [`DenyReason::Policy`].
    ///
    /// So: enforced anonymous x non-editable root = 401; off-mode anyone x non-editable root = 403 `root_not_editable`;
    /// enforced VIEWER x non-editable root = 403 `root_not_editable` (authenticated, so the bit may show).
    fn gate<G>(
        &self,
        principal: &Principal,
        action: Action,
        write_class: Option<WriteClass>,
        resource: &RootedResource,
        mint: impl FnOnce(&GrantMint) -> G,
    ) -> Result<G, ServiceError> {
        let audited = resource.audit();
        if self.mode == PolicyMode::ReadOnly {
            return Err(self.denied(principal, action, &audited, DenyReason::Policy));
        }
        let enforced = self.mode == PolicyMode::Enforced;
        let role = self.role_for(principal)?;
        if enforced && role.is_none() {
            return Err(self.denied(principal, action, &audited, DenyReason::Policy));
        }
        if let Some(write_class) = write_class
            && write_class.gated_by_editable()
            && let Some(root) = &resource.root
            && !(self.editable_of)(root)
        {
            return Err(self.denied(principal, action, &audited, DenyReason::RootNotEditable));
        }
        if enforced && !permits(role, action) {
            return Err(self.denied(principal, action, &audited, DenyReason::Policy));
        }
        self.audit
            .record(self.decision_row(principal, action, &audited, true))?;
        Ok(mint(&GrantMint { _private: () }))
    }

    /// Public refusals use the policy reason and skip audit so public traffic cannot grow the audit log.
    /// In other modes a failed audit write takes precedence over the denial.
    #[must_use]
    fn denied(
        &self,
        principal: &Principal,
        action: Action,
        resource: &str,
        reason: DenyReason,
    ) -> ServiceError {
        let reason = if self.mode == PolicyMode::ReadOnly {
            DenyReason::Policy
        } else {
            let row = self.decision_row(principal, action, resource, false);
            if let Err(failure) = self.audit.record(row) {
                return failure.into();
            }
            reason
        };
        // HTTP maps mutating denials to 401 or 403, checking reason before principal; MCP returns a denied result.
        AccessDenied {
            action,
            resource: resource.to_owned(),
            principal: principal.clone(),
            reason,
        }
        .into()
    }

    fn allows(&self, principal: &Principal, action: Action) -> Result<bool, StoreError> {
        Ok(match self.mode {
            PolicyMode::Open => true,
            PolicyMode::Enforced => permits(self.role_for(principal)?, action),
            PolicyMode::ReadOnly => action == Action::Read,
        })
    }

    /// The role of `principal` from the DB or token row ONLY (the non-escalation guarantee), or `None` (default deny):
    ///  - a human: its `subject_role` row.
    ///  - an agent: its token `mode` mapped onto the role axis (READ_ONLY to VIEWER; PROPOSE and COMMIT to EDITOR, which
    ///    grants both the EDIT and CREATE capability; the propose-vs-direct-commit ENFORCEMENT lives in the guarded
    ///    mutating facade via the `agentDirectCommit.globs` gate). `mode_of` re-checks the active predicate (not
    ///    revoked, not expired) at the clock's now on EVERY call, so a token revoked or expired after REST or MCP
    ///    authenticated the bearer has no active mode and no role, and an enforcing gate denies on that.
    ///  - `Anonymous`: `None`, so deny.
    fn role_for(&self, principal: &Principal) -> Result<Option<Role>, StoreError> {
        Ok(match principal {
            Principal::Human(human) => self.roles.role_of(&human.issuer, &human.external_id)?,
            Principal::Agent(agent) => self
                .api_tokens
                .mode_of(&agent.token_id, self.clock.now())?
                .map(to_role),
            Principal::Anonymous => None,
        })
    }

    fn decision_row(
        &self,
        principal: &Principal,
        action: Action,
        resource: &str,
        allowed: bool,
    ) -> AuditEntry {
        let (kind, issuer, external_id) = match principal {
            Principal::Human(human) => (
                "human",
                Some(human.issuer.clone()),
                Some(human.external_id.clone()),
            ),
            Principal::Agent(agent) => (
                "agent",
                Some(AGENT_ISSUER.to_owned()),
                Some(agent.token_id.clone()),
            ),
            Principal::Anonymous => ("anonymous", None, None),
        };
        AuditEntry {
            id: self.id_provider.next().value(),
            ts: self.clock.now(),
            principal_kind: kind.to_owned(),
            issuer,
            external_id,
            action: action.name().to_owned(),
            resource: resource.to_owned(),
            decision: if allowed { "allowed" } else { "denied" }.to_owned(),
        }
    }
}

/// VIEWER: READ and DISCUSS. EDITOR: those plus EDIT and CREATE. ADMIN: all, including PURGE, MANAGE and APPROVE.
/// Anonymous or no row: deny in enforced mode.
fn permits(role: Option<Role>, action: Action) -> bool {
    match role {
        None => false,
        Some(Role::Viewer) => matches!(action, Action::Read | Action::Discuss),
        Some(Role::Editor) => matches!(
            action,
            Action::Read | Action::Edit | Action::Create | Action::Discuss
        ),
        Some(Role::Admin) => true,
    }
}

fn to_role(mode: AgentMode) -> Role {
    match mode {
        AgentMode::ReadOnly => Role::Viewer,
        AgentMode::Propose | AgentMode::Commit => Role::Editor,
    }
}

fn agent_can_discuss(mode: Option<AgentMode>, operation: DiscussionAction) -> bool {
    mode.is_some_and(|mode| mode != AgentMode::ReadOnly)
        && operation != DiscussionAction::Reattach
        && operation != DiscussionAction::Purge
}

fn ownership_for(
    operation: DiscussionAction,
    role: Option<Role>,
    bypass: bool,
) -> DiscussionOwnership {
    // Starter actions are only tested for membership; iteration order is unobserved.
    let starter_action = matches!(
        operation,
        DiscussionAction::Resolve | DiscussionAction::Reopen | DiscussionAction::Reattach
    );
    if bypass {
        DiscussionOwnership::None
    } else if matches!(
        operation,
        DiscussionAction::Edit | DiscussionAction::Retract
    ) {
        DiscussionOwnership::Author
    } else if role == Some(Role::Viewer) && starter_action {
        DiscussionOwnership::Starter
    } else {
        DiscussionOwnership::None
    }
}

/// Which recorded identity a discussion mutation must match: none, the comment's author, or the discussion's starter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscussionOwnership {
    None,
    Author,
    Starter,
}

/// Authorization verbs; mutating checks mint typed grants, including DISCUSS/PURGE for discussions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Read,
    Edit,
    Create,
    Manage,
    Approve,
    Discuss,
    Purge,
}

impl Action {
    /// The persisted audit-action spelling, also used in the `AccessDenied` message.
    pub const fn name(self) -> &'static str {
        match self {
            Action::Read => "READ",
            Action::Edit => "EDIT",
            Action::Create => "CREATE",
            Action::Manage => "MANAGE",
            Action::Approve => "APPROVE",
            Action::Discuss => "DISCUSS",
            Action::Purge => "PURGE",
        }
    }
}

/// A discussion mutation, as the discussion gate authorizes it. Each records its audit row under
/// [`DiscussionAction::audit_action`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiscussionAction {
    Start,
    Comment,
    Edit,
    Retract,
    Resolve,
    Reopen,
    Reattach,
    Purge,
}

impl DiscussionAction {
    /// The [`Action`] the decision row records.
    pub const fn audit_action(self) -> Action {
        match self {
            DiscussionAction::Start
            | DiscussionAction::Comment
            | DiscussionAction::Edit
            | DiscussionAction::Retract
            | DiscussionAction::Resolve
            | DiscussionAction::Reopen
            | DiscussionAction::Reattach => Action::Discuss,
            DiscussionAction::Purge => Action::Purge,
        }
    }
}

/// The capability every grant constructor takes (`crate::principal::EditGrant::new` and the other four).
///
/// Its field is private, so only this module can build one, and `PolicyService`, which lives here, is the only
/// production mint site; the compiler holds that rule. `#![forbid(unsafe_code)]` stops this crate from forging one with
/// `transmute`.
// No Clone, Copy or Default: each would hand out a mint.
#[derive(Debug)]
pub struct GrantMint {
    _private: (),
}

impl GrantMint {
    /// The test seam behind `crate::principal::grant_for_tests` and its siblings. Other crates' tests reach it
    /// through the `test-mint` feature, which no release build may enable.
    #[cfg(any(test, feature = "test-mint"))]
    pub fn for_tests() -> GrantMint {
        GrantMint { _private: () }
    }
}

/// Why an [`AccessDenied`] fired: policy, non-editable root, unsupported backend, or configured-disabled discussions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DenyReason {
    Policy,
    RootNotEditable,
    DiscussionsUnsupported,
    DiscussionsDisabled,
}

impl DenyReason {
    /// The upper-snake-case name the `AccessDenied` message renders.
    pub const fn name(self) -> &'static str {
        match self {
            DenyReason::Policy => "POLICY",
            DenyReason::RootNotEditable => "ROOT_NOT_EDITABLE",
            DenyReason::DiscussionsUnsupported => "DISCUSSIONS_UNSUPPORTED",
            DenyReason::DiscussionsDisabled => "DISCUSSIONS_DISABLED",
        }
    }
}

/// A denied authorization decision, raised by `PolicyService` after any required audit write. The guarded
/// facade's edge maps it to 401 (`Principal::Anonymous`, no credential) or 403 (an authenticated but unauthorized
/// principal), keeping `PolicyService` transport-free. Failing (rather than returning a nullable grant) means a caller
/// cannot accidentally ignore a deny and still get a grant: there is no grant on this path.
///
/// `reason` distinguishes the role x action matrix deny ([`DenyReason::Policy`], the 401/403) from the per-root
/// topology denies (read-only, unsupported backend, or configured-disabled discussions, all 403). Callers always pass
/// it explicitly.
// HTTP maps denials to 401 or 403, checking reason before principal. The guarded read facade turns a denial
// into a null answer; MCP returns a denied result.
#[derive(Debug, Clone)]
pub struct AccessDenied {
    pub action: Action,
    pub resource: String,
    pub principal: Principal,
    pub reason: DenyReason,
}

impl fmt::Display for AccessDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "access denied: {} on '{}' for {} ({})",
            self.action.name(),
            self.resource,
            principal_class_name(&self.principal),
            self.reason.name()
        )
    }
}

impl Error for AccessDenied {}

/// The bare principal subtype name used in denial messages.
fn principal_class_name(principal: &Principal) -> &'static str {
    match principal {
        Principal::Human(_) => "Human",
        Principal::Agent(_) => "Agent",
        Principal::Anonymous => "Anonymous",
    }
}

/// A rooted operation whose root is NOT SERVING (ADR-0011): its disk vanished, its watcher died, it was already
/// gone at boot, or its name is DETACHED from `roots {}`. Mapped in ONE place - the `guarded {}` funnel and the two MCP
/// catch funnels - to 503 `root_unavailable` + `Retry-After`.
///
/// **A `RootUnavailable` may only become a RESPONSE on a path whose gate has already passed.** On any path that cannot
/// produce a response - a boot reconcile, a background rebuild - it must be CONTAINED, and the containment must be
/// named where the failure is raised. That is what keeps anonymous behavior byte-identical (shell/401/redirect) and
/// stops availability leaking to an unauthenticated prober: authn precedes topology on every surface.
///
/// `reason` is the TYPED health vocabulary, never a free-text string; the wire token is derived at the mapping sites
/// so the 503 envelope and the `/healthz` payload speak the same words. (It is `reason`, not `cause`: a cause, like
/// `Error::source`, is the chained failure, and it means something else entirely.)
// Raised by root-backed stores, root-loss classification, index reads, write pipelines and facade availability
// gates. HTTP maps it to 503 `root_unavailable`, the root-content route serves the shell, MCP returns an
// unavailable result, and the adoption command prints it.
#[derive(Debug, Clone)]
pub struct RootUnavailable {
    pub root: RootName,
    pub reason: UnavailableCause,
}

impl fmt::Display for RootUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "root '{}' is not serving ({})",
            self.root.value(),
            self.reason.name()
        )
    }
}

impl Error for RootUnavailable {}

/// A failure of a facade or request-path service. Each condition an edge answers differently is its own top-level
/// variant; every other failure is `Internal`, which the edges answer with their catch-all (REST 500
/// `internal_error`, MCP `internal`). Edge matches on this enum list every variant, so a new one fails to compile
/// there.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error(transparent)]
    Denied(#[from] AccessDenied),
    #[error(transparent)]
    RootUnavailable(#[from] RootUnavailable),
    #[error(transparent)]
    AbsenceUnverified(#[from] AbsenceUnverified),
    #[error(transparent)]
    AmbiguousPageId(#[from] AmbiguousPageId),
    #[error(transparent)]
    DiscussionReadFailed(#[from] DiscussionReadFailed),
    /// A discussion read refusal whose message is its refusal code.
    #[error("{}", .0.code)]
    DiscussionRefused(DiscussionRefusal),
    /// Any other failure, kept whole so the edge can log its source chain.
    #[error(transparent)]
    Internal(Box<dyn Error + Send + Sync>),
}

impl From<RootStoreError> for ServiceError {
    fn from(failure: RootStoreError) -> Self {
        match failure {
            RootStoreError::Unavailable(unavailable) => Self::RootUnavailable(unavailable),
            RootStoreError::Io(cause) => Self::Internal(Box::new(cause)),
            RootStoreError::Other(cause) => Self::Internal(cause),
            cause @ RootStoreError::IncompleteScan => Self::Internal(Box::new(cause)),
        }
    }
}

impl From<StoreError> for ServiceError {
    fn from(failure: StoreError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<CredentialError> for ServiceError {
    fn from(failure: CredentialError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<HistoryError> for ServiceError {
    fn from(failure: HistoryError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<IdentityDigestError> for ServiceError {
    fn from(failure: IdentityDigestError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<DiscussionPersistenceFailure> for ServiceError {
    fn from(failure: DiscussionPersistenceFailure) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<DiscussionCountError> for ServiceError {
    fn from(failure: DiscussionCountError) -> Self {
        match failure {
            DiscussionCountError::Scope(refusal) => Self::Internal(Box::new(refusal)),
            DiscussionCountError::Read(failure) => Self::DiscussionReadFailed(failure),
        }
    }
}

impl From<RowReadError> for ServiceError {
    fn from(failure: RowReadError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

/// A failed call against a root-backed file store (the content store, the discussion store, the discussion index's
/// publish). `Io` holds the I/O failures the root-loss classifier re-probes. A store that has already classified
/// itself as gone returns `Unavailable`.
#[derive(Debug, thiserror::Error)]
pub enum RootStoreError {
    #[error(transparent)]
    Unavailable(#[from] RootUnavailable),
    #[error(transparent)]
    Io(std::io::Error),
    #[error("mirror scan is incomplete")]
    IncompleteScan,
    #[error(transparent)]
    Other(Box<dyn Error + Send + Sync>),
}

impl From<IdentityDigestError> for RootStoreError {
    fn from(failure: IdentityDigestError) -> Self {
        Self::Other(Box::new(failure))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use time::OffsetDateTime;

    use super::*;
    use crate::history::HistoryCommandException;
    use crate::page::PageId;
    use crate::principal::{Agent, Human, MintedToken, TokenMinter};
    use crate::repository::{ApiTokenMeta, ApiTokenRow, SubjectRoleRow};
    use crate::root::{HistoryMode, Root, RootBackend, RootRegistry, RootedPath};
    use crate::service::ApiTokenService;
    use crate::service::setup_service::tests::{FakeStore, Sha256Hasher};

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    fn vanished(root: RootName) -> RootUnavailable {
        RootUnavailable {
            root,
            reason: UnavailableCause::Vanished,
        }
    }

    #[test]
    fn action_and_deny_reason_names_are_upper_snake_case() {
        let actions = [
            Action::Read,
            Action::Edit,
            Action::Create,
            Action::Manage,
            Action::Approve,
            Action::Discuss,
            Action::Purge,
        ];
        assert_eq!(
            actions.map(Action::name),
            [
                "READ", "EDIT", "CREATE", "MANAGE", "APPROVE", "DISCUSS", "PURGE"
            ]
        );
        let reasons = [
            DenyReason::Policy,
            DenyReason::RootNotEditable,
            DenyReason::DiscussionsUnsupported,
            DenyReason::DiscussionsDisabled,
        ];
        assert_eq!(
            reasons.map(DenyReason::name),
            [
                "POLICY",
                "ROOT_NOT_EDITABLE",
                "DISCUSSIONS_UNSUPPORTED",
                "DISCUSSIONS_DISABLED"
            ]
        );
    }

    // Only PURGE audits as PURGE; other discussion actions audit as DISCUSS.
    #[test]
    fn every_discussion_action_audits_as_discuss_except_purge() {
        let actions = [
            (DiscussionAction::Start, Action::Discuss),
            (DiscussionAction::Comment, Action::Discuss),
            (DiscussionAction::Edit, Action::Discuss),
            (DiscussionAction::Retract, Action::Discuss),
            (DiscussionAction::Resolve, Action::Discuss),
            (DiscussionAction::Reopen, Action::Discuss),
            (DiscussionAction::Reattach, Action::Discuss),
            (DiscussionAction::Purge, Action::Purge),
        ];
        for (operation, audited) in actions {
            assert_eq!(operation.audit_action(), audited, "{operation:?}");
        }
    }

    // Preserve the Plainbase 0.7 denial-message format.
    #[test]
    fn the_access_denied_message_names_the_principal_kind_and_the_reason() {
        let denied = |principal: Principal, reason: DenyReason| AccessDenied {
            action: Action::Edit,
            resource: "docs:guide.md".to_owned(),
            principal,
            reason,
        };
        let human = Principal::Human(Human {
            issuer: "builtin".to_owned(),
            external_id: "u1".to_owned(),
        });
        let agent = Principal::Agent(Agent {
            token_id: "pb_abc".to_owned(),
        });
        assert_eq!(
            denied(human, DenyReason::Policy).to_string(),
            "access denied: EDIT on 'docs:guide.md' for Human (POLICY)"
        );
        assert_eq!(
            denied(agent, DenyReason::RootNotEditable).to_string(),
            "access denied: EDIT on 'docs:guide.md' for Agent (ROOT_NOT_EDITABLE)"
        );
        assert_eq!(
            denied(Principal::Anonymous, DenyReason::DiscussionsDisabled).to_string(),
            "access denied: EDIT on 'docs:guide.md' for Anonymous (DISCUSSIONS_DISABLED)"
        );
    }

    // Preserve the Plainbase 0.7 root-unavailable message format.
    #[test]
    fn the_root_unavailable_message_names_the_root_and_the_cause() {
        assert_eq!(
            vanished(notes()).to_string(),
            "root 'notes' is not serving (VANISHED)"
        );
        let detached = RootUnavailable {
            root: RootName::PRIMARY,
            reason: UnavailableCause::Detached,
        };
        assert_eq!(
            detached.to_string(),
            "root 'docs' is not serving (DETACHED)"
        );
    }

    #[test]
    fn access_denied_lifts_to_denied() {
        let denied = AccessDenied {
            action: Action::Manage,
            resource: "admin".to_owned(),
            principal: Principal::Anonymous,
            reason: DenyReason::Policy,
        };
        let lifted = ServiceError::from(denied);
        assert!(matches!(
            &lifted,
            ServiceError::Denied(AccessDenied {
                action: Action::Manage,
                ..
            })
        ));
        assert_eq!(
            lifted.to_string(),
            "access denied: MANAGE on 'admin' for Anonymous (POLICY)"
        );
    }

    #[test]
    fn root_unavailable_lifts_to_root_unavailable() {
        let lifted = ServiceError::from(vanished(notes()));
        assert!(matches!(
            lifted,
            ServiceError::RootUnavailable(RootUnavailable {
                reason: UnavailableCause::Vanished,
                ..
            })
        ));
    }

    #[test]
    fn absence_unverified_lifts_to_absence_unverified() {
        let target = RootedPath {
            root: notes(),
            path: crate::content::TreePath::require("guide.md").unwrap(),
        };
        let lifted = ServiceError::from(AbsenceUnverified::at(&target));
        assert!(
            matches!(&lifted, ServiceError::AbsenceUnverified(absence) if absence.subject == "guide.md")
        );
    }

    #[test]
    fn ambiguous_page_id_lifts_to_ambiguous_page_id() {
        let ambiguous = AmbiguousPageId {
            id: PageId::require("0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01").unwrap(),
            candidates: vec![RootName::PRIMARY, notes()],
            has_retired_candidate: false,
        };
        let lifted = ServiceError::from(ambiguous);
        assert!(matches!(&lifted, ServiceError::AmbiguousPageId(a) if a.candidates.len() == 2));
    }

    #[test]
    fn discussion_read_failed_lifts_to_discussion_read_failed() {
        let lifted = ServiceError::from(DiscussionReadFailed::new(notes(), "unsynced"));
        assert!(matches!(&lifted, ServiceError::DiscussionReadFailed(f) if f.reason == "unsynced"));
    }

    #[test]
    fn a_refused_discussion_displays_its_code() {
        let refused = ServiceError::DiscussionRefused(DiscussionRefusal {
            status: 409,
            code: "discussion_resolved".to_owned(),
            candidate_roots: Vec::new(),
        });
        assert_eq!(refused.to_string(), "discussion_resolved");
    }

    #[test]
    fn a_store_unavailable_lifts_through_question_mark_to_root_unavailable() {
        fn store_call() -> Result<(), RootStoreError> {
            Err(vanished(notes()).into())
        }
        fn service_call() -> Result<(), ServiceError> {
            store_call()?;
            Ok(())
        }
        assert!(matches!(
            store_call(),
            Err(RootStoreError::Unavailable(RootUnavailable {
                reason: UnavailableCause::Vanished,
                ..
            }))
        ));
        assert!(matches!(
            service_call(),
            Err(ServiceError::RootUnavailable(RootUnavailable {
                reason: UnavailableCause::Vanished,
                ..
            }))
        ));
    }

    // A route that maps the git adapter's unknown revision to 404 finds it by walking the
    // source chain of `Internal`, so the conversion must keep the adapter's error reachable.
    #[test]
    fn an_internal_history_failure_keeps_the_adapter_error_on_the_source_chain() {
        let command = HistoryCommandException::with_source(
            "git diff failed",
            std::io::Error::other("unknown revision"),
        );
        let failure = ServiceError::from(HistoryError::Command(command));
        assert_eq!(failure.to_string(), "git diff failed");
        let mut next: Option<&(dyn Error + 'static)> = Some(&failure);
        let mut adapter = None;
        while let Some(error) = next {
            adapter = adapter.or(error.downcast_ref::<std::io::Error>());
            next = error.source();
        }
        let adapter = adapter.expect("the adapter error is on the source chain");
        assert_eq!(adapter.to_string(), "unknown revision");
    }

    #[test]
    fn every_other_port_failure_is_internal_with_its_text_kept() {
        let internal = |failure: ServiceError| match failure {
            ServiceError::Internal(cause) => cause.to_string(),
            other => panic!("expected Internal, got {other:?}"),
        };
        assert_eq!(
            internal(RootStoreError::Io(std::io::Error::other("EIO")).into()),
            "EIO"
        );
        assert_eq!(
            internal(RootStoreError::Other("bad marker".into()).into()),
            "bad marker"
        );
        assert_eq!(
            internal(StoreError::new("database is locked").into()),
            "database is locked"
        );
        assert_eq!(
            internal(HistoryError::Io(std::io::Error::other("git gone")).into()),
            "git gone"
        );
        assert_eq!(
            internal(DiscussionPersistenceFailure::new(std::io::Error::other("disk")).into()),
            "discussion persistence failed"
        );
        assert_eq!(
            internal(RowReadError::Decode("invalid root".into()).into()),
            "invalid root"
        );
    }

    // The policy, approve-matrix and discussion-policy tests run over in-memory tables, as the setup service tests do:
    // `FakeStore`'s role table mirrors `SubjectRole.sq`, `FakeTokens` mirrors `ApiTokens.sq` and `FakeAudit` mirrors
    // `AuditLog.sq`.

    /// The fixed test instant, 1_700_000_000_000 ms after the epoch.
    fn now() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap()
    }

    struct FixedClock;

    impl Clock for FixedClock {
        fn now(&self) -> OffsetDateTime {
            now()
        }
    }

    /// The `api_tokens` queries the policy reaches (`insert`, `modeOf`, `revoke`), as `ApiTokens.sq` has them; `id` is
    /// the primary key. The policy never calls the other four, which fail.
    #[derive(Default)]
    struct FakeTokens {
        rows: Mutex<Vec<ApiTokenRow>>,
    }

    impl ApiTokenRepository for FakeTokens {
        fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError> {
            let mut rows = self.rows.lock().unwrap();
            if rows.iter().any(|held| held.id == row.id) {
                return Err(StoreError::new("UNIQUE constraint failed: api_tokens.id"));
            }
            rows.push(row);
            Ok(())
        }

        fn find_by_id(&self, _: &str) -> Result<Option<ApiTokenRow>, StoreError> {
            Err(StoreError::new("not reached by the policy"))
        }

        /// `revoked_at IS NULL AND (expires_at IS NULL OR expires_at > :now)`.
        fn mode_of(&self, id: &str, now: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
            let rows = self.rows.lock().unwrap();
            let active = rows.iter().find(|row| {
                row.id == id
                    && row.revoked_at.is_none()
                    && row.expires_at.is_none_or(|expires| expires > now)
            });
            Ok(active.map(|row| row.mode))
        }

        fn agent_label_by_id(&self, _: &str) -> Result<Option<String>, StoreError> {
            Err(StoreError::new("not reached by the policy"))
        }

        fn touch_if_active(&self, _: &str, _: OffsetDateTime) -> Result<bool, StoreError> {
            Err(StoreError::new("not reached by the policy"))
        }

        fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
            let mut rows = self.rows.lock().unwrap();
            for row in rows.iter_mut().filter(|row| row.id == id) {
                row.revoked_at = Some(at);
            }
            Ok(())
        }

        fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
            Err(StoreError::new("not reached by the policy"))
        }
    }

    /// `audit_log` as `AuditLog.sq` has it: `id` is the primary key, and `recent` is `ORDER BY ts DESC, id DESC LIMIT`.
    #[derive(Default)]
    struct FakeAudit {
        rows: Mutex<Vec<AuditEntry>>,
    }

    impl AuditRepository for FakeAudit {
        fn record(&self, entry: AuditEntry) -> Result<(), StoreError> {
            let mut rows = self.rows.lock().unwrap();
            if rows.iter().any(|row| row.id == entry.id) {
                return Err(StoreError::new("UNIQUE constraint failed: audit_log.id"));
            }
            rows.push(entry);
            Ok(())
        }

        fn recent(&self, limit: i32) -> Result<Vec<AuditEntry>, StoreError> {
            let mut rows = self.rows.lock().unwrap().clone();
            // SQLite's BINARY collation compares TEXT byte by byte, as `str` does; a negative LIMIT is no limit.
            rows.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| b.id.cmp(&a.id)));
            rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
            Ok(rows)
        }
    }

    /// A role table and an audit log whose every call fails.
    struct Down;

    impl RoleRepository for Down {
        fn role_of(&self, _: &str, _: &str) -> Result<Option<Role>, StoreError> {
            Err(StoreError::new("roles down"))
        }

        fn upsert(&self, _: &str, _: &str, _: Role, _: OffsetDateTime) -> Result<(), StoreError> {
            Err(StoreError::new("roles down"))
        }

        fn all(&self) -> Result<Vec<SubjectRoleRow>, StoreError> {
            Err(StoreError::new("roles down"))
        }
    }

    impl AuditRepository for Down {
        fn record(&self, _: AuditEntry) -> Result<(), StoreError> {
            Err(StoreError::new("audit down"))
        }

        fn recent(&self, _: i32) -> Result<Vec<AuditEntry>, StoreError> {
            Err(StoreError::new("audit down"))
        }
    }

    /// A [`TokenMinter`] with a fixed id, `pb_x`, and a 32-byte hash of one repeated byte.
    struct FixedMinter {
        id: String,
        hash_byte: u8,
    }

    impl TokenMinter for FixedMinter {
        fn mint(&self) -> Result<MintedToken, CredentialError> {
            Ok(MintedToken {
                id: self.id.clone(),
                plaintext: "pb_x".to_owned(),
                secret_hash: [self.hash_byte; 32],
            })
        }
    }

    /// Serial ids `0190aaaa-bbbb-7ccc-8ddd-{n:012}`, starting at 0.
    fn serial_ids() -> Arc<dyn IdProvider> {
        ids_from("0190aaaa-bbbb-7ccc-8ddd-", 0)
    }

    /// Serial ids `01900000-0000-7000-8000-{n:012}`, starting at 1.
    fn test_ids() -> Arc<dyn IdProvider> {
        ids_from("01900000-0000-7000-8000-", 1)
    }

    fn ids_from(prefix: &'static str, start: usize) -> Arc<dyn IdProvider> {
        let next = AtomicUsize::new(start);
        Arc::new(move || {
            let n = next.fetch_add(1, Ordering::SeqCst);
            PageId::require(&format!("{prefix}{n:012}")).unwrap()
        })
    }

    /// One in-memory app database per test.
    struct World {
        roles: Arc<FakeStore>,
        tokens: Arc<FakeTokens>,
        audit: Arc<FakeAudit>,
    }

    impl World {
        fn new() -> Self {
            Self {
                roles: FakeStore::new(),
                tokens: Arc::default(),
                audit: Arc::default(),
            }
        }

        /// A policy over this world with discussions enabled in every root.
        fn policy(&self, ids: &Arc<dyn IdProvider>, enforced: bool) -> PolicyService {
            self.policy_with(ids, enforced, |_| true)
        }

        fn policy_with(
            &self,
            ids: &Arc<dyn IdProvider>,
            enforced: bool,
            discussions_enabled_of: impl Fn(&RootName) -> bool + Send + Sync + 'static,
        ) -> PolicyService {
            PolicyService::new(
                self.roles.clone(),
                self.tokens.clone(),
                self.audit.clone(),
                Arc::clone(ids),
                Arc::new(FixedClock),
                enforced,
                discussions_enabled_of,
            )
        }

        fn grant(&self, external_id: &str, role: Role) {
            self.roles
                .upsert("builtin", external_id, role, now())
                .unwrap();
        }

        /// An agent backed by a real token row minted through `ApiTokenService`.
        fn agent(&self, id: &str, mode: AgentMode, hash_byte: u8) -> Principal {
            let minter = FixedMinter {
                id: id.to_owned(),
                hash_byte,
            };
            let service = ApiTokenService::new(
                Arc::new(minter),
                Arc::new(Sha256Hasher),
                self.tokens.clone(),
                Arc::new(FixedClock),
            );
            let token_id = service.mint("agent", mode, None).unwrap().id;
            Principal::Agent(Agent { token_id })
        }

        fn revoke(&self, agent: &Principal) {
            let Principal::Agent(agent) = agent else {
                panic!("not an agent: {agent:?}");
            };
            self.tokens.revoke(&agent.token_id, now()).unwrap();
        }

        fn recent(&self, limit: i32) -> Vec<AuditEntry> {
            self.audit.recent(limit).unwrap()
        }

        /// The newest audit row, which must exist.
        fn latest(&self) -> AuditEntry {
            let [row]: [AuditEntry; 1] = self.recent(1).try_into().expect("exactly one row");
            row
        }
    }

    /// The failure must be `Denied`, not just any `Err`.
    fn access_denied<G>(result: Result<G, ServiceError>) -> AccessDenied {
        match result {
            Err(ServiceError::Denied(denied)) => denied,
            Err(other) => panic!("expected AccessDenied, got {other:?}"),
            Ok(_) => panic!("expected AccessDenied, got Ok"),
        }
    }

    fn internal_text<G>(result: Result<G, ServiceError>) -> String {
        match result {
            Err(ServiceError::Internal(cause)) => cause.to_string(),
            Err(other) => panic!("expected Internal, got {other:?}"),
            Ok(_) => panic!("expected Internal, got Ok"),
        }
    }

    fn human(external_id: &str) -> Principal {
        Principal::Human(Human {
            issuer: "builtin".to_owned(),
            external_id: external_id.to_owned(),
        })
    }

    fn unrooted(resource: &str) -> RootedResource {
        RootedResource {
            root: None,
            resource: resource.to_owned(),
        }
    }

    /// `check_edit` on an unrooted resource, which skips the editable check.
    fn edit(
        policy: &PolicyService,
        principal: &Principal,
        resource: &str,
    ) -> Result<EditGrant, ServiceError> {
        policy.check_edit(principal, WriteClass::PageEdit, &unrooted(resource))
    }

    /// `check_create` on an unrooted resource.
    fn create(
        policy: &PolicyService,
        principal: &Principal,
        resource: &str,
    ) -> Result<CreateGrant, ServiceError> {
        policy.check_create(principal, WriteClass::PageCreate, &unrooted(resource))
    }

    fn digest(issuer: &str, id: &str) -> Result<String, Box<dyn Error>> {
        let subject = SubjectKey::new(issuer, id)?;
        Ok(IdentityDigest::of(&subject)?)
    }

    /// Known facts for an open discussion in state `ok` with no page id.
    fn known(starter: Option<String>, author: Option<String>) -> DiscussionFacts {
        DiscussionFacts::Known {
            state: "ok".to_owned(),
            page_id: None,
            status: Some("open".to_owned()),
            starter_key: starter,
            author_key: author,
        }
    }

    /// An open discussion the human `owner` started and authored.
    fn owner_facts() -> Result<DiscussionFacts, Box<dyn Error>> {
        let owner = digest("builtin", "owner")?;
        Ok(known(Some(owner.clone()), Some(owner)))
    }

    fn discussion(resource: &str) -> RootedResource {
        RootedResource {
            root: Some(RootName::PRIMARY),
            resource: resource.to_owned(),
        }
    }

    /// Every [`DiscussionAction`], in declaration order.
    const DISCUSSION_ACTIONS: [DiscussionAction; 8] = [
        DiscussionAction::Start,
        DiscussionAction::Comment,
        DiscussionAction::Edit,
        DiscussionAction::Retract,
        DiscussionAction::Resolve,
        DiscussionAction::Reopen,
        DiscussionAction::Reattach,
        DiscussionAction::Purge,
    ];

    #[test]
    fn read_only_policy_denies_mutations_without_audit_rows() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), false).with_read_only();
        world.grant("admin", Role::Admin);
        let admin = human("admin");
        let agent = world.agent("pb_COMMIT", AgentMode::Commit, 0);
        let anonymous = Principal::Anonymous;
        let resource = discussion("page");
        let mut audit_count = 0;
        let mut observe = |call, result| {
            let rows = world.recent(-1);
            let new_count = rows.len() - audit_count;
            audit_count = rows.len();
            let decisions = rows
                .into_iter()
                .take(new_count)
                .map(|row| row.decision)
                .collect::<Vec<_>>();
            (call, result, decisions)
        };
        let observed = [
            observe(
                "check_edit",
                policy
                    .check_edit(&agent, WriteClass::PageEdit, &resource)
                    .map(|_| ()),
            ),
            observe(
                "check_create",
                policy
                    .check_create(&anonymous, WriteClass::PageCreate, &resource)
                    .map(|_| ()),
            ),
            observe("check_manage", policy.check_manage(&admin).map(|_| ())),
            observe(
                "check_approve",
                policy.check_approve(&admin, "proposal").map(|_| ()),
            ),
            observe(
                "check_discussion",
                policy
                    .check_discussion(
                        &agent,
                        DiscussionAction::Start,
                        &DiscussionFacts::Missing,
                        &resource,
                    )
                    .map(|_| ()),
            ),
            observe(
                "deny",
                Err(policy.deny(
                    &admin,
                    Action::Edit,
                    &resource.audit(),
                    DenyReason::RootNotEditable,
                )),
            ),
        ];
        assert!(
            observed.iter().all(|(_, result, rows)| matches!(
                result,
                Err(ServiceError::Denied(AccessDenied {
                    reason: DenyReason::Policy,
                    ..
                }))
            ) && rows.is_empty()),
            "{observed:#?}"
        );
    }

    #[test]
    fn read_only_policy_allows_anonymous_reads_without_audit_rows() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), false).with_read_only();
        policy.check_read(&Principal::Anonymous, "page").unwrap();
        assert!(world.recent(-1).is_empty());
    }

    // Role matrix. It runs enforced, over the unrooted arm, so it is about roles alone.

    #[test]
    fn the_full_role_x_action_matrix_for_a_human_subject() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        world.grant("viewer", Role::Viewer);
        world.grant("editor", Role::Editor);
        world.grant("admin", Role::Admin);

        // VIEWER: read only.
        policy.check_read(&human("viewer"), "p").unwrap();
        access_denied(edit(&policy, &human("viewer"), "p"));
        access_denied(create(&policy, &human("viewer"), "p"));
        access_denied(policy.check_manage(&human("viewer")));

        // EDITOR: read, edit and create, NOT manage.
        policy.check_read(&human("editor"), "p").unwrap();
        edit(&policy, &human("editor"), "p").unwrap();
        create(&policy, &human("editor"), "p").unwrap();
        access_denied(policy.check_manage(&human("editor")));

        // ADMIN: everything.
        policy.check_read(&human("admin"), "p").unwrap();
        edit(&policy, &human("admin"), "p").unwrap();
        create(&policy, &human("admin"), "p").unwrap();
        policy.check_manage(&human("admin")).unwrap();
    }

    #[test]
    fn anonymous_and_an_unknown_identity_no_subject_role_row_deny_everything() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        access_denied(policy.check_read(&Principal::Anonymous, "p"));
        access_denied(edit(&policy, &Principal::Anonymous, "p"));
        access_denied(policy.check_read(&human("ghost"), "p"));
        access_denied(policy.check_manage(&human("ghost")));
    }

    #[test]
    fn an_agents_mode_maps_onto_the_role_axis_read_only_viewer_propose_commit_editor() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        let read_only = world.agent("pb_READ_ONLY", AgentMode::ReadOnly, 0);
        policy.check_read(&read_only, "p").unwrap();
        access_denied(edit(&policy, &read_only, "p"));

        let propose = world.agent("pb_PROPOSE", AgentMode::Propose, 0);
        edit(&policy, &propose, "p").unwrap();
        create(&policy, &propose, "p").unwrap();
        access_denied(policy.check_manage(&propose));

        let commit = world.agent("pb_COMMIT", AgentMode::Commit, 0);
        edit(&policy, &commit, "p").unwrap();
        access_denied(policy.check_manage(&commit));
    }

    #[test]
    fn check_edit_returns_a_grant_on_allow_and_audits_exactly_one_allowed_row_check_read_audits_nothing()
     {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        world.grant("editor", Role::Editor);
        edit(&policy, &human("editor"), "page-1").unwrap();
        policy.check_read(&human("editor"), "page-1").unwrap();
        let rows = world.recent(10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].decision, "allowed");
        assert_eq!(rows[0].action, "EDIT");
        assert_eq!(rows[0].resource, "page-1");
        assert_eq!(rows[0].principal_kind, "human");
        assert_eq!(rows[0].external_id.as_deref(), Some("editor"));
    }

    #[test]
    fn a_denied_mutating_check_audits_exactly_one_denied_row_before_throwing() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        world.grant("viewer", Role::Viewer);
        access_denied(edit(&policy, &human("viewer"), "page-9"));
        let rows = world.recent(10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].decision, "denied");
        assert_eq!(rows[0].resource, "page-9");
    }

    #[test]
    fn non_escalation_a_role_admin_claim_has_zero_effect_privilege_is_only_the_subject_role_row() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        // The subject is an EDITOR in the DB. The ONLY place "admin" appears is a CLAIM, modeled here as the resource
        // string (the closest a non-escalation attacker can get to influencing the check through its inputs). The
        // verdict must come ONLY from the subject_role row, never the claim:
        world.grant("editor", Role::Editor);
        // An admin-screaming resource does NOT grant manage to an EDITOR.
        access_denied(policy.check_manage(&human("editor")));
        // And the EDITOR's genuine edit capability is unaffected by the claim (sanity that the claim neither elevates
        // nor demotes; the role row is the sole authority).
        edit(&policy, &human("editor"), "role: admin").unwrap();
    }

    // Approve matrix. It must run enforced: off mode short-circuits the whole matrix.

    #[test]
    fn admin_gets_an_approve_grant_and_the_audit_row_is_action_approve_decision_allowed() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        world.grant("admin", Role::Admin);
        policy
            .check_approve(&human("admin"), "proposal:p1:approve")
            .unwrap();
        let rows = world.recent(10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].action, "APPROVE");
        assert_eq!(rows[0].decision, "allowed");
        assert_eq!(rows[0].resource, "proposal:p1:approve");
    }

    #[test]
    fn viewer_editor_every_agent_mode_and_anonymous_are_denied_the_deny_row_is_written_before_the_throw()
     {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        world.grant("viewer", Role::Viewer);
        world.grant("editor", Role::Editor);
        let propose_agent = world.agent("pb_PROPOSE", AgentMode::Propose, 0);
        let commit_agent = world.agent("pb_COMMIT", AgentMode::Commit, 0);
        let read_only_agent = world.agent("pb_READ_ONLY", AgentMode::ReadOnly, 0);

        let denied = [
            human("viewer"),
            human("editor"),
            propose_agent,
            commit_agent,
            read_only_agent,
            Principal::Anonymous,
        ];
        for principal in &denied {
            access_denied(policy.check_approve(principal, "proposal:p1:approve"));
        }
        // One denied audit row per attempt, all action=APPROVE decision=denied (written before each failure).
        let rows = world.recent(20);
        assert_eq!(rows.len(), denied.len());
        assert!(rows.iter().all(|row| row.action == "APPROVE"));
        assert!(rows.iter().all(|row| row.decision == "denied"));
    }

    #[test]
    fn off_mode_enforced_false_lets_anonymous_and_an_ungranted_human_approve() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), false);
        // No failure: off mode opens the choke point (exactly why an enforced matrix test is mandatory).
        policy
            .check_approve(&Principal::Anonymous, "proposal:p1:approve")
            .unwrap();
        policy
            .check_approve(&human("nobody"), "proposal:p1:approve")
            .unwrap();
    }

    // A fixed token id stands in for a CSPRNG-minted agent token.
    #[test]
    fn check_approve_enforced_deny_allow_holds() {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);

        // ADMIN is allowed; an EDITOR and a PROPOSE agent are denied.
        world.grant("admin", Role::Admin);
        world.grant("editor", Role::Editor);
        policy
            .check_approve(&human("admin"), "proposal:p:approve")
            .unwrap();
        access_denied(policy.check_approve(&human("editor"), "proposal:p:approve"));

        let agent = world.agent("pb_ci", AgentMode::Propose, 0);
        access_denied(policy.check_approve(&agent, "proposal:p:approve"));
        access_denied(policy.check_approve(&Principal::Anonymous, "proposal:p:approve"));
    }

    // Discussion policy. The subject-conversion digest check is
    // `subject_key::tests::subject_conversion_matches_persisted_discussion_digests`.

    #[test]
    fn viewer_ownership_allows_only_matching_mutations_and_records_one_decision()
    -> Result<(), Box<dyn Error>> {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        world.grant("owner", Role::Viewer);
        world.grant("other", Role::Viewer);
        let resource = discussion("discussion/d/comment/c");

        let grant = policy
            .check_discussion(
                &human("owner"),
                DiscussionAction::Edit,
                &owner_facts()?,
                &resource,
            )
            .unwrap();
        assert_eq!(
            grant.relied_on().author,
            Some(SubjectKey::of(&human("owner")).unwrap())
        );
        access_denied(policy.check_discussion(
            &human("other"),
            DiscussionAction::Edit,
            &owner_facts()?,
            &resource,
        ));
        let rows: Vec<(String, String, String)> = (world.recent(10).into_iter())
            .map(|row| (row.action, row.resource, row.decision))
            .collect();
        let audited = format!("{}:discussion/d/comment/c", RootName::PRIMARY.value());
        let row = |decision: &str| ("DISCUSS".to_owned(), audited.clone(), decision.to_owned());
        assert_eq!(rows, [row("denied"), row("allowed")]);
        Ok(())
    }

    #[test]
    fn human_discussion_matrix_keeps_edits_author_owned_and_viewer_status_starter_owned()
    -> Result<(), Box<dyn Error>> {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        for (id, role) in [
            ("viewer", Role::Viewer),
            ("editor", Role::Editor),
            ("admin", Role::Admin),
        ] {
            world.grant(id, role);
        }
        let other_facts = known(
            Some(digest("builtin", "starter")?),
            Some(digest("builtin", "author")?),
        );
        let resource = discussion("discussion/d");
        let check = |id: &str, action: DiscussionAction, facts: &DiscussionFacts| {
            policy.check_discussion(&human(id), action, facts, &resource)
        };

        for id in ["viewer", "editor", "admin"] {
            check(id, DiscussionAction::Start, &DiscussionFacts::Missing).unwrap();
            check(id, DiscussionAction::Comment, &other_facts).unwrap();
            access_denied(check(id, DiscussionAction::Edit, &other_facts));
            access_denied(check(id, DiscussionAction::Retract, &other_facts));
        }
        access_denied(check("viewer", DiscussionAction::Resolve, &other_facts));
        check("editor", DiscussionAction::Resolve, &other_facts).unwrap();
        check("admin", DiscussionAction::Reopen, &other_facts).unwrap();
        access_denied(check("viewer", DiscussionAction::Reattach, &other_facts));
        check("editor", DiscussionAction::Reattach, &other_facts).unwrap();
        for id in ["viewer", "editor"] {
            access_denied(check(id, DiscussionAction::Purge, &other_facts));
        }
        check("admin", DiscussionAction::Purge, &DiscussionFacts::Unknown).unwrap();
        assert_eq!(world.recent(50).len(), 20);
        Ok(())
    }

    #[test]
    fn agent_mode_remains_live_and_separate_from_the_human_discuss_role()
    -> Result<(), Box<dyn Error>> {
        let world = World::new();
        let policy = world.policy(&serial_ids(), true);
        let read_only = world.agent("pb_READ_ONLY", AgentMode::ReadOnly, 0);
        let propose = world.agent("pb_PROPOSE", AgentMode::Propose, 0);
        let commit = world.agent("pb_COMMIT", AgentMode::Commit, 0);
        let resource = discussion("discussion/d");
        let other_facts = known(Some(digest("builtin", "other")?), None);
        let check = |principal: &Principal, action: DiscussionAction| {
            policy.check_discussion(principal, action, &other_facts, &resource)
        };

        assert_eq!(
            policy
                .check_discussion_read(&read_only, &resource, false)
                .unwrap(),
            None
        );
        access_denied(check(&read_only, DiscussionAction::Comment));
        for principal in [&propose, &commit] {
            check(principal, DiscussionAction::Comment).unwrap();
            check(principal, DiscussionAction::Resolve).unwrap();
            access_denied(check(principal, DiscussionAction::Reattach));
            access_denied(check(principal, DiscussionAction::Purge));
        }
        world.revoke(&propose);
        access_denied(policy.check_discussion_read(&propose, &resource, false));
        access_denied(check(&propose, DiscussionAction::Comment));
        Ok(())
    }

    #[test]
    fn off_mode_anonymous_bypasses_ownership_and_purge_with_no_relied_fact()
    -> Result<(), Box<dyn Error>> {
        let world = World::new();
        let policy = world.policy(&serial_ids(), false);
        let resource = discussion("discussion/d");
        let other_facts = known(
            Some(digest("builtin", "starter")?),
            Some(digest("builtin", "author")?),
        );
        for action in [
            DiscussionAction::Edit,
            DiscussionAction::Retract,
            DiscussionAction::Resolve,
            DiscussionAction::Reopen,
            DiscussionAction::Reattach,
        ] {
            let grant = policy
                .check_discussion(&Principal::Anonymous, action, &other_facts, &resource)
                .unwrap();
            assert_eq!(grant.relied_on(), &ReliedOn::default(), "{action:?}");
        }
        let purge = policy
            .check_discussion(
                &Principal::Anonymous,
                DiscussionAction::Purge,
                &DiscussionFacts::Unknown,
                &resource,
            )
            .unwrap();
        assert_eq!(purge.relied_on(), &ReliedOn::default());
        assert!(world.recent(10).iter().all(|row| row.decision == "allowed"));
        Ok(())
    }

    #[test]
    fn off_mode_agents_still_require_live_tokens_and_discussion_mode_capability()
    -> Result<(), Box<dyn Error>> {
        let world = World::new();
        let policy = world.policy(&serial_ids(), false);
        let read_only = world.agent("pb_off_READ_ONLY", AgentMode::ReadOnly, 0);
        let propose = world.agent("pb_off_PROPOSE", AgentMode::Propose, 0);
        let commit = world.agent("pb_off_COMMIT", AgentMode::Commit, 0);
        let resource = discussion("discussion/d");
        let other_facts = known(
            Some(digest("builtin", "other")?),
            Some(digest("builtin", "other")?),
        );
        let check = |principal: &Principal, action: DiscussionAction| {
            policy.check_discussion(principal, action, &other_facts, &resource)
        };

        assert_eq!(
            policy
                .check_discussion_read(&read_only, &resource, false)
                .unwrap(),
            None
        );
        access_denied(check(&read_only, DiscussionAction::Comment));
        for principal in [&propose, &commit] {
            check(principal, DiscussionAction::Resolve).unwrap();
            access_denied(check(principal, DiscussionAction::Edit));
            access_denied(check(principal, DiscussionAction::Reattach));
            access_denied(check(principal, DiscussionAction::Purge));
        }
        world.revoke(&propose);
        access_denied(policy.check_discussion_read(&propose, &resource, false));
        access_denied(check(&propose, DiscussionAction::Comment));
        let rows = world.recent(20);
        let count = |decision: &str| rows.iter().filter(|row| row.decision == decision).count();
        assert_eq!(count("allowed"), 2);
        assert_eq!(count("denied"), 8);
        Ok(())
    }

    #[test]
    fn configured_disable_precedes_mode_role_and_ownership_for_every_known_root_write()
    -> Result<(), Box<dyn Error>> {
        let world = World::new();
        world.grant("admin", Role::Admin);
        world.grant("viewer", Role::Viewer);
        let agents: Vec<Principal> = (AgentMode::ENTRIES.into_iter().zip(0u8..))
            .map(|(mode, ordinal)| {
                world.agent(&format!("pb_disabled_{}", mode.name()), mode, ordinal)
            })
            .collect();
        let callers: Vec<Principal> = [human("admin"), human("viewer")]
            .into_iter()
            .chain(agents.iter().cloned())
            .collect();
        let predicate_calls = Arc::new(AtomicUsize::new(0));
        let audit_ids = test_ids();
        let policy = |enforced: bool, editable: bool, object_backed: bool| {
            let calls = Arc::clone(&predicate_calls);
            world
                .policy_with(&audit_ids, enforced, move |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    false
                })
                .with_editable_of(move |_| editable)
                .with_object_backend_of(move |_| object_backed)
        };
        let calls = || predicate_calls.load(Ordering::SeqCst);
        let resource = discussion("discussion/d");
        let facts = owner_facts()?;

        for principal in &callers {
            let guarded = policy(true, true, false);
            assert_eq!(
                guarded
                    .check_discussion_read(principal, &resource, false)
                    .unwrap(),
                Some(DenyReason::DiscussionsDisabled)
            );
            for action in DISCUSSION_ACTIONS {
                let before = world.recent(500).len();
                let denied =
                    access_denied(guarded.check_discussion(principal, action, &facts, &resource));
                assert_eq!(denied.reason, DenyReason::DiscussionsDisabled);
                assert_eq!(world.recent(500).len(), before + 1);
                assert_eq!(world.latest().decision, "denied");
            }
        }
        for action in DISCUSSION_ACTIONS {
            let off = policy(false, true, false);
            let denied = access_denied(off.check_discussion(
                &Principal::Anonymous,
                action,
                &facts,
                &resource,
            ));
            assert_eq!(denied.reason, DenyReason::DiscussionsDisabled);
        }
        assert_eq!(
            policy(false, false, false)
                .check_discussion_read(&Principal::Anonymous, &resource, false)
                .unwrap(),
            Some(DenyReason::RootNotEditable)
        );
        assert_eq!(
            policy(false, true, true)
                .check_discussion_read(&Principal::Anonymous, &resource, false)
                .unwrap(),
            Some(DenyReason::DiscussionsUnsupported)
        );
        let before_earlier_topology = calls();
        for (guarded, reason) in [
            (policy(false, false, false), DenyReason::RootNotEditable),
            (
                policy(false, true, true),
                DenyReason::DiscussionsUnsupported,
            ),
        ] {
            let denied = access_denied(guarded.check_discussion(
                &Principal::Anonymous,
                DiscussionAction::Purge,
                &facts,
                &resource,
            ));
            assert_eq!(denied.reason, reason);
        }
        assert_eq!(calls(), before_earlier_topology);
        let before = calls();
        let anonymous = access_denied(policy(true, true, false).check_discussion(
            &Principal::Anonymous,
            DiscussionAction::Purge,
            &facts,
            &resource,
        ));
        assert_eq!(anonymous.reason, DenyReason::Policy);
        world.revoke(&agents[0]);
        let revoked = access_denied(policy(true, true, false).check_discussion(
            &agents[0],
            DiscussionAction::Comment,
            &facts,
            &resource,
        ));
        assert_eq!(revoked.reason, DenyReason::Policy);
        assert_eq!(calls(), before);
        Ok(())
    }

    #[test]
    fn null_root_missing_facts_preserve_caller_permissions_without_consulting_topology() {
        let world = World::new();
        world.grant("admin", Role::Admin);
        world.grant("viewer", Role::Viewer);
        let agents: Vec<(AgentMode, Principal)> = (AgentMode::ENTRIES.into_iter().zip(0u8..))
            .map(|(mode, ordinal)| {
                let agent = world.agent(&format!("pb_missing_{}", mode.name()), mode, ordinal);
                (mode, agent)
            })
            .collect();
        let predicate_calls = Arc::new(AtomicUsize::new(0));
        let audit_ids = test_ids();
        let policy = |enforced: bool| {
            let calls = Arc::clone(&predicate_calls);
            world.policy_with(&audit_ids, enforced, move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                false
            })
        };
        let callers: Vec<(Principal, bool)> = [
            (Principal::Anonymous, false),
            (human("admin"), true),
            (human("viewer"), true),
        ]
        .into_iter()
        .chain(agents.iter().map(|(_, agent)| (agent.clone(), true)))
        .collect();
        let resource = unrooted("discussion/missing");

        for (principal, enforced) in &callers {
            let guarded = policy(*enforced);
            for action in DISCUSSION_ACTIONS
                .into_iter()
                .filter(|action| *action != DiscussionAction::Start)
            {
                let mode = (agents.iter())
                    .find(|(_, agent)| agent == principal)
                    .map(|(mode, _)| *mode);
                let allowed = match mode {
                    Some(AgentMode::ReadOnly) => false,
                    Some(_) => {
                        action != DiscussionAction::Reattach && action != DiscussionAction::Purge
                    }
                    None if *principal == human("viewer") => action != DiscussionAction::Purge,
                    None => true,
                };
                let result = guarded.check_discussion(
                    principal,
                    action,
                    &DiscussionFacts::Missing,
                    &resource,
                );
                if allowed {
                    result.unwrap();
                } else {
                    access_denied(result);
                }
                let latest = world.latest();
                assert_eq!(latest.resource, resource.audit());
                assert_eq!(latest.decision, if allowed { "allowed" } else { "denied" });
            }
            assert_eq!(
                guarded
                    .check_discussion_read(principal, &resource, false)
                    .unwrap(),
                None
            );
        }
        assert_eq!(predicate_calls.load(Ordering::SeqCst), 0);
        let registry = RootRegistry::of(vec![Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: PathBuf::from("/roots/docs"),
            },
            true,
            HistoryMode::Off,
        )])
        .unwrap();
        let exact_predicate = move |name: &RootName| {
            registry
                .by_name(name)
                .is_some_and(|root| root.discussions_enabled)
        };
        let unknown = RootName::require("unknown").unwrap();
        assert!(!exact_predicate(&unknown));
        let defense = world
            .policy_with(&test_ids(), false, exact_predicate)
            .with_editable_of(|_| true)
            .with_object_backend_of(|_| false);
        let unknown_resource = RootedResource {
            root: Some(unknown),
            resource: "discussion/d".to_owned(),
        };
        assert_eq!(
            defense
                .check_discussion_read(&Principal::Anonymous, &unknown_resource, false)
                .unwrap(),
            Some(DenyReason::DiscussionsDisabled)
        );
    }

    // An audit write failure replaces the decision: a deny is `Internal`, never `Denied` with a missing row,
    // and an allow mints no grant.
    #[test]
    fn a_decision_row_that_cannot_be_written_is_internal_on_both_paths() {
        let world = World::new();
        world.grant("viewer", Role::Viewer);
        world.grant("editor", Role::Editor);
        let policy = PolicyService::new(
            world.roles.clone(),
            world.tokens.clone(),
            Arc::new(Down),
            serial_ids(),
            Arc::new(FixedClock),
            true,
            |_| true,
        );
        assert_eq!(
            internal_text(edit(&policy, &human("viewer"), "p")),
            "audit down"
        );
        assert_eq!(
            internal_text(edit(&policy, &human("editor"), "p")),
            "audit down"
        );
        let denied = policy.deny(&human("editor"), Action::Edit, "p", DenyReason::Policy);
        assert_eq!(internal_text::<()>(Err(denied)), "audit down");
    }

    // A failing role lookup escapes the checks before any row is written.
    #[test]
    fn a_role_lookup_failure_is_internal_and_writes_no_row() {
        let world = World::new();
        let policy = PolicyService::new(
            Arc::new(Down),
            world.tokens.clone(),
            world.audit.clone(),
            serial_ids(),
            Arc::new(FixedClock),
            true,
            |_| true,
        );
        assert_eq!(
            internal_text(edit(&policy, &human("editor"), "p")),
            "roles down"
        );
        assert_eq!(
            internal_text(policy.check_read(&human("editor"), "p")),
            "roles down"
        );
        assert!(world.recent(10).is_empty());
    }

    // In off mode, `allows` never asks for the role while the mutating gate always does, so only the latter
    // sees a failing role table.
    #[test]
    fn off_mode_check_read_skips_the_role_lookup_but_the_mutating_gate_does_not() {
        let world = World::new();
        let policy = PolicyService::new(
            Arc::new(Down),
            world.tokens.clone(),
            world.audit.clone(),
            serial_ids(),
            Arc::new(FixedClock),
            false,
            |_| true,
        );
        policy.check_read(&human("editor"), "p").unwrap();
        assert_eq!(
            internal_text(edit(&policy, &human("editor"), "p")),
            "roles down"
        );
        assert!(world.recent(10).is_empty());
    }

    // A blank subject part fails `SubjectKey::of` before the allowed row is written.
    #[test]
    fn a_blank_subject_key_is_internal_and_writes_no_row() -> Result<(), Box<dyn Error>> {
        let world = World::new();
        let policy = world.policy(&serial_ids(), false);
        let checked = policy.check_discussion(
            &human(" "),
            DiscussionAction::Edit,
            &owner_facts()?,
            &discussion("discussion/d"),
        );
        assert_eq!(internal_text(checked), "id must not be blank");
        assert!(world.recent(10).is_empty());
        Ok(())
    }

    // Gate order is authentication, editable root, then matrix. Each denial is audited once against the
    // rooted resource; a gate without a write class skips the root check.
    #[test]
    fn the_gate_denies_authn_before_an_uneditable_root_and_the_root_before_the_matrix() {
        let world = World::new();
        world.grant("viewer", Role::Viewer);
        let ids = serial_ids();
        let enforced = world.policy(&ids, true).with_editable_of(|_| false);
        let open = world.policy(&ids, false).with_editable_of(|_| false);
        let rooted = RootedResource {
            root: Some(RootName::require("notes").unwrap()),
            resource: "p".to_owned(),
        };
        let reason = |denied: AccessDenied| denied.reason;

        let anonymous = enforced.check_edit(&Principal::Anonymous, WriteClass::PageEdit, &rooted);
        assert_eq!(reason(access_denied(anonymous)), DenyReason::Policy);
        let off = open.check_edit(&Principal::Anonymous, WriteClass::AssetWrite, &rooted);
        assert_eq!(reason(access_denied(off)), DenyReason::RootNotEditable);
        let viewer = enforced.check_create(&human("viewer"), WriteClass::PageCreate, &rooted);
        assert_eq!(reason(access_denied(viewer)), DenyReason::RootNotEditable);
        let unrooted_viewer =
            enforced.check_edit(&human("viewer"), WriteClass::PageEdit, &unrooted("p"));
        assert_eq!(reason(access_denied(unrooted_viewer)), DenyReason::Policy);
        open.check_manage(&Principal::Anonymous).unwrap();

        let rows: Vec<(String, String)> = (world.recent(10).into_iter().rev())
            .map(|row| (row.resource, row.decision))
            .collect();
        let row = |resource: &str, decision: &str| (resource.to_owned(), decision.to_owned());
        assert_eq!(
            rows,
            [
                row("notes:p", "denied"),
                row("notes:p", "denied"),
                row("notes:p", "denied"),
                row("p", "denied"),
                row("admin", "allowed"),
            ]
        );
    }

    // `deny` writes one denied row; `editable` audits nothing.
    #[test]
    fn deny_records_one_denied_row_and_editable_audits_nothing() {
        let world = World::new();
        let policy = world
            .policy(&serial_ids(), true)
            .with_editable_of(|root| *root == RootName::PRIMARY);
        let notes = RootName::require("notes").unwrap();
        let failure = policy.deny(
            &human("editor"),
            Action::Edit,
            "notes:p",
            DenyReason::RootNotEditable,
        );
        let denied = access_denied::<()>(Err(failure));
        assert_eq!(denied.reason, DenyReason::RootNotEditable);
        assert!(policy.editable(&RootName::PRIMARY));
        assert!(!policy.editable(&notes));
        let rows = world.recent(10);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (
                rows[0].action.as_str(),
                rows[0].resource.as_str(),
                rows[0].decision.as_str()
            ),
            ("EDIT", "notes:p", "denied")
        );
    }

    // A preview fails with the topology reason and a plain read returns it. A revoked agent fails with POLICY
    // first; none of these paths writes a row.
    #[test]
    fn a_preview_read_fails_with_its_topology_reason_and_discussion_reads_write_no_row() {
        let world = World::new();
        let policy = world
            .policy(&serial_ids(), false)
            .with_editable_of(|_| false);
        let resource = discussion("discussion/d");
        let refused =
            access_denied(policy.check_discussion_read(&Principal::Anonymous, &resource, true));
        assert_eq!(refused.action, Action::Read);
        assert_eq!(refused.reason, DenyReason::RootNotEditable);
        assert_eq!(refused.resource, resource.audit());
        assert_eq!(
            policy
                .check_discussion_read(&Principal::Anonymous, &resource, false)
                .unwrap(),
            Some(DenyReason::RootNotEditable)
        );
        let agent = world.agent("pb_gone", AgentMode::Commit, 0);
        world.revoke(&agent);
        let revoked = access_denied(policy.check_discussion_read(&agent, &resource, true));
        assert_eq!(revoked.reason, DenyReason::Policy);
        assert!(world.recent(10).is_empty());
    }

    // Off mode skips `enforced && role == null`, so a revoked agent's POLICY denial comes from `mode == null`,
    // before an object-backed or discussions-disabled root is checked. A live agent on those roots gets the
    // topology reason, confirming the roots also deny access.
    #[test]
    fn off_mode_a_revoked_agent_is_denied_for_policy_before_the_root_topology()
    -> Result<(), Box<dyn Error>> {
        let world = World::new();
        let ids = serial_ids();
        let revoked = world.agent("pb_revoked", AgentMode::Commit, 0);
        world.revoke(&revoked);
        let live = world.agent("pb_live", AgentMode::Commit, 1);
        let resource = discussion("discussion/d");
        let facts = owner_facts()?;
        let roots = [
            (
                world.policy(&ids, false).with_object_backend_of(|_| true),
                DenyReason::DiscussionsUnsupported,
            ),
            (
                world.policy_with(&ids, false, |_| false),
                DenyReason::DiscussionsDisabled,
            ),
        ];
        for (policy, topology) in roots {
            for action in DISCUSSION_ACTIONS {
                let denied =
                    access_denied(policy.check_discussion(&revoked, action, &facts, &resource));
                assert_eq!(denied.reason, DenyReason::Policy, "{action:?}");
                let control =
                    access_denied(policy.check_discussion(&live, action, &facts, &resource));
                assert_eq!(control.reason, topology, "{action:?}");
            }
        }
        Ok(())
    }
}
