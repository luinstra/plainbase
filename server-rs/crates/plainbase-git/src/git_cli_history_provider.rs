//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/GitCliHistoryProvider.kt`.

use plainbase_domain::content::TreePath;
use plainbase_domain::history::{HistoryCommandException, HistoryError};
use plainbase_domain::kt;

use crate::GitExecutor;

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
}
