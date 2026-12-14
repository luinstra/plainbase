#[path = "support/source_scan.rs"]
pub mod source_scan;

const IDENTIFIER_IN_BLOCK: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/source_scan/identifier-in-block.txt"
));
const COMMENT_MARKER_IN_STRING: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/source_scan/comment-marker-in-string.txt"
));

#[test]
fn a_forbidden_identifier_mentioned_only_in_a_block_comment_passes_the_scan() {
    assert_eq!(
        IDENTIFIER_IN_BLOCK.matches("forbidden_identifier").count(),
        1
    );
    let code = source_scan::code(IDENTIFIER_IN_BLOCK);
    assert!(!code.contains("forbidden_identifier"));
    assert!(code.contains("allowed_call();"));
    assert_eq!(code.lines().count(), IDENTIFIER_IN_BLOCK.lines().count());
}

#[test]
fn a_block_comment_marker_inside_a_string_is_not_a_comment() {
    let code = source_scan::code(COMMENT_MARKER_IN_STRING);
    assert!(code.contains(r#""docs/**/*.md""#));
    assert!(code.contains("forbidden_identifier();"));
    assert!(!code.contains("actual comment"));
}
