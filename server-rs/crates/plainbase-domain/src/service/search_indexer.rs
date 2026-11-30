//! Port of `server/src/main/kotlin/com/plainbase/domain/service/SearchIndexer.kt`.

use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};

use super::section_splitter::{SectionSplitter, SplitError};
use crate::content::{ContentPathPolicy, TreePath, allows_root_file};
use crate::page::{IndexedPage, PageIndex};
use crate::render::RenderedSection;
use crate::repository::StoreError;
use crate::root::{RootName, RootedPageId};
use crate::search::{PageStreamError, RebuildError, SearchProvider};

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
    /// Caps the split-document working set of a full-corpus [`SearchIndexer::sync`]; a cold start upserts every page.
    pub const INDEX_BATCH: usize = 256;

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
    // Authority reads, engine operations and splitting can fail. The index builder logs its publication
    // listener failure while retaining the published snapshot.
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
        // Cold start (empty engine) makes `changed` the WHOLE corpus, so split and index it in bounded batches rather
        // than materialize every page's documents at once: the same working-set guard `rebuild` gets from its lazy
        // page stream. Each page stays its own transaction inside the provider. A page that fails to split stops the
        // run with its batch unwritten, and so does a batch the provider fails to index, while earlier batches stay
        // committed: partial, not zero, progress. The next sync's engine-truth diff re-detects and repairs the rest.
        if !changed.is_empty() {
            let mut batch = Vec::with_capacity(Self::INDEX_BATCH);
            for page in &changed {
                batch.push(self.splitter.split(page, &snapshot.render_sections(page))?);
                if batch.len() == Self::INDEX_BATCH {
                    self.provider.index(&batch)?;
                    batch.clear();
                }
            }
            if !batch.is_empty() {
                self.provider.index(&batch)?;
            }
        }
        tracing::debug!(
            "search sync: scanned {} retired-unbound identity(s), accepted {}, excluded {}",
            retired.len(),
            accepted.len(),
            snapshot.pages().len() - accepted.len(),
        );
        tracing::info!(
            "search sync: {} page(s) upserted, {} deleted",
            changed.len(),
            stale.len()
        );
        Ok(())
    }

    /// Rebuilds one generation from accepted pages and returns the accepted input count.
    ///
    /// The page stream renders and splits each accepted page when the provider pulls it. A split failure reaches
    /// the provider as an `Err` item and the provider keeps the old generation.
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

    /// Single-page upsert for the targeted reindex path: one [`PageDocuments`](crate::search::PageDocuments) through
    /// the provider's already per-page-transactional [`SearchProvider::index`]. It runs a point authority check
    /// followed by one-page split and index work, not the corpus-wide [`SearchProvider::indexed_state`] diff that
    /// [`SearchIndexer::sync`] makes. The provider controls its own transaction and index costs.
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
    use crate::page::{Frontmatter, PageId, RootSection};
    use crate::render::RenderedSection;
    use crate::search::{PageDocuments, PageSearchState, SearchQuery, SearchResults};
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
    }

    #[derive(Default)]
    struct Calls {
        /// Mutations only, as Kotlin's `operations` list records them.
        operations: Vec<&'static str>,
        index_batches: Vec<Vec<PageDocuments>>,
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
            calls.index_batches.push(pages.to_vec());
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

    #[test]
    fn cold_start_full_upsert_streams_in_bounded_batches_not_one_corpus_sized_index_call() {
        // The other tests drive corpora of three pages or fewer, a single index call, so none exercises the
        // more-than-INDEX_BATCH chunking path. A cold sync of a large corpus must upsert in bounded slices, each page
        // once and in full.
        let many: Vec<IndexedPage> = (0..600)
            .map(|i| {
                page(
                    PageId::require(&format!("0197a3f2-8c4d-7e91-b3a2-{i:012x}"))
                        .expect("valid page id"),
                    &format!("s/p-{i}.md"),
                    &hash('a'),
                )
            })
            .collect();
        let expected: IndexSet<PageId> = many.iter().map(|p| p.id).collect();
        let (provider, indexer) = harness(IndexMap::new(), IndexSet::new());

        indexer.sync(&snapshot(many)).expect("sync");

        let batches = provider.calls().index_batches.clone();
        assert!(batches.len() > 1, "bounded: never one corpus-sized call");
        assert!(
            batches
                .iter()
                .all(|batch| batch.len() <= SearchIndexer::INDEX_BATCH)
        );
        let flattened: Vec<PageId> = batches.iter().flatten().map(|d| d.page_id).collect();
        assert_eq!(flattened.len(), expected.len());
        assert_eq!(flattened.iter().copied().collect::<IndexSet<_>>(), expected);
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
