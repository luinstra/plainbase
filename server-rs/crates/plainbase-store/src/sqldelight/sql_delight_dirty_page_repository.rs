//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightDirtyPageRepository.kt`.

use std::error::Error;
use std::sync::Arc;

use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{DirtyPage, DirtyPageRepository, Stage, StoreError};
use plainbase_domain::root::{RootName, RootedPageId, RootedPath};
use rusqlite::{Connection, Row, named_params};

use super::sql_delight_transaction_runner::{
    bytes, execute, read_all, read_one, required_text, sql_error,
};
use super::{AppDb, PageIdColumnAdapter, RootNameColumnAdapter, TreePathColumnAdapter, query};

/// App-DB adapter for the write-ahead dirty-page journal over the `dirty_page` table.
///
/// Ids are 16-byte BLOBs, paths NFC text and roots validated slugs at rest (the shared column adapters).
/// [`Stage`] is stored as its enum name in TEXT and mapped here with [`Stage::name`] and [`Stage::value_of`]: a
/// one-site mapping, so no column adapter of its own. [`mark`](DirtyPageRepository::mark) is an INSERT OR REPLACE,
/// so marking the same rooted page again simply re-points it.
pub struct SqlDelightDirtyPageRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightDirtyPageRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightDirtyPageRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightDirtyPageRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

// hazard 11: Kotlin throws SQL and decode failures out of every method. The boot reconcile reads `all()` at
// WritePipeline.kt:385, outside its per-page catch, so Application.kt:527 records it as the boot's failure; the write
// path's `get` (WritePipeline.kt:94) reaches KtorServer.kt:605-614 as REST internal_error and
// PlainbaseMcpServer.kt:346-356 as MCP internal. The object-mode `dirtyPaths` closures over `all()` and their
// containment are traced on plainbase-domain's `Stage::value_of`. Keep the capability error for those callers.
// Each statement runs in autocommit, as the Kotlin queries outside `db.transaction` do.
impl DirtyPageRepository for SqlDelightDirtyPageRepository {
    fn mark(
        &self,
        page_id: PageId,
        path: &RootedPath,
        expected_hash: &str,
        stage: Stage,
    ) -> Result<(), StoreError> {
        self.db.read(|c| {
            execute(
                c,
                "DirtyPage",
                "upsert",
                named_params! {
                    ":id": PageIdColumnAdapter::encode(page_id),
                    ":root": RootNameColumnAdapter::encode(&path.root),
                    ":path": TreePathColumnAdapter::encode(&path.path),
                    ":expectedHash": expected_hash,
                    ":stage": stage.name(),
                },
            )?;
            Ok(())
        })
    }

    fn all(&self) -> Result<Vec<DirtyPage>, StoreError> {
        // hazard 2: `selectAll` has no ORDER BY; rows keep SQLite's scan order, with no Rust sort.
        // Kotlin's executeAsList decodes every row before any stage is parsed, so a later corrupt row wins.
        self.db.read(|c| {
            read_all(c, "DirtyPage", "selectAll", [], |r| read_dirty_row(c, r))?
                .into_iter()
                .map(DirtyPageRow::into_dirty_page)
                .collect()
        })
    }

    fn is_dirty(&self, path: &RootedPath) -> Result<bool, StoreError> {
        self.db.read(|c| {
            // EXISTS always yields one INTEGER row, 0 or 1, so no storage-class coercion applies here.
            let exists: i64 = c
                .prepare_cached(query("DirtyPage", "isDirty")?)
                .map_err(sql_error)?
                .query_row(
                    named_params! {
                        ":root": RootNameColumnAdapter::encode(&path.root),
                        ":path": TreePathColumnAdapter::encode(&path.path),
                    },
                    |r| r.get(0),
                )
                .map_err(sql_error)?;
            Ok(exists != 0)
        })
    }

    fn get(&self, page_id: &RootedPageId) -> Result<Option<DirtyPage>, StoreError> {
        self.db.read(|c| {
            read_one(
                c,
                "DirtyPage",
                "selectByRootId",
                named_params! {
                    ":root": RootNameColumnAdapter::encode(&page_id.root),
                    ":id": PageIdColumnAdapter::encode(page_id.id),
                },
                |r| read_dirty_page(c, r),
            )
        })
    }

    fn clear(&self, page_id: &RootedPageId) -> Result<(), StoreError> {
        self.db.read(|c| {
            execute(
                c,
                "DirtyPage",
                "deleteByRootId",
                named_params! {
                    ":root": RootNameColumnAdapter::encode(&page_id.root),
                    ":id": PageIdColumnAdapter::encode(page_id.id),
                },
            )?;
            Ok(())
        })
    }
}

// xerial's getBytes and getString coerce a wrong storage class (a 16-byte TEXT id is a valid id, a BLOB root or
// stage is its text); the shared readers reproduce that before each column adapter runs.
fn read_dirty_page(c: &Connection, row: &Row<'_>) -> Result<DirtyPage, StoreError> {
    read_dirty_row(c, row)?.into_dirty_page()
}

// The stage stays raw text until `into_dirty_page`, so `all()` can decode every row's columns before any stage fails.
struct DirtyPageRow {
    page_id: PageId,
    root: RootName,
    path: TreePath,
    expected_hash: String,
    stage: String,
}

impl DirtyPageRow {
    fn into_dirty_page(self) -> Result<DirtyPage, StoreError> {
        // hazard 13: Kotlin's `Stage.valueOf` refusal names the enum's canonical JVM class, reproduced verbatim; the match
        // is exact, with no case folding.
        let stage = Stage::value_of(&self.stage).ok_or_else(|| {
            StoreError::new(format!(
                "No enum constant com.plainbase.domain.repository.Stage.{}",
                self.stage
            ))
        })?;
        Ok(DirtyPage {
            page_id: self.page_id,
            path: RootedPath {
                root: self.root,
                path: self.path,
            },
            expected_hash: self.expected_hash,
            stage,
        })
    }
}

fn read_dirty_row(c: &Connection, row: &Row<'_>) -> Result<DirtyPageRow, StoreError> {
    // hazard 9: the adapters keep Kotlin's exact 16-byte id, slug and path acceptance.
    // hazard 4: the path decodes through TreePath's NFC normalization.
    let page_id = PageIdColumnAdapter::decode(&bytes(c, row, "id")?).map_err(decode_error)?;
    let root =
        RootNameColumnAdapter::decode(&required_text(c, row, "root")?).map_err(decode_error)?;
    let path =
        TreePathColumnAdapter::decode(&required_text(c, row, "path")?).map_err(decode_error)?;
    Ok(DirtyPageRow {
        page_id,
        root,
        path,
        expected_hash: required_text(c, row, "expected_hash")?,
        stage: required_text(c, row, "stage")?,
    })
}

fn decode_error(failure: impl Error + Send + Sync + 'static) -> StoreError {
    StoreError::caused_by(failure.to_string(), failure)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::*;

    const WRONG_STORAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/pages/dirty-page-wrong-storage.sql"
    ));

    fn with_repo(block: impl FnOnce(&SqlDelightDirtyPageRepository)) {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        // Declared after `file`, so the pool drops before the database file is removed.
        let repo = SqlDelightDirtyPageRepository::new(Arc::new(AppDb::new(
            move || Connection::open(&path),
            Duration::from_millis(3000),
        )));
        block(&repo);
    }

    fn sql(repo: &SqlDelightDirtyPageRepository, sql: &str) {
        repo.db
            .read::<_, StoreError>(|c| c.execute_batch(sql).map_err(sql_error))
            .unwrap();
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }
    fn page_id() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()
    }
    fn rooted() -> RootedPageId {
        RootedPageId {
            root: RootName::PRIMARY,
            id: page_id(),
        }
    }
    fn path() -> RootedPath {
        RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("guides/a.md").unwrap(),
        }
    }
    fn dirty(path: RootedPath, expected_hash: &str, stage: Stage) -> DirtyPage {
        DirtyPage {
            page_id: page_id(),
            path,
            expected_hash: expected_hash.to_owned(),
            stage,
        }
    }

    #[test]
    fn mark_all_get_round_trip_the_root() {
        with_repo(|repo| {
            repo.mark(page_id(), &path(), "sha256:abc", Stage::Writing)
                .unwrap();
            let expected = dirty(path(), "sha256:abc", Stage::Writing);
            assert_eq!(repo.all().unwrap(), vec![expected.clone()]);
            assert_eq!(repo.get(&rooted()).unwrap(), Some(expected));
            repo.clear(&rooted()).unwrap();
            assert_eq!(repo.get(&rooted()).unwrap(), None);
        });
    }

    #[test]
    fn get_clear_are_root_scoped_the_same_id_under_another_root_is_a_different_journal_key() {
        with_repo(|repo| {
            repo.mark(page_id(), &path(), "sha256:abc", Stage::Writing)
                .unwrap();
            let other = RootedPageId {
                root: extra(),
                id: page_id(),
            };
            assert_eq!(repo.get(&other).unwrap(), None);
            // No-op: wrong root.
            repo.clear(&other).unwrap();
            assert_eq!(
                repo.get(&rooted()).unwrap(),
                Some(dirty(path(), "sha256:abc", Stage::Writing))
            );
        });
    }

    #[test]
    fn is_dirty_is_root_scoped_the_same_relative_path_under_another_root_does_not_match() {
        with_repo(|repo| {
            repo.mark(page_id(), &path(), "sha256:abc", Stage::Writing)
                .unwrap();
            assert!(repo.is_dirty(&path()).unwrap());
            let mirrored = RootedPath {
                root: extra(),
                path: path().path,
            };
            assert!(!repo.is_dirty(&mirrored).unwrap());
        });
    }

    #[test]
    fn a_re_mark_replaces_path_hash_and_stage_of_the_same_rooted_page() {
        with_repo(|repo| {
            repo.mark(page_id(), &path(), "sha256:abc", Stage::Writing)
                .unwrap();
            let moved = RootedPath {
                root: RootName::PRIMARY,
                path: TreePath::require("guides/b.md").unwrap(),
            };
            repo.mark(page_id(), &moved, "sha256:def", Stage::Committing)
                .unwrap();
            assert_eq!(
                repo.all().unwrap(),
                vec![dirty(moved.clone(), "sha256:def", Stage::Committing)]
            );
            assert!(!repo.is_dirty(&path()).unwrap());
            assert!(repo.is_dirty(&moved).unwrap());
        });
    }

    #[test]
    fn an_unknown_stored_stage_is_a_store_error_with_kotlins_value_of_message() {
        with_repo(|repo| {
            repo.mark(page_id(), &path(), "sha256:abc", Stage::Writing)
                .unwrap();
            sql(repo, "UPDATE dirty_page SET stage = 'writing'");
            let expected = "No enum constant com.plainbase.domain.repository.Stage.writing";
            assert_eq!(repo.all().unwrap_err().to_string(), expected);
            assert_eq!(repo.get(&rooted()).unwrap_err().to_string(), expected);
            // `isDirty` parses no stage.
            assert!(repo.is_dirty(&path()).unwrap());
        });
    }

    #[test]
    fn all_decodes_every_row_before_any_stage_so_a_later_corrupt_root_outranks_an_earlier_bogus_stage()
     {
        with_repo(|repo| {
            repo.mark(page_id(), &path(), "sha256:abc", Stage::Writing)
                .unwrap();
            let other = PageId::require("f47ac10b-58cc-4372-a567-0e02b2c3d479").unwrap();
            repo.mark(other, &path(), "sha256:def", Stage::Committing)
                .unwrap();
            sql(
                repo,
                "UPDATE dirty_page SET stage = 'bogus' WHERE rowid = 1; \
                 UPDATE dirty_page SET root = 'NOT A SLUG' WHERE rowid = 2;",
            );
            let expected = RootNameColumnAdapter::decode("NOT A SLUG")
                .unwrap_err()
                .to_string();
            assert_eq!(repo.all().unwrap_err().to_string(), expected);
        });
    }

    #[test]
    fn wrong_storage_classes_coerce_as_xerial_does_before_every_column_adapter() {
        with_repo(|repo| {
            sql(repo, WRONG_STORAGE);
            let docs = RootName::require("docs").unwrap();
            let matching = DirtyPage {
                page_id: page_id(),
                path: RootedPath {
                    root: docs.clone(),
                    path: TreePath::require("coerced.md").unwrap(),
                },
                expected_hash: "sha256:abc".to_owned(),
                stage: Stage::Committing,
            };
            let unmatched = DirtyPage {
                page_id: PageId::from_byte_array(b"abcdefghijklmnop").unwrap(),
                path: RootedPath {
                    root: docs.clone(),
                    path: TreePath::require("other.md").unwrap(),
                },
                expected_hash: "sha256:def".to_owned(),
                stage: Stage::Indexing,
            };
            let all = repo.all().unwrap();
            assert_eq!(all.len(), 2);
            assert!(all.contains(&matching) && all.contains(&unmatched));
            let lookup = RootedPageId {
                root: docs.clone(),
                id: page_id(),
            };
            assert_eq!(repo.get(&lookup).unwrap(), Some(matching));
            let unmatched_lookup = RootedPageId {
                root: docs,
                id: unmatched.page_id,
            };
            assert_eq!(repo.get(&unmatched_lookup).unwrap(), None);
        });
    }
}
