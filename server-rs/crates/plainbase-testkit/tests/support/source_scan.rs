//! The server's production Rust sources, for architecture scans that read source text.
//!
//! Production is every `.rs` file under `crates/*/src` except the testkit crate (test support, never shipped), files
//! declared by a `#[cfg(test)]` `mod x;`, and the body of every module gated by `#[cfg(test)]`. Other attributes and
//! doc comments may sit between the gate and the `mod` line; the cut runs from the gate to the closing brace at the
//! module line's own rustfmt indent.
//!
//! Include as `#[path = "support/source_scan.rs"] pub mod source_scan;` so helpers unused by a target do not trigger
//! dead-code warnings.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

static GATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*#\[cfg\(test\)\]\s*$").unwrap());
static ATTRIBUTE_OR_DOC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(#\[.*\]|///.*|//!.*)\s*$").unwrap());
static MOD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*(;|\{)").unwrap());

/// One production source file.
#[derive(Debug)]
pub struct SourceFile {
    /// The path below `server-rs/crates`, `/`-separated, for example `plainbase-fs/src/local_content_store.rs`.
    pub path: String,
    pub text: String,
}

impl SourceFile {
    /// The file name without its directory.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// `server-rs/crates`.
pub fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the testkit crate sits in server-rs/crates")
        .to_owned()
}

/// Every production source file, sorted by path.
pub fn production_files() -> Vec<SourceFile> {
    let crates = crates_dir();
    let mut paths = Vec::new();
    for entry in fs::read_dir(&crates).expect("read server-rs/crates") {
        let crate_dir = entry.expect("read a crate entry").path();
        if crate_dir
            .file_name()
            .is_some_and(|name| name == "plainbase-testkit")
        {
            continue;
        }
        let src = crate_dir.join("src");
        if src.is_dir() {
            rust_files(&src, &mut paths);
        }
    }
    let files: Vec<SourceFile> = paths
        .into_iter()
        .map(|path| SourceFile {
            text: fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("read {}: {error}", path.display())),
            path: path
                .strip_prefix(&crates)
                .expect("a source below server-rs/crates")
                .to_str()
                .expect("a UTF-8 source path")
                .to_owned(),
        })
        .collect();
    let test_only: Vec<String> = files.iter().flat_map(gated_module_files).collect();
    let mut production: Vec<SourceFile> = files
        .into_iter()
        .filter(|file| !test_only.contains(&file.path))
        .collect();
    production.sort_by(|a, b| a.path.cmp(&b.path));
    production
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
    {
        let entry = entry.expect("read a source entry");
        let kind = entry.file_type().expect("read a source entry type");
        let path = entry.path();
        if kind.is_dir() {
            rust_files(&path, out);
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The files a `#[cfg(test)]` `mod x;` in `file` declares: `x.rs` or `x/mod.rs` beside a `mod.rs`, `lib.rs` or
/// `main.rs`, and under the declaring file's own directory otherwise.
pub fn gated_module_files(file: &SourceFile) -> Vec<String> {
    let lines: Vec<&str> = file.text.split('\n').collect();
    let (dir, name) = file.path.rsplit_once('/').expect("a source below a crate");
    let stem = if matches!(name, "mod.rs" | "lib.rs" | "main.rs") {
        dir.to_owned()
    } else {
        file.path
            .strip_suffix(".rs")
            .unwrap_or(&file.path)
            .to_owned()
    };
    (0..lines.len())
        .filter(|&i| GATE.is_match(lines[i]))
        .filter_map(|i| gated_module(&lines, i))
        .filter_map(|j| MOD.captures(lines[j]))
        .filter(|module| &module[3] == ";")
        .flat_map(|module| {
            [
                format!("{stem}/{}.rs", &module[2]),
                format!("{stem}/{}/mod.rs", &module[2]),
            ]
        })
        .collect()
}

/// The index of the `mod` line the `#[cfg(test)]` at `gate` applies to, if it applies to a module.
fn gated_module(lines: &[&str], gate: usize) -> Option<usize> {
    let module = (gate + 1..lines.len())
        .find(|&j| !lines[j].trim().is_empty() && !ATTRIBUTE_OR_DOC.is_match(lines[j]))?;
    MOD.is_match(lines[module]).then_some(module)
}

/// The index of the first line after `start` that is `indent` followed by `}`, or the line count when none is.
fn closing_line(lines: &[&str], start: usize, indent: &str) -> usize {
    (start + 1..lines.len())
        .find(|&k| lines[k].strip_prefix(indent) == Some("}"))
        .unwrap_or(lines.len())
}

/// `text`'s production lines. `drop_item`, when given, also cuts every item whose first line it matches, through
/// the closing brace at the indent its first capture group records.
pub fn production_lines<'a>(text: &'a str, drop_item: Option<&Regex>) -> Vec<&'a str> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if GATE.is_match(lines[i])
            && let Some(j) = gated_module(&lines, i)
        {
            let module = MOD
                .captures(lines[j])
                .expect("gated_module returns a mod line");
            // A module closed on its own line (`mod tests {}`) has no closing line of its own to search for.
            i = if &module[3] == ";" || lines[j].trim_end().ends_with('}') {
                j + 1
            } else {
                closing_line(&lines, j, &module[1]) + 1
            };
            continue;
        }
        if let Some(item) = drop_item.and_then(|pattern| pattern.captures(lines[i])) {
            i = closing_line(&lines, i, item.get(1).map_or("", |indent| indent.as_str())) + 1;
            continue;
        }
        out.push(lines[i]);
        i += 1;
    }
    out
}

/// `text`'s production lines with comments kept, for scans that read raw lines.
pub fn raw(text: &str) -> String {
    production_lines(text, None).join("\n")
}

/// Production lines with line and block comments stripped outside literals.
pub fn code(text: &str) -> String {
    code_without(text, None)
}

/// [`code`], also cutting the items `drop_item` matches (see [`production_lines`]).
pub fn code_without(text: &str, drop_item: Option<&Regex>) -> String {
    production_lines(&strip_comments(text), drop_item).join("\n")
}

/// Removes comments while preserving physical lines and keeping neighboring tokens separate.
pub fn strip_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut code = String::with_capacity(text.len());
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match &bytes[i..] {
            [b'/', b'/', ..] => {
                code.push_str(&text[start..i]);
                i = text[i..].find('\n').map_or(bytes.len(), |end| i + end);
                start = i;
            }
            [b'/', b'*', ..] => {
                code.push_str(&text[start..i]);
                code.push(' ');
                let end = block_comment_end(bytes, i + 2);
                code.extend(
                    bytes[i..end]
                        .iter()
                        .filter(|&&byte| byte == b'\n')
                        .map(|_| '\n'),
                );
                i = end;
                start = i;
            }
            [b'\'', b'"', b'\'', ..] => i += 3,
            [b'\'', b'\\', b'"', b'\'', ..] => i += 4,
            [b'"', ..] => i = quoted_end(bytes, i + 1),
            [b'r', rest @ ..] => i += raw_string_len(rest).map_or(1, |len| 1 + len),
            _ => i += 1,
        }
    }
    code.push_str(&text[start..]);
    code
}

fn block_comment_end(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1;
    while i < bytes.len() {
        match &bytes[i..] {
            [b'/', b'*', ..] => {
                depth += 1;
                i += 2;
            }
            [b'*', b'/', ..] => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    break;
                }
            }
            _ => i += 1,
        }
    }
    i
}

fn quoted_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return i + 1,
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn raw_string_len(bytes: &[u8]) -> Option<usize> {
    let hashes = bytes.iter().take_while(|&&byte| byte == b'#').count();
    if bytes.get(hashes) != Some(&b'"') {
        return None;
    }
    let end = (hashes + 1..bytes.len())
        .find(|&i| bytes[i] == b'"' && bytes[i + 1..].starts_with(&bytes[..hashes]))
        .map_or(bytes.len(), |i| i + 1 + hashes);
    Some(end)
}

/// `line` up to its first `//` outside a string literal. A string is tracked within the line only, honoring `\`
/// escapes.
pub fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_string => i += 1,
            b'"' => in_string = !in_string,
            b'/' if !in_string && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}
