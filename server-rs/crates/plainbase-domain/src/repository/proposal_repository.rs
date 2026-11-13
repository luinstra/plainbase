//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/ProposalRepository.kt`.

use time::OffsetDateTime;

use crate::content::TreePath;
use crate::page::{PageId, ProposalId};
use crate::repository::StoreError;
use crate::root::RootName;

/// The at-rest store for agent proposals. Lives in the APP database (`plainbase.db`): the review queue is security
/// truth, like the `api_tokens` table, NEVER disposable `search.db` (ADR-0004). Author attribution is DENORMALIZED and
/// SNAPSHOTTED ([`ProposalRow::author_issuer`] and the rest), never a foreign key to revocable tokens or users, so a
/// terminal proposal's authorship survives revocation.
///
/// This is a TRUSTED persistence detail: its mutators take NO grant (like the API token store); the demanded-grant
/// floor lives at the `ProposalService` boundary.
/// Status compare-and-set methods return true exactly when one row matches the required source status; a missing id
/// or any other status returns false without changes. Each update preserves every column it does not name below.
/// Timestamps are stored and read at epoch-millisecond precision, including ordering comparisons.
pub trait ProposalRepository: Send + Sync {
    /// Persists every supplied column without normalizing status or metadata; duplicate ids fail. Callers build fresh
    /// PENDING rows with no decision, approver or applied columns.
    fn insert(&self, row: ProposalRow) -> Result<(), StoreError>;

    /// The full row for `id` (including `proposed_content` and `diff_artifact`), or `None` if unknown: the
    /// `get_change` path.
    fn find_by_id(&self, id: ProposalId) -> Result<Option<ProposalRow>, StoreError>;

    /// Every proposal as a SUMMARY row (the `list_changes` source), ordered by `created_at DESC, id DESC`.
    /// Deliberately NOT [`ProposalRow`]: a list must never overfetch every `proposed_content` blob and `diff_artifact`.
    fn all(&self) -> Result<Vec<ProposalSummaryRow>, StoreError>;

    /// The reject decision (conditional on PENDING): flips PENDING to REJECTED and stamps approver, comment and
    /// `decided_at`. Returns true iff exactly one row was updated (the row was PENDING); false means it was already
    /// non-PENDING or gone.
    fn reject(
        &self,
        id: ProposalId,
        approver_issuer: &str,
        approver_external_id: &str,
        comment: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError>;

    /// The frozen status compare-and-set that claims a PENDING proposal for apply (PENDING to APPLYING). Returns true
    /// iff exactly one row was updated (it was PENDING): the idempotency floor a concurrent double-claim loses on.
    fn claim_applying(&self, id: ProposalId) -> Result<bool, StoreError>;

    /// The startup-reconcile seam: flips any APPLYING row back to PENDING and returns the count. This is the query
    /// only; it changes status alone, preserving decision metadata. The crash-recovery semantics (inspect, then decide)
    /// belong to the apply path.
    fn reconcile_applying_to_pending(&self) -> Result<i32, StoreError>;

    /// Terminal compare-and-set: APPLYING to APPLIED, stamping the commit, the optional `reindex_deferred` or
    /// `recovered` reason, and the approver. `approver_issuer` and `approver_external_id` are `None` on the
    /// crash-recovery path (the original approver is not recorded at claim time), the real approver on the live apply
    /// path. Also stamps `decided_at = at`. Returns true iff exactly one row moved.
    fn mark_applied(
        &self,
        id: ProposalId,
        applied_commit: Option<&str>,
        status_reason: Option<&str>,
        approver_issuer: Option<&str>,
        approver_external_id: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError>;

    /// Terminal compare-and-set: APPLYING to CONFLICTED (rebasable), stamping reason, approver and `decided_at = at`.
    fn mark_conflicted(
        &self,
        id: ProposalId,
        status_reason: Option<&str>,
        approver_issuer: Option<&str>,
        approver_external_id: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError>;

    /// Terminal compare-and-set: APPLYING to FAILED, stamping reason, approver and `decided_at = at`.
    fn mark_failed(
        &self,
        id: ProposalId,
        status_reason: &str,
        approver_issuer: Option<&str>,
        approver_external_id: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError>;

    /// Terminal compare-and-set: CONFLICTED to FAILED (the rebase `Gone` path: the target page was deleted). Stamps a
    /// durable reason and `decided_at = at`, preserving the approver: the rebase actor lives in the audit row.
    fn fail_conflicted(
        &self,
        id: ProposalId,
        status_reason: &str,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError>;

    /// One-step rebase compare-and-set: CONFLICTED to PENDING, re-pinning `base_hash`, `diff_artifact` and
    /// `target_path` (the page may have MOVED since propose; the rebase resolved the CURRENT path by page id), and
    /// clearing `status_reason`, both approver fields and `decided_at`. `decision_comment` and `applied_commit` are
    /// preserved along with all other columns.
    fn rebase_to_pending(
        &self,
        id: ProposalId,
        base_hash: &str,
        diff_artifact: &str,
        target_path: &TreePath,
    ) -> Result<bool, StoreError>;

    /// Per-row reconcile compare-and-set: APPLYING to PENDING (the inspect-then-decide recovery's "write did not land"
    /// arm). Changes status alone, preserving decision metadata.
    fn mark_pending_from_applying(&self, id: ProposalId) -> Result<bool, StoreError>;

    /// Every APPLYING row (the inspect-then-decide reconciler reads each one's disk hash to choose the terminal state).
    // hazard 2: Proposals.sq `selectApplying` has no ORDER BY, so Kotlin returns SQLite's scan order, and the boot
    // reconcile (ProposalService.kt:369) recovers and logs row by row in it. Nothing promises that order.
    fn all_applying(&self) -> Result<Vec<ProposalRow>, StoreError>;
}

// hazard 11, for both `value_of`s below: Kotlin `valueOf` throws IllegalArgumentException on unknown stored text and
// the adapter lets it escape (SqlDelightProposalRepository.kt:154, :162, :195, :200). On the request paths
// (ProposalService.kt:173, :199, :203, :282, :351, :460, :471) frameworks/ktor/KtorServer.kt:605-614 contains it as a
// 500 `internal_error` (REST) and frameworks/mcp/PlainbaseMcpServer.kt:346-356 as an `internal` tool error (MCP). The
// boot reconcile reads `all_applying` (ProposalService.kt:366, called at Application.kt:508), and the catch at
// Application.kt:527 records the throw as the boot's failure. Here it is `None`; the store must turn that into a
// `StoreError`, since an unknown stored name is an error, not an absent row.

/// The proposal operation discriminator. Stored as the enum NAME (uppercase); the wire serializes it lowercase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProposalOperation {
    Edit,
    Create,
}

impl ProposalOperation {
    /// Every operation in declaration order (Kotlin `entries`).
    pub const ENTRIES: [ProposalOperation; 2] =
        [ProposalOperation::Edit, ProposalOperation::Create];

    /// The Kotlin enum name, which is also the stored TEXT.
    pub const fn name(self) -> &'static str {
        match self {
            ProposalOperation::Edit => "EDIT",
            ProposalOperation::Create => "CREATE",
        }
    }

    /// The operation whose name is exactly `name` (Kotlin `valueOf`), or `None` for any other text.
    pub fn value_of(name: &str) -> Option<Self> {
        Self::ENTRIES
            .into_iter()
            .find(|operation| operation.name() == name)
    }
}

/// The proposal lifecycle states (an append-only freeze; stored as the enum NAME in TEXT, like [`AgentMode`]). The
/// whole set was frozen at once, before the apply path that writes most of it existed. There is NO durable APPROVED
/// resting state. APPLYING is transient and non-terminal (the reconcile seam).
///
/// [`AgentMode`]: crate::repository::AgentMode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProposalStatus {
    Pending,
    Applying,
    Applied,
    Rejected,
    Conflicted,
    Failed,
}

impl ProposalStatus {
    /// Every status in declaration order (Kotlin `entries`).
    pub const ENTRIES: [ProposalStatus; 6] = [
        ProposalStatus::Pending,
        ProposalStatus::Applying,
        ProposalStatus::Applied,
        ProposalStatus::Rejected,
        ProposalStatus::Conflicted,
        ProposalStatus::Failed,
    ];

    /// The Kotlin enum name, which is also the stored TEXT.
    pub const fn name(self) -> &'static str {
        match self {
            ProposalStatus::Pending => "PENDING",
            ProposalStatus::Applying => "APPLYING",
            ProposalStatus::Applied => "APPLIED",
            ProposalStatus::Rejected => "REJECTED",
            ProposalStatus::Conflicted => "CONFLICTED",
            ProposalStatus::Failed => "FAILED",
        }
    }

    /// The status whose name is exactly `name` (Kotlin `valueOf`), or `None` for any other text.
    pub fn value_of(name: &str) -> Option<Self> {
        Self::ENTRIES
            .into_iter()
            .find(|status| status.name() == name)
    }
}

/// One `proposals` row, fully typed. No derives on purpose, like Kotlin's plain class: it carries `proposed_content`
/// bytes, and the row is read one-shot, so no value equality or full `Debug` is warranted (the [`ApiTokenRow`] note).
/// For an `edit` `page_id` is authoritative and `base_hash` present; for a `create` both are `None`. `target_path` is
/// the on-disk content-file path (the `PageIndex` by-path space), resolved from `page_id` for an edit. The three
/// `author_*` fields are the snapshotted proposer attribution; `approver_*`, `decision_comment` and `decided_at` are
/// `None` until decided; `applied_commit` and `status_reason` are filled by apply-on-approve (an append-only freeze).
/// `status_reason` carries the human-facing reason a proposal landed in a terminal non-applied state (a FAILED reason,
/// a CONFLICTED note, or the `reindex_deferred` or `recovered` apply warning), `None` while PENDING.
///
/// [`ApiTokenRow`]: crate::repository::ApiTokenRow
pub struct ProposalRow {
    pub id: ProposalId,
    pub operation: ProposalOperation,
    pub page_id: Option<PageId>,
    /// The root `target_path` lives under (ADR-0011 D18). AUTHORITATIVE for BOTH operations: it is the root apply
    /// writes into. A create has no page to resolve one from; an edit has one and still does not follow it, because
    /// the same id may be live under SEVERAL roots at once (ADR-0012), so following it would be picking a root rather
    /// than reading one, and an approved edit must land in the root it was proposed, reviewed and gated against (the
    /// id still picks the PATH, so an in-root move applies). It is IMMUTABLE for the row's life, which is what lets
    /// the pre-claim guards read it without a status TOCTOU.
    pub root: RootName,
    pub base_hash: Option<String>,
    pub target_path: TreePath,
    pub proposed_content: Vec<u8>,
    pub rationale: String,
    pub diff_artifact: String,
    pub status: ProposalStatus,
    pub author_issuer: String,
    pub author_external_id: String,
    pub author_label: String,
    pub approver_issuer: Option<String>,
    pub approver_external_id: Option<String>,
    pub decision_comment: Option<String>,
    pub created_at: OffsetDateTime,
    pub decided_at: Option<OffsetDateTime>,
    pub applied_commit: Option<String>,
    pub status_reason: Option<String>,
}

impl std::fmt::Debug for ProposalRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProposalRow")
            .field("id", &self.id)
            .field("operation", &self.operation)
            .field("page_id", &self.page_id)
            .field("root", &self.root)
            .field("target_path", &self.target_path)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// A proposal SUMMARY (the `list_changes` element backing): every column EXCEPT the heavyweight `proposed_content`
/// blob and the full `diff_artifact`, so the list path never overfetches. INCLUDES `target_path` (the DTO and the live
/// `base_drifted` drift check need it). No derives, for symmetry with [`ProposalRow`]: it has no byte field, so derives
/// would be sound, but the list type carries no equality contract worth generating.
pub struct ProposalSummaryRow {
    pub id: ProposalId,
    pub operation: ProposalOperation,
    pub page_id: Option<PageId>,
    pub target_path: TreePath,
    pub root: RootName,
    pub base_hash: Option<String>,
    pub status: ProposalStatus,
    pub rationale: String,
    pub author_issuer: String,
    pub author_external_id: String,
    pub author_label: String,
    pub approver_issuer: Option<String>,
    pub approver_external_id: Option<String>,
    pub decision_comment: Option<String>,
    pub created_at: OffsetDateTime,
    pub decided_at: Option<OffsetDateTime>,
}

impl std::fmt::Debug for ProposalSummaryRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProposalSummaryRow")
            .field("id", &self.id)
            .field("operation", &self.operation)
            .field("page_id", &self.page_id)
            .field("root", &self.root)
            .field("target_path", &self.target_path)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_operation_names_round_trip_and_match_exactly() {
        assert_eq!(
            ProposalOperation::ENTRIES.map(ProposalOperation::name),
            ["EDIT", "CREATE"]
        );
        for operation in ProposalOperation::ENTRIES {
            assert_eq!(
                ProposalOperation::value_of(operation.name()),
                Some(operation)
            );
        }
        assert_eq!(ProposalOperation::value_of("edit"), None);
    }

    #[test]
    fn stored_status_names_round_trip_and_match_exactly() {
        assert_eq!(
            ProposalStatus::ENTRIES.map(ProposalStatus::name),
            [
                "PENDING",
                "APPLYING",
                "APPLIED",
                "REJECTED",
                "CONFLICTED",
                "FAILED"
            ]
        );
        for status in ProposalStatus::ENTRIES {
            assert_eq!(ProposalStatus::value_of(status.name()), Some(status));
        }
        assert_eq!(ProposalStatus::value_of("Pending"), None);
        assert_eq!(ProposalStatus::value_of("APPROVED"), None);
    }
}
