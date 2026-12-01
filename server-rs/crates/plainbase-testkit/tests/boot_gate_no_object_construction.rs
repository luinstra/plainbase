//! Inspecting local boot configuration leaves object storage clients and stores unopened.

use std::fs;
use std::sync::atomic::Ordering;

use indexmap::IndexMap;
use plainbase_cli::boot_gate_for;
use plainbase_config::ConfigLoader;
use plainbase_objectstore::{ObjectContentStore, S3ObjectClient};
use plainbase_testkit::write_page;

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_gate_no_object_construction/page.md"
));

// Keep the process-wide counters isolated from tests that intentionally create stores or clients.
// A local candidate is gated before any DB can open or migrate under only the roots lock.
#[test]
fn boot_gate_for_constructs_zero_object_content_stores_and_s3_object_clients_over_a_local_config()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let base = tempfile::Builder::new().prefix("pb-gate-noobj").tempdir()?;
    let data = base.path().join("data");
    let content = base.path().join("content");
    fs::create_dir(&data)?;
    fs::create_dir(&content)?;
    write_page(&content, "page.md", PAGE)?;

    let environment = IndexMap::from([
        ("DATA_DIR".to_owned(), data.display().to_string()),
        ("CONTENT_DIR".to_owned(), content.display().to_string()),
    ]);
    let config = ConfigLoader::from_env_and_file(&environment, base.path(), base.path())?;
    let store_constructions = ObjectContentStore::<S3ObjectClient>::CONSTRUCTIONS;
    let store_before = store_constructions.load(Ordering::Relaxed);
    let s3_before = S3ObjectClient::CONSTRUCTIONS.load(Ordering::Relaxed);
    boot_gate_for(&config)?;
    assert_eq!(store_constructions.load(Ordering::Relaxed), store_before);
    assert_eq!(
        S3ObjectClient::CONSTRUCTIONS.load(Ordering::Relaxed),
        s3_before
    );
    Ok(())
}
