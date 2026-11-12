//! Port of `server/src/main/kotlin/com/plainbase/domain/service/PolicyService.kt`.
//!
//! Only the authorization vocabulary and the error types so far: `Action`, `DiscussionAction`, `DenyReason`,
//! `AccessDenied` and `RootUnavailable` from the Kotlin file, plus the Rust-only `ServiceError`, `RootStoreError` and
//! `GrantMint` (the grant-mint capability). `PolicyService` and `DiscussionOwnership` are a later unit.

use std::error::Error;
use std::fmt;

use crate::discussion::{DiscussionPersistenceFailure, RowReadError};
use crate::history::HistoryError;
use crate::principal::Principal;
use crate::repository::StoreError;
use crate::root::{RootName, UnavailableCause};
use crate::service::{AbsenceUnverified, AmbiguousPageId, DiscussionReadFailed, DiscussionRefusal};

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
    /// The Kotlin enum name. The audit row stores it in its `action` column (PolicyService.kt:284), so it is a
    /// persisted spelling, and the `AccessDenied` message names it.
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
    /// Kotlin `auditAction`: the [`Action`] the decision row records.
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
/// production mint site. Kotlin keeps that rule with `internal` grant constructors plus a source scan over production
/// files (GrantUnforgeabilityTest); here the compiler holds it. `#![forbid(unsafe_code)]` stops this crate from
/// forging one with `transmute`.
// No Clone, Copy or Default: each would hand out a mint.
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
    /// The Kotlin enum name, as the `AccessDenied` message renders it.
    pub const fn name(self) -> &'static str {
        match self {
            DenyReason::Policy => "POLICY",
            DenyReason::RootNotEditable => "ROOT_NOT_EDITABLE",
            DenyReason::DiscussionsUnsupported => "DISCUSSIONS_UNSUPPORTED",
            DenyReason::DiscussionsDisabled => "DISCUSSIONS_DISABLED",
        }
    }
}

/// A denied authorization decision, raised by `PolicyService` AFTER the denied audit row is written. The guarded
/// facade's edge maps it to 401 (`Principal::Anonymous`, no credential) or 403 (an authenticated but unauthorized
/// principal), keeping `PolicyService` transport-free. Failing (rather than returning a nullable grant) means a caller
/// cannot accidentally ignore a deny and still get a grant: there is no grant on this path.
///
/// `reason` distinguishes the role x action matrix deny ([`DenyReason::Policy`], the 401/403) from the per-root
/// topology denies (read-only, unsupported backend, or configured-disabled discussions, all 403). Kotlin defaults it to
/// `POLICY`; callers here pass it explicitly.
// hazard 11: Kotlin throws this from PolicyService.kt:75, :168, :173 and :248. RouteSupport.kt:375-400 contains it as
// 401/403 (reason checked before principal), GuardedReadFacade.kt:354 turns a deny into null, and
// PlainbaseMcpServer.kt:348 maps it to `deniedResult`.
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

// hazard 13: Kotlin renders `principal::class.simpleName`, the bare subtype name.
fn principal_class_name(principal: &Principal) -> &'static str {
    match principal {
        Principal::Human(_) => "Human",
        Principal::Agent(_) => "Agent",
        Principal::Anonymous => "Anonymous",
    }
}

/// A rooted operation whose root is NOT SERVING (ADR-0011 D5): its disk vanished, its watcher died, it was already
/// gone at boot, or its name is DETACHED from `roots {}`. Mapped in ONE place - the `guarded {}` funnel and the two MCP
/// catch funnels - to 503 `root_unavailable` + `Retry-After`.
///
/// **A `RootUnavailable` may only become a RESPONSE on a path whose gate has already passed.** On any path that cannot
/// produce a response - a boot reconcile, a background rebuild - it must be CONTAINED, and the containment must be
/// named where the failure is raised. That is what keeps anonymous behavior byte-identical (shell/401/redirect) and
/// stops availability leaking to an unauthenticated prober: authn precedes topology on every surface.
///
/// `reason` is the TYPED health vocabulary, never a free-text string; the wire token is derived at the mapping sites
/// so the 503 envelope and the `/healthz` payload speak the same words. (It is `reason`, not `cause`: Kotlin's
/// `Throwable.cause`, like `Error::source` here, is the chained failure, and it means something else entirely.)
// hazard 11: Kotlin throws this from many sites (`rg "throw RootUnavailable"`), for example the stores
// (LocalContentStore.kt:285, :618, :770, :844, LocalDiscussionStore.kt:964), RootLossClassifier.kt:73, IndexBuilder.kt:614
// and :618, WritePipeline.kt:248, the services' `ContentRead.RootDown` arms (ProposalService.kt:100, DiscussionWriter.kt:441)
// and the facade gates (GuardedReadFacade.kt:391-392, GuardedMutatingFacade.kt:363-364, GuardedProposalFacade.kt:321-322).
// RouteSupport.kt:401 answers 503 `root_unavailable`, RootContentRoute.kt:66-70 serves the shell, PlainbaseMcpServer.kt:349
// maps it to `unavailableResult`, and AdoptCommand.kt:259 prints it.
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
/// variant; every other failure is `Internal`, which the edges answer as Kotlin's catch-all does (REST 500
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
    /// Kotlin's `DiscussionReadRefused`, whose message is the refusal code (DiscussionReadRefused.kt:6).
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
        }
    }
}

impl From<StoreError> for ServiceError {
    fn from(failure: StoreError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<HistoryError> for ServiceError {
    fn from(failure: HistoryError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<DiscussionPersistenceFailure> for ServiceError {
    fn from(failure: DiscussionPersistenceFailure) -> Self {
        Self::Internal(Box::new(failure))
    }
}

impl From<RowReadError> for ServiceError {
    fn from(failure: RowReadError) -> Self {
        Self::Internal(Box::new(failure))
    }
}

/// A failed call against a root-backed file store (the content store, the discussion store, the discussion index's
/// publish). `Io` holds only failures Kotlin raises as an `IOException`, because those are the root-loss candidates
/// the classifier re-probes (RootLossClassifier.kt:65); a store that has already classified itself as gone returns
/// `Unavailable`; anything else is `Other`.
#[derive(Debug, thiserror::Error)]
pub enum RootStoreError {
    #[error(transparent)]
    Unavailable(#[from] RootUnavailable),
    #[error(transparent)]
    Io(std::io::Error),
    #[error(transparent)]
    Other(Box<dyn Error + Send + Sync>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::HistoryCommandException;
    use crate::page::PageId;
    use crate::principal::{Agent, Human};
    use crate::root::RootedPath;

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    fn vanished(root: RootName) -> RootUnavailable {
        RootUnavailable {
            root,
            reason: UnavailableCause::Vanished,
        }
    }

    // Not in the Kotlin suite.
    #[test]
    fn action_and_deny_reason_names_are_the_kotlin_enum_names() {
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

    // Not in the Kotlin suite. Expected values from PolicyService.kt:318-327: only PURGE audits as PURGE.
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

    // Not in the Kotlin suite. Expected text from the PolicyService.kt:345 template.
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

    // Not in the Kotlin suite. Expected text from the PolicyService.kt:366 template.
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

    // Not in the Kotlin suite.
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

    // Not in the Kotlin suite.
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

    // Not in the Kotlin suite.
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

    // Not in the Kotlin suite.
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

    // Not in the Kotlin suite.
    #[test]
    fn discussion_read_failed_lifts_to_discussion_read_failed() {
        let lifted = ServiceError::from(DiscussionReadFailed::new(notes(), "unsynced"));
        assert!(matches!(&lifted, ServiceError::DiscussionReadFailed(f) if f.reason == "unsynced"));
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_refused_discussion_displays_its_code() {
        let refused = ServiceError::DiscussionRefused(DiscussionRefusal {
            status: 409,
            code: "discussion_resolved".to_owned(),
            candidate_roots: Vec::new(),
        });
        assert_eq!(refused.to_string(), "discussion_resolved");
    }

    // Not in the Kotlin suite.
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

    // Not in the Kotlin suite. A route that maps the git adapter's unknown revision to 404 finds it by walking the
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

    // Not in the Kotlin suite.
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
}
