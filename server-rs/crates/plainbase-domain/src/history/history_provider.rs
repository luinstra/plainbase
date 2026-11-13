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
    // The write pipeline's commit hook contains failures as WrittenButUnindexed with the error message,
    // retaining the dirty mark. Boot reconciliation marks a vanished root, logs the failure and leaves
    // the page dirty.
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
    // Failures outside reconciliation, such as acquiring the repository write monitor or validating an
    // internal value, still need an error channel. DiscussionWriter maps them to CommitOutcome::Unknown.
    // DiscussionBoot logs a per-root warning and enters sync with the message, propagating only interruption.
    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError>;

    /// The last commit that touched each of `paths`, batched into one read (never one query per path).
    // Preserve adapter insertion order. IndexSourceReader re-probes root availability on command or IO
    // failures and propagates other failures unchanged.
    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError>;

    /// The commit history of `path`, newest first, capped at `limit` when given.
    // IndexBuilder and GuardedReadFacade use RootLossClassifier::guarding: command and IO failures become
    // RootUnavailable only when a fresh probe finds the root gone; other failures propagate unchanged.
    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError>;

    /// The unified diff of `path` between commits `from` and `to`.
    // GuardedReadFacade uses RootLossClassifier::guarding. History routes map unknown revisions to 404,
    // so that failure must stay recoverable from the Command variant's source.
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
    // Application startup refuses to serve on failure and includes the error message.
    fn prepare(&self) -> Result<(), HistoryError>;

    /// Fails fast (with an operator-actionable message) when this provider cannot operate: for the Git adapter,
    /// when the `git` binary is absent. Run at startup BEFORE any commit can fire. The no-op adapter is always
    /// ready.
    // Application startup turns failures into a refused root gate verdict carrying the error message.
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
    // An IndexSet keeps the adapter's insertion order, as the Kotlin adapter's `mutableSetOf` does.
    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>>;

    /// The regular blob ids under `dirs` at HEAD, or `None` when the tree cannot be verified.
    // An IndexMap keeps the adapter's insertion order.
    fn head_blobs(&self, _dirs: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
        None
    }

    /// The object id Git would assign to `bytes` as a blob, or `None` when the format is unavailable.
    fn blob_id(&self, _bytes: &[u8]) -> Option<String> {
        None
    }
}

/// One path mutation included in a single history commit.
// Put compares and hashes the path and bytes by content. The JVM server does the same with a wrapping
// 32-bit hash; Rust's hash value differs and must never be persisted or used for ordering.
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
// Causes have identity equality in the JVM server. Callers only check the outcome variant, so PartialEq
// is unnecessary.
#[derive(Debug)]
pub enum CommitOutcome {
    Committed {
        sha: Option<String>,
        commit: Option<Commit>,
    },
    /// Also carries failed provider lookups from the discussion writer, so the cause is not limited to [`HistoryError`].
    NotCommitted {
        cause: Box<dyn Error + Send + Sync + 'static>,
    },
    /// Carries any failure from commit_changes that the discussion writer cannot reconcile.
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

/// A failed history call. Consumers distinguish command and IO failures, which trigger a root-loss re-probe,
/// from other failures, which propagate unchanged. Combining them would turn root-loss classification into
/// an indiscriminate catch-all.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error(transparent)]
    Command(HistoryCommandException),
    #[error(transparent)]
    Io(std::io::Error),
    /// Any other failure, such as the git adapter's startup gate refusal.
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
