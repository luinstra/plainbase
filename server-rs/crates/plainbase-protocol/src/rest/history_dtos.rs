//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/dto/HistoryDtos.kt`.
//!
//! The history and diff read shapes. Plain server-as-authority DTOs, explicitly not a frozen contract (no golden pins
//! them): the history route owns their evolution, and the `git_enabled` flag lets a client tell "Git off" (empty and
//! false) apart from "Git on, no commits yet" (empty and true). Commit timestamps are emitted as ISO-8601 text; the
//! instant type never reaches the wire.

use plainbase_domain::history::{Commit, FileDiff};
use serde::Serialize;

use crate::kotlin_instant_text;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CommitDto {
    pub sha: String,
    pub author_name: String,
    pub author_email: String,
    pub author_time: String,
    pub committer_name: String,
    pub committer_email: String,
    pub committer_time: String,
    pub message: String,
}

/// `GET .../history` response. `commits` is newest-first; an empty list with `git_enabled` true means "no history
/// yet" (distinct from Git off). Pagination is out of scope, but the list shape admits an additive cursor field later
/// without breaking this non-frozen contract.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct HistoryResponse {
    pub git_enabled: bool,
    pub commits: Vec<CommitDto>,
}

/// `GET .../diff` response: the file's unified diff between two commits; empty and false when Git is off.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiffResponse {
    pub git_enabled: bool,
    pub from: String,
    pub to: String,
    pub path: String,
    pub unified_diff: String,
}

/// Kotlin `Commit.toDto()`.
impl From<&Commit> for CommitDto {
    fn from(commit: &Commit) -> Self {
        Self {
            sha: commit.sha.clone(),
            author_name: commit.author.name.clone(),
            author_email: commit.author.email.clone(),
            author_time: kotlin_instant_text(commit.author_time),
            committer_name: commit.committer.name.clone(),
            committer_email: commit.committer.email.clone(),
            committer_time: kotlin_instant_text(commit.committer_time),
            message: commit.message.clone(),
        }
    }
}

impl DiffResponse {
    /// Kotlin `FileDiff.toDto(gitEnabled)`.
    pub fn from_file_diff(diff: &FileDiff, git_enabled: bool) -> Self {
        Self {
            git_enabled,
            from: diff.from.clone(),
            to: diff.to.clone(),
            path: diff.path.value(),
            unified_diff: diff.unified_diff.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use plainbase_domain::content::TreePath;
    use plainbase_domain::history::CommitIdentity;
    use time::OffsetDateTime;

    use super::*;
    use crate::rest_json::tests::{encoded_tree, jvm_response, wire_golden};

    const COMMIT_1: &str = "1111111111111111111111111111111111111111";
    const COMMIT_2: &str = "2222222222222222222222222222222222222222";
    const ESC: &str = "q\"b\\s/\u{8}\u{c}\n\r\t\0\u{1f} é 編 😀 \u{7f}\u{2028}";

    fn at(seconds: i64, nanos: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp_nanos(
            i128::from(seconds) * 1_000_000_000 + i128::from(nanos),
        )
        .unwrap()
    }

    #[test]
    fn history_response_matches_the_shared_wire_golden() {
        let value = HistoryResponse {
            git_enabled: true,
            commits: vec![CommitDto {
                sha: COMMIT_1.to_owned(),
                author_name: "Ada Lovelace".to_owned(),
                author_email: "ada@example.com".to_owned(),
                author_time: "2026-06-01T12:00:00Z".to_owned(),
                committer_name: "Ada Lovelace".to_owned(),
                committer_email: "ada@example.com".to_owned(),
                committer_time: "2026-06-01T12:00:00Z".to_owned(),
                message: "docs: update deploy guide".to_owned(),
            }],
        };
        assert_eq!(encoded_tree(&value), wire_golden("historyResponse"));
    }

    #[test]
    fn diff_response_matches_the_shared_wire_golden() {
        let value = DiffResponse {
            git_enabled: true,
            from: COMMIT_1.to_owned(),
            to: COMMIT_2.to_owned(),
            path: "guides/deploy-guide.md".to_owned(),
            unified_diff: "--- a/guides/deploy-guide.md\n+++ b/guides/deploy-guide.md\n".to_owned(),
        };
        assert_eq!(encoded_tree(&value), wire_golden("diffResponse"));
    }

    // Not in the Kotlin suite: the commit mapping renders each instant as Kotlin's Instant.toString (no fraction for
    // whole seconds, millisecond groups otherwise, a pre-epoch second), against the JVM mapping's own output.
    #[test]
    fn the_commit_and_diff_mappings_match_the_jvm_mapping_bytes() {
        let commit = Commit {
            sha: "1111".to_owned(),
            author: CommitIdentity {
                name: "Ada".to_owned(),
                email: "ada@example.com".to_owned(),
            },
            committer: CommitIdentity {
                name: "Bob".to_owned(),
                email: ESC.to_owned(),
            },
            author_time: at(1_700_000_000, 120_000_000),
            committer_time: at(-1, 0),
            message: ESC.to_owned(),
        };
        assert_eq!(
            serde_json::to_string(&CommitDto::from(&commit)).unwrap(),
            jvm_response("map.commit")
        );
        let diff = FileDiff {
            from: "1111".to_owned(),
            to: "2222".to_owned(),
            path: TreePath::require("guides/a.md").unwrap(),
            unified_diff: "--- a\n+++ b\n".to_owned(),
        };
        for (git_enabled, case) in [(true, "map.diff.on"), (false, "map.diff.off")] {
            assert_eq!(
                serde_json::to_string(&DiffResponse::from_file_diff(&diff, git_enabled)).unwrap(),
                jvm_response(case)
            );
        }
    }
}
