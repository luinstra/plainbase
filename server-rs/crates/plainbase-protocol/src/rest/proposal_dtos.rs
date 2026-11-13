//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/dto/ProposalDtos.kt`.

use serde::Serialize;

use crate::{DecodedFields, JsonText, RequestDto, RequestField};

/// `POST /api/v1/changes/{id}/reject` request: an optional reviewer comment.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RejectChangeRequest {
    pub comment: Option<JsonText>,
}

impl RequestDto for RejectChangeRequest {
    const FIELDS: &'static [RequestField] = &[RequestField::nullable("comment")];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            comment: fields.nullable("comment"),
        }
    }
}

/// `POST /api/v1/changes/{id}/approve` 200 applied body (append-only to the frozen proposal contract). `warnings`
/// carries `["reindex_deferred"]` for an apply that was written but not reindexed, else it is null. `commit_sha` is
/// present as null until Git produces one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ApplyResultResponse {
    pub new_hash: String,
    pub commit_sha: Option<String>,
    pub applied_at: String,
    pub warnings: Option<Vec<String>>,
}

/// `POST /api/v1/changes/{id}/approve` 409 conflicted body.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ConflictedResponse {
    pub code: String,
    pub current_hash: Option<String>,
    pub current_path: Option<String>,
}

impl ConflictedResponse {
    /// Kotlin's `ConflictedResponse(currentHash, currentPath)`, with the default `code`.
    pub fn new(current_hash: Option<String>, current_path: Option<String>) -> Self {
        Self {
            code: "conflicted".to_owned(),
            current_hash,
            current_path,
        }
    }
}

/// `POST /api/v1/changes/{id}/rebase` 200 body.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct RebasedResponse {
    pub new_base_hash: String,
    pub unified_diff: String,
    pub status: String,
}

impl RebasedResponse {
    /// Kotlin's `RebasedResponse(newBaseHash, unifiedDiff)`, with the default `status`.
    pub fn new(new_base_hash: String, unified_diff: String) -> Self {
        Self {
            new_base_hash,
            unified_diff,
            status: "PENDING".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use plainbase_domain::service::{CitationFactory, unified_diff};

    use super::*;
    use crate::decode_rest;
    use crate::rest_json::tests::{encoded_tree, jvm_response, rest_golden, wire_golden};

    const CREATED_AT: &str = "2023-11-14T22:13:20Z";
    const HASH_D: &str = "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    const EDIT_BASE: &[u8] = b"# Deploy Guide\n\nOld body.\n";
    const EDIT_PROPOSED: &[u8] = b"# Deploy Guide\n\nNew body.\n";
    const INTERVENING: &[u8] = b"# Deploy Guide\n\nIntervening edit.\n";

    #[test]
    fn apply_applied_json_a_200_apply_result_response_no_warnings() {
        let applied_hash = CitationFactory.content_hash(EDIT_PROPOSED);
        let value = ApplyResultResponse {
            new_hash: applied_hash.clone(),
            commit_sha: Some("abc1234".to_owned()),
            applied_at: CREATED_AT.to_owned(),
            warnings: None,
        };
        assert_eq!(
            encoded_tree(&value),
            rest_golden("apply-applied.json", &[("new_hash", &applied_hash)])
        );
    }

    #[test]
    fn apply_conflicted_json_a_409_conflicted_response_code_conflicted_current_hash() {
        let conflict_hash = CitationFactory.content_hash(EDIT_BASE);
        let value = ConflictedResponse::new(
            Some(conflict_hash.clone()),
            Some("guides/deploy-guide.md".to_owned()),
        );
        assert_eq!(
            encoded_tree(&value),
            rest_golden("apply-conflicted.json", &[("current_hash", &conflict_hash)])
        );
    }

    #[test]
    fn rebase_pending_json_a_200_rebased_response_status_pending_re_pinned_base_recomputed_diff() {
        let rebase_diff = unified_diff(INTERVENING, EDIT_PROPOSED);
        let rebase_base_hash = CitationFactory.content_hash(INTERVENING);
        let value = RebasedResponse::new(rebase_base_hash.clone(), rebase_diff.clone());
        assert_eq!(
            encoded_tree(&value),
            rest_golden(
                "rebase-pending.json",
                &[
                    ("new_base_hash", &rebase_base_hash),
                    ("unified_diff", &rebase_diff)
                ]
            )
        );
    }

    #[test]
    fn apply_result_response_matches_the_shared_wire_golden() {
        let value = ApplyResultResponse {
            new_hash: HASH_D.to_owned(),
            commit_sha: None,
            applied_at: "2026-06-02T09:00:00Z".to_owned(),
            warnings: None,
        };
        assert_eq!(encoded_tree(&value), wire_golden("applyResultResponse"));
    }

    #[test]
    fn conflicted_response_matches_the_shared_wire_golden() {
        assert_eq!(
            encoded_tree(&ConflictedResponse::new(None, None)),
            wire_golden("conflictedResponse")
        );
    }

    #[test]
    fn rebased_response_matches_the_shared_wire_golden() {
        let value = RebasedResponse::new(
            HASH_D.to_owned(),
            "--- a/guides/deploy-guide.md\n+++ b/guides/deploy-guide.md\n".to_owned(),
        );
        assert_eq!(encoded_tree(&value), wire_golden("rebasedResponse"));
    }

    #[test]
    fn reject_change_request_decodes_with_the_omitted_comment_null() {
        let fixture = wire_golden("rejectChangeRequest").to_string();
        assert_eq!(
            decode_rest::<RejectChangeRequest>(&fixture).unwrap(),
            RejectChangeRequest { comment: None }
        );
    }

    // The Kotlin test also proves the domain apply-decision core (`dispositionOf`) and the write DTO
    // DegradedToProposalResponse; those are other units' subjects. Response DTOs have no decoder, so the round trip
    // is the JVM's exact bytes for the same values.
    #[test]
    fn the_p1b_apply_decision_core_apply_rebase_dtos_are_native_proven_disposition_of_reflection_free_round_trip()
     {
        let proposed = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let diff = "@@ -0,0 +1,1 @@\n+x\n";
        let applied = ApplyResultResponse {
            new_hash: proposed.to_owned(),
            commit_sha: Some("abc".to_owned()),
            applied_at: CREATED_AT.to_owned(),
            warnings: Some(vec!["reindex_deferred".to_owned()]),
        };
        assert_eq!(
            serde_json::to_string(&applied).unwrap(),
            jvm_response("native.applyResult")
        );
        let conflicted =
            ConflictedResponse::new(Some(proposed.to_owned()), Some("a.md".to_owned()));
        assert_eq!(
            serde_json::to_string(&conflicted).unwrap(),
            jvm_response("native.conflicted")
        );
        let rebased = RebasedResponse::new(proposed.to_owned(), diff.to_owned());
        assert_eq!(
            serde_json::to_string(&rebased).unwrap(),
            jvm_response("native.rebased")
        );
    }
}
