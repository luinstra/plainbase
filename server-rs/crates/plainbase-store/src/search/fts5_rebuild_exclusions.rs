//! Port of `server/src/main/kotlin/com/plainbase/frameworks/search/Fts5RebuildExclusions.kt`.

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
// hazard 12: TEMP state stays on the supplied connection; SearchDb::write serializes its writer.
#[derive(Debug)]
pub struct Fts5RebuildExclusions;

impl Fts5RebuildExclusions {
    // hazard 11: Kotlin throws through Fts5SearchProvider.kt:75 and SearchIndexer.kt:75;
    // IndexBuilder.kt:591 propagates it to ReindexCommand.kt:109-121 (exit 1) or the REST
    // catch-all KtorServer.kt:605-614 (500). Keep the SQL cause as StoreError until that boundary.
    pub fn stage(
        connection: &Connection,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), StoreError> {
        connection
            .prepare_cached(
                "CREATE TEMP TABLE IF NOT EXISTS rebuild_exclusion(\
                 root TEXT NOT NULL, page_id BLOB NOT NULL, PRIMARY KEY(root, page_id))",
            )
            .map_err(sql_failure)?
            .execute([])
            .map_err(sql_failure)?;
        Self::clear(connection)?;
        if retired.is_empty() {
            return Ok(());
        }

        let mut statement = connection
            .prepare_cached("INSERT INTO temp.rebuild_exclusion(root, page_id) VALUES (?, ?)")
            .map_err(sql_failure)?;
        // hazard 3: Kotlin iterates the supplied set without sorting; IndexSet retains that order.
        for rooted in retired {
            // hazard 9: Kotlin binds id.toByteArray(), the 16 msb||lsb bytes, with setBytes as a BLOB;
            // to_byte_array yields the same bytes and [u8; 16] binds as a BLOB, never UUID text.
            statement
                .execute(params![rooted.root.value(), rooted.id.to_byte_array()])
                .map_err(sql_failure)?;
        }
        Ok(())
    }

    // hazard 11: Kotlin throws through Fts5SearchProvider.kt:86, contained at the same rebuild
    // boundary as stage; the caller's transaction owns rollback, including TEMP-table restoration.
    pub fn clear(connection: &Connection) -> Result<(), StoreError> {
        connection
            .prepare_cached("DELETE FROM temp.rebuild_exclusion")
            .map_err(sql_failure)?
            .execute([])
            .map_err(sql_failure)?;
        Ok(())
    }
}

fn sql_failure(failure: rusqlite::Error) -> StoreError {
    StoreError::caused_by(failure.to_string(), failure)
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
            std::fs::remove_dir_all(&self.0).unwrap();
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
}
