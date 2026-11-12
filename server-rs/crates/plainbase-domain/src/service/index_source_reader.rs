//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IndexSourceReader.kt`.

use std::error::Error;
use std::sync::Arc;

use indexmap::IndexSet;

use crate::content::{ContentFile, ContentRead, ContentStore, ScanIssue, TreePath};
use crate::history::{HistoryCommandException, HistoryError, HistoryProvider};
use crate::kt;
use crate::model::{IdentityIssue, PathCollision};
use crate::page::FrontmatterParser;
use crate::root::{Root, RootAvailability, RootName, RootedPath, UnavailableCause};
use crate::service::{
    AbsenceClassifier, CanonicalUrlBuilder, Draft, PageInput, RootLossClassifier, RootStoreError,
    RootUnavailable, SourceScan,
};

/// Keep the existing logger category for operator filtering and diagnostic grouping: the reader logs as the index
/// builder it was extracted from.
const LOG_TARGET: &str = "plainbase_domain::service::index_builder";

/// Reads one source into an eager [`SourceScan`]; the coordinator owns proof, identity, persistence, and publication.
///
/// A concrete type, never a trait object: the absence pass gets its evidence only by calling this reader after it
/// captures its freshness stamps, and a trait object would let a test double replay scans read before the capture.
pub struct IndexSourceReader {
    frontmatter_parser: Arc<dyn FrontmatterParser>,
    absence: Arc<AbsenceClassifier>,
    availability: Arc<RootAvailability>,
    root_loss: Arc<RootLossClassifier>,
}

/// The scan body's failures, split the way the catch at IndexSourceReader.kt:51-63 tells them apart.
enum ScanFailure {
    /// `RootUnavailable`: the store classified itself on the way out, or a page read answered `RootDown`.
    Unavailable(RootUnavailable),
    /// An `IOException`, from the store or from the history adapter: a root-loss candidate.
    Io(std::io::Error),
    /// A history command failure: a root-loss candidate.
    Command(HistoryCommandException),
    /// Everything else, which Kotlin rethrows (:62).
    Rest(RootStoreError),
}

impl From<RootStoreError> for ScanFailure {
    fn from(failure: RootStoreError) -> Self {
        match failure {
            RootStoreError::Unavailable(unavailable) => Self::Unavailable(unavailable),
            RootStoreError::Io(cause) => Self::Io(cause),
            rest @ RootStoreError::Other(_) => Self::Rest(rest),
        }
    }
}

impl From<HistoryError> for ScanFailure {
    fn from(failure: HistoryError) -> Self {
        match failure {
            HistoryError::Command(cause) => Self::Command(cause),
            HistoryError::Io(cause) => Self::Io(cause),
            // The history failure is kept whole as the source, so its text and chain are unchanged.
            rest @ HistoryError::Other(_) => Self::Rest(RootStoreError::Other(Box::new(rest))),
        }
    }
}

impl IndexSourceReader {
    pub fn new(
        frontmatter_parser: Arc<dyn FrontmatterParser>,
        absence: Arc<AbsenceClassifier>,
        availability: Arc<RootAvailability>,
        root_loss: Arc<RootLossClassifier>,
    ) -> Self {
        IndexSourceReader {
            frontmatter_parser,
            absence,
            availability,
            root_loss,
        }
    }

    /// Reads `root` with entry and exit probes. A `Some` incomplete [`SourceScan`] still participates; `None` means the
    /// source was skipped and carried. Scan/history I/O failures are re-probed to distinguish root loss from a live
    /// scan failure; parser, URL, and other unexpected failures propagate.
    ///
    /// A failure that propagates is returned as a `RootStoreError`: the store's own, or a history failure as `Other`
    /// with the history error as its source. A parser or URL bug is a panic, which propagates as Kotlin's rethrow does.
    pub fn read(
        &self,
        root: &Root,
        store: &dyn ContentStore,
        history: &dyn HistoryProvider,
    ) -> Result<Option<SourceScan>, RootStoreError> {
        let root_name = &root.name;
        if !self.availability.current().is_available(root_name) {
            tracing::warn!(
                target: LOG_TARGET,
                "root '{root_name}' is unavailable; skipping its scan and carrying its last-good section forward"
            );
            return Ok(None);
        }
        // A failing probe is outside the scan's catch in Kotlin (:40), so it fails this pass; so are the exit probe
        // (:46) and the one in `classify_scan_failure` (:72).
        if self.root_loss.mark_if_gone(root_name, store)? {
            return Ok(skip_and_carry(
                root_name,
                "its backing tree is not traversable",
                None,
            ));
        }
        // hazard 11: Kotlin's `runCatching` (:43) catches everything `scan` throws. Here the body returns the split
        // below, and a panic is not caught: Kotlin's `else` arm rethrows every unexpected failure (:62), so nothing a
        // panic stands for was ever contained here. No Kotlin check sits in the body, so none becomes an `Err`.
        match self.scan(root, store, history) {
            Ok(scan) => {
                if self.root_loss.mark_if_gone(root_name, store)? {
                    Ok(skip_and_carry(
                        root_name,
                        "it vanished while being scanned, so the tree it handed back is not a corpus",
                        None,
                    ))
                } else {
                    Ok(Some(scan))
                }
            }
            Err(ScanFailure::Unavailable(failure)) => {
                self.availability
                    .mark_unavailable(&failure.root, failure.reason);
                tracing::warn!(
                    target: LOG_TARGET,
                    "root '{root_name}' vanished mid-scan; skipping it and carrying its last-good section forward"
                );
                Ok(None)
            }
            Err(ScanFailure::Io(failure)) => self.classify_scan_failure(root, store, &failure),
            Err(ScanFailure::Command(failure)) => self.classify_scan_failure(root, store, &failure),
            // hazard 11: Kotlin rethrows (:62). IndexBuilder.kt:186 does not catch it, so the pass fails before
            // anything is recorded or published; RebuildScheduler.kt:84-89 logs a watcher rebuild's failure,
            // WritePipeline.kt:234-269 (create) and GuardedMutatingFacade.kt:561-567 (asset) contain a write's as
            // WrittenButUnindexed, and the admin rescan (GuardedMutatingFacade.kt:621) lets it out to the edge.
            Err(ScanFailure::Rest(failure)) => Err(failure),
        }
    }

    /// A failed re-probe marks, skips, and carries; a live root keeps the failure visible for the next pass.
    fn classify_scan_failure(
        &self,
        root: &Root,
        store: &dyn ContentStore,
        failure: &(dyn Error + 'static),
    ) -> Result<Option<SourceScan>, RootStoreError> {
        if self.root_loss.mark_if_gone(&root.name, store)? {
            return Ok(skip_and_carry(
                &root.name,
                &format!("it vanished while being scanned ({failure})"),
                Some(failure),
            ));
        }
        Ok(skip_on_live_failure(root, failure))
    }

    /// Materializes files, frontmatter, URLs, and one batched history read without recording or binding anything.
    fn scan(
        &self,
        root: &Root,
        store: &dyn ContentStore,
        history: &dyn HistoryProvider,
    ) -> Result<SourceScan, ScanFailure> {
        let root_name = &root.name;
        let scan = store.scan()?;

        let mut page_reads_complete = true;
        // hazard 3: insertion-ordered, as the Kotlin `mutableSetOf()` (a LinkedHashSet).
        let mut unread = IndexSet::new();
        let mut pages: Vec<(String, &ContentFile)> = scan
            .files
            .iter()
            .filter(|file| file.path.name().ends_with(".md"))
            .map(|file| (file.path.value(), file))
            .collect();
        // hazard 2: Kotlin `sortedBy { it.path.value }` is a stable sort by `String.compareTo`, UTF-16 code units.
        pages.sort_by(|(a, _), (b, _)| kt::cmp_utf16(a, b));
        let mut drafts = Vec::with_capacity(pages.len());
        for (value, file) in pages {
            // An uncertain read is buffered as unread and stays in limbo; a confirmed absence only withholds read
            // evidence for the matching object proof.
            let target = RootedPath {
                root: root_name.clone(),
                path: file.path.clone(),
            };
            let bytes = match self.absence.read(store, &target)? {
                ContentRead::Bytes(bytes) => bytes,
                // hazard 11: Kotlin throws RootUnavailable (:115) into its own scan catch, whose arm (:53-59) marks the
                // root and skips it.
                ContentRead::RootDown => {
                    return Err(ScanFailure::Unavailable(RootUnavailable {
                        root: root_name.clone(),
                        reason: UnavailableCause::Vanished,
                    }));
                }
                ContentRead::AbsenceUnknown => {
                    page_reads_complete = false;
                    unread.insert(file.path.clone());
                    tracing::warn!(
                        target: LOG_TARGET,
                        "page {value} in '{root_name}' vanished between the walk and the read; it is NOT witnessed \
                         this pass and its durable row goes to LIMBO - nothing is deleted for it"
                    );
                    continue;
                }
                ContentRead::ConfirmedAbsent => {
                    page_reads_complete = false;
                    tracing::warn!(
                        target: LOG_TARGET,
                        "page {value} in '{root_name}' vanished between the walk and the read; it was never indexed"
                    );
                    continue;
                }
            };
            let frontmatter = self.frontmatter_parser.parse(&bytes);
            drafts.push(Draft {
                file: file.clone(),
                bytes,
                frontmatter,
            });
        }
        // hazard 3: insertion-ordered, as the Kotlin `toSet()` (a LinkedHashSet).
        let assets: IndexSet<TreePath> = scan
            .files
            .iter()
            .filter(|file| !file.path.name().ends_with(".md"))
            .map(|file| file.path.clone())
            .collect();
        // Keep rawName verbatim: TreePath would normalize Unicode and erase the collision diagnostic's loser name.
        let inputs: Vec<PageInput> = drafts
            .iter()
            .map(|draft| PageInput {
                path: draft.file.path.clone(),
                raw_name: draft.file.raw_name.clone(),
                slug_override: draft.frontmatter.scalar("slug").map(str::to_owned),
            })
            .collect();
        let urls = CanonicalUrlBuilder::build(root_name, &inputs, &scan.folders);
        // Read commits once per source. Buffered issues are returned only after this last source-I/O operation
        // succeeds; the coordinator records them after all materializations finish.
        let paths: Vec<TreePath> = drafts.iter().map(|draft| draft.file.path.clone()).collect();
        let commits = history.last_commits(&paths)?;
        let issues = scan
            .issues
            .iter()
            .map(|issue| to_identity_issue(issue, root_name))
            .chain(
                urls.issues
                    .iter()
                    .cloned()
                    .map(IdentityIssue::PathSlugCollision),
            )
            .collect();
        Ok(SourceScan {
            root: root_name.clone(),
            drafts,
            folders: scan.folders,
            assets,
            urls,
            commits,
            issues,
            complete: scan.complete,
            page_reads_complete,
            unread,
        })
    }
}

/// Skips a live root's failed scan without marking it unavailable, so the next pass can retry it.
fn skip_on_live_failure(root: &Root, failure: &(dyn Error + 'static)) -> Option<SourceScan> {
    let at = root
        .local_path()
        .map(|path| format!(" at {}", path.display()))
        .unwrap_or_default();
    tracing::warn!(
        target: LOG_TARGET,
        error = %source_chain(failure),
        "root '{}'{at} is still there but its scan FAILED ({failure}); skipping it and carrying its last-good section \
         forward - the failed scan grants no new deletion authority; current durable retired-unbound search identities \
         may still be reconciled, the other roots still index, and the next pass retries it",
        root.name
    );
    None
}

/// Skips a root already classified as unavailable; its last-good section is carried.
/// `failure`, when a failed call led here, is logged as its whole source chain.
fn skip_and_carry(
    root: &RootName,
    detail: &str,
    failure: Option<&(dyn Error + 'static)>,
) -> Option<SourceScan> {
    let chain = failure.map(source_chain);
    tracing::warn!(
        target: LOG_TARGET,
        error = chain.as_deref(),
        "root '{root}' is no longer available ({detail}); skipping its scan and carrying its last-good section forward \
         - the loss grants no new deletion authority; previously committed retired-and-unbound search identities may \
         still be reconciled, and it will serve 503 until it is restored and the server restarted"
    );
    None
}

/// `failure` and each `source()` below it, joined by `": "`: the whole chain a containment log owes.
fn source_chain(failure: &(dyn Error + 'static)) -> String {
    std::iter::successors(Some(failure), |&cause| cause.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

// Preserve the raw loser name; TreePath normalization would change the collision diagnostic.
fn to_identity_issue(issue: &ScanIssue, root: &RootName) -> IdentityIssue {
    match issue {
        ScanIssue::PathCollision {
            path,
            loser_raw_name,
            ..
        } => IdentityIssue::PathCollision(PathCollision {
            root: root.clone(),
            kept_path: path.clone(),
            loser_raw_name: loser_raw_name.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use indexmap::IndexMap;

    use super::*;
    use crate::content::{
        CasResult, ContentEntry, ContentPathPolicy, ContentStat, CreateResult, ScanResult,
        StoreRead, WatchCallbacks, WatchHandle,
    };
    use crate::history::{Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange};
    use crate::model::PathSlugCollision;
    use crate::page::{Frontmatter, FrontmatterValue, PageId, Scalar};
    use crate::principal::EditGrant;
    use crate::repository::{IdMapRepository, Supersession};
    use crate::root::{HistoryMode, RootBackend};
    use crate::service::absence_classifier::tests::{FakeContentStore, FakeRead, MemIdMap};

    /// A frontmatter port that echoes the page's bytes as an `echo` scalar, so a test sees which bytes were parsed.
    struct EchoFrontmatter;

    impl FrontmatterParser for EchoFrontmatter {
        fn parse(&self, source: &[u8]) -> Frontmatter {
            let mut frontmatter = Frontmatter::empty();
            frontmatter.values.insert(
                "echo".to_owned(),
                FrontmatterValue::Scalar(Scalar {
                    value: kt::decode_to_string(source),
                }),
            );
            frontmatter
        }
    }

    /// [`FakeContentStore`] with a scripted probe sequence, a scripted scan failure, and extra scan entries: paths
    /// listed without bytes, scan issues, and the walk's completeness.
    struct ScriptedStore {
        inner: FakeContentStore,
        /// Each `available()` takes the next answer; once empty it asks the inner store.
        probes: Mutex<VecDeque<Result<bool, RootStoreError>>>,
        probe_calls: AtomicUsize,
        scan_failure: Mutex<Option<RootStoreError>>,
        listed: Vec<TreePath>,
        issues: Vec<ScanIssue>,
        complete: bool,
    }

    impl ScriptedStore {
        fn over(inner: FakeContentStore) -> ScriptedStore {
            ScriptedStore {
                inner,
                probes: Mutex::new(VecDeque::new()),
                probe_calls: AtomicUsize::new(0),
                scan_failure: Mutex::new(None),
                listed: Vec::new(),
                issues: Vec::new(),
                complete: true,
            }
        }

        fn probes(self, answers: Vec<Result<bool, RootStoreError>>) -> ScriptedStore {
            *self.probes.lock().unwrap() = answers.into();
            self
        }

        fn failing_scan(self, failure: RootStoreError) -> ScriptedStore {
            *self.scan_failure.lock().unwrap() = Some(failure);
            self
        }

        fn calls(&self) -> usize {
            self.probe_calls.load(Ordering::SeqCst)
        }
    }

    impl ContentStore for ScriptedStore {
        fn available(&self) -> Result<bool, RootStoreError> {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            match self.probes.lock().unwrap().pop_front() {
                Some(answer) => answer,
                None => self.inner.available(),
            }
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            if let Some(failure) = self.scan_failure.lock().unwrap().take() {
                return Err(failure);
            }
            let mut scan = self.inner.scan()?;
            scan.files
                .extend(self.listed.iter().map(|path| ContentFile {
                    path: path.clone(),
                    raw_name: path.name().to_owned(),
                }));
            scan.issues = self.issues.clone();
            scan.complete = self.complete;
            Ok(scan)
        }

        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            self.inner.read(path)
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.inner.read_classified(path)
        }

        fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
            self.inner.list(dir)
        }

        fn stat(&self, path: &TreePath) -> Option<ContentStat> {
            self.inner.stat(path)
        }

        fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
            self.inner.write(path, bytes)
        }

        fn compare_and_swap_write(
            &self,
            path: &TreePath,
            base_hash: &str,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            self.inner
                .compare_and_swap_write(path, base_hash, bytes, hasher)
        }

        fn create_exclusive(
            &self,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.inner.create_exclusive(path, bytes, hasher)
        }

        fn write_asset_exclusive(
            &self,
            grant: &EditGrant,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            self.inner.write_asset_exclusive(grant, path, bytes, hasher)
        }

        fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            self.inner.watch(callbacks)
        }
    }

    /// A history port whose `last_commits` answers one scripted commit per asked path, or a scripted failure once;
    /// it records every batch it was asked for. Nothing else is called.
    #[derive(Default)]
    struct FakeHistory {
        failure: Mutex<Option<HistoryError>>,
        calls: Mutex<Vec<Vec<TreePath>>>,
    }

    impl FakeHistory {
        fn failing(failure: HistoryError) -> FakeHistory {
            FakeHistory {
                failure: Mutex::new(Some(failure)),
                calls: Mutex::default(),
            }
        }
    }

    fn commit(sha: &str) -> Commit {
        let who = CommitIdentity {
            name: "Ada".to_owned(),
            email: "ada@example.com".to_owned(),
        };
        Commit {
            sha: sha.to_owned(),
            author: who.clone(),
            committer: who,
            author_time: time::OffsetDateTime::UNIX_EPOCH,
            committer_time: time::OffsetDateTime::UNIX_EPOCH,
            message: "save".to_owned(),
        }
    }

    impl HistoryProvider for FakeHistory {
        fn enabled(&self) -> bool {
            true
        }
        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            unreachable!()
        }
        fn commit_changes(
            &self,
            _: &[HistoryChange],
            _: &str,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            unreachable!()
        }
        fn last_commits(
            &self,
            paths: &[TreePath],
        ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            self.calls.lock().unwrap().push(paths.to_vec());
            if let Some(failure) = self.failure.lock().unwrap().take() {
                return Err(failure);
            }
            Ok(paths
                .iter()
                .map(|path| (path.clone(), commit(&format!("sha-{}", path.value()))))
                .collect())
        }
        fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            unreachable!()
        }
        fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
            unreachable!()
        }
        fn prepare(&self) -> Result<(), HistoryError> {
            unreachable!()
        }
        fn gate_check(&self) -> Result<(), HistoryError> {
            unreachable!()
        }
        fn current_head(&self) -> Option<String> {
            unreachable!()
        }
        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            unreachable!()
        }
        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            unreachable!()
        }
    }

    /// The reader and the availability holder it marks, over `id_map`.
    fn reader_over(id_map: Arc<MemIdMap>) -> (IndexSourceReader, Arc<RootAvailability>) {
        let availability = Arc::new(RootAvailability::new(Arc::new(kt::SystemClock)));
        let absence = Arc::new(AbsenceClassifier::new(
            id_map,
            IndexMap::from([(notes(), ContentPathPolicy::all())]),
        ));
        let reader = IndexSourceReader::new(
            Arc::new(EchoFrontmatter),
            absence,
            availability.clone(),
            Arc::new(RootLossClassifier::new(availability.clone())),
        );
        (reader, availability)
    }

    fn reader() -> (IndexSourceReader, Arc<RootAvailability>) {
        reader_over(Arc::new(MemIdMap::default()))
    }

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    fn root() -> Root {
        Root::new(
            notes(),
            RootBackend::Local {
                path: PathBuf::from("/roots/notes"),
            },
            true,
            HistoryMode::Off,
        )
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn page(text: &str) -> FakeRead {
        FakeRead::Bytes(text.as_bytes().to_vec())
    }

    fn io(message: &str) -> RootStoreError {
        RootStoreError::Io(std::io::Error::other(message.to_owned()))
    }

    fn cause(root: &RootName, availability: &RootAvailability) -> Option<UnavailableCause> {
        availability
            .current()
            .unavailable()
            .get(root)
            .map(|down| down.cause)
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:35-38: a root already marked is skipped before any probe.
    #[test]
    fn read_skips_a_root_already_marked_unavailable_without_probing_it() {
        let (reader, availability) = reader();
        availability.mark_unavailable(&notes(), UnavailableCause::WatcherFailed);
        let store = ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")));
        let history = FakeHistory::default();
        assert_eq!(reader.read(&root(), &store, &history).unwrap(), None);
        assert_eq!(store.calls(), 0);
        assert!(history.calls.lock().unwrap().is_empty());
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:40-41: a root gone at the entry probe is marked and skipped unread.
    #[test]
    fn read_marks_and_skips_a_root_gone_at_the_entry_probe() {
        let (reader, availability) = reader();
        let store = ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")))
            .probes(vec![Ok(false)]);
        let history = FakeHistory::default();
        assert_eq!(reader.read(&root(), &store, &history).unwrap(), None);
        assert_eq!(
            cause(&notes(), &availability),
            Some(UnavailableCause::Vanished)
        );
        assert_eq!(store.inner.reads(), 0);
        assert!(history.calls.lock().unwrap().is_empty());
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:101-157: Markdown pages in UTF-16 path order, other files as assets
    // in scan order, one batched history read, scan issues then URL issues, and the walk's completeness carried.
    #[test]
    fn read_materializes_pages_in_utf16_path_order_with_assets_commits_and_buffered_issues() {
        let (reader, availability) = reader();
        // U+FF41 sorts before U+10400 by UTF-8 bytes, after it by UTF-16 units; both slugify to distinct letters.
        let inner = FakeContentStore::new()
            .with("\u{FF41}.md", page("# Fullwidth\n"))
            .with("\u{10400}.md", page("# Deseret\n"))
            .with("img.png", page("png"))
            .with("a-b.md", page("# Hyphen\n"))
            .with("a b.md", page("# Space\n"))
            .with("diagram.svg", page("<svg/>"));
        let mut store = ScriptedStore::over(inner);
        store.issues = vec![ScanIssue::PathCollision {
            path: path("r\u{00E9}sum\u{00E9}.md"),
            winner_raw_name: "r\u{00E9}sum\u{00E9}.md".to_owned(),
            loser_raw_name: "re\u{0301}sume\u{0301}.md".to_owned(),
        }];
        store.complete = false;
        let history = FakeHistory::default();

        let scan = reader.read(&root(), &store, &history).unwrap().unwrap();

        let order = ["a b.md", "a-b.md", "\u{10400}.md", "\u{FF41}.md"];
        let drafts: Vec<String> = scan.drafts.iter().map(|d| d.file.path.value()).collect();
        assert_eq!(drafts, order);
        assert_eq!(scan.drafts[0].bytes, b"# Space\n");
        assert_eq!(scan.drafts[0].frontmatter.scalar("echo"), Some("# Space\n"));
        // Each page is read once; assets are never read.
        assert_eq!(store.inner.reads(), 4);
        assert_eq!(
            scan.assets.iter().map(TreePath::value).collect::<Vec<_>>(),
            ["img.png", "diagram.svg"]
        );
        assert_eq!(
            *history.calls.lock().unwrap(),
            vec![order.map(path).to_vec()]
        );
        assert_eq!(scan.commits[&path("a b.md")].sha, "sha-a b.md");
        assert_eq!(
            scan.issues,
            vec![
                IdentityIssue::PathCollision(PathCollision {
                    root: notes(),
                    kept_path: path("r\u{00E9}sum\u{00E9}.md"),
                    loser_raw_name: "re\u{0301}sume\u{0301}.md".to_owned(),
                }),
                IdentityIssue::PathSlugCollision(PathSlugCollision {
                    root: notes(),
                    kept_path: path("a b.md"),
                    loser_path: path("a-b.md"),
                }),
            ]
        );
        assert_eq!(scan.urls.by_page[&path("a b.md")].slug, "a-b");
        assert_eq!(scan.root, notes());
        assert!(!scan.complete);
        assert!(scan.page_reads_complete);
        assert!(scan.unread.is_empty());
        assert_eq!(store.calls(), 2);
        assert!(availability.current().unavailable().is_empty());
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:116-131: a page the walk listed but the read could not produce is
    // left out; a bound one is buffered as unread, and both clear `page_reads_complete`.
    #[test]
    fn read_buffers_an_unread_bound_page_and_drops_a_confirmed_absent_one() {
        let id_map = Arc::new(MemIdMap::default());
        let bound = RootedPath {
            root: notes(),
            path: path("bound.md"),
        };
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap();
        id_map
            .bind(&bound, id, true, &Supersession::none())
            .unwrap();
        let (reader, _) = reader_over(id_map);
        let mut store =
            ScriptedStore::over(FakeContentStore::new().with("kept.md", page("# Kept\n")));
        store.listed = vec![path("gone.md"), path("bound.md")];
        let history = FakeHistory::default();

        let scan = reader.read(&root(), &store, &history).unwrap().unwrap();

        assert_eq!(
            scan.drafts
                .iter()
                .map(|d| d.file.path.value())
                .collect::<Vec<_>>(),
            ["kept.md"]
        );
        assert!(!scan.page_reads_complete);
        assert_eq!(
            scan.unread.iter().map(TreePath::value).collect::<Vec<_>>(),
            ["bound.md"]
        );
        assert_eq!(*history.calls.lock().unwrap(), vec![vec![path("kept.md")]]);
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:53-59: a store that classified itself marks the root and reason it
    // NAMED, not the scanned root with VANISHED, and the root is skipped.
    #[test]
    fn read_marks_the_root_and_reason_a_classified_scan_failure_names() {
        let (reader, availability) = reader();
        let elsewhere = RootName::require("elsewhere").unwrap();
        let store = ScriptedStore::over(FakeContentStore::new()).failing_scan(
            RootStoreError::Unavailable(RootUnavailable {
                root: elsewhere.clone(),
                reason: UnavailableCause::WatcherFailed,
            }),
        );
        assert_eq!(
            reader
                .read(&root(), &store, &FakeHistory::default())
                .unwrap(),
            None
        );
        assert_eq!(
            cause(&elsewhere, &availability),
            Some(UnavailableCause::WatcherFailed)
        );
        assert_eq!(cause(&notes(), &availability), None);
        assert_eq!(store.calls(), 1);
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:115: a `RootDown` page read on a live probe marks the root VANISHED
    // and skips it, with no further probe and no history read.
    #[test]
    fn read_marks_and_skips_a_root_whose_page_read_is_root_down() {
        let (reader, availability) = reader();
        let store = ScriptedStore::over(
            FakeContentStore::new()
                .with("a.md", page("# A\n"))
                .with("b.md", FakeRead::RootDown),
        )
        .probes(vec![Ok(true)]);
        let history = FakeHistory::default();
        assert_eq!(reader.read(&root(), &store, &history).unwrap(), None);
        assert_eq!(
            cause(&notes(), &availability),
            Some(UnavailableCause::Vanished)
        );
        assert_eq!(store.calls(), 1);
        assert!(history.calls.lock().unwrap().is_empty());
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:46-47: a root gone at the exit probe discards its finished scan.
    #[test]
    fn read_discards_a_finished_scan_when_the_exit_probe_finds_the_root_gone() {
        let (reader, availability) = reader();
        let store = ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")))
            .probes(vec![Ok(true), Ok(false)]);
        let history = FakeHistory::default();
        assert_eq!(reader.read(&root(), &store, &history).unwrap(), None);
        assert_eq!(
            cause(&notes(), &availability),
            Some(UnavailableCause::Vanished)
        );
        assert_eq!(history.calls.lock().unwrap().len(), 1);
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:60 and :69-76: a store IO failure is re-probed; a gone root is
    // marked, a live one is only skipped, so the next pass retries it. Either way the pass goes on.
    #[test]
    fn read_reprobes_a_store_io_failure_and_marks_only_a_gone_root() {
        for (exit_probe, marked) in [(false, Some(UnavailableCause::Vanished)), (true, None)] {
            // A failing page read, and a failing walk (RootDeleteAuthorityTest's permission-denied scan).
            let stores = [
                ScriptedStore::over(
                    FakeContentStore::new().with("a.md", FakeRead::Io("EIO".to_owned())),
                ),
                ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")))
                    .failing_scan(io("notes/private: Permission denied")),
            ];
            for store in stores {
                let store = store.probes(vec![Ok(true), Ok(exit_probe)]);
                let (reader, availability) = reader();
                let history = FakeHistory::default();
                assert_eq!(reader.read(&root(), &store, &history).unwrap(), None);
                assert_eq!(cause(&notes(), &availability), marked);
                assert_eq!(store.calls(), 2);
                assert!(history.calls.lock().unwrap().is_empty());
            }
        }
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:60-61: a history command failure AND a history IO failure are both
    // re-probed. Kotlin's `is IOException` arm matches by type, whatever threw; its git adapter raises no IOException
    // from `lastCommits` (GitExecutor.kt:360-365 turns a failed start into exit -1, a command failure).
    #[test]
    fn read_reprobes_a_history_command_or_io_failure_and_marks_only_a_gone_root() {
        let failures = || {
            [
                HistoryError::Command(HistoryCommandException::new("git exited 128")),
                HistoryError::Io(std::io::Error::other("broken pipe")),
            ]
        };
        for (exit_probe, marked) in [(false, Some(UnavailableCause::Vanished)), (true, None)] {
            for failure in failures() {
                let (reader, availability) = reader();
                let store =
                    ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")))
                        .probes(vec![Ok(true), Ok(exit_probe)]);
                let history = FakeHistory::failing(failure);
                assert_eq!(reader.read(&root(), &store, &history).unwrap(), None);
                assert_eq!(cause(&notes(), &availability), marked);
                assert_eq!(store.calls(), 2);
            }
        }
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:62: any other failure propagates unchanged and marks nothing: a
    // store `Other`, an id map failure under the page read, and a history `Other` (as `Other`, keeping the history
    // error as its source).
    #[test]
    fn read_returns_every_other_failure_without_probing_again_or_marking() {
        let (reader, availability) = reader();
        let store = ScriptedStore::over(FakeContentStore::new())
            .failing_scan(RootStoreError::Other("walk refused".into()));
        match reader.read(&root(), &store, &FakeHistory::default()) {
            Err(RootStoreError::Other(failure)) => assert_eq!(failure.to_string(), "walk refused"),
            other => panic!("expected the store's Other, got {other:?}"),
        }
        assert_eq!(store.calls(), 1);

        let (failing_reader, _) = reader_over(Arc::new(MemIdMap::failing("database is locked")));
        let mut unread = ScriptedStore::over(FakeContentStore::new());
        unread.listed = vec![path("gone.md")];
        match failing_reader.read(&root(), &unread, &FakeHistory::default()) {
            Err(RootStoreError::Other(failure)) => {
                assert_eq!(failure.to_string(), "database is locked")
            }
            other => panic!("expected the id map's failure, got {other:?}"),
        }

        let pages = ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")));
        let history = FakeHistory::failing(HistoryError::Other("gate refused".into()));
        match reader.read(&root(), &pages, &history) {
            Err(RootStoreError::Other(failure)) => {
                assert_eq!(failure.to_string(), "gate refused");
                assert!(matches!(
                    failure.downcast_ref::<HistoryError>(),
                    Some(HistoryError::Other(_))
                ));
            }
            other => panic!("expected the history failure as Other, got {other:?}"),
        }
        assert_eq!(pages.calls(), 1);
        assert!(availability.current().unavailable().is_empty());
    }

    // Not in the Kotlin suite. IndexSourceReader.kt:40, :46 and :72 sit outside the scan's catch: a failing probe at
    // each fails the read with the probe's own failure and marks nothing.
    #[test]
    fn read_returns_a_failing_probe_at_the_entry_the_exit_and_the_reprobe() {
        let probe_failure = || Err(RootStoreError::Other("epoch revoke failed".into()));
        let cases: Vec<(&str, ScriptedStore)> = vec![
            (
                "entry",
                ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")))
                    .probes(vec![probe_failure()]),
            ),
            (
                "exit",
                ScriptedStore::over(FakeContentStore::new().with("a.md", page("# A\n")))
                    .probes(vec![Ok(true), probe_failure()]),
            ),
            (
                "reprobe",
                ScriptedStore::over(FakeContentStore::new())
                    .failing_scan(io("EIO"))
                    .probes(vec![Ok(true), probe_failure()]),
            ),
        ];
        for (site, store) in cases {
            let (reader, availability) = reader();
            match reader.read(&root(), &store, &FakeHistory::default()) {
                Err(RootStoreError::Other(failure)) => {
                    assert_eq!(failure.to_string(), "epoch revoke failed", "{site}")
                }
                other => panic!("{site}: expected the probe's failure, got {other:?}"),
            }
            assert!(availability.current().unavailable().is_empty(), "{site}");
        }
    }

    // Not in the Kotlin suite. The containment log renders the whole source chain.
    #[test]
    fn the_source_chain_joins_every_cause() {
        let failure =
            HistoryCommandException::with_source("git log failed", "fatal: not a git repository");
        assert_eq!(
            source_chain(&failure),
            "git log failed: fatal: not a git repository"
        );
        assert_eq!(source_chain(&std::io::Error::other("EIO")), "EIO");
    }
}
