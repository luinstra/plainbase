//! Port of the preparation-boundary scan in `server/src/test/kotlin/com/plainbase/RootWiringArchitectureTest.kt`.
//!
//! Boot opens every local root through one opener, and the production opener builds it with the shared local factory,
//! which owns the one `LocalContentStore` construction. The scan reads production code only, with test modules cut
//! and `//` comments stripped, so a test or a comment naming a call cannot stand in for it.

#[path = "support/source_scan.rs"]
pub mod source_scan;

#[test]
fn the_minimal_local_factory_is_present_and_is_used_at_the_preparation_boundary() {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_wiring_boot/preparation_boundary.tsv"
    ));
    let cases: Vec<(&str, &str)> = fixture
        .split('\n')
        .filter_map(|line| line.split_once('\t'))
        .collect();
    assert_eq!(cases.len(), 4);
    let files = source_scan::production_files();
    let missing: Vec<String> = cases
        .iter()
        .filter(|(path, needle)| {
            !files
                .iter()
                .find(|file| file.path == *path)
                .is_some_and(|file| source_scan::code(&file.text).contains(needle))
        })
        .map(|(path, needle)| format!("{path} lacks `{needle}` in production code"))
        .collect();
    assert!(missing.is_empty(), "{missing:#?}");
}
