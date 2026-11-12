//! Port of `server/src/main/kotlin/com/plainbase/domain/search/SearchProvider.kt`.

use indexmap::{IndexMap, IndexSet};

use crate::content::TreePath;
use crate::repository::StoreError;
use crate::root::RootedPageId;
use crate::search::{PageDocuments, SearchQuery, SearchResults};

/// A failure raised by the caller's page stream while `rebuild` consumed it. The engine is not at fault.
pub type PageStreamError = Box<dyn std::error::Error + Send + Sync>;

/// Why `rebuild` failed. The engine (`Store`) and the caller's page stream (`Producer`) stay distinct, so a caller can
/// tell a broken engine from a producer that failed mid-run.
#[derive(Debug, thiserror::Error)]
pub enum RebuildError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the page stream failed while the engine was rebuilding")]
    Producer(#[source] PageStreamError),
}

/// The search engine port: index, delete, search, rebuild, plus the reconciliation addition `indexed_state`.
/// One implementation exists, the FTS5 adapter in plainbase-store. Everything above the port (section splitting,
/// document shaping, the engine-truth diff sync) is engine-agnostic domain code and stays put when an engine changes.
/// The derived search.db reports its failures as the app database's `StoreError`: no caller tells a search.db failure
/// apart from any other backend failure.
///
/// Atomicity tiers (frozen behavior, engine-agnostic): `index` replaces per page atomically; `rebuild` is
/// generation/atomic-swapped, so concurrent searches never error and always see one complete corpus, old or new.
pub trait SearchProvider: Send + Sync {
    /// Replaces each page's document set (atomic per page: old or new, never half).
    // hazard 11: Kotlin throws. From the publication-listener sync (SearchIndexer.kt:60), IndexBuilder.kt:665-671
    // logs it and keeps the published snapshot. From the targeted syncPage (SearchIndexer.kt:94, via
    // IndexBuilder.kt:654) the write pipeline answers WrittenButUnindexed and keeps the dirty mark
    // (WritePipeline.kt:262-269 for a create, :509-516 for a save), and startup reconcile logs it and leaves the page
    // dirty (WritePipeline.kt:391-397).
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError>;

    /// Removes every document of each page in `ids`.
    // hazard 11: Kotlin throws. Its only caller is the publication-listener sync (SearchIndexer.kt:50), so
    // IndexBuilder.kt:665-671 logs it and keeps the published snapshot.
    fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError>;

    /// Runs `query` against the engine. Hits and total come from one engine snapshot.
    // hazard 11: Kotlin throws through SearchService.kt:75. The REST catch-all KtorServer.kt:605-614 answers 500,
    // and the MCP search tool's catchingErrors (PlainbaseMcpServer.kt:87, :341-356) answers the `internal` tool
    // error.
    fn search(&self, query: &SearchQuery) -> Result<SearchResults, StoreError>;

    /// Full-corpus replacement under a generation/atomic swap; safe under concurrent `search`.
    ///
    /// The page stream may fail. An `Err` item stops the rebuild and is returned as `RebuildError::Producer`. The
    /// provider must then abandon the new generation and keep the old one, as it does for an engine failure, so a
    /// reader never sees a partial corpus.
    ///
    /// For `Some(retired)`, the caller supplies caller-captured durable retired-unbound identities at the engine
    /// boundary: the ONLY pages a swap may drop are the exact `(root, id)` rows the id-map reports retired and
    /// unbound. Every other row rides into the new generation UNCHANGED, superseded by a freshly inserted row where
    /// the snapshot has one and carried verbatim where it does not. The provider does not infer retirement from
    /// snapshot absence.
    ///
    /// It is not a nicety. A root unavailable since boot has no section in the snapshot; so does a root whose mount
    /// failed under it; so does a page on a failed submount of a perfectly healthy root; so does every page of a
    /// decoy tree's 997 missing siblings. An unrestricted swap reads all of that as a full-corpus delete and destroys
    /// the index behind an unplugged disk: a mass delete an admin `reindex` performed on nobody's instruction.
    /// Absence from the snapshot proves nothing; only the durable authority query does.
    ///
    /// `None` is UNRESTRICTED (this corpus IS the engine): the shape the engine's own contract tests and the
    /// single-root spike want, and the one no absence-authority caller may use. Production callers pass the captured
    /// durable set. The parameter has no default, so every call site names the choice.
    // hazard 3: Kotlin `Set` keeps insertion order and `Set` equality ignores it. `IndexSet` keeps the order and its
    // equality ignores it too.
    // hazard 11: a producer or engine exception escapes Kotlin's `rebuild` through SearchIndexer.kt:75 and
    // IndexBuilder.kt:591. The admin reindex releases its single-flight flag in a finally
    // (GuardedMutatingFacade.kt:629-633) and the REST catch-all KtorServer.kt:605-614 answers 500; the CLI contains it
    // at ReindexCommand.kt:109-121 (exit 1). Fts5GenerationTest.kt:117-151 pins the old generation surviving a
    // producer failure.
    fn rebuild(
        &self,
        pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        retired: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError>;

    /// The engine's own record of what it has indexed: the diff base for `SearchIndexer.sync`. Root rides the
    /// `RootedPageId` key; the value carries the change-detection payload. Diffing against this instead of a separate
    /// checkpoint is what makes the first sync after startup reconcile downtime drift and a deleted engine database
    /// self-heal (empty state means a full upsert).
    // hazard 3: Kotlin `Map` keeps insertion order and the diff walks it, so this is an `IndexMap`.
    // hazard 11: Kotlin throws. From the publication-listener sync (SearchIndexer.kt:34), IndexBuilder.kt:665-671
    // logs it and keeps the published snapshot; from a search rebuild (SearchIndexer.kt:72) it is contained as
    // `rebuild` is.
    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError>;
}

/// What the engine knows about one indexed page: enough to detect change. `content_hash` covers every in-file change
/// and `path` covers a within-root move; the key's root distinguishes roots.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageSearchState {
    pub content_hash: String,
    pub path: TreePath,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::PageId;
    use crate::root::RootName;

    /// Consumes the page stream and returns a producer failure as it arrived.
    struct PassThrough;

    impl SearchProvider for PassThrough {
        fn index(&self, _pages: &[PageDocuments]) -> Result<(), StoreError> {
            Ok(())
        }

        fn delete(&self, _ids: &[RootedPageId]) -> Result<(), StoreError> {
            Ok(())
        }

        fn search(&self, _query: &SearchQuery) -> Result<SearchResults, StoreError> {
            Ok(SearchResults {
                total: 0,
                hits: Vec::new(),
            })
        }

        fn rebuild(
            &self,
            pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
            _retired: Option<IndexSet<RootedPageId>>,
        ) -> Result<(), RebuildError> {
            for page in pages {
                if let Err(source) = page {
                    return Err(RebuildError::Producer(source));
                }
            }
            Ok(())
        }

        fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
            Ok(IndexMap::new())
        }
    }

    #[test]
    fn port_is_object_safe_and_send_sync() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}
        assert_send_sync::<dyn SearchProvider>();
        let _unused: Option<Box<dyn SearchProvider>> = None;
    }

    #[test]
    fn rebuild_passes_a_producer_error_through_unchanged() {
        let provider: &dyn SearchProvider = &PassThrough;
        let page = PageDocuments {
            page_id: PageId::require("0197bbbb-0000-7000-8000-000000000002")
                .expect("valid page id"),
            content_hash: String::new(),
            root: RootName::PRIMARY,
            path: TreePath::require("a.md").expect("valid path"),
            sections: Vec::new(),
        };
        let failure: PageStreamError = Box::new(std::io::Error::other("disk gone"));
        let items: Vec<Result<PageDocuments, PageStreamError>> = vec![Ok(page), Err(failure)];
        let mut stream = items.into_iter();

        let error = provider
            .rebuild(&mut stream, None)
            .expect_err("the producer error must fail the rebuild");
        assert!(matches!(
            &error,
            RebuildError::Producer(source) if source.to_string() == "disk gone"
        ));
    }
}
