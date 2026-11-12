//! Port of `server/src/main/kotlin/com/plainbase/domain/history/FileDiff.kt`.

use crate::content::TreePath;

/// A two-commit unified diff for one file (a non-frozen read shape; the history layer owns its evolution).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileDiff {
    pub from: String,
    pub to: String,
    pub path: TreePath,
    pub unified_diff: String,
}
