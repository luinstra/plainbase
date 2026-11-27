use std::{fmt::Write as _, path::Path};

use plainbase_http::routes::{EmbeddedFrontend, bundle_resource_bytes, embedded_theme_builtins};
use sha2::{Digest, Sha256};

#[path = "../frontend_table.rs"]
mod frontend_table;

const FRONTEND_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../plainbase-testkit/fixtures/frontend"
);

#[test]
fn frontend_table_generator_embeds_a_directory() {
    let fixture = Path::new(FRONTEND_FIXTURE).canonicalize().unwrap();
    let table = frontend_table::generate_frontend_table(Some(&fixture)).unwrap();
    let entries: Vec<_> = table
        .lines()
        .filter(|line| line.starts_with("    ("))
        .collect();
    assert_eq!(entries.len(), 11);
    assert!(entries.windows(2).all(|pair| pair[0] < pair[1]));
    for name in [
        "index.html",
        "assets/index-fixture.js",
        "_plainbase/plainbase-theme-dark.css",
    ] {
        let path = fixture.join(name);
        assert!(entries.contains(&format!("    ({name:?}, include_bytes!({path:?})),").as_str()));
    }
}

#[test]
fn frontend_table_generator_has_no_entries_without_input() {
    assert_eq!(
        frontend_table::generate_frontend_table(None).unwrap(),
        "pub static EMBEDDED_FRONTEND_FILES: &[(&str, &[u8])] = &[\n];\n"
    );
}

#[test]
fn embedded_index_matches_fixture() {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../plainbase-testkit/fixtures/frontend/index.html"
    ));
    let embedded = bundle_resource_bytes(&EmbeddedFrontend::embedded(), "index.html").unwrap();
    assert_eq!(embedded, fixture.as_bytes());
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(embedded) {
        write!(digest, "{byte:02x}").unwrap();
    }
    println!("embedded_index_sha256={digest}");
}

#[test]
fn missing_embedded_theme_builtin_reports_its_path() {
    let no_builtins = EmbeddedFrontend::from_entries(&[]);
    assert_eq!(
        embedded_theme_builtins(&no_builtins)
            .unwrap_err()
            .to_string(),
        "Missing embedded theme stylesheet: _plainbase/plainbase-theme-light.css"
    );

    const LIGHT_ONLY: &[(&str, &[u8])] = &[(
        "_plainbase/plainbase-theme-light.css",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../plainbase-testkit/fixtures/frontend/_plainbase/plainbase-theme-light.css"
        ))
        .as_bytes(),
    )];
    let light_only = EmbeddedFrontend::from_entries(LIGHT_ONLY);
    assert_eq!(
        embedded_theme_builtins(&light_only)
            .unwrap_err()
            .to_string(),
        "Missing embedded theme stylesheet: _plainbase/plainbase-theme-dark.css"
    );
}
