//! Port of `server/src/test/kotlin/com/plainbase/domain/service/WritePipelineTest.kt`.
//! Also ports `WritePipelineReconcileTest.kt`, `WritePipelineConcurrencyTest.kt`,
//! `WritePipelineCreateRebuildRaceTest.kt`, `WritePipelineCrossRootReindexTest.kt` and
//! `WritePipelineLockOrderingTest.kt` from the same directory, and
//! `server/src/nativeTest/kotlin/com/plainbase/domain/service/WritePipelineNativeTest.kt`.
//!
//! The serialized write pipeline's per-save behavior, its write-ahead dirty journal and startup reconciliation, its
//! concurrency with saves and watcher rebuilds, and its root pinning, over the real index harness: a real
//! `LocalContentStore`, the real renderer and the SQLite repositories. The harness and the pipeline share one content
//! store.

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Barrier, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult, ScanIssue,
    ScanResult, StoreRead, TreePath, TreePathError, WatchCallbacks, WatchHandle,
};
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::kt::SystemClock;
use plainbase_domain::model::{IdentityIssue, WriteOutcome};
use plainbase_domain::page::{IndexedPage, PageId, PageIndex};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, DirtyPage, DirtyPageRepository, IdBinding, IdMapRepository, Stage,
    StoreError, Supersession,
};
use plainbase_domain::root::{
    HistoryMode, RetiredBinding, Root, RootAvailability, RootBackend, RootName, RootRegistry,
    RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
    SearchResults,
};
use plainbase_domain::service::{
    CitationFactory, CreateIntent, IndexBuilderSource, LinkChecker, PublicationListener,
    RootStoreError, SearchIndexer, SectionSplitter, WriteHistoryHook, WriteIntent, WritePipeline,
    WritePipelinePorts,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::FrontmatterReader;
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, allow_all_policies, local_root, with_temp_tree, write_page,
};

pub mod support;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

const EDIT_ME: &str = "guides/edit-me.md";

fn seed_one(root: &Path) -> TestResult {
    Ok(write_page(
        root,
        EDIT_ME,
        "---\ntitle: Edit Me\n---\n\n# Edit Me\n\noriginal body.\n",
    )?)
}

/// The fixture's only published page.
fn target_of(harness: &IndexHarness) -> TestResult<Arc<IndexedPage>> {
    match harness.builder.current().pages() {
        [page] => Ok(page.clone()),
        pages => Err(format!("expected exactly one published page, found {}", pages.len()).into()),
    }
}

/// A save of `bytes` over `page`, based on the hash of the bytes the snapshot published.
fn save_of(page: &IndexedPage, bytes: &str) -> WriteIntent {
    WriteIntent {
        page_id: page.id,
        root: RootName::PRIMARY,
        path: page.path.clone(),
        base_hash: page.content_hash.clone(),
        bytes: bytes.as_bytes().to_vec(),
        author: None,
        committer: None,
    }
}

fn create_of(page_id: PageId, path: &str, bytes: &str) -> Result<CreateIntent, TreePathError> {
    Ok(CreateIntent {
        page_id,
        root: RootName::PRIMARY,
        path: TreePath::require(path)?,
        bytes: bytes.as_bytes().to_vec(),
        author: None,
        committer: None,
    })
}

/// A new page whose identity is already materialized in its frontmatter, as a create composes it.
fn created_page(page_id: PageId, title: &str) -> String {
    format!("---\nid: {page_id}\ntitle: {title}\n---\n\n# {title}\n\nbody.\n")
}

fn edit_grant() -> EditGrant {
    support::grant_for_tests()
}

fn dirty_count(harness: &IndexHarness) -> Result<usize, StoreError> {
    Ok(harness.dirty_pages.all()?.len())
}

/// The journal's only row.
fn only_dirty_row(harness: &IndexHarness) -> TestResult<DirtyPage> {
    match <[DirtyPage; 1]>::try_from(harness.dirty_pages.all()?) {
        Ok([row]) => Ok(row),
        Err(rows) => Err(format!("expected exactly one dirty row, found {}", rows.len()).into()),
    }
}

/// A real local store whose compare-and-swap, exclusive create or classified read answers a fixed result without
/// touching the disk. Every other operation reaches the real store.
struct FixedResultStore {
    delegate: Arc<dyn ContentStore>,
    cas: Option<CasResult>,
    create: Option<CreateResult>,
    classified_read: Option<StoreRead>,
}

impl ContentStore for FixedResultStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.delegate.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        match &self.classified_read {
            Some(result) => Ok(result.clone()),
            None => self.delegate.read_classified(path),
        }
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        match &self.cas {
            Some(result) => Ok(result.clone()),
            None => self
                .delegate
                .compare_and_swap_write(path, base_hash, bytes, hasher),
        }
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        match &self.create {
            Some(result) => Ok(result.clone()),
            None => self.delegate.create_exclusive(path, bytes, hasher),
        }
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

/// A search engine whose `index` fails while `fail_on_index` is set, as a locked FTS database would, and otherwise
/// records the rooted page ids it indexed. `rebuild` and `indexed_state` never fail, so a full rebuild still publishes
/// the snapshot while single-page sync fails. The root is recorded because pages in two roots can share a bare id, and a
/// bare-id record could not tell a reindex of the wrong root's file from the right one.
#[derive(Default)]
struct TogglingSearchProvider {
    fail_on_index: AtomicBool,
    indexed: Mutex<HashSet<RootedPageId>>,
}

fn rooted_id(page: &PageDocuments) -> RootedPageId {
    RootedPageId {
        root: page.root.clone(),
        id: page.page_id,
    }
}

impl SearchProvider for TogglingSearchProvider {
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        if self.fail_on_index.load(Ordering::SeqCst) {
            return Err(StoreError::new("simulated FTS lock on index"));
        }
        self.indexed
            .lock()
            .unwrap()
            .extend(pages.iter().map(rooted_id));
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
            let page = page.map_err(RebuildError::Producer)?;
            self.indexed.lock().unwrap().insert(rooted_id(&page));
        }
        Ok(())
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        Ok(IndexMap::new())
    }
}

/// Counts binds and unchanged-binding confirmations on the harness's real identity repository, and can force the
/// confirmation's answer or make it fail.
struct RecordingConfirmationIdMap {
    delegate: Arc<dyn IdMapRepository>,
    forced_confirmation_result: Option<bool>,
    bind_calls: AtomicUsize,
    confirmation_calls: AtomicUsize,
    confirmation_failure: Mutex<Option<String>>,
}

impl RecordingConfirmationIdMap {
    fn bind_calls(&self) -> usize {
        self.bind_calls.load(Ordering::SeqCst)
    }

    fn confirmation_calls(&self) -> usize {
        self.confirmation_calls.load(Ordering::SeqCst)
    }

    fn fail_confirmation(&self, failure: Option<&str>) {
        *self.confirmation_failure.lock().unwrap() = failure.map(str::to_owned);
    }
}

impl IdMapRepository for RecordingConfirmationIdMap {
    fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
        self.delegate.find(path)
    }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.delegate.roots_holding_id(id)
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.delegate.retired_roots_holding_id(id)
    }

    fn retired_at(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RetiredBinding>, StoreError> {
        self.delegate.retired_at(root, id)
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        self.delegate.binding_in_root(root, id)
    }

    fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
        self.delegate.retired_unbound_ids()
    }

    fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
        self.delegate.is_retired_unbound(rooted)
    }

    fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
        self.delegate.retired_bindings()
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        self.delegate.claimant_state(id)
    }

    fn bind(
        &self,
        path: &RootedPath,
        id: PageId,
        materialized: bool,
        supersession: &Supersession,
    ) -> Result<BindOutcome, StoreError> {
        self.bind_calls.fetch_add(1, Ordering::SeqCst);
        self.delegate.bind(path, id, materialized, supersession)
    }

    fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
        self.confirmation_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(failure) = self.confirmation_failure.lock().unwrap().as_deref() {
            return Err(StoreError::new(failure));
        }
        match self.forced_confirmation_result {
            Some(forced) => Ok(forced),
            None => self.delegate.confirm_unchanged_bindings(expected),
        }
    }

    fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
        self.delegate.mark_materialized(path)
    }

    fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
        self.delegate.bindings()
    }

    fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
        self.delegate.roots()
    }

    fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
        self.delegate.record(issue)
    }

    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
        self.delegate.issues()
    }
}

/// A harness over `options` whose identity repository is wrapped in a [`RecordingConfirmationIdMap`] that the builder,
/// resolver, search and writes all share.
fn recording_harness(
    root: &Path,
    forced_confirmation_result: Option<bool>,
    options: IndexHarnessOptions,
) -> TestResult<(IndexHarness, Arc<RecordingConfirmationIdMap>)> {
    let slot = Arc::new(OnceLock::new());
    let capture = slot.clone();
    let harness = IndexHarness::with_options(
        root,
        IndexHarnessOptions {
            decorate_id_map: Some(Box::new(move |delegate| {
                let recording = Arc::new(RecordingConfirmationIdMap {
                    delegate,
                    forced_confirmation_result,
                    bind_calls: AtomicUsize::new(0),
                    confirmation_calls: AtomicUsize::new(0),
                    confirmation_failure: Mutex::new(None),
                });
                capture.get_or_init(|| recording.clone());
                recording
            })),
            ..options
        },
    )?;
    let recording = slot
        .get()
        .cloned()
        .ok_or("the harness never decorated its identity repository")?;
    Ok((harness, recording))
}

/// Records each commit and the attribution it carried, and answers with a fixed commit.
#[derive(Default)]
struct CapturingHook {
    commits: AtomicUsize,
    author: Mutex<Option<CommitIdentity>>,
    committer: Mutex<Option<CommitIdentity>>,
}

impl WriteHistoryHook for CapturingHook {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        self.commits.fetch_add(1, Ordering::SeqCst);
        *self.author.lock().unwrap() = author.cloned();
        *self.committer.lock().unwrap() = committer.cloned();
        Ok(Some("sha-1".to_owned()))
    }
}

/// A history hook whose every commit fails with its message: a post-write step failing after the bytes landed.
struct FailingHook(&'static str);

impl WriteHistoryHook for FailingHook {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Err(HistoryError::Other(self.0.into()))
    }
}

/// What an [`EligibilityStore`] saw, shared with the test that asserts on it.
#[derive(Default)]
struct StoreObservations {
    scan: Mutex<Option<ScanResult>>,
    read_classified_paths: Mutex<Vec<TreePath>>,
}

impl StoreObservations {
    fn scan(&self) -> TestResult<ScanResult> {
        Ok(self
            .scan
            .lock()
            .unwrap()
            .clone()
            .ok_or("the store was never scanned")?)
    }
}

/// A real local store whose scan result can be rewritten and whose classified read of one path finds no bytes. It
/// records the scan it returned and every classified read it served.
struct EligibilityStore {
    delegate: LocalContentStore,
    scan_mutation: Box<dyn Fn(ScanResult) -> ScanResult + Send + Sync>,
    unread_path: Option<TreePath>,
    seen: Arc<StoreObservations>,
}

impl EligibilityStore {
    fn over(root: &Path, seen: Arc<StoreObservations>) -> TestResult<EligibilityStore> {
        Ok(EligibilityStore {
            delegate: LocalContentStore::new(root.to_owned())?,
            scan_mutation: Box::new(|scan| scan),
            unread_path: None,
            seen,
        })
    }
}

impl ContentStore for EligibilityStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        let scan = (self.scan_mutation)(self.delegate.scan()?);
        *self.seen.scan.lock().unwrap() = Some(scan.clone());
        Ok(scan)
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.seen
            .read_classified_paths
            .lock()
            .unwrap()
            .push(path.clone());
        if self.unread_path.as_ref() == Some(path) {
            return Ok(StoreRead::NoBytes);
        }
        self.delegate.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.delegate
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

fn seed_target(root: &Path, id: &str, path: &str) -> TestResult {
    Ok(write_page(
        root,
        path,
        &format!("---\nid: {id}\ntitle: Target\n---\n\n# Target\n"),
    )?)
}

fn primary_target() -> Result<RootedPath, TreePathError> {
    Ok(RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("target.md")?,
    })
}

fn default_options(_root: &Path) -> TestResult<IndexHarnessOptions> {
    Ok(IndexHarnessOptions::default())
}

fn issue_count(
    harness: &IndexHarness,
    kind: fn(&IdentityIssue) -> bool,
) -> Result<usize, StoreError> {
    Ok(harness
        .id_map
        .issues()?
        .iter()
        .filter(|issue| kind(issue))
        .count())
}

/// Seeds a tree, opens a harness whose confirmation would answer yes if asked, and checks that a create rebuild for
/// `target` never asks: every page of the pass goes through the ordinary bind loop instead.
fn run_ineligible_case(
    seed: impl FnOnce(&Path) -> TestResult,
    target: &RootedPath,
    options: impl FnOnce(&Path) -> TestResult<IndexHarnessOptions>,
    assert_fixture: impl FnOnce(&IndexHarness) -> TestResult,
) -> TestResult {
    with_temp_tree(seed, |root| {
        let (harness, recording) = recording_harness(root, Some(true), options(root)?)?;
        harness.builder.rebuild()?;
        assert_fixture(&harness)?;
        let binds_before = recording.bind_calls();
        let snapshot = harness.builder.rebuild_after_create(target)?;
        assert_eq!(recording.confirmation_calls(), 0);
        // Every non-confirmed, readable assignment uses the ordinary bind loop; a skipped source contributes no new
        // binds, so this also pins the unavailable and incomplete skip arms.
        assert_eq!(
            recording.bind_calls(),
            binds_before + snapshot.pages().len()
        );
        harness.close()
    })
}

fn seed_doc(root: &Path) -> TestResult {
    Ok(write_page(
        root,
        "doc.md",
        "---\ntitle: Doc\n---\n\n# Doc\n\noriginal.\n",
    )?)
}

/// How long a test waits for another thread before failing instead of hanging.
const THREAD_BOUND: Duration = Duration::from_secs(10);

/// Runs `work` on its own thread. The test waits for the result with `recv_timeout`, so a deadlock fails the test
/// instead of hanging it.
fn spawn_bounded<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> mpsc::Receiver<T> {
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        // The receiver is gone only when the test has already failed and stopped waiting.
        let _ = done.send(work());
    });
    result
}

/// The published page at `raw` under `root`.
fn published(harness: &IndexHarness, root: &RootName, raw: &str) -> TestResult<Arc<IndexedPage>> {
    let target = RootedPath {
        root: root.clone(),
        path: TreePath::require(raw)?,
    };
    Ok(harness
        .builder
        .current()
        .by_path()
        .get(&target)
        .cloned()
        .ok_or_else(|| format!("{raw} is not published under '{root}'"))?)
}

fn store_failure(failure: impl Error + Send + Sync + 'static) -> RootStoreError {
    RootStoreError::Other(Box::new(failure))
}

/// Holds a store operation until the test releases it, after telling the test it arrived.
struct Park {
    arrived: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl Park {
    /// The park and the test's two ends: wait on the receiver for the arrival, send on the sender to release.
    fn new() -> (Park, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (arrived, arrival) = mpsc::channel();
        let (release, wait_for_release) = mpsc::channel();
        let park = Park {
            arrived,
            release: Mutex::new(wait_for_release),
        };
        (park, arrival, release)
    }

    fn hold(&self) -> Result<(), RootStoreError> {
        self.arrived.send(()).map_err(store_failure)?;
        self.release
            .lock()
            .unwrap()
            .recv_timeout(THREAD_BOUND)
            .map_err(store_failure)
    }
}

/// Work a test interleaves at one point of a store operation.
type StoreHook = Box<dyn Fn() -> Result<(), RootStoreError> + Send + Sync>;

/// A real store that runs test hooks around its scan, compare-and-swap and exclusive create, so a test can hold or
/// interleave work at exactly those points. Every other operation reaches the real store.
struct HookedStore {
    delegate: Arc<dyn ContentStore>,
    before_scan: StoreHook,
    after_scan: StoreHook,
    after_cas: StoreHook,
    after_create: StoreHook,
}

impl HookedStore {
    fn over(delegate: Arc<dyn ContentStore>) -> HookedStore {
        HookedStore {
            delegate,
            before_scan: Box::new(|| Ok(())),
            after_scan: Box::new(|| Ok(())),
            after_cas: Box::new(|| Ok(())),
            after_create: Box::new(|| Ok(())),
        }
    }
}

impl ContentStore for HookedStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        (self.before_scan)()?;
        let scan = self.delegate.scan()?;
        (self.after_scan)()?;
        Ok(scan)
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.delegate.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        let result = self
            .delegate
            .compare_and_swap_write(path, base_hash, bytes, hasher)?;
        (self.after_cas)()?;
        Ok(result)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        let result = self.delegate.create_exclusive(path, bytes, hasher)?;
        (self.after_create)()?;
        Ok(result)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

/// Records each published snapshot's page paths in publish order. Listeners run synchronously inside the serialized
/// rebuild, so the recording order is the publish order.
struct PathRecorder(Arc<Mutex<Vec<Vec<String>>>>);

impl PublicationListener for PathRecorder {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        _retired: &IndexSet<RootedPageId>,
    ) -> TestResult {
        let paths = snapshot
            .pages()
            .iter()
            .map(|page| page.path.value())
            .collect();
        self.0.lock().unwrap().push(paths);
        Ok(())
    }
}

/// A store whose receiver gets a message for every scan that runs after one of its exclusive creates landed.
fn materialized_coordination_store(root: &Path) -> TestResult<(HookedStore, mpsc::Receiver<()>)> {
    let landed = Arc::new(AtomicBool::new(false));
    let created = landed.clone();
    let (scanned, scan_after_create) = mpsc::channel();
    let store = HookedStore {
        after_scan: Box::new(move || {
            if landed.load(Ordering::SeqCst) {
                scanned.send(()).map_err(store_failure)?;
            }
            Ok(())
        }),
        after_create: Box::new(move || {
            created.store(true, Ordering::SeqCst);
            Ok(())
        }),
        ..HookedStore::over(Arc::new(LocalContentStore::new(root.to_owned())?))
    };
    Ok((store, scan_after_create))
}

fn materialized_bytes(page_id: PageId) -> String {
    format!("---\nid: {page_id}\ntitle: Incoming\n---\n\n# Incoming\n")
}

/// A history hook that records nothing and returns no commit, as when history is off.
struct NoHistory;

impl WriteHistoryHook for NoHistory {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Ok(None)
    }
}

const ROLLBACK_ID: &str = "01900000-0000-7000-8000-0000000000d1";
const ROLLBACK_PATH: &str = "notes/rollback.md";

fn rollback_body(text: &str) -> String {
    format!("---\nid: {ROLLBACK_ID}\ntitle: Rollback\n---\n\n# Rollback\n\n{text}\n")
}

fn rollback_slugged(slug: &str, text: &str) -> String {
    format!("---\nid: {ROLLBACK_ID}\nslug: {slug}\ntitle: Rollback\n---\n\n# Rollback\n\n{text}\n")
}

/// `docs` over `main` and `extra` over `extra`, each scanned by a real store that carries its root name.
fn two_roots(
    main: &Path,
    extra: &Path,
) -> TestResult<(Arc<RootRegistry>, Vec<IndexBuilderSource>)> {
    let docs = local_root("docs", main, true)?;
    let extra_root = local_root("extra", extra, true)?;
    let registry = Arc::new(RootRegistry::of(vec![docs.clone(), extra_root.clone()])?);
    let main_store = LocalContentStore::new(main.to_owned())?.with_root_name(docs.name.clone());
    let extra_store =
        LocalContentStore::new(extra.to_owned())?.with_root_name(extra_root.name.clone());
    let sources = vec![
        IndexBuilderSource::new(docs, Arc::new(main_store), Arc::new(NoOpHistoryProvider)),
        IndexBuilderSource::new(
            extra_root,
            Arc::new(extra_store),
            Arc::new(NoOpHistoryProvider),
        ),
    ];
    Ok((registry, sources))
}

// An external on-disk edit before the compare-and-swap is never clobbered.
#[test]
fn an_external_on_disk_edit_before_reindex_is_never_clobbered_disk_authoritative() -> TestResult {
    with_temp_tree(seed_one, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        // Its content hash is the one the client last saw.
        let page = target_of(&harness)?;

        // Edit the file directly on disk without a rebuild, so the snapshot still shows the old bytes.
        let external = "---\ntitle: Edit Me\n---\n\n# Edit Me\n\nexternally edited.\n";
        write_page(root, EDIT_ME, external)?;

        let save = "---\ntitle: Edit Me\n---\n\n# Edit Me\n\nmy save.\n";
        let outcome = harness
            .write_pipeline(None, None, None)
            .write(&edit_grant(), &save_of(&page, save))?;

        assert!(
            matches!(&outcome, WriteOutcome::Conflict(conflict) if conflict.reason == "content_changed"),
            "{outcome:?}"
        );
        // Disk-authoritative: the external bytes survive, not the saved ones.
        assert_eq!(fs::read(root.join(EDIT_ME))?, external.as_bytes());
        harness.close()
    })
}

// A matching base hash writes the bytes verbatim, never reserialized.
#[test]
fn a_matching_base_hash_writes_bytes_verbatim_and_reflects_in_the_snapshot() -> TestResult {
    with_temp_tree(seed_one, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        let save = "---\ntitle: Edit Me\n---\n\n# Edit Me\n\nverbatim new body.\n";
        let expected_hash = CitationFactory.content_hash(save.as_bytes());

        let outcome = harness
            .write_pipeline(None, None, None)
            .write(&edit_grant(), &save_of(&page, save))?;

        assert!(
            matches!(&outcome, WriteOutcome::Written { new_hash, .. } if *new_hash == expected_hash),
            "{outcome:?}"
        );
        assert_eq!(fs::read(root.join(EDIT_ME))?, save.as_bytes());
        let snapshot = harness.builder.current();
        let reindexed = snapshot
            .page_at(&page.rooted())
            .ok_or("the saved page left the snapshot")?;
        assert_eq!(reindexed.markdown, save);
        assert_eq!(reindexed.content_hash, expected_hash);
        harness.close()
    })
}

// A slug, redirect_from or id change is a rename, not an edit: rejected, never applied.
#[test]
fn a_slug_change_is_rejected_a_redirect_from_change_is_rejected_an_id_change_is_rejected()
-> TestResult {
    // A page with frontmatter `slug` and `redirect_from`, and an `id` when one is given.
    fn doc(id: &str, slug: &str, redirect: &str) -> String {
        let id_line = if id.is_empty() {
            String::new()
        } else {
            format!("id: {id}\n")
        };
        format!(
            "---\n{id_line}title: Slugged\nslug: {slug}\nredirect_from:\n  - {redirect}\n---\n\n# Slugged\n\nbody.\n"
        )
    }
    const HAS_SLUG: &str = "guides/has-slug.md";

    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                HAS_SLUG,
                &doc("", "original-slug", "old/path"),
            )?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let page = target_of(&harness)?;
            let before = fs::read(root.join(HAS_SLUG))?;
            let url_before = page.url_path.clone();
            let pipeline = harness.write_pipeline(None, None, None);
            let rejected_field = |bytes: &str| -> TestResult<String> {
                match pipeline.write(&edit_grant(), &save_of(&page, bytes))? {
                    WriteOutcome::UnsupportedEdit { field } => Ok(field),
                    other => Err(format!("expected UnsupportedEdit, got {other:?}").into()),
                }
            };

            assert_eq!(rejected_field(&doc("", "new-slug", "old/path"))?, "slug");
            assert_eq!(
                rejected_field(&doc("", "original-slug", "other/path"))?,
                "redirect_from"
            );
            assert_eq!(
                rejected_field(&doc(
                    "00000000-0000-0000-0000-000000000000",
                    "original-slug",
                    "old/path"
                ))?,
                "id"
            );

            // The file is untouched on disk, the snapshot's URL is unchanged, and the journal stayed empty because no
            // write happened.
            assert_eq!(fs::read(root.join(HAS_SLUG))?, before);
            let snapshot = harness.builder.current();
            let after = snapshot
                .page_at(&page.rooted())
                .ok_or("the page left the snapshot")?;
            assert_eq!(after.url_path, url_before);
            assert!(harness.dirty_pages.all()?.is_empty());
            harness.close()
        },
    )
}

// The id check compares like for like against the file's current id, not the page id: removing a materialized id line
// (absent against present) is a change, and so is changing it.
#[test]
fn removing_a_materialized_id_is_rejected_changing_it_is_rejected_the_file_is_untouched()
-> TestResult {
    const STABLE: &str = "guides/stable.md";
    let materialized =
        "---\nid: 0190aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee\ntitle: Stable\n---\n\n# Stable\n\nbody.\n";
    with_temp_tree(
        |root| Ok(write_page(root, STABLE, materialized)?),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let page = target_of(&harness)?;
            let before = fs::read(root.join(STABLE))?;
            let pipeline = harness.write_pipeline(None, None, None);

            // Removing the id line entirely is a rename.
            let id_removed = "---\ntitle: Stable\n---\n\n# Stable\n\nbody edited.\n";
            let outcome = pipeline.write(&edit_grant(), &save_of(&page, id_removed))?;
            assert!(
                matches!(&outcome, WriteOutcome::UnsupportedEdit { field } if field == "id"),
                "{outcome:?}"
            );

            // Changing the id to a different value is one too.
            let id_changed = "---\nid: 0190ffff-bbbb-7ccc-8ddd-eeeeeeeeeeee\ntitle: Stable\n---\n\n# Stable\n\nbody.\n";
            let outcome = pipeline.write(&edit_grant(), &save_of(&page, id_changed))?;
            assert!(
                matches!(&outcome, WriteOutcome::UnsupportedEdit { field } if field == "id"),
                "{outcome:?}"
            );

            // Nothing was written either time.
            assert_eq!(fs::read(root.join(STABLE))?, before);
            assert!(harness.dirty_pages.all()?.is_empty());
            harness.close()
        },
    )
}

// A copied page keeps its on-disk frontmatter id but is assigned a fresh page id. The guard compares the submitted id
// with the file's current id, not the page id, so a body edit that keeps the id is a content edit and not a falsely
// rejected rename.
#[test]
fn a_body_only_edit_to_a_page_whose_on_disk_id_differs_from_its_assigned_page_id_is_allowed()
-> TestResult {
    const SHARED_ID: &str = "0190aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee";
    fn dup(body: &str) -> String {
        format!("---\nid: {SHARED_ID}\ntitle: Dup\n---\n\n# Dup\n\n{body}\n")
    }
    with_temp_tree(
        |root| {
            // Two files with the same frontmatter id: the first in path order keeps it, and the other is assigned a
            // minted page id while its on-disk id stays the shared one.
            write_page(root, "a-original.md", &dup("original owner."))?;
            Ok(write_page(root, "b-copy.md", &dup("the copy."))?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let snapshot = harness.builder.current();
            let copy = snapshot
                .by_path()
                .get(&RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require("b-copy.md")?,
                })
                .ok_or("the copy is not published")?;
            assert_eq!(copy.frontmatter.scalar("id"), Some(SHARED_ID));
            // The minted page id really differs from the on-disk one.
            assert_ne!(copy.id.value(), SHARED_ID);

            let edited = dup("the copy, edited.");
            let outcome = harness
                .write_pipeline(None, None, None)
                .write(&edit_grant(), &save_of(copy, &edited))?;
            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
            assert_eq!(fs::read(root.join("b-copy.md"))?, edited.as_bytes());
            harness.close()
        },
    )
}

// A failed read inside the compare-and-swap is a typed Unreadable outcome, not an error.
#[test]
fn an_unreadable_on_disk_file_yields_a_typed_unreadable_not_a_throw() -> TestResult {
    with_temp_tree(seed_one, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        // The compare-and-swap reports Unreadable, as an IO failure on its internal read would.
        let failing_store = Arc::new(FixedResultStore {
            delegate: Arc::new(LocalContentStore::new(root.to_owned())?),
            cas: Some(CasResult::unreadable("simulated permission denied")),
            create: None,
            classified_read: None,
        });
        // The pipeline writes through the failing store over the harness's real builder and repositories.
        let pipeline = harness.write_pipeline(None, Some(failing_store), None);

        let outcome = pipeline.write(&edit_grant(), &save_of(&page, "x"))?;

        assert!(
            matches!(&outcome, WriteOutcome::Unreadable { cause } if cause == "simulated permission denied"),
            "{outcome:?}"
        );
        // Nothing was written, so the mark is cleared.
        assert!(harness.dirty_pages.all()?.is_empty());
        harness.close()
    })
}

// A compare-and-swap copy fallback that may have truncated the target reports a mutated Unreadable. The pipeline then
// keeps the write-ahead mark, the inverse of the cleared case above, so reconcile drift-skips a partial copy (it stays
// marked) and commits and clears a fully landed one.
#[test]
fn a_mutated_target_unreadable_retains_the_dirty_mark_reconcile_drift_skips_a_partial_and_clears_a_fully_landed_copy()
-> TestResult {
    with_temp_tree(seed_one, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        // The compare-and-swap reports a mutated target without writing; the test controls the on-disk bytes below.
        // The real store is scanned so reconcile's read sees the indexed page: a fresh store reads nothing.
        let real = LocalContentStore::new(root.to_owned())?;
        real.scan()?;
        let mutating_store = Arc::new(FixedResultStore {
            delegate: Arc::new(real),
            cas: Some(CasResult::Unreadable {
                cause: "copy truncated the target".to_owned(),
                target_mutated: true,
            }),
            create: None,
            classified_read: None,
        });
        let pipeline = harness.write_pipeline(None, Some(mutating_store), None);
        let save = "---\ntitle: Edit Me\n---\n\n# Edit Me\n\nthe intended save.\n";

        let outcome = pipeline.write(&edit_grant(), &save_of(&page, save))?;
        assert!(
            matches!(outcome, WriteOutcome::Unreadable { .. }),
            "{outcome:?}"
        );
        // The mark is kept over the mutated target, expecting the hash of the intended bytes.
        assert_eq!(dirty_count(&harness)?, 1);

        // Over the still-original bytes on disk (a partial or never-completed copy) the hash no longer matches the
        // expected one: drift-skip, and the page stays marked.
        pipeline.reconcile_dirty_pages()?;
        assert_eq!(dirty_count(&harness)?, 1);

        // Over a fully landed copy the hash matches: commit, reindex and clear the mark.
        write_page(root, EDIT_ME, save)?;
        pipeline.reconcile_dirty_pages()?;
        assert!(harness.dirty_pages.all()?.is_empty());
        harness.close()
    })
}

// A create whose target may have been mutated at the authority reports a mutated Unreadable, and the pipeline keeps the
// write-ahead mark as the compare-and-swap arm does, so reconcile commits a fully landed create or drift-skips. A
// nothing-landed create Unreadable, the default, still clears.
#[test]
fn a_mutated_target_create_unreadable_retains_the_dirty_mark_a_nothing_landed_one_clears_it()
-> TestResult {
    with_temp_tree(
        |_| Ok(()),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let real: Arc<dyn ContentStore> = Arc::new(LocalContentStore::new(root.to_owned())?);
            let failing_create_store = |mutated: bool| -> Arc<dyn ContentStore> {
                Arc::new(FixedResultStore {
                    delegate: real.clone(),
                    cas: None,
                    create: Some(CreateResult::Unreadable {
                        cause: "simulated create failure".to_owned(),
                        target_mutated: mutated,
                    }),
                    classified_read: None,
                })
            };
            let page_id = PageId::require("01900000-0000-7000-8000-0000000000d1")?;
            let intent = create_of(page_id, "doomed.md", &created_page(page_id, "Doomed"))?;

            let outcome = harness
                .write_pipeline(None, Some(failing_create_store(true)), None)
                .create(&support::create_grant_for_tests(), &intent)?;
            assert!(
                matches!(outcome, WriteOutcome::Unreadable { .. }),
                "{outcome:?}"
            );
            // The mark is kept, expecting the hash of the intended bytes.
            assert_eq!(dirty_count(&harness)?, 1);

            harness.dirty_pages.clear(&RootedPageId {
                root: RootName::PRIMARY,
                id: page_id,
            })?;
            let outcome = harness
                .write_pipeline(None, Some(failing_create_store(false)), None)
                .create(&support::create_grant_for_tests(), &intent)?;
            assert!(
                matches!(outcome, WriteOutcome::Unreadable { .. }),
                "{outcome:?}"
            );
            // Nothing landed, so the mark clears.
            assert!(harness.dirty_pages.all()?.is_empty());
            harness.close()
        },
    )
}

// A search-sync failure on create is WrittenButUnindexed, not a clean Written, the dirty row is kept, and a later
// reconcile clears it once search recovers. The create path does not rely on the full rebuild's swallowed search
// listener for its searchability guarantee.
#[test]
fn a_create_whose_search_sync_fails_is_written_but_unindexed_the_dirty_row_is_retained_and_reconcile_recovers_it()
-> TestResult {
    with_temp_tree(
        |_| Ok(()),
        |root| {
            let provider = Arc::new(TogglingSearchProvider::default());
            let authority: Arc<OnceLock<Arc<dyn IdMapRepository>>> = Arc::default();
            let retired = authority.clone();
            let is_retired = authority.clone();
            let unset =
                || StoreError::new("the search authority was read before the harness opened");
            let search_indexer = Arc::new(SearchIndexer::new(
                provider.clone(),
                SectionSplitter,
                move || retired.get().ok_or_else(unset)?.retired_unbound_ids(),
                move |id| is_retired.get().ok_or_else(unset)?.is_retired_unbound(id),
                allow_all_policies([RootName::PRIMARY]),
            ));
            // The toggling engine sees only the targeted reindex's page sync, which the create relies on. The full
            // rebuild still publishes the page, so it is readable, and its listener syncs the harness's own engine.
            let harness = IndexHarness::with_options(
                root,
                IndexHarnessOptions {
                    search_indexer: Some(search_indexer),
                    ..IndexHarnessOptions::default()
                },
            )?;
            authority
                .set(harness.id_map.clone())
                .map_err(|_| "the search authority was already set")?;
            harness.builder.rebuild()?;
            let pipeline = harness.write_pipeline(None, None, None);
            let page_id = PageId::require("01900000-0000-7000-8000-0000000000a1")?;
            let bytes = created_page(page_id, "Created");

            provider.fail_on_index.store(true, Ordering::SeqCst);
            let outcome = pipeline.create(
                &support::create_grant_for_tests(),
                &create_of(page_id, "created.md", &bytes)?,
            )?;

            assert!(
                matches!(outcome, WriteOutcome::WrittenButUnindexed { .. }),
                "{outcome:?}"
            );
            // The bytes are on disk, and the dirty row is kept for reconcile.
            assert_eq!(fs::read(root.join("created.md"))?, bytes.as_bytes());
            assert_eq!(dirty_count(&harness)?, 1);

            // Search recovers; reconcile reruns the now-succeeding single-page sync and clears the mark.
            provider.fail_on_index.store(false, Ordering::SeqCst);
            pipeline.reconcile_dirty_pages()?;
            assert!(harness.dirty_pages.all()?.is_empty());
            assert!(provider.indexed.lock().unwrap().contains(&RootedPageId {
                root: RootName::PRIMARY,
                id: page_id,
            }));
            harness.close()
        },
    )
}

// A create threads the proposer as author and the approver as committer through the intent into the history hook. A
// plain page create leaves both unset, which means the server identity.
#[test]
fn create_threads_author_committer_through_to_the_history_hook() -> TestResult {
    with_temp_tree(
        |_| Ok(()),
        |root| {
            let hook = Arc::new(CapturingHook::default());
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let pipeline = harness.write_pipeline(Some(hook.clone()), None, None);
            let page_id = PageId::require("01900000-0000-7000-8000-0000000000c1")?;
            let author = CommitIdentity {
                name: "ci-bot".to_owned(),
                email: "pb_a@agent.plainbase.local".to_owned(),
            };
            let committer = CommitIdentity {
                name: "Alice Admin".to_owned(),
                email: "alice@builtin.plainbase.local".to_owned(),
            };
            let intent = CreateIntent {
                author: Some(author.clone()),
                committer: Some(committer.clone()),
                ..create_of(page_id, "attr.md", &created_page(page_id, "Attr"))?
            };

            let outcome = pipeline.create(&support::create_grant_for_tests(), &intent)?;

            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
            assert_eq!(*hook.author.lock().unwrap(), Some(author));
            assert_eq!(*hook.committer.lock().unwrap(), Some(committer));
            harness.close()
        },
    )
}

#[test]
fn only_an_eligible_create_uses_unchanged_confirmation_ordinary_rebuild_stays_on_bind_path()
-> TestResult {
    with_temp_tree(
        |root| {
            write_page(
                root,
                "existing-a.md",
                "---\nid: 01900000-0000-7000-8000-0000000000d1\ntitle: Existing A\n---\n\n# Existing A\n",
            )?;
            Ok(write_page(
                root,
                "existing-b.md",
                "---\nid: 01900000-0000-7000-8000-0000000000d2\ntitle: Existing B\n---\n\n# Existing B\n",
            )?)
        },
        |root| {
            let (harness, recording) =
                recording_harness(root, None, IndexHarnessOptions::default())?;
            harness.observe(&RootName::PRIMARY)?;
            harness.builder.rebuild()?;
            assert_eq!(recording.confirmation_calls(), 0);
            assert_eq!(recording.bind_calls(), 2);

            let page_id = PageId::require("01900000-0000-7000-8000-0000000000e1")?;
            let outcome = harness.write_pipeline(None, None, None).create(
                &support::create_grant_for_tests(),
                &create_of(page_id, "confirmed.md", &created_page(page_id, "Confirmed"))?,
            )?;
            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );

            assert_eq!(recording.confirmation_calls(), 1);
            // The create's initial durable bind is the only per-page bind; the rebuild's resolver confirmed the set.
            assert_eq!(recording.bind_calls(), 3);
            harness.close()
        },
    )
}

#[test]
fn a_create_confirmation_failure_retains_bytes_dirty_recovery_and_the_old_published_snapshot()
-> TestResult {
    with_temp_tree(
        |_| Ok(()),
        |root| {
            let (harness, recording) =
                recording_harness(root, None, IndexHarnessOptions::default())?;
            harness.observe(&RootName::PRIMARY)?;
            let old = harness.builder.rebuild()?;
            let pipeline = harness.write_pipeline(None, None, None);
            let page_id = PageId::require("01900000-0000-7000-8000-0000000000e3")?;
            let bytes = format!(
                "---\nid: {page_id}\ntitle: Confirmation failure\n---\n\n# Confirmation failure\n"
            );
            let failure = "confirmation failed after CREATE bytes landed";
            recording.fail_confirmation(Some(failure));

            let outcome = pipeline.create(
                &support::create_grant_for_tests(),
                &create_of(page_id, "confirmation-failure.md", &bytes)?,
            )?;

            assert!(
                matches!(&outcome, WriteOutcome::WrittenButUnindexed { cause, .. } if cause == failure),
                "{outcome:?}"
            );
            assert_eq!(
                fs::read(root.join("confirmation-failure.md"))?,
                bytes.as_bytes()
            );
            assert_eq!(dirty_count(&harness)?, 1);
            assert!(Arc::ptr_eq(&harness.builder.current(), &old));
            assert!(harness.builder.current().pages().is_empty());
            assert_eq!(recording.confirmation_calls(), 1);

            // Startup-style recovery publishes the landed page before the existing targeted dirty replay.
            recording.fail_confirmation(None);
            harness.builder.rebuild()?;
            pipeline.reconcile_dirty_pages()?;
            assert!(harness.dirty_pages.all()?.is_empty());
            assert!(
                harness
                    .builder
                    .current()
                    .by_path()
                    .contains_key(&RootedPath {
                        root: RootName::PRIMARY,
                        path: TreePath::require("confirmation-failure.md")?,
                    })
            );
            harness.close()
        },
    )
}

#[test]
fn a_declined_create_confirmation_falls_back_to_the_original_ordered_binds() -> TestResult {
    with_temp_tree(
        |_| Ok(()),
        |root| {
            let (harness, recording) =
                recording_harness(root, Some(false), IndexHarnessOptions::default())?;
            harness.observe(&RootName::PRIMARY)?;
            harness.builder.rebuild()?;
            let page_id = PageId::require("01900000-0000-0000-0000-0000000000e2")?;

            let outcome = harness.write_pipeline(None, None, None).create(
                &support::create_grant_for_tests(),
                &create_of(page_id, "fallback.md", &created_page(page_id, "Fallback"))?,
            )?;
            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );

            assert_eq!(recording.confirmation_calls(), 1);
            // The create's initial bind, plus the resolver's ordinary bind after the confirmation declined.
            assert_eq!(recording.bind_calls(), 2);
            harness.close()
        },
    )
}

#[test]
fn create_confirmation_requires_one_exact_registered_local_root() -> TestResult {
    let target = primary_target()?;
    run_ineligible_case(
        |root| {
            seed_target(root, "01900000-0000-7000-8000-0000000000f1", "target.md")?;
            Ok(write_page(
                root,
                "extra/other.md",
                "---\nid: 01900000-0000-7000-8000-0000000000f2\ntitle: Other\n---\n\n# Other\n",
            )?)
        },
        &target,
        |root| {
            let docs = local_root("docs", root, true)?;
            let extra = local_root("extra", &root.join("extra"), true)?;
            Ok(IndexHarnessOptions {
                root_registry: Some(Arc::new(RootRegistry::of(vec![
                    docs.clone(),
                    extra.clone(),
                ])?)),
                sources: Some(vec![
                    IndexBuilderSource::new(
                        docs,
                        Arc::new(LocalContentStore::new(root.to_owned())?),
                        Arc::new(NoOpHistoryProvider),
                    ),
                    IndexBuilderSource::new(
                        extra,
                        Arc::new(LocalContentStore::new(root.join("extra"))?),
                        Arc::new(NoOpHistoryProvider),
                    ),
                ]),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            assert_eq!(harness.root_registry.roots().len(), 2);
            assert_eq!(harness.actual_sources().len(), 2);
            assert_eq!(harness.builder.current().pages().len(), 3);
            Ok(())
        },
    )?;

    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000f3", "target.md"),
        &target,
        |root| {
            Ok(IndexHarnessOptions {
                root_registry: Some(Arc::new(RootRegistry::of(vec![
                    local_root("docs", root, true)?,
                    local_root("extra", &root.join("unconfigured"), true)?,
                ])?)),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            assert_eq!(harness.root_registry.roots().len(), 2);
            assert_eq!(harness.actual_sources().len(), 1);
            assert_eq!(harness.builder.current().pages().len(), 1);
            Ok(())
        },
    )?;

    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000f4", "target.md"),
        &target,
        |_| {
            Ok(IndexHarnessOptions {
                registered_roots_override: Some(HashSet::from([RootName::require("extra")?])),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            let names: Vec<&RootName> = harness
                .root_registry
                .roots()
                .iter()
                .map(|root| &root.name)
                .collect();
            assert_eq!(names, [&RootName::PRIMARY]);
            assert_eq!(target_of(harness)?.root, RootName::PRIMARY);
            Ok(())
        },
    )?;

    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000f5", "target.md"),
        &target,
        |_| {
            Ok(IndexHarnessOptions {
                root_registry: Some(Arc::new(RootRegistry::of(vec![Root::new(
                    RootName::PRIMARY,
                    RootBackend::Object {
                        bucket: "test-bucket".to_owned(),
                        prefix: "docs".to_owned(),
                    },
                    true,
                    HistoryMode::Off,
                )])?)),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            match harness.actual_sources() {
                [source] => assert!(
                    matches!(source.root.backend, RootBackend::Object { .. }),
                    "{source:?}"
                ),
                sources => {
                    return Err(format!("expected one source, found {}", sources.len()).into());
                }
            }
            assert_eq!(harness.builder.current().pages().len(), 1);
            Ok(())
        },
    )
}

#[test]
fn create_confirmation_rejects_incomplete_buffered_and_unavailable_evidence() -> TestResult {
    let target = primary_target()?;

    let incomplete_scan = Arc::new(StoreObservations::default());
    let seen = incomplete_scan.clone();
    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000f6", "target.md"),
        &target,
        move |root| {
            let store = EligibilityStore {
                scan_mutation: Box::new(|scan| ScanResult {
                    complete: false,
                    ..scan
                }),
                ..EligibilityStore::over(root, seen)?
            };
            Ok(IndexHarnessOptions {
                content_store: Some(Arc::new(store)),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            assert!(!incomplete_scan.scan()?.complete);
            assert_eq!(harness.builder.current().pages().len(), 1);
            Ok(())
        },
    )?;

    let incomplete_page_read = Arc::new(StoreObservations::default());
    let seen = incomplete_page_read.clone();
    let unread_path = TreePath::require("unread.md")?;
    let unread = unread_path.clone();
    run_ineligible_case(
        |root| {
            seed_target(root, "01900000-0000-7000-8000-0000000000f7", "target.md")?;
            Ok(write_page(
                root,
                "unread.md",
                "---\nid: 01900000-0000-7000-8000-0000000000ff\ntitle: Unread\n---\n\n# Unread\n",
            )?)
        },
        &target,
        move |root| {
            let store = EligibilityStore {
                unread_path: Some(unread),
                ..EligibilityStore::over(root, seen)?
            };
            Ok(IndexHarnessOptions {
                content_store: Some(Arc::new(store)),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            assert_eq!(
                *incomplete_page_read.read_classified_paths.lock().unwrap(),
                [target.path.clone(), unread_path.clone()]
            );
            let snapshot = harness.builder.current();
            assert!(snapshot.by_path().contains_key(&target));
            assert!(!snapshot.by_path().contains_key(&RootedPath {
                root: target.root.clone(),
                path: unread_path,
            }));
            Ok(())
        },
    )?;

    let buffered_scan = Arc::new(StoreObservations::default());
    let seen = buffered_scan.clone();
    let collision = ScanIssue::PathCollision {
        path: TreePath::require("buffered.md")?,
        winner_raw_name: "buffered.md".to_owned(),
        loser_raw_name: "buffered-copy.md".to_owned(),
    };
    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000f8", "target.md"),
        &target,
        move |root| {
            let store = EligibilityStore {
                scan_mutation: Box::new(move |mut scan| {
                    scan.issues.push(collision.clone());
                    scan
                }),
                ..EligibilityStore::over(root, seen)?
            };
            Ok(IndexHarnessOptions {
                content_store: Some(Arc::new(store)),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            assert_eq!(buffered_scan.scan()?.issues.len(), 1);
            assert_eq!(
                issue_count(harness, |issue| matches!(
                    issue,
                    IdentityIssue::PathCollision(_)
                ))?,
                1
            );
            Ok(())
        },
    )?;

    run_ineligible_case(
        |root| {
            write_page(
                root,
                "a.md",
                "---\nid: 01900000-0000-7000-8000-0000000000f9\nslug: same\ntitle: A\n---\n\n# A\n",
            )?;
            Ok(write_page(
                root,
                "b.md",
                "---\nid: 01900000-0000-7000-8000-0000000000fa\nslug: same\ntitle: B\n---\n\n# B\n",
            )?)
        },
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("a.md")?,
        },
        default_options,
        |harness| {
            assert_eq!(harness.builder.current().pages().len(), 2);
            assert_eq!(
                issue_count(harness, |issue| matches!(
                    issue,
                    IdentityIssue::PathSlugCollision(_)
                ))?,
                1
            );
            Ok(())
        },
    )?;

    let unavailable = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
    unavailable.mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);
    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000fb", "target.md"),
        &target,
        |_| {
            Ok(IndexHarnessOptions {
                availability: Some(unavailable),
                ..IndexHarnessOptions::default()
            })
        },
        |harness| {
            assert!(
                !harness
                    .availability
                    .current()
                    .is_available(&RootName::PRIMARY)
            );
            assert!(harness.builder.current().pages().is_empty());
            Ok(())
        },
    )
}

#[test]
fn create_confirmation_rejects_absent_wrong_root_unmaterialized_and_conflicted_assignments()
-> TestResult {
    let target = primary_target()?;
    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000fc", "present.md"),
        &target,
        default_options,
        |harness| {
            assert!(!harness.builder.current().by_path().contains_key(&target));
            Ok(())
        },
    )?;

    let wrong_root = RootedPath {
        root: RootName::require("extra")?,
        path: TreePath::require("target.md")?,
    };
    run_ineligible_case(
        |root| seed_target(root, "01900000-0000-7000-8000-0000000000fd", "target.md"),
        &wrong_root,
        default_options,
        |harness| {
            assert_eq!(target_of(harness)?.root, RootName::PRIMARY);
            assert!(
                !harness
                    .builder
                    .current()
                    .by_path()
                    .contains_key(&wrong_root)
            );
            Ok(())
        },
    )?;

    run_ineligible_case(
        |root| {
            Ok(write_page(
                root,
                "target.md",
                "---\ntitle: Target\n---\n\n# Target\n",
            )?)
        },
        &target,
        default_options,
        |harness| {
            let binding = harness
                .id_map
                .find(&target)?
                .ok_or("the target has no binding")?;
            assert!(!binding.materialized);
            assert!(!target_of(harness)?.materialized);
            Ok(())
        },
    )?;

    run_ineligible_case(
        |root| {
            seed_target(root, "01900000-0000-7000-8000-0000000000fe", "target.md")?;
            Ok(write_page(
                root,
                "copy.md",
                "---\nid: 01900000-0000-7000-8000-0000000000fe\ntitle: Copy\n---\n\n# Copy\n",
            )?)
        },
        &target,
        default_options,
        |harness| {
            assert_eq!(
                issue_count(harness, |issue| matches!(
                    issue,
                    IdentityIssue::DuplicateId(_)
                ))?,
                1
            );
            assert_eq!(harness.builder.current().pages().len(), 2);
            Ok(())
        },
    )
}

// A post-write step that fails after the compare-and-swap succeeded yields WrittenButUnindexed: the bytes are on disk,
// and the page stays dirty with the new bytes' hash and stage, which proves the mark was written before the disk write.
#[test]
fn a_post_write_failure_yields_written_but_unindexed_with_the_bytes_on_disk_and_a_write_ahead_mark()
-> TestResult {
    with_temp_tree(seed_doc, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        let save = "---\ntitle: Doc\n---\n\n# Doc\n\nsaved but unindexed.\n";
        let expected_hash = CitationFactory.content_hash(save.as_bytes());
        // The history hook fails after the compare-and-swap write succeeded.
        let pipeline =
            harness.write_pipeline(Some(Arc::new(FailingHook("commit blew up"))), None, None);

        let outcome = pipeline.write(&edit_grant(), &save_of(&page, save))?;

        assert!(
            matches!(&outcome, WriteOutcome::WrittenButUnindexed { new_hash, .. } if *new_hash == expected_hash),
            "{outcome:?}"
        );
        // The bytes are durably on disk.
        assert_eq!(fs::read(root.join("doc.md"))?, save.as_bytes());
        let dirty = only_dirty_row(&harness)?;
        assert_eq!(dirty.page_id, page.id);
        // The new hash, written before the disk write.
        assert_eq!(dirty.expected_hash, expected_hash);
        assert_eq!(dirty.stage, Stage::Writing);
        harness.close()
    })
}

// A no-write retry after a prior WrittenButUnindexed restores the prior recovery record. Poisoning it with this
// attempt's hash or clearing it would make reconcile drift-skip or lose the earlier on-disk but unindexed bytes.
#[test]
fn a_no_write_conflict_after_a_prior_written_but_unindexed_restores_the_prior_dirty_row_intact()
-> TestResult {
    with_temp_tree(seed_doc, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;

        // The first attempt lands bytes B on disk, then a post-write step fails, so the dirty row expects hash(B).
        let bytes_b = "---\ntitle: Doc\n---\n\n# Doc\n\nbytes B on disk, unindexed.\n";
        let outcome = harness
            .write_pipeline(Some(Arc::new(FailingHook("commit blew up"))), None, None)
            .write(&edit_grant(), &save_of(&page, bytes_b))?;
        assert!(
            matches!(outcome, WriteOutcome::WrittenButUnindexed { .. }),
            "{outcome:?}"
        );
        let hash_b = CitationFactory.content_hash(bytes_b.as_bytes());
        assert_eq!(only_dirty_row(&harness)?.expected_hash, hash_b);

        // A retry on a stale base hash is a compare-and-swap mismatch that writes nothing. The prior row survives with
        // hash(B), neither replaced by this attempt's hash nor cleared.
        let bytes_c = "---\ntitle: Doc\n---\n\n# Doc\n\nbytes C never written.\n";
        let retry = WriteIntent {
            base_hash: "sha256:stale-base".to_owned(),
            ..save_of(&page, bytes_c)
        };
        let outcome = harness
            .write_pipeline(None, None, None)
            .write(&edit_grant(), &retry)?;
        assert!(
            matches!(&outcome, WriteOutcome::Conflict(conflict) if conflict.reason == "content_changed"),
            "{outcome:?}"
        );
        let after_conflict = only_dirty_row(&harness)?;
        assert_eq!(after_conflict.expected_hash, hash_b);
        assert_eq!(after_conflict.page_id, page.id);

        // Reconcile still recovers B: the on-disk hash matches the recorded one, so it reindexes and clears.
        harness
            .write_pipeline(None, None, None)
            .reconcile_dirty_pages()?;
        assert!(harness.dirty_pages.all()?.is_empty());
        let snapshot = harness.builder.current();
        let reindexed = snapshot
            .page_at(&page.rooted())
            .ok_or("the page left the snapshot")?;
        assert_eq!(reindexed.content_hash, hash_b);
        harness.close()
    })
}

// A crash between the mark and the write leaves an on-disk hash that differs from the recorded one, so reconcile
// drift-skips and leaves the mark.
#[test]
fn reconcile_drift_skips_a_marked_page_whose_on_disk_bytes_never_matched_the_recorded_hash()
-> TestResult {
    with_temp_tree(seed_doc, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        // Simulate the crash: mark with a hash the on-disk bytes do not have.
        harness.dirty_pages.mark(
            page.id,
            &RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            },
            "sha256:neverwritten",
            Stage::Writing,
        )?;

        harness
            .write_pipeline(None, None, None)
            .reconcile_dirty_pages()?;

        assert_eq!(only_dirty_row(&harness)?.page_id, page.id);
        harness.close()
    })
}

// The pipeline never resolves or clears a dirty row under a root other than its own against its own root's tree; it
// skips the row with a warning.
#[test]
fn reconcile_skips_a_dirty_row_whose_root_differs_from_the_pipelines_leaving_it_marked()
-> TestResult {
    with_temp_tree(seed_doc, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        let extra = RootName::require("extra")?;
        harness.dirty_pages.mark(
            page.id,
            &RootedPath {
                root: extra.clone(),
                path: page.path.clone(),
            },
            &page.content_hash,
            Stage::Writing,
        )?;

        harness
            .write_pipeline(None, None, None)
            .reconcile_dirty_pages()?;

        assert_eq!(only_dirty_row(&harness)?.path.root, extra);
        harness.close()
    })
}

// A matching-hash mark (a write that completed but was never cleared) is reindexed and cleared; a mark for bytes that
// never landed is left.
#[test]
fn reconcile_reindexes_a_matching_hash_page_and_clears_it_leaving_a_drifted_page_marked()
-> TestResult {
    with_temp_tree(
        |root| {
            write_page(
                root,
                "match.md",
                "---\ntitle: Match\n---\n\n# Match\n\nbody.\n",
            )?;
            Ok(write_page(
                root,
                "drift.md",
                "---\ntitle: Drift\n---\n\n# Drift\n\nbody.\n",
            )?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let snapshot = harness.builder.current();
            let page_at = |raw: &str| -> TestResult<Arc<IndexedPage>> {
                let target = RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require(raw)?,
                };
                Ok(snapshot
                    .by_path()
                    .get(&target)
                    .cloned()
                    .ok_or("the page is not published")?)
            };
            let matched = page_at("match.md")?;
            let drift = page_at("drift.md")?;

            let match_on_disk = fs::read(root.join("match.md"))?;
            let match_hash = CitationFactory.content_hash(&match_on_disk);
            harness.dirty_pages.mark(
                matched.id,
                &RootedPath {
                    root: matched.root.clone(),
                    path: matched.path.clone(),
                },
                &match_hash,
                Stage::Writing,
            )?;
            harness.dirty_pages.mark(
                drift.id,
                &RootedPath {
                    root: drift.root.clone(),
                    path: drift.path.clone(),
                },
                "sha256:neverwritten",
                Stage::Writing,
            )?;

            harness
                .write_pipeline(None, None, None)
                .reconcile_dirty_pages()?;

            let remaining: HashSet<PageId> = harness
                .dirty_pages
                .all()?
                .iter()
                .map(|row| row.page_id)
                .collect();
            assert_eq!(remaining, HashSet::from([drift.id]));
            let current = harness.builder.current();
            let reindexed = current
                .page_at(&matched.rooted())
                .ok_or("the matched page left the snapshot")?;
            assert_eq!(reindexed.content_hash, match_hash);
            harness.close()
        },
    )
}

#[test]
fn reconcile_keeps_the_recovery_row_when_the_root_disappears_under_its_classified_read()
-> TestResult {
    with_temp_tree(seed_doc, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        harness.dirty_pages.mark(
            page.id,
            &RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            },
            &page.content_hash,
            Stage::Writing,
        )?;
        let real = LocalContentStore::new(root.to_owned())?;
        real.scan()?;
        let vanishing = Arc::new(FixedResultStore {
            delegate: Arc::new(real),
            cas: None,
            create: None,
            classified_read: Some(StoreRead::RootDown),
        });

        harness
            .write_pipeline(None, Some(vanishing), None)
            .reconcile_dirty_pages()?;

        assert_eq!(only_dirty_row(&harness)?.page_id, page.id);
        harness.close()
    })
}

#[test]
fn reconcile_keeps_the_recovery_row_when_a_post_read_recovery_step_fails() -> TestResult {
    with_temp_tree(seed_doc, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        harness.dirty_pages.mark(
            page.id,
            &RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            },
            &page.content_hash,
            Stage::Writing,
        )?;
        let real = LocalContentStore::new(root.to_owned())?;
        real.scan()?;
        let pipeline = harness.write_pipeline(
            Some(Arc::new(FailingHook("recovery commit failed"))),
            Some(Arc::new(real)),
            None,
        );

        pipeline.reconcile_dirty_pages()?;

        assert_eq!(only_dirty_row(&harness)?.page_id, page.id);
        harness.close()
    })
}

#[test]
fn reconcile_leaves_a_newly_hidden_recovery_row_untouched() -> TestResult {
    with_temp_tree(seed_doc, |root| {
        let hidden = Arc::new(ContentPathPolicy::create(|_| false, |_| false, |_| false));
        let harness = IndexHarness::with_options(
            root,
            IndexHarnessOptions {
                policies: Some(IndexMap::from([(RootName::PRIMARY, hidden)])),
                ..IndexHarnessOptions::default()
            },
        )?;
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let target = RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("doc.md")?,
        };
        let bytes = fs::read(root.join("doc.md"))?;
        harness.dirty_pages.mark(
            id,
            &target,
            &CitationFactory.content_hash(&bytes),
            Stage::Writing,
        )?;
        let hook = Arc::new(CapturingHook::default());
        // The store is never scanned, so a read would find no bytes and keep the row anyway. Observing the reads is
        // what shows the hidden row is skipped before it is read.
        let seen = Arc::new(StoreObservations::default());
        let observed = Arc::new(EligibilityStore::over(root, seen.clone())?);

        harness
            .write_pipeline(Some(hook.clone()), Some(observed), None)
            .reconcile_dirty_pages()?;

        assert_eq!(only_dirty_row(&harness)?.page_id, id);
        assert_eq!(hook.commits.load(Ordering::SeqCst), 0);
        assert!(seen.read_classified_paths.lock().unwrap().is_empty());
        harness.close()
    })
}

fn seed_two(root: &Path) -> TestResult {
    write_page(root, "a.md", "---\ntitle: A\n---\n\n# A\n\nbody a.\n")?;
    Ok(write_page(
        root,
        "b.md",
        "---\ntitle: B\n---\n\n# B\n\nbody b.\n",
    )?)
}

/// Starts one save per intent on its own thread; the saves wait for each other so they run concurrently.
fn race_saves(
    pipeline: &Arc<WritePipeline>,
    intents: Vec<WriteIntent>,
) -> TestResult<Vec<WriteOutcome>> {
    let start = Arc::new(Barrier::new(intents.len()));
    let saves: Vec<_> = intents
        .into_iter()
        .map(|intent| {
            let pipeline = pipeline.clone();
            let start = start.clone();
            spawn_bounded(move || {
                start.wait();
                pipeline.write(&edit_grant(), &intent)
            })
        })
        .collect();
    saves
        .into_iter()
        .map(|save| Ok(save.recv_timeout(THREAD_BOUND)??))
        .collect()
}

// The pipeline serializes saves: two pages saved concurrently both land verbatim.
#[test]
fn concurrent_saves_to_two_different_pages_both_succeed_and_write_verbatim() -> TestResult {
    with_temp_tree(seed_two, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let pipeline = Arc::new(harness.write_pipeline(None, None, None));
        let page_a = published(&harness, &RootName::PRIMARY, "a.md")?;
        let page_b = published(&harness, &RootName::PRIMARY, "b.md")?;
        let save_a = "---\ntitle: A\n---\n\n# A\n\nnew a.\n";
        let save_b = "---\ntitle: B\n---\n\n# B\n\nnew b.\n";

        let outcomes = race_saves(
            &pipeline,
            vec![save_of(&page_a, save_a), save_of(&page_b, save_b)],
        )?;

        for outcome in &outcomes {
            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
        }
        assert_eq!(fs::read(root.join("a.md"))?, save_a.as_bytes());
        assert_eq!(fs::read(root.join("b.md"))?, save_b.as_bytes());
        harness.close()
    })
}

// Two saves racing one page on the same stale base hash: the compare-and-swap's disk recheck catches the loser, and
// the bytes on disk are exactly one writer's, never mixed.
#[test]
fn two_threads_racing_the_same_page_with_the_same_stale_base_hash_leave_exactly_one_winner()
-> TestResult {
    with_temp_tree(seed_two, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let pipeline = Arc::new(harness.write_pipeline(None, None, None));
        let page = published(&harness, &RootName::PRIMARY, "a.md")?;
        let save_1 = "---\ntitle: A\n---\n\n# A\n\nwriter one.\n";
        let save_2 = "---\ntitle: A\n---\n\n# A\n\nwriter two.\n";

        let outcomes = race_saves(
            &pipeline,
            vec![save_of(&page, save_1), save_of(&page, save_2)],
        )?;

        let written = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, WriteOutcome::Written { .. }))
            .count();
        let conflicted = outcomes
            .iter()
            .filter(|outcome| {
                matches!(outcome, WriteOutcome::Conflict(conflict) if conflict.reason == "content_changed")
            })
            .count();
        assert_eq!((written, conflicted), (1, 1), "{outcomes:?}");
        let on_disk = fs::read(root.join("a.md"))?;
        assert!(
            on_disk == save_1.as_bytes() || on_disk == save_2.as_bytes(),
            "{on_disk:?}"
        );
        harness.close()
    })
}

// A watcher rebuild scanning while a create is mid-flight. The watcher takes only the index builder's lock, so it can
// publish a snapshot whose scan predates the new file. What makes that safe: the watcher's snapshot is stale but
// consistent (the page is absent, never an empty or partial ghost, because the exclusive create has no empty window),
// and the create's own rebuild is ordered after it by the builder lock and rescans disk, so the final snapshot holds
// the page exactly once and the journal is clean. Only channels order the threads; nothing sleeps.
#[test]
fn a_watcher_rebuild_racing_a_create_publishes_a_stale_but_consistent_view_the_creates_rebuild_converges()
-> TestResult {
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "seed.md",
                "---\ntitle: Seed\n---\n\n# Seed\n\nseed body.\n",
            )?)
        },
        |root| {
            let recorded: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
            let armed = Arc::new(AtomicBool::new(false));
            let (park, stale_scan_done, release_rebuild) = Park::new();
            let (landed, file_landed) = mpsc::channel();
            let gate = armed.clone();
            // The builder and the pipeline share this store.
            let latched = HookedStore {
                // Fires once, armed only after setup: it holds the watcher rebuild inside the builder lock with a
                // scan result that predates the create's file.
                after_scan: Box::new(move || {
                    if gate.swap(false, Ordering::SeqCst) {
                        park.hold()?;
                    }
                    Ok(())
                }),
                // The file is on disk while the watcher rebuild still holds the builder lock.
                after_create: Box::new(move || landed.send(()).map_err(store_failure)),
                ..HookedStore::over(Arc::new(LocalContentStore::new(root.to_owned())?))
            };
            let harness = IndexHarness::with_options(
                root,
                IndexHarnessOptions {
                    content_store: Some(Arc::new(latched)),
                    listeners: vec![Arc::new(PathRecorder(recorded.clone()))],
                    ..IndexHarnessOptions::default()
                },
            )?;
            // The unarmed setup rebuild indexes the seed page; the assertions below see only what follows it.
            harness.builder.rebuild()?;
            let pipeline = Arc::new(harness.write_pipeline(None, None, None));
            recorded.lock().unwrap().clear();

            armed.store(true, Ordering::SeqCst);
            let builder = harness.builder.clone();
            let watcher = spawn_bounded(move || builder.rebuild());
            stale_scan_done.recv_timeout(THREAD_BOUND)?;

            // The create lands the file, then its own rebuild waits for the builder lock the watcher holds.
            let page_id = PageId::require("01900000-0000-7000-8000-0000000000f4")?;
            let bytes = format!("---\nid: {page_id}\ntitle: Race\n---\n\n# Race\n\nraced body.\n");
            let intent = create_of(page_id, "race.md", &bytes)?;
            let creating = pipeline.clone();
            let creator =
                spawn_bounded(move || creating.create(&support::create_grant_for_tests(), &intent));
            file_landed.recv_timeout(THREAD_BOUND)?;
            // The watcher publishes its stale snapshot and exits; the create's rebuild then rescans.
            release_rebuild.send(())?;

            watcher.recv_timeout(THREAD_BOUND)??;
            let outcome = creator.recv_timeout(THREAD_BOUND)??;
            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );

            let snapshots = recorded.lock().unwrap().clone();
            let race = "race.md".to_owned();
            // The watcher's snapshot is stale but consistent: the page is absent entirely.
            let first = snapshots.first().ok_or("nothing was published")?;
            assert!(!first.contains(&race), "{snapshots:?}");
            // The last snapshot, from the create's rescan, holds the page exactly once.
            let last = snapshots.last().ok_or("nothing was published")?;
            assert_eq!(
                last.iter().filter(|path| **path == race).count(),
                1,
                "{snapshots:?}"
            );

            // The current snapshot resolves the page by path and by id, the journal is clean and the bytes verbatim.
            let race_path = TreePath::require("race.md")?;
            assert_eq!(
                published(&harness, &RootName::PRIMARY, "race.md")?.id,
                page_id
            );
            let current = harness.builder.current();
            let by_id = current
                .page_at(&RootedPageId {
                    root: RootName::PRIMARY,
                    id: page_id,
                })
                .ok_or("the created page is not published by id")?;
            assert_eq!(by_id.path, race_path);
            assert!(harness.dirty_pages.all()?.is_empty());
            assert_eq!(fs::read(root.join("race.md"))?, bytes.as_bytes());
            harness.close()
        },
    )
}

#[test]
fn materialized_create_rebuild_repairs_an_incoming_broken_link_and_fires_its_coordination_scan()
-> TestResult {
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "source.md",
                "---\nid: 01900000-0000-7000-8000-000000000101\ntitle: Source\n---\n\n# Source\n\n[incoming](incoming.md)\n",
            )?)
        },
        |root| {
            let (store, scan_after_create) = materialized_coordination_store(root)?;
            let (harness, recording) = recording_harness(
                root,
                None,
                IndexHarnessOptions {
                    content_store: Some(Arc::new(store)),
                    ..IndexHarnessOptions::default()
                },
            )?;
            harness.observe(&RootName::PRIMARY)?;
            harness.builder.rebuild()?;
            assert_eq!(
                LinkChecker.check(&harness.builder.current())?.broken.len(),
                1
            );
            let page_id = PageId::require("01900000-0000-7000-8000-000000000102")?;
            let bytes = format!("---\nid: {page_id}\ntitle: Incoming\n---\n\n# Incoming\n");

            let outcome = harness.write_pipeline(None, None, None).create(
                &support::create_grant_for_tests(),
                &create_of(page_id, "incoming.md", &bytes)?,
            )?;

            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
            scan_after_create.recv_timeout(THREAD_BOUND)?;
            assert!(
                LinkChecker
                    .check(&harness.builder.current())?
                    .broken
                    .is_empty()
            );
            assert_eq!(recording.confirmation_calls(), 1);
            assert_eq!(recording.bind_calls(), 2);
            harness.close()
        },
    )
}

#[test]
fn materialized_create_confirms_bindings_after_an_external_content_change() -> TestResult {
    let external = "---\nid: 01900000-0000-7000-8000-000000000103\ntitle: Existing\n---\n\n# Existing\nexternal\n";
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "existing.md",
                "---\nid: 01900000-0000-7000-8000-000000000103\ntitle: Existing\n---\n\n# Existing\nold\n",
            )?)
        },
        |root| {
            let (store, scan_after_create) = materialized_coordination_store(root)?;
            let (harness, recording) = recording_harness(
                root,
                None,
                IndexHarnessOptions {
                    content_store: Some(Arc::new(store)),
                    ..IndexHarnessOptions::default()
                },
            )?;
            harness.observe(&RootName::PRIMARY)?;
            harness.builder.rebuild()?;
            write_page(root, "existing.md", external)?;
            let page_id = PageId::require("01900000-0000-7000-8000-000000000104")?;

            let outcome = harness.write_pipeline(None, None, None).create(
                &support::create_grant_for_tests(),
                &create_of(page_id, "incoming.md", &materialized_bytes(page_id))?,
            )?;

            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
            scan_after_create.recv_timeout(THREAD_BOUND)?;
            assert_eq!(
                published(&harness, &RootName::PRIMARY, "existing.md")?.markdown,
                external
            );
            assert_eq!(recording.confirmation_calls(), 1);
            // The seed bind and the create's own bind; the rebuild used the real confirmation.
            assert_eq!(recording.bind_calls(), 2);
            harness.close()
        },
    )
}

#[test]
fn materialized_create_falls_back_to_ordered_binds_after_an_external_id_change() -> TestResult {
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "existing.md",
                "---\nid: 01900000-0000-7000-8000-000000000105\ntitle: Existing\n---\n\n# Existing\nold\n",
            )?)
        },
        |root| {
            let (store, scan_after_create) = materialized_coordination_store(root)?;
            let (harness, recording) = recording_harness(
                root,
                None,
                IndexHarnessOptions {
                    content_store: Some(Arc::new(store)),
                    ..IndexHarnessOptions::default()
                },
            )?;
            harness.observe(&RootName::PRIMARY)?;
            harness.builder.rebuild()?;
            write_page(
                root,
                "existing.md",
                "---\nid: 01900000-0000-7000-8000-000000000106\ntitle: Existing\n---\n\n# Existing\nnew id\n",
            )?;
            let page_id = PageId::require("01900000-0000-7000-8000-000000000107")?;

            let outcome = harness.write_pipeline(None, None, None).create(
                &support::create_grant_for_tests(),
                &create_of(page_id, "incoming.md", &materialized_bytes(page_id))?,
            )?;

            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
            scan_after_create.recv_timeout(THREAD_BOUND)?;
            assert_eq!(
                published(&harness, &RootName::PRIMARY, "existing.md")?.id,
                PageId::require("01900000-0000-7000-8000-000000000106")?
            );
            assert_eq!(recording.confirmation_calls(), 1);
            // The seed bind, the create's bind, and two ordered fallback binds after the confirmation declined.
            assert_eq!(recording.bind_calls(), 4);
            harness.close()
        },
    )
}

// Every step of a save addresses the page by the root and path the intent carries, never by the bare page id: under
// per-root identity the same frontmatter id may live in several roots at once. A watcher rebuild takes the index
// builder's lock, not the pipeline's, so it can land anywhere in a save and publish a snapshot where a second root now
// holds the id. The store runs that rebuild right after its real compare-and-swap, so the interleaving is
// deterministic; the pipeline, builder, identity contest and reindex are all real.
#[test]
fn a_second_root_starting_to_hold_the_id_mid_save_must_not_send_the_reindex_at_the_other_roots_file()
-> TestResult {
    let main = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    // The id lives in extra alone, so extra owns it, and the save below is gated and written there.
    write_page(extra.path(), ROLLBACK_PATH, &rollback_body("original."))?;
    let (registry, sources) = two_roots(main.path(), extra.path())?;
    let main_store = sources[0].store.clone();
    let extra_store = sources[1].store.clone();
    let extra_root = RootName::require("extra")?;
    let page_id = PageId::require(ROLLBACK_ID)?;
    let path = TreePath::require(ROLLBACK_PATH)?;
    let search = Arc::new(TogglingSearchProvider::default());
    let authority: Arc<OnceLock<Arc<dyn IdMapRepository>>> = Arc::default();
    let retired = authority.clone();
    let is_retired = authority.clone();
    let unset = || StoreError::new("the search authority was read before the harness opened");
    let search_indexer = Arc::new(SearchIndexer::new(
        search.clone(),
        SectionSplitter,
        move || retired.get().ok_or_else(unset)?.retired_unbound_ids(),
        move |id| is_retired.get().ok_or_else(unset)?.is_retired_unbound(id),
        allow_all_policies(registry.roots().iter().map(|root| root.name.clone())),
    ));
    let harness = IndexHarness::with_options(
        main.path(),
        IndexHarnessOptions {
            root_registry: Some(registry),
            sources: Some(sources),
            // The full rebuild's search listener syncs only the harness's own engine, so whatever the recording
            // engine holds was put there by the targeted reindex, which is what is on trial.
            search_indexer: Some(search_indexer),
            ..IndexHarnessOptions::default()
        },
    )?;
    authority
        .set(harness.id_map.clone())
        .map_err(|_| "the search authority was already set")?;
    harness.builder.rebuild()?;
    let extra_page = RootedPageId {
        root: extra_root.clone(),
        id: page_id,
    };
    let before = harness
        .builder
        .current()
        .page_at(&extra_page)
        .cloned()
        .ok_or("extra's page is not published")?;
    assert_eq!(before.root, extra_root);

    // The compare-and-swap is real and writes to extra. The instant it returns, a rebuild publishes a colliding page in
    // main carrying the same id, a legal cross-root duplicate, so main and extra each hold their own page under the id.
    // This is the window the reindex runs in.
    let builder = harness.builder.clone();
    let colliding_tree = main.path().to_owned();
    let interleaving: Arc<dyn ContentStore> = Arc::new(HookedStore {
        after_cas: Box::new(move || {
            write_page(
                &colliding_tree,
                ROLLBACK_PATH,
                &rollback_body("a colliding page in main."),
            )
            .map_err(RootStoreError::Io)?;
            builder.rebuild().map_err(store_failure)?;
            Ok(())
        }),
        ..HookedStore::over(extra_store)
    });
    let interleaved_root = extra_root.clone();
    let pipeline = WritePipeline::new(WritePipelinePorts {
        stores: Box::new(move |name| {
            Some(if *name == interleaved_root {
                interleaving.clone()
            } else {
                main_store.clone()
            })
        }),
        index_builder: harness.builder.clone(),
        citations: CitationFactory,
        frontmatter_parser: Arc::new(FrontmatterReader),
        dirty_pages: harness.dirty_pages.clone(),
        id_map: harness.id_map.clone(),
        alias_registry: harness.registry.clone(),
        availability: harness.availability.clone(),
        history_hook: Arc::new(NoHistory),
        policies: harness.policies.clone(),
        monitor: Arc::default(),
    });

    let outcome = pipeline.write(
        &edit_grant(),
        &WriteIntent {
            page_id,
            root: extra_root.clone(),
            path,
            base_hash: before.content_hash.clone(),
            bytes: rollback_body("revised.").into_bytes(),
            author: None,
            committer: None,
        },
    )?;

    assert!(
        matches!(outcome, WriteOutcome::Written { .. }),
        "{outcome:?}"
    );
    let current = harness.builder.current();
    // Per-root identity: main's colliding page and extra's page now both hold the id, each its own page.
    assert!(
        current
            .page_at(&RootedPageId {
                root: RootName::PRIMARY,
                id: page_id,
            })
            .is_some()
    );
    let written = current
        .page_at(&extra_page)
        .ok_or("extra's page left the snapshot")?;
    // Extra keeps its own id; the colliding page re-awards nothing.
    assert_eq!(written.id, page_id);
    assert!(fs::read_to_string(extra.path().join(ROLLBACK_PATH))?.contains("revised."));
    // The reindex follows the bytes to extra. Addressed by the now ambiguous bare id, it could re-read, re-render and
    // search-sync main's colliding file instead, leaving the page this save wrote out of the upsert while the pipeline
    // answers a clean Written.
    assert_eq!(
        *search.indexed.lock().unwrap(),
        HashSet::from([RootedPageId {
            root: extra_root,
            id: written.id,
        }])
    );
    // Main's same-id page is unchanged: the targeted reindex never touched it.
    assert!(
        fs::read_to_string(main.path().join(ROLLBACK_PATH))?.contains("a colliding page in main.")
    );
    harness.close()
}

// The same ambiguity one step earlier. The gate resolved the id to extra's page and minted the intent, but main holds
// that id under its own root too, and main's file carries the very slug this edit introduces. A guard that compared
// against main's page would see no change and let the rename through.
#[test]
fn a_second_root_starting_to_hold_the_id_mid_save_must_not_let_a_rename_slip_past_the_edit_classification_guard()
-> TestResult {
    let main = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    write_page(
        extra.path(),
        ROLLBACK_PATH,
        &rollback_slugged("extra-rollback", "original."),
    )?;
    write_page(
        main.path(),
        ROLLBACK_PATH,
        &rollback_slugged("renamed", "a colliding page in main."),
    )?;
    let (registry, sources) = two_roots(main.path(), extra.path())?;
    let extra_root = RootName::require("extra")?;
    let page_id = PageId::require(ROLLBACK_ID)?;
    let harness = IndexHarness::with_options(
        main.path(),
        IndexHarnessOptions {
            root_registry: Some(registry),
            sources: Some(sources),
            ..IndexHarnessOptions::default()
        },
    )?;
    harness.builder.rebuild()?;
    let current = harness.builder.current();
    // Per-root identity: both pages hold the id, so an id-addressed guard could read main's frontmatter.
    for root in [RootName::PRIMARY, extra_root.clone()] {
        assert!(
            current
                .page_at(&RootedPageId { root, id: page_id })
                .is_some()
        );
    }
    let target = published(&harness, &extra_root, ROLLBACK_PATH)?;

    // The rename takes extra's page from `slug: extra-rollback` to `slug: renamed`, which main's page already carries.
    let outcome = harness.write_pipeline(None, None, None).write(
        &edit_grant(),
        &WriteIntent {
            root: extra_root,
            ..save_of(&target, &rollback_slugged("renamed", "original."))
        },
    )?;

    // The guard classifies against the page the bytes are going to, not whatever page holds the id.
    assert!(
        matches!(&outcome, WriteOutcome::UnsupportedEdit { field } if field == "slug"),
        "{outcome:?}"
    );
    // A rejected rename writes nothing.
    assert!(fs::read_to_string(extra.path().join(ROLLBACK_PATH))?.contains("slug: extra-rollback"));
    harness.close()
}

// A watcher rebuild racing a save cannot deadlock: the save's reindex only waits for the builder lock the watcher holds,
// because the lock order is one way, from the pipeline to the builder and never back, and the reindex never calls back
// into the pipeline. Search ends up holding the saved bytes; the released watcher's publication and the save's reindex
// both sync them, so the test does not tell which one did.
#[test]
fn a_watcher_rebuild_racing_a_save_cannot_deadlock_and_the_save_re_syncs_search() -> TestResult {
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "doc.md",
                "---\ntitle: Doc\n---\n\n# Doc\n\nstaleterm only here.\n",
            )?)
        },
        |root| {
            let (park, second_scan_entered, release_second_scan) = Park::new();
            let (cas_done, cas_returned) = mpsc::channel();
            let scans = AtomicUsize::new(0);
            let gating = HookedStore {
                before_scan: Box::new(move || {
                    if scans.fetch_add(1, Ordering::SeqCst) == 1 {
                        park.hold()?;
                    }
                    Ok(())
                }),
                after_cas: Box::new(move || cas_done.send(()).map_err(store_failure)),
                ..HookedStore::over(Arc::new(LocalContentStore::new(root.to_owned())?))
            };
            // The harness's real FTS5 engine is synced by its publication listener and by the builder's targeted
            // reindex.
            let harness = IndexHarness::with_options(
                root,
                IndexHarnessOptions {
                    content_store: Some(Arc::new(gating)),
                    ..IndexHarnessOptions::default()
                },
            )?;
            // The initial publication and search sync.
            harness.builder.rebuild()?;
            let page = published(&harness, &RootName::PRIMARY, "doc.md")?;
            let pipeline = Arc::new(harness.write_pipeline(None, None, None));
            let save = save_of(
                &page,
                "---\ntitle: Doc\n---\n\n# Doc\n\nfreshterm only now.\n",
            );

            // Park the watcher rebuild inside its scan, which it runs holding the builder lock.
            let builder = harness.builder.clone();
            let watcher = spawn_bounded(move || builder.rebuild());
            second_scan_entered.recv_timeout(THREAD_BOUND)?;

            let saving = pipeline.clone();
            let saver = spawn_bounded(move || saving.write(&edit_grant(), &save));
            // Rust threads expose no blocked state. The save's compare-and-swap returns first; after it only the
            // history hook, which records nothing here, and the reindex remain, and the reindex waits for the builder
            // lock the parked watcher holds. So the save cannot finish while the watcher is parked.
            cas_returned.recv_timeout(THREAD_BOUND)?;
            let while_watcher_is_parked = saver.recv_timeout(Duration::from_millis(250));
            assert_eq!(
                while_watcher_is_parked.err(),
                Some(RecvTimeoutError::Timeout)
            );

            release_second_scan.send(())?;
            // Both finish: no deadlock.
            watcher.recv_timeout(THREAD_BOUND)??;
            let outcome = saver.recv_timeout(THREAD_BOUND)??;
            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
            // Search holds the saved bytes, synced by the released watcher's publication or the save's reindex.
            let fresh =
                harness
                    .search_provider
                    .search(&SearchQuery::new("freshterm".to_owned(), 20, 0))?;
            assert_eq!(fresh.total, 1);
            harness.close()
        },
    )
}

// The save path end to end over a file-backed app database: the real local store and renderer, the dirty-page journal
// on its migrated table, and the compare-and-swap.
#[test]
fn a_matching_hash_save_writes_bytes_verbatim_and_reports_written() -> TestResult {
    with_temp_tree(seed_doc, |root| {
        let harness = IndexHarness::new(root)?;
        harness.builder.rebuild()?;
        let page = target_of(&harness)?;
        let save = "---\ntitle: Doc\n---\n\n# Doc\n\nnatively saved.\n";
        let expected_hash = CitationFactory.content_hash(save.as_bytes());

        let outcome = harness
            .write_pipeline(None, None, None)
            .write(&edit_grant(), &save_of(&page, save))?;

        assert!(
            matches!(&outcome, WriteOutcome::Written { new_hash, .. } if *new_hash == expected_hash),
            "{outcome:?}"
        );
        assert_eq!(fs::read(root.join("doc.md"))?, save.as_bytes());
        // The targeted reindex ran: the snapshot reflects the new bytes.
        let current = harness.builder.current();
        let reindexed = current
            .page_at(&page.rooted())
            .ok_or("the saved page left the snapshot")?;
        assert_eq!(reindexed.markdown, save);
        // The write-ahead mark was cleared on success.
        assert!(harness.dirty_pages.all()?.is_empty());
        // The compare-and-swap resolved the indexed path.
        assert_eq!(page.path, TreePath::require("doc.md")?);
        harness.close()
    })
}
