//! Port of `server/src/main/kotlin/com/plainbase/frameworks/runtime/ContentRepositories.kt`.

use std::fmt;
use std::sync::Arc;

use plainbase_domain::repository::{
    DirtyPageRepository, IdMapRepository, PageCheckpointRepository, RetirementRepository,
    RootTopologyRepository, UrlAliasRepository,
};
use plainbase_store::sqldelight::{
    AppDb, SqlDelightDirtyPageRepository, SqlDelightIdMapRepository,
    SqlDelightPageCheckpointRepository, SqlDelightRetirementRepository,
    SqlDelightRootTopologyRepository, SqlDelightUrlAliasRepository,
};

/// Shared content repositories over a caller-owned database.
pub struct ContentRepositories {
    pub id_map: Arc<dyn IdMapRepository>,
    pub aliases: Arc<dyn UrlAliasRepository>,
    pub checkpoints: Arc<dyn PageCheckpointRepository>,
    pub dirty_pages: Arc<dyn DirtyPageRepository>,
    pub retirements: Arc<dyn RetirementRepository>,
    pub topology: Arc<dyn RootTopologyRepository>,
}

impl fmt::Debug for ContentRepositories {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContentRepositories")
            .finish_non_exhaustive()
    }
}

impl ContentRepositories {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self {
            id_map: Arc::new(SqlDelightIdMapRepository::new(Arc::clone(&db))),
            aliases: Arc::new(SqlDelightUrlAliasRepository::new(Arc::clone(&db))),
            checkpoints: Arc::new(SqlDelightPageCheckpointRepository::new(Arc::clone(&db))),
            dirty_pages: Arc::new(SqlDelightDirtyPageRepository::new(Arc::clone(&db))),
            retirements: Arc::new(SqlDelightRetirementRepository::new(Arc::clone(&db))),
            topology: Arc::new(SqlDelightRootTopologyRepository::new(db)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::PageId;
    use plainbase_domain::repository::{DirtyPage, Stage};
    use plainbase_domain::root::{RootName, RootedPageId, RootedPath};
    use rusqlite::Connection;
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct DirtyFixture {
        page_id: String,
        path: String,
        expected_hash: String,
    }

    #[test]
    fn content_repositories_are_stable_and_usable_over_the_supplied_driver() {
        let fixture: DirtyFixture = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/content-repositories/dirty-page.json"
        )))
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("plainbase.db");
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../server/src/main/sqldelight/schema/18.db"
            ),
            &path,
        )
        .unwrap();
        let opened = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&opened);
        let db = Arc::new(AppDb::new(
            move || {
                observed.fetch_add(1, Ordering::SeqCst);
                Connection::open(&path)
            },
            Duration::from_millis(3000),
        ));
        let repositories = ContentRepositories::new(Arc::clone(&db));
        for _ in 0..2 {
            assert!(Arc::ptr_eq(&repositories.id_map, &repositories.id_map));
            assert!(Arc::ptr_eq(&repositories.aliases, &repositories.aliases));
            assert!(Arc::ptr_eq(
                &repositories.checkpoints,
                &repositories.checkpoints
            ));
            assert!(Arc::ptr_eq(
                &repositories.dirty_pages,
                &repositories.dirty_pages
            ));
            assert!(Arc::ptr_eq(
                &repositories.retirements,
                &repositories.retirements
            ));
            assert!(Arc::ptr_eq(&repositories.topology, &repositories.topology));
        }
        // No connection was opened, so construction cannot have executed any statement or closed a driver.
        assert_eq!(opened.load(Ordering::SeqCst), 0);
        assert_eq!(Arc::strong_count(&db), 7);

        let page_id = PageId::require(&fixture.page_id).unwrap();
        let path = RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(&fixture.path).unwrap(),
        };
        let rooted_id = RootedPageId {
            root: RootName::PRIMARY,
            id: page_id,
        };
        let expected = DirtyPage {
            page_id,
            path,
            expected_hash: fixture.expected_hash,
            stage: Stage::Writing,
        };
        repositories
            .dirty_pages
            .mark(
                page_id,
                &expected.path,
                &expected.expected_hash,
                expected.stage,
            )
            .unwrap();
        let through_group = repositories.dirty_pages.get(&rooted_id).unwrap().unwrap();
        let adapter = SqlDelightDirtyPageRepository::new(Arc::clone(&db));
        assert_eq!(adapter.get(&rooted_id).unwrap(), Some(expected.clone()));
        assert_eq!(through_group, expected);
        assert_eq!(through_group.path, expected.path);
        assert_eq!(through_group.page_id, expected.page_id);
        assert_eq!(through_group.expected_hash, expected.expected_hash);
        assert_eq!(through_group.stage, expected.stage);
        assert_eq!(opened.load(Ordering::SeqCst), 1);

        drop(adapter);
        drop(repositories);
        // Dropping the group only releases its references; the caller's database remains usable.
        assert_eq!(Arc::strong_count(&db), 1);
        assert_eq!(
            SqlDelightDirtyPageRepository::new(Arc::clone(&db))
                .get(&rooted_id)
                .unwrap(),
            Some(expected)
        );
        let weak = Arc::downgrade(&db);
        drop(db);
        assert!(weak.upgrade().is_none());
    }
}
