//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/NoOpHistoryProvider.kt`.

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};

/// Git mode off: no history. Empty results are intentional no-op semantics, not a stub awaiting
/// an implementation. No operation creates a `.git` directory or spawns a process.
pub struct NoOpHistoryProvider;

impl HistoryProvider for NoOpHistoryProvider {
    fn enabled(&self) -> bool {
        false
    }

    fn commit(
        &self,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        Ok(None)
    }

    fn commit_changes(
        &self,
        _changes: &[HistoryChange],
        _message: &str,
        _author: &CommitIdentity,
        _committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        Ok(CommitOutcome::Committed {
            sha: None,
            commit: None,
        })
    }

    fn last_commits(
        &self,
        _paths: &[TreePath],
    ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        // hazard 3: IndexMap preserves Kotlin's map iteration contract; the no-op map is always empty.
        Ok(IndexMap::new())
    }

    fn log(&self, _path: &TreePath, _limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        Ok(Vec::new())
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        Ok(FileDiff {
            from: from.to_owned(),
            to: to.to_owned(),
            path: path.clone(),
            unified_diff: String::new(),
        })
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        Ok(())
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        Ok(())
    }

    // Fail-closed by type: with no repo there is no head, ancestry or deletion evidence. Returning no
    // evidence keeps a history-off root from minting absence proofs or advancing its checkpoint.
    fn current_head(&self) -> Option<String> {
        None
    }

    fn is_ancestor(&self, _ancestor: &str, _descendant: &str) -> bool {
        false
    }

    fn deleted_in(&self, _from: &str, _to: &str) -> Option<IndexSet<TreePath>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    const CONTENT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/no-op/content.md"
    ));

    #[test]
    fn no_git_is_created_and_every_op_is_a_no_op() {
        let path = TreePath::require("page.md").unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!(
                "plainbase-noop-git-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir(&root).unwrap();
        let result = std::panic::catch_unwind(|| {
            assert_eq!(CONTENT.lines().count(), 1);
            assert!(
                NoOpHistoryProvider
                    .commit(&path, CONTENT.as_bytes(), None, None)
                    .unwrap()
                    .is_none()
            );
            assert!(
                NoOpHistoryProvider
                    .last_commits(std::slice::from_ref(&path))
                    .unwrap()
                    .is_empty()
            );
            assert!(NoOpHistoryProvider.log(&path, None).unwrap().is_empty());
            assert_eq!(
                NoOpHistoryProvider
                    .diff("a", "b", &path)
                    .unwrap()
                    .unified_diff,
                ""
            );
            // Preparation creates no repository and starts no process; the startup gate always succeeds.
            NoOpHistoryProvider.prepare().unwrap();
            NoOpHistoryProvider.gate_check().unwrap();
            // As in Kotlin, this directory is not passed to the provider, so this checks only its absence.
            assert!(!root.join(".git").exists());
        });
        fs::remove_dir_all(root).unwrap();
        if let Err(failure) = result {
            std::panic::resume_unwind(failure);
        }
    }

    #[test]
    fn no_op_gate_check_is_always_a_clean_no_op() {
        NoOpHistoryProvider.gate_check().unwrap();
    }

    #[test]
    fn the_noop_provider_commits_nothing() {
        let identity = CommitIdentity {
            name: "Plainbase".to_owned(),
            email: "plainbase@localhost".to_owned(),
        };
        assert!(matches!(
            NoOpHistoryProvider
                .commit_changes(&[], "discussion: start id", &identity, &identity)
                .unwrap(),
            CommitOutcome::Committed {
                sha: None,
                commit: None
            }
        ));
    }

    #[test]
    fn a_disabled_provider_never_supplies_absence_or_blob_evidence() {
        let provider: &dyn HistoryProvider = &NoOpHistoryProvider;
        let path = TreePath::require("page.md").unwrap();
        assert!(!provider.enabled());
        assert_eq!(provider.current_head(), None);
        assert!(!provider.is_ancestor("a", "b"));
        assert!(!provider.is_ancestor("a", "a"));
        assert_eq!(provider.deleted_in("a", "b"), None);
        assert_eq!(provider.deleted_in("a", "a"), None);
        assert_eq!(provider.head_blobs(std::slice::from_ref(&path)), None);
        assert_eq!(provider.blob_id(CONTENT.as_bytes()), None);
    }

    #[test]
    fn inputs_do_not_enable_history_and_diff_keeps_its_requested_revisions_and_path() {
        let path = TreePath::require("page.md").unwrap();
        let identity = CommitIdentity {
            name: "Plainbase".to_owned(),
            email: "plainbase@localhost".to_owned(),
        };
        assert!(
            NoOpHistoryProvider
                .commit(&path, CONTENT.as_bytes(), Some(&identity), Some(&identity))
                .unwrap()
                .is_none()
        );
        let put = HistoryChange::Put {
            path: path.clone(),
            bytes: CONTENT.as_bytes().to_vec(),
        };
        let delete = HistoryChange::Delete { path: path.clone() };
        for change in std::iter::once(put).chain(std::iter::once(delete)) {
            assert!(matches!(
                NoOpHistoryProvider
                    .commit_changes(
                        std::slice::from_ref(&change),
                        "discussion: start id",
                        &identity,
                        &identity
                    )
                    .unwrap(),
                CommitOutcome::Committed {
                    sha: None,
                    commit: None
                }
            ));
        }
        assert!(NoOpHistoryProvider.log(&path, Some(-1)).unwrap().is_empty());
        assert_eq!(
            NoOpHistoryProvider.diff("a", "b", &path).unwrap(),
            FileDiff {
                from: "a".to_owned(),
                to: "b".to_owned(),
                path,
                unified_diff: String::new()
            }
        );
    }
}
