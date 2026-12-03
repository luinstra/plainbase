//! Port of `server/src/main/kotlin/com/plainbase/frameworks/git/NativeRootGuard.kt`.

use std::fs;
use std::path::{Path, PathBuf};

use plainbase_domain::compat;

use crate::{GitExecutor, GitResult};

/// Returns the first refusal for a root explicitly configured with `history = native`.
/// Returns `None` when the declared root passes every ownership check.
/// A failure on any one check is enough to refuse the root.
///
/// Automatic history detection for the main root can accept a `.git` file or initialize a
/// repository because it applies to the single directory the operator pointed the server at.
/// An explicitly claimed extra root grants write access to an existing repository.
/// A linked worktree shares refs with its main checkout, and a submodule can point into the
/// superproject's `.git/modules`. Both can look usable to `git -C`. Refusing at boot protects
/// those repositories from Plainbase commits. The caller decides how to surface the refusal.
///
/// Use an executor configured for `declared_root`. The executor clears inherited Git settings
/// such as `GIT_DIR` and `GIT_WORK_TREE` before the probes so those settings cannot steer the answer.
#[must_use]
pub fn native_root_guard_failure(exec: &GitExecutor, declared_root: &Path) -> Option<String> {
    let root = path_text(declared_root);
    let prefix = format!("the root at {root} declares `history = native`, but");
    git_directory_failure(declared_root, &prefix)
        .or_else(|| top_level_failure(exec, declared_root, &prefix))
        .or_else(|| superproject_failure(exec, &prefix))
        .or_else(|| common_directory_failure(exec, declared_root, &prefix))
}

fn git_directory_failure(declared_root: &Path, prefix: &str) -> Option<String> {
    // Inspect the .git entry itself so a symlink cannot present someone else's directory as its own.
    if fs::symlink_metadata(declared_root.join(".git")).is_ok_and(|entry| entry.is_dir()) {
        return None;
    }
    Some(format!(
        "{prefix} it has no `.git` DIRECTORY of its own (check 1). A linked worktree and a submodule both mark \
         themselves with a `.git` FILE pointing at somebody else's repository, and Plainbase will not commit into \
         one. Point this root at a real repository, or set `history = off` for it."
    ))
}

fn top_level_failure(exec: &GitExecutor, declared_root: &Path, prefix: &str) -> Option<String> {
    let result = exec.run(&["rev-parse", "--show-toplevel"], &[], None, None);
    if !result.ok() {
        return Some(rev_parse_failure(prefix, "--show-toplevel", 2, result));
    }

    let stdout = result.stdout_text();
    // Keep the JVM server's whitespace rules when interpreting Git's path text.
    let top_level = compat::trim(&stdout);
    // Git can discover an ancestor's repository. Compare real paths to also accept aliases such
    // as macOS /tmp and /private/tmp when they resolve to the same root.
    let actual = real_path(git_path(top_level));
    let declared = real_path(declared_root);
    if actual.is_some() && actual == declared {
        return None;
    }
    Some(format!(
        "{prefix} the repository git finds there is rooted at {top_level}, not at the root \
         itself (check 2). Plainbase would be committing into a SURROUNDING checkout. Give this root its own \
         repository, or set `history = off` for it."
    ))
}

fn superproject_failure(exec: &GitExecutor, prefix: &str) -> Option<String> {
    // A submodule may still belong to the superproject after its .git file was converted into a directory.
    let result = exec.run(
        &["rev-parse", "--show-superproject-working-tree"],
        &[],
        None,
        None,
    );
    if !result.ok() {
        return Some(rev_parse_failure(
            prefix,
            "--show-superproject-working-tree",
            3,
            result,
        ));
    }

    let stdout = result.stdout_text();
    let superproject = compat::trim(&stdout);
    if superproject.is_empty() {
        return None;
    }
    Some(format!(
        "{prefix} it is a SUBMODULE of the checkout at {superproject} (check 3). Its history \
         belongs to the superproject, so Plainbase will not write to it. Set `history = off` for this root."
    ))
}

fn common_directory_failure(
    exec: &GitExecutor,
    declared_root: &Path,
    prefix: &str,
) -> Option<String> {
    let result = exec.run(
        &["rev-parse", "--git-dir", "--git-common-dir"],
        &[],
        None,
        None,
    );
    if !result.ok() {
        return Some(rev_parse_failure(
            prefix,
            "--git-dir --git-common-dir",
            4,
            result,
        ));
    }

    let stdout = result.stdout_text();
    // The JVM server accepts bare CR separators and takes the first two nonblank paths.
    let mut lines = compat::lines(&stdout)
        .map(compat::trim)
        .filter(|line| !line.is_empty());
    let git_dir = lines.next();
    let (Some(git_dir), Some(common_dir)) = (git_dir, lines.next()) else {
        let count = usize::from(git_dir.is_some());
        return Some(format!(
            "{prefix} `git rev-parse --git-dir --git-common-dir` printed {count} line(s), not 2 (check 4)"
        ));
    };

    // Relative paths are rooted at the work tree. A private git directory that resolves separately
    // from the shared common directory identifies a linked worktree even if its `.git` entry passed
    // the first check.
    let git_dir = real_path(&declared_root.join(git_path(git_dir)));
    let common_dir = real_path(&declared_root.join(git_path(common_dir)));
    if git_dir.is_some() && git_dir == common_dir {
        return None;
    }
    let git_dir = path_text_or_null(git_dir.as_deref());
    let common_dir = path_text_or_null(common_dir.as_deref());
    Some(format!(
        "{prefix} its git directory ({git_dir}) is not its own - it shares a common directory ({common_dir}) with \
         another checkout, which is what a LINKED WORKTREE looks like (check 4). Plainbase will not commit into a \
         repository whose refs another worktree owns. Set `history = off` for this root."
    ))
}

fn git_path(text: &str) -> &Path {
    // Java's Unix path parser removes trailing separators before resolving a path.
    let trimmed = text.trim_end_matches('/');
    Path::new(if trimmed.is_empty() && text.starts_with('/') {
        "/"
    } else {
        trimmed
    })
}

fn real_path(path: &Path) -> Option<PathBuf> {
    // Java's empty path denotes the current directory. Any failure to resolve a path refuses it.
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    path.canonicalize().ok()
}

fn path_text(path: &Path) -> String {
    let mut text = compat::decode_to_string(path.as_os_str().as_encoded_bytes());
    // Java's Unix Path collapses repeated separators and preserves a bare root slash.
    let mut after_slash = false;
    text.retain(|character| {
        let slash = character == '/';
        let keep = !slash || !after_slash;
        after_slash = slash;
        keep
    });
    if text.len() > 1 && after_slash {
        text.pop();
    }
    text
}

fn path_text_or_null(path: Option<&Path>) -> String {
    path.map_or_else(|| "null".to_owned(), path_text)
}

fn rev_parse_failure(prefix: &str, args: &str, check: u8, result: GitResult) -> String {
    // Preserve nonblank stderr verbatim, including its whitespace and line endings.
    let reason = if compat::is_blank(&result.stderr) {
        format!("exit {}", result.exit_code)
    } else {
        result.stderr
    };
    format!("{prefix} `git rev-parse {args}` failed there (check {check}): {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_executor::tests::install_test_script;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    fn with_repos(test: impl FnOnce(&Path, &Path)) {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        fs::create_dir(&home).unwrap();
        test(directory.path(), &home);
    }

    fn git(dir: &Path, home: &Path, args: &[impl AsRef<OsStr> + std::fmt::Debug]) {
        let result = GitExecutor::new(dir, home).run(args, &[], None, None);
        assert!(result.ok(), "git {args:?} failed: {result:?}");
    }

    fn seed_repo(dir: &Path, home: &Path) {
        fs::create_dir_all(dir).unwrap();
        git(dir, home, &["init"]);
        fs::write(dir.join("a.md"), "# A\n").unwrap();
        git(dir, home, &["add", "a.md"]);
        git(
            dir,
            home,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@e",
                "commit",
                "-m",
                "seed",
            ],
        );
    }

    #[test]
    fn a_plain_repo_rooted_exactly_at_the_declared_path_passes_all_four_checks() {
        with_repos(|work, home| {
            let root = work.join("plain");
            seed_repo(&root, home);
            assert_eq!(
                native_root_guard_failure(&GitExecutor::new(&root, home), &root),
                None
            );
        });
    }

    #[test]
    fn a_linked_worktree_is_refused_and_the_message_names_the_failed_check() {
        with_repos(|work, home| {
            let main = work.join("main-checkout");
            seed_repo(&main, home);
            let linked = work.join("linked");
            git(
                &main,
                home,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("add"),
                    linked.as_os_str(),
                ],
            );

            let refusal = native_root_guard_failure(&GitExecutor::new(&linked, home), &linked);
            assert!(refusal.unwrap().contains("check 1"));
        });
    }

    #[test]
    fn a_root_nested_inside_somebody_elses_checkout_is_refused_git_would_walk_up_and_find_the_ancestor()
     {
        with_repos(|work, home| {
            let outer = work.join("outer");
            seed_repo(&outer, home);
            let nested = outer.join("docs");
            fs::create_dir(&nested).unwrap();

            let refusal = native_root_guard_failure(&GitExecutor::new(&nested, home), &nested);
            assert!(refusal.unwrap().contains("check 1"));
        });
    }

    #[test]
    fn a_symlinked_root_path_passes_to_real_path_on_both_sides_or_every_macos_deployment_false_fails()
     {
        with_repos(|work, home| {
            let real = work.join("real");
            seed_repo(&real, home);
            let link = work.join("link");
            symlink(&real, &link).unwrap();

            // As with /tmp on macOS, this alias should pass even when Git prints the physical path.
            assert_eq!(
                native_root_guard_failure(&GitExecutor::new(&link, home), &link),
                None
            );
        });
    }

    #[test]
    fn the_executors_cleared_environment_means_a_poisoned_parent_git_dir_cannot_steer_the_guard() {
        const FIXTURE: &str = "PLAINBASE_GIT_ROOT_GUARD_FIXTURE";
        const TEST: &str = "native_root_guard::tests::the_executors_cleared_environment_means_a_poisoned_parent_git_dir_cannot_steer_the_guard";
        if let Some(work) = std::env::var_os(FIXTURE) {
            let work = PathBuf::from(work);
            let root = work.join("plain");
            let exec = GitExecutor::new(&root, work.join("home"));
            let top_level = exec.run(&["rev-parse", "--show-toplevel"], &[], None, None);
            assert!(top_level.ok(), "{top_level:?}");
            assert_eq!(
                Path::new(compat::trim(&top_level.stdout_text()))
                    .canonicalize()
                    .unwrap(),
                root.canonicalize().unwrap()
            );
            assert_eq!(native_root_guard_failure(&exec, &root), None);
            return;
        }

        with_repos(|work, home| {
            seed_repo(&work.join("plain"), home);
            let decoy = work.join("decoy");
            seed_repo(&decoy, home);
            // Poison only the re-executed test so other tests never see these settings.
            let result = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST])
                .env(FIXTURE, work)
                .env("GIT_DIR", decoy.join(".git"))
                .env("GIT_WORK_TREE", decoy)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                compat::decode_to_string(&result.stdout),
                compat::decode_to_string(&result.stderr)
            );
            assert!(compat::decode_to_string(&result.stdout).contains("1 passed"));
        });
    }

    #[test]
    fn a_symlink_to_a_git_directory_is_refused_at_the_first_check() {
        with_repos(|work, home| {
            let root = work.join("plain");
            seed_repo(&root, home);
            fs::rename(root.join(".git"), root.join("git-metadata")).unwrap();
            symlink("git-metadata", root.join(".git")).unwrap();
            git(&root, home, &["rev-parse", "--show-toplevel"]);

            let refusal = native_root_guard_failure(&GitExecutor::new(&root, home), &root)
                .expect("a symlinked .git directory was accepted");
            assert!(refusal.contains("check 1"), "{refusal}");
        });
    }

    struct RevParseFixture {
        home: PathBuf,
        root: PathBuf,
        exec: GitExecutor,
    }

    impl RevParseFixture {
        fn new(work: &Path, home: &Path) -> Self {
            let root = work.join("plain");
            fs::create_dir_all(root.join(".git")).unwrap();
            let binary = work.join("fake-git");
            install_test_script(
                &binary,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/native-root-guard/rev-parse.sh"
                )),
                Some("700"),
            );
            let exec = GitExecutor::with_options(&root, home, 30, binary, 4096, 4096);
            let fixture = Self {
                home: home.to_owned(),
                root,
                exec,
            };
            fixture.respond(2, &format!("{}\n", fixture.root.display()), "", 0);
            fixture.respond(3, "", "", 0);
            fixture.respond(4, ".git\n.git\n", "", 0);
            fixture
        }

        fn respond(&self, check: u8, stdout: &str, stderr: &str, exit: i32) {
            fs::write(self.home.join(format!("{check}.stdout")), stdout).unwrap();
            fs::write(self.home.join(format!("{check}.stderr")), stderr).unwrap();
            fs::write(self.home.join(format!("{check}.exit")), exit.to_string()).unwrap();
        }

        fn refusal_prefix(&self) -> String {
            format!(
                "the root at {} declares `history = native`, but",
                self.root.display()
            )
        }

        fn check(&self, expected_calls: &str) -> Option<String> {
            let calls = self.home.join("calls");
            fs::write(&calls, "").unwrap();
            let result = native_root_guard_failure(&self.exec, &self.root);
            assert_eq!(fs::read_to_string(calls).unwrap(), expected_calls);
            result
        }
    }

    #[test]
    fn command_failures_stop_the_checks_and_keep_stderr_or_fall_back_to_the_exit_code() {
        with_repos(|work, home| {
            let fixture = RevParseFixture::new(work, home);
            let prefix = fixture.refusal_prefix();

            let marker = fixture.root.join(".git");
            fs::remove_dir(&marker).unwrap();
            assert_eq!(
                fixture.check("").unwrap(),
                format!(
                    "{prefix} it has no `.git` DIRECTORY of its own (check 1). A linked worktree and a submodule both mark \
                     themselves with a `.git` FILE pointing at somebody else's repository, and Plainbase will not commit into \
                     one. Point this root at a real repository, or set `history = off` for it."
                )
            );
            fs::create_dir(&marker).unwrap();

            let stderr = "  fatal: bad work tree\r\n";
            fixture.respond(2, "unused", stderr, 21);
            assert_eq!(
                fixture.check("2\n").unwrap(),
                format!(
                    "{prefix} `git rev-parse --show-toplevel` failed there (check 2): {stderr}"
                )
            );

            fixture.respond(2, &format!("\u{001c}{}\n", fixture.root.display()), "", 0);
            fixture.respond(3, "unused", "\u{001c}\r\n", 22);
            assert_eq!(
                fixture.check("2\n3\n").unwrap(),
                format!(
                    "{prefix} `git rev-parse --show-superproject-working-tree` failed there (check 3): exit 22"
                )
            );

            fixture.respond(3, "\u{001c}\n", "", 0);
            fixture.respond(4, "", "\u{0085}", 23);
            assert_eq!(
                fixture.check("2\n3\n4\n").unwrap(),
                format!(
                    "{prefix} `git rev-parse --git-dir --git-common-dir` failed there (check 4): \u{0085}"
                )
            );
        });
    }

    #[test]
    fn a_foreign_or_unresolvable_top_level_fails_closed() {
        with_repos(|work, home| {
            let fixture = RevParseFixture::new(work, home);
            let prefix = fixture.refusal_prefix();
            for actual in [work.to_owned(), work.join("missing")] {
                fixture.respond(2, &format!("{}\n", actual.display()), "", 0);
                assert_eq!(
                    fixture.check("2\n").unwrap(),
                    format!(
                        "{prefix} the repository git finds there is rooted at {}, not at the root \
                         itself (check 2). Plainbase would be committing into a SURROUNDING checkout. Give this root its own \
                         repository, or set `history = off` for it.",
                        actual.display()
                    )
                );
            }
        });
    }

    #[test]
    fn two_unresolvable_top_level_paths_fail_closed() {
        with_repos(|work, home| {
            let fixture = RevParseFixture::new(work, home);
            let declared = work.join("missing-root");
            let actual = work.join("missing-answer");
            fixture.respond(2, &format!("{}\n", actual.display()), "", 0);

            let refusal = top_level_failure(&fixture.exec, &declared, "the root")
                .expect("check 2 accepted two unresolvable paths");
            assert!(refusal.contains("SURROUNDING checkout"), "{refusal}");
        });
    }

    #[test]
    fn a_superproject_is_refused_before_resolving_git_directories() {
        with_repos(|work, home| {
            let fixture = RevParseFixture::new(work, home);
            let prefix = fixture.refusal_prefix();
            fixture.respond(3, &format!("\u{001c}{}\r\n", work.display()), "", 0);
            assert_eq!(
                fixture.check("2\n3\n").unwrap(),
                format!(
                    "{prefix} it is a SUBMODULE of the checkout at {} (check 3). Its history \
                     belongs to the superproject, so Plainbase will not write to it. Set `history = off` for this root.",
                    work.display()
                )
            );
        });
    }

    #[test]
    fn common_directories_require_two_resolvable_paths_to_the_same_directory() {
        with_repos(|work, home| {
            let fixture = RevParseFixture::new(work, home);
            let calls = "2\n3\n4\n";
            let prefix = fixture.refusal_prefix();
            fixture.respond(4, ".git\r\u{001c}\r ./.git\rignored", "", 0);
            assert_eq!(fixture.check(calls), None);

            fixture.respond(4, ".git\r\u{001c}\r", "", 0);
            assert_eq!(
                fixture.check(calls).unwrap(),
                format!(
                    "{prefix} `git rev-parse --git-dir --git-common-dir` printed 1 line(s), not 2 (check 4)"
                )
            );

            let git_dir = fixture.root.join(".git").canonicalize().unwrap();
            let shared = work.join("shared");
            fs::create_dir(&shared).unwrap();
            let canonical_shared = shared.canonicalize().unwrap();
            fixture.respond(4, ".git\n../shared\n", "", 0);
            assert_eq!(
                fixture.check(calls).unwrap(),
                format!(
                    "{prefix} its git directory ({}) is not its own - it shares a common directory ({}) with \
                     another checkout, which is what a LINKED WORKTREE looks like (check 4). Plainbase will not commit into a \
                     repository whose refs another worktree owns. Set `history = off` for this root.",
                    git_dir.display(),
                    canonical_shared.display()
                )
            );

            fixture.respond(4, ".git\nmissing\n", "", 0);
            let refusal = fixture.check(calls).unwrap();
            assert!(
                refusal.contains("it shares a common directory (null)"),
                "{refusal}"
            );

            fixture.respond(4, "missing\n.git\n", "", 0);
            let refusal = fixture.check(calls).unwrap();
            assert!(
                refusal.contains(&format!(
                    "its git directory (null) is not its own - it shares a common directory ({})",
                    git_dir.display()
                )),
                "{refusal}"
            );

            fixture.respond(4, "missing\nalso-missing\n", "", 0);
            let refusal = fixture.check(calls).unwrap();
            assert!(
                refusal.contains(
                    "its git directory (null) is not its own - it shares a common directory (null)"
                ),
                "{refusal}"
            );
        });
    }

    #[test]
    fn path_answers_follow_unix_path_rules() {
        assert_eq!(path_text(Path::new("//a///b/")), "/a/b");
        for root in ["/", "//"] {
            assert_eq!(path_text(Path::new(root)), "/", "root {root:?}");
        }
        let surrogate = Path::new(OsStr::from_bytes(b"\xed\xa0\x80"));
        assert_eq!(path_text(surrogate), "\u{fffd}");

        with_repos(|work, home| {
            let fixture = RevParseFixture::new(work, home);
            let cwd = std::env::current_dir().unwrap();
            for answer in ["", ".\n"] {
                fixture.respond(2, answer, "", 0);
                assert_eq!(
                    top_level_failure(&fixture.exec, &cwd, "the root"),
                    None,
                    "top-level answer {answer:?} should resolve to the current directory"
                );
            }

            fixture.respond(2, &format!("{}\n", fixture.root.display()), "", 0);
            fs::write(fixture.root.join("metadata"), "").unwrap();
            fixture.respond(4, "metadata/\nmetadata\n", "", 0);
            assert_eq!(fixture.check("2\n3\n4\n"), None);
        });
        // macOS can resolve the file with a trailing slash, so also check the parsed path.
        assert_eq!(git_path("metadata/").as_os_str(), "metadata");
    }
}
