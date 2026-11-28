//! Port of `server/src/test/kotlin/com/plainbase/frameworks/protocol/ProtocolDependencyTest.kt`.

#[path = "support/source_scan.rs"]
pub mod source_scan;

use source_scan::SourceFile;

pub const PROTOCOL_IMPORT_PREFIXES: &[&str] = &[
    "std::",
    "core::",
    "alloc::",
    "serde::",
    "serde_json::",
    // Collection, date and error types replace the corresponding Kotlin library types.
    "indexmap::",
    "time::",
    "thiserror::",
    "plainbase_domain::",
    "plainbase_protocol::",
    "crate::",
    "self::",
    "super::",
];

// Shared HTTP request parts carry MCP context. The router and HTTP framework stay at the mount.
pub const HTTP_IMPORT_PREFIXES: &[&str] = &[
    "plainbase_http::",
    "crate::routes::",
    "axum::",
    "hyper::",
    "tower_http::",
];

pub fn protocol_and_mcp_sources() -> (Vec<SourceFile>, Vec<SourceFile>) {
    let mut protocol = Vec::new();
    let mut mcp = Vec::new();
    for file in source_scan::production_files() {
        if file.path.starts_with("plainbase-protocol/src/") {
            protocol.push(file);
        } else if file.path.starts_with("plainbase-http/src/mcp/") && file.name() != "mcp_mount.rs"
        {
            mcp.push(file);
        }
    }
    (protocol, mcp)
}

pub fn imports(file: &SourceFile) -> impl Iterator<Item = &str> {
    source_scan::production_lines(&file.text, None)
        .into_iter()
        .map(source_scan::strip_comment)
        .filter_map(|line| {
            let line = line.trim_start();
            line.strip_prefix("use ")
                .or_else(|| line.strip_prefix("pub use "))
                .map(|import| import.trim().trim_end_matches(';'))
        })
}

#[test]
fn the_protocol_source_scan_is_non_empty() {
    let (protocol, _) = protocol_and_mcp_sources();
    assert!(!protocol.is_empty());
}

#[test]
fn protocol_imports_stay_within_the_durable_package_prefixes() {
    let (protocol, _) = protocol_and_mcp_sources();
    let mut violations = Vec::new();
    for file in &protocol {
        // A bare re-export of a declared local module stays within the protocol crate.
        let local_modules: Vec<_> = source_scan::production_lines(&file.text, None)
            .into_iter()
            .map(source_scan::strip_comment)
            .filter_map(|line| {
                let line = line.trim();
                line.strip_prefix("mod ")
                    .or_else(|| line.strip_prefix("pub mod "))?
                    .strip_suffix(';')
            })
            .collect();
        for target in imports(file) {
            let allowed = PROTOCOL_IMPORT_PREFIXES
                .iter()
                .any(|prefix| target.starts_with(prefix))
                || target
                    .split_once("::")
                    .is_some_and(|(module, _)| local_modules.contains(&module));
            if !allowed {
                let relative = file.path.trim_start_matches("plainbase-protocol/src/");
                violations.push(format!("{relative}: use {target}"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "protocol import violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn the_non_mount_mcp_source_scan_sees_the_server() {
    let (_, mcp) = protocol_and_mcp_sources();
    assert!(!mcp.is_empty());
    assert!(
        mcp.iter()
            .any(|file| file.name() == "plainbase_mcp_server.rs")
    );
}

#[test]
fn non_mount_mcp_sources_do_not_import_http_mounting_glue() {
    let (_, mcp) = protocol_and_mcp_sources();
    let mut violations = Vec::new();
    for file in &mcp {
        for target in imports(file) {
            if HTTP_IMPORT_PREFIXES
                .iter()
                .any(|prefix| target.starts_with(prefix))
            {
                let relative = file.path.trim_start_matches("plainbase-http/src/mcp/");
                violations.push(format!("{relative}: use {target}"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "MCP import violations:\n{}",
        violations.join("\n")
    );
}
