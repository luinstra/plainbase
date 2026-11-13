//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/ProposalDtos.kt`.
//!
//! The frozen agent-facing proposal wire shapes for `POST/GET /api/v1/changes` (and `.../{id}` and `.../{id}/reject`).
//! Instants are rendered as ISO-8601 strings, never as the instant type. Fields are append-only: never remove or retype
//! them. The status and operation vocabularies and the error codes only grow.

use plainbase_domain::page::PageId;
use plainbase_domain::repository::{ProposalOperation, ProposalStatus};
use plainbase_domain::service::{ProposalSummaryView, ProposalView};
use serde::Serialize;

use crate::{DecodedFields, JsonText, RequestDto, RequestField, kotlin_instant_text};

/// `POST /api/v1/changes` request. `operation` is the lowercase discriminator `edit` or `create`, mapped explicitly to
/// the domain enum (not by its name). For an `edit`, `page_id` is authoritative (the server resolves the path from
/// it) and `base_hash` present; `target_path` is optional and non-authoritative (a disagreeing value is a 400). For a
/// `create`, `root` and `target_path` are required and authoritative, and `page_id` and `base_hash` are null.
/// `proposed_content` is the markdown source text (the route encodes it to bytes for storage, hash and diff).
///
/// `root` on a create is required, never defaulted: it decides which root's disk the applied bytes land on and which
/// root's editable and glob policy the proposal is judged against, so an omitted root is a 400, never permission to
/// write to the primary root; an unknown name is a 400 `invalid_root`. On an edit an omitted `root` resolves id map
/// first, and a supplied pin is grammar-checked by the shared parser, then durably validated after authorization.
///
/// Each value is the decoded UTF-16 text; `parse_propose_command` converts it as Kotlin's later uses do.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProposeChangeRequest {
    pub operation: JsonText,
    pub root: Option<JsonText>,
    pub page_id: Option<JsonText>,
    pub base_hash: Option<JsonText>,
    pub target_path: Option<JsonText>,
    pub proposed_content: JsonText,
    pub rationale: JsonText,
}

impl RequestDto for ProposeChangeRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("operation"),
        RequestField::nullable("root"),
        RequestField::nullable("page_id"),
        RequestField::nullable("base_hash"),
        RequestField::nullable("target_path"),
        RequestField::required("proposed_content"),
        RequestField::required("rationale"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            operation: fields.text("operation"),
            root: fields.nullable("root"),
            page_id: fields.nullable("page_id"),
            base_hash: fields.nullable("base_hash"),
            target_path: fields.nullable("target_path"),
            proposed_content: fields.text("proposed_content"),
            rationale: fields.text("rationale"),
        }
    }
}

/// 201 response to a successful `propose_change`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ProposeChangeResponse {
    pub id: String,
    pub status: String,
    pub unified_diff: String,
}

/// A `list_changes` element. `base_drifted` is always present and derived live, never stored. `page_id` carries the
/// edit target or a create's reserved id, sparing detail fetches; it stays nullable for robustness.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ChangeSummary {
    pub id: String,
    pub operation: String,
    pub status: String,
    /// The root `target_path` lives under; an actionable proposal against an unavailable root reads as drifted.
    pub root: String,
    pub target_path: String,
    pub page_id: Option<String>,
    pub base_drifted: bool,
    pub author_label: String,
    pub created_at: String,
    pub rationale: String,
}

/// `list_changes` response: a wrapper object so additive pagination can land later.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ListChangesResponse {
    pub proposals: Vec<ChangeSummary>,
}

/// `get_change` and the reject success body: the summary plus the stored diff and the decision fields.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ChangeDetail {
    pub id: String,
    pub operation: String,
    pub status: String,
    /// The root `target_path` lives under (see [`ChangeSummary::root`]).
    pub root: String,
    pub target_path: String,
    pub page_id: Option<String>,
    pub base_hash: Option<String>,
    pub base_drifted: bool,
    pub author_label: String,
    pub author_issuer: String,
    pub author_external_id: String,
    pub created_at: String,
    pub rationale: String,
    pub unified_diff: String,
    pub approver_issuer: Option<String>,
    pub approver_external_id: Option<String>,
    pub decision_comment: Option<String>,
    pub decided_at: Option<String>,
    pub applied_commit: Option<String>,
    /// The detail-only failure or conflict reason, or apply warning; null while pending and serialized even when null.
    /// Kotlin defaults it to null; every construction states it.
    pub status_reason: Option<String>,
}

/// The frozen proposal status string set (append-only).
pub struct ProposalStatusWire;

impl ProposalStatusWire {
    pub const PENDING: &str = "PENDING";
    pub const APPLYING: &str = "APPLYING";
    pub const APPLIED: &str = "APPLIED";
    pub const REJECTED: &str = "REJECTED";
    pub const CONFLICTED: &str = "CONFLICTED";
    pub const FAILED: &str = "FAILED";

    /// The frozen status set (additive-only).
    // Order matters: clients see the values in this order, and the array holds no duplicates.
    pub const ALL: [&str; 6] = [
        Self::PENDING,
        Self::APPLYING,
        Self::APPLIED,
        Self::REJECTED,
        Self::CONFLICTED,
        Self::FAILED,
    ];

    /// Kotlin `ProposalStatus.toWire()`: the wire form of a domain status, mapped explicitly to the frozen constants.
    pub fn of(status: ProposalStatus) -> &'static str {
        match status {
            ProposalStatus::Pending => Self::PENDING,
            ProposalStatus::Applying => Self::APPLYING,
            ProposalStatus::Applied => Self::APPLIED,
            ProposalStatus::Rejected => Self::REJECTED,
            ProposalStatus::Conflicted => Self::CONFLICTED,
            ProposalStatus::Failed => Self::FAILED,
        }
    }
}

/// The frozen proposal operation string set (append-only).
pub struct ProposalOperationWire;

impl ProposalOperationWire {
    pub const EDIT: &str = "edit";
    pub const CREATE: &str = "create";

    /// The closed wire-value set (additive-only).
    // Order matters: clients see the values in this order.
    pub const ALL: [&str; 2] = [Self::EDIT, Self::CREATE];

    /// Kotlin `ProposalOperation.toWire()`: the lowercase wire form of a domain operation (explicit, never its name).
    pub fn of(operation: ProposalOperation) -> &'static str {
        match operation {
            ProposalOperation::Edit => Self::EDIT,
            ProposalOperation::Create => Self::CREATE,
        }
    }
}

/// Kotlin `ProposalSummaryView.toDto()`. These mappings are the only place the proposal domain views meet the wire
/// shapes.
impl From<&ProposalSummaryView> for ChangeSummary {
    fn from(view: &ProposalSummaryView) -> Self {
        let row = &view.row;
        Self {
            id: row.id.value(),
            operation: ProposalOperationWire::of(row.operation).to_owned(),
            status: ProposalStatusWire::of(row.status).to_owned(),
            root: row.root.value().to_owned(),
            target_path: row.target_path.value(),
            page_id: row.page_id.map(PageId::value),
            base_drifted: view.base_drifted,
            author_label: row.author_label.clone(),
            created_at: kotlin_instant_text(row.created_at),
            rationale: row.rationale.clone(),
        }
    }
}

/// Kotlin `ProposalView.toDto()`.
impl From<&ProposalView> for ChangeDetail {
    fn from(view: &ProposalView) -> Self {
        let row = &view.row;
        Self {
            id: row.id.value(),
            operation: ProposalOperationWire::of(row.operation).to_owned(),
            status: ProposalStatusWire::of(row.status).to_owned(),
            root: row.root.value().to_owned(),
            target_path: row.target_path.value(),
            page_id: row.page_id.map(PageId::value),
            base_hash: row.base_hash.clone(),
            base_drifted: view.base_drifted,
            author_label: row.author_label.clone(),
            author_issuer: row.author_issuer.clone(),
            author_external_id: row.author_external_id.clone(),
            created_at: kotlin_instant_text(row.created_at),
            rationale: row.rationale.clone(),
            unified_diff: row.diff_artifact.clone(),
            approver_issuer: row.approver_issuer.clone(),
            approver_external_id: row.approver_external_id.clone(),
            decision_comment: row.decision_comment.clone(),
            decided_at: row.decided_at.map(kotlin_instant_text),
            applied_commit: row.applied_commit.clone(),
            status_reason: row.status_reason.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::ProposalId;
    use plainbase_domain::repository::{ProposalRow, ProposalSummaryRow};
    use plainbase_domain::root::RootName;
    use plainbase_domain::service::{CitationFactory, unified_diff};
    use time::OffsetDateTime;

    use super::*;
    use crate::decode_rest;
    use crate::rest::RejectChangeRequest;
    use crate::rest_json::tests::{encoded_tree, jvm_response, rest_golden, wire_golden};

    const PROPOSAL_1: &str = "01900000-0000-7000-9000-000000000001";
    const PROPOSAL_2: &str = "01900000-0000-7000-9000-000000000002";
    const PAGE: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const CREATED_AT: &str = "2023-11-14T22:13:20Z";
    const HASH: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ESC: &str = "q\"b\\s/\u{8}\u{c}\n\r\t\0\u{1f} é 編 😀 \u{7f}\u{2028}";
    const EDIT_BASE: &[u8] = b"# Deploy Guide\n\nOld body.\n";
    const EDIT_PROPOSED: &[u8] = b"# Deploy Guide\n\nNew body.\n";
    const CREATE_PROPOSED: &[u8] = b"# New Page\n\nFresh content.\n";

    fn some(value: &str) -> Option<String> {
        Some(value.to_owned())
    }

    fn detail(status: &str, unified_diff: &str, base_hash: &str, decided: bool) -> ChangeDetail {
        ChangeDetail {
            id: PROPOSAL_1.to_owned(),
            operation: "edit".to_owned(),
            status: status.to_owned(),
            root: "docs".to_owned(),
            target_path: "guides/deploy-guide.md".to_owned(),
            page_id: some(PAGE),
            base_hash: some(base_hash),
            base_drifted: false,
            author_label: "ci-bot".to_owned(),
            author_issuer: "agent".to_owned(),
            author_external_id: "pb_token".to_owned(),
            created_at: CREATED_AT.to_owned(),
            rationale: "tighten the deploy steps".to_owned(),
            unified_diff: unified_diff.to_owned(),
            approver_issuer: decided.then(|| "builtin".to_owned()),
            approver_external_id: decided.then(|| "alice".to_owned()),
            decision_comment: decided.then(|| "not now".to_owned()),
            decided_at: decided.then(|| CREATED_AT.to_owned()),
            applied_commit: None,
            status_reason: None,
        }
    }

    #[test]
    fn propose_edit_pending_json_a_201_propose_change_response_edit() {
        let edit_diff = unified_diff(EDIT_BASE, EDIT_PROPOSED);
        let value = ProposeChangeResponse {
            id: PROPOSAL_1.to_owned(),
            status: "PENDING".to_owned(),
            unified_diff: edit_diff.clone(),
        };
        assert_eq!(
            encoded_tree(&value),
            rest_golden("propose-edit-pending.json", &[("unified_diff", &edit_diff)])
        );
    }

    #[test]
    fn propose_create_pending_json_a_201_propose_change_response_create() {
        let create_diff = unified_diff(&[], CREATE_PROPOSED);
        let value = ProposeChangeResponse {
            id: PROPOSAL_2.to_owned(),
            status: "PENDING".to_owned(),
            unified_diff: create_diff.clone(),
        };
        assert_eq!(
            encoded_tree(&value),
            rest_golden(
                "propose-create-pending.json",
                &[("unified_diff", &create_diff)]
            )
        );
    }

    #[test]
    fn change_detail_json_a_get_change_change_detail_all_fields_decision_fields_null_while_pending()
    {
        let edit_diff = unified_diff(EDIT_BASE, EDIT_PROPOSED);
        let base_hash = CitationFactory.content_hash(EDIT_BASE);
        assert_eq!(
            encoded_tree(&detail("PENDING", &edit_diff, &base_hash, false)),
            rest_golden(
                "change-detail.json",
                &[("unified_diff", &edit_diff), ("base_hash", &base_hash)]
            )
        );
    }

    #[test]
    fn list_changes_json_a_list_changes_wrapper_object_proposals() {
        let value = ListChangesResponse {
            proposals: vec![ChangeSummary {
                id: PROPOSAL_1.to_owned(),
                operation: "edit".to_owned(),
                status: "PENDING".to_owned(),
                root: "docs".to_owned(),
                target_path: "guides/deploy-guide.md".to_owned(),
                page_id: some(PAGE),
                base_drifted: false,
                author_label: "ci-bot".to_owned(),
                created_at: CREATED_AT.to_owned(),
                rationale: "tighten the deploy steps".to_owned(),
            }],
        };
        assert_eq!(encoded_tree(&value), rest_golden("list-changes.json", &[]));
    }

    #[test]
    fn reject_rejected_json_a_200_reject_change_detail_status_rejected_decision_fields_populated() {
        let edit_diff = unified_diff(EDIT_BASE, EDIT_PROPOSED);
        let base_hash = CitationFactory.content_hash(EDIT_BASE);
        assert_eq!(
            encoded_tree(&detail("REJECTED", &edit_diff, &base_hash, true)),
            rest_golden(
                "reject-rejected.json",
                &[("unified_diff", &edit_diff), ("base_hash", &base_hash)]
            )
        );
    }

    #[test]
    fn the_status_string_set_is_the_frozen_append_only_six() {
        assert_eq!(
            ProposalStatusWire::ALL,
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
            assert_eq!(ProposalStatusWire::of(status), status.name());
        }
    }

    #[test]
    fn operation_casing_round_trips_wire_domain_wire_for_both_edit_and_create() {
        for wire in [ProposalOperationWire::EDIT, ProposalOperationWire::CREATE] {
            let json = format!(
                r#"{{"operation":"{wire}","proposed_content":"x","rationale":"r","target_path":"a.md"}}"#
            );
            let decoded = decode_rest::<ProposeChangeRequest>(&json).unwrap();
            assert_eq!(decoded.operation, JsonText::from(wire));
            let domain = ProposalOperation::value_of(&wire.to_uppercase()).unwrap();
            assert_eq!(ProposalOperationWire::of(domain), wire);
        }
        assert_eq!(ProposalOperationWire::ALL, ["edit", "create"]);
    }

    #[test]
    fn list_changes_response_matches_the_shared_wire_golden() {
        let value = ListChangesResponse {
            proposals: vec![ChangeSummary {
                id: "01970000-0000-7000-8000-0000000000a2".to_owned(),
                operation: "create".to_owned(),
                status: "PENDING".to_owned(),
                root: "docs".to_owned(),
                target_path: "guides/rollback.md".to_owned(),
                page_id: None,
                base_drifted: false,
                author_label: "ci-bot".to_owned(),
                created_at: "2026-06-01T12:00:00Z".to_owned(),
                rationale: "Add a rollback guide.".to_owned(),
            }],
        };
        assert_eq!(encoded_tree(&value), wire_golden("listChangesResponse"));
    }

    #[test]
    fn change_detail_matches_the_shared_wire_golden() {
        let value = ChangeDetail {
            id: "01970000-0000-7000-8000-0000000000a3".to_owned(),
            operation: "create".to_owned(),
            status: "PENDING".to_owned(),
            root: "docs".to_owned(),
            target_path: "guides/rollback.md".to_owned(),
            page_id: None,
            base_hash: None,
            base_drifted: false,
            author_label: "ci-bot".to_owned(),
            author_issuer: "plainbase".to_owned(),
            author_external_id: "01970000-0000-7000-8000-0000000000b1".to_owned(),
            created_at: "2026-06-01T12:00:00Z".to_owned(),
            rationale: "Add a rollback guide.".to_owned(),
            unified_diff: "--- /dev/null\n+++ b/guides/rollback.md\n".to_owned(),
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            decided_at: None,
            applied_commit: None,
            status_reason: None,
        };
        assert_eq!(encoded_tree(&value), wire_golden("changeDetail"));
    }

    #[test]
    fn the_pb_propose_1_request_dtos_decode_through_rest_json_natively_e3() {
        let propose_json = format!(
            "{{\"operation\":\"edit\",\"page_id\":\"{PAGE}\",\"base_hash\":\"sha256:{}\",\n \
             \"proposed_content\":\"# New\\n\",\"rationale\":\"r\"}}",
            "0".repeat(64)
        );
        let request = decode_rest::<ProposeChangeRequest>(&propose_json).unwrap();
        assert_eq!(request.operation, JsonText::from("edit"));
        assert_eq!(request.page_id, Some(JsonText::from(PAGE)));
        assert_eq!(request.proposed_content, JsonText::from("# New\n"));

        let reject = decode_rest::<RejectChangeRequest>(r#"{"comment":"no"}"#).unwrap();
        assert_eq!(reject.comment, Some(JsonText::from("no")));
    }

    // Response DTOs have no decoder, so the Kotlin round trip is the JVM's exact bytes for the same values.
    #[test]
    fn the_pb_propose_1_response_dtos_encode_decode_round_trip_through_rest_json_natively() {
        let diff = "@@ -0,0 +1,1 @@\n+x\n";
        let response = ProposeChangeResponse {
            id: PROPOSAL_1.to_owned(),
            status: "PENDING".to_owned(),
            unified_diff: diff.to_owned(),
        };
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            jvm_response("native.proposeChangeResponse")
        );
        let detail = ChangeDetail {
            id: PROPOSAL_1.to_owned(),
            operation: "edit".to_owned(),
            status: "PENDING".to_owned(),
            root: "docs".to_owned(),
            target_path: "a.md".to_owned(),
            page_id: some(PAGE),
            base_hash: Some(format!("sha256:{}", "0".repeat(64))),
            base_drifted: false,
            author_label: "ci".to_owned(),
            author_issuer: "agent".to_owned(),
            author_external_id: "pb_a".to_owned(),
            created_at: CREATED_AT.to_owned(),
            rationale: "r".to_owned(),
            unified_diff: diff.to_owned(),
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            decided_at: None,
            applied_commit: None,
            status_reason: None,
        };
        assert_eq!(
            serde_json::to_string(&detail).unwrap(),
            jvm_response("native.changeDetail")
        );
        let list = ListChangesResponse {
            proposals: vec![ChangeSummary {
                id: PROPOSAL_1.to_owned(),
                operation: "edit".to_owned(),
                status: "PENDING".to_owned(),
                root: "docs".to_owned(),
                target_path: "a.md".to_owned(),
                page_id: None,
                base_drifted: false,
                author_label: "ci".to_owned(),
                created_at: CREATED_AT.to_owned(),
                rationale: "r".to_owned(),
            }],
        };
        assert_eq!(
            serde_json::to_string(&list).unwrap(),
            jvm_response("native.listChanges")
        );
    }

    fn at(seconds: i64, nanos: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp_nanos(
            i128::from(seconds) * 1_000_000_000 + i128::from(nanos),
        )
        .unwrap()
    }

    fn summary_row(created_at: OffsetDateTime, page_id: Option<&str>) -> ProposalSummaryRow {
        ProposalSummaryRow {
            id: ProposalId::require(PROPOSAL_1).unwrap(),
            operation: ProposalOperation::Edit,
            page_id: page_id.map(|id| PageId::require(id).unwrap()),
            target_path: TreePath::require("guides/a.md").unwrap(),
            root: RootName::PRIMARY,
            base_hash: some(HASH),
            status: ProposalStatus::Conflicted,
            rationale: ESC.to_owned(),
            author_issuer: "agent".to_owned(),
            author_external_id: "pb_token".to_owned(),
            author_label: "ci-bot".to_owned(),
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            created_at,
            decided_at: None,
        }
    }

    fn row(
        operation: ProposalOperation,
        status: ProposalStatus,
        created_at: OffsetDateTime,
        decided_at: Option<OffsetDateTime>,
        status_reason: Option<&str>,
    ) -> ProposalRow {
        let decided = decided_at.is_some();
        let edit = operation == ProposalOperation::Edit;
        ProposalRow {
            id: ProposalId::require(PROPOSAL_2).unwrap(),
            operation,
            page_id: edit.then(|| PageId::require(PAGE).unwrap()),
            root: RootName::require("archive").unwrap(),
            base_hash: edit.then(|| HASH.to_owned()),
            target_path: TreePath::require("new/page.md").unwrap(),
            proposed_content: vec![1, 2],
            rationale: "why".to_owned(),
            diff_artifact: "--- a\n+++ b\n".to_owned(),
            status,
            author_issuer: "builtin".to_owned(),
            author_external_id: "alice".to_owned(),
            author_label: "Alice".to_owned(),
            approver_issuer: decided.then(|| "builtin".to_owned()),
            approver_external_id: decided.then(|| "bob".to_owned()),
            decision_comment: decided.then(|| ESC.to_owned()),
            created_at,
            decided_at,
            applied_commit: decided.then(|| "abc123".to_owned()),
            status_reason: status_reason.map(str::to_owned),
        }
    }

    fn encoded(value: &impl Serialize) -> String {
        serde_json::to_string(value).unwrap()
    }

    // Not in the Kotlin suite (its goldens build DTOs from literal strings): the mappings render each instant as
    // Kotlin's Instant.toString, so a whole second has no fraction and a fraction keeps 3, 6 or 9 digits, and map every
    // status and operation to the wire, against the JVM mapping's own output.
    #[test]
    fn the_summary_and_detail_mappings_match_the_jvm_mapping_bytes() {
        let whole = at(1_700_000_000, 0);
        assert_eq!(
            encoded(&ChangeSummary::from(&ProposalSummaryView {
                row: summary_row(whole, None),
                base_drifted: false,
            })),
            jvm_response("map.summary.wholeSecond")
        );
        assert_eq!(
            encoded(&ChangeSummary::from(&ProposalSummaryView {
                row: summary_row(at(1_700_000_000, 123_456_000), Some(PAGE)),
                base_drifted: true,
            })),
            jvm_response("map.summary.micros")
        );
        assert_eq!(
            encoded(&ChangeDetail::from(&ProposalView {
                row: row(
                    ProposalOperation::Edit,
                    ProposalStatus::Pending,
                    whole,
                    None,
                    None
                ),
                base_drifted: false,
            })),
            jvm_response("map.detail.pending")
        );
        assert_eq!(
            encoded(&ChangeDetail::from(&ProposalView {
                row: row(
                    ProposalOperation::Create,
                    ProposalStatus::Applied,
                    at(1_700_000_000, 500_000_000),
                    Some(at(1_700_000_001, 1)),
                    Some("reindex_deferred"),
                ),
                base_drifted: true,
            })),
            jvm_response("map.detail.decided")
        );
        for status in ProposalStatus::ENTRIES {
            assert_eq!(
                encoded(&ChangeDetail::from(&ProposalView {
                    row: row(
                        ProposalOperation::Edit,
                        status,
                        at(-1, 999_999_999),
                        None,
                        None
                    ),
                    base_drifted: false,
                })),
                jvm_response(&format!("map.detail.status.{}", status.name())),
                "{status:?}"
            );
        }
    }
}
