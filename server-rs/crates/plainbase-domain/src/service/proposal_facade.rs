//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ProposalFacade.kt`.

use crate::content::TreePath;
use crate::page::{PageId, ProposalId};
use crate::principal::Principal;
use crate::root::RootName;
use crate::service::{
    ApplyOutcome, ProposalService, ProposalSummaryView, ProposalView, ProposeOutcome,
    RebaseOutcome, RejectOutcome, ServiceError,
};

/// The guarded PROPOSE and decision surface. Every method takes a [`Principal`], calls the matching `PolicyService`
/// check first, mints the typed grant, and passes it into the grant-demanded `ProposalService` method.
/// Kotlin's `GuardedProposalFacade` implements this trait. The Rust `plainbase_guard::GuardedProposalFacade`
/// implements the whole trait.
///
/// The gates, as Kotlin has them:
/// - `propose` is gated by `check_edit` (an edit) or `check_create` (a create). An agent in PROPOSE or COMMIT mode is
///   permitted and READ_ONLY is denied. A human EDITOR or ADMIN is permitted, and in `auth.mode=off` Anonymous is too.
/// - `reject` is gated by `check_approve` (ADMIN only).
/// - `list` and `get` are gated by `check_read` (VIEWER and above).
///
/// `propose`, `reject`, `list` and `get` store or read proposal rows only. Live base-hash and drift reads go through
/// `ProposalBaseReader`. `approve` and `rebase` mutate the content tree: `approve` routes the EDIT write through the
/// guarded mutating path.
///
/// Each method returns `Result<_, ServiceError>`: Kotlin throws `AccessDenied` from every gate, and the conditions the
/// reads and writes behind a gate throw reach the edge the same way.
pub trait ProposalFacade: Send + Sync {
    #[doc(hidden)]
    fn shares_proposal_service_for_tests(&self, _proposals: &ProposalService) -> bool {
        false
    }

    /// Authorizes and routes the command to `propose_edit` or `propose_create`. The author snapshot is resolved from
    /// the principal.
    fn propose(
        &self,
        principal: &Principal,
        command: ProposeCommand,
    ) -> Result<ProposeOutcome, ServiceError>;

    /// Authorizes (`check_approve`, admin only) and rejects the pending proposal `id`.
    fn reject(
        &self,
        principal: &Principal,
        id: ProposalId,
        comment: Option<&str>,
    ) -> Result<RejectOutcome, ServiceError>;

    /// Authorizes (`check_approve`, admin only) and applies the pending proposal `id`: claims PENDING to APPLYING,
    /// drives the guarded content write, and stamps the terminal status. Applies both an EDIT (the guarded `save`) and
    /// a CREATE (the guarded `create` under `WriteOrigin::ProposalApply`, which bypasses the agent glob gate so an
    /// approved out-of-glob create still lands).
    fn approve(&self, principal: &Principal, id: ProposalId) -> Result<ApplyOutcome, ServiceError>;

    /// Authorizes (`check_approve`, admin only) and rebases the conflicted proposal `id`: re-pins the base and
    /// recomputes the diff.
    fn rebase(&self, principal: &Principal, id: ProposalId) -> Result<RebaseOutcome, ServiceError>;

    /// Authorizes (`check_read`) and lists every proposal, newest first, with its live `base_drifted` flag.
    fn list(&self, principal: &Principal) -> Result<Vec<ProposalSummaryView>, ServiceError>;

    /// Authorizes (`check_read`) and returns the full proposal view for `id`, or `None`.
    fn get(
        &self,
        principal: &Principal,
        id: ProposalId,
    ) -> Result<Option<ProposalView>, ServiceError>;
}

/// The pinned audit `resource` strings for the proposal gates. Kotlin pins them so audit rows and deny messages are
/// deterministic. `propose` audits `"proposal"`; the per-id gates name the id, so a denied decision traces back to the
/// proposal it targeted.
#[derive(Debug)]
pub struct ProposalCommandResource;

impl ProposalCommandResource {
    pub const PROPOSE: &'static str = "proposal";
    pub const LIST: &'static str = "proposal:list";

    pub fn detail(id: ProposalId) -> String {
        format!("proposal:{}", id.value())
    }

    pub fn approve(id: ProposalId) -> String {
        format!("proposal:{}:approve", id.value())
    }

    // The apply path uses a resource distinct from `approve`, which reject's `check_approve` also uses. The audit row
    // then tells an apply's approval from a reject's approval; both ride `check_approve`.
    pub fn apply(id: ProposalId) -> String {
        format!("proposal:{}:apply", id.value())
    }

    pub fn rebase(id: ProposalId) -> String {
        format!("proposal:{}:rebase", id.value())
    }
}

/// A validated propose command. The route validates the request shape and builds one of these. The semantic checks
/// that stay with the facade and service (an edit's `target_path` mismatch, base-hash staleness, a missing target) run
/// on it.
#[derive(Debug, Clone)]
pub enum ProposeCommand {
    Edit(Edit),
    Create(Create),
}

// No `PartialEq` is derived: the JVM server compares command byte arrays by identity, while a derived
// comparison would compare contents. No caller compares commands.

/// An edit proposal. `page_id` is authoritative; `client_target_path` is the optional client path the service checks
/// against the server-resolved target.
///
/// `root` is the optional `?root=` pin. A null pin resolves the owning root from the id map first. A present pin is
/// durable-validated (registered and live), and a pin that does not hold the id answers `StaleBase`. The degrade path
/// also sets it: the auto-proposal keeps the write's pin.
///
/// No default, matching `SaveRequest.expectedRoot` and `MutatingFacade.writeAsset`. A pin's only possible default is the
/// permissive unpinned one, so an omitted pin must be a compile error, not a silent widening of which root a proposal
/// may be filed against. Every construction site names it.
#[derive(Debug, Clone)]
pub struct Edit {
    pub page_id: PageId,
    pub base_hash: String,
    pub client_target_path: Option<TreePath>,
    pub proposed_content: Vec<u8>,
    pub rationale: String,
    pub root: Option<RootName>,
}

/// A create proposal. `root` and `target_path` are authoritative: no page exists yet. `page_id` is the server-minted id.
/// It is `None` on the explicit-propose path, where the facade mints it and patches it into the blob. It is `Some` on
/// the degrade path, where the create route already minted it and baked it into the bytes, so the facade stores both
/// verbatim.
///
/// `root` is a required, explicit wire field with no default, and is never inferred from the first path segment. The
/// same rule `POST /pages` follows: silently retargeting a write because a field was omitted, or a folder name matches
/// a root name, is not acceptable where bytes land. The shared parser validates it against the registry, and the degrade
/// path inherits a legal root from its already-validated create intent.
///
/// Contract: when `page_id` is `Some`, it must already be materialized into `proposed_content`'s `id:` frontmatter line.
/// The row stores the bytes verbatim and apply writes them verbatim, so the stored id and the on-disk id agree only if
/// the caller baked it in first. Both current callers do, so no runtime re-scan validates this here.
#[derive(Debug, Clone)]
pub struct Create {
    pub root: RootName,
    pub target_path: TreePath,
    pub proposed_content: Vec<u8>,
    pub rationale: String,
    pub page_id: Option<PageId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite: the facade is held as a trait object, so it must stay object-safe and shareable.
    #[test]
    fn the_facade_is_object_safe_and_shareable() {
        fn assert_shareable<T: ?Sized + Send + Sync>() {}
        assert_shareable::<dyn ProposalFacade>();
        let facade: Option<&dyn ProposalFacade> = None;
        assert!(facade.is_none());
    }

    // Not in the Kotlin suite: pins the audit resource strings the gates write, which the audit rows and deny messages
    // depend on.
    #[test]
    fn the_audit_resource_strings_are_the_kotlin_strings() {
        let id = ProposalId::require("0190a000-0000-4000-8000-000000000001").expect("valid id");

        assert_eq!(ProposalCommandResource::PROPOSE, "proposal");
        assert_eq!(ProposalCommandResource::LIST, "proposal:list");
        assert_eq!(
            ProposalCommandResource::detail(id),
            "proposal:0190a000-0000-4000-8000-000000000001"
        );
        assert_eq!(
            ProposalCommandResource::approve(id),
            "proposal:0190a000-0000-4000-8000-000000000001:approve"
        );
        assert_eq!(
            ProposalCommandResource::apply(id),
            "proposal:0190a000-0000-4000-8000-000000000001:apply"
        );
        assert_eq!(
            ProposalCommandResource::rebase(id),
            "proposal:0190a000-0000-4000-8000-000000000001:rebase"
        );
    }
}
