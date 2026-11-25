//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/GitCliHistoryProvider.kt`.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

use plainbase_domain::content::TreePath;
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, HistoryChange, HistoryCommandException, HistoryError,
};
use plainbase_domain::kt;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{GitExecutor, GitPlumbing, GitRepoLocks, GitResult};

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
    clock: Arc<dyn kt::Clock>,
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
        clock: Arc<dyn kt::Clock>,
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

    /// Marks the root's repository as claimed by the operator (`history = native`).
    pub fn with_claimed_repo(mut self, claimed: bool) -> Self {
        self.claimed_repo = claimed;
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
                    error = %kt::error_chain(&failure),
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

    /// Readies the content-root repo at startup: a NESTED `git init` at the work tree when it has no own `.git`, never
    /// advancing an ancestor checkout (the `.git` existence guard in `ensure_repo`). Called AFTER the data-dir lock and
    /// BEFORE the first rebuild's `last_commits` read, so a forced-on content root never aborts serve (plain dir, an
    /// operational failure) nor reads the wrong ancestor repo. Idempotent: `commit` still ensures the repo too
    /// (harmless belt-and-suspenders).
    pub fn prepare(&self) -> Result<(), HistoryError> {
        // A CLAIMED root's repo already exists (the startup gate refused the boot otherwise), and creating one is exactly
        // what this provider may not do, so prepare readies the git-home and nothing else.
        if self.claimed_repo {
            return fs::create_dir_all(&self.git_home).map_err(HistoryError::Io);
        }
        self.ensure_repo()
    }

    /// Ensures a repo rooted EXACTLY at the work tree and the git-home (the temp-index parent) are present (lazy, at the
    /// first commit). The check is whether `<work tree>/.git` exists, NOT `rev-parse --is-inside-work-tree`: when
    /// CONTENT_DIR is a SUBDIRECTORY of an outer checkout, rev-parse walks up to the ancestor `.git` and reports "true",
    /// so the plumbing would silently advance the surrounding repo. The existence check catches both a real `.git` dir
    /// and a `.git`-as-a-file linked worktree; its absence means we `git init` a nested repo at CONTENT_DIR (`-C <work
    /// tree>` then uses CONTENT_DIR/.git).
    fn ensure_repo(&self) -> Result<(), HistoryError> {
        fs::create_dir_all(&self.git_home).map_err(HistoryError::Io)?;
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
        let sha256 = format.ok() && kt::trim(&format.stdout_text()) == "sha256";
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
                stderr: if kt::is_blank(&head.stderr) {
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
        let branch = kt::trim(&text);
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
            Ok(Err(failure)) => kt::error_chain(&*failure),
            Err(payload) => panic_text(&*payload, "auto-maintenance panicked").to_owned(),
        };
        tracing::warn!(error = %failure, "auto-maintenance failed; the save still committed (non-fatal)");
    }

    /// Holds the shared write lock when object-mode wiring supplied one; LOCAL runs unwrapped.
    fn lock_repo_write(&self) -> Option<MutexGuard<'_, ()>> {
        self.repo_locks.as_ref().map(GitRepoLocks::lock_repo_write)
    }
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
    let line = kt::lines(&text)
        .map(kt::trim)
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

// The JVM server held any such time; a commit time outside the years -9999..9999 is refused here rather than misdated.
fn epoch_seconds(field: &str) -> Result<OffsetDateTime, GitError> {
    let seconds = kt::to_long_or_null(field).ok_or_else(|| {
        GitError::OutputNotUnderstood(format!("git printed an unreadable commit time '{field}'"))
    })?;
    OffsetDateTime::from_unix_timestamp(seconds).map_err(|_| {
        GitError::OutputNotUnderstood(format!(
            "git printed a commit time outside the supported range: {seconds}"
        ))
    })
}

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

// Leading `-c` seal for the absence-oracle reads (`current_head`, `is_ancestor`, `deleted_in`) and the discussion
// commit's reconcile read: a repo-local replace ref CAN rewrite ancestry and what HEAD resolves to, which would let a
// hostile repo steer them. The executor prepends its own pinned `-c` flags, so extra leading `-c` args before the
// subcommand are legal and precede it.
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
    let text = kt::decode_to_string_strict(stdout).ok()?;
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
    if kt::is_blank(stderr) {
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
            plainbase_domain::kt::error_chain(&port),
            "git diff a..b failed (exit 128): fatal: bad revision 'a..b'\n"
        );
        assert_eq!(
            port.source().and_then(|source| source.downcast_ref()),
            Some(&failure)
        );
    }
}
