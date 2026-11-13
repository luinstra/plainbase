//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightUrlAliasRepository.kt`.

use std::sync::Arc;

use plainbase_domain::repository::{StoreError, UrlAlias, UrlAliasRepository};
use plainbase_domain::root::{RootName, RootedPageId, RootedPath};
use rusqlite::{Connection, Row, named_params};

use super::sql_delight_transaction_runner::{
    execute, named_bytes, named_text, read_all, read_one, store_error,
};
use super::{AppDb, PageIdColumnAdapter, RootNameColumnAdapter, TreePathColumnAdapter};

/// App-DB adapter for the URL alias registry over the `url_alias` table (IdMap.sq).
///
/// Ids are 16-byte BLOBs at rest ([`PageIdColumnAdapter`]). Chain collapse is structural: the column holds a page id,
/// never another alias's path, and [`register`](UrlAliasRepository::register)'s upsert keeps one row per
/// (root, path), so a re-claimed old path simply re-points and every recorded old path resolves in one hop.
pub struct SqlDelightUrlAliasRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightUrlAliasRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightUrlAliasRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightUrlAliasRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

// hazard 11: Kotlin throws SQL and decode failures. UrlAliasRegistry.kt:29 loads `aliases()` in its constructor, which
// ReindexCommand.kt:109 contains as exit status 1 and Application.kt:527 as a failed startup; `register` and
// `dropShadowed` (UrlAliasRegistry.kt:39, :51) leave IndexBuilder's alias pass, contained by RebuildScheduler.kt:84 as a
// logged error, WritePipeline.kt:234 as `WrittenButUnindexed` and ReindexCommand.kt:109 as exit status 1. `find` has no
// production caller: the registry is the repository's only consumer (ContentRepositories.kt:20, RepositoryModule.kt:57,
// IndexRuntimeFactory.kt:58) and answers from its in-memory view. Keep the capability error for those callers.
impl UrlAliasRepository for SqlDelightUrlAliasRepository {
    fn register(&self, path: &RootedPath, target: &RootedPageId) -> Result<(), StoreError> {
        self.db.autocommit(|c| {
            execute(
                c,
                "IdMap",
                "upsertAlias",
                named_params! {
                    ":root": RootNameColumnAdapter::encode(&path.root),
                    ":path": TreePathColumnAdapter::encode(&path.path),
                    ":id": PageIdColumnAdapter::encode(target.id),
                    ":targetRoot": RootNameColumnAdapter::encode(&target.root),
                },
            )?;
            Ok(())
        })
    }

    fn find(&self, path: &RootedPath) -> Result<Option<RootedPageId>, StoreError> {
        self.db.autocommit(|c| find_target(c, path))
    }

    fn aliases(&self) -> Result<Vec<UrlAlias>, StoreError> {
        // hazard 2: `selectAllAliases` has no ORDER BY; rows keep SQLite's scan order, with no Rust sort.
        self.db.autocommit(|c| {
            read_all(c, "IdMap", "selectAllAliases", [], |r| {
                let root = read_root(c, r, "root")?;
                // hazard 4: the alias path decodes through TreePath's NFC normalization.
                let path = TreePathColumnAdapter::decode(&named_text(c, r, "path")?)
                    .map_err(store_error)?;
                // Kotlin's generated mapper decodes `id` before `target_root` for this query.
                let id =
                    PageIdColumnAdapter::decode(&named_bytes(c, r, "id")?).map_err(store_error)?;
                let target_root = read_root(c, r, "target_root")?;
                Ok(UrlAlias {
                    path: RootedPath { root, path },
                    target: RootedPageId {
                        root: target_root,
                        id,
                    },
                })
            })
        })
    }

    fn drop_shadowed(&self, canonical_path: &RootedPath) -> Result<Option<UrlAlias>, StoreError> {
        // One transaction: the shadowed row is read and decoded before its delete, so a failure deletes nothing.
        self.db.write(|c| {
            let Some(target) = find_target(c, canonical_path)? else {
                return Ok(None);
            };
            execute(
                c,
                "IdMap",
                "deleteAlias",
                named_params! {
                    ":root": RootNameColumnAdapter::encode(&canonical_path.root),
                    ":path": TreePathColumnAdapter::encode(&canonical_path.path),
                },
            )?;
            Ok(Some(UrlAlias {
                path: canonical_path.clone(),
                target,
            }))
        })
    }
}

fn find_target(c: &Connection, path: &RootedPath) -> Result<Option<RootedPageId>, StoreError> {
    read_one(
        c,
        "IdMap",
        "selectAliasTarget",
        named_params! {
            ":root": RootNameColumnAdapter::encode(&path.root),
            ":path": TreePathColumnAdapter::encode(&path.path),
        },
        |r| read_target(c, r),
    )
}

// The target carries its OWN root, which may differ from the alias path's root.
// xerial's getBytes and getString coerce a wrong storage class (a 16-byte TEXT id is a valid id, a BLOB root is its
// text); the shared readers reproduce that before each column adapter runs.
fn read_target(c: &Connection, row: &Row<'_>) -> Result<RootedPageId, StoreError> {
    let root = read_root(c, row, "target_root")?;
    // hazard 9: the adapter keeps Kotlin's exact 16-byte id acceptance.
    let id = PageIdColumnAdapter::decode(&named_bytes(c, row, "id")?).map_err(store_error)?;
    Ok(RootedPageId { root, id })
}

fn read_root(c: &Connection, row: &Row<'_>, name: &str) -> Result<RootName, StoreError> {
    RootNameColumnAdapter::decode(&named_text(c, row, name)?).map_err(store_error)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::error::Error;
    use std::time::Duration;

    use plainbase_domain::content::TreePath;
    use plainbase_domain::model::{IdentityIssue, RedirectConflict};
    use plainbase_domain::page::PageId;
    use plainbase_domain::repository::IdMapRepository;

    use super::super::SqlDelightIdMapRepository;
    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::super::sql_delight_transaction_runner::store_error;
    use super::*;

    const WRONG_STORAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/pages/url-alias-wrong-storage.sql"
    ));

    fn with_repos(block: impl FnOnce(&SqlDelightUrlAliasRepository, &SqlDelightIdMapRepository)) {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        // Declared after `file`, so the pool drops before the database file is removed.
        let db = Arc::new(AppDb::new(
            move || Connection::open(&path),
            Duration::from_millis(3000),
        ));
        block(
            &SqlDelightUrlAliasRepository::new(Arc::clone(&db)),
            &SqlDelightIdMapRepository::new(db),
        );
    }

    fn query_long(aliases: &SqlDelightUrlAliasRepository, sql: &str) -> i64 {
        aliases
            .db
            .autocommit::<_, StoreError>(|c| {
                c.query_row(sql, [], |r| r.get(0)).map_err(store_error)
            })
            .unwrap()
    }

    fn main() -> RootName {
        RootName::PRIMARY
    }
    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }
    fn page_id() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()
    }
    fn other_id() -> PageId {
        PageId::require("f47ac10b-58cc-4372-a567-0e02b2c3d479").unwrap()
    }
    fn rooted(root: RootName, id: PageId) -> RootedPageId {
        RootedPageId { root, id }
    }
    fn target() -> RootedPageId {
        rooted(main(), page_id())
    }
    fn other_target() -> RootedPageId {
        rooted(main(), other_id())
    }
    fn at(root: RootName, path: &str) -> RootedPath {
        RootedPath {
            root,
            path: TreePath::require(path).unwrap(),
        }
    }
    fn old_path() -> RootedPath {
        at(main(), "guides/deploy-guide")
    }
    fn older_path() -> RootedPath {
        at(main(), "guides/old/deployment")
    }
    fn alias(path: RootedPath, target: RootedPageId) -> UrlAlias {
        UrlAlias { path, target }
    }
    fn in_any_order(actual: Vec<UrlAlias>, expected: Vec<UrlAlias>) {
        assert_eq!(actual.len(), expected.len());
        assert_eq!(
            actual.into_iter().collect::<HashSet<_>>(),
            expected.into_iter().collect()
        );
    }

    #[test]
    fn drop_shadowed_takes_the_write_lock_even_when_the_alias_is_absent() {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let db = Arc::new(AppDb::new(move || Connection::open(&path), Duration::ZERO));
        let aliases = SqlDelightUrlAliasRepository::new(db);
        let holder = Connection::open(&file.path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let failure = aliases.drop_shadowed(&old_path()).unwrap_err();
        assert_eq!(
            failure
                .source()
                .unwrap()
                .downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
        holder.execute_batch("ROLLBACK").unwrap();
        assert_eq!(aliases.drop_shadowed(&old_path()).unwrap(), None);
    }

    #[test]
    fn register_find_round_trip_and_aliases() {
        with_repos(|aliases, _| {
            assert_eq!(aliases.find(&old_path()).unwrap(), None);
            aliases.register(&old_path(), &target()).unwrap();
            assert_eq!(aliases.find(&old_path()).unwrap(), Some(target()));
            assert_eq!(
                aliases.aliases().unwrap(),
                vec![alias(old_path(), target())]
            );
        });
    }

    #[test]
    fn a_cross_root_target_round_trips_its_own_root_not_the_alias_paths_root_c2() {
        with_repos(|aliases, _| {
            // The alias lives in main's URL space but its target page lives under extra: find() must carry the
            // target's root, not the row's root.
            let cross_root = rooted(extra(), page_id());
            aliases.register(&old_path(), &cross_root).unwrap();
            assert_eq!(aliases.find(&old_path()).unwrap(), Some(cross_root.clone()));
            assert_eq!(
                aliases.aliases().unwrap(),
                vec![alias(old_path(), cross_root)]
            );
        });
    }

    #[test]
    fn chain_collapse_on_write_after_two_moves_both_old_paths_point_at_the_page_id_one_hop_each() {
        with_repos(|aliases, _| {
            // Move 1 records the first old path; move 2 records the second. register() only accepts a PAGE
            // (root, id), so neither row can reference the other: the chain is collapsed by construction and every
            // lookup is a single hop.
            aliases.register(&older_path(), &target()).unwrap();
            aliases.register(&old_path(), &target()).unwrap();
            assert_eq!(aliases.find(&older_path()).unwrap(), Some(target()));
            assert_eq!(aliases.find(&old_path()).unwrap(), Some(target()));
            in_any_order(
                aliases.aliases().unwrap(),
                vec![alias(older_path(), target()), alias(old_path(), target())],
            );
        });
    }

    #[test]
    fn re_registering_a_path_re_points_it_one_row_per_rooted_path() {
        with_repos(|aliases, _| {
            aliases.register(&old_path(), &target()).unwrap();
            aliases.register(&old_path(), &other_target()).unwrap();
            assert_eq!(aliases.find(&old_path()).unwrap(), Some(other_target()));
            assert_eq!(
                aliases.aliases().unwrap(),
                vec![alias(old_path(), other_target())]
            );
        });
    }

    #[test]
    fn re_pointing_an_alias_to_a_target_in_a_different_root_carries_the_new_target_root_fix_blocking_1()
     {
        with_repos(|aliases, _| {
            // First point at extra's X, then re-point the SAME (root, path) to main's Y. The DO UPDATE arm must
            // re-set target_root or the read-back keeps the STALE extra root.
            aliases
                .register(&old_path(), &rooted(extra(), page_id()))
                .unwrap();
            aliases
                .register(&old_path(), &rooted(main(), other_id()))
                .unwrap();
            assert_eq!(
                aliases.find(&old_path()).unwrap(),
                Some(rooted(main(), other_id()))
            );
        });
    }

    #[test]
    fn the_same_alias_path_in_two_roots_is_two_independent_rows_per_root_url_space_c2() {
        with_repos(|aliases, _| {
            let mirrored = RootedPath {
                root: extra(),
                path: old_path().path,
            };
            aliases.register(&old_path(), &target()).unwrap();
            aliases.register(&mirrored, &other_target()).unwrap();
            assert_eq!(aliases.find(&old_path()).unwrap(), Some(target()));
            assert_eq!(aliases.find(&mirrored).unwrap(), Some(other_target()));
            in_any_order(
                aliases.aliases().unwrap(),
                vec![alias(old_path(), target()), alias(mirrored, other_target())],
            );
        });
    }

    #[test]
    fn canonical_shadow_drop_the_shadowed_alias_is_removed_and_recorded_as_a_redirect_conflict_issue()
     {
        with_repos(|aliases, id_map| {
            aliases.register(&old_path(), &target()).unwrap();

            // A live canonical page now claims old_path (a live canonical path always wins): the alias pass's
            // pattern drops the shadowed alias, then persists the issue.
            let dropped = aliases.drop_shadowed(&old_path()).unwrap();
            assert_eq!(dropped, Some(alias(old_path(), target())));
            assert_eq!(aliases.find(&old_path()).unwrap(), None);

            let issue = IdentityIssue::RedirectConflict(RedirectConflict {
                root: old_path().root,
                path: old_path().path,
                message: format!(
                    "alias to page {} dropped: shadowed by a live canonical path",
                    dropped.unwrap().target.id
                ),
            });
            id_map.record(&issue).unwrap();
            assert_eq!(id_map.issues().unwrap(), vec![issue]);
        });
    }

    #[test]
    fn drop_shadowed_only_drops_its_own_roots_row_a_cross_root_canonical_never_sheds_another_roots_alias()
     {
        with_repos(|aliases, _| {
            let mirrored = RootedPath {
                root: extra(),
                path: old_path().path,
            };
            aliases.register(&old_path(), &target()).unwrap();
            aliases.register(&mirrored, &other_target()).unwrap();
            assert_eq!(
                aliases.drop_shadowed(&mirrored).unwrap(),
                Some(alias(mirrored.clone(), other_target()))
            );
            assert_eq!(aliases.find(&mirrored).unwrap(), None);
            assert_eq!(aliases.find(&old_path()).unwrap(), Some(target()));
        });
    }

    #[test]
    fn drop_shadowed_is_null_when_no_alias_claims_the_canonical_path() {
        with_repos(|aliases, _| {
            assert_eq!(aliases.drop_shadowed(&old_path()).unwrap(), None);
        });
    }

    #[test]
    fn binary_at_rest_every_stored_url_alias_id_is_exactly_16_bytes_direct_sql_below_the_adapter() {
        with_repos(|aliases, _| {
            aliases.register(&old_path(), &target()).unwrap();
            aliases.register(&older_path(), &other_target()).unwrap();
            assert_eq!(query_long(aliases, "SELECT count(*) FROM url_alias"), 2);
            assert_eq!(
                query_long(
                    aliases,
                    "SELECT count(*) FROM url_alias WHERE length(id) != 16"
                ),
                0
            );
        });
    }

    #[test]
    fn aliases_decodes_the_id_before_the_target_root_so_a_bad_id_outranks_a_bad_target_root() {
        with_repos(|aliases, _| {
            aliases.register(&old_path(), &target()).unwrap();
            aliases
                .db
                .autocommit::<_, StoreError>(|c| {
                    c.execute_batch(
                        "UPDATE url_alias SET id = x'BADBAD', target_root = 'NOT A SLUG'",
                    )
                    .map_err(store_error)
                })
                .unwrap();
            assert_eq!(
                aliases.aliases().unwrap_err().to_string(),
                "Expected exactly 16 bytes, but was [-70, -37, -83] of size 3"
            );
        });
    }

    #[test]
    fn wrong_storage_classes_coerce_as_xerial_does_before_every_column_adapter() {
        with_repos(|aliases, _| {
            aliases
                .db
                .autocommit::<_, StoreError>(|c| {
                    c.execute_batch(WRONG_STORAGE).map_err(store_error)
                })
                .unwrap();
            assert_eq!(query_long(aliases, "SELECT count(*) FROM url_alias"), 2);
            let coerced_target = rooted(
                extra(),
                PageId::from_byte_array(b"abcdefghijklmnop").unwrap(),
            );
            let matching = at(main(), "guides/a");
            let unmatched = at(main(), "guides/b");
            in_any_order(
                aliases.aliases().unwrap(),
                vec![
                    alias(matching.clone(), coerced_target.clone()),
                    alias(unmatched.clone(), target()),
                ],
            );
            assert_eq!(aliases.find(&unmatched).unwrap(), None);
            assert_eq!(
                aliases.find(&matching).unwrap(),
                Some(coerced_target.clone())
            );
            assert_eq!(
                aliases.drop_shadowed(&matching).unwrap(),
                Some(alias(matching.clone(), coerced_target))
            );
            assert_eq!(query_long(aliases, "SELECT count(*) FROM url_alias"), 1);
        });
    }
}
