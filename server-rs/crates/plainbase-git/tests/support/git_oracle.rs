//! Port of the JGit oracle reads in `server/src/test/kotlin/com/plainbase/frameworks/git/GitTestHarness.kt` and
//! `changedPaths` in `server/src/test/kotlin/com/plainbase/frameworks/git/DiscussionWriterGitTest.kt`.
//!
//! The oracle reads what Git stored through raw plumbing, independently of the executor and the provider's parsers,
//! so a provider bug cannot hide behind a shared reader.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use plainbase_domain::compat;

/// An author or committer line as Git stored it. Name and email stay bytes so identity fidelity is checkable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleIdent {
    pub name: Vec<u8>,
    pub email: Vec<u8>,
    /// Seconds since the epoch.
    pub when: i64,
    /// The stored zone offset, such as `+0200`.
    pub offset: String,
}

/// One commit object, read from its raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleCommit {
    pub id: String,
    pub tree: String,
    /// In stored order: the first parent first.
    pub parents: Vec<String>,
    pub author: OracleIdent,
    pub committer: OracleIdent,
    /// Everything after the header block, byte for byte.
    pub message: Vec<u8>,
}

/// Read-only access to the repository at `root/.git`.
#[derive(Debug, Clone)]
pub struct GitOracle {
    root: PathBuf,
}

impl GitOracle {
    pub fn open(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    /// The object id `rev` names, or `None` when it names nothing, such as an unborn HEAD.
    pub fn resolve(&self, rev: &str) -> Option<String> {
        let output = self.git(["rev-parse", "--verify", "--quiet", "--end-of-options", rev]);
        match output.status.code() {
            Some(0) => Some(single_line(output.stdout)),
            Some(1) if output.stderr.is_empty() => None,
            _ => panic!("git rev-parse {rev} failed: {}", failure(&output)),
        }
    }

    /// The ref HEAD points at, or `None` when HEAD is detached.
    pub fn head_ref(&self) -> Option<String> {
        let output = self.git(["symbolic-ref", "--quiet", "HEAD"]);
        match output.status.code() {
            Some(0) => Some(single_line(output.stdout)),
            Some(1) if output.stderr.is_empty() => None,
            _ => panic!("git symbolic-ref HEAD failed: {}", failure(&output)),
        }
    }

    /// Every ref and the object it names, in Git's ref name order. HEAD is not listed.
    pub fn refs(&self) -> Vec<(String, String)> {
        let listing = self.read(["for-each-ref", "--format=%(refname)%00%(objectname)"]);
        utf8(listing)
            .split_terminator('\n')
            .map(|line| {
                let (name, id) = line
                    .split_once('\0')
                    .expect("each ref line holds a name and an id");
                (name.to_owned(), id.to_owned())
            })
            .collect()
    }

    /// The commits reachable from HEAD, newest first; empty when HEAD is unborn.
    pub fn head_commits(&self) -> Vec<OracleCommit> {
        let Some(head) = self.resolve("HEAD") else {
            return Vec::new();
        };
        utf8(self.read(["rev-list", head.as_str()]))
            .split_terminator('\n')
            .map(|id| self.parse_commit(id.to_owned()))
            .collect()
    }

    /// The commit `rev` names, with an annotated tag peeled to its commit.
    pub fn commit(&self, rev: &str) -> OracleCommit {
        let id = self
            .resolve(&format!("{rev}^{{commit}}"))
            .unwrap_or_else(|| panic!("{rev} names no commit"));
        self.parse_commit(id)
    }

    /// Every path in the commit's tree, in Git's tree order.
    pub fn tree_paths(&self, commit: &OracleCommit) -> Vec<String> {
        self.tree_entries(&commit.tree)
            .into_iter()
            .map(|entry| entry.path)
            .collect()
    }

    /// The raw bytes of the blob at `path` in the commit's tree, or `None` when no blob is there.
    pub fn blob_bytes(&self, commit: &OracleCommit, path: &str) -> Option<Vec<u8>> {
        let entry = self
            .tree_entries(&commit.tree)
            .into_iter()
            .find(|entry| entry.path == path && entry.kind == "blob")?;
        Some(self.read(["cat-file", "blob", entry.id.as_str()]))
    }

    /// The paths whose object differs between the commit and its only parent, in Kotlin string order. A root or
    /// merge commit compares against an empty tree, and a mode-only change is not a change.
    pub fn changed_paths(&self, commit: &OracleCommit) -> Vec<String> {
        let before = match commit.parents.as_slice() {
            [parent] => self.object_ids(parent),
            _ => HashMap::new(),
        };
        let after = self.object_ids(&commit.tree);
        let mut paths: Vec<String> = before
            .keys()
            .chain(after.keys().filter(|path| !before.contains_key(*path)))
            .filter(|path| before.get(*path) != after.get(*path))
            .cloned()
            .collect();
        // Kotlin sorts strings by UTF-16 code unit, which differs from byte order past the BMP.
        paths.sort_by(|left, right| compat::cmp_utf16(left, right));
        paths
    }

    fn object_ids(&self, tree_ish: &str) -> HashMap<String, String> {
        self.tree_entries(tree_ish)
            .into_iter()
            .map(|entry| (entry.path, entry.id))
            .collect()
    }

    fn tree_entries(&self, tree_ish: &str) -> Vec<TreeEntry> {
        let listing = self.read(["ls-tree", "-r", "-z", "--end-of-options", tree_ish]);
        listing
            .split(|&byte| byte == 0)
            .filter(|record| !record.is_empty())
            .map(|record| {
                let tab = record
                    .iter()
                    .position(|&byte| byte == b'\t')
                    .expect("each tree entry has a tab before its path");
                let meta = utf8(record[..tab].to_vec());
                let mut fields = meta.split(' ').skip(1);
                let (Some(kind), Some(id)) = (fields.next(), fields.next()) else {
                    panic!("tree entry {meta} has no type and id");
                };
                TreeEntry {
                    path: utf8(record[tab + 1..].to_vec()),
                    kind: kind.to_owned(),
                    id: id.to_owned(),
                }
            })
            .collect()
    }

    fn parse_commit(&self, id: String) -> OracleCommit {
        let raw = self.read(["cat-file", "commit", id.as_str()]);
        let (headers, message) = match raw.windows(2).position(|pair| pair == b"\n\n") {
            Some(end) => (&raw[..end], raw[end + 2..].to_vec()),
            None => (raw.strip_suffix(b"\n").unwrap_or(&raw), Vec::new()),
        };
        let mut tree = None;
        let mut parents = Vec::new();
        let mut author = None;
        let mut committer = None;
        // Other headers (encoding, gpgsig and its continuation lines) do not affect what the oracle reports.
        for header in headers.split(|&byte| byte == b'\n') {
            if let Some(value) = header.strip_prefix(b"tree ") {
                tree = Some(utf8(value.to_vec()));
            } else if let Some(value) = header.strip_prefix(b"parent ") {
                parents.push(utf8(value.to_vec()));
            } else if let Some(value) = header.strip_prefix(b"author ") {
                author = Some(parse_ident(value));
            } else if let Some(value) = header.strip_prefix(b"committer ") {
                committer = Some(parse_ident(value));
            }
        }
        let (Some(tree), Some(author), Some(committer)) = (tree, author, committer) else {
            panic!("commit {id} lacks a tree, author or committer header");
        };
        OracleCommit {
            id,
            tree,
            parents,
            author,
            committer,
            message,
        }
    }

    fn read<const N: usize>(&self, args: [&str; N]) -> Vec<u8> {
        let output = self.git(args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            failure(&output)
        );
        output.stdout
    }

    fn git<const N: usize>(&self, args: [&str; N]) -> Output {
        // Reads see the stored objects only: no ambient config, home or locale, and replace refs are ignored.
        Command::new("git")
            .arg("--git-dir")
            .arg(self.root.join(".git"))
            .args(args)
            .env_clear()
            .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .expect("git can be started")
    }
}

/// The object id `rev` names in the repository at `root/.git`, which must name something.
pub fn sha_at(root: &Path, rev: &str) -> String {
    GitOracle::open(root)
        .resolve(rev)
        .unwrap_or_else(|| panic!("{rev} names nothing"))
}

struct TreeEntry {
    path: String,
    kind: String,
    id: String,
}

/// `Name <email> seconds offset`: the name ends at the first `<` with one trailing space dropped, and the email
/// ends at the next `>`.
fn parse_ident(value: &[u8]) -> OracleIdent {
    let open = value
        .iter()
        .position(|&byte| byte == b'<')
        .expect("an identity has an email");
    let close = open
        + value[open..]
            .iter()
            .position(|&byte| byte == b'>')
            .expect("an identity email is closed");
    let name = &value[..open];
    let time = utf8(value[close + 1..].to_vec());
    let mut fields = time.split(' ').filter(|field| !field.is_empty());
    let (Some(when), Some(offset)) = (fields.next(), fields.next()) else {
        panic!("identity time {time:?} lacks seconds and an offset");
    };
    OracleIdent {
        name: name.strip_suffix(b" ").unwrap_or(name).to_vec(),
        email: value[open + 1..close].to_vec(),
        when: when.parse().expect("identity seconds are a number"),
        offset: offset.to_owned(),
    }
}

fn single_line(stdout: Vec<u8>) -> String {
    let text = utf8(stdout);
    text.strip_suffix('\n').unwrap_or(&text).to_owned()
}

fn utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("git printed UTF-8 where the oracle expects text")
}

fn failure(output: &Output) -> String {
    format!(
        "{} {}",
        output.status,
        compat::decode_to_string(&output.stderr)
    )
}
