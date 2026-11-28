//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AssetSandboxTypeTest.kt`.
//!
//! The served media type selects the per-asset sandbox. Types outside the inert allowlist need
//! the sandbox, including new scriptable types before anyone adds an extension mapping.

use plainbase_http::routes::{asset_content_type, asset_needs_sandbox};

#[test]
fn scriptable_served_types_are_sandboxed() {
    let names = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-sandbox-type/scriptable.txt"
    ));
    assert_eq!(names.lines().count(), 4);
    for name in names.lines() {
        assert!(asset_needs_sandbox(asset_content_type(name)), "{name}");
    }
}

#[test]
fn known_inert_served_types_are_not_sandboxed_incl_the_charset_appended_text_types() {
    let names = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-sandbox-type/inert.txt"
    ));
    assert_eq!(names.lines().count(), 15);
    // A charset on a served text type does not change its allowlist entry.
    for name in names.lines() {
        assert!(!asset_needs_sandbox(asset_content_type(name)), "{name}");
    }
}

#[test]
fn an_uploaded_evil_html_resolves_to_octet_stream_and_is_therefore_inert_no_sandbox() {
    let served_type = asset_content_type("evil.html");
    let media_type = served_type.split(';').next();
    assert_eq!(media_type, Some("application/octet-stream"));
    assert!(!asset_needs_sandbox(served_type));
}

#[test]
fn a_future_scriptable_type_absent_from_the_inert_allowlist_defaults_to_sandbox() {
    assert!(asset_needs_sandbox("application/wasm"));
    assert!(asset_needs_sandbox("application/xml"));
}
