//! Port of `server/src/main/kotlin/com/plainbase/frameworks/search/Fts5RebuildExclusions.kt`.

use crate::sqldelight::rows::store_error;

use indexmap::IndexSet;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::RootedPageId;
use rusqlite::{Connection, params};

/// Writer-local scratch state for a bounded generation rebuild exclusion set.
///
/// The TEMP table belongs to the SQLite writer connection and is never durable search authority.
/// The fixed two-parameter INSERT bounds SQLite variables per statement. Unlike JDBC's batches of
/// at most 256 queued entries, rusqlite executes each entry immediately, so no queued batch needs
/// clearing after a flush and memory use never grows with the exclusion count.
/// Call both operations on the writer inside the rebuild transaction: stage resets and populates
/// the table; clear runs after carry/publication work, before a successful commit. A rollback
/// restores the TEMP table to its pre-rebuild state.
// TEMP state stays on the supplied connection; SearchDb::write serializes its writer.
#[derive(Debug)]
pub struct Fts5RebuildExclusions;

impl Fts5RebuildExclusions {
    // SQL failures propagate through the search provider, indexer and index builder to the reindex
    // command (exit 1) or the HTTP layer (500). Keep the SQL cause as StoreError until that boundary.
    pub fn stage(
        connection: &Connection,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), StoreError> {
        connection
            .prepare_cached(
                "CREATE TEMP TABLE IF NOT EXISTS rebuild_exclusion(\
                 root TEXT NOT NULL, page_id BLOB NOT NULL, PRIMARY KEY(root, page_id))",
            )
            .map_err(store_error)?
            .execute([])
            .map_err(store_error)?;
        Self::clear(connection)?;
        if retired.is_empty() {
            return Ok(());
        }

        let mut statement = connection
            .prepare_cached("INSERT INTO temp.rebuild_exclusion(root, page_id) VALUES (?, ?)")
            .map_err(store_error)?;
        // Preserve the supplied set's iteration order without sorting, as the JVM server does.
        for rooted in retired {
            // Match the JVM server's 16 msb||lsb bytes: to_byte_array yields that layout and
            // [u8; 16] binds as a BLOB, never UUID text.
            statement
                .execute(params![rooted.root.value(), rooted.id.to_byte_array()])
                .map_err(store_error)?;
        }
        Ok(())
    }

    // SQL failures propagate through the search provider to the same rebuild boundary as stage;
    // the caller's transaction owns rollback, including TEMP-table restoration.
    pub fn clear(connection: &Connection) -> Result<(), StoreError> {
        connection
            .prepare_cached("DELETE FROM temp.rebuild_exclusion")
            .map_err(store_error)?
            .execute([])
            .map_err(store_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use plainbase_domain::page::PageId;
    use plainbase_domain::root::RootName;
    use rusqlite::limits::Limit;
    use uuid::Uuid;

    use super::*;
    use crate::search::{SearchDb, transaction};

    const SIZES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rebuild-exclusions/sizes.tsv"
    ));
    const ROOTED: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rebuild-exclusions/rooted.tsv"
    ));

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let directory = std::env::temp_dir().join(format!(
                "plainbase-rebuild-exclusions-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn path(&self) -> PathBuf {
            self.0.join("search.db")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn rooted_cases() -> IndexSet<RootedPageId> {
        let cases: IndexSet<_> = ROOTED
            .lines()
            .map(|line| {
                let (root, id) = line.split_once('\t').unwrap();
                RootedPageId {
                    root: RootName::require(root).unwrap(),
                    id: PageId::require(id).unwrap(),
                }
            })
            .collect();
        assert_eq!(cases.len(), 3);
        cases
    }

    fn exclusions(size: usize) -> IndexSet<RootedPageId> {
        (0..size)
            .map(|ordinal| RootedPageId {
                root: RootName::PRIMARY,
                id: PageId::of_uuid(Uuid::from_u128(ordinal as u128)),
            })
            .collect()
    }

    fn rows(connection: &Connection) -> IndexSet<RootedPageId> {
        connection
            .prepare("SELECT root, page_id FROM temp.rebuild_exclusion ORDER BY rowid")
            .unwrap()
            .query_map([], |row| {
                let root: String = row.get(0)?;
                let id: Vec<u8> = row.get(1)?;
                Ok(RootedPageId {
                    root: RootName::require(&root).unwrap(),
                    id: PageId::from_byte_array(&id).unwrap(),
                })
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn temp_table_count(connection: &Connection) -> i64 {
        connection
            .query_row(
                "SELECT count(*) FROM sqlite_temp_master WHERE name='rebuild_exclusion'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn stage_and_clear_every_requested_size_with_only_two_sql_variables() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        let sizes: Vec<usize> = SIZES.lines().map(|line| line.parse().unwrap()).collect();
        assert_eq!(sizes.len(), 6);
        db.write(|connection| {
            connection
                .set_limit(Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 2)
                .unwrap();
            for size in sizes {
                transaction(connection, || {
                    Fts5RebuildExclusions::stage(connection, &rooted_cases())?;
                    let retired = exclusions(size);
                    Fts5RebuildExclusions::stage(connection, &retired)?;
                    assert_eq!(rows(connection), retired, "size {size}");
                    Fts5RebuildExclusions::clear(connection)?;
                    assert!(rows(connection).is_empty());
                    Ok::<_, StoreError>(())
                })?;
            }
            Ok::<_, StoreError>(())
        })
        .unwrap();
        db.close().unwrap();
    }

    #[test]
    fn stage_preserves_supplied_order_root_qualification_and_uuid_blob_bytes() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        db.write(|connection| {
            transaction(connection, || {
                let retired = rooted_cases();
                Fts5RebuildExclusions::stage(connection, &retired)?;
                assert!(rows(connection).iter().eq(retired.iter()));
                let actual: Vec<(String, String)> = connection
                    .prepare("SELECT root, hex(page_id) FROM temp.rebuild_exclusion ORDER BY rowid")
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                for ((root, blob), expected) in actual.iter().zip(ROOTED.lines()) {
                    let (expected_root, id) = expected.split_once('\t').unwrap();
                    assert_eq!(root, expected_root);
                    assert_eq!(*blob, id.replace('-', "").to_ascii_uppercase());
                }
                Fts5RebuildExclusions::clear(connection)
            })
        })
        .unwrap();
        db.close().unwrap();
    }

    #[test]
    fn failed_population_restores_the_sentinel_and_the_same_writer_retries() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        db.write(|connection| {
            let sentinel = rooted_cases();
            Fts5RebuildExclusions::stage(connection, &sentinel)?;
            connection
                .execute_batch(
                    "CREATE TEMP TRIGGER fail_population BEFORE INSERT ON rebuild_exclusion
                     WHEN (SELECT count(*) FROM rebuild_exclusion) >= 256 BEGIN
                     SELECT RAISE(ABORT, 'injected population failure'); END",
                )
                .unwrap();
            let failure = transaction(connection, || {
                Fts5RebuildExclusions::stage(connection, &exclusions(257))
            })
            .unwrap_err();
            assert!(failure.to_string().contains("injected population failure"));
            assert!(failure.source().unwrap().is::<rusqlite::Error>());
            assert!(rows(connection).iter().eq(sentinel.iter()));
            connection
                .execute_batch("DROP TRIGGER fail_population")
                .unwrap();
            transaction(connection, || {
                let retired = exclusions(600);
                Fts5RebuildExclusions::stage(connection, &retired)?;
                assert_eq!(rows(connection), retired);
                Fts5RebuildExclusions::clear(connection)
            })?;
            assert!(rows(connection).is_empty());
            Ok::<_, StoreError>(())
        })
        .unwrap();
        db.close().unwrap();
    }

    #[test]
    fn temp_state_is_writer_local_non_durable_and_creation_rolls_back() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        db.write(|connection| {
            let failure = transaction(connection, || {
                Fts5RebuildExclusions::stage(connection, &rooted_cases())?;
                Err::<(), _>(StoreError::new("failure after staging"))
            })
            .unwrap_err();
            assert_eq!(failure.to_string(), "failure after staging");
            assert_eq!(temp_table_count(connection), 0);
            transaction(connection, || {
                Fts5RebuildExclusions::stage(connection, &rooted_cases())
            })?;
            assert_eq!(temp_table_count(connection), 1);
            let durable: i64 = connection
                .query_row(
                    "SELECT count(*) FROM main.sqlite_master WHERE name='rebuild_exclusion'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(durable, 0);
            Ok::<_, StoreError>(())
        })
        .unwrap();
        db.read(|connection| {
            assert_eq!(temp_table_count(connection), 0);
            Ok::<_, StoreError>(())
        })
        .unwrap();
        db.close().unwrap();
        let db = SearchDb::new(&fixture.path()).unwrap();
        db.write(|connection| {
            assert_eq!(temp_table_count(connection), 0);
            transaction(connection, || {
                Fts5RebuildExclusions::stage(connection, &IndexSet::new())?;
                assert!(rows(connection).is_empty());
                Fts5RebuildExclusions::clear(connection)
            })
        })
        .unwrap();
        db.close().unwrap();
    }

    #[test]
    fn clear_requires_an_existing_temp_table_and_preserves_the_sql_error() {
        let fixture = Fixture::new();
        let db = SearchDb::new(&fixture.path()).unwrap();
        let failure = db.write(Fts5RebuildExclusions::clear).unwrap_err();
        assert!(failure.to_string().contains("no such table"));
        assert!(failure.source().unwrap().is::<rusqlite::Error>());
        db.close().unwrap();
    }

    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use indexmap::IndexMap;
    use plainbase_domain::content::TreePath;
    use plainbase_domain::search::{
        PageDocuments, PageStreamError, RebuildError, SearchProvider, SearchQuery, SearchResults,
        SectionDocument,
    };
    use rusqlite::StatementStatus;

    use crate::search::Fts5SearchProvider;

    const PAGES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rebuild-exclusions/pages.tsv"
    ));
    const EXCLUSION_INSERT_SQL: &str =
        "INSERT INTO temp.rebuild_exclusion(root, page_id) VALUES (?, ?)";
    const WAIT: Duration = Duration::from_secs(10);

    fn with_provider(block: impl FnOnce(&Fts5SearchProvider, &Arc<SearchDb>)) {
        let fixture = Fixture::new();
        let db = Arc::new(SearchDb::new(&fixture.path()).unwrap());
        block(&Fts5SearchProvider::new(Arc::clone(&db)), &db);
        db.close().unwrap();
    }

    fn pages(corpus: &str) -> Vec<PageDocuments> {
        // Hand-written test inputs, not oracle output, so no generator program sits beside them.
        assert_eq!(PAGES.lines().count(), 58);
        let pages: Vec<_> = PAGES
            .lines()
            .filter_map(|line| {
                let fields: Vec<_> = line.split('\t').collect();
                assert_eq!(fields.len(), 7);
                if fields[0] != corpus {
                    return None;
                }
                let id = rooted(fields[1].parse().unwrap()).id;
                let path = TreePath::require(fields[5]).unwrap();
                Some(PageDocuments {
                    page_id: id,
                    content_hash: fields[4].to_owned(),
                    root: RootName::require(fields[2]).unwrap(),
                    path: path.clone(),
                    sections: vec![SectionDocument {
                        page_id: id,
                        heading_id: None,
                        title: fields[3].to_owned(),
                        heading: None,
                        heading_path: Vec::new(),
                        body: fields[6].to_owned(),
                        tags: Vec::new(),
                        owner: None,
                        aliases: Vec::new(),
                        path,
                        status: "active".to_owned(),
                    }],
                })
            })
            .collect();
        assert!(!pages.is_empty(), "unknown corpus {corpus}");
        pages
    }

    fn rooted(number: u32) -> RootedPageId {
        // The last UUID group carries the number, so byte order equals numeric order.
        RootedPageId {
            root: RootName::PRIMARY,
            id: PageId::require(&format!("0197aaaa-0000-7000-8000-{number:012x}")).unwrap(),
        }
    }

    fn cross_root() -> RootedPageId {
        RootedPageId {
            root: RootName::require("extra").unwrap(),
            ..rooted(1)
        }
    }

    fn retirement_set(size: u32) -> IndexSet<RootedPageId> {
        (1..=size)
            .map(|ordinal| {
                rooted(match ordinal {
                    1 => 1,
                    2 => 3,
                    255 | 256 | 257 | 512 | 513 | 600 => ordinal,
                    _ => 10_000 + ordinal,
                })
            })
            .collect()
    }

    fn sizes() -> Vec<u32> {
        let sizes: Vec<_> = SIZES.lines().map(|line| line.parse().unwrap()).collect();
        assert_eq!(sizes.len(), 6);
        sizes
    }

    fn rebuild(
        provider: &Fts5SearchProvider,
        pages: Vec<PageDocuments>,
        retired: Option<IndexSet<RootedPageId>>,
    ) {
        provider
            .rebuild(&mut pages.into_iter().map(Ok), retired)
            .unwrap();
    }

    fn search(provider: &Fts5SearchProvider, text: &str) -> SearchResults {
        provider
            .search(&SearchQuery::new(text.to_owned(), 20, 0))
            .unwrap()
    }

    fn hits(provider: &Fts5SearchProvider, text: &str) -> Vec<RootedPageId> {
        search(provider, text)
            .hits
            .into_iter()
            .map(|hit| RootedPageId {
                root: hit.root,
                id: hit.page_id,
            })
            .collect()
    }

    fn keys(provider: &Fts5SearchProvider) -> IndexSet<RootedPageId> {
        provider.indexed_state().unwrap().into_keys().collect()
    }

    fn hashes(provider: &Fts5SearchProvider) -> IndexMap<RootedPageId, String> {
        provider
            .indexed_state()
            .unwrap()
            .into_iter()
            .map(|(key, state)| (key, state.content_hash))
            .collect()
    }

    fn set_variable_limit(db: &SearchDb, limit: i32) {
        db.write(|connection| {
            connection
                .set_limit(Limit::SQLITE_LIMIT_VARIABLE_NUMBER, limit)
                .unwrap();
            Ok::<_, StoreError>(())
        })
        .unwrap();
    }

    fn writer_sql(db: &SearchDb, sql: &str) {
        db.write(|connection| connection.execute_batch(sql).map_err(store_error))
            .unwrap();
    }

    fn writer_rows(db: &SearchDb) -> IndexSet<RootedPageId> {
        db.write(|connection| Ok::<_, StoreError>(rows(connection)))
            .unwrap()
    }

    fn writer_table_count(db: &SearchDb) -> i64 {
        db.write(|connection| Ok::<_, StoreError>(temp_table_count(connection)))
            .unwrap()
    }

    fn generation(connection: &Connection) -> i64 {
        connection
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM search_meta WHERE key='active_generation'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn page_rows(connection: &Connection, generation: i64) -> IndexSet<RootedPageId> {
        connection
            .prepare("SELECT root, page_id FROM search_page WHERE generation = ?")
            .unwrap()
            .query_map([generation], |row| {
                let root: String = row.get(0)?;
                let id: Vec<u8> = row.get(1)?;
                Ok(RootedPageId {
                    root: RootName::require(&root).unwrap(),
                    id: PageId::from_byte_array(&id).unwrap(),
                })
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn _600_rooted_exclusions_publish_the_expected_carried_and_fresh_corpus_under_a_999_variable_writer_limit()
     {
        with_provider(|provider, db| {
            rebuild(provider, pages("large-old"), None);
            set_variable_limit(db, 999);
            let retired = (1..=600)
                .map(|ordinal| {
                    rooted(match ordinal {
                        1 => 1,
                        2 => 3,
                        256 | 257 | 512 | 513 | 600 => ordinal,
                        _ => 10_000 + ordinal,
                    })
                })
                .collect();
            rebuild(provider, pages("large-new"), Some(retired));
            assert_eq!(
                hashes(provider),
                [
                    (rooted(2), "sha256:2".to_owned()),
                    (cross_root(), "sha256:1".to_owned()),
                    (rooted(3), "sha256:new-3".to_owned()),
                    (rooted(99), "sha256:99".to_owned()),
                ]
                .into_iter()
                .collect::<IndexMap<_, _>>()
            );
            assert_eq!(search(provider, "retiredtoken").total, 0);
            assert_eq!(search(provider, "supersededtoken").total, 0);
            assert_eq!(search(provider, "boundarytoken256").total, 0);
            assert_eq!(search(provider, "boundarytoken600").total, 0);
            assert_eq!(hits(provider, "carrytoken"), vec![rooted(2)]);
            assert_eq!(hits(provider, "crossroottoken"), vec![cross_root()]);
            assert_eq!(hits(provider, "replacementtoken"), vec![rooted(3)]);
            assert_eq!(hits(provider, "freshnewtoken"), vec![rooted(99)]);
            assert_eq!(hits(provider, "ryneed"), vec![rooted(2)]);
        });
    }

    #[test]
    fn all_selected_exclusion_sizes_preserve_rooted_carry_supersession_and_primary_trigram_search_state()
     {
        for size in sizes() {
            with_provider(|provider, db| {
                let old = pages("matrix-old");
                let incoming = pages("matrix-new");
                let retired = retirement_set(size);
                let expected: IndexMap<_, _> = old
                    .iter()
                    .filter(|page| {
                        !retired
                            .iter()
                            .any(|key| key.root == page.root && key.id == page.page_id)
                            && !incoming
                                .iter()
                                .any(|new| new.root == page.root && new.page_id == page.page_id)
                    })
                    .chain(&incoming)
                    .map(|page| {
                        (
                            RootedPageId {
                                root: page.root.clone(),
                                id: page.page_id,
                            },
                            page.content_hash.clone(),
                        )
                    })
                    .collect();
                set_variable_limit(db, 999);
                rebuild(provider, old, None);
                rebuild(provider, incoming, Some(retired.clone()));
                assert_eq!(hashes(provider), expected, "size {size}");
                assert_eq!(hits(provider, "matrixcarrytoken"), vec![rooted(2)]);
                assert_eq!(hits(provider, "matrixcrossroottoken"), vec![cross_root()]);
                assert_eq!(hits(provider, "matrixnewreplacementtoken"), vec![rooted(3)]);
                assert_eq!(hits(provider, "matrixfreshnewtoken"), vec![rooted(99)]);
                assert_eq!(hits(provider, "trixneedle"), vec![rooted(2)]);
                let retained = i64::from(!retired.contains(&rooted(1)));
                assert_eq!(search(provider, "trixret").total, retained);
                assert_eq!(search(provider, "matrixoldreplacementtoken").total, 0);
                if retired.contains(&rooted(1)) {
                    assert_eq!(search(provider, "matrixdeletedtoken").total, 0);
                } else {
                    assert_eq!(hits(provider, "matrixdeletedtoken"), vec![rooted(1)]);
                }
                for boundary in [255, 256, 257, 512, 513, 600] {
                    assert_eq!(
                        search(provider, &format!("matrixboundarytoken{boundary}")).total,
                        i64::from(!retired.contains(&rooted(boundary))),
                        "size {size}, boundary {boundary}"
                    );
                }
            });
        }
    }

    #[test]
    fn helper_stages_exact_fixed_shape_batches_and_clears_every_requested_size() {
        // rusqlite has no queued JDBC batches; immediate two-variable inserts bound the same resource.
        for size in sizes() {
            with_provider(|_, db| {
                set_variable_limit(db, 2);
                db.write(|connection| {
                    transaction(connection, || {
                        let retired = retirement_set(size);
                        Fts5RebuildExclusions::stage(connection, &retired)?;
                        assert_eq!(rows(connection), retired);
                        if size != 0 {
                            let statement =
                                connection.prepare_cached(EXCLUSION_INSERT_SQL).unwrap();
                            assert_eq!(statement.parameter_count(), 2);
                            assert_eq!(statement.get_status(StatementStatus::Run), size as i32);
                        }
                        Fts5RebuildExclusions::clear(connection)?;
                        assert!(rows(connection).is_empty());
                        Ok::<_, StoreError>(())
                    })
                })
                .unwrap();
            });
        }
    }

    #[test]
    fn null_is_unrestricted_empty_carries_and_a_later_explicit_empty_set_does_not_reuse_exclusions()
    {
        with_provider(|provider, _| {
            rebuild(provider, pages("transition-old"), None);
            rebuild(provider, Vec::new(), None);
            assert!(keys(provider).is_empty());
            rebuild(provider, pages("transition-old"), None);
            rebuild(provider, Vec::new(), Some(IndexSet::new()));
            let expected: IndexSet<_> = [rooted(1), rooted(2)].into_iter().collect();
            assert_eq!(keys(provider), expected);
            rebuild(
                provider,
                Vec::new(),
                Some([rooted(1)].into_iter().collect()),
            );
            provider.index(&pages("transition-new")).unwrap();
            rebuild(provider, Vec::new(), Some(IndexSet::new()));
            assert_eq!(keys(provider), expected);
            assert_eq!(hits(provider, "transition-reindexed"), vec![rooted(1)]);
            assert_eq!(hits(provider, "transition-two"), vec![rooted(2)]);
            rebuild(provider, Vec::new(), None);
            assert!(keys(provider).is_empty());
        });
    }

    #[test]
    fn a_failed_second_population_batch_restores_the_sentinel_and_the_same_writer_retries_cleanly()
    {
        with_provider(|provider, db| {
            rebuild(provider, pages("population-old"), None);
            rebuild(provider, Vec::new(), Some(IndexSet::new()));
            let before = provider.indexed_state().unwrap();
            let primary = search(provider, "populationoldprimary");
            let trigram = search(provider, "oldtrig");
            db.write(|connection| {
                connection
                    .prepare_cached(EXCLUSION_INSERT_SQL)
                    .unwrap()
                    .execute(params![
                        RootName::PRIMARY.value(),
                        rooted(2).id.to_byte_array()
                    ])
                    .map_err(store_error)
            })
            .unwrap();
            writer_sql(
                db,
                "CREATE TEMP TRIGGER fail_population BEFORE INSERT ON rebuild_exclusion
                WHEN (SELECT count(*) FROM rebuild_exclusion) >= 256 BEGIN
                SELECT RAISE(ABORT, 'injected population failure'); END",
            );
            let failure = provider
                .rebuild(
                    &mut pages("population-attempt").into_iter().map(Ok),
                    Some(retirement_set(257)),
                )
                .unwrap_err();
            assert!(matches!(&failure, RebuildError::Store(error)
                if error.to_string().contains("injected population failure")
                    && error.source().unwrap().is::<rusqlite::Error>()));
            assert_eq!(provider.indexed_state().unwrap(), before);
            assert_eq!(search(provider, "populationoldprimary"), primary);
            assert_eq!(search(provider, "oldtrig"), trigram);
            assert_eq!(search(provider, "populationattemptednew").total, 0);
            assert_eq!(search(provider, "attemptedtrig").total, 0);
            assert_eq!(
                writer_rows(db),
                [rooted(2)].into_iter().collect::<IndexSet<_>>()
            );
            writer_sql(db, "DROP TRIGGER fail_population");
            rebuild(provider, Vec::new(), Some(IndexSet::new()));
            assert_eq!(provider.indexed_state().unwrap(), before);
            assert_eq!(search(provider, "populationoldprimary"), primary);
            assert_eq!(search(provider, "oldtrig"), trigram);
            assert_eq!(hits(provider, "populationoldsecondary"), vec![rooted(2)]);
            assert!(writer_rows(db).is_empty());
            rebuild(
                provider,
                pages("population-retry"),
                Some([rooted(2)].into_iter().collect()),
            );
            assert_eq!(
                keys(provider),
                [rooted(1), rooted(3)].into_iter().collect::<IndexSet<_>>()
            );
            assert_eq!(hits(provider, "populationoldprimary"), vec![rooted(1)]);
            assert_eq!(search(provider, "populationoldsecondary").total, 0);
            assert_eq!(hits(provider, "populationretryfresh"), vec![rooted(3)]);
            assert!(writer_rows(db).is_empty());
        });
    }

    #[test]
    fn a_publication_failure_after_carry_rolls_back_the_old_corpus_and_a_different_set_retry_commits()
     {
        with_provider(|provider, db| {
            rebuild(provider, pages("publication-old"), None);
            let before = provider.indexed_state().unwrap();
            let primary = search(provider, "publicationoldprimary");
            let trigram = search(provider, "oldtrig");
            writer_sql(
                db,
                "CREATE TEMP TRIGGER fail_publication BEFORE UPDATE ON main.search_meta
                WHEN NEW.key = 'active_generation' BEGIN
                SELECT RAISE(ABORT, 'injected publication failure'); END",
            );
            let failure = provider
                .rebuild(
                    &mut pages("publication-new").into_iter().map(Ok),
                    Some([rooted(2)].into_iter().collect()),
                )
                .unwrap_err();
            assert!(matches!(&failure, RebuildError::Store(error)
                if error.to_string().contains("injected publication failure")));
            assert_eq!(provider.indexed_state().unwrap(), before);
            assert_eq!(search(provider, "publicationoldprimary"), primary);
            assert_eq!(search(provider, "oldtrig"), trigram);
            assert_eq!(search(provider, "publicationnewprimary").total, 0);
            assert_eq!(search(provider, "newtrig").total, 0);
            assert_eq!(search(provider, "publicationoldsecondary").total, 1);
            db.write(|connection| {
                for table in ["section_doc", "search_page"] {
                    let generations: Vec<i64> = connection
                        .prepare(&format!(
                            "SELECT DISTINCT generation FROM {table} ORDER BY generation"
                        ))
                        .unwrap()
                        .query_map([], |row| row.get(0))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap();
                    assert_eq!(generations, vec![generation(connection)]);
                }
                Ok::<_, StoreError>(())
            })
            .unwrap();
            writer_sql(db, "DROP TRIGGER fail_publication");
            rebuild(provider, pages("publication-new"), Some(IndexSet::new()));
            assert_eq!(
                keys(provider),
                [rooted(1), rooted(2), rooted(3)]
                    .into_iter()
                    .collect::<IndexSet<_>>()
            );
            assert_eq!(hits(provider, "publicationnewprimary"), vec![rooted(1)]);
            assert_eq!(hits(provider, "newtrig"), vec![rooted(1)]);
            assert_eq!(hits(provider, "publicationoldsecondary"), vec![rooted(2)]);
            assert_eq!(hits(provider, "oldtrig"), vec![rooted(2)]);
            assert!(writer_rows(db).is_empty());
        });
    }

    #[test]
    fn the_first_failed_explicit_rebuild_rolls_back_temp_creation_and_the_next_explicit_rebuild_recreates_it()
     {
        with_provider(|provider, db| {
            provider.index(&pages("creation-old")).unwrap();
            let failure: PageStreamError =
                std::io::Error::other("sequence failure after staging").into();
            let mut stream = pages("creation-partial")
                .into_iter()
                .map(Ok)
                .chain(std::iter::once(Err(failure)));
            let error = provider
                .rebuild(
                    &mut stream,
                    Some([rooted(1), rooted(2001)].into_iter().collect()),
                )
                .unwrap_err();
            assert!(matches!(error, RebuildError::Producer(source)
                if source.to_string() == "sequence failure after staging"));
            assert_eq!(search(provider, "creation-old").total, 1);
            assert_eq!(writer_table_count(db), 0);
            rebuild(provider, Vec::new(), Some(IndexSet::new()));
            assert_eq!(search(provider, "creation-old").total, 1);
            assert_eq!(writer_table_count(db), 1);
            assert!(writer_rows(db).is_empty());
        });
    }

    #[test]
    fn a_reader_during_an_explicit_rebuild_observes_the_complete_old_result_until_the_commit() {
        with_provider(|provider, db| {
            rebuild(provider, pages("reader-old"), None);
            let baseline = search(provider, "reader-old");
            let (inserted_tx, inserted_rx) = mpsc::sync_channel(1);
            let (release_tx, release_rx) = mpsc::sync_channel(1);
            let (done_tx, done_rx) = mpsc::sync_channel(1);
            let worker_db = Arc::clone(db);
            let worker = thread::spawn(move || {
                let provider = Fts5SearchProvider::new(worker_db);
                let mut incoming = pages("reader-new").into_iter();
                let first = incoming.next().unwrap();
                let rest = std::iter::once_with(move || {
                    inserted_tx.send(()).unwrap();
                    release_rx
                        .recv_timeout(WAIT)
                        .map_err(|error| -> PageStreamError { error.into() })?;
                    Ok(incoming.next().unwrap())
                });
                let result = provider.rebuild(
                    &mut std::iter::once(Ok(first)).chain(rest),
                    Some([rooted(2)].into_iter().collect()),
                );
                let _ = done_tx.send(result);
            });
            // The second next() is requested only after the first page was inserted into the open transaction.
            let inserted = inserted_rx.recv_timeout(WAIT);
            let during = inserted
                .as_ref()
                .ok()
                .map(|()| search(provider, "reader-old"));
            let _ = release_tx.send(());
            let done = done_rx.recv_timeout(WAIT);
            let joined = worker.join();
            inserted.unwrap();
            joined.unwrap();
            done.unwrap().unwrap();
            assert_eq!(during.unwrap(), baseline);
            assert_eq!(search(provider, "reader-old").total, 0);
            assert_eq!(hits(provider, "reader-new-one"), vec![rooted(1)]);
            assert_eq!(hits(provider, "reader-new-three"), vec![rooted(3)]);
            assert_eq!(hits(provider, "reader-survivor"), vec![rooted(4)]);
        });
    }

    #[test]
    fn a_reader_transaction_keeps_its_old_wal_snapshot_across_the_writer_commit() {
        with_provider(|provider, db| {
            rebuild(provider, pages("snapshot-old"), None);
            db.read(|reader| {
                let (old_generation, old_rows, during_generation, during_rows) =
                    transaction(reader, || {
                        let old_generation = generation(reader);
                        let old_rows = page_rows(reader, old_generation);
                        let (done_tx, done_rx) = mpsc::sync_channel(1);
                        let worker_db = Arc::clone(db);
                        let worker = thread::spawn(move || {
                            let provider = Fts5SearchProvider::new(worker_db);
                            let result = provider.rebuild(
                                &mut pages("snapshot-new").into_iter().map(Ok),
                                Some(IndexSet::new()),
                            );
                            let _ = done_tx.send(result);
                        });
                        let done = done_rx.recv_timeout(WAIT);
                        worker.join().unwrap();
                        done.unwrap().unwrap();
                        let during_generation = generation(reader);
                        let during_rows = page_rows(reader, during_generation);
                        Ok::<_, StoreError>((
                            old_generation,
                            old_rows,
                            during_generation,
                            during_rows,
                        ))
                    })?;
                let new_generation = generation(reader);
                let new_rows = page_rows(reader, new_generation);
                assert_eq!(old_generation, during_generation);
                assert_eq!(old_rows, during_rows);
                assert_eq!(new_generation, old_generation + 1);
                assert_eq!(
                    new_rows,
                    [rooted(1), rooted(2)].into_iter().collect::<IndexSet<_>>()
                );
                Ok::<_, StoreError>(())
            })
            .unwrap();
        });
    }

    #[test]
    fn temp_exclusion_state_is_writer_local_transient_across_reopen_and_empty_after_publication() {
        let fixture = Fixture::new();
        let db = Arc::new(SearchDb::new(&fixture.path()).unwrap());
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        rebuild(&provider, pages("locality"), Some(IndexSet::new()));
        assert_eq!(writer_table_count(&db), 1);
        assert!(writer_rows(&db).is_empty());
        db.write(|connection| {
            let durable: i64 = connection
                .query_row(
                    "SELECT count(*) FROM main.sqlite_master WHERE name='rebuild_exclusion'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(durable, 0);
            Ok::<_, StoreError>(())
        })
        .unwrap();
        db.read(|connection| {
            assert_eq!(temp_table_count(connection), 0);
            Ok::<_, StoreError>(())
        })
        .unwrap();
        db.close().unwrap();
        let db = Arc::new(SearchDb::new(&fixture.path()).unwrap());
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        assert_eq!(search(&provider, "locality-token").total, 1);
        assert_eq!(writer_table_count(&db), 0);
        rebuild(&provider, Vec::new(), Some(IndexSet::new()));
        assert_eq!(writer_table_count(&db), 1);
        assert!(writer_rows(&db).is_empty());
        assert_eq!(search(&provider, "locality-token").total, 1);
        db.close().unwrap();
    }

    #[test]
    fn _600_rooted_exclusions_and_null_empty_distinction_work_in_the_native_image() {
        with_provider(|provider, db| {
            rebuild(provider, pages("native-old"), None);
            set_variable_limit(db, 999);
            db.write(|connection| {
                let sql = format!("SELECT {}", vec!["?"; 1000].join(","));
                let failure = connection.prepare(&sql).unwrap_err();
                assert!(failure.to_string().contains("too many SQL variables"));
                Ok::<_, StoreError>(())
            })
            .unwrap();
            let retired = (1..=600)
                .map(|ordinal| {
                    rooted(match ordinal {
                        1 => 1,
                        2 => 3,
                        256 | 257 | 600 => ordinal,
                        _ => 20_000 + ordinal,
                    })
                })
                .collect();
            rebuild(provider, pages("native-new"), Some(retired));
            let expected: IndexSet<_> = [rooted(2), cross_root(), rooted(3), rooted(99)]
                .into_iter()
                .collect();
            assert_eq!(keys(provider), expected);
            assert_eq!(search(provider, "native-deleted-token").total, 0);
            assert_eq!(search(provider, "native-boundary-257").total, 0);
            assert_eq!(search(provider, "native-carried-token").total, 1);
            assert_eq!(search(provider, "native-substring").total, 1);
            assert_eq!(search(provider, "native-new-replacement-token").total, 1);
            rebuild(provider, Vec::new(), Some(IndexSet::new()));
            assert_eq!(keys(provider), expected);
            assert_eq!(search(provider, "native-carried-token").total, 1);
            rebuild(provider, Vec::new(), None);
            assert!(keys(provider).is_empty());
            rebuild(provider, pages("native-again"), Some(IndexSet::new()));
            assert_eq!(
                keys(provider),
                [rooted(2)].into_iter().collect::<IndexSet<_>>()
            );
        });
    }

    #[test]
    fn metadata_publication_failure_rolls_back_temp_rows_and_different_set_retries_succeed_natively()
     {
        with_provider(|provider, db| {
            rebuild(provider, pages("native-stable"), Some(IndexSet::new()));
            let before = provider.indexed_state().unwrap();
            let primary = search(provider, "native-stable-primary");
            let trigram = search(provider, "oldtrig");
            let secondary = search(provider, "native-secondary-primary");
            writer_sql(
                db,
                "CREATE TEMP TRIGGER fail_native_publication BEFORE UPDATE ON main.search_meta
                WHEN NEW.key = 'active_generation' BEGIN
                SELECT RAISE(ABORT, 'native publication failure'); END",
            );
            let failure = provider
                .rebuild(
                    &mut pages("native-attempt").into_iter().map(Ok),
                    Some([rooted(1)].into_iter().collect()),
                )
                .unwrap_err();
            assert!(matches!(&failure, RebuildError::Store(error)
                if error.to_string().contains("native publication failure")));
            assert_eq!(provider.indexed_state().unwrap(), before);
            assert_eq!(search(provider, "native-stable-primary"), primary);
            assert_eq!(search(provider, "oldtrig"), trigram);
            assert_eq!(search(provider, "native-secondary-primary"), secondary);
            assert_eq!(search(provider, "native-attempted-primary").total, 0);
            assert_eq!(search(provider, "attemptedtrig").total, 0);
            assert!(writer_rows(db).is_empty());
            writer_sql(db, "DROP TRIGGER fail_native_publication");
            rebuild(provider, Vec::new(), Some(IndexSet::new()));
            assert_eq!(provider.indexed_state().unwrap(), before);
            assert_eq!(search(provider, "native-stable-primary"), primary);
            assert_eq!(search(provider, "oldtrig"), trigram);
            assert_eq!(search(provider, "native-secondary-primary"), secondary);
            assert_eq!(search(provider, "native-attempted-primary").total, 0);
            assert_eq!(search(provider, "attemptedtrig").total, 0);
            assert!(writer_rows(db).is_empty());
            rebuild(
                provider,
                pages("native-retry"),
                Some([rooted(2)].into_iter().collect()),
            );
            assert_eq!(
                keys(provider),
                [rooted(1), rooted(3)].into_iter().collect::<IndexSet<_>>()
            );
            assert_eq!(search(provider, "native-stable-primary").total, 1);
            assert_eq!(search(provider, "native-secondary-primary").total, 0);
            assert_eq!(search(provider, "native-retry-fresh").total, 1);
            assert!(writer_rows(db).is_empty());
        });
    }
}
