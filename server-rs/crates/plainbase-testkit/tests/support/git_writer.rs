//! Port of the harness in `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionWriterGitTest.kt`:
//! `withGitWriterHarness`, `GitWriterHarness`, `GitWriterIds`, `GitWriterIndex`, `installWriterGitShim` and the shared
//! fixture values. The real discussion writer and write pipeline run over `IndexHarness` and the real git provider, and
//! share one content write monitor.
//!
//! Declare `git_repo` and `provider` from `plainbase-git/tests/support/` once at the test crate root with `#[path]`,
//! then this file beside them as `git_writer`.

use std::collections::HashMap;
use std::error::Error;
use std::fmt::{self, Write as _};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::{self, Clock};
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{
    Actor, Anchor, AnchorSelection, Author, AuthorKind, CommentId, DiscussionAssembly,
    DiscussionCountError, DiscussionId, DiscussionIndex, DiscussionRead, EntriesRead, EntryName,
    HeadingPath, PageRef, Quote, QuoteCapture, QuoteCaptureFields,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{SubjectKey, discussion_grant_for_tests};
use plainbase_domain::root::RootName;
use plainbase_domain::service::{
    CitationFactory, ContentWriteMonitor, DiscussionCommand, DiscussionIdProvider,
    DiscussionRefusal, DiscussionWriteOutcome, DiscussionWriter, DiscussionWriterPorts, ReliedOn,
    RootStoreError, ServiceError, WriteHistoryHook, WritePipeline,
};
use plainbase_fs::LocalDiscussionStore;
use plainbase_git::{GitCliHistoryProvider, GitExecutor};
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, write_page};
use time::{Date, Month, OffsetDateTime};

use super::git_repo::{
    FIXED_EPOCH_SECONDS, GitRepo, git_ok, git_ok_with, install_script, test_identity,
};
use super::provider::provider_over;

type BoxError = Box<dyn Error + Send + Sync>;

const SHIM_PRELUDE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../plainbase-git/tests/fixtures/discussion_commit/shim-prelude.sh"
));

/// The root every fixture writes to.
pub const ROOT: RootName = RootName::PRIMARY;

/// The actor of every fixture command.
pub fn author() -> Author {
    Author {
        actor: Actor {
            subject: SubjectKey::new("builtin", "git-writer").expect("a fixed valid subject"),
            label: "Git Writer".to_owned(),
        },
        kind: AuthorKind::Human,
    }
}

/// The writer clock's instant, 2026-09-25T12:34:56.789Z.
pub fn now() -> OffsetDateTime {
    Date::from_calendar_date(2026, Month::September, 25)
        .and_then(|date| date.with_hms_milli(12, 34, 56, 789))
        .expect("a fixed valid instant")
        .assume_utc()
}

/// A clock pinned at [`now`].
pub fn writer_clock() -> Arc<dyn Clock> {
    Arc::new(WriterClock)
}

/// The fixture discussion id for `number`, zero-padded in decimal as the JVM fixture writes it.
pub fn discussion_id(number: u32) -> DiscussionId {
    DiscussionId::require(&id_value(number)).expect("a fixed valid UUIDv7")
}

/// The fixture comment id for `number`, zero-padded in decimal as the JVM fixture writes it.
pub fn comment_id(number: u32) -> CommentId {
    CommentId::require(&id_value(number)).expect("a fixed valid UUIDv7")
}

/// The repo-relative path of a discussion entry.
pub fn discussion_path(id: &DiscussionId, name: &EntryName) -> String {
    format!(".plainbase/discussions/{}/{}", id.value(), name.file_name())
}

/// The bytes of seeded page `index`.
pub fn page_text(index: usize) -> String {
    format!("---\ntitle: Page {index}\n---\n\n# Page {index}\n")
}

/// The path of seeded page `index`.
pub fn page_path(index: usize) -> TreePath {
    TreePath::require(&format!("pages/page-{index}.md")).expect("a fixed valid tree path")
}

/// Mints the test grant the command needs and runs it through `writer`.
pub fn write(
    writer: &DiscussionWriter,
    command: DiscussionCommand,
) -> Result<DiscussionWriteOutcome, ServiceError> {
    let grant = discussion_grant_for_tests(
        command.root().clone(),
        command.action(),
        ReliedOn::default(),
    );
    writer.write(&grant, command)
}

/// The fields of a completed discussion write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub id: DiscussionId,
    pub comment_id: Option<CommentId>,
    pub commit: Option<String>,
}

/// The completed write, or a test failure naming `action` and what came back instead.
pub fn expect_done(action: &str, outcome: Result<DiscussionWriteOutcome, ServiceError>) -> Done {
    match outcome {
        Ok(DiscussionWriteOutcome::Done {
            id,
            comment_id,
            commit,
        }) => Done {
            id,
            comment_id,
            commit,
        },
        Ok(DiscussionWriteOutcome::Refused(refusal)) => {
            panic!("{action} was refused: {refusal:?}")
        }
        Err(failure) => panic!("{action} failed: {}", compat::error_chain(&failure)),
    }
}

/// The refusal, or a test failure naming what came back instead.
pub fn expect_refused(outcome: Result<DiscussionWriteOutcome, ServiceError>) -> DiscussionRefusal {
    match outcome {
        Ok(DiscussionWriteOutcome::Refused(refusal)) => refusal,
        Ok(done) => panic!("expected a refusal, got {done:?}"),
        Err(failure) => panic!("expected a refusal, got {}", compat::error_chain(&failure)),
    }
}

/// `page_count` committed pages in a fresh repository, indexed by a real `IndexHarness` whose history is the real
/// provider, plus the real discussion store over the same tree. Everything is removed on drop.
#[derive(Debug)]
pub struct GitWriterHarness {
    pub exec: GitExecutor,
    pub provider: Arc<GitCliHistoryProvider>,
    pub harness: IndexHarness,
    pub store: Arc<LocalDiscussionStore>,
    /// Shared by every writer and pipeline this harness builds, so page saves and discussion writes serialize.
    pub monitor: Arc<ContentWriteMonitor>,
    pub index: Arc<GitWriterIndex>,
    pub ids: Arc<GitWriterIds>,
    repo: GitRepo,
}

impl GitWriterHarness {
    pub fn new(page_count: usize) -> Result<Self, BoxError> {
        let repo = GitRepo::new();
        for index in 0..page_count {
            write_page(repo.root(), &page_path(index).value(), &page_text(index))?;
        }
        let exec = repo.executor().with_fast_process_observation_for_tests();
        let provider = Arc::new(provider_over(exec.clone(), repo.root(), repo.home()));
        // The concurrency test starts counting commits after its fixture is seeded.
        if page_count > 1 {
            git_ok(&exec, &["init", "--template="]);
            let identity = test_identity();
            let date = format!("@{FIXED_EPOCH_SECONDS} +0000");
            let no_system_attributes = ("GIT_ATTR_NOSYSTEM", "1");
            git_ok_with(&exec, &["add", "--all", "--", "."], &[no_system_attributes]);
            git_ok_with(
                &exec,
                &["commit", "-m", "seed pages"],
                &[
                    no_system_attributes,
                    ("GIT_AUTHOR_NAME", &identity.name),
                    ("GIT_AUTHOR_EMAIL", &identity.email),
                    ("GIT_AUTHOR_DATE", &date),
                    ("GIT_COMMITTER_NAME", &identity.name),
                    ("GIT_COMMITTER_EMAIL", &identity.email),
                    ("GIT_COMMITTER_DATE", &date),
                ],
            );
            let mut paths: Vec<_> = (0..page_count)
                .map(|index| page_path(index).value())
                .collect();
            paths.sort_unstable();
            let tree = raw_git(repo.root(), &["ls-tree", "-r", "--name-only", "HEAD"]);
            assert!(tree.status.success(), "git ls-tree HEAD failed: {tree:?}");
            assert_eq!(
                compat::decode_to_string(&tree.stdout),
                paths.join("\n") + "\n",
                "the seed commit must contain every fixture page"
            );
            let mut requests = String::new();
            let mut expected = String::new();
            for index in 0..page_count {
                writeln!(requests, "HEAD:{}", page_path(index).value())?;
                let content = page_text(index);
                writeln!(expected, "{}\n{content}", content.len())?;
            }
            let blobs = exec.run(
                &["cat-file", "--batch=%(objectsize)"],
                &[],
                Some(requests.as_bytes()),
                None,
            );
            assert!(blobs.ok(), "reading seed blobs failed: {blobs:?}");
            assert_eq!(
                blobs.stdout,
                expected.as_bytes(),
                "the seed commit must contain the fixture bytes"
            );
        } else {
            for index in 0..page_count {
                let path = page_path(index);
                let bytes = fs::read(repo.root().join(path.value()))?;
                provider.commit(
                    &path,
                    &bytes,
                    Some(&test_identity()),
                    Some(&test_identity()),
                )?;
            }
        }
        let history: Arc<dyn HistoryProvider> = provider.clone();
        let harness = IndexHarness::with_options(
            repo.root(),
            IndexHarnessOptions {
                history: Some(history),
                ..IndexHarnessOptions::default()
            },
        )?;
        harness.builder.rebuild()?;
        let store = Arc::new(LocalDiscussionStore::new(IndexMap::from([(
            ROOT,
            repo.root().to_owned(),
        )]))?);
        Ok(Self {
            exec,
            provider,
            harness,
            store,
            monitor: Arc::default(),
            index: Arc::default(),
            ids: Arc::default(),
            repo,
        })
    }

    pub fn root(&self) -> &Path {
        self.repo.root()
    }

    /// The provider's git-home, where the temp indexes and the shims live.
    pub fn home(&self) -> &Path {
        self.repo.home()
    }

    /// The indexed page `index`, by its published id and path.
    pub fn page_ref(&self, index: usize) -> PageRef {
        let path = page_path(index);
        let page_id = self
            .harness
            .builder
            .current()
            .pages()
            .iter()
            .find(|page| page.path == path)
            .map(|page| page.id)
            .unwrap_or_else(|| panic!("page {index} is indexed"));
        PageRef { page_id, path }
    }

    /// The bytes of page `index` on disk now.
    pub fn page_bytes(&self, index: usize) -> Vec<u8> {
        fs::read(self.root().join(page_path(index).value())).expect("the page can be read")
    }

    pub fn page_anchor(&self, index: usize) -> Anchor {
        Anchor::Page {
            content_hash: CitationFactory.content_hash(&self.page_bytes(index)),
            commit: None,
        }
    }

    pub fn quote_anchor(&self, index: usize) -> Quote {
        Quote {
            content_hash: CitationFactory.content_hash(&self.page_bytes(index)),
            commit: None,
            capture: QuoteCapture::new(QuoteCaptureFields {
                quote: format!("Page {index}"),
                prefix: String::new(),
                suffix: String::new(),
                byte_start: 0,
                byte_end: 6,
                body_start: 0,
                line: 1,
                selection: AnchorSelection::Narrowed,
                heading_path: HeadingPath::EMPTY,
            })
            .expect("a valid quote capture"),
        }
    }

    /// The real writer over this harness, committing through `history`, or the harness's provider when `None`. Pages
    /// are read through the indexed root's content store.
    pub fn writer(&self, history: Option<Arc<dyn HistoryProvider>>) -> DiscussionWriter {
        let history = history.unwrap_or_else(|| self.provider.clone());
        let content = self
            .harness
            .stores(&ROOT)
            .expect("the harness indexes the primary root");
        DiscussionWriter::new(DiscussionWriterPorts {
            monitor: self.monitor.clone(),
            store: self.store.clone(),
            pages: Arc::new(move |root: &RootName, page: &PageRef| {
                if *root != ROOT {
                    return Err(ServiceError::Internal(
                        format!("no store for root '{root}' in this harness").into(),
                    ));
                }
                Ok(match content.read(&page.path)? {
                    Some(bytes) => ContentRead::Bytes(bytes),
                    None => ContentRead::ConfirmedAbsent,
                })
            }),
            histories: Arc::new(move |_| history.clone()),
            index: self.index.clone(),
            ids: self.ids.clone(),
            clock: writer_clock(),
        })
    }

    /// The real write pipeline over this harness, committing through the harness's provider under the shared monitor.
    pub fn pipeline(&self) -> WritePipeline {
        self.harness.write_pipeline(
            Some(Arc::new(ProviderCommitHook(self.provider.clone()))),
            None,
            Some(self.monitor.clone()),
        )
    }

    /// An executor over this repository that runs `git_binary` as its git.
    pub fn shim_executor(&self, git_binary: &Path) -> GitExecutor {
        GitExecutor::with_options(
            self.root(),
            self.home(),
            GitExecutor::DEFAULT_TIMEOUT_SECONDS,
            git_binary,
            GitExecutor::DEFAULT_MAX_STDOUT_BYTES,
            GitExecutor::DEFAULT_MAX_STDERR_BYTES,
        )
        .with_fast_process_observation_for_tests()
    }

    /// Closes the harness databases, reporting a failed close.
    pub fn close(self) -> Result<(), BoxError> {
        self.harness.close()
    }
}

/// Writes an executable git shim in `home`: the argument scan that sets `sub` to the first subcommand, `repo` set to
/// `repo`, then `behavior`.
pub fn install_writer_git_shim(home: &Path, repo: &Path, behavior: &str) -> PathBuf {
    let mut script = SHIM_PRELUDE.to_owned();
    // The executor clears the child's environment, so without this the shim's own `git` would come from the shell's
    // default search path (on macOS the system git), not the git the executor and the oracle run.
    if let Ok(path) = std::env::var("PATH") {
        script += &format!("export PATH={}\n", single_quoted(&path));
    }
    script += &format!("repo={}\n", single_quoted(&repo.to_string_lossy()));
    script += behavior;
    let file = home.join("discussion-writer-git-shim.sh");
    install_script(&file, &script);
    file
}

/// Hermetic raw git in `root`, outside the executor, for what the oracle does not read.
pub fn raw_git(root: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .expect("git can be started")
}

/// `git status --porcelain` of the worktree at `root`.
pub fn porcelain_status(root: &Path) -> String {
    let output = raw_git(root, &["status", "--porcelain"]);
    assert!(output.status.success(), "git status failed: {output:?}");
    compat::decode_to_string(&output.stdout)
}

/// Always answers [`discussion_id`]`(1)` for a discussion, and comment ids counting up from 101.
#[derive(Debug)]
pub struct GitWriterIds {
    comments: AtomicU32,
}

impl Default for GitWriterIds {
    fn default() -> Self {
        Self {
            comments: AtomicU32::new(101),
        }
    }
}

impl DiscussionIdProvider for GitWriterIds {
    fn next_discussion(&self) -> DiscussionId {
        discussion_id(1)
    }

    fn next_comment(&self) -> CommentId {
        comment_id(self.comments.fetch_add(1, Ordering::SeqCst))
    }
}

/// Keeps the last read each discussion published, assembled from the files, and counts publications.
#[derive(Debug, Default)]
pub struct GitWriterIndex {
    published: Mutex<HashMap<DiscussionId, DiscussionRead>>,
    publish_count: AtomicUsize,
}

impl GitWriterIndex {
    pub fn published(&self, id: &DiscussionId) -> Option<DiscussionRead> {
        self.published.lock().unwrap().get(id).cloned()
    }

    pub fn publish_count(&self) -> usize {
        self.publish_count.load(Ordering::SeqCst)
    }
}

impl DiscussionIndex for GitWriterIndex {
    fn page_discussion_count(
        &self,
        _root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionCountError> {
        let count = self
            .published
            .lock()
            .unwrap()
            .values()
            .filter(|read| match read {
                DiscussionRead::Ok { files } => files.marker.value.fields().page.page_id == page_id,
                DiscussionRead::Unreadable(unreadable) => unreadable.page_id == Some(page_id),
                _ => false,
            })
            .count();
        Ok(i32::try_from(count).unwrap_or(i32::MAX))
    }

    fn publish(
        &self,
        _root: &RootName,
        id: &DiscussionId,
        _marker_changed: bool,
        read: &mut dyn FnMut() -> Result<EntriesRead, RootStoreError>,
    ) -> Result<(), RootStoreError> {
        let mut entries = read()?;
        let assembled = DiscussionAssembly::assemble(id, &mut entries, &|_| true, &mut |_| {})?;
        self.published.lock().unwrap().insert(id.clone(), assembled);
        self.publish_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn publish_failed(&self, _root: &RootName, _cause: &dyn Error) {}
}

/// Replaces a delegate's `commit_changes`; it receives the delegate, so it can run the real commit around its own
/// steps.
pub type CommitChanges = Box<
    dyn Fn(
            &dyn HistoryProvider,
            &[HistoryChange],
            &str,
            &CommitIdentity,
            &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError>
        + Send
        + Sync,
>;

/// A history provider that answers every call through `delegate`, except `commit_changes`.
pub struct CommitChangesOverride {
    delegate: Arc<dyn HistoryProvider>,
    commit_changes: CommitChanges,
}

impl CommitChangesOverride {
    pub fn new(delegate: Arc<dyn HistoryProvider>, commit_changes: CommitChanges) -> Self {
        Self {
            delegate,
            commit_changes,
        }
    }
}

impl fmt::Debug for CommitChangesOverride {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommitChangesOverride")
            .finish_non_exhaustive()
    }
}

impl HistoryProvider for CommitChangesOverride {
    fn enabled(&self) -> bool {
        self.delegate.enabled()
    }

    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        self.delegate.commit(path, bytes, author, committer)
    }

    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        (self.commit_changes)(&*self.delegate, changes, message, author, committer)
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        self.delegate.last_commits(paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        self.delegate.log(path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        self.delegate.diff(from, to, path)
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        self.delegate.prepare()
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        self.delegate.gate_check()
    }

    fn current_head(&self) -> Option<String> {
        self.delegate.current_head()
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        self.delegate.is_ancestor(ancestor, descendant)
    }

    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        self.delegate.deleted_in(from, to)
    }

    fn head_blobs(&self, dirs: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
        self.delegate.head_blobs(dirs)
    }

    fn blob_id(&self, bytes: &[u8]) -> Option<String> {
        self.delegate.blob_id(bytes)
    }
}

/// The write pipeline's history hook over a real provider: each save commits its exact bytes and returns the SHA.
#[derive(Debug)]
pub struct ProviderCommitHook(pub Arc<GitCliHistoryProvider>);

impl WriteHistoryHook for ProviderCommitHook {
    fn commit(
        &self,
        _root: &RootName,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        self.0
            .commit(path, bytes, author, committer)
            .map(|commit| Some(commit.sha))
    }
}

struct WriterClock;

impl Clock for WriterClock {
    fn now(&self) -> OffsetDateTime {
        now()
    }
}

fn id_value(number: u32) -> String {
    format!("01900000-0000-7000-8000-{number:012}")
}

/// Shell single quoting: no byte inside is expanded, and an embedded quote closes, escapes and reopens the quoting.
fn single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}
