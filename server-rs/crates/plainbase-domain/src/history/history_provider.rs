//! Port of `server/src/main/kotlin/com/plainbase/domain/history/HistoryProvider.kt`.

use std::error::Error;

use indexmap::{IndexMap, IndexSet};
use time::OffsetDateTime;

use crate::content::TreePath;
use crate::history::FileDiff;

/// The optional Git-history port (ADR-0006): one new commit per save over the same content tree the content
/// store serves. Pure domain, no framework imports; the two adapters live with the git adapter, one over the
/// `git` system binary and a no-op one when Git is off.
///
/// This is an INTERNAL signature, NOT a wire contract (ADR-0006 reversibility). It may change as the
/// history/read surface and later work land. Commit message text is human-facing, except for the
/// `discussion: ` prefix of Discussion commits.
///
/// Kotlin's methods fail in three different ways, and each keeps its own shape here: a thrown failure is a
/// [`HistoryError`]; `current_head`, `is_ancestor` and `deleted_in` answer `None` or `false` on any failure
/// and have no error channel, because the Git absence oracle must never read an inconclusive answer as
/// "no deletions"; a commit failure that reconciliation classified is data inside [`CommitOutcome`].
pub trait HistoryProvider: Send + Sync {
    /// Whether this provider is backed by a real Git repo (false for the no-op adapter). Surfaced to clients as
    /// `git_enabled` so "Git off" is distinguishable from "Git on, no commits yet".
    fn enabled(&self) -> bool;

    /// Commits the EXACT `bytes` (the write-pipeline hook bytes: filter-free and disk-independent, never a disk
    /// re-read) at `path` as ONE new commit, returning the recorded [`Commit`] (`None` only for the no-op
    /// adapter). An external edit between the write-pipeline CAS and this call cannot alter what is committed:
    /// the blob is staged from these bytes via `hash-object --stdin`, not from the working tree.
    ///
    /// The commit captures the current HEAD tree plus EXACTLY this one path; a re-commit of bytes that already
    /// equal HEAD's tree is a no-op (the existing HEAD [`Commit`] is returned, nothing new written), which is
    /// what makes the write-pipeline recovery re-commit idempotent. A `None` `author` or `committer` means the
    /// configured identity (Kotlin's default arguments).
    // hazard 11: Kotlin throws. The write pipeline calls this through its commit hook (HistoryModule.kt:61):
    // WritePipeline.kt:262-269 and :509-516 contain every failure as WrittenButUnindexed carrying the failure's
    // message and keep the dirty mark. The boot reconcile's call at WritePipeline.kt:462 is reached through
    // `reconcileDirtyPage` (:425), and the `runCatching` at WritePipeline.kt:391-397 contains it: it marks the root
    // if it is gone, logs, and leaves the page dirty.
    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError>;

    /// Commits a group of Discussion file changes as one commit. A non-zero update-ref result, including a
    /// timeout or thrown exception, is reconciled by rereading the ref and checking ancestry: a landed commit is
    /// [`CommitOutcome::Committed`], a proven non-descendant is [`CommitOutcome::NotCommitted`], and an
    /// unavailable reconciliation result is [`CommitOutcome::Unknown`]. Once committed, live-index
    /// synchronization, hydration, and maintenance are best-effort and cannot change the committed outcome.
    // hazard 11: Kotlin can still throw outside the reconciled steps (the git adapter's repo write monitor, a
    // failed `checkNotNull`), so this keeps an error channel. DiscussionWriter.kt:482-491 turns any thrown
    // failure into `CommitOutcome.Unknown`. DiscussionBoot.kt:148-150 has no local catch; DiscussionBoot.kt:63-74
    // contains it per root as a warning and `sync.enter(root, message)`, rethrowing only an interruption.
    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError>;

    /// The last commit that touched each of `paths`, batched into one read (never one query per path).
    // hazard 3: an IndexMap keeps the adapter's insertion order, as the Kotlin adapter's LinkedHashMap does.
    // hazard 11: Kotlin throws; IndexSourceReader.kt:43-63 re-probes the root on a HistoryCommandException or an
    // IOException and rethrows anything else.
    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError>;

    /// The commit history of `path`, newest first, capped at `limit` when given.
    // hazard 11: Kotlin throws; both callers run it inside RootLossClassifier.guarding (IndexBuilder.kt:626,
    // GuardedReadFacade.kt:247), which turns a HistoryCommandException or IOException into RootUnavailable when
    // the re-probe finds the root gone and rethrows everything else (RootLossClassifier.kt:60-74).
    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError>;

    /// The unified diff of `path` between commits `from` and `to`.
    // hazard 11: Kotlin throws; GuardedReadFacade.kt:253 runs it inside RootLossClassifier.guarding, and
    // HistoryRoutes.kt:81-86 maps the git adapter's unknown-revision failure to a 404. That failure must stay
    // recoverable from the `Command` variant's source.
    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError>;

    /// Readies the backing store so reads and commits operate on the EXACT content root. Called ONCE at startup,
    /// AFTER the data-dir lock is held and BEFORE the first rebuild. NoOp: no-op. Git: ensures the content-root
    /// repo exists, creating a NESTED repo at CONTENT_DIR when it has no own `.git` (never advancing an ancestor
    /// checkout); idempotent.
    ///
    /// Why a distinct step from the lazy first-commit init: the startup `rebuild()` reads (`last_commits`)
    /// BEFORE any save commits, and `git -C workTree log` walks UP to an ancestor `.git` when CONTENT_DIR has
    /// none, so a forced-on content root with no own repo would either abort serve (plain dir, operational
    /// failure) or silently read the wrong ancestor repo. Creating the content-root repo here (after the lock
    /// validates DATA_DIR; never touch it before the lock) closes both holes.
    // hazard 11: Kotlin throws; its only caller, Application.kt:709-721, refuses serve with the failure's message.
    fn prepare(&self) -> Result<(), HistoryError>;

    /// Fails fast (with an operator-actionable message) when this provider cannot operate: for the Git adapter,
    /// when the `git` binary is absent. Run at startup BEFORE any commit can fire. The no-op adapter is always
    /// ready.
    // hazard 11: Kotlin throws; Application.kt:844-850 turns any failure into a refused root gate verdict
    // carrying the failure's message.
    fn gate_check(&self) -> Result<(), HistoryError>;

    /// The repo's current HEAD as a full object id, or `None` (no repo, no commits yet, a SHALLOW repo, any
    /// failure). The Git absence oracle brackets a pass between two reads of this and diffs the range;
    /// everything about it fails CLOSED, so an inconclusive answer is `None`, never a licence.
    fn current_head(&self) -> Option<String>;

    /// Whether `ancestor` is an ancestor of `descendant`. FALSE on ANY failure: an unknown sha, a non-zero exit.
    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool;

    /// The `.md` tree paths DELETED between commits `from` and `to` (renames NOT resolved: a rename is a `D` of
    /// its old path, refuted later by the witness that read it under its new name), or `None` on ANY failure (a
    /// diff we could not fully understand is not a smaller diff, and never "no deletions").
    // hazard 3: an IndexSet keeps the adapter's insertion order, as the Kotlin adapter's `mutableSetOf` does.
    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>>;

    /// The regular blob ids under `dirs` at HEAD, or `None` when the tree cannot be verified.
    // hazard 3: an IndexMap keeps the adapter's insertion order.
    fn head_blobs(&self, _dirs: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
        None
    }

    /// The object id Git would assign to `bytes` as a blob, or `None` when the format is unavailable.
    fn blob_id(&self, _bytes: &[u8]) -> Option<String> {
        None
    }
}

/// One path mutation included in a single history commit.
// hazard 14: Kotlin hand-writes `Put`'s equals and hashCode (`31 * path.hashCode() + bytes.contentHashCode()`,
// Int arithmetic that wraps) so the bytes compare by content rather than by array identity. The derives
// compare and hash the same fields by content; the hash number differs and nothing persists or orders by it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HistoryChange {
    Put { path: TreePath, bytes: Vec<u8> },
    Delete { path: TreePath },
}

impl HistoryChange {
    pub fn path(&self) -> &TreePath {
        match self {
            Self::Put { path, .. } | Self::Delete { path } => path,
        }
    }
}

/// The result of a backend commit attempt: `Committed` is durable, `NotCommitted` is a known refusal callers can
/// undo, and `Unknown` means reconciliation could not establish whether the commit landed.
// hazard 13: Kotlin's data-class equality compares a `cause` by identity. Nothing in main code compares
// outcomes (callers only check the variant), so no PartialEq is derived.
#[derive(Debug)]
pub enum CommitOutcome {
    Committed {
        sha: Option<String>,
        commit: Option<Commit>,
    },
    /// Kotlin holds any `Exception`: the discussion writer also files a failed provider lookup here
    /// (DiscussionWriter.kt:480), so the cause is not limited to [`HistoryError`].
    NotCommitted {
        cause: Box<dyn Error + Send + Sync + 'static>,
    },
    /// Kotlin holds any `Exception`, including whatever `commit_changes` threw (DiscussionWriter.kt:490).
    Unknown {
        cause: Box<dyn Error + Send + Sync + 'static>,
    },
}

/// One commit's recorded identity, timestamps and message (a read shape; the history layer owns its evolution).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Commit {
    pub sha: String,
    pub author: CommitIdentity,
    pub committer: CommitIdentity,
    pub author_time: OffsetDateTime,
    pub committer_time: OffsetDateTime,
    pub message: String,
}

/// A Git identity: a name and an email. The author/committer split is settable per [`HistoryProvider::commit`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommitIdentity {
    pub name: String,
    pub email: String,
}

/// A failed history call. Kotlin lets any exception out of the port and its consumers decide by type; these
/// variants keep the distinctions they make (RootLossClassifier.kt:63-69, IndexSourceReader.kt:52-63): a
/// [`HistoryCommandException`] or an IO failure is a root-loss candidate that is re-probed, and anything else
/// propagates unchanged. Folding them into one type would make the classifier the blanket catch it must not be.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error(transparent)]
    Command(HistoryCommandException),
    #[error(transparent)]
    Io(std::io::Error),
    /// Any other failure, such as the git adapter's startup gate refusal or an interruption.
    // D5: an interruption folds into this variant, and `From<HistoryError> for ServiceError` sends it to
    // `ServiceError::Internal`. Kotlin lets the git adapter's InterruptedException out of the port: GitExecutor.kt:561
    // and :589 rethrow it, and `waitFor` (:554) and `Thread.sleep` (:565, :597) raise it. Those sites were checked; the
    // list is not claimed complete.
    #[error(transparent)]
    Other(Box<dyn Error + Send + Sync + 'static>),
}

/// A history BACKEND operation failed (ADR-0006's fail-loud rule): the PORT's operational failure type.
///
/// It lives here, in the domain, rather than in the git adapter for one concrete reason: a DOMAIN consumer has
/// to be able to CATCH it, and the index builder's root-loss classifier is exactly such a consumer. Every history
/// call is rooted at a work tree, so a work tree that has VANISHED makes the backend exit non-zero and raise
/// this: it is the carrier a lost root produces out of the history collaborator, the way an IO error is the
/// carrier it produces out of the content store. A classifier that could not see it would let a vanished root
/// escape unmarked and keep serving its carried content.
///
/// Kotlin makes this an open class that the git adapter subclasses (its command failure, and the narrower
/// unknown-revision failure the diff route maps to 404). Rust has no subclassing, so the adapter passes its own
/// error as the `source` and a consumer that needs the narrower type downcasts the source.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct HistoryCommandException {
    message: String,
    #[source]
    source: Option<Box<dyn Error + Send + Sync + 'static>>,
}

impl HistoryCommandException {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source: None,
        }
    }

    /// The adapter-specific failure this one stands for, kept as the `source`.
    pub fn with_source(
        message: impl Into<String>,
        source: impl Into<Box<dyn Error + Send + Sync + 'static>>,
    ) -> Self {
        Self {
            message: message.into(),
            source: Some(source.into()),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, RandomState};

    #[test]
    fn put_history_changes_compare_byte_content() {
        let path = TreePath::require("docs/page.md").unwrap();
        let bytes = b"same\n".to_vec();
        let first = HistoryChange::Put {
            path: path.clone(),
            bytes: bytes.clone(),
        };
        // A separate buffer with the same content, as Kotlin's `bytes.copyOf()`.
        let second = HistoryChange::Put { path, bytes };

        assert_eq!(first, second);
        let hasher = RandomState::new();
        assert_eq!(hasher.hash_one(&first), hasher.hash_one(&second));
    }

    // Not in the Kotlin suite: these pin the shapes that replace subclassing and the default methods.

    #[test]
    fn a_command_failure_shows_its_message_and_keeps_the_adapter_failure_as_its_source() {
        #[derive(Debug, thiserror::Error)]
        #[error("adapter detail")]
        struct UnknownRevision;

        let failure = HistoryError::Command(HistoryCommandException::with_source(
            "git diff a..b failed (exit 128): bad revision",
            UnknownRevision,
        ));
        assert_eq!(
            failure.to_string(),
            "git diff a..b failed (exit 128): bad revision"
        );
        let HistoryError::Command(command) = &failure else {
            panic!("expected the Command variant");
        };
        assert_eq!(
            command.message(),
            "git diff a..b failed (exit 128): bad revision"
        );
        let source = command.source().expect("the adapter failure is kept");
        assert!(source.downcast_ref::<UnknownRevision>().is_some());
        assert!(HistoryCommandException::new("plain").source().is_none());
    }

    #[test]
    fn a_change_answers_its_path_and_the_default_head_reads_are_unverifiable() {
        struct Minimal;
        impl HistoryProvider for Minimal {
            fn enabled(&self) -> bool {
                false
            }
            fn commit(
                &self,
                _: &TreePath,
                _: &[u8],
                _: Option<&CommitIdentity>,
                _: Option<&CommitIdentity>,
            ) -> Result<Option<Commit>, HistoryError> {
                Ok(None)
            }
            fn commit_changes(
                &self,
                _: &[HistoryChange],
                _: &str,
                _: &CommitIdentity,
                _: &CommitIdentity,
            ) -> Result<CommitOutcome, HistoryError> {
                Ok(CommitOutcome::Committed {
                    sha: None,
                    commit: None,
                })
            }
            fn last_commits(
                &self,
                _: &[TreePath],
            ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
                Ok(IndexMap::new())
            }
            fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
                Ok(Vec::new())
            }
            fn diff(
                &self,
                from: &str,
                to: &str,
                path: &TreePath,
            ) -> Result<FileDiff, HistoryError> {
                Ok(FileDiff {
                    from: from.to_owned(),
                    to: to.to_owned(),
                    path: path.clone(),
                    unified_diff: String::new(),
                })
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
            fn is_ancestor(&self, _: &str, _: &str) -> bool {
                false
            }
            fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
                None
            }
        }

        let path = TreePath::require("docs/page.md").unwrap();
        assert_eq!(HistoryChange::Delete { path: path.clone() }.path(), &path);
        let provider: &dyn HistoryProvider = &Minimal;
        assert_eq!(provider.head_blobs(std::slice::from_ref(&path)), None);
        assert_eq!(provider.blob_id(b"x"), None);
    }
}
