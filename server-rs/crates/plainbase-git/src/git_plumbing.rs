//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/GitPlumbing.kt`.

use plainbase_domain::history::CommitIdentity;
use time::OffsetDateTime;

use crate::{GitError, GitExecutor, GitResult};

/// The single git-plumbing chokepoint (ADR-0006): the literal `hash-object`/`update-index`/`write-tree`/
/// `commit-tree`/`update-ref` primitives, shared VERBATIM by the history provider's commit (one path per save)
/// and the bundle DR's boot reconcile (N paths after a bundle restore), so the two call sites can never drift
/// apart and the reconcile path inherits the exact same filter-free byte fidelity as the per-save path.
/// Never porcelain `git add`/`git commit`. Every function operates over a caller-seeded temp index
/// (`GIT_INDEX_FILE` in the index environment); this type owns no state and spawns no process outside the
/// executor.
#[derive(Debug)]
pub struct GitPlumbing;

impl GitPlumbing {
    /// Seeds a temp index from `read-tree <base_sha>`, or `read-tree --empty` when `base_sha` is `None`
    /// (unborn HEAD).
    pub fn seed_index(
        exec: &GitExecutor,
        index_env: &[(&str, &str)],
        base_sha: Option<&str>,
    ) -> Result<(), GitError> {
        let seed = match base_sha {
            Some(base_sha) => ["read-tree", base_sha],
            None => ["read-tree", "--empty"],
        };
        succeeded(exec.run(&seed, index_env, None, None), "seed temp index")?;
        Ok(())
    }

    /// Stages `bytes` at `repo_relative_path`, filter-free: `hash-object --no-filters -w --stdin` (no `--path`,
    /// so no attribute lookup fires at all) then `update-index --add --cacheinfo`. Returns the blob SHA.
    pub fn stage_blob(
        exec: &GitExecutor,
        index_env: &[(&str, &str)],
        repo_relative_path: &str,
        bytes: &[u8],
    ) -> Result<String, GitError> {
        let blob = succeeded(
            exec.run(
                &["hash-object", "--no-filters", "-w", "--stdin"],
                index_env,
                Some(bytes),
                None,
            ),
            "hash-object",
        )?;
        let blob_sha = sha(&blob, "hash-object")?;
        let cacheinfo = format!("100644,{blob_sha},{repo_relative_path}");
        succeeded(
            exec.run(
                &["update-index", "--add", "--cacheinfo", &cacheinfo],
                index_env,
                None,
                None,
            ),
            "update-index --add",
        )?;
        Ok(blob_sha)
    }

    /// Removes `repo_relative_path` from the temp index (`update-index --force-remove`): an index-only op,
    /// never a working-tree delete. `repo_relative_path` comes from the bundle DR's `ls-tree` walk over a
    /// bucket-shipped bundle tree (HOSTILE input: `fetch.fsckObjects` does not reject a validly-tracked path that
    /// happens to start with `-`, e.g. `--stdin`), so a literal `--` end-of-options separator is REQUIRED before
    /// it; without it, such a path is reinterpreted as a flag (argument injection).
    pub fn remove_from_index(
        exec: &GitExecutor,
        index_env: &[(&str, &str)],
        repo_relative_path: &str,
    ) -> Result<(), GitError> {
        succeeded(
            exec.run(
                &["update-index", "--force-remove", "--", repo_relative_path],
                index_env,
                None,
                None,
            ),
            "update-index --force-remove",
        )?;
        Ok(())
    }

    /// `write-tree` over the temp index; the resulting tree SHA.
    pub fn write_tree(exec: &GitExecutor, index_env: &[(&str, &str)]) -> Result<String, GitError> {
        let result = succeeded(
            exec.run(&["write-tree"], index_env, None, None),
            "write-tree",
        )?;
        sha(&result, "write-tree")
    }

    /// `commit-tree [-p parent_sha] -m message` under `identity_env`; the new commit SHA. A `None` `parent_sha`
    /// makes a root commit.
    pub fn commit_tree(
        exec: &GitExecutor,
        index_env: &[(&str, &str)],
        tree_sha: &str,
        parent_sha: Option<&str>,
        identity_env: &[(&str, String)],
        message: &str,
    ) -> Result<String, GitError> {
        let mut args = vec!["commit-tree", tree_sha];
        if let Some(parent_sha) = parent_sha {
            args.extend(["-p", parent_sha]);
        }
        args.extend(["-m", message]);
        let env: Vec<(&str, &str)> = index_env
            .iter()
            .copied()
            .chain(
                identity_env
                    .iter()
                    .map(|(name, value)| (*name, value.as_str())),
            )
            .collect();
        let result = succeeded(exec.run(&args, &env, None, None), "commit-tree")?;
        sha(&result, "commit-tree")
    }

    /// `update-ref` CAS: advances `branch_ref` (or, when `None`, detached `HEAD` via `--no-deref`) from
    /// `old_value` to `new_commit`.
    #[must_use]
    pub fn update_ref(
        exec: &GitExecutor,
        branch_ref: Option<&str>,
        new_commit: &str,
        old_value: &str,
    ) -> GitResult {
        match branch_ref {
            Some(branch_ref) => exec.run(
                &["update-ref", branch_ref, new_commit, old_value],
                &[],
                None,
                None,
            ),
            None => exec.run(
                &["update-ref", "--no-deref", "HEAD", new_commit, old_value],
                &[],
                None,
                None,
            ),
        }
    }

    /// The `GIT_AUTHOR_*`/`GIT_COMMITTER_*` env pins for [`GitPlumbing::commit_tree`], both stamped at the same
    /// `now`.
    // Commit ids hash these dates, so the text is fixed: whole epoch seconds, floored for an instant before
    // 1970 as the JVM server's epoch seconds are, at a +0000 offset whatever offset `now` carries.
    pub fn identity_env(
        author: &CommitIdentity,
        committer: &CommitIdentity,
        now: OffsetDateTime,
    ) -> [(&'static str, String); 6] {
        let date = format!("@{} +0000", now.unix_timestamp());
        [
            ("GIT_AUTHOR_NAME", author.name.clone()),
            ("GIT_AUTHOR_EMAIL", author.email.clone()),
            ("GIT_AUTHOR_DATE", date.clone()),
            ("GIT_COMMITTER_NAME", committer.name.clone()),
            ("GIT_COMMITTER_EMAIL", committer.email.clone()),
            ("GIT_COMMITTER_DATE", date),
        ]
    }
}

fn succeeded(result: GitResult, step: &str) -> Result<GitResult, GitError> {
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

fn sha(result: &GitResult, command: &str) -> Result<String, GitError> {
    GitExecutor::parse_sha(&result.stdout).ok_or_else(|| {
        GitError::OutputNotUnderstood(format!("{command} did not return a SHA: {}", result.stderr))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::UtcOffset;

    // Not in the Kotlin suite: pins the identity variables and the date text that commit ids depend on.
    #[test]
    fn identity_env_pins_author_and_committer_at_one_floored_epoch_second_in_utc() {
        let author = CommitIdentity {
            name: "Ada Author".to_owned(),
            email: "ada@example.com".to_owned(),
        };
        let committer = CommitIdentity {
            name: "Cy Committer".to_owned(),
            email: "cy@example.com".to_owned(),
        };
        let expected = |date: &str| {
            [
                ("GIT_AUTHOR_NAME", "Ada Author"),
                ("GIT_AUTHOR_EMAIL", "ada@example.com"),
                ("GIT_AUTHOR_DATE", date),
                ("GIT_COMMITTER_NAME", "Cy Committer"),
                ("GIT_COMMITTER_EMAIL", "cy@example.com"),
                ("GIT_COMMITTER_DATE", date),
            ]
            .map(|(name, value)| (name, value.to_owned()))
        };

        // A fractional second at a non-UTC offset still names the UTC epoch second.
        let now = OffsetDateTime::from_unix_timestamp_nanos(1_700_000_000_999_999_999)
            .unwrap()
            .to_offset(UtcOffset::from_hms(5, 30, 0).unwrap());
        assert_eq!(
            GitPlumbing::identity_env(&author, &committer, now),
            expected("@1700000000 +0000")
        );

        let before_epoch = OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap();
        assert_eq!(
            GitPlumbing::identity_env(&author, &committer, before_epoch),
            expected("@-1 +0000")
        );
    }
}
