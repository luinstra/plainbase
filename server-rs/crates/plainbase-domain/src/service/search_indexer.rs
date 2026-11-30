//! Port of `server/src/main/kotlin/com/plainbase/domain/service/SearchIndexer.kt`.

use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};

use super::section_splitter::{SectionSplitter, SplitError};
use crate::content::{ContentPathPolicy, TreePath, allows_root_file};
use crate::page::{IndexedPage, PageIndex};
use crate::render::RenderedSection;
use crate::repository::StoreError;
use crate::root::{RootName, RootedPageId};
use crate::search::{
    PageDocuments, PageStreamError, RebuildError, SearchProvider, SectionDocument,
};

/// Kotlin `retiredUnboundIds`: the durable whole-set retirement authority, read once per operation.
type RetiredUnboundIds = Box<dyn Fn() -> Result<IndexSet<RootedPageId>, StoreError> + Send + Sync>;

/// Kotlin `isRetiredUnbound`: the durable point authority for one identity.
type IsRetiredUnbound = Box<dyn Fn(&RootedPageId) -> Result<bool, StoreError> + Send + Sync>;

/// Why a sync or a targeted upsert failed. Kotlin throws from each of these, and the callers catch them.
#[derive(Debug, thiserror::Error)]
pub enum SearchIndexError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Split(#[from] SplitError),
    // The index builder propagates targeted-sync failures to the write pipeline. Creates and saves report
    // WrittenButUnindexed; startup reconciliation logs the failure and leaves the page dirty.
    // Return an error so those callers can contain it.
    #[error("cannot sync retired/unbound page root={root} id={id}")]
    RetiredOrUnbound { root: String, id: String },
}

// FTS5 flushes pending terms at 1 MiB, so larger batches gain little. Each batch holds less than the budget plus one page.
const INDEX_BATCH_BYTES: usize = 512 * 1024;

fn held_bytes(page: &PageDocuments) -> usize {
    fn strings_bytes(values: &[String], slots: usize) -> usize {
        slots * size_of::<String>() + values.iter().map(String::capacity).sum::<usize>()
    }

    fn path_bytes(path: &TreePath) -> usize {
        let segments = path.segments();
        strings_bytes(segments, segments.len())
    }

    // Owned root names allocate their exact text. Charge the static primary name at the same rate.
    let page_bytes =
        page.content_hash.capacity() + page.root.value().len() + path_bytes(&page.path);
    let section_bytes: usize = page
        .sections
        .iter()
        .map(|section| {
            let SectionDocument {
                page_id: _,
                heading_id,
                title,
                heading,
                heading_path,
                body,
                tags,
                owner,
                aliases,
                path,
                status,
            } = section;
            [
                Some(title),
                heading_id.as_ref(),
                heading.as_ref(),
                Some(body),
                owner.as_ref(),
                Some(status),
            ]
            .into_iter()
            .flatten()
            .map(String::capacity)
            .sum::<usize>()
                + strings_bytes(heading_path, heading_path.capacity())
                + strings_bytes(tags, tags.capacity())
                + strings_bytes(aliases, aliases.capacity())
                + path_bytes(path)
        })
        .sum();
    page_bytes + page.sections.capacity() * size_of::<SectionDocument>() + section_bytes
}

#[derive(Default)]
struct SyncProgress {
    upserted: usize,
    failed: usize,
    first_error: Option<SearchIndexError>,
}

impl SyncProgress {
    fn skip(&mut self, root: &RootName, path: &TreePath, error: SearchIndexError) {
        tracing::warn!(%root, %path, %error, "search sync: skipped page");
        self.failed += 1;
        self.first_error.get_or_insert(error);
    }
}

/// Reconciles a published [`PageIndex`] against the engine's own state.
///
/// Each full [`SearchIndexer::sync`] and [`SearchIndexer::rebuild`] performs one whole read of current durable
/// retired-unbound identities, including a no-op sync, then filters stale engine rows and snapshot inputs. Targeted
/// [`SearchIndexer::sync_page`] reads only the rooted point predicate before splitting or indexing. Pass-local
/// retirement output cannot repair lost delivery; current durable state supplies recovery authority. Engine truth is
/// the self-heal input: empty, replaced, or partially updated search state is reconciled from accepted snapshot pages
/// on the next operation, while durable retirement prevents stale pages from re-entering. Production callers run these
/// operations under the index builder's serialized section.
pub struct SearchIndexer {
    provider: Arc<dyn SearchProvider>,
    splitter: SectionSplitter,
    retired_unbound_ids: RetiredUnboundIds,
    is_retired_unbound: IsRetiredUnbound,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl std::fmt::Debug for SearchIndexer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchIndexer").finish_non_exhaustive()
    }
}

impl SearchIndexer {
    pub fn new(
        provider: Arc<dyn SearchProvider>,
        splitter: SectionSplitter,
        retired_unbound_ids: impl Fn() -> Result<IndexSet<RootedPageId>, StoreError>
        + Send
        + Sync
        + 'static,
        is_retired_unbound: impl Fn(&RootedPageId) -> Result<bool, StoreError> + Send + Sync + 'static,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    ) -> Self {
        Self {
            provider,
            splitter,
            retired_unbound_ids: Box::new(retired_unbound_ids),
            is_retired_unbound: Box::new(is_retired_unbound),
            policies,
        }
    }

    /// Reconciles changed accepted pages and deletes only current retired engine rows.
    /// Once page processing starts, sync finishes the corpus and returns the first skipped page's error, if any.
    /// If every singleton retry of a failed batch fails, sync stops, counts the remaining pages as not attempted,
    /// and returns the batch error if no earlier page was skipped.
    pub fn sync(&self, snapshot: &PageIndex) -> Result<(), SearchIndexError> {
        // Preserve insertion order wherever engine calls or their inputs can observe it.
        let retired = (self.retired_unbound_ids)()?;
        let engine_state = self.provider.indexed_state()?;
        let accepted: Vec<&IndexedPage> = snapshot
            .pages()
            .iter()
            .map(Arc::as_ref)
            .filter(|page| self.accepts(page, &retired))
            .collect();
        let stale: Vec<RootedPageId> = engine_state
            .iter()
            .filter(|(rooted, state)| {
                retired.contains(*rooted) || self.hidden_by_policy(rooted, &state.path)
            })
            .map(|(rooted, _)| rooted.clone())
            .collect();
        let changed: Vec<&IndexedPage> = accepted
            .iter()
            .copied()
            .filter(|page| match engine_state.get(&page.rooted()) {
                None => true,
                Some(state) => state.content_hash != page.content_hash || state.path != page.path,
            })
            .collect();
        if stale.is_empty() && changed.is_empty() {
            tracing::debug!(
                "search sync: scanned {} retired-unbound identity(s), accepted {}, excluded {}; no mutations",
                retired.len(),
                accepted.len(),
                snapshot.pages().len() - accepted.len(),
            );
            return Ok(());
        }
        if !stale.is_empty() {
            self.provider.delete(&stale)?;
        }
        // Write the batch when held bytes reach the budget or slot growth would reach it before a page is added.
        // Committed pages stay in engine state so the next sync can pick up missing or stale pages.
        let changed_count = changed.len();
        let mut progress = SyncProgress::default();
        let mut batch = Vec::new();
        let mut page_bytes = 0;
        let slot_bytes = size_of::<PageDocuments>();
        for page in changed {
            let documents = match self.splitter.split(page, &snapshot.render_sections(page)) {
                Ok(documents) => documents,
                Err(error) => {
                    progress.skip(&page.root, &page.path, error.into());
                    continue;
                }
            };
            if batch.len() == batch.capacity() {
                let next_capacity = (batch.capacity() * 2).max(4);
                if page_bytes + next_capacity * slot_bytes < INDEX_BATCH_BYTES {
                    batch.reserve_exact(next_capacity - batch.len());
                } else {
                    let keep_going = self.index_batch(&batch, &mut progress);
                    batch.clear();
                    page_bytes = 0;
                    if !keep_going {
                        break;
                    }
                }
            }
            page_bytes += held_bytes(&documents);
            batch.push(documents);
            let batch_bytes = page_bytes + batch.capacity() * slot_bytes;
            if batch_bytes >= INDEX_BATCH_BYTES {
                let keep_going = self.index_batch(&batch, &mut progress);
                batch.clear();
                page_bytes = 0;
                if !keep_going {
                    break;
                }
            }
        }
        if !batch.is_empty() {
            self.index_batch(&batch, &mut progress);
        }
        tracing::debug!(
            "search sync: scanned {} retired-unbound identity(s), accepted {}, excluded {}",
            retired.len(),
            accepted.len(),
            snapshot.pages().len() - accepted.len(),
        );
        let failed = (progress.failed != 0).then(|| format!(", {} failed", progress.failed));
        let not_attempted = changed_count - progress.upserted - progress.failed;
        let not_attempted =
            (not_attempted != 0).then(|| format!(", {not_attempted} not attempted"));
        tracing::info!(
            "search sync: {} page(s) upserted, {} deleted{}{}",
            progress.upserted,
            stale.len(),
            failed.as_deref().unwrap_or_default(),
            not_attempted.as_deref().unwrap_or_default(),
        );
        progress.first_error.map_or(Ok(()), Err)
    }

    fn index_batch(&self, batch: &[PageDocuments], progress: &mut SyncProgress) -> bool {
        let Err(error) = self.provider.index(batch) else {
            progress.upserted += batch.len();
            return true;
        };
        // A singleton already had its own transaction.
        if let [page] = batch {
            progress.skip(&page.root, &page.path, error.into());
            return true;
        }

        tracing::warn!(pages = batch.len(), %error, "search sync: retrying failed batch page by page");
        let mut retries = SyncProgress::default();
        for page in batch {
            match self.provider.index(std::slice::from_ref(page)) {
                Ok(()) => retries.upserted += 1,
                Err(error) => retries.skip(&page.root, &page.path, error.into()),
            }
        }
        progress.upserted += retries.upserted;
        progress.failed += retries.failed;
        // If every retry fails, stop on the original batch error unless a page already failed earlier.
        let keep_going = retries.upserted != 0;
        let first_error = if keep_going {
            retries.first_error
        } else {
            Some(error.into())
        };
        if let Some(first_error) = first_error {
            progress.first_error.get_or_insert(first_error);
        }
        keep_going
    }

    /// Rebuilds one generation from accepted pages and returns the accepted input count.
    ///
    /// The page stream extracts and splits sections without generating HTML when the provider pulls a page.
    /// A split failure reaches the provider as an `Err` item and the provider keeps the old generation.
    // Authority, engine and page-stream failures propagate through the index builder. The guarded mutating
    // facade releases the reindex flag before HTTP answers 500; the reindex command exits with status 1.
    pub fn rebuild(&self, snapshot: &PageIndex) -> Result<usize, RebuildError> {
        let retired = (self.retired_unbound_ids)()?;
        let engine_state = self.provider.indexed_state()?;
        let hidden: Vec<RootedPageId> = engine_state
            .iter()
            .filter(|(rooted, state)| self.hidden_by_policy(rooted, &state.path))
            .map(|(rooted, _)| rooted.clone())
            .collect();
        let accepted: Vec<&IndexedPage> = snapshot
            .pages()
            .iter()
            .map(Arc::as_ref)
            .filter(|page| self.accepts(page, &retired))
            .collect();
        let scanned = retired.len();
        // Kotlin `retired + hidden`: the retired entries first, then the hidden ones not already present.
        let mut swap = retired;
        swap.extend(hidden);
        let mut pages = accepted.iter().map(|page| {
            self.splitter
                .split(page, &snapshot.render_sections(page))
                .map_err(|source| Box::new(source) as PageStreamError)
        });
        self.provider.rebuild(&mut pages, Some(swap))?;
        tracing::debug!(
            "search reindex: scanned {} retired-unbound identity(s), accepted {}, excluded {}",
            scanned,
            accepted.len(),
            snapshot.pages().len() - accepted.len(),
        );
        tracing::info!(
            "search reindex: rebuilt the engine for {} page(s)",
            accepted.len()
        );
        Ok(accepted.len())
    }

    /// Runs a point authority check, splits one page, then upserts its documents in one [`SearchProvider::index`]
    /// call. Only full [`SearchIndexer::sync`] reads [`SearchProvider::indexed_state`] to identify changed pages.
    pub fn sync_page(
        &self,
        page: &IndexedPage,
        sections: &[RenderedSection],
    ) -> Result<(), SearchIndexError> {
        if (self.is_retired_unbound)(&page.rooted())? || !self.allows_file(page) {
            return Err(SearchIndexError::RetiredOrUnbound {
                root: page.root.value().to_owned(),
                id: page.id.value(),
            });
        }
        self.provider
            .index(&[self.splitter.split(page, sections)?])?;
        tracing::debug!("search syncPage: upserted {} (root {})", page.id, page.root);
        Ok(())
    }

    fn accepts(&self, page: &IndexedPage, retired: &IndexSet<RootedPageId>) -> bool {
        !retired.contains(&page.rooted()) && self.allows_file(page)
    }

    /// Fails closed: a root with no policy in the map allows nothing.
    fn allows_file(&self, page: &IndexedPage) -> bool {
        allows_root_file(&self.policies, &page.root, &page.path)
    }

    // A missing policy means the root is detached: carry its unretired rows. Only an explicit policy denial is
    // visibility-based cleanup; omission is not deletion authority.
    fn hidden_by_policy(&self, rooted: &RootedPageId, path: &TreePath) -> bool {
        self.policies
            .get(&rooted.root)
            .is_some_and(|policy| !policy.allows_file(path))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, MutexGuard};

    use super::*;
    use crate::log_capture::{LogCapture, captured};
    use crate::page::{Frontmatter, FrontmatterValue, Heading, PageId, RootSection, StringList};
    use crate::render::RenderedSection;
    use crate::search::{PageSearchState, SearchQuery, SearchResults};
    use crate::service::section_splitter::call_log;

    fn id_a() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").expect("valid page id")
    }

    fn id_b() -> PageId {
        PageId::require("0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01").expect("valid page id")
    }

    fn id_c() -> PageId {
        PageId::require("0197c2d1-6f3b-7c45-8d2e-3a7b9f5c8e02").expect("valid page id")
    }

    fn id_d() -> PageId {
        PageId::require("0197d3e2-7a4c-7d56-9e3f-4b8c0a6d9f03").expect("valid page id")
    }

    fn rooted(id: PageId) -> RootedPageId {
        RootedPageId {
            root: RootName::PRIMARY,
            id,
        }
    }

    fn hash(seed: char) -> String {
        format!("sha256:{}", seed.to_string().repeat(64))
    }

    fn path_of(text: &str) -> TreePath {
        TreePath::require(text).expect("valid path")
    }

    fn page(id: PageId, path: &str, content_hash: &str) -> IndexedPage {
        IndexedPage {
            id,
            root: RootName::PRIMARY,
            path: path_of(path),
            slug: "p".to_owned(),
            url_path: Some(path_of(path.strip_suffix(".md").unwrap_or(path))),
            title: "T".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: content_hash.to_owned(),
            commit: None,
            headings: Vec::new(),
            links: Vec::new(),
            render: crate::page::IndexedRender::Prepared {
                html: String::new(),
                sections: vec![RenderedSection {
                    heading_id: None,
                    text: "body".to_owned(),
                }],
            },
        }
    }

    fn state(page: &IndexedPage) -> PageSearchState {
        PageSearchState {
            content_hash: page.content_hash.clone(),
            path: page.path.clone(),
        }
    }

    fn snapshot(pages: Vec<IndexedPage>) -> PageIndex {
        PageIndex::new(vec![RootSection {
            root: RootName::PRIMARY,
            pages: pages.into_iter().map(Arc::new).collect(),
            folders: Vec::new(),
            assets: IndexSet::new(),
        }])
        .expect("valid snapshot")
    }

    /// Kotlin `allowAllPolicies()`: the primary root under `ContentPathPolicy.ALL`.
    fn allow_all() -> IndexMap<RootName, Arc<ContentPathPolicy>> {
        IndexMap::from([(RootName::PRIMARY, ContentPathPolicy::all())])
    }

    /// Which engine calls reach the shared call log. The Kotlin tests install a hook on exactly the calls they check in
    /// order, so each test names its calls here. The splitter's own `split:<id>` entries land in the same log while a
    /// test has spied on splits, so the log is one ordered sequence of the engine calls and the splits.
    #[derive(Clone, Copy, Default)]
    struct Trace {
        indexed_state: bool,
        index: bool,
        delete: bool,
        rebuild: bool,
    }

    /// The engine double.
    struct RecordingProvider {
        engine_state: IndexMap<RootedPageId, PageSearchState>,
        trace: Trace,
        calls: Mutex<Calls>,
        fail_index: bool,
    }

    #[derive(Default)]
    struct Calls {
        /// Mutations only, as Kotlin's `operations` list records them.
        operations: Vec<&'static str>,
        index_batches: Vec<Vec<PageDocuments>>,
        index_batch_page_bytes: Vec<Vec<usize>>,
        deleted: Vec<RootedPageId>,
        rebuilt: Vec<PageDocuments>,
        rebuild_retired: Option<IndexSet<RootedPageId>>,
        rebuild_calls: usize,
        indexed_state_calls: usize,
    }

    impl RecordingProvider {
        fn new(engine_state: IndexMap<RootedPageId, PageSearchState>, trace: Trace) -> Self {
            Self {
                engine_state,
                trace,
                calls: Mutex::new(Calls::default()),
                fail_index: false,
            }
        }

        fn calls(&self) -> MutexGuard<'_, Calls> {
            self.calls.lock().expect("calls lock")
        }

        fn operations(&self) -> Vec<&'static str> {
            self.calls().operations.clone()
        }

        fn indexed(&self) -> Vec<PageDocuments> {
            self.calls()
                .index_batches
                .iter()
                .flatten()
                .cloned()
                .collect()
        }
    }

    /// Kotlin `indexed.captured.single()`: the one document the provider received.
    fn single_indexed(provider: &RecordingProvider) -> PageDocuments {
        let indexed = provider.indexed();
        let [only] = indexed.as_slice() else {
            panic!("expected one indexed document, got {}", indexed.len());
        };
        only.clone()
    }

    impl SearchProvider for RecordingProvider {
        fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
            if self.trace.index {
                call_log::record("index");
            }
            let mut calls = self.calls();
            calls.operations.push("index");
            if self.trace.index {
                calls
                    .index_batch_page_bytes
                    .push(pages.iter().map(held_bytes).collect());
            }
            calls.index_batches.push(pages.to_vec());
            if self.fail_index {
                return Err(StoreError::new(format!(
                    "index failed for {} page(s)",
                    pages.len()
                )));
            }
            Ok(())
        }

        fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError> {
            if self.trace.delete {
                call_log::record("delete");
            }
            let mut calls = self.calls();
            calls.operations.push("delete");
            calls.deleted.extend(ids.iter().cloned());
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
            retired: Option<IndexSet<RootedPageId>>,
        ) -> Result<(), RebuildError> {
            if self.trace.rebuild {
                call_log::record("rebuild");
            }
            self.calls().rebuild_calls += 1;
            let mut rebuilt = Vec::new();
            for item in pages {
                rebuilt.push(item.map_err(RebuildError::Producer)?);
            }
            let mut calls = self.calls();
            calls.operations.push("rebuild");
            calls.rebuilt = rebuilt;
            calls.rebuild_retired = retired;
            Ok(())
        }

        fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
            if self.trace.indexed_state {
                call_log::record("indexedState");
            }
            self.calls().indexed_state_calls += 1;
            Ok(self.engine_state.clone())
        }
    }

    /// The default harness: an authority that returns `retired` for both the whole-set and the point read.
    fn harness(
        engine_state: IndexMap<RootedPageId, PageSearchState>,
        retired: IndexSet<RootedPageId>,
    ) -> (Arc<RecordingProvider>, SearchIndexer) {
        let provider = Arc::new(RecordingProvider::new(engine_state, Trace::default()));
        let point = retired.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            move || Ok(retired.clone()),
            move |id| Ok(point.contains(id)),
            allow_all(),
        );
        (provider, indexer)
    }

    #[test]
    fn add_a_page_the_engine_lacks_is_indexed_nothing_is_deleted() {
        let added = page(id_a(), "a.md", &hash('a'));
        let (provider, indexer) = harness(IndexMap::new(), IndexSet::new());

        indexer.sync(&snapshot(vec![added])).expect("sync");

        assert_eq!(provider.operations(), ["index"]);
        let indexed = provider.indexed();
        assert_eq!(
            indexed.iter().map(|d| d.page_id).collect::<Vec<_>>(),
            [id_a()]
        );
        assert_eq!(
            indexed[0]
                .sections
                .iter()
                .map(|s| s.body.as_str())
                .collect::<Vec<_>>(),
            ["body"]
        );
    }

    #[test]
    fn change_a_content_hash_drift_re_indexes_exactly_that_page() {
        let before = page(id_a(), "a.md", &hash('a'));
        let after = page(id_a(), "a.md", &hash('b'));
        let same = page(id_b(), "b.md", &hash('c'));
        let engine = IndexMap::from([
            (rooted(id_a()), state(&before)),
            (rooted(id_b()), state(&same)),
        ]);
        let (provider, indexer) = harness(engine, IndexSet::new());

        indexer.sync(&snapshot(vec![after, same])).expect("sync");

        assert_eq!(provider.operations(), ["index"]);
        let indexed = provider.indexed();
        assert_eq!(
            indexed.iter().map(|d| d.page_id).collect::<Vec<_>>(),
            [id_a()]
        );
        assert_eq!(indexed[0].content_hash, hash('b'));
    }

    #[test]
    fn move_a_path_change_without_a_content_change_still_re_indexes_path_rides_the_documents() {
        let before = page(id_a(), "old/a.md", &hash('a'));
        let moved = page(id_a(), "new/a.md", &hash('a'));
        let (provider, indexer) = harness(
            IndexMap::from([(rooted(id_a()), state(&before))]),
            IndexSet::new(),
        );

        indexer.sync(&snapshot(vec![moved])).expect("sync");

        assert_eq!(provider.operations(), ["index"]);
        assert_eq!(single_indexed(&provider).path, path_of("new/a.md"));
    }

    #[test]
    fn root_only_change_same_hash_same_relative_path_different_root_still_re_upserts_the_engine_key_distinguishes_roots()
     {
        let current = page(id_a(), "a.md", &hash('a'));
        let engine_thinks = state(&current);
        // The engine holds id A under a DIFFERENT root, so `engine_state[page.rooted]` misses and re-upserts.
        let other_root = RootedPageId {
            root: RootName::require("extra").expect("valid root"),
            id: id_a(),
        };
        let (provider, indexer) = harness(
            IndexMap::from([(other_root, engine_thinks)]),
            IndexSet::new(),
        );

        indexer.sync(&snapshot(vec![current])).expect("sync");

        assert_eq!(provider.operations(), ["index"]);
        assert_eq!(single_indexed(&provider).root, RootName::PRIMARY);
    }

    #[test]
    fn root_rides_the_split_documents_every_page_documents_carries_its_pages_root() {
        let a = page(id_a(), "a.md", &hash('a'));
        let (provider, indexer) = harness(IndexMap::new(), IndexSet::new());

        indexer.sync(&snapshot(vec![a.clone()])).expect("sync");

        assert_eq!(provider.operations(), ["index"]);
        assert_eq!(single_indexed(&provider).root, a.root);
    }

    #[test]
    fn delete_a_retired_page_is_deleted_nothing_is_indexed() {
        let kept = page(id_a(), "a.md", &hash('a'));
        let gone = page(id_b(), "b.md", &hash('b'));
        let (provider, indexer) = harness(
            IndexMap::from([
                (rooted(id_a()), state(&kept)),
                (rooted(id_b()), state(&gone)),
            ]),
            IndexSet::from([rooted(id_b())]),
        );

        indexer.sync(&snapshot(vec![kept])).expect("sync");

        assert_eq!(provider.operations(), ["delete"]);
        assert_eq!(provider.calls().deleted, [rooted(id_b())]);
    }

    // The counterpart to the row above: the two inputs are IDENTICAL except for durable retirement. A page missing
    // from the snapshot with no current retirement authority is not a deletion: it is a page we did not read, which
    // is what a failed submount, a partial restore, and a decoy tree all look like from here.
    #[test]
    fn a_page_gone_from_the_snapshot_without_current_retirement_authority_is_kept() {
        let kept = page(id_a(), "a.md", &hash('a'));
        let unwitnessed = page(id_b(), "b.md", &hash('b'));
        let (provider, indexer) = harness(
            IndexMap::from([
                (rooted(id_a()), state(&kept)),
                (rooted(id_b()), state(&unwitnessed)),
            ]),
            IndexSet::new(),
        );

        indexer.sync(&snapshot(vec![kept])).expect("sync");

        assert!(provider.operations().is_empty());
    }

    #[test]
    fn a_bound_engine_row_hidden_by_policy_is_deleted_even_when_the_snapshot_still_contains_it() {
        let hidden_page = page(id_a(), "hidden/page.md", &hash('a'));
        let hidden_policy = ContentPathPolicy::create(
            |path| !path.value().starts_with("hidden/"),
            |_| true,
            |_| true,
        );
        let provider = Arc::new(RecordingProvider::new(
            IndexMap::from([(rooted(id_a()), state(&hidden_page))]),
            Trace::default(),
        ));
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || Ok(IndexSet::new()),
            |_| Ok(false),
            IndexMap::from([(RootName::PRIMARY, Arc::new(hidden_policy))]),
        );

        indexer.sync(&snapshot(vec![hidden_page])).expect("sync");

        assert_eq!(provider.operations(), ["delete"]);
        assert_eq!(provider.calls().deleted, [rooted(id_a())]);
    }

    #[test]
    fn unchanged_corpus_the_no_op_fast_path_makes_zero_engine_calls_beyond_the_state_read() {
        let a = page(id_a(), "a.md", &hash('a'));
        let b = page(id_b(), "b.md", &hash('b'));
        let (provider, indexer) = harness(
            IndexMap::from([(rooted(id_a()), state(&a)), (rooted(id_b()), state(&b))]),
            IndexSet::new(),
        );

        indexer.sync(&snapshot(vec![a, b])).expect("sync");

        assert_eq!(provider.calls().indexed_state_calls, 1);
        assert!(provider.operations().is_empty());
    }

    #[test]
    fn mixed_delta_one_add_one_change_one_delete_one_unchanged_each_routed_exactly_once() {
        let unchanged = page(id_a(), "a.md", &hash('a'));
        let changed = page(id_b(), "b.md", &hash('e'));
        let added = page(id_c(), "c.md", &hash('c'));
        let engine = IndexMap::from([
            (rooted(id_a()), state(&unchanged)),
            (
                rooted(id_b()),
                PageSearchState {
                    content_hash: hash('b'),
                    path: path_of("b.md"),
                },
            ),
            (
                rooted(id_d()),
                PageSearchState {
                    content_hash: hash('d'),
                    path: path_of("d.md"),
                },
            ),
        ]);
        let (provider, indexer) = harness(engine, IndexSet::from([rooted(id_d())]));

        indexer
            .sync(&snapshot(vec![unchanged, changed, added]))
            .expect("sync");

        assert_eq!(provider.operations(), ["delete", "index"]);
        let indexed: IndexSet<PageId> = provider.indexed().iter().map(|d| d.page_id).collect();
        assert_eq!(indexed, IndexSet::from([id_b(), id_c()]));
        assert_eq!(provider.calls().deleted, [rooted(id_d())]);
    }

    #[test]
    fn self_healing_framing_an_emptied_engine_state_means_a_full_upsert_no_special_path() {
        let a = page(id_a(), "a.md", &hash('a'));
        let b = page(id_b(), "b.md", &hash('b'));
        let (provider, indexer) = harness(IndexMap::new(), IndexSet::new());

        indexer.sync(&snapshot(vec![a, b])).expect("sync");

        assert_eq!(provider.operations(), ["index"]);
        assert_eq!(
            provider
                .indexed()
                .iter()
                .map(|d| d.page_id)
                .collect::<Vec<_>>(),
            [id_a(), id_b()]
        );
    }

    fn partition_page(i: usize, heading_count: usize, tags: &[String], body: &str) -> IndexedPage {
        let mut page = page(
            PageId::require(&format!("0197a3f2-8c4d-7e91-b3a2-{i:012x}")).expect("valid page id"),
            &format!("s/p-{i:02}.md"),
            &hash('a'),
        );
        page.frontmatter.values.insert(
            "tags".to_owned(),
            FrontmatterValue::StringList(StringList {
                values: tags.to_vec(),
            }),
        );
        page.markdown = format!("---\ntags: [{}]\n---\n{body}\n", tags.join(", "));
        let mut sections = vec![RenderedSection {
            heading_id: None,
            text: body.to_owned(),
        }];
        for n in 0..heading_count {
            let id = format!("heading-{n:03}");
            page.markdown.push_str(&format!("\n## {id}\n\ntext\n"));
            page.headings.push(Heading {
                id: id.clone(),
                level: 2,
                text: id.clone(),
                byte_start: None,
                byte_end: None,
            });
            sections.push(RenderedSection {
                heading_id: Some(id),
                text: "text".to_owned(),
            });
        }
        page.render = crate::page::IndexedRender::Prepared {
            html: String::new(),
            sections,
        };
        page
    }

    fn partition_sync(pages: Vec<IndexedPage>) -> Arc<RecordingProvider> {
        let provider = Arc::new(RecordingProvider::new(
            IndexMap::new(),
            Trace {
                index: true,
                ..Trace::default()
            },
        ));
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || Ok(IndexSet::new()),
            |_| Ok(false),
            allow_all(),
        );
        indexer.sync(&snapshot(pages)).expect("sync");
        provider
    }

    #[test]
    fn partition_uses_split_document_bytes_for_metadata_heavy_pages() {
        let tags = ["t".repeat(2048)];
        let pages: Vec<_> = (0..9).map(|i| partition_page(i, 100, &tags, "")).collect();
        assert!(pages.iter().map(|page| page.markdown.len()).sum::<usize>() < INDEX_BATCH_BYTES);

        let provider = partition_sync(pages);

        assert_eq!(
            provider
                .calls()
                .index_batches
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>(),
            [3, 3, 3],
        );
    }

    #[test]
    fn partition_writes_an_oversized_page_before_splitting_the_next_page() {
        let pages: Vec<_> = [1024, 2 * 1024 * 1024, 1024]
            .into_iter()
            .enumerate()
            .map(|(i, bytes)| partition_page(i, 0, &[], &"x".repeat(bytes)))
            .collect();
        let expected = [
            format!("split:{}", pages[0].id),
            format!("split:{}", pages[1].id),
            "index".to_owned(),
            format!("split:{}", pages[2].id),
            "index".to_owned(),
        ];
        call_log::spy();

        let provider = partition_sync(pages);
        let calls = call_log::take();

        assert_eq!(
            provider
                .calls()
                .index_batches
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>(),
            [2, 1],
        );
        assert_eq!(calls, expected);
    }

    #[test]
    fn partition_counts_string_slots_for_short_tags_repeated_on_each_section() {
        let snapshot = snapshot(vec![partition_page(0, 50, &vec!["t".to_owned(); 2000], "")]);
        let page = &snapshot.pages()[0];
        let documents = SectionSplitter
            .split(page, &snapshot.render_sections(page))
            .expect("split");
        let minimum = 51 * 2000 * size_of::<String>();
        let held = held_bytes(&documents);
        assert!(
            held >= minimum,
            "held {held} bytes, tag slots alone need {minimum}"
        );
    }

    #[test]
    fn partition_fills_each_batch_except_the_remainder_and_preserves_page_order() {
        let tags = vec!["t".to_owned(); 200];
        let pages: Vec<_> = (0..10).map(|i| partition_page(i, 45, &tags, "")).collect();
        let expected: Vec<_> = pages.iter().map(|page| page.id).collect();

        let provider = partition_sync(pages);
        let calls = provider.calls();
        let batches = &calls.index_batch_page_bytes;

        assert!(
            batches.len() >= 3,
            "expected at least three batches, got {}",
            batches.len()
        );
        for (i, batch) in batches.iter().enumerate() {
            let page_bytes: usize = batch.iter().sum();
            // All fixture batches fit in the initial four slots; bracket the total even if slots are vacant.
            assert!(batch.len() <= 4);
            assert!(
                page_bytes + 4 * size_of::<PageDocuments>()
                    < INDEX_BATCH_BYTES + batch.last().unwrap(),
                "batch {i} held {page_bytes} page bytes before charging its slots",
            );
            if i + 1 < batches.len() {
                assert!(
                    page_bytes >= INDEX_BATCH_BYTES,
                    "non-final batch {i} held only {page_bytes} page bytes",
                );
            }
        }
        let actual: Vec<_> = calls
            .index_batches
            .iter()
            .flatten()
            .map(|doc| doc.page_id)
            .collect();
        assert_eq!(actual, expected);
    }

    const SLOT_GROWTH_BATCH_SLOTS: usize = 256;

    fn slot_growth_pages() -> Vec<IndexedPage> {
        let slot_bytes = size_of::<PageDocuments>();
        let sample = snapshot(vec![partition_page(1000, 0, &[], "")]);
        let page = &sample.pages()[0];
        let empty = SectionSplitter
            .split(page, &sample.render_sections(page))
            .expect("split");
        let title_bytes =
            (INDEX_BATCH_BYTES - 4096) / SLOT_GROWTH_BATCH_SLOTS - slot_bytes - held_bytes(&empty)
                + page.title.len();
        let title = "x".repeat(title_bytes);
        (1000..1260)
            .map(|i| {
                let mut page = partition_page(i, 0, &[], "body");
                page.title.clone_from(&title);
                page
            })
            .collect()
    }

    #[test]
    fn partition_stays_under_the_bound_when_small_pages_fill_the_batch_slots() {
        let filled_slots = SLOT_GROWTH_BATCH_SLOTS;
        let slot_bytes = size_of::<PageDocuments>();
        let pages = slot_growth_pages();
        let expected: Vec<_> = pages.iter().map(|page| page.id).collect();

        let provider = partition_sync(pages);
        let calls = provider.calls();
        let first = &calls.index_batch_page_bytes[0];
        assert_eq!(first.len(), filled_slots);
        let first_bytes = first.iter().sum::<usize>() + filled_slots * slot_bytes;
        assert!(first_bytes < INDEX_BATCH_BYTES);
        assert!(first_bytes + filled_slots * slot_bytes >= INDEX_BATCH_BYTES);
        let actual: Vec<_> = calls
            .index_batches
            .iter()
            .flatten()
            .map(|doc| doc.page_id)
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn sync_stops_when_every_retry_of_a_slot_growth_batch_fails() {
        let snapshot = snapshot(slot_growth_pages());
        let filled_slots = SLOT_GROWTH_BATCH_SLOTS;
        let provider = Arc::new(RecordingProvider {
            fail_index: true,
            ..RecordingProvider::new(
                IndexMap::new(),
                Trace {
                    index: true,
                    ..Trace::default()
                },
            )
        });
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || Ok(IndexSet::new()),
            |_| Ok(false),
            allow_all(),
        );
        let logs = LogCapture::new(tracing::Level::INFO, Some("search_indexer"));
        call_log::spy();

        let error = tracing::subscriber::with_default(logs.clone(), || indexer.sync(&snapshot))
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            format!("index failed for {filled_slots} page(s)")
        );
        let not_attempted = snapshot.pages().len() - filled_slots;
        assert_eq!(
            captured(&logs),
            [(
                format!(
                    "search sync: 0 page(s) upserted, 0 deleted, {filled_slots} failed, {not_attempted} not attempted"
                ),
                String::new(),
            )]
        );
        let mut expected: Vec<_> = snapshot.pages()[..=filled_slots]
            .iter()
            .map(|page| format!("split:{}", page.id))
            .collect();
        expected.extend(std::iter::repeat_n("index".to_owned(), filled_slots + 1));
        assert_eq!(call_log::take(), expected);
        let calls = provider.calls();
        assert_eq!(calls.index_batches[0].len(), filled_slots);
        assert!(
            calls.index_batches[1..]
                .iter()
                .all(|batch| batch.len() == 1)
        );
    }

    #[test]
    fn sync_reads_durable_retirement_once_before_engine_state_and_filters_unchanged_retired_and_missing_input()
     {
        let unchanged = page(id_a(), "a.md", &hash('a'));
        let retired = page(id_b(), "b.md", &hash('b'));
        let missing = page(id_c(), "c.md", &hash('c'));
        let retired_ids = IndexSet::from([rooted(id_b()), rooted(id_d())]);
        let engine = IndexMap::from([
            (rooted(id_a()), state(&unchanged)),
            (rooted(id_b()), state(&retired)),
            (
                rooted(id_d()),
                PageSearchState {
                    content_hash: hash('d'),
                    path: path_of("d.md"),
                },
            ),
        ]);
        call_log::start();
        let provider = Arc::new(RecordingProvider::new(
            engine,
            Trace {
                indexed_state: true,
                index: true,
                delete: true,
                ..Trace::default()
            },
        ));
        let reads = Arc::new(AtomicUsize::new(0));
        let whole_reads = reads.clone();
        let whole_ids = retired_ids.clone();
        let point_ids = retired_ids.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            move || {
                whole_reads.fetch_add(1, Ordering::SeqCst);
                call_log::record("authority");
                Ok(whole_ids.clone())
            },
            move |id| Ok(point_ids.contains(id)),
            allow_all(),
        );

        indexer
            .sync(&snapshot(vec![unchanged, retired, missing]))
            .expect("sync");

        assert_eq!(reads.load(Ordering::SeqCst), 1);
        let deleted: IndexSet<RootedPageId> = provider.calls().deleted.iter().cloned().collect();
        assert_eq!(deleted, retired_ids);
        let indexed = single_indexed(&provider);
        assert_eq!(indexed.page_id, id_c());
        assert_eq!(
            call_log::take(),
            ["authority", "indexedState", "delete", "index"]
        );
    }

    #[test]
    fn sync_excludes_retired_unchanged_changed_path_moved_and_engine_missing_inputs_before_splitting()
     {
        let unchanged_retired = page(id_b(), "retired-same.md", &hash('b'));
        let changed_retired = page(id_c(), "retired-new.md", &hash('c'));
        let missing_retired = page(id_d(), "retired-missing.md", &hash('d'));
        let accepted = page(id_a(), "accepted.md", &hash('a'));
        let retired_ids = IndexSet::from([rooted(id_b()), rooted(id_c()), rooted(id_d())]);
        let engine = IndexMap::from([
            (rooted(id_b()), state(&unchanged_retired)),
            (
                rooted(id_c()),
                PageSearchState {
                    content_hash: hash('o'),
                    path: path_of("retired-old.md"),
                },
            ),
        ]);
        call_log::spy();
        let provider = Arc::new(RecordingProvider::new(
            engine,
            Trace {
                indexed_state: true,
                index: true,
                ..Trace::default()
            },
        ));
        let whole_ids = retired_ids.clone();
        let point_ids = retired_ids.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            move || {
                call_log::record("authority");
                Ok(whole_ids.clone())
            },
            move |id| Ok(point_ids.contains(id)),
            allow_all(),
        );

        indexer
            .sync(&snapshot(vec![
                accepted,
                unchanged_retired,
                changed_retired,
                missing_retired,
            ]))
            .expect("sync");

        let deleted: IndexSet<RootedPageId> = provider.calls().deleted.iter().cloned().collect();
        assert_eq!(deleted, IndexSet::from([rooted(id_b()), rooted(id_c())]));
        let indexed: Vec<PageId> = provider.indexed().iter().map(|d| d.page_id).collect();
        assert_eq!(indexed, [id_a()]);
        // Kotlin `verify(exactly = 1) { split(id == A) }` and `verify(exactly = 0) { split(id != A) }`: the one split
        // in the sequence is A's, and it comes after the engine read and before its index call.
        assert_eq!(
            call_log::take(),
            [
                "authority".to_owned(),
                "indexedState".to_owned(),
                format!("split:{}", id_a()),
                "index".to_owned(),
            ]
        );
    }

    #[test]
    fn rebuild_reads_authority_once_forwards_the_full_set_streams_accepted_pages_and_returns_accepted_count()
     {
        let a = page(id_a(), "a.md", &hash('a'));
        let retired = page(id_b(), "b.md", &hash('b'));
        let c = page(id_c(), "c.md", &hash('c'));
        let retired_ids = IndexSet::from([rooted(id_b()), rooted(id_d())]);
        call_log::spy();
        let provider = Arc::new(RecordingProvider::new(
            IndexMap::new(),
            Trace {
                rebuild: true,
                ..Trace::default()
            },
        ));
        let reads = Arc::new(AtomicUsize::new(0));
        let whole_reads = reads.clone();
        let whole_ids = retired_ids.clone();
        let point_ids = retired_ids.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            move || {
                whole_reads.fetch_add(1, Ordering::SeqCst);
                call_log::record("authority");
                Ok(whole_ids.clone())
            },
            move |id| Ok(point_ids.contains(id)),
            allow_all(),
        );

        let accepted = indexer
            .rebuild(&snapshot(vec![a, retired, c]))
            .expect("rebuild");

        assert_eq!(accepted, 2);
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        let calls = provider.calls();
        assert_eq!(calls.indexed_state_calls, 1);
        assert_eq!(
            calls.rebuilt.iter().map(|d| d.page_id).collect::<Vec<_>>(),
            [id_a(), id_c()]
        );
        assert_eq!(calls.rebuild_retired, Some(retired_ids));
        drop(calls);
        // Kotlin `verify(exactly = 0) { split(retired) }`: B never appears, because the stream never yields it.
        assert_eq!(
            call_log::take(),
            [
                "authority".to_owned(),
                "rebuild".to_owned(),
                format!("split:{}", id_a()),
                format!("split:{}", id_c()),
            ]
        );
    }

    #[test]
    fn rebuild_reads_authority_before_splitting_and_propagates_the_original_read_failure_without_work()
     {
        call_log::spy();
        let provider = Arc::new(RecordingProvider::new(
            IndexMap::new(),
            Trace {
                rebuild: true,
                ..Trace::default()
            },
        ));
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || Err(StoreError::new("rebuild retirement query failed")),
            |_| Ok(false),
            allow_all(),
        );

        let error = indexer
            .rebuild(&snapshot(vec![page(id_a(), "a.md", &hash('a'))]))
            .expect_err("the authority read failed");

        assert!(matches!(
            &error,
            RebuildError::Store(source) if source.to_string() == "rebuild retirement query failed"
        ));
        assert!(provider.operations().is_empty());
        let calls = provider.calls();
        assert_eq!(calls.indexed_state_calls, 0);
        assert_eq!(calls.rebuild_calls, 0);
        drop(calls);
        // Kotlin `verify(exactly = 0) { split(any()) }`: nothing was split, and the rebuild was never entered.
        assert!(call_log::take().is_empty());
    }

    #[test]
    fn a_nonempty_retirement_set_disjoint_from_engine_and_snapshot_is_a_no_op() {
        let a = page(id_a(), "a.md", &hash('a'));
        let disjoint = rooted(id_d());
        let reads = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(RecordingProvider::new(
            IndexMap::from([(rooted(id_a()), state(&a))]),
            Trace::default(),
        ));
        let whole_reads = reads.clone();
        let whole_disjoint = disjoint.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            move || {
                whole_reads.fetch_add(1, Ordering::SeqCst);
                Ok(IndexSet::from([whole_disjoint.clone()]))
            },
            move |id| Ok(*id == disjoint),
            allow_all(),
        );

        indexer.sync(&snapshot(vec![a])).expect("sync");

        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls().indexed_state_calls, 1);
        assert!(provider.operations().is_empty());
    }

    #[test]
    fn whole_set_authority_failure_aborts_before_indexed_state_splitting_or_mutation() {
        call_log::spy();
        let provider = Arc::new(RecordingProvider::new(IndexMap::new(), Trace::default()));
        let reads = Arc::new(AtomicUsize::new(0));
        let whole_reads = reads.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            move || {
                whole_reads.fetch_add(1, Ordering::SeqCst);
                Err(StoreError::new("retirement query failed"))
            },
            |_| Ok(false),
            allow_all(),
        );

        let error = indexer
            .sync(&snapshot(vec![page(id_a(), "a.md", &hash('a'))]))
            .expect_err("the authority read failed");

        assert!(matches!(
            &error,
            SearchIndexError::Store(source) if source.to_string() == "retirement query failed"
        ));
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls().indexed_state_calls, 0);
        assert!(provider.operations().is_empty());
        // Kotlin `verify(exactly = 0) { split(any()) }`: no engine read, no split, no index.
        assert!(call_log::take().is_empty());
    }

    #[test]
    fn point_authority_is_read_once_and_refuses_without_whole_state_split_or_index_work() {
        call_log::spy();
        let target = page(id_a(), "a.md", &hash('a'));
        let provider = Arc::new(RecordingProvider::new(IndexMap::new(), Trace::default()));
        let point_reads = Arc::new(AtomicUsize::new(0));
        let whole_point_reads = point_reads.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || panic!("whole-set read must not run"),
            move |_| {
                whole_point_reads.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            },
            allow_all(),
        );

        let error = indexer
            .sync_page(&target, &[])
            .expect_err("the page is retired and unbound");

        assert_eq!(point_reads.load(Ordering::SeqCst), 1);
        assert_eq!(
            error.to_string(),
            format!(
                "cannot sync retired/unbound page root={} id={}",
                RootName::PRIMARY.value(),
                id_a().value()
            )
        );
        assert_eq!(provider.calls().indexed_state_calls, 0);
        assert!(provider.operations().is_empty());
        // Kotlin `verify(exactly = 0) { split(any()) }`: the refusal comes before the split.
        assert!(call_log::take().is_empty());
    }

    #[test]
    fn point_authority_failure_propagates_without_a_whole_state_read_or_provider_work() {
        call_log::spy();
        let provider = Arc::new(RecordingProvider::new(IndexMap::new(), Trace::default()));
        let point_reads = Arc::new(AtomicUsize::new(0));
        let whole_point_reads = point_reads.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || panic!("whole-set read must not run"),
            move |_| {
                whole_point_reads.fetch_add(1, Ordering::SeqCst);
                Err(StoreError::new("point retirement query failed"))
            },
            allow_all(),
        );

        let error = indexer
            .sync_page(&page(id_a(), "a.md", &hash('a')), &[])
            .expect_err("the point authority read failed");

        assert!(matches!(
            &error,
            SearchIndexError::Store(source) if source.to_string() == "point retirement query failed"
        ));
        assert_eq!(point_reads.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls().indexed_state_calls, 0);
        assert!(provider.operations().is_empty());
        // Kotlin `verify(exactly = 0) { split(any()) }`: the failed read comes before the split.
        assert!(call_log::take().is_empty());
    }

    #[test]
    fn point_authority_permits_one_split_and_one_single_page_index_without_a_whole_read() {
        call_log::spy();
        let provider = Arc::new(RecordingProvider::new(
            IndexMap::new(),
            Trace {
                index: true,
                ..Trace::default()
            },
        ));
        let point_reads = Arc::new(AtomicUsize::new(0));
        let whole_point_reads = point_reads.clone();
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || panic!("whole-set read must not run"),
            move |_| {
                whole_point_reads.fetch_add(1, Ordering::SeqCst);
                Ok(false)
            },
            allow_all(),
        );

        let target = page(id_a(), "a.md", &hash('a'));
        let crate::page::IndexedRender::Prepared { sections, .. } = &target.render else {
            panic!("expected prepared sections");
        };
        indexer.sync_page(&target, sections).expect("sync_page");

        assert_eq!(point_reads.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls().indexed_state_calls, 0);
        assert_eq!(provider.operations(), ["index"]);
        assert_eq!(single_indexed(&provider).page_id, id_a());
        // Kotlin `verify(exactly = 1) { split(id == A) }`: one split, then the one index call.
        assert_eq!(
            call_log::take(),
            [format!("split:{}", id_a()), "index".to_owned()]
        );
    }

    /// Rust-only. A split failure on the second page must reach the provider as a producer error after the first page
    /// has been yielded, not panic. A rebuild that collected every page before calling the provider would split both
    /// pages and then enter `rebuild`, so the log would read `split:A` and `split:B` before `rebuild`.
    #[test]
    fn rebuild_streams_a_split_failure_to_the_provider_after_the_pages_before_it() {
        let good = page(id_a(), "a.md", &hash('a'));
        let mut broken = page(id_b(), "b.md", &hash('b'));
        broken.render = crate::page::IndexedRender::Prepared {
            html: String::new(),
            sections: vec![RenderedSection {
                heading_id: Some("gone".to_owned()),
                text: "orphan".to_owned(),
            }],
        };
        call_log::spy();
        let provider = Arc::new(RecordingProvider::new(
            IndexMap::new(),
            Trace {
                rebuild: true,
                ..Trace::default()
            },
        ));
        let indexer = SearchIndexer::new(
            provider.clone(),
            SectionSplitter,
            || Ok(IndexSet::new()),
            |_| Ok(false),
            allow_all(),
        );

        let error = indexer
            .rebuild(&snapshot(vec![good, broken]))
            .expect_err("the split failure must fail the rebuild");

        assert!(matches!(
            &error,
            RebuildError::Producer(source) if source.to_string() == "Key gone is missing in the map."
        ));
        assert_eq!(
            call_log::take(),
            [
                "rebuild".to_owned(),
                format!("split:{}", id_a()),
                format!("split:{}", id_b()),
            ]
        );
        assert_eq!(provider.calls().rebuild_calls, 1);
    }
}
