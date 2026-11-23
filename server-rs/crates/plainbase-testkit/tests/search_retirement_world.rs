use std::error::Error;
use std::fs;
use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_config::RootsOrigin;
use plainbase_domain::content::TreePath;
use plainbase_domain::repository::{
    DirtyPage, DirtyPageRepository, IdMapRepository, PageCheckpointRepository, Stage,
};
use plainbase_domain::root::{HistoryMode, RootName, RootedPageId, RootedPath};
use plainbase_domain::search::SearchProvider;
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightDirtyPageRepository};
use plainbase_testkit::{
    SearchRetirementPublication, SearchRetirementWorld, SearchRetirementWorldError,
};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

#[test]
fn seeded_corpus_indexes_under_both_roots() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let config = world.command_config(None)?;
    assert_eq!(config.roots.origin, RootsOrigin::Explicit);
    assert!(config.roots.primary_declared);
    assert_eq!(config.host, "127.0.0.1");
    assert_eq!(config.port, 0);
    assert_eq!(config.content_dir, world.main_dir());
    assert_eq!(config.data_dir, world.data_dir());
    assert_eq!(config.app_database_path(), world.app_database_path());
    assert_eq!(config.search_database_path(), world.search_database_path());
    let roots = config.roots.list();
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0].name, RootName::PRIMARY);
    assert_eq!(&roots[1].name, world.handbook());
    assert_eq!(roots[0].local_path(), Some(world.main_dir()));
    assert_eq!(roots[1].local_path(), Some(world.handbook_dir()));
    assert!(
        roots
            .iter()
            .all(|root| root.editable && root.history == HistoryMode::Off)
    );

    let expected = IndexSet::from([
        RootedPageId {
            root: RootName::PRIMARY,
            id: world.victim_id,
        },
        RootedPageId {
            root: RootName::PRIMARY,
            id: world.main_anchor_id,
        },
        RootedPageId {
            root: world.handbook().clone(),
            id: world.handbook_anchor_id,
        },
        RootedPageId {
            root: world.handbook().clone(),
            id: world.handbook_victim_id,
        },
        RootedPageId {
            root: world.handbook().clone(),
            id: world.handbook_control_id,
        },
    ]);
    let snapshot = world.builder()?.rebuild()?;
    assert_eq!(
        snapshot
            .pages()
            .iter()
            .map(|page| page.rooted())
            .collect::<IndexSet<_>>(),
        expected
    );
    assert_eq!(
        world
            .provider()?
            .indexed_state()?
            .into_keys()
            .collect::<IndexSet<_>>(),
        expected
    );
    assert_eq!(
        world
            .checkpoints()?
            .load()
            .into_keys()
            .collect::<IndexSet<_>>(),
        expected
    );
    world.close()
}

#[test]
fn reopen_preserves_durable_app_and_search_state_and_can_narrow_to_docs() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let docs = RootName::PRIMARY;
    let handbook = world.handbook().clone();
    let victim = RootedPageId {
        root: handbook.clone(),
        id: world.handbook_victim_id,
    };
    let control = RootedPath {
        root: handbook.clone(),
        path: TreePath::require("control.md")?,
    };
    let hash = world.content_hash(&fs::read(world.handbook_control_path())?);
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    fs::remove_file(world.handbook_victim_path())?;
    world.builder()?.rebuild()?;
    world
        .dirty_pages()?
        .mark(world.handbook_control_id, &control, &hash, Stage::Indexing)?;

    let before = world.application_metadata()?;
    assert_eq!(before.retired, IndexSet::from([victim.clone()]));
    assert_eq!(before.retired_bindings, world.id_map()?.retired_bindings()?);
    assert_eq!(before.retired_bindings.len(), 1);
    assert_eq!(before.bindings, world.id_map()?.bindings()?);
    assert_eq!(before.bindings.len(), 4);
    assert_eq!(before.checkpoints, world.checkpoints()?.load());
    assert_eq!(before.checkpoints.len(), 4);
    assert!(!before.checkpoints.contains_key(&victim));
    assert_eq!(
        before.dirty_pages,
        [DirtyPage {
            page_id: world.handbook_control_id,
            path: control,
            expected_hash: hash,
            stage: Stage::Indexing,
        }],
    );
    assert_eq!(before.observations.len(), 2);
    assert!(
        before
            .observations
            .values()
            .all(|observation| observation.value() > 0)
    );
    assert_eq!(
        before.binding_epochs.keys().collect::<Vec<_>>(),
        [&docs, &handbook]
    );
    assert!(
        before
            .binding_epochs
            .values()
            .all(|epoch| epoch.value() > 0)
    );
    let fts = world.provider()?.indexed_state()?;
    assert_eq!(fts.len(), 4);
    assert!(!fts.contains_key(&victim));
    let old_builder = Arc::clone(world.builder()?);

    let handbook_only = IndexSet::from([handbook.clone()]);
    assert_eq!(
        world
            .command_config(Some(&handbook_only))
            .unwrap_err()
            .to_string(),
        "the explicit fixture config must retain the docs root",
    );
    assert_eq!(
        world.reopen(Some(&handbook_only)).unwrap_err().to_string(),
        "the selected fixture graph must retain the docs root",
    );
    assert!(Arc::ptr_eq(&old_builder, world.builder()?));

    let docs_only = IndexSet::from([docs.clone()]);
    world.reopen(Some(&docs_only))?;
    assert!(!Arc::ptr_eq(&old_builder, world.builder()?));
    assert!(world.builder()?.current().pages().is_empty());
    assert_eq!(world.source_roots()?, &docs_only);
    assert_eq!(world.command_config(None)?.roots.list().len(), 1);
    let reopened = world.application_metadata()?;
    assert_eq!(
        reopened.checkpoints, before.checkpoints,
        "reopen lost durable checkpoints"
    );
    assert_eq!(reopened, before);
    assert_eq!(world.provider()?.indexed_state()?, fts);

    world.reset_scan_observability();
    let narrowed = world.builder()?.rebuild()?;
    assert_eq!(narrowed.pages().len(), 2);
    assert_eq!(world.scanned_roots_snapshot(), [docs]);
    assert_eq!(world.provider()?.indexed_state()?, fts);
    drop(old_builder);
    world.close()
}

#[test]
fn offline_callback_reopens_after_success_and_leaves_the_stores_closed_on_error() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.builder()?.rebuild()?;
    let initial_search = world.provider()?.indexed_state()?;
    let old_search = Arc::clone(world.provider()?);
    let old_id_map = Arc::clone(world.id_map()?);
    let anchor = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("docs-anchor.md")?,
    };
    let anchor_id = world.main_anchor_id;
    let returned = world.with_stores_closed(|world| {
        assert!(old_search.indexed_state().is_err());
        assert!(old_id_map.bindings().is_err());
        assert!(matches!(
            world.provider(),
            Err(SearchRetirementWorldError::StoresClosed)
        ));
        let offline_app = Arc::new(DatabaseFactory::create_driver(world.app_database_path())?);
        let dirty_pages = SqlDelightDirtyPageRepository::new(offline_app.clone());
        dirty_pages.mark(anchor_id, &anchor, "offline-edit", Stage::Writing)?;
        offline_app.close()?;
        Ok("offline result")
    })?;
    assert_eq!(returned, "offline result");
    assert_eq!(
        world.application_metadata()?.dirty_pages,
        [DirtyPage {
            page_id: anchor_id,
            path: anchor,
            expected_hash: "offline-edit".into(),
            stage: Stage::Writing,
        }]
    );
    assert_eq!(world.provider()?.indexed_state()?, initial_search);
    assert!(!Arc::ptr_eq(&old_search, world.provider()?));

    let second_search = Arc::clone(world.provider()?);
    let second_id_map = Arc::clone(world.id_map()?);
    let failure = world.with_stores_closed::<()>(|_| {
        assert!(second_search.indexed_state().is_err());
        assert!(second_id_map.bindings().is_err());
        Err("offline callback failed".into())
    });
    assert_eq!(failure.unwrap_err().to_string(), "offline callback failed");
    assert!(matches!(
        world.builder(),
        Err(SearchRetirementWorldError::StoresClosed)
    ));
    let repeat = world.with_stores_closed(|_| Ok(()));
    assert_eq!(
        repeat.unwrap_err().downcast_ref(),
        Some(&SearchRetirementWorldError::StoresClosed)
    );

    world.reopen(None)?;
    assert_eq!(world.provider()?.indexed_state()?, initial_search);
    assert_eq!(world.application_metadata()?.dirty_pages.len(), 1);
    let data_dir = world.data_dir().to_owned();
    world.close()?;
    assert!(!data_dir.exists());
    assert!(matches!(
        world.builder(),
        Err(SearchRetirementWorldError::Closed)
    ));
    world.close()
}

#[test]
fn publication_finishes_checkpoint_then_search_then_records_retirements() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    assert!(world.checkpoints()?.load().contains_key(&victim));
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));

    fs::remove_file(world.victim_path())?;
    world.builder()?.rebuild()?;
    assert!(!world.checkpoints()?.load().contains_key(&victim));
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    let retired = IndexSet::from([victim]);
    use SearchRetirementPublication::{Checkpoint, Retirements, Search};
    assert_eq!(
        world.publication_events(),
        [
            Checkpoint,
            Search,
            Retirements(IndexSet::new()),
            Checkpoint,
            Search,
            Retirements(retired.clone())
        ],
    );
    assert_eq!(world.publication_retirements(), [IndexSet::new(), retired]);
    world.close()
}

#[test]
fn scan_log_and_retirement_reads_distinguish_full_and_targeted_work() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    assert!(world.scanned_roots_snapshot().is_empty());
    world.builder()?.rebuild()?;
    let visited = [RootName::PRIMARY, world.handbook().clone()];
    assert_eq!(world.scanned_roots_snapshot(), visited);
    assert_eq!(world.whole_retirement_read_count(), 1);
    assert_eq!(world.point_retirement_read_count(), 0);

    world.reset_scan_observability();
    world.update_main_anchor()?;
    let anchor = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("docs-anchor.md")?,
    };
    world.builder()?.reindex(&anchor)?;
    assert!(world.scanned_roots_snapshot().is_empty());
    assert_eq!(world.whole_retirement_read_count(), 1);
    assert_eq!(world.point_retirement_read_count(), 1);
    let changed = fs::read(world.main_anchor_path())?;
    assert_eq!(
        changed,
        world.page_bytes(
            world.main_anchor_id,
            "Docs anchor",
            "anchor term changed after the lost retirement delivery.",
        ),
    );
    let id = RootedPageId {
        root: anchor.root,
        id: world.main_anchor_id,
    };
    assert_eq!(
        world.provider()?.indexed_state()?[&id].content_hash,
        world.content_hash(&changed)
    );
    let entries: i64 = world.with_search_writer(|writer| {
        Ok(writer
            .prepare_cached("SELECT COUNT(*) FROM search_page")?
            .query_row([], |row| row.get(0))?)
    })?;
    assert_eq!(entries, 5);

    world.builder()?.rebuild()?;
    assert_eq!(world.scanned_roots_snapshot(), visited);
    assert_eq!(world.whole_retirement_read_count(), 2);
    assert_eq!(world.point_retirement_read_count(), 1);
    world.close()
}
