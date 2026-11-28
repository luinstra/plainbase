use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::RootedPageId;
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
    SearchResults,
};

/// Browser routing fixtures that never search can mount the route graph without an FTS engine.
pub fn noop_search_provider() -> Arc<dyn SearchProvider> {
    Arc::new(NoopSearchProvider)
}

struct NoopSearchProvider;

impl SearchProvider for NoopSearchProvider {
    fn index(&self, _: &[PageDocuments]) -> Result<(), StoreError> {
        Ok(())
    }

    fn delete(&self, _: &[RootedPageId]) -> Result<(), StoreError> {
        Ok(())
    }

    fn search(&self, _: &SearchQuery) -> Result<SearchResults, StoreError> {
        Ok(SearchResults {
            total: 0,
            hits: Vec::new(),
        })
    }

    fn rebuild(
        &self,
        _: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        _: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        Ok(())
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        Ok(IndexMap::new())
    }
}
