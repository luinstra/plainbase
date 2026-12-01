//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ApplyDisposition.kt`.

use crate::content::TreePath;
use crate::model::WriteOutcome;

/// The terminal disposition of an apply, derived purely from the pipeline `WriteOutcome` and the apply's
/// proposed-content hash: no I/O, no clock. Keeping it a pure domain function makes the `WriteOutcome` to status table
/// exhaustively testable per variant and keeps the apply coordinator thin (the FCIS "pure decision core").
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ApplyDisposition {
    Applied {
        new_hash: String,
        commit: Option<String>,
        reindex_deferred: bool,
    },
    Conflicted {
        reason: String,
        current_hash: Option<String>,
        current_path: Option<TreePath>,
    },
    Failed {
        reason: String,
    },
}

/// The frozen `WriteOutcome` to disposition table. `proposed_hash` is the apply's content hash.
///
/// An edit apply reaches `Written`, `WrittenButUnindexed`, `Conflict`, `Unreadable` and `UnsupportedEdit`. A create
/// apply reaches `Written`, `WrittenButUnindexed`, `AlreadyExists`, `SlugConflict`, `InvalidLocation` and `Unreadable`,
/// and never `Conflict` (no base hash). The three create-only variants therefore map to a terminal `Failed` with a
/// stable, no-interpolation reason. `Conflict` and `UnsupportedEdit` stay edit-only, but the `match` stays exhaustive,
/// so a future variant is a deliberate compile error.
pub fn disposition_of(outcome: &WriteOutcome, proposed_hash: &str) -> ApplyDisposition {
    match outcome {
        WriteOutcome::Written { new_hash, commit } => ApplyDisposition::Applied {
            new_hash: new_hash.clone(),
            commit: commit.clone(),
            reindex_deferred: false,
        },
        WriteOutcome::WrittenButUnindexed { new_hash, .. } => ApplyDisposition::Applied {
            new_hash: new_hash.clone(),
            commit: None,
            reindex_deferred: true,
        },
        WriteOutcome::Conflict(conflict) => {
            // Idempotent replay: the disk ALREADY equals the proposed bytes (interrupted replay or a concurrent
            // identical apply), so the result is APPLIED, not CONFLICTED. Mirrors the write-pipeline idempotent
            // re-commit.
            if conflict.current_hash.as_deref() == Some(proposed_hash) {
                ApplyDisposition::Applied {
                    new_hash: proposed_hash.to_owned(),
                    commit: None,
                    reindex_deferred: false,
                }
            } else {
                ApplyDisposition::Conflicted {
                    reason: conflict.reason.clone(),
                    current_hash: conflict.current_hash.clone(),
                    current_path: conflict.current_path.clone(),
                }
            }
        }
        // A STABLE reason "unreadable". The raw `cause` is diagnostic and MUST NOT leak to the wire or to
        // `status_reason` (WriteOutcome.kt: "never surfaced raw"). The coordinator logs the raw cause server-side;
        // this function emits only the fixed string, so the wire and the goldens stay deterministic.
        WriteOutcome::Unreadable { .. } => ApplyDisposition::Failed {
            reason: "unreadable".to_owned(),
        },
        WriteOutcome::UnsupportedEdit { field } => ApplyDisposition::Failed {
            reason: format!("unsupported_edit: {field}"),
        },
        // Create-only. STABLE no-interpolation reasons: the raw path, url or reason is logged server-side
        // (ProposalService.apply), never woven into the wire `status_reason`, so the golden stays deterministic and
        // leak-free.
        WriteOutcome::AlreadyExists { .. } => ApplyDisposition::Failed {
            reason: "create_path_taken".to_owned(),
        },
        WriteOutcome::SlugConflict { .. } => ApplyDisposition::Failed {
            reason: "create_slug_conflict".to_owned(),
        },
        WriteOutcome::InvalidLocation { .. } => ApplyDisposition::Failed {
            reason: "create_invalid_location".to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Conflict;

    fn conflict(
        reason: &str,
        current_content: Option<&str>,
        current_hash: Option<&str>,
        current_path: Option<&TreePath>,
    ) -> WriteOutcome {
        WriteOutcome::Conflict(Conflict {
            reason: reason.to_owned(),
            current_content: current_content.map(str::to_owned),
            current_hash: current_hash.map(str::to_owned),
            current_path: current_path.cloned(),
        })
    }

    #[test]
    fn the_p1b_apply_decision_core_apply_rebase_dtos_are_native_proven_disposition_of_reflection_free_round_trip()
     {
        let proposed = format!("sha256:{}", "a".repeat(64));
        let current_hash = format!("sha256:{}", "b".repeat(64));

        assert_eq!(
            disposition_of(
                &WriteOutcome::Written {
                    new_hash: proposed.clone(),
                    commit: Some("c".to_owned()),
                },
                &proposed,
            ),
            ApplyDisposition::Applied {
                new_hash: proposed.clone(),
                commit: Some("c".to_owned()),
                reindex_deferred: false,
            }
        );
        assert_eq!(
            disposition_of(
                &conflict("content_changed", Some("x"), Some(&current_hash), None),
                &proposed,
            ),
            ApplyDisposition::Conflicted {
                reason: "content_changed".to_owned(),
                current_hash: Some(current_hash),
                current_path: None,
            }
        );
        assert_eq!(
            disposition_of(
                &WriteOutcome::AlreadyExists {
                    path: TreePath::require("guides/x.md").unwrap(),
                },
                &proposed,
            ),
            ApplyDisposition::Failed {
                reason: "create_path_taken".to_owned(),
            }
        );
    }

    #[test]
    fn written_applied_reindex_deferred_false_carrying_the_commit() {
        let proposed = format!("sha256:{}", "a".repeat(64));
        let disposition = disposition_of(
            &WriteOutcome::Written {
                new_hash: proposed.clone(),
                commit: Some("abc".to_owned()),
            },
            &proposed,
        );
        assert_eq!(
            disposition,
            ApplyDisposition::Applied {
                new_hash: proposed,
                commit: Some("abc".to_owned()),
                reindex_deferred: false,
            }
        );
    }

    #[test]
    fn written_but_unindexed_applied_reindex_deferred_true_commit_null() {
        let proposed = format!("sha256:{}", "a".repeat(64));
        let disposition = disposition_of(
            &WriteOutcome::WrittenButUnindexed {
                new_hash: proposed.clone(),
                cause: "fts boom".to_owned(),
            },
            &proposed,
        );
        assert_eq!(
            disposition,
            ApplyDisposition::Applied {
                new_hash: proposed,
                commit: None,
                reindex_deferred: true,
            }
        );
    }

    #[test]
    fn conflict_with_current_hash_proposed_hash_conflicted_real_drift() {
        let proposed = format!("sha256:{}", "a".repeat(64));
        let other = format!("sha256:{}", "b".repeat(64));
        let path = TreePath::require("guides/deploy.md").unwrap();
        let disposition = disposition_of(
            &conflict("content_changed", Some("x"), Some(&other), Some(&path)),
            &proposed,
        );
        assert_eq!(
            disposition,
            ApplyDisposition::Conflicted {
                reason: "content_changed".to_owned(),
                current_hash: Some(other),
                current_path: Some(path),
            }
        );
    }

    #[test]
    fn conflict_with_current_hash_proposed_hash_applied_idempotent_replay_keys_on_exact_bytes() {
        let proposed = format!("sha256:{}", "a".repeat(64));
        let other = format!("sha256:{}", "b".repeat(64));
        let path = TreePath::require("guides/deploy.md").unwrap();
        // The disk ALREADY equals the proposed bytes, so the result is APPLIED, not CONFLICTED.
        let disposition = disposition_of(
            &conflict("content_changed", Some("x"), Some(&proposed), Some(&path)),
            &proposed,
        );
        assert_eq!(
            disposition,
            ApplyDisposition::Applied {
                new_hash: proposed.clone(),
                commit: None,
                reindex_deferred: false,
            }
        );
        // A one-byte difference flips it back to CONFLICTED (the brittleness guard).
        assert!(matches!(
            disposition_of(
                &conflict("content_changed", Some("x"), Some(&other), Some(&path)),
                &proposed,
            ),
            ApplyDisposition::Conflicted { .. }
        ));
    }

    #[test]
    fn conflict_with_current_hash_null_page_deleted_conflicted() {
        let proposed = format!("sha256:{}", "a".repeat(64));
        let disposition = disposition_of(&conflict("page_deleted", None, None, None), &proposed);
        assert_eq!(
            disposition,
            ApplyDisposition::Conflicted {
                reason: "page_deleted".to_owned(),
                current_hash: None,
                current_path: None,
            }
        );
    }

    #[test]
    fn unreadable_failed_unreadable_the_exact_stable_string_a_varying_cause_does_not_change_the_reason_no_leak()
     {
        let proposed = format!("sha256:{}", "a".repeat(64));
        assert_eq!(
            disposition_of(
                &WriteOutcome::Unreadable {
                    cause: "/secret/fs/path: permission denied".to_owned(),
                },
                &proposed,
            ),
            ApplyDisposition::Failed {
                reason: "unreadable".to_owned(),
            }
        );
        assert_eq!(
            disposition_of(
                &WriteOutcome::Unreadable {
                    cause: "totally different cause".to_owned(),
                },
                &proposed,
            ),
            ApplyDisposition::Failed {
                reason: "unreadable".to_owned(),
            }
        );
    }

    #[test]
    fn unsupported_edit_failed_unsupported_edit_field() {
        let proposed = format!("sha256:{}", "a".repeat(64));
        assert_eq!(
            disposition_of(
                &WriteOutcome::UnsupportedEdit {
                    field: "id".to_owned(),
                },
                &proposed,
            ),
            ApplyDisposition::Failed {
                reason: "unsupported_edit: id".to_owned(),
            }
        );
    }

    #[test]
    fn the_three_create_only_variants_map_to_a_stable_no_interpolation_create_failed_reason_c1_reachable()
     {
        let proposed = format!("sha256:{}", "a".repeat(64));
        let path = TreePath::require("guides/deploy.md").unwrap();
        // No interpolation: a varying path, url or reason does NOT change the wire `status_reason` (deterministic and
        // no leak).
        assert_eq!(
            disposition_of(&WriteOutcome::AlreadyExists { path }, &proposed),
            ApplyDisposition::Failed {
                reason: "create_path_taken".to_owned(),
            }
        );
        assert_eq!(
            disposition_of(
                &WriteOutcome::AlreadyExists {
                    path: TreePath::require("other/x.md").unwrap(),
                },
                &proposed,
            ),
            ApplyDisposition::Failed {
                reason: "create_path_taken".to_owned(),
            }
        );
        assert_eq!(
            disposition_of(
                &WriteOutcome::SlugConflict {
                    url_path: "guides/x".to_owned(),
                },
                &proposed,
            ),
            ApplyDisposition::Failed {
                reason: "create_slug_conflict".to_owned(),
            }
        );
        assert_eq!(
            disposition_of(
                &WriteOutcome::InvalidLocation {
                    reason: "bad".to_owned(),
                },
                &proposed,
            ),
            ApplyDisposition::Failed {
                reason: "create_invalid_location".to_owned(),
            }
        );
    }
}
