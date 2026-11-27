//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/IndexDestroyRebuildDrillTest.kt`.
//! Port of `server/src/test/kotlin/com/plainbase/search/ReindexEquivalence.kt`.
//!
//! Rehearse the operator runbook through the offline command and its data-directory lock.
//! The file-backed app database preserves page identities across loss of the search index,
//! so deterministic scoring and tiebreaks let us compare complete ordered answers.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use plainbase_cli::cli::ReindexCommand;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::kt;
use plainbase_domain::repository::StoreError;
use plainbase_domain::search::{SearchHit, SearchProvider, SearchQuery};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_testkit::{page_content, write_page};

#[path = "support/command.rs"]
pub mod command;
use command::{CommandFixtureError, CommandOutputCapture};

const PAGE_COUNT: usize = 8;
const DRILL_QUERIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_destroy_rebuild_drill/drill_queries.txt"
));
const DEPLOY_GUIDE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_destroy_rebuild_drill/deploy-guide.md"
));
const REPORT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_destroy_rebuild_drill/report.md"
));
const CLONE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_destroy_rebuild_drill/clone.md"
));

#[test]
fn destroy_search_db_recover_via_plainbase_reindex_hashes_ordered_answers_and_the_summary_count_all_match()
-> Result<(), CommandFixtureError> {
    with_drill_tree(|config| {
        capture_reindex(config);
        let search_path = config.search_database_path();
        let (before, before_state) = with_search_provider(&search_path, |provider| {
            Ok((capture(provider)?, provider.indexed_state()?))
        })?;
        assert_eq!(before_state.len(), PAGE_COUNT);
        // Equal empty answers would let a search provider that never returns hits pass the drill.
        assert!(
            before.iter().any(|answer| answer.total > 0),
            "baseline queries must return hits"
        );

        // The previous search handle is closed. Only the rebuildable index is lost.
        delete_index_files(&config.data_dir)?;
        assert!(!search_path.try_exists()?);
        assert!(config.app_database_path().try_exists()?);

        let output = capture_reindex(config);
        let summary = format!(
            "reindex: rebuilt the search index for {PAGE_COUNT} page(s) under {}",
            config.content_dir.display()
        );
        assert!(kt::lines(&output).any(|line| line == summary), "{output}");

        with_search_provider(&search_path, |provider| {
            assert_eq!(provider.indexed_state()?, before_state);
            ReindexEquivalence::EXACT_ORDERED_SEQUENCE(&before, &capture(provider)?);
            Ok(())
        })?;
        Ok(())
    })
}

fn with_drill_tree(
    block: impl FnOnce(&PlainbaseConfig) -> Result<(), CommandFixtureError>,
) -> Result<(), CommandFixtureError> {
    let content = tempfile::Builder::new()
        .prefix("pb-destroy-drill-content")
        .tempdir()?;
    let data = tempfile::Builder::new()
        .prefix("pb-destroy-drill-data")
        .tempdir()?;
    write_page(content.path(), "deploy-guide.md", DEPLOY_GUIDE)?;
    write_page(content.path(), "report.md", REPORT)?;
    for path in ["clone-a.md", "clone-b.md", "clone-c.md"] {
        write_page(content.path(), path, CLONE)?;
    }
    for n in 0..=2 {
        write_page(content.path(), &format!("page-{n:03}.md"), &page_content(n))?;
    }
    block(&PlainbaseConfig::new(
        content.path().to_owned(),
        data.path().to_owned(),
        "127.0.0.1".to_owned(),
        0,
    ))
}

fn capture_reindex(config: &PlainbaseConfig) -> String {
    CommandOutputCapture::default().capture_stdout(|capture| {
        let exit = ReindexCommand::run(&[], config, &capture.current());
        assert_eq!(exit.expect("capture reindex output"), 0);
    })
}

fn capture(provider: &dyn SearchProvider) -> Result<Vec<QueryAnswer>, StoreError> {
    let queries = DRILL_QUERIES.lines();
    assert_eq!(queries.clone().count(), 7);
    ReindexEquivalence::capture_queries(provider, queries)
}

fn with_search_provider<T>(
    path: &Path,
    read: impl FnOnce(&Fts5SearchProvider) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let db = Arc::new(SearchDb::new(path)?);
    let observed = read(&Fts5SearchProvider::new(Arc::clone(&db)));
    let closed = db.close();
    let observed = observed?;
    closed?;
    Ok(observed)
}

fn delete_index_files(data_dir: &Path) -> io::Result<()> {
    for name in ["search.db", "search.db-wal", "search.db-shm"] {
        if let Err(error) = fs::remove_file(data_dir.join(name))
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
    }
    Ok(())
}

const QUERIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index_destroy_rebuild_drill/equivalence_queries.txt"
));

/// Compares complete answers to a fixed set of queries before and after rebuilding derived search
/// state. Each engine supplies its own comparator without relaxing the embedded engine's rule.
#[derive(Debug)]
pub struct ReindexEquivalence;

/// One captured answer, including the full ordered hit sequence for the requested window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryAnswer {
    pub query: String,
    pub total: i64,
    pub hits: Vec<SearchHit>,
}

pub type Comparator<'a> = dyn Fn(&[QueryAnswer], &[QueryAnswer]) + 'a;

impl ReindexEquivalence {
    /// Covers field hits, ties, a prefix, multiple tokens, and a miss without CJK tokenization.
    pub fn query_set() -> impl Iterator<Item = &'static str> {
        let queries = QUERIES.lines();
        assert_eq!(queries.clone().count(), 10);
        queries
    }

    pub fn capture(provider: &dyn SearchProvider) -> Result<Vec<QueryAnswer>, StoreError> {
        Self::capture_queries(provider, Self::query_set())
    }

    pub fn capture_queries<'a>(
        provider: &dyn SearchProvider,
        queries: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<QueryAnswer>, StoreError> {
        queries
            .into_iter()
            .map(|text| {
                let results = provider.search(&SearchQuery::new(text.to_owned(), 50, 0))?;
                Ok(QueryAnswer {
                    query: text.to_owned(),
                    total: results.total,
                    hits: results.hits,
                })
            })
            .collect()
    }

    /// Stable scoring and tie order (score descending, root, page ID, heading ID) let us compare
    /// every hit in order. `SearchHit` equality includes the exact score and highlight offsets.
    pub const EXACT_ORDERED_SEQUENCE: &Comparator<'static> = &|before, after| {
        for (got, expected) in after.iter().zip(before) {
            assert_eq!(got, expected, "{}", expected.query);
        }
        assert_eq!(after.len(), before.len());
    };
}
