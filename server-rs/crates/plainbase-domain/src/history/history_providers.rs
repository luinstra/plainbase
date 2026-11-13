//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/HistoryProviders.kt`.

use std::sync::Arc;

use indexmap::IndexMap;

use crate::history::HistoryProvider;
use crate::root::RootName;

/// The per-root history providers, selected before server module registration.
pub struct HistoryProviders {
    by_root: IndexMap<RootName, Arc<dyn HistoryProvider>>,
}

impl std::fmt::Debug for HistoryProviders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryProviders").finish_non_exhaustive()
    }
}

impl HistoryProviders {
    pub fn new(by_root: IndexMap<RootName, Arc<dyn HistoryProvider>>) -> Self {
        Self { by_root }
    }

    /// Primary provider used by primary-only consumers.
    pub fn primary(&self) -> &Arc<dyn HistoryProvider> {
        self.get(&RootName::PRIMARY)
    }

    // hazard 11: Kotlin throws IllegalArgumentException from requireNotNull; this panics with the same message, because
    // an unregistered root here is a wiring bug: the map holds the registry's primary and every extra
    // (RootHistorySelection.kt:36-45). Kotlin's callers do not reach this with an unregistered root:
    // GuardedReadFacade.kt:246 and :252 run requireAvailable first, which throws RootUnavailable(DETACHED) for a detached
    // root; the gitEnabled call at GuardedReadFacade.kt:260 is reached only from HistoryRoutes.kt:61 and :87 with a
    // resolved page's root. For history/diff/git-enabled reads, a wiring failure reaches StatusPages at
    // KtorServer.kt:605 as the 500 INTERNAL_ERROR envelope. HistoryModule.kt:61's live-write hook calls
    // (WritePipeline.kt:239, :501) become WrittenButUnindexed in their handlers (:262-269, :509) on both sides. During
    // reconciliation (:462), its caller logs the failure and retains the dirty row (WritePipeline.kt:391-397).
    pub fn get(&self, root: &RootName) -> &Arc<dyn HistoryProvider> {
        self.by_root.get(root).unwrap_or_else(|| {
            panic!(
                "no history provider for root '{root}': a per-root lookup ran on an unregistered root"
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::TreePath;
    use crate::history::{
        Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError,
    };

    /// A provider that does nothing and fails every operation that could fail, enough to exercise the map.
    struct Silent;

    impl HistoryProvider for Silent {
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
            Err(HistoryError::Other("silent provider".into()))
        }

        fn last_commits(
            &self,
            _paths: &[TreePath],
        ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            Ok(IndexMap::new())
        }

        fn log(&self, _path: &TreePath, _limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            Ok(Vec::new())
        }

        fn diff(&self, _from: &str, _to: &str, _path: &TreePath) -> Result<FileDiff, HistoryError> {
            Err(HistoryError::Other("silent provider".into()))
        }

        fn prepare(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn current_head(&self) -> Option<String> {
            None
        }

        fn is_ancestor(&self, _ancestor: &str, _descendant: &str) -> bool {
            false
        }

        fn deleted_in(&self, _from: &str, _to: &str) -> Option<indexmap::IndexSet<TreePath>> {
            None
        }
    }

    fn silent() -> Arc<dyn HistoryProvider> {
        Arc::new(Silent)
    }

    #[test]
    fn primary_is_the_provider_registered_under_the_primary_root() {
        let provider = silent();
        let providers =
            HistoryProviders::new(IndexMap::from([(RootName::PRIMARY, Arc::clone(&provider))]));
        assert!(Arc::ptr_eq(providers.primary(), &provider));
        assert!(Arc::ptr_eq(providers.get(&RootName::PRIMARY), &provider));
    }

    #[test]
    #[should_panic(
        expected = "no history provider for root 'notes': a per-root lookup ran on an unregistered root"
    )]
    fn a_lookup_on_an_unregistered_root_panics_with_the_kotlin_message() {
        let providers = HistoryProviders::new(IndexMap::from([(RootName::PRIMARY, silent())]));
        let notes = RootName::require("notes").unwrap();
        let _ = providers.get(&notes);
    }
}
