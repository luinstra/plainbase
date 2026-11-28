//! Port of `server/src/test/kotlin/com/plainbase/StaticMountBanTest.kt`.

#[path = "support/source_scan.rs"]
pub mod source_scan;

use regex::Regex;

#[test]
fn no_source_under_server_src_main_kotlin_mounts_static_content() -> Result<(), regex::Error> {
    // Static services bypass the explicit bundle inventory and guarded content routes.
    let static_service = Regex::new(r"\b(?:ServeDir|ServeFile)::(?:new|new_with_mime)\s*\(")?;
    let offenders: Vec<_> = source_scan::production_files()
        .into_iter()
        .filter(|file| static_service.is_match(&source_scan::raw(&file.text)))
        .map(|file| file.path)
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");
    Ok(())
}

#[test]
fn ktor_server_registers_no_index_html_default() -> Result<(), regex::Error> {
    let sources = source_scan::production_files();
    let server = sources
        .iter()
        .find(|file| file.path == "plainbase-http/src/ktor_server.rs")
        .expect("HTTP router source");
    // The separate mount ban covers the file service's implicit directory index.
    let index_default = Regex::new(r"\bappend_index_html_on_directories\s*\(\s*true\s*\)")?;
    assert!(!index_default.is_match(&source_scan::raw(&server.text)));
    Ok(())
}
