//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/HistoryProviders.kt`.

use std::sync::Arc;

use indexmap::IndexMap;

use crate::history::HistoryProvider;
use crate::root::RootName;

/// The per-root history providers, selected before server module registration.
pub struct HistoryProviders {
    by_root: IndexMap<RootName, Arc<dyn HistoryProvider>>,
}

/// A per-root lookup requested a provider that was never registered.
#[derive(Debug, thiserror::Error)]
#[error("no history provider for root '{0}': a per-root lookup ran on an unregistered root")]
pub struct MissingHistoryProvider(RootName);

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

    // The registry wires its primary and every extra root into this map. Guarded history and diff reads check
    // availability first, rejecting detached roots; git-enabled reads use a resolved page's root. A missing
    // provider is therefore a wiring failure. The JVM server maps it to a 500 INTERNAL_ERROR for reads,
    // WrittenButUnindexed for live-write hooks, or a logged failure with a retained dirty row during
    // reconciliation. This lookup panics with the JVM server's failure message.
    pub fn get(&self, root: &RootName) -> &Arc<dyn HistoryProvider> {
        self.try_get(root).unwrap_or_else(|error| panic!("{error}"))
    }

    /// Returns the provider for a registered root or reports the wiring failure.
    pub fn try_get(
        &self,
        root: &RootName,
    ) -> Result<&Arc<dyn HistoryProvider>, MissingHistoryProvider> {
        self.by_root
            .get(root)
            .ok_or_else(|| MissingHistoryProvider(root.clone()))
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

    #[test]
    fn a_fallible_lookup_on_an_unregistered_root_returns_the_kotlin_message() {
        let providers = HistoryProviders::new(IndexMap::from([(RootName::PRIMARY, silent())]));
        let notes = RootName::require("notes").unwrap();
        let Err(error) = providers.try_get(&notes) else {
            panic!("unregistered root returned a history provider");
        };
        assert_eq!(
            error.to_string(),
            "no history provider for root 'notes': a per-root lookup ran on an unregistered root"
        );
    }
}
