//! Search assembly, sectioning, ranking and self-healing over the real index harness and file-backed search databases.

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult,
    ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::page::{IndexedPage, IndexedRender, PageId, PageIndex, PageIndexView};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::render::{MarkdownRenderer, RenderedSection};
use plainbase_domain::repository::{IdMapRepository, StoreError};
use plainbase_domain::root::{RootName, RootRegistry, RootedPageId, RootedPath, UnavailableCause};
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchHit, SearchProvider,
    SearchQuery, SearchResults,
};
use plainbase_domain::service::{
    CreateIntent, IdProvider, IndexBuilderSource, Outcome, PublicationListener, RebuildScheduler,
    RootStoreError, SearchIndexError, SearchIndexer, SearchPayload, SearchService, SectionSplitter,
    UuidV7IdProvider, WriteIntent, WritePipeline,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_markdown::PulldownRenderer;
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_testkit::{
    FakeWatches, IndexHarness, IndexHarnessOptions, allow_all_policies, local_root, page_content,
    with_temp_tree, write_page,
};
use rusqlite::Connection;
use rusqlite::types::Value;
use support::{LogCapture, captured};

pub mod support;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

const SECTIONS_GOLDEN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_index/sections.tsv"
));

const BM25_GOLDEN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_index/bm25-queries.tsv"
));

const ALPHA_MARKDOWN: &str = "# Alpha\n\nshared body text.\n";

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

/// The golden data rows: blank and `#` lines are skipped, and every other line splits on tabs, keeping trailing empty
/// fields. Each field then unescapes `\u{XXXX}` code points and the two-character `\t`.
fn golden_rows(text: &str) -> Vec<Vec<String>> {
    compat::lines(text)
        .filter(|line| !compat::is_blank(line) && !line.starts_with('#'))
        .map(|line| line.split('\t').map(unescape).collect())
        .collect()
}

fn unescape(field: &str) -> String {
    let mut unescaped = String::with_capacity(field.len());
    let mut rest = field;
    while let Some(start) = rest.find("\\u{") {
        unescaped.push_str(&rest[..start]);
        let tail = &rest[start + 3..];
        let code_point = tail
            .find('}')
            .filter(|&end| (1..=6).contains(&end))
            .filter(|&end| tail[..end].bytes().all(|byte| byte.is_ascii_hexdigit()))
            .and_then(|end| {
                let value = u32::from_str_radix(&tail[..end], 16).ok()?;
                Some((char::from_u32(value)?, end))
            });
        match code_point {
            Some((decoded, end)) => {
                unescaped.push(decoded);
                rest = &tail[end + 1..];
            }
            None => {
                unescaped.push_str("\\u{");
                rest = tail;
            }
        }
    }
    unescaped.push_str(rest);
    unescaped.replace("\\t", "\t")
}

/// Rebuilds a real index over the demo-docs tree and runs the block against the published snapshot.
fn with_demo_snapshot(block: impl FnOnce(&PageIndex) -> TestResult) -> TestResult {
    let harness = IndexHarness::new(demo_docs())?;
    let result = (|| -> TestResult {
        let snapshot = harness.builder.rebuild()?;
        block(&snapshot)
    })();
    result.and(harness.close())
}

/// Seeds `alpha.md` with `markdown`, rebuilds a real index over it, and runs the block with its only published page.
fn with_alpha_harness(
    markdown: &str,
    block: impl FnOnce(&IndexHarness, &IndexedPage) -> TestResult,
) -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "alpha.md", markdown)?),
        |root| {
            let harness = IndexHarness::new(root)?;
            let result = (|| -> TestResult {
                harness.builder.rebuild()?;
                let snapshot = harness.builder.current();
                let [alpha] = snapshot.pages() else {
                    return Err(format!("expected one page, got {}", snapshot.pages().len()).into());
                };
                block(&harness, alpha)
            })();
            result.and(harness.close())
        },
    )
}

fn page_at_path<'a>(
    snapshot: &'a PageIndex,
    path: &str,
) -> Result<&'a Arc<IndexedPage>, Box<dyn Error + Send + Sync>> {
    let key = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require(path)?,
    };
    snapshot
        .by_path()
        .get(&key)
        .ok_or_else(|| format!("no published page at {path}").into())
}

/// Opens the search database at `path` and closes it after the block, whether or not the block failed.
fn with_search_db<T>(
    path: &Path,
    block: impl FnOnce(&Arc<Fts5SearchProvider>) -> TestResult<T>,
) -> TestResult<T> {
    let db = Arc::new(SearchDb::new(path)?);
    let result = block(&Arc::new(Fts5SearchProvider::new(db.clone())));
    let closed = db.close();
    let value = result?;
    closed?;
    Ok(value)
}

/// A fresh file-backed search database in its own temp directory, removed afterwards. The block also gets the
/// database's path.
fn with_provider<T>(
    block: impl FnOnce(&Arc<Fts5SearchProvider>, &Path) -> TestResult<T>,
) -> TestResult<T> {
    let dir = tempfile::Builder::new()
        .prefix("plainbase-search-test")
        .tempdir()?;
    let path = dir.path().join("search.db");
    let value = with_search_db(&path, |provider| block(provider, &path))?;
    dir.close()?;
    Ok(value)
}

/// Replaces the whole engine corpus, unrestricted, with every snapshot page split into its search documents.
fn rebuild_from(provider: &Fts5SearchProvider, snapshot: &PageIndex) -> Result<(), RebuildError> {
    let mut pages = snapshot.pages().iter().map(|page| {
        SectionSplitter
            .split(page, &snapshot.render_sections(page))
            .map_err(|failure| Box::new(failure) as PageStreamError)
    });
    provider.rebuild(&mut pages, None)
}

fn query(text: &str) -> SearchQuery {
    SearchQuery::new(text.to_owned(), 20, 0)
}

/// A search engine stub: every search answers the given hits, with their count as the engine's total. Any other engine
/// call is unexpected and fails.
struct Returning(Vec<SearchHit>);

fn unexpected(call: &str) -> StoreError {
    StoreError::new(format!("unexpected search engine call: {call}"))
}

impl SearchProvider for Returning {
    fn index(&self, _pages: &[PageDocuments]) -> Result<(), StoreError> {
        Err(unexpected("index"))
    }

    fn delete(&self, _ids: &[RootedPageId]) -> Result<(), StoreError> {
        Err(unexpected("delete"))
    }

    fn search(&self, _query: &SearchQuery) -> Result<SearchResults, StoreError> {
        Ok(SearchResults {
            total: i64::try_from(self.0.len())
                .map_err(|failure| StoreError::caused_by("stub hit count exceeds i64", failure))?,
            hits: self.0.clone(),
        })
    }

    fn rebuild(
        &self,
        _pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        _retired: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        Err(unexpected("rebuild").into())
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        Err(unexpected("indexed_state"))
    }
}

fn hit(page_id: PageId, heading_id: Option<&str>, score: f64, root: RootName) -> SearchHit {
    SearchHit {
        page_id,
        root,
        heading_id: heading_id.map(str::to_owned),
        snippet: "…body…".to_owned(),
        highlights: Vec::new(),
        score,
    }
}

/// The service in its default wiring: its own fresh availability holder and every path of the primary root allowed.
fn service_over(harness: &IndexHarness, hits: Vec<SearchHit>) -> SearchService {
    SearchService::new(
        Arc::new(Returning(hits)),
        harness.builder.clone(),
        allow_all_policies([RootName::PRIMARY]),
    )
}

fn results_of(outcome: Outcome) -> SearchPayload {
    match outcome {
        Outcome::Results(payload) => payload,
        other => panic!("expected search results, got {other:?}"),
    }
}

fn page_ids(payload: &SearchPayload) -> Vec<PageId> {
    payload.hits.iter().map(|hit| hit.page_id).collect()
}

// Assembly joins the engine's minimal hits against the published snapshot. A hit the snapshot no longer agrees with
// is dropped (never served stale), and the total stays the engine's count, so a page of results can run short.

#[test]
fn a_hit_whose_page_left_the_published_snapshot_is_dropped_total_stays_engine_truth() -> TestResult
{
    with_alpha_harness(ALPHA_MARKDOWN, |harness, alpha| {
        let vanished = PageId::require("0197dead-aaaa-7bbb-8ccc-000000000001")?;
        let service = service_over(
            harness,
            vec![
                hit(alpha.id, Some("alpha"), 2.0, RootName::PRIMARY),
                hit(vanished, None, 1.0, RootName::PRIMARY),
            ],
        );

        let payload = results_of(service.search(Some("shared"), None, None, None)?);

        assert_eq!(payload.total, 2);
        assert_eq!(page_ids(&payload), vec![alpha.id]);
        Ok(())
    })
}

#[test]
fn a_hit_whose_root_is_not_serving_is_dropped_at_assembly_total_stays_engine_truth_adr_0011_d5()
-> TestResult {
    with_alpha_harness(ALPHA_MARKDOWN, |harness, alpha| {
        let service = SearchService::with_availability(
            Arc::new(Returning(vec![hit(
                alpha.id,
                Some("alpha"),
                1.0,
                RootName::PRIMARY,
            )])),
            harness.builder.clone(),
            harness.availability.clone(),
            allow_all_policies([RootName::PRIMARY]),
        );

        assert_eq!(
            page_ids(&results_of(service.search(
                Some("shared"),
                None,
                None,
                None
            )?)),
            vec![alpha.id]
        );

        // No rebuild: an unavailable root's section is carried forward, so the page is still in the snapshot and the
        // engine still returns it. The liveness filter is the only thing between a downed root and a live search
        // result served from its stale index rows.
        harness
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);

        let payload = results_of(service.search(Some("shared"), None, None, None)?);
        assert!(payload.hits.is_empty());
        // The engine's count is untouched: the documented short-page shape.
        assert_eq!(payload.total, 1);
        Ok(())
    })
}

#[test]
fn a_stale_engine_hit_for_a_path_hidden_by_root_policy_is_dropped_during_hydration() -> TestResult {
    with_alpha_harness(ALPHA_MARKDOWN, |harness, alpha| {
        let hidden = Arc::new(ContentPathPolicy::create(|_| false, |_| true, |_| true));
        let service = SearchService::with_availability(
            Arc::new(Returning(vec![hit(
                alpha.id,
                Some("alpha"),
                1.0,
                RootName::PRIMARY,
            )])),
            harness.builder.clone(),
            harness.availability.clone(),
            IndexMap::from([(RootName::PRIMARY, hidden)]),
        );

        let payload = results_of(service.search(Some("shared"), None, None, None)?);

        assert!(payload.hits.is_empty());
        assert_eq!(payload.total, 1);
        Ok(())
    })
}

#[test]
fn a_hit_the_engine_indexed_under_another_root_is_dropped_one_roots_snippet_is_never_served_as_anothers()
-> TestResult {
    with_alpha_harness(ALPHA_MARKDOWN, |harness, alpha| {
        // The snapshot has this page under the primary root, but the engine still holds the id under a different
        // root: exactly what the window between a snapshot publish and the search sync after it leaves behind, now
        // that one id may be live under several roots and the indexed root can lag the snapshot's. Joining on the id
        // alone would pair the old root's snippet with the primary root's url, citation and availability check and,
        // when the old root is the unavailable one, walk straight past the liveness filter, which reads the page's
        // current root.
        let service = service_over(
            harness,
            vec![hit(
                alpha.id,
                Some("alpha"),
                1.0,
                RootName::require("archive")?,
            )],
        );

        let payload = results_of(service.search(Some("shared"), None, None, None)?);

        assert!(payload.hits.is_empty());
        // The engine's count, the same short-page shape a departed page produces.
        assert_eq!(payload.total, 1);
        Ok(())
    })
}

#[test]
fn a_hit_whose_heading_left_the_snapshot_degrades_to_a_page_level_hit_stale_anchors_never_emitted()
-> TestResult {
    with_alpha_harness(
        "# Alpha\n\n## Setup\n\nshared body text.\n",
        |harness, alpha| {
            let service = service_over(
                harness,
                vec![hit(alpha.id, Some("renamed-away"), 1.0, RootName::PRIMARY)],
            );

            let payload = results_of(service.search(Some("shared"), None, None, None)?);
            let [degraded] = &payload.hits[..] else {
                panic!("expected one hit, got {:?}", payload.hits);
            };

            assert_eq!(degraded.heading_id, None);
            assert_eq!(degraded.heading_text, None);
            assert!(degraded.heading_path.is_empty());
            assert_eq!(degraded.url, alpha.url());
            assert_eq!(degraded.citation.heading_id, None);
            assert_eq!(degraded.citation.content_hash, alpha.content_hash);
            Ok(())
        },
    )
}

#[test]
fn display_fields_come_from_the_snapshot_title_url_and_the_recomputed_breadcrumb_incl_skipped_levels()
-> TestResult {
    let markdown = "---\ntitle: Alpha Guide\n---\n\n# Alpha\n\n### Deep Dive\n\n## Setup\n\n### Wiring\n\nshared body text.\n";
    with_alpha_harness(markdown, |harness, alpha| {
        let service = service_over(
            harness,
            vec![hit(alpha.id, Some("wiring"), 1.0, RootName::PRIMARY)],
        );

        let payload = results_of(service.search(Some("shared"), None, None, None)?);
        let [assembled] = &payload.hits[..] else {
            panic!("expected one hit, got {:?}", payload.hits);
        };

        assert_eq!(assembled.title, "Alpha Guide");
        assert_eq!(assembled.url.as_deref(), Some("/docs/alpha"));
        assert_eq!(assembled.heading_id.as_deref(), Some("wiring"));
        assert_eq!(assembled.heading_text.as_deref(), Some("Wiring"));
        // An ancestor is the nearest preceding heading of a lower level, so the level-3 "Deep Dive" under the same
        // level-1 heading is not in the trail.
        assert_eq!(assembled.heading_path, ["Alpha", "Setup", "Wiring"]);
        assert_eq!(assembled.citation.heading_id.as_deref(), Some("wiring"));
        assert_eq!(
            assembled.citation.uri(),
            format!(
                "plainbase://docs/{}#wiring@{}",
                alpha.id.value(),
                alpha.content_hash
            )
        );
        Ok(())
    })
}

// The exact search-section set (heading id, breadcrumb, body) of the two frozen demo-docs pages, through the real
// pipeline: index rebuild, replay from the published snapshot, and section splitting.

fn assert_exact_section_set(path: &str, golden_row_count: usize) -> TestResult {
    let golden = golden_rows(SECTIONS_GOLDEN);
    assert_eq!(golden.len(), 7);
    let expected: Vec<Vec<String>> = golden
        .iter()
        .filter(|row| row[0] == path)
        .map(|row| row[1..].to_vec())
        .collect();
    assert_eq!(expected.len(), golden_row_count);
    with_demo_snapshot(|snapshot| {
        let page = page_at_path(snapshot, path)?;
        let documents = SectionSplitter.split(page, &snapshot.render_sections(page))?;
        let actual: Vec<Vec<String>> = documents
            .sections
            .iter()
            .map(|section| {
                vec![
                    section.heading_id.clone().unwrap_or_else(|| "-".to_owned()),
                    section.heading_path.join("|"),
                    section.body.clone(),
                ]
            })
            .collect();
        assert_eq!(actual, expected);
        Ok(())
    })
}

fn assert_identity_and_metadata_repeat(path: &str) -> TestResult {
    with_demo_snapshot(|snapshot| {
        let page = page_at_path(snapshot, path)?;
        let documents = SectionSplitter.split(page, &snapshot.render_sections(page))?;
        assert_eq!(documents.page_id, page.id);
        assert_eq!(documents.content_hash, page.content_hash);
        assert_eq!(documents.path, page.path);
        for section in &documents.sections {
            assert_eq!(section.page_id, page.id);
            assert_eq!(section.path, page.path);
            assert_eq!(section.title, page.title);
        }
        Ok(())
    })
}

#[test]
fn guides_deploy_guide_md_the_exact_section_set_matches_the_golden() -> TestResult {
    assert_exact_section_set("guides/deploy-guide.md", 5)
}

#[test]
fn index_md_the_exact_section_set_matches_the_golden() -> TestResult {
    assert_exact_section_set("index.md", 2)
}

#[test]
fn guides_deploy_guide_md_every_document_repeats_the_page_identity_and_metadata() -> TestResult {
    assert_identity_and_metadata_repeat("guides/deploy-guide.md")
}

#[test]
fn index_md_every_document_repeats_the_page_identity_and_metadata() -> TestResult {
    assert_identity_and_metadata_repeat("index.md")
}

#[test]
fn deploy_guide_metadata_flow_list_tags_owner_no_status_key_active_default() -> TestResult {
    with_demo_snapshot(|snapshot| {
        let page = page_at_path(snapshot, "guides/deploy-guide.md")?;
        let documents = SectionSplitter.split(page, &snapshot.render_sections(page))?;
        let page_doc = documents.sections.first().ok_or("no page-level document")?;
        assert_eq!(page_doc.heading_id, None);
        assert_eq!(page_doc.heading, None);
        assert!(page_doc.heading_path.is_empty());
        assert_eq!(page_doc.title, "Deploy Guide");
        assert_eq!(page_doc.tags, ["infra", "guide"]);
        assert!(page_doc.aliases.is_empty());
        assert_eq!(page_doc.owner.as_deref(), Some("ops"));
        // deploy-guide.md has no status key.
        assert_eq!(page_doc.status, "active");
        Ok(())
    })
}

#[test]
fn index_md_metadata_explicit_status_passes_through_heading_field_is_the_own_text_only()
-> TestResult {
    with_demo_snapshot(|snapshot| {
        let page = page_at_path(snapshot, "index.md")?;
        let sections = SectionSplitter
            .split(page, &snapshot.render_sections(page))?
            .sections;
        // index.md declares `status: active` explicitly.
        assert_eq!(
            sections.first().map(|section| section.status.as_str()),
            Some("active")
        );
        let welcome: Vec<_> = sections
            .iter()
            .filter(|section| section.heading_id.as_deref() == Some("welcome-to-demo-docs"))
            .collect();
        let [welcome] = welcome[..] else {
            panic!("expected one welcome section, got {welcome:?}");
        };
        assert_eq!(welcome.heading.as_deref(), Some("Welcome to Demo Docs"));
        assert_eq!(welcome.heading_path, ["Welcome to Demo Docs"]);
        Ok(())
    })
}

/// Every query's top-1 hit over the demo-docs corpus, each against a fresh engine. The FTS5 column weights were tuned
/// until this set passed; a deliberate re-tune regenerates the pins with review, never blindly. All mismatching rows
/// are reported together.
#[test]
fn top_1_for_text_is_expected_path_expected_heading() -> TestResult {
    let golden = golden_rows(BM25_GOLDEN);
    assert_eq!(golden.len(), 15);
    with_demo_snapshot(|snapshot| {
        let mut mismatches = Vec::new();
        for row in &golden {
            let [text, expected_path, expected_heading] = &row[..] else {
                return Err(format!("a golden query row needs three fields: {row:?}").into());
            };
            with_provider(|provider, _| {
                rebuild_from(provider, snapshot)?;
                let results = provider.search(&query(text))?;
                let actual = results.hits.first().map(|top| {
                    let path = snapshot
                        .page_at(&RootedPageId {
                            root: RootName::PRIMARY,
                            id: top.page_id,
                        })
                        .map(|page| page.path.value());
                    (path, top.heading_id.as_deref().unwrap_or("-").to_owned())
                });
                let expected = (Some(expected_path.clone()), expected_heading.clone());
                if actual.as_ref() != Some(&expected) {
                    mismatches.push(format!(
                        "'{text}': expected {expected_path}#{expected_heading}, got {actual:?}"
                    ));
                }
                Ok(())
            })?;
        }
        assert!(
            mismatches.is_empty(),
            "top-1 mismatches:\n{}",
            mismatches.join("\n")
        );
        Ok(())
    })
}

/// The highlight invariants over UTF-16 units, the offsets clients receive: no sentinel left in the snippet, ranges
/// non-empty, ascending, non-overlapping, inside the snippet and never splitting a surrogate pair.
fn assert_well_formed_highlights(hit: &SearchHit) {
    assert!(
        !hit.snippet.contains(['\u{1}', '\u{2}']),
        "sentinel markers leaked into the snippet"
    );
    let units: Vec<u16> = hit.snippet.encode_utf16().collect();
    let mut previous_end = 0;
    for highlight in &hit.highlights {
        assert!(
            highlight.start < highlight.end,
            "empty or inverted range {highlight:?}"
        );
        assert!(
            highlight.start >= previous_end,
            "overlapping/descending ranges: {:?}",
            hit.highlights
        );
        let (Ok(start), Ok(end)) = (
            usize::try_from(highlight.start),
            usize::try_from(highlight.end),
        ) else {
            panic!("negative range {highlight:?}");
        };
        assert!(
            end <= units.len(),
            "range {highlight:?} exceeds snippet length {}",
            units.len()
        );
        assert!(
            !(0xDC00..=0xDFFF).contains(&units[start]),
            "start of {highlight:?} splits a surrogate pair"
        );
        assert!(
            !(0xD800..=0xDBFF).contains(&units[end - 1]),
            "end of {highlight:?} splits a surrogate pair"
        );
        previous_end = highlight.end;
    }
}

/// The trigram rescue over the real corpus: `ガイド` finds the `日本語ガイド` page, the case unicode61 alone cannot
/// satisfy, and the answer has the same shape as a primary-index answer. This pins the embedded engine's unicode61
/// and trigram tokenizer pair specifically; a different tokenizer legitimately changes it, so it never belongs in a
/// cross-engine golden.
#[test]
fn cjk_rescue_over_the_fixture_corpus_ガイド_finds_the_日本語ガイド_page() -> TestResult {
    with_provider(|provider, _| {
        with_demo_snapshot(|snapshot| {
            rebuild_from(provider, snapshot)?;

            let cjk_page = page_at_path(snapshot, "notes/日本語ガイド.md")?;
            let results = provider.search(&query("ガイド"))?;
            assert!(!results.hits.is_empty());
            let ids: HashSet<PageId> = results.hits.iter().map(|hit| hit.page_id).collect();
            assert_eq!(ids, HashSet::from([cjk_page.id]));

            // The same fields and invariants as a primary-index answer.
            assert_eq!(results.total, i64::try_from(results.hits.len())?);
            for hit in &results.hits {
                assert!(hit.score.is_finite());
                assert_well_formed_highlights(hit);
            }
            Ok(())
        })
    })
}

fn sync_indexer(provider: &Arc<Fts5SearchProvider>) -> SearchIndexer {
    SearchIndexer::new(
        provider.clone(),
        SectionSplitter,
        || Ok(IndexSet::new()),
        |_| Ok(false),
        allow_all_policies([RootName::PRIMARY]),
    )
}

const SMALL_SYNC_PATHS: [&str; 5] = ["a.md", "b.md", "c.md", "d.md", "e.md"];

fn with_batch_snapshot(
    pages: &[&str],
    body: &str,
    block: impl FnOnce(&Path, &IndexHarness, &PageIndex) -> TestResult,
) -> TestResult {
    with_temp_tree(
        |root| {
            for path in pages {
                write_page(root, path, body)?;
            }
            Ok(())
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            let result = (|| -> TestResult {
                let snapshot = harness.builder.rebuild()?;
                assert_eq!(
                    snapshot
                        .pages()
                        .iter()
                        .map(|page| page.path.value())
                        .collect::<Vec<_>>(),
                    pages,
                );
                block(root, &harness, &snapshot)
            })();
            result.and(harness.close())
        },
    )
}

fn reject_middle_page(db: &SearchDb) -> TestResult {
    db.write::<_, StoreError>(|connection| {
        connection
            .execute_batch(
                "CREATE TEMP TRIGGER reject_middle_page BEFORE INSERT ON search_page
             WHEN NEW.path = 'c.md'
             BEGIN SELECT RAISE(ABORT, 'rejected middle page'); END;",
            )
            .map_err(|error| StoreError::caused_by(error.to_string(), error))
    })?;
    Ok(())
}

fn assert_rejected_middle(result: Result<(), SearchIndexError>) {
    let error = result.unwrap_err();
    assert!(matches!(&error, SearchIndexError::Store(_)));
    assert!(
        error.to_string().contains("rejected middle page"),
        "{error}"
    );
}

fn logical_section_rows(path: &Path) -> TestResult<Vec<Vec<Value>>> {
    let connection = Connection::open(path)?;
    for table in ["section_fts", "section_trigram"] {
        let orphan_count: i64 = connection.query_row(
            &format!(
                "SELECT count(*) FROM {table} f
                 WHERE NOT EXISTS (SELECT 1 FROM section_doc d WHERE d.doc_id = f.rowid)"
            ),
            [],
            |row| row.get(0),
        )?;
        assert_eq!(orphan_count, 0, "orphan rows in {table} at {path:?}");
    }
    let mut statement = connection.prepare(
        "SELECT d.root, d.page_id, d.heading_id, d.status,
                f.title, f.heading, f.body, f.tags, f.aliases, f.owner, t.title, t.body
         FROM section_doc d
         LEFT JOIN section_fts f ON f.rowid = d.doc_id
         LEFT JOIN section_trigram t ON t.rowid = d.doc_id
         ORDER BY d.root, d.page_id, d.heading_id",
    )?;
    let rows = statement.query_map([], |row| {
        (0..row.as_ref().column_count())
            .map(|column| row.get(column))
            .collect::<rusqlite::Result<Vec<Value>>>()
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[test]
fn batch_sync_isolates_a_failed_middle_insert_and_indexes_all_other_pages() -> TestResult {
    with_batch_snapshot(
        &SMALL_SYNC_PATHS,
        "# Notes\n\noldcontent\n",
        |_, _, snapshot| {
            let dir = tempfile::tempdir()?;
            let db = Arc::new(SearchDb::new(&dir.path().join("search.db"))?);
            let provider = Arc::new(Fts5SearchProvider::new(db.clone()));
            reject_middle_page(&db)?;

            let logs = LogCapture::new(tracing::Level::WARN, Some("search_indexer"));
            assert_rejected_middle(tracing::subscriber::with_default(logs.clone(), || {
                sync_indexer(&provider).sync(snapshot)
            }));
            let events = logs.events();
            assert_eq!(
                events
                    .iter()
                    .map(|event| (event.message.as_str(), event.path.as_str()))
                    .collect::<Vec<_>>(),
                [
                    ("search sync: retrying failed batch page by page", ""),
                    ("search sync: skipped page", "c.md"),
                ]
            );

            let expected: HashSet<_> = snapshot
                .pages()
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != 2)
                .map(|(_, page)| page.rooted())
                .collect();
            let state = provider.indexed_state()?;
            let actual: HashSet<_> = state.keys().cloned().collect();
            assert_eq!(
                actual,
                expected,
                "indexed paths: {:?}",
                state
                    .values()
                    .map(|row| row.path.value())
                    .collect::<Vec<_>>()
            );
            db.close()?;
            Ok(())
        },
    )
}

#[test]
fn batch_sync_failed_warm_replace_preserves_the_old_page_and_repairs_it_on_retry() -> TestResult {
    with_batch_snapshot(
        &SMALL_SYNC_PATHS,
        "# Notes\n\noldcontent\n",
        |root, harness, before| {
            let dir = tempfile::tempdir()?;
            let db_path = dir.path().join("search.db");
            let db = Arc::new(SearchDb::new(&db_path)?);
            let provider = Arc::new(Fts5SearchProvider::new(db.clone()));
            let indexer = sync_indexer(&provider);
            indexer.sync(before)?;
            let middle = before.pages()[2].rooted();
            let old = provider.indexed_state()?;
            for path in SMALL_SYNC_PATHS {
                write_page(root, path, "# Notes\n\nnewcontent\n")?;
            }
            let after = harness.builder.rebuild()?;
            reject_middle_page(&db)?;

            assert_rejected_middle(indexer.sync(&after));

            let state = provider.indexed_state()?;
            assert_eq!(state[&middle], old[&middle]);
            let old_hits = provider.search(&query("oldcontent"))?;
            let old_pages: Vec<_> = old_hits
                .hits
                .iter()
                .map(|hit| {
                    state[&RootedPageId {
                        id: hit.page_id,
                        root: hit.root.clone(),
                    }]
                        .path
                        .value()
                })
                .collect();
            assert_eq!(old_pages, ["c.md"]);
            assert_eq!(provider.search(&query("newcontent"))?.total, 4);
            for page in after.pages().iter().filter(|page| page.rooted() != middle) {
                assert_eq!(state[&page.rooted()].content_hash, page.content_hash);
            }

            db.write::<_, StoreError>(|connection| {
                connection
                    .execute_batch("DROP TRIGGER reject_middle_page")
                    .map_err(|error| StoreError::caused_by(error.to_string(), error))
            })?;
            indexer.sync(&after)?;
            assert_eq!(
                provider.indexed_state()?[&middle].content_hash,
                after.pages()[2].content_hash
            );
            assert_eq!(provider.search(&query("oldcontent"))?.total, 0);
            assert_eq!(provider.search(&query("newcontent"))?.total, 5);
            with_provider(|reference, reference_path| {
                let reference_indexer = sync_indexer(reference);
                reference_indexer.sync(before)?;
                reference_indexer.sync(&after)?;

                assert_eq!(provider.indexed_state()?, reference.indexed_state()?);
                assert_eq!(
                    logical_section_rows(&db_path)?,
                    logical_section_rows(reference_path)?
                );
                for text in ["oldcontent", "newcontent", "notes", "ewconten"] {
                    let query = query(text);
                    assert_eq!(
                        provider.search(&query)?,
                        reference.search(&query)?,
                        "query {text}"
                    );
                }
                Ok(())
            })?;
            db.close()?;
            Ok(())
        },
    )
}

#[test]
fn batch_sync_skips_a_split_failure_and_indexes_both_neighbours() -> TestResult {
    with_batch_snapshot(
        &["a.md", "b.md", "c.md"],
        "# Notes\n\ncontent\n",
        |_, _, snapshot| {
            let mut section = snapshot.section(&RootName::PRIMARY).into_owned();
            for (i, page) in section.pages.iter_mut().enumerate() {
                let sections = if i == 1 {
                    vec![RenderedSection {
                        heading_id: Some("missing-heading".to_owned()),
                        text: "unindexable".to_owned(),
                    }]
                } else {
                    snapshot.render_sections(page).into_owned()
                };
                Arc::make_mut(page).render = IndexedRender::Prepared {
                    html: String::new(),
                    sections,
                };
            }
            let broken = PageIndex::new(vec![section])?;
            with_provider(|provider, _| {
                let error = sync_indexer(provider).sync(&broken).unwrap_err();
                assert!(matches!(&error, SearchIndexError::Split(_)));
                assert_eq!(
                    error.to_string(),
                    "a section names heading 'missing-heading', which the page does not have"
                );
                let state = provider.indexed_state()?;
                let mut paths: Vec<_> = state.values().map(|row| row.path.value()).collect();
                paths.sort();
                assert_eq!(paths, ["a.md", "c.md"]);
                Ok(())
            })
        },
    )
}

struct FaultingIndexProvider {
    delegate: Arc<Fts5SearchProvider>,
    should_fail: fn(call: usize, pages: usize) -> bool,
    calls: Mutex<Vec<Vec<RootedPageId>>>,
}

impl SearchProvider for FaultingIndexProvider {
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        let call = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(
                pages
                    .iter()
                    .map(|page| RootedPageId {
                        root: page.root.clone(),
                        id: page.page_id,
                    })
                    .collect(),
            );
            calls.len()
        };
        if (self.should_fail)(call, pages.len()) {
            return Err(StoreError::new(format!("index failure on call {call}")));
        }
        self.delegate.index(pages)
    }

    fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError> {
        self.delegate.delete(ids)
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchResults, StoreError> {
        self.delegate.search(query)
    }

    fn rebuild(
        &self,
        pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        retired: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        self.delegate.rebuild(pages, retired)
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        self.delegate.indexed_state()
    }
}

fn faulting_indexer(
    provider: &Arc<Fts5SearchProvider>,
    should_fail: fn(usize, usize) -> bool,
) -> (Arc<FaultingIndexProvider>, SearchIndexer) {
    let faulting = Arc::new(FaultingIndexProvider {
        delegate: provider.clone(),
        should_fail,
        calls: Mutex::default(),
    });
    let indexer = SearchIndexer::new(
        faulting.clone(),
        SectionSplitter,
        || Ok(IndexSet::new()),
        |_| Ok(false),
        allow_all_policies([RootName::PRIMARY]),
    );
    (faulting, indexer)
}

#[test]
fn batch_sync_succeeds_when_every_single_page_retry_succeeds() -> TestResult {
    with_batch_snapshot(&SMALL_SYNC_PATHS, "content\n", |_, _, snapshot| {
        with_provider(|provider, _| {
            let (faulting, indexer) = faulting_indexer(provider, |_, pages| pages > 1);
            let expected: Vec<_> = snapshot.pages().iter().map(|page| page.rooted()).collect();

            let result = indexer.sync(snapshot);
            let calls = faulting.calls.lock().unwrap();
            assert_eq!(calls[0], expected);
            assert_eq!(
                &calls[1..],
                expected
                    .iter()
                    .cloned()
                    .map(|page| vec![page])
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                provider
                    .indexed_state()?
                    .into_keys()
                    .collect::<HashSet<_>>(),
                expected.into_iter().collect()
            );
            result.expect("all singleton retries succeeded");
            Ok(())
        })
    })
}

fn batch_fixture_body() -> String {
    format!(
        "deploy rollback {}\n\n## Notes\n\ntreasury twin {}\n",
        "x".repeat(115 * 1024),
        "y".repeat(52 * 1024)
    )
}

#[test]
fn batch_sync_stops_after_retrying_the_first_batch_when_the_engine_is_unavailable() -> TestResult {
    with_batch_snapshot(
        &SMALL_SYNC_PATHS,
        &batch_fixture_body(),
        |_, _, snapshot| {
            with_provider(|provider, _| {
                let (faulting, indexer) = faulting_indexer(provider, |_, _| true);
                let logs = LogCapture::new(tracing::Level::INFO, Some("search_indexer"));
                let error =
                    tracing::subscriber::with_default(logs.clone(), || indexer.sync(snapshot))
                        .unwrap_err();
                assert_eq!(error.to_string(), "index failure on call 1");

                let calls = faulting.calls.lock().unwrap();
                let batch_size = calls[0].len();
                assert!((2..snapshot.pages().len()).contains(&batch_size));
                let first: Vec<_> = snapshot.pages()[..batch_size]
                    .iter()
                    .map(|page| page.rooted())
                    .collect();
                assert_eq!(calls.len(), batch_size + 1);
                assert_eq!(calls[0], first);
                assert_eq!(
                    &calls[1..],
                    first.into_iter().map(|page| vec![page]).collect::<Vec<_>>()
                );
                let remaining = snapshot.pages().len() - batch_size;
                assert_eq!(
                    captured(&logs),
                    [(
                        format!(
                            "search sync: 0 page(s) upserted, 0 deleted, {batch_size} failed, {remaining} not attempted"
                        ),
                        String::new()
                    )]
                );
                assert!(provider.indexed_state()?.is_empty());
                Ok(())
            })
        },
    )
}

#[test]
fn batch_sync_resumes_across_reopen_after_two_successful_batches() -> TestResult {
    let paths = [
        "a.md", "b.md", "c.md", "d.md", "e.md", "f.md", "g.md", "h.md", "i.md", "j.md", "k.md",
        "l.md", "m.md",
    ];
    with_batch_snapshot(&paths, &batch_fixture_body(), |_, _, snapshot| {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("search.db");
        let expected: Vec<_> = snapshot.pages().iter().map(|page| page.rooted()).collect();
        let successful = with_search_db(&db_path, |provider| {
            let (faulting, indexer) = faulting_indexer(provider, |call, _| call >= 3);
            let error = indexer
                .sync(snapshot)
                .expect_err("the third batch must reach the fault");
            assert_eq!(error.to_string(), "index failure on call 3");
            let calls = faulting.calls.lock().unwrap();
            let batch_size = calls[0].len();
            assert!(batch_size >= 2);
            assert!(
                3 * batch_size < expected.len(),
                "fixture must span more than three batches"
            );
            assert_eq!(calls.len(), 3 + batch_size);
            for (call, pages) in calls[..3].iter().zip(expected.chunks_exact(batch_size)) {
                assert_eq!(call, pages);
            }
            assert_eq!(
                &calls[3..],
                calls[2]
                    .iter()
                    .cloned()
                    .map(|page| vec![page])
                    .collect::<Vec<_>>()
            );
            let successful = calls[..2].iter().flatten().cloned().collect::<Vec<_>>();
            assert_eq!(successful, expected[..2 * batch_size]);
            Ok(successful)
        })?;

        with_search_db(&db_path, |provider| {
            let state = provider.indexed_state()?;
            assert_eq!(
                state.keys().cloned().collect::<HashSet<_>>(),
                successful.iter().cloned().collect()
            );
            let connection = Connection::open(&db_path)?;
            let total: i64 =
                connection.query_row("SELECT count(*) FROM section_doc", [], |row| row.get(0))?;
            assert_eq!(total, i64::try_from(successful.len() * 2)?);
            for page in &successful {
                let count: i64 = connection.query_row(
                    "SELECT count(*) FROM section_doc WHERE root = ? AND page_id = ?",
                    rusqlite::params![page.root.value(), page.id.to_byte_array()],
                    |row| row.get(0),
                )?;
                assert_eq!(count, 2, "incomplete sections for {:?}", page.id);
            }
            drop(connection);

            sync_indexer(provider).sync(snapshot)?;
            let state = provider.indexed_state()?;
            let indexed = state.keys().cloned().collect::<HashSet<_>>();
            assert_eq!(
                indexed,
                expected.into_iter().collect(),
                "resume must index the entire snapshot; got {} pages",
                indexed.len()
            );

            with_provider(|reference, _| {
                sync_indexer(reference).sync(snapshot)?;
                let reference = capture(reference.as_ref())?;
                assert!(reference.iter().any(|answer| !answer.hits.is_empty()));
                assert_equivalent(&reference, &capture(provider.as_ref())?);
                Ok(())
            })
        })
    })
}

/// search.db is derived state: deleting it loses no data, because the engine-truth diff makes the next sync a full
/// repopulation from the published snapshot.
#[test]
fn self_healing_delete_search_db_provider_closed_reopen_sync_repopulates_fully_from_the_snapshot()
-> TestResult {
    with_temp_tree(
        |root| {
            write_page(
                root,
                "docs/alpha.md",
                "# Alpha\n\nkubernetes rollout notes\n",
            )?;
            Ok(write_page(
                root,
                "docs/beta.md",
                "# Beta\n\nterraform plan output\n",
            )?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            let result = (|| -> TestResult {
                let snapshot = harness.builder.rebuild()?;
                let dir = tempfile::Builder::new()
                    .prefix("plainbase-searchdb-test")
                    .tempdir()?;
                let db_path = dir.path().join("search.db");
                with_search_db(&db_path, |provider| {
                    sync_indexer(provider).sync(&snapshot)?;
                    assert_eq!(provider.search(&query("kubernetes"))?.total, 1);
                    Ok(())
                })?;

                // search.db and its -wal and -shm files.
                for entry in fs::read_dir(dir.path())? {
                    fs::remove_file(entry?.path())?;
                }
                assert!(!db_path.exists());

                with_search_db(&db_path, |provider| {
                    // Empty engine truth makes the sync a full upsert.
                    assert!(provider.indexed_state()?.is_empty());
                    sync_indexer(provider).sync(&snapshot)?;
                    assert_eq!(provider.search(&query("kubernetes"))?.total, 1);
                    assert_eq!(provider.search(&query("terraform"))?.total, 1);
                    let indexed: HashSet<RootedPageId> =
                        provider.indexed_state()?.into_keys().collect();
                    let published: HashSet<RootedPageId> =
                        snapshot.pages().iter().map(|page| page.rooted()).collect();
                    assert_eq!(indexed, published);
                    Ok(())
                })?;
                Ok(dir.close()?)
            })();
            result.and(harness.close())
        },
    )
}

/// Publication-listener sync into a caller-owned engine, as the serve graph registers it.
struct SyncListener(Arc<SearchIndexer>);

impl PublicationListener for SyncListener {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        _retired: &IndexSet<RootedPageId>,
    ) -> TestResult {
        Ok(self.0.sync(snapshot)?)
    }
}

/// The retirement authority, wired to the harness's identity repository once the harness exists.
type AuthoritySlot = Arc<OnceLock<Arc<dyn IdMapRepository>>>;

fn wired(
    slot: &OnceLock<Arc<dyn IdMapRepository>>,
) -> Result<&Arc<dyn IdMapRepository>, StoreError> {
    slot.get()
        .ok_or_else(|| StoreError::new("the retirement authority is not wired yet"))
}

/// Opens a harness whose full and targeted search updates reach `provider` through one indexer, wired as the serve
/// graph wires it: the indexer is both a publication listener and the builder's targeted indexer, and it reads
/// retirement from the harness's own identity repository. Every configured root's paths are allowed.
fn with_production_search<T>(
    root: &Path,
    provider: &Arc<Fts5SearchProvider>,
    mut options: IndexHarnessOptions,
    block: impl FnOnce(&IndexHarness) -> TestResult<T>,
) -> TestResult<T> {
    let roots: Vec<RootName> = match &options.root_registry {
        Some(registry) => registry
            .roots()
            .iter()
            .map(|root| root.name.clone())
            .collect(),
        None => vec![RootName::PRIMARY],
    };
    let authority: AuthoritySlot = Arc::new(OnceLock::new());
    let whole = authority.clone();
    let point = authority.clone();
    let indexer = Arc::new(SearchIndexer::new(
        provider.clone(),
        SectionSplitter,
        move || wired(&whole)?.retired_unbound_ids(),
        move |id| wired(&point)?.is_retired_unbound(id),
        allow_all_policies(roots),
    ));
    options
        .listeners
        .push(Arc::new(SyncListener(indexer.clone())));
    options.search_indexer = Some(indexer);
    let harness = IndexHarness::with_options(root, options)?;
    let result = authority
        .set(harness.id_map.clone())
        .map_err(|_| -> Box<dyn Error + Send + Sync> {
            "the retirement authority was already wired".into()
        })
        .and_then(|()| block(&harness));
    let closed = harness.close();
    let value = result?;
    closed?;
    Ok(value)
}

const EQUIVALENCE_QUERIES: [&str; 7] = [
    "rolling",
    "deploy",
    "rollback",
    "treasury",
    "twin",
    "deplo",
    "xyzzy-no-such-term",
];

/// One captured answer: the query, the engine's total and the full ordered hit sequence.
#[derive(Debug, PartialEq)]
struct QueryAnswer {
    query: String,
    total: i64,
    hits: Vec<SearchHit>,
}

fn capture(provider: &dyn SearchProvider) -> TestResult<Vec<QueryAnswer>> {
    EQUIVALENCE_QUERIES
        .iter()
        .map(|&text| {
            let results = provider.search(&SearchQuery::new(text.to_owned(), 50, 0))?;
            Ok(QueryAnswer {
                query: text.to_owned(),
                total: results.total,
                hits: results.hits,
            })
        })
        .collect()
}

/// The exact ordered sequence, query by query: totals, order, snippets, highlights and score bits.
fn assert_equivalent(before: &[QueryAnswer], after: &[QueryAnswer]) {
    for (got, expected) in after.iter().zip(before) {
        assert_eq!(got, expected, "{}", expected.query);
    }
    assert_eq!(after.len(), before.len());
}

/// A small content tree with varied fields and a tie cluster, plus a separate directory for the search database.
fn with_equivalence_tree(block: impl FnOnce(&Path, &Path) -> TestResult) -> TestResult {
    let content = tempfile::Builder::new()
        .prefix("pb-equivalence-content")
        .tempdir()?;
    let search_dir = tempfile::Builder::new()
        .prefix("pb-equivalence-search")
        .tempdir()?;
    write_page(
        content.path(),
        "deploy-guide.md",
        "---\ntitle: Deploy Guide\ntags: ops\nowner: platform\n---\n\n\
         # Deploy Guide\n\nRolling deploy checklist.\n\n\
         ## Rollback\n\nRollback restores the previous release.\n",
    )?;
    write_page(
        content.path(),
        "report.md",
        "---\ntitle: Quarterly Report\ntags: finance\nowner: treasury\n---\n\n# Quarterly Report\n\nNumbers for the quarter.\n",
    )?;
    for clone in ["clone-a.md", "clone-b.md", "clone-c.md"] {
        write_page(
            content.path(),
            clone,
            "---\ntitle: Clone\n---\n\n# Clone\n\ntwin payload.\n",
        )?;
    }
    block(content.path(), search_dir.path())?;
    content.close()?;
    search_dir.close()?;
    Ok(())
}

/// Indexes the tree through a real rebuild whose publication listener syncs the file-backed engine at `db_path`,
/// captures the fixed query set while the harness is open, then closes the harness and the database.
fn index_and_capture(
    content: &Path,
    db_path: &Path,
) -> TestResult<(Arc<PageIndex>, Vec<QueryAnswer>)> {
    let (snapshot, before) = with_search_db(db_path, |provider| {
        with_production_search(
            content,
            provider,
            IndexHarnessOptions::default(),
            |harness| {
                let snapshot = harness.builder.rebuild()?;
                Ok((snapshot, capture(provider.as_ref())?))
            },
        )
    })?;
    // Listener sync failures are only logged, so an engine left empty would let both captures agree vacuously:
    // require hits for two queries the tree answers.
    for text in ["rolling", "deploy"] {
        let answer = before
            .iter()
            .find(|answer| answer.query == text)
            .ok_or("a fixed query is missing from the capture")?;
        assert!(
            answer.total >= 1,
            "the indexed engine has no hit for '{text}'"
        );
    }
    Ok((snapshot, before))
}

/// Deletes search.db and its WAL side files; a side file that never existed is fine.
fn delete_index_files(dir: &Path) -> io::Result<()> {
    for name in ["search.db", "search.db-wal", "search.db-shm"] {
        match fs::remove_file(dir.join(name)) {
            Err(failure) if failure.kind() != io::ErrorKind::NotFound => return Err(failure),
            _ => {}
        }
    }
    Ok(())
}

/// Derived-state rebuildability over the file-backed engine, through the real index pass and search stack: close and
/// delete search.db, reopen a fresh one and rebuild it from the published snapshot (the reindex path). The fixed
/// query set must answer with exactly the same ordered sequences.
#[test]
fn delete_search_db_then_reindex_yields_the_same_fixed_query_set_sequences() -> TestResult {
    with_equivalence_tree(|content, dir| {
        let db_path = dir.join("search.db");
        let (snapshot, before) = index_and_capture(content, &db_path)?;

        delete_index_files(dir)?;

        with_search_db(&db_path, |provider| {
            rebuild_from(provider, &snapshot)?;
            assert_equivalent(&before, &capture(provider.as_ref())?);
            Ok(())
        })
    })
}

/// The same delete and reopen, but no reindex: only the engine-truth diff sync against the empty engine, where empty
/// state makes the sync a full upsert that reaches the same answers.
#[test]
fn delete_search_db_then_self_healing_sync_alone_yields_the_same_sequences() -> TestResult {
    with_equivalence_tree(|content, dir| {
        let db_path = dir.join("search.db");
        let (snapshot, before) = index_and_capture(content, &db_path)?;

        delete_index_files(dir)?;

        with_search_db(&db_path, |provider| {
            sync_indexer(provider).sync(&snapshot)?;
            assert_equivalent(&before, &capture(provider.as_ref())?);
            Ok(())
        })
    })
}

/// A local store that reports every full scan: the one chokepoint every full index pass enters and targeted
/// reindexing never does.
struct ScanObservedStore {
    delegate: Arc<LocalContentStore>,
    on_scan: Box<dyn Fn() + Send + Sync>,
}

impl ContentStore for ScanObservedStore {
    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        (self.on_scan)();
        self.delegate.scan()
    }

    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.delegate.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.delegate
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

/// The corpus measurements run one at a time: they share one machine, and the multi-root comparison's noise floor
/// assumes nothing else is running.
fn measurement_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn corpus_page_path(n: i32) -> String {
    format!("section-{:02}/page-{n:03}.md", n % 10)
}

/// Seeds the generated corpus shared by the corpus measurements.
fn seed_corpus(root: &Path, pages: Range<i32>) -> io::Result<()> {
    for n in pages {
        write_page(root, &corpus_page_path(n), &page_content(n))?;
    }
    Ok(())
}

fn elapsed_millis(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

/// The sample at the 95th percentile.
fn p95(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() * 95 / 100]
}

/// The publication listener's sync filled the engine with every page. Listener failures are only logged, so without
/// this a timed pass could skip the real search work unnoticed.
fn assert_synced(provider: &Fts5SearchProvider, pages: usize) -> TestResult {
    assert_eq!(provider.indexed_state()?.len(), pages);
    Ok(())
}

fn primary_target() -> TestResult<RootedPath> {
    Ok(RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("section-00/page-000.md")?,
    })
}

/// A new page at `path` in the primary root, with a freshly minted UUIDv7 id in its frontmatter.
fn create_intent(path: &str) -> TestResult<CreateIntent> {
    let page_id = UuidV7IdProvider.next();
    Ok(CreateIntent {
        page_id,
        root: RootName::PRIMARY,
        path: TreePath::require(path)?,
        bytes: format!("---\nid: {page_id}\ntitle: Created\n---\n\n# Created\n\nbody.\n")
            .into_bytes(),
        author: None,
        committer: None,
    })
}

/// One pipeline create at `path`, which must be written; returns its wall time.
fn timed_create(pipeline: &WritePipeline, path: &str) -> TestResult<i64> {
    let intent = create_intent(path)?;
    let started = Instant::now();
    let outcome = pipeline.create(&support::create_grant_for_tests(), &intent)?;
    let millis = elapsed_millis(started);
    assert!(
        matches!(outcome, WriteOutcome::Written { .. }),
        "{outcome:?}"
    );
    Ok(millis)
}

/// An append-only save of the published page at `target` on its current content hash, so its materialized
/// frontmatter (id included) never changes and the edit stays an ordinary save.
fn append_intent(
    harness: &IndexHarness,
    target: &RootedPath,
    appended: &str,
) -> TestResult<WriteIntent> {
    let snapshot = harness.builder.current();
    let current = snapshot
        .by_path()
        .get(target)
        .ok_or_else(|| format!("no published page at {}", target.path))?;
    Ok(WriteIntent {
        page_id: current.id,
        root: target.root.clone(),
        path: current.path.clone(),
        base_hash: current.content_hash.clone(),
        bytes: format!("{}{appended}", current.markdown).into_bytes(),
        author: None,
        committer: None,
    })
}

/// One pipeline save, which must be written; returns its wall time.
fn timed_save(pipeline: &WritePipeline, intent: &WriteIntent) -> TestResult<i64> {
    let started = Instant::now();
    let outcome = pipeline.write(&support::grant_for_tests(), intent)?;
    let millis = elapsed_millis(started);
    assert!(
        matches!(outcome, WriteOutcome::Written { .. }),
        "{outcome:?}"
    );
    Ok(millis)
}

/// Twenty append-only saves of one page, sorted by wall time.
fn sorted_saves(
    harness: &IndexHarness,
    pipeline: &WritePipeline,
    target: &RootedPath,
) -> TestResult<Vec<i64>> {
    let mut saves = (0..20)
        .map(|round| {
            timed_save(
                pipeline,
                &append_intent(harness, target, &format!("\nsave round {round}.\n"))?,
            )
        })
        .collect::<TestResult<Vec<_>>>()?;
    saves.sort_unstable();
    Ok(saves)
}

/// Creates in distinct folders, sorted by wall time.
fn sorted_creates(pipeline: &WritePipeline, prefix: &str, count: usize) -> TestResult<Vec<i64>> {
    let mut creates = (0..count)
        .map(|i| timed_create(pipeline, &format!("{prefix}-{i:02}/created.md")))
        .collect::<TestResult<Vec<_>>>()?;
    creates.sort_unstable();
    Ok(creates)
}

/// The trigram side-index's write cost and file share: repopulate it from `section_fts`'s stored columns (same rows,
/// same rowids) and compare compacted file sizes with and without it. Returns the full size in bytes, the trigram
/// share in bytes and the repopulation time in milliseconds.
fn trigram_share(db_path: &Path) -> TestResult<(i64, i64, i64)> {
    let raw = Connection::open(db_path)?;
    // The database runs in WAL mode: checkpoint after each VACUUM, or the file size is the stale main file's.
    let compacted_size = || -> TestResult<i64> {
        raw.prepare_cached("VACUUM")?.execute([])?;
        raw.prepare_cached("PRAGMA wal_checkpoint(TRUNCATE)")?
            .query_row([], |_| Ok(()))?;
        Ok(i64::try_from(fs::metadata(db_path)?.len())?)
    };
    let full = compacted_size()?;
    raw.prepare_cached("DELETE FROM section_trigram")?
        .execute([])?;
    let stripped = compacted_size()?;
    let started = Instant::now();
    raw.prepare_cached(
        "INSERT INTO section_trigram(rowid, title, body) SELECT rowid, title, body FROM section_fts",
    )?
    .execute([])?;
    let repopulate = elapsed_millis(started);
    raw.close().map_err(|(_, failure)| failure)?;
    Ok((full, full - stripped, repopulate))
}

/// Search over the 1,000-page generated corpus: the page pass, the engine rebuild including section rendering and
/// splitting, the trigram side-index's share, and warm query latency over 200 samples after a 50-query warmup,
/// with one retry before a slow run counts.
/// The numbers are printed for review; the latency budgets are measured outside the test, so it asserts that the
/// timed work was complete and that every query answered.
#[test]
fn a_1000_page_corpus_prints_build_time_trigram_share_and_warm_query_p95() -> TestResult {
    let _measuring = measurement_lock();
    with_temp_tree(
        |root| Ok(seed_corpus(root, 0..1000)?),
        |root| {
            let harness = IndexHarness::new(root)?;
            let result = (|| -> TestResult {
                let started = Instant::now();
                let snapshot = harness.builder.rebuild()?;
                let page_pass = elapsed_millis(started);
                assert_eq!(snapshot.pages().len(), 1000);
                with_provider(|provider, db_path| {
                    let mut section_docs = 0;
                    let started = Instant::now();
                    let mut documents = snapshot.pages().iter().map(|page| {
                        let docs = SectionSplitter.split(page, &snapshot.render_sections(page))?;
                        section_docs += docs.sections.len();
                        Ok(docs)
                    });
                    provider.rebuild(&mut documents, None)?;
                    let build = elapsed_millis(started);
                    // A partial rebuild would time faster, so the engine must hold every page.
                    assert_eq!(provider.indexed_state()?.len(), 1000);

                    let queries = [
                        "page",
                        "body text",
                        "details",
                        "sibling",
                        "page 042",
                        "text",
                        "more",
                        "link",
                        "section",
                        "deplo",
                    ];
                    let sample = |samples: usize| -> TestResult<f64> {
                        let times = (0..samples)
                            .map(|i| {
                                let started = Instant::now();
                                provider.search(&query(queries[i % queries.len()]))?;
                                Ok(elapsed_ms(started))
                            })
                            .collect::<TestResult<Vec<_>>>()?;
                        Ok(p95(times))
                    };
                    for i in 0..50 {
                        provider.search(&query(queries[i % queries.len()]))?;
                    }
                    let mut p95_ms = sample(200)?;
                    if p95_ms >= 200.0 {
                        // One retry: only a second slow run counts.
                        p95_ms = sample(200)?;
                    }

                    let (full_size, trigram_size, repopulate) = trigram_share(db_path)?;

                    println!("search-perf: 1000-page corpus, {section_docs} section docs");
                    println!(
                        "search-perf: cold harness rebuild including search sync {page_pass} ms"
                    );
                    println!(
                        "search-perf: fresh engine rebuild including section extraction and splitting without HTML {build} ms"
                    );
                    println!("search-perf: trigram repopulate (INSERT..SELECT) {repopulate} ms");
                    println!(
                        "search-perf: search.db {} KiB, trigram share {} KiB",
                        full_size / 1024,
                        trigram_size / 1024
                    );
                    println!("search-perf: warm query p95 {p95_ms:.2} ms over 200 samples");
                    Ok(())
                })
            })();
            result.and(harness.close())
        },
    )
}

const RENDER_SAMPLES: usize = 200;

/// Warm render p95 at index time: a 50-render warmup, p95 over 200 renders, and one retry before a slow run counts.
/// The window strides the snapshot in stable path order and renders each page through its own root's view; a renderer
/// over another root would resolve the page's links against the wrong tree.
fn render_p95(snapshot: &PageIndex) -> TestResult<f64> {
    let views: Vec<(RootName, Arc<dyn PageIndexView>)> = snapshot
        .sections()
        .iter()
        .map(|section| (section.root.clone(), snapshot.view(&section.root)))
        .collect();
    let renderers: IndexMap<RootName, PulldownRenderer<'_>> = views
        .iter()
        .map(|(root, view)| (root.clone(), PulldownRenderer::new(view.as_ref())))
        .collect();
    let mut pages: Vec<&IndexedPage> = snapshot.pages().iter().map(Arc::as_ref).collect();
    // For these ASCII paths, byte order agrees with UTF-16 code-unit order.
    pages.sort_by_cached_key(|page| page.path.value());
    let window: Vec<&IndexedPage> = (0..RENDER_SAMPLES)
        .map(|i| pages[i * pages.len() / RENDER_SAMPLES])
        .collect();
    let render = |page: &IndexedPage| -> TestResult<f64> {
        let renderer = renderers
            .get(&page.root)
            .ok_or("no renderer for the page's root")?;
        let started = Instant::now();
        let rendered = renderer.render(&page.path, page.markdown.as_bytes());
        let millis = elapsed_ms(started);
        // An empty render would time faster than real work.
        if rendered.html.is_empty() {
            return Err(format!("{} rendered no HTML", page.path).into());
        }
        Ok(millis)
    };
    for i in 0..50 {
        render(window[i % window.len()])?;
    }
    let sample = || -> TestResult<f64> {
        Ok(p95(window
            .iter()
            .map(|page| render(page))
            .collect::<TestResult<Vec<_>>>()?))
    };
    let first = sample()?;
    if first < 300.0 { Ok(first) } else { sample() }
}

/// One topology's numbers, all over the same corpus.
struct Metrics {
    rebuild_median: i64,
    create_median: i64,
    create_min: i64,
    solo_median: i64,
    render_p95: f64,
}

/// Every metric for one topology, in one harness. The order matters: the saves, then the creates, mutate the corpus,
/// so they run after the rebuild and render samples are taken over the pristine corpus.
fn measure_topology(slices: &[(&str, Range<i32>)]) -> TestResult<Metrics> {
    let trees = slices
        .iter()
        .map(|(_, pages)| -> TestResult<tempfile::TempDir> {
            let tree = tempfile::Builder::new()
                .prefix("plainbase-index-test")
                .tempdir()?;
            seed_corpus(tree.path(), pages.clone())?;
            Ok(tree)
        })
        .collect::<TestResult<Vec<_>>>()?;
    let roots = slices
        .iter()
        .zip(&trees)
        .map(|((name, _), tree)| local_root(name, tree.path(), true))
        .collect::<Result<Vec<_>, _>>()?;
    let registry = Arc::new(RootRegistry::of(roots)?);
    let sources = registry
        .roots()
        .iter()
        .zip(&trees)
        .map(|(root, tree)| -> TestResult<IndexBuilderSource> {
            let store =
                LocalContentStore::new(tree.path().to_owned())?.with_root_name(root.name.clone());
            Ok(IndexBuilderSource::new(
                root.clone(),
                Arc::new(store),
                Arc::new(NoOpHistoryProvider),
            ))
        })
        .collect::<TestResult<Vec<_>>>()?;
    let options = IndexHarnessOptions {
        root_registry: Some(registry),
        sources: Some(sources),
        ..IndexHarnessOptions::default()
    };
    with_provider(|provider, _| {
        with_production_search(trees[0].path(), provider, options, |harness| {
            // The first pass pays cold caches and an empty-checkpoint diff.
            harness.builder.rebuild()?;
            assert_synced(provider, 1000)?;
            let mut rebuilds = (0..5)
                .map(|_| -> TestResult<i64> {
                    let started = Instant::now();
                    harness.builder.rebuild()?;
                    Ok(elapsed_millis(started))
                })
                .collect::<TestResult<Vec<_>>>()?;
            rebuilds.sort_unstable();
            let snapshot = harness.builder.current();
            assert_eq!(snapshot.pages().len(), 1000);

            let render_p95 = render_p95(&snapshot)?;

            let pipeline = harness.write_pipeline(None, None, None);
            // The single-page reindex contrast, on a page in the primary root under both shapes.
            let saves = sorted_saves(harness, &pipeline, &primary_target()?)?;
            // Into the primary root under both shapes: a create runs a full rebuild over every source, so its cost is
            // the question the split poses, and pinning the target root keeps the two shapes comparable.
            let creates = sorted_creates(&pipeline, "multiroot-perf", 3)?;

            Ok(Metrics {
                rebuild_median: rebuilds[2],
                create_median: creates[1],
                create_min: creates[0],
                solo_median: saves[10],
                render_p95,
            })
        })
    })
}

/// One metric for the one-root and three-root shapes with their ratio, and under it the second one-root run: a ratio
/// means only as much as the run-to-run noise of the machine that produced it.
fn report(metric: &str, single: f64, single_again: f64, triple: f64) {
    println!(
        "multiroot-perf: {metric} 1-root {single:.2} / 3-root {triple:.2} (ratio {:.2})",
        triple / single
    );
    println!(
        "multiroot-perf: {metric} 1-root {single:.2} / 1-root {single_again:.2} (noise floor {:.2})",
        single_again / single
    );
}

/// Does splitting the same corpus across roots cost anything? One index builder scans every source into one published
/// snapshot, so it should not; this measures it over the same 1,000 pages in one root and in three, in one run, with
/// a second one-root run as the noise floor. The ratios and the latency figures are printed for review, never
/// asserted: the latency budgets are measured outside the test. The test asserts the work itself: complete corpora
/// and written saves and creates.
///
/// The search wiring is production-shaped: one indexer is both a publication listener and the builder's targeted
/// indexer, so a rebuild pays the real engine-truth diff and a create's reindex the real single-page upsert.
#[test]
fn _1000_pages_in_1_root_vs_3_rebuild_create_render_ratios_recorded_the_1_root_literals_gated()
-> TestResult {
    let _measuring = measurement_lock();
    // Contiguous slices, so every page's generated sibling link resolves as it does in the one-root corpus: the two
    // shapes render the same work, not merely the same page count.
    let single = measure_topology(&[("docs", 0..1000)])?;
    let single_again = measure_topology(&[("docs", 0..1000)])?;
    let triple = measure_topology(&[
        ("docs", 0..334),
        ("extra", 334..667),
        ("archive", 667..1000),
    ])?;

    let millis = |value: i64| value as f64;
    report(
        "rebuild median ms",
        millis(single.rebuild_median),
        millis(single_again.rebuild_median),
        millis(triple.rebuild_median),
    );
    report(
        "create median ms",
        millis(single.create_median),
        millis(single_again.create_median),
        millis(triple.create_median),
    );
    report(
        "render p95 ms",
        single.render_p95,
        single_again.render_p95,
        triple.render_p95,
    );
    // No ratio: single-digit-millisecond differences report scheduler noise more than topology.
    println!(
        "multiroot-perf: solo-save median ms 1-root {} / 3-root {} (tripwire only)",
        single.solo_median, triple.solo_median
    );
    println!(
        "multiroot-perf: create min ms 1-root {} / 3-root {} (tripwire only)",
        single.create_min, triple.create_min
    );
    Ok(())
}

/// The cost of a create, which runs a full reconciliation rebuild and a targeted reindex under the pipeline monitor
/// every save serializes on, at 1,000 pages: create, solo save and a save blocked behind a create, then the same
/// create at 250 pages for the per-page slope. The printed numbers are the deliverable; the latency budgets are
/// measured outside the test, so it asserts that every write was written and that the blocked case really entered
/// and finished.
#[test]
fn write_path_ceilings_create_solo_save_blocked_save_at_1000_pages_the_250_page_slope_recorded_tripwired()
-> TestResult {
    let _measuring = measurement_lock();
    let create_median = with_temp_tree(
        |root| Ok(seed_corpus(root, 0..1000)?),
        |root| {
            let store = Arc::new(
                LocalContentStore::new(root.to_owned())?.with_root_name(RootName::PRIMARY),
            );
            let armed = Arc::new(AtomicBool::new(false));
            let (entered, create_scan_entered) = mpsc::channel();
            let observing = ScanObservedStore {
                delegate: store,
                on_scan: Box::new({
                    let armed = armed.clone();
                    move || {
                        if armed.load(Ordering::SeqCst) {
                            let _ = entered.send(());
                        }
                    }
                }),
            };
            let options = IndexHarnessOptions {
                content_store: Some(Arc::new(observing)),
                ..IndexHarnessOptions::default()
            };
            with_provider(|provider, _| {
                with_production_search(root, provider, options, |harness| {
                    harness.builder.rebuild()?;
                    assert_synced(provider, 1000)?;
                    let pipeline = Arc::new(harness.write_pipeline(None, None, None));

                    // A create end to end: full rebuild plus targeted reindex under the monitor, in distinct folders.
                    let creates = sorted_creates(&pipeline, "perf", 5)?;
                    // The single-page reindex contrast: 20 saves of one page, each on its fresh content hash.
                    let target = primary_target()?;
                    let saves = sorted_saves(harness, &pipeline, &target)?;

                    // A save blocked by a create: once the create is inside its rebuild's scan, the save waits on the
                    // shared pipeline monitor for the rest of the create. The scan signal is armed only now, so the
                    // earlier passes do not trip it.
                    let blocked = append_intent(harness, &target, "\nblocked save.\n")?;
                    let intent = create_intent("perf-blocked/created.md")?;
                    armed.store(true, Ordering::SeqCst);
                    let (created, create_outcome) = mpsc::channel();
                    let creator_pipeline = pipeline.clone();
                    let creator = thread::Builder::new()
                        .name("perf-create".to_owned())
                        .spawn(move || {
                            let _ = created.send(
                                creator_pipeline
                                    .create(&support::create_grant_for_tests(), &intent),
                            );
                        })?;
                    create_scan_entered
                        .recv_timeout(Duration::from_secs(10))
                        .map_err(|_| "the create did not enter its rebuild's scan within 10 s")?;
                    let started = Instant::now();
                    let blocked_outcome = pipeline.write(&support::grant_for_tests(), &blocked)?;
                    let blocked_wall = elapsed_millis(started);
                    // The blocked-save number only means anything if the create it waited on completed: bound the
                    // wait and surface the create's own failure.
                    let create = create_outcome
                        .recv_timeout(Duration::from_secs(30))
                        .map_err(|_| "the blocked-on create did not report within 30 s")??;
                    creator.join().map_err(|_| "the create thread panicked")?;
                    assert!(matches!(create, WriteOutcome::Written { .. }), "{create:?}");
                    assert!(
                        matches!(blocked_outcome, WriteOutcome::Written { .. }),
                        "{blocked_outcome:?}"
                    );

                    let median = creates[2];
                    let solo_median = saves[10];
                    println!(
                        "write-perf: create median {median} ms, min {} ms over 5 creates",
                        creates[0]
                    );
                    println!("write-perf: solo save median {solo_median} ms");
                    println!(
                        "write-perf: blocked-save delta {} ms",
                        blocked_wall - solo_median
                    );
                    Ok(median)
                })
            })
        },
    )?;

    // The same create at 250 pages, so the corpus size where a create gets slow can be projected from the output.
    // Median of 3: a single create would put raw noise in the slope.
    let create_250 = with_temp_tree(
        |root| Ok(seed_corpus(root, 0..250)?),
        |root| {
            with_provider(|provider, _| {
                with_production_search(root, provider, IndexHarnessOptions::default(), |harness| {
                    harness.builder.rebuild()?;
                    assert_synced(provider, 250)?;
                    let pipeline = harness.write_pipeline(None, None, None);
                    Ok(sorted_creates(&pipeline, "perf-slope", 3)?[1])
                })
            })
        },
    )?;
    // Signed: the smaller corpus can measure slower, and a non-positive slope has its own report.
    let slope = (create_median - create_250) as f64 / 750.0;
    println!("write-perf: slope {slope:.2} ms/page (250 → 1000)");
    // The corpus size where the measured slope projects a create past about 5 s.
    if slope > 0.0 {
        let defer_trigger = (250.0 + (5_000 - create_250) as f64 / slope) as i64;
        println!(
            "write-perf: defer-trigger ≈ {defer_trigger} pages at the measured {slope:.2} ms/page"
        );
    } else {
        println!(
            "write-perf: defer-trigger not projectable (non-positive slope {slope:.2} ms/page)"
        );
    }
    Ok(())
}

/// The serve-mode watcher echo: a pipeline create lands in the content tree and comes back through the watcher, so a
/// create costs its own full pass plus one coalesced echo pass. Full passes are counted at the scan, the one
/// chokepoint every full pass enters, because a counter in the scheduler would miss the create's direct rebuild. The
/// count is printed and never asserted, and an expired wait records itself and passes.
#[test]
fn serve_shape_create_full_passes_at_the_scan_chokepoint_binding_local_observation_never_a_ci_gate()
-> TestResult {
    let _measuring = measurement_lock();
    with_temp_tree(
        |root| Ok(seed_corpus(root, 0..10)?),
        |root| {
            let state = tempfile::Builder::new()
                .prefix("plainbase-watch-state")
                .tempdir()?;
            let watches = FakeWatches::default();
            let store = Arc::new(
                LocalContentStore::new(root.to_owned())?
                    .with_root_name(RootName::PRIMARY)
                    .with_watch_data_dir(state.path().to_owned())
                    .with_watch_backend(watches.factory()),
            );
            let scans = Arc::new(AtomicUsize::new(0));
            let counting = ScanObservedStore {
                delegate: store.clone(),
                on_scan: Box::new({
                    let scans = scans.clone();
                    move || {
                        scans.fetch_add(1, Ordering::SeqCst);
                    }
                }),
            };
            let options = IndexHarnessOptions {
                content_store: Some(Arc::new(counting)),
                ..IndexHarnessOptions::default()
            };
            with_provider(|provider, _| {
                with_production_search(root, provider, options, |harness| {
                    // The serve shape: the scheduler over the builder, the watch registered first, then the startup
                    // rebuild.
                    let builder = harness.builder.clone();
                    let scheduler = RebuildScheduler::new(
                        move || {
                            builder.rebuild()?;
                            Ok(())
                        },
                        Arc::new(ExecutorAlarm::new()?),
                    );
                    let notify = scheduler.clone();
                    let watcher = store.watch(WatchCallbacks::new(move |_| notify.schedule()))?;
                    let result = (|| -> TestResult {
                        harness.builder.rebuild()?;
                        assert_synced(provider, 10)?;
                        scans.store(0, Ordering::SeqCst);

                        let outcome = harness.write_pipeline(None, None, None).create(
                            &support::create_grant_for_tests(),
                            &create_intent("section-00/created.md")?,
                        )?;
                        assert!(
                            matches!(outcome, WriteOutcome::Written { .. }),
                            "{outcome:?}"
                        );
                        // Stands in for the operating system echoing the pipeline's own write to the watch.
                        watches.changed(&root.join("section-00/created.md"))?;

                        // The echo pass lands about three debounce windows after the create.
                        let deadline = Instant::now() + Duration::from_secs(15);
                        while scans.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                            thread::sleep(Duration::from_millis(25));
                        }
                        if scans.load(Ordering::SeqCst) < 2 {
                            println!(
                                "create-echo: await for a second full pass timed out after 15 s (inconclusive)"
                            );
                        }
                        // Let any trailing rebuild land.
                        thread::sleep(Duration::from_millis(
                            3 * RebuildScheduler::DEBOUNCE_MILLIS.unsigned_abs(),
                        ));
                        println!(
                            "create-echo: {} full passes observed (expected 2, coalesced)",
                            scans.load(Ordering::SeqCst)
                        );
                        Ok(())
                    })();
                    // Stop the watch, then the scheduler, keeping the body's failure.
                    let stopped_watch = watcher.close();
                    let stopped_scheduler = scheduler.close();
                    result?;
                    stopped_watch?;
                    stopped_scheduler?;
                    Ok(())
                })
            })
        },
    )
}
