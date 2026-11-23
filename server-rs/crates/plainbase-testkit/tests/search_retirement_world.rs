use std::error::Error;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_config::RootsOrigin;
use plainbase_domain::content::TreePath;
use plainbase_domain::repository::{
    DirtyPage, DirtyPageRepository, IdMapRepository, PageCheckpointRepository, Stage,
};
use plainbase_domain::root::{HistoryMode, RootName, RootedPageId, RootedPath};
use plainbase_domain::search::{SearchProvider, SearchQuery};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightDirtyPageRepository};
use plainbase_testkit::{
    SearchRetirementPublication, SearchRetirementRaceError, SearchRetirementWorld,
    SearchRetirementWorldError,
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

#[test]
fn renderer_panics_once_at_the_default_trigger_then_builder_recovers() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let builder = world.builder()?;
    world.fail_next_render(None)?;

    let panic = catch_unwind(AssertUnwindSafe(|| builder.rebuild()))
        .expect_err("armed renderer should panic during rebuild");
    assert_eq!(
        panic.downcast_ref::<String>().map(String::as_str),
        Some("renderer unavailable for RED oracle at docs-anchor.md")
    );
    assert_eq!(world.renderer_failure_count(), 1);

    assert_eq!(builder.rebuild()?.pages().len(), 5);
    assert_eq!(world.renderer_failure_count(), 1);
    world.close()
}

#[test]
fn renderer_stays_armed_until_the_explicit_path_is_rendered() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let builder = world.builder()?;
    let dir = world.main_dir().join("nested");
    let target = dir.join("trigger.md");
    world.fail_next_render(Some(&target))?;

    assert_eq!(builder.rebuild()?.pages().len(), 5);
    assert_eq!(world.renderer_failure_count(), 0);

    fs::create_dir(&dir)?;
    fs::rename(world.docs_render_trigger_path(), &target)?;
    let panic = catch_unwind(AssertUnwindSafe(|| builder.rebuild()))
        .expect_err("armed renderer should panic at the explicit path");
    assert_eq!(
        panic.downcast_ref::<String>().map(String::as_str),
        Some("renderer unavailable for RED oracle at nested/trigger.md")
    );
    assert_eq!(world.renderer_failure_count(), 1);
    world.close()
}

#[test]
fn search_publication_fails_twice_then_delivers_the_retirement() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    let failure = world.fail_next_search_publications(-1).unwrap_err();
    assert_eq!(failure, SearchRetirementWorldError::NegativeFaultCount(-1));
    assert_eq!(
        failure.to_string(),
        "fault count must be nonnegative (got -1)"
    );
    world.fail_next_search_publications(2)?;
    fs::remove_file(world.victim_path())?;

    let retired = world.builder()?.rebuild()?;
    assert_eq!(
        world.search_publication_failure_count(),
        1,
        "the search publication listener should inject its first failure"
    );
    assert_eq!(world.search_publication_invocation_count(), 2);
    assert_eq!(world.search_publication_failures_remaining(), 1);
    assert_eq!(world.whole_retirement_read_count(), 1);
    assert!(retired.page_at(&victim).is_none());
    assert!(!world.checkpoints()?.load().contains_key(&victim));
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    use SearchRetirementPublication::{Checkpoint, Retirements, Search};
    assert_eq!(
        world.publication_events(),
        [
            Checkpoint,
            Search,
            Retirements(IndexSet::new()),
            Checkpoint,
            Retirements(IndexSet::from([victim.clone()]))
        ],
    );

    world.reopen(None)?;
    world.builder()?.rebuild()?;
    assert_eq!(world.search_publication_invocation_count(), 3);
    assert_eq!(world.search_publication_failure_count(), 2);
    assert_eq!(world.search_publication_failures_remaining(), 0);
    assert_eq!(world.whole_retirement_read_count(), 1);
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));

    world.builder()?.rebuild()?;
    assert_eq!(world.search_publication_invocation_count(), 4);
    assert_eq!(world.search_publication_failure_count(), 2);
    assert_eq!(world.whole_retirement_read_count(), 2);
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    world.close()
}

#[test]
fn injected_delete_failure_leaves_fts_stale_until_the_next_rebuild() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    let query = SearchQuery::new("lost-delivery-victim-term".into(), 20, 0);
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let initial_search = world.provider()?.indexed_state()?;
    let initial_hits = world.provider()?.search(&query)?.total;
    assert!(initial_search.contains_key(&victim));
    assert!(initial_hits > 0);
    fs::remove_file(world.victim_path())?;
    world.fail_next_delete()?;

    assert!(world.builder()?.rebuild()?.page_at(&victim).is_none());
    assert_eq!(world.delete_failure_count(), 1);
    assert!(world.delegated_delete_exceptions().is_empty());
    assert!(world.application_metadata()?.retired.contains(&victim));
    assert_eq!(world.provider()?.indexed_state()?, initial_search);
    assert_eq!(world.provider()?.search(&query)?.total, initial_hits);

    world.builder()?.rebuild()?;
    assert_eq!(world.delete_failure_count(), 1);
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(world.provider()?.search(&query)?.total, 0);
    world.close()
}

#[test]
fn delegated_sqlite_delete_failure_is_recorded_and_forwarded() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.builder()?.rebuild()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    let before = world.provider()?.indexed_state()?;
    world.with_search_writer(|writer| {
        writer.execute_batch(
            "CREATE TRIGGER refuse_fixture_delete BEFORE DELETE ON search_page
             BEGIN SELECT RAISE(ABORT, 'delegated fixture delete failure'); END;",
        )?;
        Ok(())
    })?;

    let failure = world
        .provider()?
        .delete(std::slice::from_ref(&victim))
        .unwrap_err();
    let sql = failure
        .source()
        .and_then(|source| source.downcast_ref::<rusqlite::Error>())
        .expect("the caller receives the original SQLite failure");
    let code = rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER;
    assert_eq!(
        sql.sqlite_error().map(|error| error.extended_code),
        Some(code)
    );
    assert_eq!(failure.to_string(), "delegated fixture delete failure");
    let recorded = world.delegated_delete_exceptions();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].message, failure.to_string());
    assert_eq!(recorded[0].extended_code, Some(code));
    assert_eq!(world.delete_failure_count(), 0);
    assert_eq!(world.provider()?.indexed_state()?, before);

    world.with_search_writer(|writer| {
        writer.execute_batch("DROP TRIGGER refuse_fixture_delete")?;
        Ok(())
    })?;
    world.provider()?.delete(std::slice::from_ref(&victim))?;
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(world.delegated_delete_exceptions(), recorded);
    world.close()
}

#[test]
fn point_query_fails_once_without_a_whole_read_or_an_index_attempt() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.builder()?.rebuild()?;
    let anchor = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("docs-anchor.md")?,
    };
    let id = RootedPageId {
        root: RootName::PRIMARY,
        id: world.main_anchor_id,
    };
    let provider = world.provider()?;
    let before = provider.indexed_state()?;
    let prior_index_calls = provider.index_calls();
    world.update_main_anchor()?;
    let hash = world.content_hash(&fs::read(world.main_anchor_path())?);
    assert_ne!(before[&id].content_hash, hash);
    world.fail_next_point_query();

    let failure = world.builder()?.reindex(&anchor).unwrap_err();
    assert_eq!(
        failure.to_string(),
        "point retirement query unavailable for targeted RED oracle"
    );
    assert_eq!(world.point_retirement_read_count(), 1);
    assert_eq!(world.whole_retirement_read_count(), 1);
    assert_eq!(provider.index_calls(), prior_index_calls);
    assert_eq!(provider.indexed_state()?, before);
    assert_eq!(
        world
            .builder()?
            .current()
            .page_at(&id)
            .unwrap()
            .content_hash,
        hash
    );

    world.builder()?.reindex(&anchor)?;
    assert_eq!(world.point_retirement_read_count(), 2);
    assert_eq!(world.whole_retirement_read_count(), 1);
    assert_eq!(provider.index_calls(), prior_index_calls + 1);
    assert_eq!(provider.indexed_state()?[&id].content_hash, hash);
    world.close()
}

#[test]
fn provider_counts_failed_indexes_and_records_attempt_failure_and_success() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.builder()?.rebuild()?;
    let anchor = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("docs-anchor.md")?,
    };
    let id = RootedPageId {
        root: RootName::PRIMARY,
        id: world.main_anchor_id,
    };
    let provider = world.provider()?;
    let before = provider.indexed_state()?;
    assert_eq!(provider.index_calls(), 1);
    assert!(world.provider_events_snapshot().is_empty());
    provider.reset_observability();
    world.update_main_anchor()?;
    let hash = world.content_hash(&fs::read(world.main_anchor_path())?);
    assert_ne!(before[&id].content_hash, hash);
    world.set_record_monitor_events(true)?;
    provider.fail_next_indexes(2)?;
    assert_eq!(
        provider.fail_next_indexes(-1).unwrap_err(),
        SearchRetirementWorldError::NegativeFaultCount(-1)
    );

    for attempt in 1..=2 {
        let failure = world.builder()?.reindex(&anchor).unwrap_err();
        assert_eq!(
            failure.to_string(),
            "search index unavailable for race recovery oracle"
        );
        assert_eq!(provider.index_calls(), attempt);
        assert_eq!(provider.index_failures_remaining(), 2 - attempt);
        assert_eq!(provider.indexed_state()?, before);
    }
    world.builder()?.reindex(&anchor)?;
    assert_eq!(provider.index_calls(), 3);
    assert_eq!(provider.indexed_state()?[&id].content_hash, hash);
    let events = [
        "index-attempt",
        "index-failure",
        "index-attempt",
        "index-failure",
        "index-attempt",
        "creator-index",
    ];
    assert_eq!(world.provider_events_snapshot(), events);

    provider.fail_next_indexes(2)?;
    provider.reset_observability();
    assert_eq!(provider.index_calls(), 0);
    assert_eq!(provider.index_failures_remaining(), 0);
    assert_eq!(world.provider_events_snapshot(), events);
    world.close()
}

#[test]
fn rebuild_gate_holds_the_old_fts_generation_until_release() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    fs::remove_file(world.victim_path())?;
    world.fail_next_search_publications(1)?;
    assert!(world.builder()?.rebuild()?.page_at(&victim).is_none());
    let builder = world.builder()?;
    let provider = world.provider()?;
    let before = provider.indexed_state()?;
    assert!(before.contains_key(&victim));

    world.with_search_writer(|writer| {
        writer.execute_batch(
            "CREATE TEMP TRIGGER refuse_fixture_swap BEFORE UPDATE OF value ON search_meta
             WHEN OLD.key = 'active_generation'
             BEGIN SELECT RAISE(ABORT, 'fixture swap failure'); END;",
        )?;
        Ok(())
    })?;
    let failed_gate = world.arm_next_rebuild_gate()?;
    failed_gate.release();
    let failure = builder.rebuild_search_index().unwrap_err();
    assert_eq!(failure.to_string(), "fixture swap failure");
    assert!(failed_gate.wait_until_entered(Duration::ZERO));
    assert!(!failed_gate.wait_until_completed(Duration::from_millis(10)));
    assert!(world.provider_events_snapshot().is_empty());
    assert_eq!(provider.indexed_state()?, before);
    world.with_search_writer(|writer| {
        writer.execute_batch("DROP TRIGGER refuse_fixture_swap")?;
        Ok(())
    })?;

    let gate = world.arm_next_rebuild_gate()?;
    let timeout = Duration::from_secs(10);

    let (entered, during, events_during, completed_early, completed, rebuilt) =
        thread::scope(|scope| {
            let rebuild = scope.spawn(|| builder.rebuild_search_index());
            let entered = gate.wait_until_entered(timeout);
            let during = provider.indexed_state();
            let events_during = world.provider_events_snapshot();
            let completed_early = gate.wait_until_completed(Duration::ZERO);
            gate.release();
            let completed = gate.wait_until_completed(timeout);
            let rebuilt = rebuild.join().expect("the rebuild thread did not panic");
            (
                entered,
                during,
                events_during,
                completed_early,
                completed,
                rebuilt,
            )
        });
    assert!(entered);
    assert_eq!(during?, before);
    assert!(events_during.is_empty());
    assert!(!completed_early);
    assert!(completed);
    assert_eq!(rebuilt?, 4);
    assert!(!provider.indexed_state()?.contains_key(&victim));
    assert_eq!(world.provider_events_snapshot(), ["old-swap-complete"]);
    assert_eq!(builder.rebuild_search_index()?, 4);
    assert_eq!(
        world.provider_events_snapshot(),
        ["old-swap-complete", "old-swap-complete"]
    );
    world.close()
}

#[test]
fn retirement_query_gate_parks_with_the_materialized_set_until_release() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let builder = world.builder()?;
    builder.rebuild()?;
    let expected = world.establish_retired_victim_with_stale_search()?;
    let gate = world.arm_retirement_query_gate();
    let timeout = Duration::from_secs(5);
    let handbook_victim = RootedPageId {
        root: world.handbook().clone(),
        id: world.handbook_victim_id,
    };
    let (entered, captured, applied, still_parked, completed, rebuilt) = thread::scope(|scope| {
        let rebuild = scope.spawn(|| builder.rebuild_search_index());
        let entered = gate.wait_until_entered(timeout);
        let captured = gate.captured();
        let applied = entered.then(|| world.retire(&handbook_victim.root, handbook_victim.id));
        let still_parked = !gate.wait_until_completed(Duration::ZERO) && !rebuild.is_finished();
        gate.release();
        let completed = entered && gate.wait_until_completed(timeout);
        let rebuilt = rebuild.join().expect("the rebuild thread did not panic");
        (entered, captured, applied, still_parked, completed, rebuilt)
    });

    assert!(entered, "the whole retirement read did not reach its gate");
    assert_eq!(captured, Some(&expected));
    assert_eq!(applied.unwrap()?, IndexSet::from([handbook_victim.clone()]));
    assert!(still_parked);
    assert!(completed);
    assert_eq!(rebuilt?, 4);
    assert!(
        world
            .provider()?
            .indexed_state()?
            .contains_key(&handbook_victim)
    );

    let consumed_gate = Arc::downgrade(&gate);
    drop(gate);
    assert!(consumed_gate.upgrade().is_none());
    assert_eq!(builder.rebuild_search_index()?, 3);
    assert!(
        !world
            .provider()?
            .indexed_state()?
            .contains_key(&handbook_victim)
    );
    world.close()
}

#[test]
fn operator_retirement_removes_the_exact_binding_without_deleting_the_file() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.builder()?.rebuild()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    let bytes = fs::read(world.victim_path())?;
    let id_map = world.id_map()?;
    let binding = id_map.binding_in_root(&victim.root, victim.id)?.unwrap();
    let handbook_binding = id_map.binding_in_root(world.handbook(), world.handbook_victim_id)?;
    assert!(handbook_binding.is_some());

    assert_eq!(
        world.retire(&victim.root, victim.id)?,
        IndexSet::from([victim.clone()])
    );
    let metadata = world.application_metadata()?;
    assert!(id_map.binding_in_root(&victim.root, victim.id)?.is_none());
    assert_eq!(metadata.retired, IndexSet::from([victim.clone()]));
    assert_eq!(metadata.retired_bindings.len(), 1);
    let retired = &metadata.retired_bindings[0];
    assert_eq!(retired.path, binding.path);
    assert_eq!(retired.id, binding.id);
    assert_eq!(retired.materialized, binding.materialized);
    assert!(!metadata.checkpoints.contains_key(&victim));
    assert_eq!(
        id_map.binding_in_root(world.handbook(), world.handbook_victim_id)?,
        handbook_binding
    );
    assert_eq!(fs::read(world.victim_path())?, bytes);

    let failure = world.retire(&victim.root, victim.id).unwrap_err();
    assert!(matches!(
        failure.downcast_ref(),
        Some(SearchRetirementRaceError::MissingBinding)
    ));
    assert_eq!(
        failure.to_string(),
        "page binding is missing for retirement"
    );
    world.close()
}

#[test]
fn retired_victim_setup_leaves_the_old_fts_row_but_excludes_the_victim_from_the_holder()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    let builder = world.builder()?;
    assert!(builder.rebuild()?.page_at(&victim).is_some());
    let provider = world.provider()?;
    let before = provider.indexed_state()?;
    assert!(before.contains_key(&victim));

    assert_eq!(
        world.establish_retired_victim_with_stale_search()?,
        IndexSet::from([victim.clone()])
    );
    assert_eq!(
        world.victim_path().symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(world.id_map()?.is_retired_unbound(&victim)?);
    assert!(builder.current().page_at(&victim).is_none());
    assert_eq!(provider.indexed_state()?, before);
    assert_eq!(world.delete_failure_count(), 1);
    world.close()
}

#[test]
fn race_observability_reset_clears_only_the_race_observations_and_index_faults() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.set_record_monitor_events(true)?;
    world.builder()?.rebuild()?;
    world.establish_retired_victim_with_stale_search()?;
    world.update_main_anchor()?;
    world.builder()?.reindex(&RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("docs-anchor.md")?,
    })?;
    world.with_search_writer(|writer| {
        writer.execute_batch(
            "CREATE TRIGGER refuse_reset_test_delete BEFORE DELETE ON search_page
             BEGIN SELECT RAISE(ABORT, 'reset test delete failure'); END;",
        )?;
        Ok(())
    })?;
    let provider = world.provider()?;
    let victim = RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    };
    assert!(provider.delete(&[victim]).is_err());
    provider.fail_next_indexes(2)?;
    assert_eq!(world.whole_retirement_read_count(), 2);
    assert_eq!(world.point_retirement_read_count(), 1);
    assert_eq!(world.delegated_delete_exceptions().len(), 1);
    assert!(!world.provider_events_snapshot().is_empty());
    assert!(provider.index_calls() > 0);
    assert_eq!(provider.index_failures_remaining(), 2);
    assert_eq!(world.delete_failure_count(), 1);
    let scans = world.scanned_roots_snapshot();
    let publications = world.publication_events();

    world.reset_race_observability()?;

    assert_eq!(world.whole_retirement_read_count(), 0);
    assert_eq!(world.point_retirement_read_count(), 0);
    assert!(world.delegated_delete_exceptions().is_empty());
    assert!(world.provider_events_snapshot().is_empty());
    assert_eq!(provider.index_calls(), 0);
    assert_eq!(provider.index_failures_remaining(), 0);
    assert_eq!(world.delete_failure_count(), 1);
    assert_eq!(world.scanned_roots_snapshot(), scans);
    assert_eq!(world.publication_events(), publications);
    provider.index(&[])?;
    assert_eq!(
        world.provider_events_snapshot(),
        ["index-attempt", "creator-index"]
    );
    world.close()
}
