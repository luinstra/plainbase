//! Port of `server/src/test/kotlin/com/plainbase/frameworks/filesystem/LocalThemeStylesheetsTest.kt`.

use plainbase_http::routes::{EmbeddedFrontend, bundle_resource_bytes, embedded_theme_builtins};

/// The embedded fallback definitions, in light and dark order.
pub const EMBEDDED_THEME_PATHS: [&str; 2] = [
    "_plainbase/plainbase-theme-light.css",
    "_plainbase/plainbase-theme-dark.css",
];

#[test]
fn embedded_theme_builtins_contain_both_complete_nonempty_bundled_resources()
-> Result<(), plainbase_http::routes::MissingEmbeddedThemeStylesheet> {
    let frontend = EmbeddedFrontend::embedded();
    let themes = embedded_theme_builtins(&frontend)?;
    let [light, dark] = EMBEDDED_THEME_PATHS;
    assert_eq!(
        themes.light,
        bundle_resource_bytes(&frontend, light).unwrap()
    );
    assert_eq!(themes.dark, bundle_resource_bytes(&frontend, dark).unwrap());
    assert!(!themes.light.is_empty());
    assert!(!themes.dark.is_empty());
    Ok(())
}

#[test]
fn a_missing_embedded_plainbase_plainbase_theme_light_css_refuses_with_its_resource_name() {
    let frontend =
        EmbeddedFrontend::from_entries(&[(EMBEDDED_THEME_PATHS[1], b"bundled stylesheet")]);
    let failure = embedded_theme_builtins(&frontend).unwrap_err();
    assert!(failure.to_string().contains(EMBEDDED_THEME_PATHS[0]));
}

#[test]
fn a_missing_embedded_plainbase_plainbase_theme_dark_css_refuses_with_its_resource_name() {
    let frontend =
        EmbeddedFrontend::from_entries(&[(EMBEDDED_THEME_PATHS[0], b"bundled stylesheet")]);
    let failure = embedded_theme_builtins(&frontend).unwrap_err();
    assert!(failure.to_string().contains(EMBEDDED_THEME_PATHS[1]));
}
