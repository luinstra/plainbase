//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/ReindexCommandNativeTest.kt`.
//!
//! Exercise the generation swap through the offline command and read it through a fresh FTS5
//! provider backed by the resulting search database.

use std::sync::Arc;

use plainbase_cli::cli::ReindexCommand;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::search::{SearchProvider, SearchQuery};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_testkit::write_page;

#[path = "support/command.rs"]
pub mod command;

use command::{CommandFixtureError, NativeCommandOutputCapture};

const GUIDE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/reindex_command_native/guide.md"
));

#[test]
fn reindex_builds_search_dot_db_for_the_content_tree_and_the_indexed_term_is_findable()
-> Result<(), CommandFixtureError> {
    let content = tempfile::Builder::new()
        .prefix("pb-native-reindex-content")
        .tempdir()?;
    let data = tempfile::Builder::new()
        .prefix("pb-native-reindex-data")
        .tempdir()?;
    write_page(content.path(), "guide.md", GUIDE)?;
    let config = PlainbaseConfig::new(
        content.path().to_owned(),
        data.path().to_owned(),
        "127.0.0.1".to_owned(),
        0,
    );

    let out = NativeCommandOutputCapture::default().capture_stdout(|capture| {
        let exit = ReindexCommand::run(&[], &config, &capture.current());
        assert_eq!(exit.expect("capture reindex output"), 0);
    });
    assert!(out.contains("reindex:"), "{out}");

    let search_path = config.search_database_path();
    let db = Arc::new(SearchDb::new(&search_path)?);
    let provider = Fts5SearchProvider::new(Arc::clone(&db));
    let total = provider
        .search(&SearchQuery::new("capacitor".to_owned(), 20, 0))?
        .total;
    assert!(total > 0, "the reindexed term was not findable");
    db.close()?;
    content.close()?;
    data.close()?;
    Ok(())
}
