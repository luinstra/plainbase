//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootedPath.kt`.

use crate::content::TreePath;
use crate::root::RootName;

/// A content path qualified by its root: the composite key every path-bearing surface adopts once
/// multi-root lands. `path` keeps its root-relative [`TreePath`] semantics unchanged.
///
/// Introduced ahead of its consumers so the multi-root rollout has one type to key on. Eventual coverage: pages,
/// folders, assets, aliases, identity issues, checkpoints, dirty pages, and create/write targets, that is every
/// path-bearing surface, not just the page index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootedPath {
    pub root: RootName,
    pub path: TreePath,
}
