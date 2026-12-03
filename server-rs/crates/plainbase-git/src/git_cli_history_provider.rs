//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/GitCliHistoryProvider.kt`.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryCommandException,
    HistoryError, HistoryProvider,
};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, PrimitiveDateTime, UtcDateTime};
use uuid::Uuid;

use crate::{GitExecutor, GitPlumbing, GitRepoLocks, GitResult, native_root_guard_failure};

/// The repo-relative path to STAGE in git for a [`TreePath`]: raw-on-disk-name-preserving, so a non-NFC on-disk file
/// is committed at its real path, not the NFC phantom `path.value()`. Injected as a function (loose coupling, like the
/// maintenance hook) so the provider never depends on a whole store; production wires the local store's
/// `resolve_repo_relative_path`, because staging git paths is a local-filesystem concern the content-store port does
/// not carry. It is fallible because object history resolves through callbacks that are armed after construction.
pub type RepoPathResolver = Arc<dyn Fn(&TreePath) -> Result<String, RepoPathError> + Send + Sync>;

/// The auto-maintenance dispatcher a real commit runs. Its failure or panic is logged and never fails the save.
pub type MaintenanceHook = Arc<dyn Fn() -> Result<(), Box<dyn Error + Send + Sync>> + Send + Sync>;

/// A repo path resolver that could not answer, such as object history whose callbacks are not armed yet. It carries
/// the resolver's message; `commit` returns it as [`HistoryError::Other`], and `commit_changes` answers
/// [`CommitOutcome::NotCommitted`] with that as the cause.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct RepoPathError {
    message: String,
}

impl RepoPathError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// A resolver failure is not a git command failure, so a root-loss check does not re-probe it.
impl From<RepoPathError> for HistoryError {
    fn from(failure: RepoPathError) -> Self {
        Self::Other(Box::new(failure))
    }
}

/// The Git-on adapter (ADR-0006): ONE new commit per save over the same working tree the content store serves, via
/// pure plumbing on a per-operation temp index, never porcelain `git commit`, never the live index. The recipe
/// (empirically verified on Git 2.54.0) is the only correct sequence.
///
/// `exec` is the hermetic chokepoint; `work_tree` is the content root the repo must be rooted EXACTLY at (so init
/// never advances an ancestor checkout when CONTENT_DIR sits inside one); `git_home` (created lazily at the first
/// commit) holds the isolated config home and the per-op temp indexes; `clock` feeds reproducible commit timestamps;
/// the maintenance hook runs auto-GC off the write-pipeline monitor (replaceable so tests stub or observe it).
pub struct GitCliHistoryProvider {
    exec: GitExecutor,
    work_tree: PathBuf,
    git_home: PathBuf,
    default_author: CommitIdentity,
    default_committer: CommitIdentity,
    clock: Arc<dyn compat::Clock>,
    repo_path: RepoPathResolver,
    maintenance: Option<MaintenanceHook>,
    /// The object-mode shared locks, whose `repo_write` keeps a concurrent bundle ship's `bundle create` from tearing a
    /// commit's ref mutation. `None` on LOCAL, where prepared history never passes one, so commits run unwrapped.
    repo_locks: Option<GitRepoLocks>,
    /// The operator EXPLICITLY claimed this root's existing repository (`history = native`, ADR-0011), so Plainbase is
    /// a GUEST in a repo it does not own, and two things follow, which is why this is ONE flag and not two that could
    /// drift apart:
    /// - it NEVER `git init`s. A missing `.git` is an operator error to REPORT, not a repo to mint. That binds the racy
    ///   commit-time belt call too, not just `prepare`: the belt is precisely where an init would slip through.
    /// - the startup gate runs the STRICT four-check guard and refuses the boot loudly on a linked worktree, a
    ///   submodule, or a `.git` that does not root exactly here.
    ///
    /// False for the grandfathered AUTO detection (which may init, and deliberately tolerates a `.git`-as-a-file
    /// worktree) and for the object-mode mirror, which Plainbase owns outright.
    claimed_repo: bool,
    /// True ONLY for the object-mode wiring, whose `.git` lives at the mirror root and is expected to be transiently
    /// MISSING or INCOMPLETE (a fresh boot, a crash mid-restore): the bundle DR's restore owns diagnosing and repairing
    /// that INSIDE the data-dir lock (delete and refetch). When true, the startup gate skips the repo-access probe
    /// entirely (never touches `.git`), so a pre-lock hard failure can never pre-empt the restore's self-heal. LOCAL
    /// mode (false) keeps the full access probe: a Docker uid-mismatch or dubious-ownership `.git` there has no
    /// self-heal path and must still fail loud at the gate.
    object_mode: bool,
    /// The repository's object format once a probe has read it. A failed probe is not cached, so a later blob id
    /// retries it.
    object_format: Mutex<Option<ObjectFormat>>,
}

impl fmt::Debug for GitCliHistoryProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitCliHistoryProvider")
            .field("exec", &self.exec)
            .field("work_tree", &self.work_tree)
            .field("git_home", &self.git_home)
            .field("default_author", &self.default_author)
            .field("default_committer", &self.default_committer)
            .field("repo_locks", &self.repo_locks)
            .field("claimed_repo", &self.claimed_repo)
            .field("object_mode", &self.object_mode)
            .finish_non_exhaustive()
    }
}

impl GitCliHistoryProvider {
    pub fn new(
        exec: GitExecutor,
        work_tree: impl Into<PathBuf>,
        git_home: impl Into<PathBuf>,
        default_author: CommitIdentity,
        default_committer: CommitIdentity,
        clock: Arc<dyn compat::Clock>,
    ) -> Self {
        Self {
            exec,
            work_tree: work_tree.into(),
            git_home: git_home.into(),
            default_author,
            default_committer,
            clock,
            repo_path: Arc::new(|path| Ok(path.value())),
            maintenance: None,
            repo_locks: None,
            claimed_repo: false,
            object_mode: false,
            object_format: Mutex::new(None),
        }
    }

    /// Replaces the default resolver, which stages the path's own value (tests and wiring without a store).
    pub fn with_repo_path(mut self, repo_path: RepoPathResolver) -> Self {
        self.repo_path = repo_path;
        self
    }

    /// Replaces the default dispatcher, which runs [`run_auto_maintenance`] inline.
    pub fn with_maintenance(mut self, maintenance: MaintenanceHook) -> Self {
        self.maintenance = Some(maintenance);
        self
    }

    /// Commits under the shared locks' `repo_write` (object mode).
    pub fn with_repo_write_lock(mut self, locks: GitRepoLocks) -> Self {
        self.repo_locks = Some(locks);
        self
    }

    #[doc(hidden)]
    pub fn repo_write_monitor(&self) -> Option<&Arc<Mutex<()>>> {
        self.repo_locks.as_ref().map(|locks| &locks.repo_write)
    }

    /// Marks the root's repository as claimed by the operator (`history = native`).
    pub fn with_claimed_repo(mut self, claimed: bool) -> Self {
        self.claimed_repo = claimed;
        self
    }

    /// Marks the provider as the object-mode mirror's, whose startup gate skips the repository access probe.
    pub fn with_object_mode(mut self, object_mode: bool) -> Self {
        self.object_mode = object_mode;
        self
    }

    /// Commits the exact `bytes` at `path` as ONE new commit and returns it; a re-commit of bytes HEAD already holds
    /// returns the existing HEAD commit. `None` identities mean the configured defaults.
    pub fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Commit, HistoryError> {
        self.ensure_repo()?;

        // The repo-relative path to stage: the RAW on-disk name, not the NFC `path.value()`, so the committed git path
        // matches the real file on a normalization-preserving filesystem. Resolved ONCE.
        let repo_relative_path =
            (self.repo_path)(path).map_err(|failure| HistoryError::Other(Box::new(failure)))?;

        // Capture the HEAD SHA and its fully-qualified ref in ONE git invocation so they cannot desync: `rev-parse HEAD
        // --symbolic-full-name HEAD` reads HEAD once and prints the object id on line 1 and the symbolic full name on
        // line 2 (`refs/heads/<branch>`, or literal `HEAD` when detached). Two separate reads let an external `git
        // checkout` to a same-tip branch slip between them, pairing the original tip with the NEW branch; then the CAS
        // would advance the wrong branch.
        let head = self.exec.run(
            &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"],
            &[],
            None,
            None,
        );
        let old_head = self.captured_head(&head)?;
        let old_head = old_head.as_deref();
        // The atomic command FAILS entirely on an unborn HEAD (rev-parse HEAD errors before printing the symbolic
        // name), so capture the branch ref separately there: `symbolic-ref HEAD` works on an unborn HEAD (no race to
        // lose: there is no commit yet to desync from). When born, parse the ref from the atomic result. `None` means
        // detached.
        let branch_ref = match old_head {
            None => Some(self.unborn_branch_ref()?),
            Some(old_head) => parse_head_ref(&head, Some(old_head)),
        };
        let branch_ref = branch_ref.as_deref();

        let index = TempIndex::new(&self.git_home)?;
        let index_env = index.env();
        // The ref-mutating span (seed, stage, write-tree, commit-tree, update-ref) runs under the shared write lock, so
        // a concurrent bundle ship's `bundle create --all` (which reads refs) can never observe a torn ref update.
        // Declared after the temp index, so the lock is released before the index is deleted.
        let _repo_write = self.lock_repo_write();

        // Seed the temp index UNIFORMLY, never "skip read-tree" (a pre-created empty file is not a valid index, so
        // update-index fails `index file smaller than expected`). Seed from the CAPTURED old head, never live `HEAD`:
        // if the user `git checkout`s another branch between the capture and here, a `read-tree HEAD` would import THAT
        // branch's tree, then we'd commit it onto the captured branch: history corruption. Pinning to the old head keeps
        // the whole op on one snapshot.
        // Then stage the EXACT hook bytes from stdin (filter-free; no --path, so no attribute lookup fires at all: clean
        // filters, LFS and working-tree-encoding are mooted by construction). Both steps funnel through the single
        // plumbing chokepoint the bundle DR's boot reconcile also uses, and the byte-fidelity tests guard both call
        // sites against drift.
        GitPlumbing::seed_index(&self.exec, &index_env, old_head)?;
        let blob_sha = GitPlumbing::stage_blob(&self.exec, &index_env, &repo_relative_path, bytes)?;

        // Write the tree; idempotency oracle: if it equals the CAPTURED base's tree (born only), this save's bytes
        // already are the old head: no-op, return the existing commit (makes recovery re-commits free). Compare against
        // `<old head>^{tree}`, never live `HEAD^{tree}`: the same snapshot-pinning as the seed, so a mid-op branch switch
        // cannot skew the compare.
        let new_tree = GitPlumbing::write_tree(&self.exec, &index_env)?;
        if let Some(old_head) = old_head {
            let base_tree = format!("{old_head}^{{tree}}");
            let base_tree = sha_if_ok(&self.exec.run(&["rev-parse", &base_tree], &[], None, None));
            if base_tree.as_deref() == Some(new_tree.as_str()) {
                // A clean no-op only if HEAD is STILL the captured base (mirrors the update-ref CAS philosophy): the tree
                // compare is against the STALE old head, so if an external actor advanced HEAD after the capture (e.g.
                // committed a different version of this path), a bare "no-op success" would let the write pipeline
                // clear the dirty row and SILENTLY DROP the user's save relative to the new tip. Re-read HEAD; if it
                // moved, fail so the page stays dirty and reconcile retries against the fresh tip (where the bytes are
                // a real diff).
                let current_head = sha_if_ok(&self.exec.run(
                    &["rev-parse", "--verify", "HEAD"],
                    &[],
                    None,
                    None,
                ));
                if current_head.as_deref() != Some(old_head) {
                    return Err(GitError::Command {
                        step: "no-op race".to_owned(),
                        exit_code: -1,
                        stderr: format!(
                            "HEAD advanced from {old_head} to {} during the save; not a clean no-op",
                            or_null(current_head.as_deref())
                        ),
                    }
                    .into());
                }
                tracing::debug!(
                    "commit of {} is a no-op (tree unchanged); returning existing HEAD",
                    path.value()
                );
                // Repair the live index here too (crash-then-reconcile hits this path: HEAD already has the bytes, so
                // no new commit, but the live index still shows the page deleted or modified until we stage it). Same
                // guards as the real-commit path; the expected HEAD is the captured base.
                self.sync_live_index(branch_ref, old_head, &blob_sha, &repo_relative_path);
                return self.show(old_head);
            }
        }

        // commit-tree with the identity env; the new SHA is commit-tree's OWN stdout, never a post-update-ref
        // `rev-parse HEAD` (a concurrent external commit would yield the wrong SHA).
        let identity_env = GitPlumbing::identity_env(
            author.unwrap_or(&self.default_author),
            committer.unwrap_or(&self.default_committer),
            self.clock.now(),
        );
        let new_commit = GitPlumbing::commit_tree(
            &self.exec,
            &index_env,
            &new_tree,
            old_head,
            &identity_env,
            &commit_message(&repo_relative_path),
        )?;

        // update-ref with an old-value CAS: a HEAD that moved out-of-band since the capture fails here (the write
        // pipeline leaves the page dirty) rather than overwriting a concurrent commit. The target is the branch ref
        // captured with HEAD, not a fresh symbolic-ref read.
        let expected_old = match old_head {
            Some(old_head) => old_head.to_owned(),
            None => self.zero_oid(),
        };
        or_throw(
            GitPlumbing::update_ref(&self.exec, branch_ref, &new_commit, &expected_old),
            "update-ref",
        )?;

        // Porcelain parity: the staging ran under the per-op temp index, so the LIVE .git/index is untouched, and
        // leaving the saved path stale (absent on a fresh repo) means an external `git status` shows a phantom
        // deletion. Surgically stage ONLY the just-committed blob into the live index (NOT `read-tree HEAD`, which would
        // wipe the user's unrelated staged work). The working tree already matches (the content store wrote the bytes),
        // so `git status` for the saved path is then clean. Best-effort, NON-FATAL (the commit already landed); skipped
        // if HEAD switched branches or advanced past our commit: the expected HEAD is the commit we just created.
        self.sync_live_index(branch_ref, &new_commit, &blob_sha, &repo_relative_path);

        // Hydrate from the SHA we created, keyed on that SHA.
        let commit = self.show(&new_commit)?;

        // Best-effort auto-maintenance OFF the write-pipeline monitor, non-fatal: plumbing skips the auto-GC porcelain
        // runs, so loose objects would grow unbounded without this. Only reached on a REAL commit (the no-op branch above
        // returns early), so every non-no-op commit arms exactly one maintenance or ship dispatch. It runs under the
        // write lock, which is not re-entrant, so the hook must never take `repo_write` itself.
        self.dispatch_maintenance();
        Ok(commit)
    }

    /// Commits a group of discussion file changes as ONE commit, and never fails the call: a failure before the ref update
    /// is [`CommitOutcome::NotCommitted`]. A ref update that fails or cannot be confirmed (a non-zero exit, a timeout that
    /// may still have landed) is reconciled by re-reading the ref and checking ancestry: the commit landed when the ref
    /// names it or a descendant ([`CommitOutcome::Committed`]), it did not when the ref provably names something else
    /// ([`CommitOutcome::NotCommitted`]), and anything that cannot tell is [`CommitOutcome::Unknown`]. Once the commit has
    /// landed, live-index sync, hydration and maintenance are best-effort and cannot change the outcome.
    ///
    /// A panic in a step takes that step's failure path: reported as uncertain, a landed commit would make the writer
    /// answer `discussion_commit_uncertain` and keep files the commit already recorded.
    #[must_use]
    pub fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> CommitOutcome {
        // The whole operation runs under the shared write lock (object mode). Declared before the temp index, so the
        // index is deleted before the lock is released.
        let _repo_write = self.lock_repo_write();
        let index = match TempIndex::new(&self.git_home) {
            Ok(index) => index,
            Err(failure) => {
                return CommitOutcome::NotCommitted {
                    cause: Box::new(failure),
                };
            }
        };
        let prepared = catch_unwind(AssertUnwindSafe(|| {
            self.prepare_discussion_commit(changes, message, author, committer, &index)
        }));
        let prepared = match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(failure)) => {
                return CommitOutcome::NotCommitted {
                    cause: Box::new(failure),
                };
            }
            Err(payload) => {
                return CommitOutcome::NotCommitted {
                    cause: panic_cause(&*payload, "discussion commit preparation panicked"),
                };
            }
        };
        let branch_ref = prepared.branch_ref.as_deref();
        let no_op = matches!(prepared.commit, PreparedCommit::NoOp(_));

        if no_op && message.starts_with("discussion: purge ") {
            for change in changes {
                if let HistoryChange::Delete { path } = change {
                    tracing::info!(
                        "purge removed uncommitted file {} ({message}); no audit commit was created",
                        path.value()
                    );
                }
            }
        }

        let committed_sha = match prepared.commit {
            PreparedCommit::NoOp(head) => head,
            PreparedCommit::New { sha, old_head } => {
                let updated = catch_unwind(AssertUnwindSafe(|| {
                    let expected_old = match &old_head {
                        Some(old_head) => old_head.clone(),
                        None => self.zero_oid(),
                    };
                    GitPlumbing::update_ref(&self.exec, branch_ref, &sha, &expected_old)
                }));
                let update_failure = match updated {
                    Ok(result) if result.ok() => None,
                    Ok(result) => Some(history_cause(GitError::Command {
                        step: "update-ref".to_owned(),
                        exit_code: result.exit_code,
                        stderr: result.stderr,
                    })),
                    Err(payload) => Some(panic_cause(&*payload, "update-ref panicked")),
                };
                if let Some(update_failure) = update_failure {
                    match self.reconcile_discussion_commit(branch_ref, &sha, update_failure) {
                        CommitOutcome::Committed { .. } => {}
                        not_landed => return not_landed,
                    }
                }
                sha
            }
        };

        for change in &prepared.staged {
            let synced = catch_unwind(AssertUnwindSafe(|| {
                self.sync_live_index_change(branch_ref, &committed_sha, change);
            }));
            if let Err(payload) = synced {
                tracing::warn!(
                    error = %panic_text(&*payload, "live-index sync panicked"),
                    "live-index sync after discussion commit {committed_sha} failed (commit already landed)"
                );
            }
        }
        let hydrated = match catch_unwind(AssertUnwindSafe(|| self.show(&committed_sha))) {
            Ok(Ok(commit)) => Some(commit),
            Ok(Err(failure)) => {
                tracing::warn!(
                    error = %compat::error_chain(&failure),
                    "commit {committed_sha} landed but could not be read back: {failure}"
                );
                None
            }
            Err(payload) => {
                let failure = panic_text(&*payload, "commit read-back panicked");
                tracing::warn!(
                    error = %failure,
                    "commit {committed_sha} landed but could not be read back: {failure}"
                );
                None
            }
        };
        // It runs under the write lock, which is not re-entrant, so the hook must never take `repo_write` itself.
        if !no_op {
            self.dispatch_maintenance();
        }
        CommitOutcome::Committed {
            sha: Some(committed_sha),
            commit: hydrated,
        }
    }

    /// Stages every change on the temp index, resolving each path just before it is staged, and writes the commit the
    /// ref update will publish, or finds that the changes leave HEAD as it is.
    fn prepare_discussion_commit(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
        index: &TempIndex,
    ) -> Result<PreparedDiscussionCommit, HistoryError> {
        self.ensure_repo()?;
        let head = self.exec.run(
            &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"],
            &[],
            None,
            None,
        );
        let old_head = self.captured_head(&head)?;
        let branch_ref = match old_head.as_deref() {
            None => Some(self.unborn_branch_ref()?),
            Some(old_head) => parse_head_ref(&head, Some(old_head)),
        };
        let index_env = index.env();
        GitPlumbing::seed_index(&self.exec, &index_env, old_head.as_deref())?;
        let staged = changes
            .iter()
            .map(|change| {
                let repo_relative_path = (self.repo_path)(change.path())
                    .map_err(|failure| HistoryError::Other(Box::new(failure)))?;
                Ok(match change {
                    HistoryChange::Put { bytes, .. } => {
                        let blob_sha = GitPlumbing::stage_blob(
                            &self.exec,
                            &index_env,
                            &repo_relative_path,
                            bytes,
                        )?;
                        StagedDiscussionChange::Put {
                            repo_relative_path,
                            blob_sha,
                        }
                    }
                    HistoryChange::Delete { .. } => {
                        GitPlumbing::remove_from_index(
                            &self.exec,
                            &index_env,
                            &repo_relative_path,
                        )?;
                        StagedDiscussionChange::Delete { repo_relative_path }
                    }
                })
            })
            .collect::<Result<Vec<_>, HistoryError>>()?;
        let new_tree = GitPlumbing::write_tree(&self.exec, &index_env)?;
        let commit = match old_head {
            Some(old_head) if self.is_discussion_commit_no_op(&old_head, &new_tree)? => {
                PreparedCommit::NoOp(old_head)
            }
            old_head => {
                let identity_env = GitPlumbing::identity_env(author, committer, self.clock.now());
                let sha = GitPlumbing::commit_tree(
                    &self.exec,
                    &index_env,
                    &new_tree,
                    old_head.as_deref(),
                    &identity_env,
                    message,
                )?;
                PreparedCommit::New { sha, old_head }
            }
        };
        Ok(PreparedDiscussionCommit {
            branch_ref,
            staged,
            commit,
        })
    }

    /// Whether the written tree is the captured head's tree while HEAD still names that head. The same tree under a HEAD
    /// that moved, vanished or cannot be read is a failure, never a no-op: the changes may be a real diff against the new
    /// tip, and a reported no-op would let the writer treat them as recorded.
    fn is_discussion_commit_no_op(&self, old_head: &str, new_tree: &str) -> Result<bool, GitError> {
        let base_tree = format!("{old_head}^{{tree}}");
        let base_tree = sha_if_ok(&self.exec.run(&["rev-parse", &base_tree], &[], None, None));
        if base_tree.as_deref() != Some(new_tree) {
            return Ok(false);
        }
        match self.read_ref("HEAD", false) {
            RefRead::Resolved(current) if current == old_head => Ok(true),
            RefRead::Resolved(current) => Err(discussion_no_op_race(
                format!("HEAD advanced from {old_head} to {current} during the discussion commit"),
                0,
            )),
            RefRead::Absent => Err(discussion_no_op_race(
                format!("HEAD became absent from {old_head} during the discussion commit"),
                1,
            )),
            RefRead::Failed(failure) => Err(failure),
        }
    }

    /// The newest commit touching each requested path, batched into as few `git log` walks as the argv budget allows
    /// (never one query per path): each walk runs `--name-only` over a BATCH of paths, newest to oldest along
    /// first-parent history, recording the first commit seen to touch each still-unresolved path in that batch and
    /// stopping once the batch is resolved. A path with no commit is simply absent. The keys are the requested
    /// [`TreePath`]s; the on-disk repo path (raw-name-preserving) bridges a `git log` filename to the [`TreePath`] the
    /// caller asked for. Unborn HEAD or an empty repo gives an empty map.
    ///
    /// Why BATCH and not one walk: the index rebuild passes the WHOLE corpus, so a single `git log ... -- <every page
    /// path>` puts every path on argv and a large content tree blows the OS `ARG_MAX` (`Argument list too long`, and
    /// Git-mode startup or rescan dies). Git 2.54.x `git log` does NOT accept `--pathspec-from-file` (empirically
    /// verified: `fatal: unrecognized argument`), so the pathspecs cannot move to stdin; instead each invocation caps
    /// its total pathspec bytes at [`MAX_PATHSPEC_BYTES_PER_BATCH`], far under any `ARG_MAX`. The result is
    /// O(ceil(N / batch)) processes, independent of per-PAGE count for normal trees (a few thousand `.md` paths fit in
    /// one batch); the "never one query per path" intent stands. Each batch's paths are disjoint, so per-batch walks
    /// resolve independently and the merged map is exactly the single-walk result.
    pub fn last_commits(
        &self,
        paths: &[TreePath],
    ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        if paths.is_empty() {
            return Ok(IndexMap::new());
        }
        // A repeated repo path keeps its first position and its last requested path.
        let mut by_repo_path = IndexMap::new();
        for path in paths {
            by_repo_path.insert((self.repo_path)(path)?, path.clone());
        }
        let format = format!("--format={LOG_FORMAT}");
        let mut resolved = IndexMap::new();
        for batch in batch_pathspecs(by_repo_path.keys()) {
            let mut args = vec!["log", "-z"];
            args.extend(FIRST_PARENT);
            args.extend(["--name-only", format.as_str(), "--"]);
            args.extend(&batch);
            let result = self.exec.run(&args, &[], None, None);
            if !result.ok() {
                no_history_or_failure(result, "lastCommits")?;
                return Ok(IndexMap::new());
            }
            // Signed: a filename from another batch can match a directory pathspec in this one, and a count below zero
            // never ends the walk early.
            let mut pending_in_batch = batch.len() as i64;
            for (commit, files) in parse_log_with_names(&result.stdout_text())? {
                for file in files {
                    let Some(touched) = by_repo_path.get(file) else {
                        continue;
                    };
                    if !resolved.contains_key(touched) {
                        resolved.insert(touched.clone(), commit.clone());
                        pending_in_batch -= 1;
                    }
                }
                // Parse-only early exit: git has ALREADY produced the full walk (the executor buffers all of stdout
                // before we parse), so this stops iterating parsed records; it does NOT truncate git's walk. The full
                // read is intentional: an old, infrequently-touched page's last commit may be deep in history, so the
                // walk cannot be safely capped without missing it.
                if pending_in_batch == 0 {
                    break;
                }
            }
        }
        Ok(resolved)
    }

    /// The commit history of `path`, newest first (along first-parent history), capped at `limit` when given.
    pub fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        let repo_path = (self.repo_path)(path)?;
        let max_count = limit.map(|limit| format!("--max-count={limit}"));
        let format = format!("--format={LOG_FORMAT}");
        let mut args = vec!["log", "-z"];
        args.extend(FIRST_PARENT);
        args.extend(max_count.as_deref());
        args.extend([format.as_str(), "--", repo_path.as_str()]);
        let result = self.exec.run(&args, &[], None, None);
        if !result.ok() {
            no_history_or_failure(result, "log")?;
            return Ok(Vec::new());
        }
        Ok(chunk_fields(&result.stdout_text())?)
    }

    /// The unified diff of `path` between commits `from` and `to`. A ref that does not resolve is
    /// [`GitError::UnknownRevision`] inside the command failure, which the history routes answer with 404; every other
    /// failed diff is a plain command failure, answered with 500.
    pub fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        let repo_path = (self.repo_path)(path)?;
        // `--no-ext-diff --no-textconv` (before the refs) disarm a repo-local `diff.external`, custom diff driver or
        // `textconv` from `.git/config` or `.gitattributes`: otherwise hitting the diff read path would run that helper
        // as the server user (the read-path analog of the commit path's hostile-`.gitattributes` paranoia: arbitrary
        // command execution from attacker-controlled repo config).
        let result = self.exec.run(
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                from,
                to,
                "--",
                &repo_path,
            ],
            &[],
            None,
            None,
        );
        let step = format!("diff {from}..{to}");
        // A bad or unknown ref is a CLIENT error the route maps to 404: distinguish it from an OPERATIONAL failure
        // (timeout, corrupt or inaccessible repo, unsupported flag) by git's bad-object stderr signature, and let every
        // OTHER non-zero exit propagate as a command failure (a 500 via the route's default error path). Collapsing
        // operational failures to 404 would hide them as "no diff".
        if !result.ok() && is_unknown_revision(&result) {
            return Err(GitError::UnknownRevision {
                step,
                exit_code: result.exit_code,
                stderr: result.stderr,
            }
            .into());
        }
        let result = or_throw(result, &step)?;
        Ok(FileDiff {
            from: from.to_owned(),
            to: to.to_owned(),
            path: path.clone(),
            unified_diff: result.stdout_text(),
        })
    }

    /// The git absence oracle's HEAD read, fail-closed at every step. A SHALLOW repo is disabled OUTRIGHT: its history
    /// is truncated, so a `checkpoint..HEAD` range could miss the very commit that deleted a page. The gate is STRICT:
    /// proceed ONLY when the shallow probe ran ok AND printed exactly `false`; `true`, a failed probe, or garbage all
    /// return `None`, because "I do not know whether this repo is shallow" is never a licence to trust a range from it.
    /// Then `rev-parse HEAD`; a non-ok exit or no sha (unborn HEAD, empty repo) is `None`. Both reads carry
    /// `-c core.useReplaceRefs=false` so a hostile replace ref cannot rewrite what HEAD resolves to.
    #[must_use]
    pub fn current_head(&self) -> Option<String> {
        let shallow = self.exec.run(
            &[
                NO_REPLACE_REFS.as_slice(),
                &["rev-parse", "--is-shallow-repository"],
            ]
            .concat(),
            &[],
            None,
            None,
        );
        if !shallow.ok() || compat::trim(&shallow.stdout_text()) != "false" {
            return None;
        }
        let head = self.exec.run(
            &[NO_REPLACE_REFS.as_slice(), &["rev-parse", "HEAD"]].concat(),
            &[],
            None,
            None,
        );
        sha_if_ok(&head)
    }

    /// Whether `ancestor` is an ancestor of `descendant`, via `merge-base --is-ancestor`: exit 0 is the ONLY true. Exit
    /// 1 is "not an ancestor"; exit 128 (unknown object) and every other non-zero (a missing binary comes back exit -1
    /// from the executor) collapse to false, so every failure is "no". A shallow repo never reaches here, because
    /// [`Self::current_head`] already answered `None` for it. `-c core.useReplaceRefs=false` seals the ancestry check
    /// against a replace ref that grafts an unrelated parent.
    #[must_use]
    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        self.exec
            .run(
                &[
                    NO_REPLACE_REFS.as_slice(),
                    &["merge-base", "--is-ancestor", ancestor, descendant],
                ]
                .concat(),
                &[],
                None,
                None,
            )
            .ok()
    }

    /// The `.md` tree paths DELETED across `from..to`, or `None` on ANY failure. `--no-renames` is DELIBERATE: a rename
    /// surfaces as `D old` + `A new`, and the `D` becomes a proof candidate that the pass's own witness (which read the
    /// file under its new name) refutes in the apply transaction; rename safety comes from the refutation, never from
    /// git's similarity-scored rename heuristic. `--no-ext-diff --no-textconv` disarm a hostile repo-local
    /// `diff.external` or `textconv` (the command-execution class caught on the diff route); `--relative` (with the
    /// executor's `-C <work tree>`) scopes and filters paths to the content root in one flag;
    /// `-c core.useReplaceRefs=false` seals the range against a replace ref. The page filter lives HERE (the absence
    /// proof's mint re-checks defensively); any record the pure parser cannot frame or convert fails the whole diff.
    #[must_use]
    pub fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        let result = self.exec.run(
            &[
                NO_REPLACE_REFS.as_slice(),
                &[
                    "diff",
                    "--name-status",
                    "-z",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--relative",
                    from,
                    to,
                ],
            ]
            .concat(),
            &[],
            None,
            None,
        );
        if !result.ok() {
            return None;
        }
        let records = parse_name_status_records(&result.stdout)?;
        Some(
            records
                .into_iter()
                .filter(|record| record.status == "D" && record.path.name().ends_with(".md"))
                .map(|record| record.path)
                .collect(),
        )
    }

    /// The regular blob ids under `dirs` at HEAD, or `None` when the tree cannot be verified. An unborn HEAD is a
    /// verified empty tree.
    ///
    /// Every dir resolves before Git runs, and a resolver that fails or panics answers `None`: discussion boot then
    /// keeps its tombstones and skips reconciliation instead of trusting a listing it could not scope.
    #[must_use]
    pub fn head_blobs(&self, dirs: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
        if dirs.is_empty() {
            return Some(IndexMap::new());
        }
        let repo_paths = catch_unwind(AssertUnwindSafe(|| {
            dirs.iter()
                .map(|dir| (self.repo_path)(dir))
                .collect::<Result<Vec<_>, _>>()
        }))
        .ok()?
        .ok()?;
        let mut args = [
            NO_REPLACE_REFS.as_slice(),
            &["ls-tree", "-r", "-z", "--full-tree", "HEAD", "--"],
        ]
        .concat();
        args.extend(repo_paths.iter().map(String::as_str));
        let result = self.exec.run(&args, &[], None, None);
        if result.ok() {
            return parse_head_blobs(&result.stdout);
        }

        // `ls-tree HEAD` fails on an unborn HEAD. The tree is verifiably empty only when HEAD names a branch that does
        // not exist yet.
        let branch = self
            .exec
            .run(&["symbolic-ref", "-q", "HEAD"], &[], None, None);
        let text = branch.stdout_text();
        let branch_name = compat::trim(&text);
        let names_a_branch = branch_name
            .strip_prefix("refs/heads/")
            .is_some_and(|name| !name.is_empty());
        if !branch.ok() || !names_a_branch {
            return None;
        }
        let refs = self.exec.run(
            &["for-each-ref", "--format=%(refname)", branch_name],
            &[],
            None,
            None,
        );
        if !refs.ok() || !refs.stdout.is_empty() {
            return None;
        }
        Some(IndexMap::new())
    }

    /// The object id Git would assign to `bytes` as a blob in this repository's object format, or `None` when the
    /// format cannot be read or is neither sha1 nor sha256.
    #[must_use]
    pub fn blob_id(&self, bytes: &[u8]) -> Option<String> {
        let header = format!("blob {}\0", bytes.len());
        Some(match self.object_format()? {
            ObjectFormat::Sha1 => hex_digest::<Sha1>(header.as_bytes(), bytes),
            ObjectFormat::Sha256 => hex_digest::<Sha256>(header.as_bytes(), bytes),
        })
    }

    /// The repository's object format, probed once it is first needed and cached only once a probe succeeds.
    fn object_format(&self) -> Option<ObjectFormat> {
        let mut cache = self
            .object_format
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(format) = *cache {
            return Some(format);
        }
        let result = self.exec.run(
            &[
                NO_REPLACE_REFS.as_slice(),
                &["rev-parse", "--show-object-format"],
            ]
            .concat(),
            &[],
            None,
            None,
        );
        let text = result.stdout_text();
        let format = match compat::trim(&text) {
            "sha1" if result.ok() => Some(ObjectFormat::Sha1),
            "sha256" if result.ok() => Some(ObjectFormat::Sha256),
            _ => None,
        };
        *cache = format;
        format
    }

    /// Readies the content-root repo at startup: a NESTED `git init` at the work tree when it has no own `.git`, never
    /// advancing an ancestor checkout (the `.git` existence guard in `ensure_repo`). Called AFTER the data-dir lock and
    /// BEFORE the first rebuild's `last_commits` read, so a forced-on content root never aborts serve (plain dir, an
    /// operational failure) nor reads the wrong ancestor repo. Idempotent: `commit` still ensures the repo too
    /// (harmless belt-and-suspenders).
    pub fn prepare(&self) -> Result<(), HistoryError> {
        // A CLAIMED root's repo already exists (the startup gate refused the boot otherwise), and creating one is exactly
        // what this provider may not do, so prepare readies the git-home and nothing else.
        if self.claimed_repo {
            return self.create_git_home();
        }
        self.ensure_repo()
    }

    /// Fails fast, with an operator-actionable [`GitError::Unavailable`], when this provider cannot operate: the `git`
    /// binary is missing, older than the read path's floor or unidentifiable, the existing repository cannot be opened,
    /// or a claimed repository fails the strict guard. Run at startup BEFORE any commit can fire.
    pub fn gate_check(&self) -> Result<(), HistoryError> {
        // The `--version` probe never runs with `-C <work tree>`, so this passes even when the object-mode mirror
        // directory does not exist yet (the gate runs before the data-dir lock, before hydration creates it).
        let version = self.exec.version_probe();
        require_git_available(&version)?;
        require_supported_version(&version)?;
        self.require_repository_access()?;
        self.require_claimed_repository()?;
        Ok(())
    }

    fn require_repository_access(&self) -> Result<(), GitError> {
        // The binary is present, but `--version` never opens the worktree. When a repo IS present, validate ACCESS to it
        // so an inaccessible repo (Docker uid-mismatch `fatal: detected dubious ownership`, permissions, a corrupt
        // `.git`) aborts at startup, BEFORE any save writes content and then errors in the hook, leaving the page dirty.
        // Skip when `.git` is absent (force-on; the repo is created at the first commit, so there is nothing to validate
        // yet).
        //
        // Object mode skips this probe ENTIRELY. A missing OR present-but-INCOMPLETE mirror `.git` (a fresh boot, or a
        // killed mid-init or mid-restore) is expected transient state on that path: `rev-parse --is-inside-work-tree`
        // fails loud on an incomplete `.git` (empirically verified: exit 128, "fatal: not a git repository"), and
        // running it before the data-dir lock would hard-fail the gate before the bundle DR's restore (which runs after
        // the lock) ever gets the chance to delete and rebuild it, defeating the whole self-heal path. Object-mode
        // `.git` completeness and repair is entirely the restore's job; LOCAL mode keeps this probe.
        if self.object_mode || !self.work_tree.join(".git").exists() {
            return Ok(());
        }
        let access = self
            .exec
            .run(&["rev-parse", "--is-inside-work-tree"], &[], None, None);
        if access.ok() && compat::trim(&access.stdout_text()) == "true" {
            return Ok(());
        }
        let work_tree = self.work_tree.display();
        Err(GitError::Unavailable(format!(
            "Git mode is on but the repository at {work_tree} is not accessible ({}). Plainbase runs git with a hermetic \
             config (global/system config nulled), so `safe.directory` cannot fix this \u{2014} instead change \
             ownership so the server process's user owns {work_tree} (clears git's dubious-ownership check; the usual \
             cause is a container/host UID mismatch), or set PLAINBASE_GIT_ENABLED=false to run without history.",
            stderr_or_exit(&access)
        )))
    }

    fn require_claimed_repository(&self) -> Result<(), GitError> {
        // The strict guard, for a root whose repo the operator CLAIMED. It runs after the shared version and access
        // probes above, so it can assume a working git; it refuses the boot loudly rather than degrading, because a
        // root that silently commits into the WRONG repository is worse than one that will not start.
        if !self.claimed_repo {
            return Ok(());
        }
        match native_root_guard_failure(&self.exec, &self.work_tree) {
            Some(failure) => Err(GitError::Unavailable(failure)),
            None => Ok(()),
        }
    }

    /// Kotlin's `Files.createDirectories` names the path in its failure, so a refusal says which git-home failed.
    fn create_git_home(&self) -> Result<(), HistoryError> {
        fs::create_dir_all(&self.git_home).map_err(|error| {
            HistoryError::Io(io::Error::new(
                error.kind(),
                format!("{}: {error}", self.git_home.display()),
            ))
        })
    }

    /// Ensures a repo rooted EXACTLY at the work tree and the git-home (the temp-index parent) are present (lazy, at the
    /// first commit). The check is whether `<work tree>/.git` exists, NOT `rev-parse --is-inside-work-tree`: when
    /// CONTENT_DIR is a SUBDIRECTORY of an outer checkout, rev-parse walks up to the ancestor `.git` and reports "true",
    /// so the plumbing would silently advance the surrounding repo. The existence check catches both a real `.git` dir
    /// and a `.git`-as-a-file linked worktree; its absence means we `git init` a nested repo at CONTENT_DIR (`-C <work
    /// tree>` then uses CONTENT_DIR/.git).
    fn ensure_repo(&self) -> Result<(), HistoryError> {
        self.create_git_home()?;
        if self.work_tree.join(".git").exists() {
            return Ok(());
        }
        // Plainbase must NEVER `git init` a repo it does not own (ADR-0011). A claimed root's missing `.git` is an
        // operator error to REPORT, and this binds the commit-time belt call, not just `prepare`.
        if self.claimed_repo {
            return Err(GitError::Command {
                step: "history = native".to_owned(),
                exit_code: 1,
                stderr: format!(
                    "no git repository at {}. This root declares `history = native`, so Plainbase expects to find a \
                     repository it does not own and will never create one. Run `git init` there yourself, or set \
                     `history = off` for this root.",
                    self.work_tree.display()
                ),
            }
            .into());
        }
        or_throw(self.exec.run(&["init"], &[], None, None), "init")?;
        Ok(())
    }

    /// The all-zeros object id matching the repo's object format: 40 zeros for sha1, 64 for sha256.
    fn zero_oid(&self) -> String {
        let format = self
            .exec
            .run(&["rev-parse", "--show-object-format"], &[], None, None);
        let sha256 = format.ok() && compat::trim(&format.stdout_text()) == "sha256";
        "0".repeat(if sha256 {
            SHA256_HEX_LENGTH
        } else {
            SHA1_HEX_LENGTH
        })
    }

    /// Hydrates a [`Commit`] from a SHA via one `git show -s` read (the SHA is the key).
    fn show(&self, sha: &str) -> Result<Commit, HistoryError> {
        let format = format!("--format={SHOW_FORMAT}");
        let result = or_throw(
            self.exec
                .run(&["show", "-s", format.as_str(), sha], &[], None, None),
            "show -s",
        )?;
        let text = result.stdout_text();
        let fields: Vec<&str> = text
            .strip_suffix('\n')
            .unwrap_or(&text)
            .split('\0')
            .collect();
        Ok(commit_from(&fields)?)
    }

    /// Stages the just-committed blob into the live index, under the guards of [`Self::update_live_index`].
    fn sync_live_index(
        &self,
        captured_branch: Option<&str>,
        expected_head: &str,
        blob_sha: &str,
        repo_relative_path: &str,
    ) {
        // Stage the SAME raw repo-relative path the commit recipe used, never the NFC `TreePath` value.
        let cacheinfo = format!("100644,{blob_sha},{repo_relative_path}");
        self.update_live_index(
            captured_branch,
            expected_head,
            repo_relative_path,
            &["update-index", "--add", "--cacheinfo", &cacheinfo],
        );
    }

    /// Mirrors one committed discussion change into the live index: a put stages its blob, a delete removes the path
    /// from the index only, never from the working tree.
    fn sync_live_index_change(
        &self,
        captured_branch: Option<&str>,
        expected_head: &str,
        change: &StagedDiscussionChange,
    ) {
        match change {
            StagedDiscussionChange::Put {
                repo_relative_path,
                blob_sha,
            } => self.sync_live_index(captured_branch, expected_head, blob_sha, repo_relative_path),
            StagedDiscussionChange::Delete { repo_relative_path } => self.update_live_index(
                captured_branch,
                expected_head,
                repo_relative_path,
                &["update-index", "--force-remove", "--", repo_relative_path],
            ),
        }
    }

    /// Surgically applies a just-committed path to the LIVE index after a successful commit (porcelain parity), touching
    /// ONLY that path, so the user's unrelated staged work is left intact. Best-effort, NON-FATAL: the commit already
    /// landed.
    ///
    /// Two guards make the update safe against external concurrency:
    /// - branch: the live index belongs to whatever ref HEAD names NOW; if the user `git checkout`ed away from
    ///   `captured_branch` since the capture, updating here would land our change on the WRONG branch.
    /// - HEAD identity: even on the SAME branch, another actor may have advanced HEAD past our commit after update-ref
    ///   (or before the no-op return). Applying our (now-older) change against a NEWER HEAD would write a stale revert of
    ///   the path. So update ONLY when HEAD still names exactly `expected_head` (the commit whose tree this change
    ///   reflects).
    fn update_live_index(
        &self,
        captured_branch: Option<&str>,
        expected_head: &str,
        repo_relative_path: &str,
        update: &[&str],
    ) {
        let head = self.exec.run(
            &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"],
            &[],
            None,
            None,
        );
        let current_head = sha_if_ok(&head);
        let current_branch = parse_head_ref(&head, current_head.as_deref());
        if current_branch.as_deref() != captured_branch
            || current_head.as_deref() != Some(expected_head)
        {
            tracing::debug!(
                "skipping live-index sync of {repo_relative_path}: HEAD is {}@{}, expected {expected_head}@{}",
                or_null(current_head.as_deref()),
                or_null(current_branch.as_deref()),
                or_null(captured_branch)
            );
            return;
        }
        let result = self.exec.run(update, &[], None, None);
        if !result.ok() {
            tracing::warn!(
                "live-index sync of {repo_relative_path} failed (commit already landed; non-fatal): {}",
                result.stderr
            );
        }
    }

    fn captured_head(&self, head: &GitResult) -> Result<Option<String>, GitError> {
        if head.ok() {
            return GitExecutor::parse_sha(&head.stdout)
                .map(Some)
                .ok_or_else(|| GitError::Command {
                    step: "rev-parse HEAD".to_owned(),
                    exit_code: head.exit_code,
                    stderr: "HEAD read returned no parseable object id".to_owned(),
                });
        }
        match self.read_ref("HEAD", false) {
            RefRead::Absent => Ok(None),
            RefRead::Resolved(sha) => Err(GitError::Command {
                step: "rev-parse HEAD --symbolic-full-name HEAD".to_owned(),
                exit_code: head.exit_code,
                stderr: if compat::is_blank(&head.stderr) {
                    format!("combined HEAD read failed while HEAD resolves to {sha}")
                } else {
                    head.stderr.clone()
                },
            }),
            RefRead::Failed(failure) => Err(failure),
        }
    }

    fn unborn_branch_ref(&self) -> Result<String, GitError> {
        let result = or_throw(
            self.exec.run(&["symbolic-ref", "HEAD"], &[], None, None),
            "symbolic-ref HEAD",
        )?;
        let text = result.stdout_text();
        let branch = compat::trim(&text);
        if branch.is_empty() {
            return Err(GitError::Command {
                step: "symbolic-ref HEAD".to_owned(),
                exit_code: result.exit_code,
                stderr: "HEAD did not name a branch".to_owned(),
            });
        }
        Ok(branch.to_owned())
    }

    fn read_ref(&self, reference: &str, no_replace_refs: bool) -> RefRead {
        let command = format!("rev-parse --verify --quiet {reference}");
        let mut args = if no_replace_refs {
            NO_REPLACE_REFS.to_vec()
        } else {
            Vec::new()
        };
        args.extend(["rev-parse", "--verify", "--quiet", reference]);
        let result = self.exec.run(&args, &[], None, None);
        if result.ok() {
            return match GitExecutor::parse_sha(&result.stdout) {
                Some(sha) => RefRead::Resolved(sha),
                None => RefRead::Failed(GitError::Command {
                    step: command,
                    exit_code: result.exit_code,
                    stderr: "ref read returned no parseable object id".to_owned(),
                }),
            };
        }
        if result.exit_code == 1 && result.stdout.is_empty() {
            return RefRead::Absent;
        }
        RefRead::Failed(GitError::Command {
            step: command,
            exit_code: result.exit_code,
            stderr: result.stderr,
        })
    }

    /// Settles a failed or unconfirmed discussion ref update by re-reading the ref and checking ancestry, both with
    /// replace refs ignored. A failure or panic while settling it is Unknown, never a guess either way.
    fn reconcile_discussion_commit(
        &self,
        branch_ref: Option<&str>,
        new_commit: &str,
        update_failure: Box<dyn Error + Send + Sync>,
    ) -> CommitOutcome {
        let committed = || CommitOutcome::Committed {
            sha: Some(new_commit.to_owned()),
            commit: None,
        };
        let unknown = |failure: GitError| CommitOutcome::Unknown {
            cause: history_cause(failure),
        };
        let reconciled = catch_unwind(AssertUnwindSafe(move || {
            let reference = branch_ref.unwrap_or("HEAD");
            match self.read_ref(reference, true) {
                RefRead::Absent => unknown(GitError::Command {
                    step: "reconcile rev-parse".to_owned(),
                    exit_code: 1,
                    stderr: format!("ref {reference} did not resolve"),
                }),
                RefRead::Failed(failure) => unknown(failure),
                RefRead::Resolved(current) if current == new_commit => committed(),
                RefRead::Resolved(current) => {
                    match self.ancestry_for_reconcile(new_commit, &current) {
                        ReconcileAncestry::Ancestor => committed(),
                        ReconcileAncestry::NotAncestor => CommitOutcome::NotCommitted {
                            cause: update_failure,
                        },
                        ReconcileAncestry::Unknown(failure) => unknown(failure),
                    }
                }
            }
        }));
        reconciled.unwrap_or_else(|payload| CommitOutcome::Unknown {
            cause: panic_cause(&*payload, "discussion commit reconcile panicked"),
        })
    }

    fn ancestry_for_reconcile(&self, ancestor: &str, descendant: &str) -> ReconcileAncestry {
        let mut args = NO_REPLACE_REFS.to_vec();
        args.extend(["merge-base", "--is-ancestor", ancestor, descendant]);
        let result = self.exec.run(&args, &[], None, None);
        match result.exit_code {
            0 => ReconcileAncestry::Ancestor,
            1 => ReconcileAncestry::NotAncestor,
            exit_code => ReconcileAncestry::Unknown(GitError::Command {
                step: "reconcile merge-base".to_owned(),
                exit_code,
                stderr: result.stderr,
            }),
        }
    }

    /// Runs the maintenance hook (by default [`run_auto_maintenance`]) after a landed commit. The commit stands whatever
    /// the hook does: an `Err` or a panic is logged and dropped.
    fn dispatch_maintenance(&self) {
        let outcome = catch_unwind(AssertUnwindSafe(|| match &self.maintenance {
            Some(maintenance) => maintenance(),
            None => {
                run_auto_maintenance(&self.exec);
                Ok(())
            }
        }));
        let failure = match outcome {
            Ok(Ok(())) => return,
            Ok(Err(failure)) => compat::error_chain(&*failure),
            Err(payload) => panic_text(&*payload, "auto-maintenance panicked").to_owned(),
        };
        tracing::warn!(error = %failure, "auto-maintenance failed; the save still committed (non-fatal)");
    }

    /// Holds the shared write lock when object-mode wiring supplied one; LOCAL runs unwrapped.
    fn lock_repo_write(&self) -> Option<MutexGuard<'_, ()>> {
        self.repo_locks.as_ref().map(GitRepoLocks::lock_repo_write)
    }
}

/// The port over the inherent methods. `commit` always answers a commit here (only the no-op adapter answers none), and
/// `commit_changes` answers every failure with an outcome, so its error channel stays empty.
impl HistoryProvider for GitCliHistoryProvider {
    fn enabled(&self) -> bool {
        true
    }

    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        Self::commit(self, path, bytes, author, committer).map(Some)
    }

    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        Ok(Self::commit_changes(
            self, changes, message, author, committer,
        ))
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        Self::last_commits(self, paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        Self::log(self, path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        Self::diff(self, from, to, path)
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        Self::prepare(self)
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        Self::gate_check(self)
    }

    fn current_head(&self) -> Option<String> {
        Self::current_head(self)
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        Self::is_ancestor(self, ancestor, descendant)
    }

    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        Self::deleted_in(self, from, to)
    }

    fn head_blobs(&self, dirs: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
        Self::head_blobs(self, dirs)
    }

    fn blob_id(&self, bytes: &[u8]) -> Option<String> {
        Self::blob_id(self, bytes)
    }
}

/// The object formats a blob id can be computed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjectFormat {
    Sha1,
    Sha256,
}

/// Splits repo-relative paths into batches whose total pathspec bytes stay under [`MAX_PATHSPEC_BYTES_PER_BATCH`], so
/// no single `git log ... -- <paths>` invocation overflows the OS `ARG_MAX`. A path longer than the budget on its own
/// gets its own (over-budget) batch rather than being silently dropped: git itself, not us, enforces the hard ceiling
/// for that pathological case.
fn batch_pathspecs<'a>(repo_paths: impl IntoIterator<Item = &'a String>) -> Vec<Vec<&'a str>> {
    let mut batches = Vec::new();
    let mut current = Vec::new();
    let mut current_bytes = 0;
    for path in repo_paths {
        // UTF-8 bytes, what the OS counts, plus the NUL that ends each argv entry.
        let bytes = path.len() + 1;
        if !current.is_empty() && current_bytes + bytes > MAX_PATHSPEC_BYTES_PER_BATCH {
            batches.push(std::mem::take(&mut current));
            current_bytes = 0;
        }
        current.push(path.as_str());
        current_bytes += bytes;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

/// Classifies a failed read-path `git log`: an unborn HEAD or empty repo is the one BENIGN non-zero exit ("no history
/// yet", so `Ok` and the caller answers empty), but a timeout, corrupt or inaccessible repo, or an unsupported flag is
/// an OPERATIONAL failure that must surface as a command failure, never collapse to empty. Collapsing the latter would
/// persist a false "no commit" for a page that genuinely has history (the index rebuild takes the first entry of a
/// one-entry `log`) and report a false empty history. A born repo asked for a never-committed path exits 0 with empty
/// stdout, so it never reaches here; the only non-zero "no history" is the unborn case, recognized by its stderr.
fn no_history_or_failure(result: GitResult, step: &str) -> Result<(), GitError> {
    if is_unborn_head(&result) {
        return Ok(());
    }
    or_throw(result, step).map(drop)
}

/// True only for the unborn-HEAD or empty-repo failure (the executor pins `LC_ALL=C`, so the English signature is
/// stable): modern git says "does not have any commits yet"; older git or a missing HEAD says "bad default revision
/// 'HEAD'" or "unknown revision ... HEAD". Anything else (timeout, corrupt repo, unknown flag, permission) is
/// operational and must fail the read.
fn is_unborn_head(result: &GitResult) -> bool {
    UNBORN_HEAD_STDERR
        .iter()
        .any(|signature| result.stderr.contains(signature))
}

/// True for a `git diff` failure caused by an UNRESOLVABLE `from` or `to` ref: the client error the route maps to 404
/// ("no such commit"), distinct from an operational failure. Stable under the pinned `LC_ALL=C`: git reports a bad ref
/// as "fatal: bad object <sha>", "unknown revision or path not in the working tree", "bad revision <ref>", or "ambiguous
/// argument '<ref>': unknown revision". Anything else (timeout, corrupt repo, permission, unsupported flag) is
/// operational and must surface as 500.
fn is_unknown_revision(result: &GitResult) -> bool {
    UNKNOWN_REVISION_STDERR
        .iter()
        .any(|signature| result.stderr.contains(signature))
}

fn require_git_available(version: &GitResult) -> Result<(), GitError> {
    if version.ok() {
        return Ok(());
    }
    Err(GitError::Unavailable(format!(
        "Git mode is on but the `git` binary is unavailable ({}). Install git and ensure it is on PATH, or set \
         PLAINBASE_GIT_ENABLED=false to run without history.",
        stderr_or_exit(version)
    )))
}

fn require_supported_version(version: &GitResult) -> Result<(), GitError> {
    // The read path (`log` and `last_commits`) passes `--diff-merges=first-parent`, which git only learned in 2.31.0;
    // on an older-but-present git every read exits non-zero and Git-mode startup (the rebuild's `last_commits`) aborts
    // serve AFTER this gate passes. Validate the version floor here so it fails LOUD and actionable at the gate instead,
    // INCLUDING when the banner does not parse. A gate that cannot establish the property it exists to establish must
    // refuse, not shrug: an unrecognized banner is most likely a WRAPPER script standing where git should be, and
    // passing it just moves the failure to the first rebuild, where it surfaces as a doomed command's exit code instead
    // of an actionable message.
    let banner = version.stdout_text();
    let Some((major, minor)) = parse_git_version(&banner) else {
        return Err(GitError::Unavailable(format!(
            "Git mode is on but the `git --version` banner is unrecognizable ('{}'), so the required version (git >= \
             {MIN_GIT_MAJOR}.{MIN_GIT_MINOR}, for --diff-merges=first-parent, used by Plainbase history reads) cannot be \
             established. Point PATH at a real git, or set PLAINBASE_GIT_ENABLED=false to run without history.",
            compat::trim(&banner)
        )));
    };
    if major < MIN_GIT_MAJOR || (major == MIN_GIT_MAJOR && minor < MIN_GIT_MINOR) {
        return Err(GitError::Unavailable(format!(
            "Git mode requires git >= {MIN_GIT_MAJOR}.{MIN_GIT_MINOR} (for --diff-merges=first-parent, used by \
             Plainbase history reads); found {major}.{minor}. Upgrade git, or set PLAINBASE_GIT_ENABLED=false to run \
             without history."
        )));
    }
    Ok(())
}

/// Extracts (major, minor) from a `git --version` banner, tolerant of vendor suffixes: `git version 2.54.0` gives (2,
/// 54); `git version 2.39.5 (Apple Git-154)` gives (2, 39); `git version 2.25.1` gives (2, 25). Anything that does not
/// match the `git version <major>.<minor>` shape gives `None`, and the gate REFUSES on it: an unreadable version is an
/// unestablished floor, not a passing grade.
///
/// The first `git version ` followed by ASCII digits, a dot and ASCII digits is the version, matched anywhere in the
/// banner with the patch component ignored. Tolerant of what real gits PRINT, and of nothing else: a banner it cannot
/// read yields `None`, and the gate refuses rather than assuming a modern git behind it. A number too large for an
/// `i32` is unreadable too.
fn parse_git_version(banner: &str) -> Option<(i32, i32)> {
    const PREFIX: &str = "git version ";
    let (major, minor) = banner.match_indices(PREFIX).find_map(|(start, _)| {
        let rest = &banner[start + PREFIX.len()..];
        let major_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        let after_dot = rest[major_len..].strip_prefix('.')?;
        let minor_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        (major_len > 0 && minor_len > 0).then(|| (&rest[..major_len], &after_dot[..minor_len]))
    })?;
    Some((
        compat::to_int_or_null(major)?,
        compat::to_int_or_null(minor)?,
    ))
}

/// A failed probe's stderr for an operator message, or its exit code when it printed nothing.
fn stderr_or_exit(result: &GitResult) -> String {
    if compat::is_blank(&result.stderr) {
        format!("exit {}", result.exit_code)
    } else {
        result.stderr.clone()
    }
}

/// Tokenizes a `git log -z --format=<LOG_FORMAT>` stream (no `--name-only`) into commits. `-z` NUL-terminates each
/// record AND `%x00` separates fields, so the whole stream is NUL-delimited tokens that chunk cleanly into
/// [`COMMIT_FIELD_COUNT`]-field records. The trailing empty token (after the final record's terminator) leaves a short
/// final chunk, which is dropped. Empty history gives no records.
fn chunk_fields(stdout: &str) -> Result<Vec<Commit>, GitError> {
    let tokens: Vec<&str> = stdout.split('\0').collect();
    let (records, _short_final_chunk) = tokens.as_chunks::<COMMIT_FIELD_COUNT>();
    records.iter().map(|record| commit_from(record)).collect()
}

/// Parses a `git log -z --name-only` stream into (commit, touched-files) pairs. Under `-z`, each record is its
/// [`COMMIT_FIELD_COUNT`] NUL-separated fields, then a SINGLE separator `\n` (the format/name-list boundary git emits
/// once per record), then the touched filenames as further NUL-separated tokens. So ONLY the FIRST filename token
/// carries that leading `\n`; every later filename token is the raw path. A record ends where the next full object-id
/// token begins, so we read the fields, then consume filename tokens until the next SHA: robust to a body that itself
/// contains control bytes (NUL excepted, which git forbids).
///
/// The separator `\n` is stripped from the FIRST filename token ONLY, never from every token, which would corrupt the
/// legitimate leading `\n` of a control-character filename (in scope for byte fidelity) that is NOT the first file of a
/// multi-file commit.
///
/// Empties are NOT filtered at the split: an empty message (`--allow-empty-message`) or a blank identity field emits
/// an empty token, and dropping it at the root would shift every later field and misattribute commits. The fixed
/// [`COMMIT_FIELD_COUNT`] stride keeps every metadata field intact; empty tokens are skipped ONLY in the inner filename
/// walk (a real filename is never empty). A content path always contains `/` or `.` (never bare hex), so
/// [`is_object_id`] can never mistake a filename for the next record boundary.
///
/// Every record is parsed before any is used, so an unreadable commit anywhere in the walk fails the read.
fn parse_log_with_names(stdout: &str) -> Result<Vec<(Commit, Vec<&str>)>, GitError> {
    let tokens: Vec<&str> = stdout.split('\0').collect();
    let mut records = Vec::new();
    let mut rest = tokens.as_slice();
    while rest.len() >= COMMIT_FIELD_COUNT && is_object_id(rest[0]) {
        let (fields, after) = rest.split_at(COMMIT_FIELD_COUNT);
        let commit = commit_from(fields)?;
        let names_end = after
            .iter()
            .position(|token| is_object_id(token))
            .unwrap_or(after.len());
        let (names, after) = after.split_at(names_end);
        let mut files = Vec::new();
        for token in names {
            // The format/name-list separator `\n` prefixes the FIRST filename token only; later tokens are raw, so a
            // filename legitimately starting with `\n` keeps it (strip the separator, not the name's own leading byte).
            let name = if files.is_empty() {
                token.strip_prefix('\n').unwrap_or(token)
            } else {
                token
            };
            if !name.is_empty() {
                files.push(name);
            }
        }
        records.push((commit, files));
        rest = after;
    }
    Ok(records)
}

/// Parses an `ls-tree -r -z` listing into the regular blobs it names, or `None` when any entry cannot be fully
/// understood: a missing final NUL, an empty or tab-less entry, metadata that is not exactly mode, type and id, a path
/// that is not UTF-8 or not a valid [`TreePath`] (checked for every entry, a symlink or submodule included), a regular
/// blob whose id is not a full object id, or two regular blobs at one [`TreePath`].
fn parse_head_blobs(output: &[u8]) -> Option<IndexMap<TreePath, String>> {
    let entries: Vec<&[u8]> = output.split(|&byte| byte == 0).collect();
    // Splitting always yields at least one piece; a complete listing ends in NUL, which leaves the last one empty.
    let (last, entries) = entries.split_last()?;
    if !last.is_empty() {
        return None;
    }
    let mut blobs = IndexMap::new();
    for entry in entries {
        let tab = entry.iter().position(|&byte| byte == b'\t')?;
        let metadata = compat::decode_to_string(&entry[..tab]);
        let mut fields = metadata.split(' ');
        let (Some(mode), Some(kind), Some(oid), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return None;
        };
        let path = compat::decode_to_string_strict(&entry[tab + 1..]).ok()?;
        let path = TreePath::require(&path).ok()?;
        if kind != "blob" || !REGULAR_BLOB_MODES.contains(&mode) {
            continue;
        }
        if !is_object_id(oid) || blobs.insert(path, oid.to_owned()).is_some() {
            return None;
        }
    }
    Some(blobs)
}

/// Whether `token` is a full object id: 40 (SHA-1) or 64 (SHA-256) lowercase hex digits and nothing else.
///
/// In a `--name-only -z` token stream it marks the start of the next record. That relies on an invariant: a content
/// path always contains `/` or `.` (page paths are `.md`, and every queried path is a content path), so it can never be
/// bare hex and is never misread as a record boundary. A future generalization to arbitrary (extensionless top-level)
/// paths would need a stronger record delimiter than "next bare object-id token".
fn is_object_id(token: &str) -> bool {
    matches!(token.len(), 40 | 64)
        && token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The lowercase hex digest of `header` followed by `bytes`.
fn hex_digest<D: Digest>(header: &[u8], bytes: &[u8]) -> String {
    D::new()
        .chain_update(header)
        .chain_update(bytes)
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A per-operation temp index under git-home, `idx-<random UUID>`, deleted when dropped so every path out of the
/// operation (an error or an unwind included) removes it. A failed delete is ignored: the commit's outcome stands.
struct TempIndex {
    path: PathBuf,
    env_value: String,
}

impl TempIndex {
    fn new(git_home: &Path) -> Result<Self, HistoryError> {
        let path = git_home.join(format!("idx-{}", Uuid::new_v4()));
        // Git takes the index location as an environment value, which the executor passes as text.
        let env_value = path
            .to_str()
            .ok_or_else(|| {
                // Not a filesystem failure of the root, so not one a root-loss check should re-probe.
                HistoryError::Other(Box::new(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "the git home {} is not valid UTF-8, so it cannot hold a temp index",
                        git_home.display()
                    ),
                )))
            })?
            .to_owned();
        Ok(Self { path, env_value })
    }

    fn env(&self) -> [(&str, &str); 1] {
        [("GIT_INDEX_FILE", self.env_value.as_str())]
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

enum RefRead {
    Resolved(String),
    Absent,
    Failed(GitError),
}

/// A discussion commit staged on its temp index, ready for the ref update.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreparedDiscussionCommit {
    /// The branch HEAD named at the capture; `None` when detached.
    branch_ref: Option<String>,
    staged: Vec<StagedDiscussionChange>,
    commit: PreparedCommit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreparedCommit {
    /// The changes leave the captured head's tree as it is and HEAD still names that head, so it is the commit.
    NoOp(String),
    /// A new commit to move the branch to from `old_head`, which is `None` on an unborn HEAD.
    New {
        sha: String,
        old_head: Option<String>,
    },
}

/// One change as staged, at the repo path the resolver gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StagedDiscussionChange {
    Put {
        repo_relative_path: String,
        blob_sha: String,
    },
    Delete {
        repo_relative_path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReconcileAncestry {
    Ancestor,
    NotAncestor,
    Unknown(GitError),
}

/// Parses the fully-qualified HEAD ref from a `rev-parse HEAD --symbolic-full-name HEAD` result: the symbolic name is
/// the LAST non-SHA, non-blank stdout line. `refs/heads/<branch>` gives that ref; literal `HEAD` (detached) or no
/// symbolic line (unborn, or the command failed) gives `None` (detached, `HEAD` target).
fn parse_head_ref(head: &GitResult, old_head: Option<&str>) -> Option<String> {
    if !head.ok() {
        return None;
    }
    let text = head.stdout_text();
    let line = compat::lines(&text)
        .map(compat::trim)
        .filter(|line| !line.is_empty() && Some(*line) != old_head)
        .last()?;
    line.starts_with("refs/").then(|| line.to_owned())
}

/// Builds a [`Commit`] from its NUL-separated field tuple (`SHOW_FORMAT` order): the message (`%B`, last) keeps any
/// embedded byte verbatim; only its single trailing newline is trimmed. NUL is the one byte git forbids in a commit
/// object, so it can never appear inside a field and the framing is collision-proof (chosen over a printable record
/// separator for robustness).
fn commit_from(fields: &[&str]) -> Result<Commit, GitError> {
    let [
        sha,
        author_name,
        author_email,
        author_time,
        committer_name,
        committer_email,
        committer_time,
        message,
        ..,
    ] = fields
    else {
        return Err(GitError::OutputNotUnderstood(format!(
            "git printed a commit record of {} fields, expected 8",
            fields.len()
        )));
    };
    Ok(Commit {
        sha: (*sha).to_owned(),
        author: CommitIdentity {
            name: (*author_name).to_owned(),
            email: (*author_email).to_owned(),
        },
        committer: CommitIdentity {
            name: (*committer_name).to_owned(),
            email: (*committer_email).to_owned(),
        },
        author_time: epoch_seconds(author_time)?,
        committer_time: epoch_seconds(committer_time)?,
        message: message.strip_suffix('\n').unwrap_or(message).to_owned(),
    })
}

// Git stores any epoch-seconds time. One outside the years -9999..9999 is pinned to the nearest representable whole
// second, so a foreign commit dated there is still listed and never fails a history read.
fn epoch_seconds(field: &str) -> Result<OffsetDateTime, GitError> {
    let seconds = compat::to_long_or_null(field).ok_or_else(|| {
        GitError::OutputNotUnderstood(format!("git printed an unreadable commit time '{field}'"))
    })?;
    let nearest = if seconds < 0 {
        EARLIEST_COMMIT_TIME
    } else {
        LATEST_COMMIT_TIME
    };
    Ok(OffsetDateTime::from_unix_timestamp(seconds).unwrap_or(nearest))
}

const EARLIEST_COMMIT_TIME: OffsetDateTime = PrimitiveDateTime::MIN.assume_utc();
// The last whole second, 9999-12-31T23:59:59Z: the type's own maximum carries a fraction no git time has. Evaluated at
// compile time, so the panic arm can only fail the build.
const LATEST_COMMIT_TIME: OffsetDateTime =
    match OffsetDateTime::from_unix_timestamp(UtcDateTime::MAX.unix_timestamp()) {
        Ok(latest) => latest,
        Err(_) => panic!("the latest representable whole second is representable"),
    };

fn commit_message(repo_relative_path: &str) -> String {
    format!("Update {repo_relative_path}")
}

fn or_throw(result: GitResult, step: &str) -> Result<GitResult, GitError> {
    if result.ok() {
        Ok(result)
    } else {
        Err(GitError::Command {
            step: step.to_owned(),
            exit_code: result.exit_code,
            stderr: result.stderr,
        })
    }
}

fn sha_if_ok(result: &GitResult) -> Option<String> {
    if result.ok() {
        GitExecutor::parse_sha(&result.stdout)
    } else {
        None
    }
}

// Diagnostics print a missing value as the JVM server's string templates did.
fn or_null(value: Option<&str>) -> &str {
    value.unwrap_or("null")
}

fn panic_text<'a>(payload: &'a (dyn Any + Send), fallback: &'a str) -> &'a str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or(fallback)
}

/// A caught panic as a commit outcome's cause, carrying the panic's message.
fn panic_cause(payload: &(dyn Any + Send), fallback: &str) -> Box<dyn Error + Send + Sync> {
    panic_text(payload, fallback).into()
}

/// A failed git step as a commit outcome's cause, in the shape `commit` reports it.
fn history_cause(failure: GitError) -> Box<dyn Error + Send + Sync> {
    Box::new(HistoryError::from(failure))
}

fn discussion_no_op_race(message: String, exit_code: i32) -> GitError {
    GitError::Command {
        step: "no-op race".to_owned(),
        exit_code,
        stderr: message,
    }
}

// NUL-separated fields, `%B` (message) last. NUL is the one byte git forbids in a commit object, so a name, email or
// message can carry any other byte and still parse unambiguously. `show -s` reads one commit; `log` reads many under
// `-z`, which reuses NUL as the record terminator too: collision-proof, no printable record separator the body could
// mimic.
const SHOW_FORMAT: &str = "%H%x00%an%x00%ae%x00%at%x00%cn%x00%ce%x00%ct%x00%B";
const LOG_FORMAT: &str = SHOW_FORMAT;
const COMMIT_FIELD_COUNT: usize = 8;

// First-parent history flags applied to `log` and `last_commits` alike. `--first-parent` is the TRAVERSAL flag: it walks
// only the first parent of each merge, so a side-branch-only commit is never reported as a path's last touch.
// `--diff-merges=first-parent` is the DISPLAY flag: a merge that resolves the path against its first parent still shows
// (and thus attributes) the change. Together they realize the documented semantic: "the last commit that touched the
// file along first-parent history". One without the other is a half-measure (traversal alone hides merge-resolved
// changes; display alone leaks side-branch commits).
const FIRST_PARENT: [&str; 2] = ["--first-parent", "--diff-merges=first-parent"];

// The git version floor for the read path: `--diff-merges=first-parent` (in `FIRST_PARENT`) is only a valid value since
// git 2.31.0, the release that taught `--diff-merges` the named convenience values (`first-parent`, `m`, `c`, `cc`,
// `on`, `off`); 2.30 accepted only `off` and `none`. Source: git 2.31.0 release notes (Documentation/RelNotes/2.31.0.txt,
// "the --diff-merges option learned ..."). An older-but-present git (Ubuntu 20.04 ships 2.25, Debian 11 2.30) would
// fail every read, so the gate rejects it loudly. The other read flags (`--first-parent`, `-z`, `--name-only`,
// `--max-count`, `--no-ext-diff`, `--no-textconv`, GIT_LITERAL_PATHSPECS) predate 2.31, so 2.31 is the binding floor.
const MIN_GIT_MAJOR: i32 = 2;
const MIN_GIT_MINOR: i32 = 31;

// Per-`git log` pathspec-byte budget for `last_commits` batching. 128 KiB is far under the smallest realistic OS
// `ARG_MAX` (macOS about 1 MiB, Linux about 2 MiB) once the environment and the rest of argv are accounted for, yet large
// enough that normal trees (thousands of 40-byte `.md` paths) fit in one invocation, so the common case is still ONE
// process, with batching kicking in only for huge trees.
const MAX_PATHSPEC_BYTES_PER_BATCH: usize = 128 * 1024;

const REGULAR_BLOB_MODES: [&str; 2] = ["100644", "100755"];

// The git stderr signatures for an unborn HEAD or empty repo across versions: the one BENIGN non-zero read exit (it maps
// to empty). Stable under the executor's pinned `LC_ALL=C`: modern git emits "does not have any commits yet"; older git
// or a missing-ref HEAD emits "bad default revision 'HEAD'" or "unknown revision or path not in the working tree" for
// HEAD.
const UNBORN_HEAD_STDERR: [&str; 3] = [
    "does not have any commits yet",
    "bad default revision 'HEAD'",
    "ambiguous argument 'HEAD': unknown revision",
];

// The git stderr signatures for an UNRESOLVABLE diff ref: a client 404, not an operational 500. Stable under
// `LC_ALL=C` across versions: a bad object id, an unknown revision, a bad revision, or an ambiguous-argument unknown
// revision. Anything else (timeout, corrupt repo, unsupported flag) is operational and propagates as a command failure.
const UNKNOWN_REVISION_STDERR: [&str; 4] = [
    "fatal: bad object",
    "unknown revision or path not in the working tree",
    "fatal: bad revision",
    "unknown revision",
];

// Leading `-c` seal for the absence-oracle reads (`current_head`, `is_ancestor`, `deleted_in`), `head_blobs`, the
// object-format probe and the discussion commit's reconcile read: a repo-local replace ref CAN rewrite ancestry and
// what HEAD resolves to, which would let a hostile repo steer them. The executor prepends its own pinned `-c` flags,
// so extra leading `-c` args before the subcommand are legal and precede it.
const NO_REPLACE_REFS: [&str; 2] = ["-c", "core.useReplaceRefs=false"];

const SHA1_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;

/// One `git diff --name-status -z` record: the status token and the path it converted to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NameStatusRecord {
    pub status: String,
    pub path: TreePath,
}

/// Parses a `git diff --name-status -z` byte stream into (status, path) records, or `None` when it cannot be
/// FULLY understood: the fail-closed contract the git absence oracle's deletion read rides on, kept pure so its
/// malformed-stream arms are tested without a git binary.
///
/// Under `-z` the stream is NUL-TERMINATED tokens alternating status, path, status, path... (`--no-renames`,
/// so never the three-token rename form). A well-formed non-empty stream ends in one trailing empty token, so a
/// non-empty final token is a TRUNCATED record. Odd arity (a status with no path), an empty status, or a path
/// that is not a valid [`TreePath`] (empty, absolute, `..`, hostile bytes) each fail the whole parse: "a diff we
/// half-understood is not a smaller diff". An empty stream is zero records (a clean no-change diff).
///
/// **The decode is STRICT for the same reason.** A git path is BYTES, and `-z` hands them over raw; a lenient
/// decode turns bytes that are not UTF-8 into U+FFFD, which is a path we invented. It matches no binding, so it
/// covers nothing, but it is still IN the range, so the advance would consume the deletion it misread, and the
/// real page's absence could never be proven again. Half-understanding a path is not understanding a smaller
/// diff either.
#[must_use]
pub fn parse_name_status_records(stdout: &[u8]) -> Option<Vec<NameStatusRecord>> {
    let text = compat::decode_to_string_strict(stdout).ok()?;
    let tokens: Vec<&str> = text.split('\0').collect();
    // Splitting always yields at least one token.
    let (last, fields) = tokens.split_last()?;
    if !last.is_empty() {
        return None; // a non-empty final token: the last record was cut off
    }
    let (pairs, []) = fields.as_chunks::<2>() else {
        return None;
    };
    pairs
        .iter()
        .map(|[status, path]| {
            if status.is_empty() {
                return None;
            }
            Some(NameStatusRecord {
                status: (*status).to_owned(),
                path: TreePath::of(path)?,
            })
        })
        .collect()
}

/// Best-effort git auto-maintenance: `maintenance run --auto` on modern git, falling back to `gc --auto` on hosts
/// predating `git maintenance` (< 2.30). Shared by the provider's default dispatcher and the production
/// off-thread wiring so the fallback is live in BOTH. Best-effort; the caller owns threading and non-fatal
/// handling.
pub fn run_auto_maintenance(exec: &GitExecutor) {
    let auto = exec.run(
        &["maintenance", "run", "--auto", "--quiet"],
        &[],
        None,
        None,
    );
    if !auto.ok() {
        exec.run(&["gc", "--auto"], &[], None, None);
    }
}

/// A failed git adapter call. The variants stay apart because their consumers treat them differently: the two
/// command failures reach the history port as a command failure, which a root-loss classifier re-probes, while
/// the other two propagate unchanged.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitError {
    /// A failed git step (the JVM server's `GitCommandException`): surfaces the step, exit and stderr to the
    /// write-pipeline catch.
    ///
    /// The concrete git flavor of the port's [`HistoryCommandException`], which is what a DOMAIN root-loss
    /// classifier catches: every git call is `git -C <workTree>`, so a work tree that vanished under a running
    /// server exits non-zero here and this is the carrier it arrives as.
    #[error("git {step} failed (exit {exit_code}): {}", stderr_or_placeholder(.stderr))]
    Command {
        step: String,
        exit_code: i32,
        stderr: String,
    },
    /// A `git diff` over a ref that does not resolve to a commit (the JVM server's `UnknownRevisionException`):
    /// a CLIENT error the diff route maps to 404 `not_found`, distinct from an operational [`GitError::Command`]
    /// (which propagates to a 500). It reaches the port as a command failure too, so the write-pipeline catch and
    /// the root-loss re-probe treat it like any other; the diff route finds this variant in the source chain.
    #[error("git {step} failed (exit {exit_code}): {}", stderr_or_placeholder(.stderr))]
    UnknownRevision {
        step: String,
        exit_code: i32,
        stderr: String,
    },
    /// The actionable startup gate-check failure when Git mode is on but the binary is missing (the JVM
    /// server's `GitUnavailableException`).
    #[error("{0}")]
    Unavailable(String),
    /// Git exited zero but printed something the adapter could not read, such as a step that returned no SHA.
    #[error("{0}")]
    OutputNotUnderstood(String),
}

fn stderr_or_placeholder(stderr: &str) -> &str {
    if compat::is_blank(stderr) {
        "<no stderr>"
    } else {
        stderr
    }
}

impl From<GitError> for HistoryError {
    fn from(failure: GitError) -> Self {
        match failure {
            GitError::Command { .. } | GitError::UnknownRevision { .. } => {
                // The adapter error stays the source, so the diff route can find an unknown revision.
                Self::Command(HistoryCommandException::with_source(
                    failure.to_string(),
                    failure,
                ))
            }
            GitError::Unavailable(_) | GitError::OutputNotUnderstood(_) => {
                Self::Other(Box::new(failure))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    // A `git diff --name-status -z` stream: NUL-TERMINATED tokens, status then path, repeating. Built in code
    // rather than with a literal NUL in the source: one raw 0x00 byte makes git call the whole file binary.
    fn stream(tokens: &[&str]) -> Vec<u8> {
        tokens
            .iter()
            .map(|token| format!("{token}\0"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn a_well_formed_z_stream_parses_to_status_path_records_a_rename_is_d_old_a_new_under_no_renames()
     {
        let records = parse_name_status_records(&stream(&[
            "D",
            "notes/old.md",
            "A",
            "notes/new.md",
            "M",
            "guides/deploy.md",
        ]))
        .expect("a well-formed stream parses");
        let pairs: Vec<(String, String)> = records
            .into_iter()
            .map(|record| (record.status, record.path.value()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("D", "notes/old.md"),
                ("A", "notes/new.md"),
                ("M", "guides/deploy.md"),
            ]
            .map(|(status, path)| (status.to_owned(), path.to_owned()))
        );
    }

    #[test]
    fn an_empty_stream_is_zero_records_never_null_a_clean_no_change_diff() {
        assert_eq!(parse_name_status_records(&[]), Some(Vec::new()));
    }

    #[test]
    fn a_truncated_final_record_no_trailing_nul_fails_closed_to_null() {
        assert_eq!(parse_name_status_records(b"D\0notes/rollback.md"), None);
    }

    #[test]
    fn an_odd_arity_stream_a_status_with_no_path_fails_closed_to_null() {
        assert_eq!(
            parse_name_status_records(&stream(&["D", "notes/rollback.md", "A"])),
            None
        );
    }

    #[test]
    fn an_empty_status_token_fails_closed_to_null() {
        assert_eq!(
            parse_name_status_records(&stream(&["", "notes/rollback.md"])),
            None
        );
    }

    #[test]
    fn an_unconvertible_path_empty_absolute_traversal_fails_closed_to_null() {
        assert_eq!(parse_name_status_records(&stream(&["D", ""])), None);
        assert_eq!(
            parse_name_status_records(&stream(&["D", "/etc/passwd"])),
            None
        );
        assert_eq!(
            parse_name_status_records(&stream(&["D", "../escape.md"])),
            None
        );
    }

    #[test]
    fn a_path_whose_bytes_are_not_utf_8_fails_closed_to_null_never_the_lossy_u_fffd_substitute() {
        // A git path is BYTES. 0xFF is not UTF-8, and a lenient decode would hand back "notes/\u{FFFD}.md": a path
        // we invented, which covers no binding and yet still lets the advance consume the deletion it misread.
        let malformed = [b"D\0notes/".as_slice(), &[0xFF], b".md\0"].concat();
        assert_eq!(parse_name_status_records(&malformed), None);
    }

    #[test]
    fn an_nfd_encoded_path_normalizes_to_its_nfc_tree_path_the_same_form_the_walks_per_segment_construction_makes()
     {
        let nfd = "cafe\u{0301}/re\u{0301}sume\u{0301}.md";
        let nfc = "caf\u{00E9}/r\u{00E9}sum\u{00E9}.md";
        assert_ne!(nfd, nfc);
        let records = parse_name_status_records(&stream(&["D", nfd])).expect("an NFD path parses");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].path, TreePath::require(nfc).unwrap());
    }

    // Not in the Kotlin suite: pins the JVM server's messages and how each variant reaches the history port.
    #[test]
    fn adapter_errors_keep_their_messages_and_reach_the_port_as_command_or_other() {
        let command = GitError::Command {
            step: "write-tree".to_owned(),
            exit_code: 128,
            stderr: "fatal: corrupt index\n".to_owned(),
        };
        assert_eq!(
            command.to_string(),
            "git write-tree failed (exit 128): fatal: corrupt index\n"
        );
        // Blank by the JVM server's rules, which count U+001C as whitespace.
        let unknown = GitError::UnknownRevision {
            step: "diff a..b".to_owned(),
            exit_code: 128,
            stderr: " \u{001C}\n".to_owned(),
        };
        assert_eq!(
            unknown.to_string(),
            "git diff a..b failed (exit 128): <no stderr>"
        );

        for failure in [command, unknown] {
            let message = failure.to_string();
            let HistoryError::Command(port) = HistoryError::from(failure.clone()) else {
                panic!("a command failure reaches the port as Command");
            };
            assert_eq!(port.message(), message);
            assert_eq!(
                port.source().and_then(|source| source.downcast_ref()),
                Some(&failure)
            );
        }

        for failure in [
            GitError::Unavailable("git is not installed".to_owned()),
            GitError::OutputNotUnderstood("write-tree did not return a SHA: ".to_owned()),
        ] {
            let HistoryError::Other(other) = HistoryError::from(failure.clone()) else {
                panic!("an unavailable binary or unreadable output reaches the port as Other");
            };
            assert_eq!(other.to_string(), failure.to_string());
            assert_eq!(other.downcast_ref(), Some(&failure));
        }
    }

    // Not in the Kotlin suite. The JVM's command failure was one throwable, so its message was logged once; here
    // the port error repeats the adapter error's text above it, and the shared printer must not print it twice.
    #[test]
    fn a_command_failure_logs_its_message_once_and_keeps_the_adapter_error_as_its_source() {
        let failure = GitError::UnknownRevision {
            step: "diff a..b".to_owned(),
            exit_code: 128,
            stderr: "fatal: bad revision 'a..b'\n".to_owned(),
        };
        let port = HistoryError::from(failure.clone());
        assert_eq!(
            plainbase_domain::compat::error_chain(&port),
            "git diff a..b failed (exit 128): fatal: bad revision 'a..b'\n"
        );
        assert_eq!(
            port.source().and_then(|source| source.downcast_ref()),
            Some(&failure)
        );
    }

    // Not in the Kotlin suite. Git's own date parser refuses a negative epoch date, so no committed history reaches the
    // lower bound; both bounds are pinned here at the parser.
    #[test]
    fn a_commit_time_outside_the_representable_years_is_clamped_to_the_nearest_whole_second() {
        let utc = |year, month, day, (hour, minute, second)| {
            time::Date::from_calendar_date(year, month, day)
                .unwrap()
                .with_hms(hour, minute, second)
                .unwrap()
                .assume_utc()
        };
        let latest = utc(9999, time::Month::December, 31, (23, 59, 59));
        let earliest = utc(-9999, time::Month::January, 1, (0, 0, 0));
        assert_eq!(epoch_seconds("253402300799"), Ok(latest));
        assert_eq!(epoch_seconds("253402300800"), Ok(latest));
        assert_eq!(epoch_seconds("9223372036854775807"), Ok(latest));
        assert_eq!(epoch_seconds("-377705116800"), Ok(earliest));
        assert_eq!(epoch_seconds("-377705116801"), Ok(earliest));
        assert_eq!(epoch_seconds("-9223372036854775808"), Ok(earliest));
        // One past the i64 range stays unreadable, as the JVM's `toLong` threw.
        assert_eq!(
            epoch_seconds("9223372036854775808"),
            Err(GitError::OutputNotUnderstood(
                "git printed an unreadable commit time '9223372036854775808'".to_owned()
            ))
        );
    }
}
