//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightPageCheckpointRepository.kt`.

use std::error::Error;
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_domain::content::TreePath;
use plainbase_domain::repository::{PageCheckpointRepository, StoreError};
use plainbase_domain::root::RootedPageId;
use rusqlite::{Connection, Row, named_params};

use super::sql_delight_transaction_runner::{
    execute, named_bytes, named_text, read_all, store_error, xerial_text,
};
use super::{AppDb, PageIdColumnAdapter, RootNameColumnAdapter, TreePathColumnAdapter};

/// App-DB adapter for the page checkpoint over the `page_checkpoint` table, keyed by (root, id). Ids are 16-byte BLOBs,
/// paths NFC text and roots validated slugs at rest (the shared column adapters).
///
/// The port's advisory contract is enforced HERE: a row the adapters cannot decode (a hand-edited database or a torn
/// write, a corrupt root name included) makes [`load`](PageCheckpointRepository::load) answer the empty checkpoint
/// with a warning instead of failing startup, which degrades to exactly the behavior before checkpoints existed.
/// [`replace`](PageCheckpointRepository::replace) is one transaction, so a crash mid-replace leaves the previous
/// complete checkpoint, never a half-written one.
pub struct SqlDelightPageCheckpointRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightPageCheckpointRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightPageCheckpointRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightPageCheckpointRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

impl PageCheckpointRepository for SqlDelightPageCheckpointRepository {
    fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
        // Every SQL or decode failure, including a single undecodable row, yields a warning and empty checkpoint.
        // The JVM server rethrows only JVM Errors; a Rust panic propagates the same way, so there is no catch_unwind.
        // A call from inside a write on this thread is the pool's same-thread `Err`, so it takes the same arm.
        // The JVM server also catches interrupts; the Rust server does not interrupt threads.
        let rows = self
            .db
            .autocommit(|c| read_all(c, "PageCheckpoint", "selectAll", [], |r| read_row(c, r)));
        match rows {
            // Preserve row order and a repeated key's first position with its last value, as the JVM server does.
            // Two stored keys can decode to one when a root or id is stored with another storage class.
            // `selectAll` has no ORDER BY; rows keep SQLite's scan order, with no Rust sort.
            Ok(rows) => rows.into_iter().collect(),
            Err(failure) => {
                // Logged after the connection is back in the pool.
                tracing::warn!(
                    error = %source_chain(&failure),
                    "page_checkpoint unreadable; continuing without down-time move aliases (advisory, §B3)"
                );
                IndexMap::new()
            }
        }
    }

    // The index builder handles a replace failure by logging "publication listener failed; the published
    // snapshot stands" and running the remaining listeners.
    fn replace(
        &self,
        url_paths: &IndexMap<RootedPageId, Option<TreePath>>,
    ) -> Result<(), StoreError> {
        self.db.write(|c| {
            execute(c, "PageCheckpoint", "deleteAll", [])?;
            for (rooted, url_path) in url_paths {
                execute(
                    c,
                    "PageCheckpoint",
                    "insertRow",
                    named_params! {
                        ":id": PageIdColumnAdapter::encode(rooted.id),
                        ":root": RootNameColumnAdapter::encode(&rooted.root),
                        ":urlPath": url_path.as_ref().map(TreePathColumnAdapter::encode),
                    },
                )?;
            }
            Ok(())
        })
    }
}

// xerial's getBytes and getString coerce a wrong storage class (a 16-byte TEXT id is a valid id, a BLOB root or path
// is its text); the shared readers reproduce that before each column adapter runs. A NULL url_path is a slug-collision
// loser's `None`.
fn read_row(c: &Connection, row: &Row<'_>) -> Result<(RootedPageId, Option<TreePath>), StoreError> {
    // The adapters preserve the JVM server's exact 16-byte id and slug acceptance.
    let id = PageIdColumnAdapter::decode(&named_bytes(c, row, "id")?).map_err(store_error)?;
    let root = RootNameColumnAdapter::decode(&named_text(c, row, "root")?).map_err(store_error)?;
    // The url path decodes through TreePath's NFC normalization.
    let url_path = xerial_text(c, row, "url_path")?
        .map(|raw| TreePathColumnAdapter::decode(&raw))
        .transpose()
        .map_err(store_error)?;
    Ok((RootedPageId { root, id }, url_path))
}

/// `failure` and every `source()` below it, joined by `: `, as a Kotlin logger given the throwable prints its causes.
/// A wrapper whose text repeats its cause's is printed once.
fn source_chain(failure: &(dyn Error + 'static)) -> String {
    let mut chain: Vec<String> = std::iter::successors(Some(failure), |&e| e.source())
        .map(ToString::to_string)
        .collect();
    chain.dedup();
    chain.join(": ")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::test_support::Warnings;
    use indexmap::IndexSet;
    use plainbase_domain::page::{Frontmatter, IndexedPage, PageId, PageIndex, RootSection};
    use plainbase_domain::render::RenderedSection;
    use plainbase_domain::root::RootName;
    use tracing::Level;

    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::super::sql_delight_transaction_runner::store_error;
    use super::*;

    const WRONG_STORAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/pages/checkpoint-wrong-storage.sql"
    ));
    const CORRUPT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/pages/checkpoint-corrupt.sql"
    ));
    const UNREADABLE: &str =
        "page_checkpoint unreadable; continuing without down-time move aliases (advisory, §B3)";

    fn with_repo(block: impl FnOnce(&SqlDelightPageCheckpointRepository)) {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        // Declared after `file`, so the pool drops before the database file is removed.
        let repo = SqlDelightPageCheckpointRepository::new(Arc::new(AppDb::new(
            move || Connection::open(&path),
            Duration::from_millis(3000),
        )));
        block(&repo);
    }

    fn sql(repo: &SqlDelightPageCheckpointRepository, sql: &str) {
        repo.db
            .autocommit::<_, StoreError>(|c| c.execute_batch(sql).map_err(store_error))
            .unwrap();
    }

    fn main() -> RootName {
        RootName::PRIMARY
    }
    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }
    fn id_a() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()
    }
    fn id_b() -> PageId {
        PageId::require("f47ac10b-58cc-4372-a567-0e02b2c3d479").unwrap()
    }
    fn rooted(root: RootName, id: PageId) -> RootedPageId {
        RootedPageId { root, id }
    }
    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    /// The Kotlin test's `page`: the URL path is the file path without `.md`.
    fn page(id: PageId, root: &RootName, raw: &str) -> Arc<IndexedPage> {
        let name = raw.rsplit('/').next().unwrap_or(raw);
        Arc::new(IndexedPage {
            id,
            root: root.clone(),
            path: path(raw),
            slug: name.strip_suffix(".md").unwrap_or(name).to_owned(),
            url_path: Some(path(raw.strip_suffix(".md").unwrap_or(raw))),
            title: "T".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: "h".to_owned(),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: vec![RenderedSection {
                heading_id: None,
                text: "body".to_owned(),
            }],
        })
    }

    fn section(root: &RootName, pages: Vec<Arc<IndexedPage>>) -> RootSection {
        RootSection {
            root: root.clone(),
            pages,
            folders: Vec::new(),
            assets: IndexSet::new(),
        }
    }

    fn one_valid_row(repo: &SqlDelightPageCheckpointRepository) {
        let valid = IndexMap::from([(rooted(main(), id_a()), Some(path("guides/deploy-guide")))]);
        repo.replace(&valid).unwrap();
        assert_eq!(repo.load(), valid);
    }

    #[test]
    fn r18_replace_from_retains_a_down_roots_root_id_checkpoint_when_a_live_root_holds_the_same_id()
    {
        with_repo(|adapter| {
            let repo: &dyn PageCheckpointRepository = adapter;
            // Root `main` is down this pass; a prior publish left its checkpoint row for the shared id X.
            repo.replace(&IndexMap::from([(
                rooted(main(), id_a()),
                Some(path("guides/a")),
            )]))
            .unwrap();
            // The snapshot covers only LIVE root `extra`, which holds ITS OWN copy of X. Nothing is retired, so the
            // down root's (main, X) row must SURVIVE, not be dropped by a bare-id match.
            let snapshot = PageIndex::new(vec![section(
                &extra(),
                vec![page(id_a(), &extra(), "notes/b.md")],
            )])
            .unwrap();
            repo.replace_from(&snapshot, &IndexSet::new()).unwrap();

            assert_eq!(
                repo.load(),
                IndexMap::from([
                    (rooted(main(), id_a()), Some(path("guides/a"))),
                    (rooted(extra(), id_a()), Some(path("notes/b"))),
                ])
            );
        });
    }

    #[test]
    fn replace_load_round_trip_the_rooted_key_including_a_null_url_path_collision_loser() {
        with_repo(|repo| {
            let checkpoint = IndexMap::from([
                (rooted(main(), id_a()), Some(path("guides/deploy-guide"))),
                (rooted(extra(), id_b()), None),
            ]);
            repo.replace(&checkpoint).unwrap();
            assert_eq!(repo.load(), checkpoint);
        });
    }

    #[test]
    fn a_corrupt_root_name_degrades_load_to_the_empty_checkpoint_b3_advisory_never_a_startup_failure()
     {
        with_repo(|repo| {
            repo.replace(&IndexMap::from([(
                rooted(main(), id_a()),
                Some(path("guides/deploy-guide")),
            )]))
            .unwrap();
            sql(repo, "UPDATE page_checkpoint SET root = 'NOT A SLUG'");
            assert!(repo.load().is_empty());
        });
    }

    #[test]
    fn one_undecodable_column_beside_a_valid_row_empties_the_whole_load() {
        let cases: Vec<&str> = CORRUPT
            .lines()
            .filter(|line| line.starts_with("INSERT"))
            .collect();
        assert_eq!(cases.len(), 3);
        for case in cases {
            with_repo(|repo| {
                one_valid_row(repo);
                sql(repo, case);
                assert!(repo.load().is_empty(), "{case}");
            });
        }
    }

    #[test]
    fn a_sql_failure_degrades_load_to_the_empty_checkpoint() {
        with_repo(|repo| {
            one_valid_row(repo);
            sql(repo, "DROP TABLE page_checkpoint");
            assert!(repo.load().is_empty());
        });
    }

    #[test]
    fn checkout_and_row_step_failures_warn_and_discard_the_entire_checkpoint() {
        let repo = SqlDelightPageCheckpointRepository::new(Arc::new(AppDb::new(
            || Err(rusqlite::Error::InvalidQuery),
            Duration::ZERO,
        )));
        let warnings = Warnings::default();
        let _interest_guard = tracing::Dispatch::new(warnings.clone());
        tracing::subscriber::with_default(warnings.clone(), || assert!(repo.load().is_empty()));
        let events = warnings.0.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1, UNREADABLE);
        assert_eq!(events[0].2, rusqlite::Error::InvalidQuery.to_string());
        drop(events);

        with_repo(|repo| {
            sql(
                repo,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/pages/checkpoint-step-failure.sql"
                )),
            );
            repo.db
                .autocommit::<_, StoreError>(|c| {
                    assert_eq!(
                        c.query_row("SELECT count(*) FROM page_checkpoint", [], |r| r
                            .get::<_, i64>(0))
                            .unwrap(),
                        2
                    );
                    let mut statement = c.prepare("SELECT * FROM page_checkpoint").unwrap();
                    let mut rows = statement.query([]).unwrap();
                    assert!(rows.next().unwrap().is_some());
                    assert!(
                        rows.next()
                            .unwrap_err()
                            .to_string()
                            .contains("malformed JSON")
                    );
                    Ok(())
                })
                .unwrap();
            let warnings = Warnings::default();
            let _interest_guard = tracing::Dispatch::new(warnings.clone());
            tracing::subscriber::with_default(warnings.clone(), || assert!(repo.load().is_empty()));
            let events = warnings.0.lock().unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].1, UNREADABLE);
            assert!(events[0].2.contains("malformed JSON"));
        });
    }

    #[test]
    fn an_unreadable_checkpoint_logs_one_warning_with_kotlins_message_and_its_cause() {
        with_repo(|repo| {
            one_valid_row(repo);
            sql(repo, "UPDATE page_checkpoint SET root = 'NOT A SLUG'");
            let warnings = Warnings::default();
            // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
            let _interest_guard = tracing::Dispatch::new(warnings.clone());
            let loaded = tracing::subscriber::with_default(warnings.clone(), || repo.load());
            assert!(loaded.is_empty());
            let events = warnings.0.lock().unwrap().clone();
            assert_eq!(events.len(), 1);
            let (level, message, error) = &events[0];
            assert_eq!(*level, Level::WARN);
            assert_eq!(message, UNREADABLE);
            assert!(error.contains("NOT A SLUG"), "{error}");
        });
    }

    #[test]
    fn wrong_storage_classes_coerce_as_xerial_does_and_a_repeated_key_keeps_its_first_position_with_the_last_value()
     {
        with_repo(|repo| {
            sql(repo, WRONG_STORAGE);
            assert_eq!(
                repo.db
                    .autocommit::<_, StoreError>(|c| c
                        .query_row("SELECT count(*) FROM page_checkpoint", [], |r| r
                            .get::<_, i64>(0))
                        .map_err(store_error))
                    .unwrap(),
                3
            );
            let coerced = PageId::from_byte_array(b"abcdefghijklmnop").unwrap();
            let loaded: Vec<_> = repo.load().into_iter().collect();
            assert_eq!(
                loaded,
                vec![
                    (rooted(main(), id_a()), Some(path("guides/b"))),
                    (rooted(extra(), coerced), None),
                ]
            );
        });
    }

    #[test]
    fn a_failed_insert_rolls_replace_back_to_the_previous_complete_checkpoint() {
        with_repo(|repo| {
            one_valid_row(repo);
            let before = repo.load();
            sql(
                repo,
                "CREATE TRIGGER fail_insert BEFORE INSERT ON page_checkpoint WHEN NEW.url_path = 'boom'
                BEGIN SELECT RAISE(FAIL, 'injected checkpoint insert failure'); END;",
            );
            let failure = repo
                .replace(&IndexMap::from([
                    (rooted(extra(), id_b()), Some(path("fine"))),
                    (rooted(extra(), id_a()), Some(path("boom"))),
                ]))
                .unwrap_err();
            assert!(
                failure
                    .to_string()
                    .contains("injected checkpoint insert failure")
            );
            assert_eq!(repo.load(), before);
        });
    }
}
