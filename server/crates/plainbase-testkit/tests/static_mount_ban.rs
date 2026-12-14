//! Source guards for generic static mounts and automatic HTTP directory indexes.

#[path = "support/source_scan.rs"]
pub mod source_scan;

use regex::Regex;

#[test]
fn production_sources_mount_no_generic_static_services() -> Result<(), regex::Error> {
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
fn http_server_registers_no_index_html_default() -> Result<(), regex::Error> {
    let declaration = Regex::new(r"(?m)^[ \t]*pub[ \t]+struct[ \t]+HttpServer\s*\{")?;
    let sources = source_scan::production_files();
    let mut servers = sources.iter().filter(|file| {
        file.path.starts_with("plainbase-http/src/")
            && declaration.is_match(&source_scan::code(&file.text))
    });
    let server = servers.next().expect("production HttpServer declaration");
    assert!(
        servers.next().is_none(),
        "multiple production HttpServer declarations"
    );
    // The separate mount ban covers the file service's implicit directory index.
    let index_default = Regex::new(r"\bappend_index_html_on_directories\s*\(\s*true\s*\)")?;
    assert!(!index_default.is_match(&source_scan::raw(&server.text)));
    Ok(())
}
