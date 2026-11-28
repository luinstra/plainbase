//! Port of `server/src/test/kotlin/com/plainbase/DomainPurityTest.kt`.
//!
//! Scan the source so an unused import still breaks the domain's dependency boundary.
//! Rendering stays in the adapter. The section splitter consumes snapshot data.

use regex::Regex;

#[path = "support/source_scan.rs"]
pub mod source_scan;

use source_scan::SourceFile;

const DOMAIN_SOURCE: &str = "plainbase-domain/src/";
const FORBIDDEN: &[&str] = &[
    "pulldown_cmark::",
    "axum::",
    "hyper::",
    "rusqlite::",
    "gix::",
    "argon2::",
    "rmcp::",
    "serde::",
    "serde_json::",
    "std::fs::",
    "std::path::",
    "tokio::fs::",
    "plainbase_",
];

pub fn domain_files() -> Vec<SourceFile> {
    source_scan::production_files()
        .into_iter()
        .filter(|file| file.path.starts_with(DOMAIN_SOURCE))
        .collect()
}

#[must_use]
pub fn is_forbidden_import(statement: &str) -> bool {
    let statement = statement.trim();
    let Some(target) = statement
        .strip_prefix("use ")
        .or_else(|| statement.strip_prefix("pub use "))
    else {
        return false;
    };

    let mut groups = Vec::new();
    for part in target
        .trim_end_matches(';')
        .split_inclusive(['{', '}', ','])
    {
        if let Some(prefix) = part.strip_suffix('{') {
            groups.push(prefix.trim());
            continue;
        }
        if let Some(leaf) = part.trim_end_matches([',', '}']).split_whitespace().next() {
            let path = groups.concat() + leaf;
            if is_forbidden_path(path.trim_start_matches("::")) {
                return true;
            }
        }
        if part.ends_with('}') {
            groups.pop();
        }
    }
    false
}

fn is_forbidden_path(target: &str) -> bool {
    // A root descriptor can hold a path value. Opening and traversal belong to the adapter.
    let path_value = matches!(target, "std::path::Path" | "std::path::PathBuf");
    !path_value
        && FORBIDDEN
            .iter()
            .any(|prefix| target.starts_with(prefix) || prefix.strip_suffix("::") == Some(target))
}

#[test]
fn import_matcher_catches_grouped_filesystem_imports() {
    for import in [
        "use std::{fs, sync::Arc};",
        "use std::{io, fs::File};",
        "use std::{io, fs::{File, OpenOptions}};",
        "use std::{\n    io,\n    fs::File,\n};",
        "use std::{io, path::{Path, PathBuf, absolute}};",
    ] {
        assert!(is_forbidden_import(import), "{import}");
    }
}

#[test]
fn import_matcher_allows_grouped_path_value_imports() {
    for import in [
        "use std::path::{Path, PathBuf};",
        "use std::{io, path::{Path, PathBuf}};",
    ] {
        assert!(!is_forbidden_import(import), "{import}");
    }
}

#[test]
fn the_scan_actually_sees_the_domain_tree_anti_vacuous_floor_s1_files_included() {
    let files = domain_files();
    assert!(files.len() > 20);
    for expected in [
        "section_splitter.rs",
        "search_indexer.rs",
        "search_provider.rs",
        "index_builder.rs",
        "principal.rs",
    ] {
        assert!(
            files.iter().any(|file| file.name() == expected),
            "{expected}"
        );
    }
}

#[test]
fn no_domain_source_imports_a_framework() {
    let imports = Regex::new(r"(?m)^[ \t]*(?:pub )?use [^;]+;").unwrap();
    let violations: Vec<_> = domain_files()
        .iter()
        .flat_map(|file| {
            imports
                .find_iter(&source_scan::code(&file.text))
                .map(|import| import.as_str().trim())
                .filter(|import| is_forbidden_import(import))
                .map(|import| format!("{}: {import}", file.path))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}
