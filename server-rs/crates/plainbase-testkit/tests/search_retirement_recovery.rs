//! File-backed search retirement scenarios: lost delivery, restart rebuild, carry, explicit reconciliation, targeted
//! writes, reclaim ordering, a lost data directory, and search database cleanup.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::{ContentStore, TreePath};
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::kt::SystemClock;
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::page::{PageId, PageIndex, PageIndexView};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::repository::{
    BindOutcome, DirtyPage, DirtyPageRepository, IdBinding, IdMapRepository, NoRetirements,
    NoTopology, PageCheckpointRepository, RetirementRepository, Stage, StoreError, Supersession,
};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingEpoch, BindingLatch, BindingRef, ObservationEpoch,
    ObservationId, RetiredBinding, RootAvailability, RootConvergence, RootLimbo, RootName,
    RootRegistry, RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_domain::search::{
    Highlight, PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchHit,
    SearchProvider, SearchQuery, SearchResults, SectionDocument,
};
use plainbase_domain::service::{
    CitationFactory, CreateIntent, FrontmatterPatcher, IndexBuilder, IndexBuilderPorts,
    IndexBuilderSource, MissingRootStore, PageIdentityService, PublicationListener,
    SearchIndexError, SearchIndexer, SectionSplitter, ServiceError, UrlAliasRegistry,
    UuidV7IdProvider, WriteHistoryHook, WriteIntent, WritePipeline, WritePipelinePorts,
};
use plainbase_fs::{DataDirLock, LocalContentStore, Marker};
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_store::search::{Fts5SearchProvider, SearchDb, SearchDbConnection};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, SqlDelightDirtyPageRepository, SqlDelightIdMapRepository,
    SqlDelightPageCheckpointRepository, SqlDelightRetirementRepository,
    SqlDelightUrlAliasRepository,
};
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, SearchRetirementApplicationMetadata, SearchRetirementWorld,
    allow_all_policies, local_root, write_page,
};
use rusqlite::Connection;
use tempfile::TempDir;

pub mod support;

type Fallible<T> = Result<T, Box<dyn Error + Send + Sync>>;
type TestResult = Fallible<()>;

const RENDER_FAILURE: &str = "renderer unavailable for RED oracle at docs-anchor.md";
/// The JVM fixtures wait up to ten seconds for every latch, gate and worker join.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long a worker must stay unfinished to count as waiting on the builder monitor.
const PARK_PROBE: Duration = Duration::from_millis(200);

#[test]
fn lost_delivery_survives_close_and_reopen_then_startup_rebuild_removes_the_stale_retired_row()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    let main_anchor = rooted(&RootName::PRIMARY, world.main_anchor_id);
    let handbook_anchor = rooted(&handbook, world.handbook_anchor_id);
    let handbook_victim = rooted(&handbook, world.handbook_victim_id);
    let handbook_control = rooted(&handbook, world.handbook_control_id);
    let warm_keys = IndexSet::from([
        victim.clone(),
        main_anchor.clone(),
        handbook_anchor.clone(),
        handbook_victim.clone(),
        handbook_control.clone(),
    ]);
    assert_eq!(indexed_keys(&world)?, warm_keys);
    for term in [
        "lost-delivery-victim-term",
        "main-anchor-term",
        "handbook-anchor-term",
        "handbook-victim-term",
        "handbook-control-term",
    ] {
        assert_recovery_search(&world, term, 1)?;
    }
    let previous_builder = Arc::clone(world.builder()?);

    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 1);
    fs::remove_file(world.victim_path())?;
    world.fail_next_delete()?;
    world.builder()?.rebuild()?;
    let id_map = world.id_map()?;
    assert!(
        id_map
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_some()
    );
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));

    world.reopen(None)?;
    assert!(!Arc::ptr_eq(world.builder()?, &previous_builder));
    assert!(world.builder()?.current().pages().is_empty());
    assert!(
        world
            .id_map()?
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_some()
    );
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    let stale = world
        .provider()?
        .search(&query("lost-delivery-victim-term"))?;
    assert_eq!(stale.total, 1);
    assert!(!stale.hits.is_empty());

    let startup = world.builder()?.rebuild()?;
    let expected_keys = IndexSet::from([
        main_anchor,
        handbook_anchor,
        handbook_victim,
        handbook_control,
    ]);
    let startup_keys: Vec<_> = startup.pages().iter().map(|page| page.rooted()).collect();
    assert_eq!(
        startup_keys.iter().cloned().collect::<IndexSet<_>>(),
        expected_keys
    );
    assert!(!startup_keys.contains(&victim));
    assert_eq!(
        world.publication_retirements().last(),
        Some(&IndexSet::new())
    );
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(indexed_keys(&world)?, expected_keys);
    for (term, total) in [
        ("lost-delivery-victim-term", 0),
        ("main-anchor-term", 1),
        ("handbook-anchor-term", 1),
        ("handbook-victim-term", 1),
        ("handbook-control-term", 1),
    ] {
        assert_recovery_search(&world, term, total)?;
    }
    drop(previous_builder);
    world.close()
}

#[test]
fn lost_search_delivery_is_recovered_by_the_next_real_rescan() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);

    assert_eq!(
        world
            .id_map()?
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .map(|binding| binding.path.path.value()),
        Some("victim.md".to_owned())
    );
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    assert!(search_total(&world, "lost-delivery-victim-term")? > 0);
    fs::remove_file(world.victim_path())?;
    world.fail_next_delete()?;

    world.builder()?.rebuild()?;

    assert_eq!(world.delete_failure_count(), 1);
    let id_map = world.id_map()?;
    assert!(
        id_map
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_some()
    );
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    assert!(search_total(&world, "lost-delivery-victim-term")? > 0);

    // The failed delivery leaves durable retirement in place; the next ordinary rescan must use that
    // current authority rather than trusting only the snapshot it just published.
    world.builder()?.rebuild()?;
    let keys = indexed_keys(&world)?;
    assert!(!keys.contains(&victim));
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 0);
    assert!(keys.contains(&rooted(&RootName::PRIMARY, world.main_anchor_id)));
    assert!(keys.contains(&rooted(world.handbook(), world.handbook_anchor_id)));
    world.close()
}

#[test]
fn lost_delivery_followed_by_two_failed_publications_needs_explicit_only_recovery() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);

    assert_eq!(
        world
            .id_map()?
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .map(|binding| binding.path.path.value()),
        Some("victim.md".to_owned())
    );
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    assert!(search_total(&world, "lost-delivery-victim-term")? > 0);
    fs::remove_file(world.victim_path())?;
    world.fail_next_search_publications(2)?;
    world.builder()?.rebuild()?;
    world.update_main_anchor()?;
    world.builder()?.rebuild()?;

    let retirements = world.publication_retirements();
    assert!(retirements.contains(&IndexSet::from([victim.clone()])));
    assert_eq!(retirements.last(), Some(&IndexSet::new()));
    assert_eq!(world.search_publication_invocation_count(), 3);
    assert_eq!(world.search_publication_failure_count(), 2);
    assert_eq!(world.search_publication_failures_remaining(), 0);
    let id_map = world.id_map()?;
    assert!(
        id_map
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_some()
    );
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    assert!(search_total(&world, "lost-delivery-victim-term")? > 0);
    assert_eq!(world.search_publication_failures_remaining(), 0);

    // An intervening empty publication must not erase durable retirement before the explicit generation
    // rebuild gets a chance to reconcile the engine.
    world.builder()?.rebuild_search_index()?;
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 0);
    assert_eq!(world.search_publication_invocation_count(), 3);
    world.close()
}

#[test]
fn retirement_followed_by_failed_render_is_recovered_by_immediate_explicit_rebuild() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    let before = world.builder()?.rebuild()?;
    let victim = rooted(&handbook, world.handbook_victim_id);
    let control = rooted(&handbook, world.handbook_control_id);
    let checkpoints_before_retirement = world.checkpoints()?.load();

    assert!(before.page_at(&victim).is_some());
    assert!(before.page_at(&control).is_some());
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    assert!(search_total(&world, "handbook-victim-term")? > 0);
    fs::remove_file(world.handbook_victim_path())?;
    world.fail_next_render(None)?;

    let failure = rebuild_failure(&world)?;

    assert_eq!(failure.as_deref(), Some(RENDER_FAILURE));
    assert_eq!(world.renderer_failure_count(), 1);
    let id_map = world.id_map()?;
    assert!(
        id_map
            .binding_in_root(&handbook, world.handbook_victim_id)?
            .is_none()
    );
    assert!(
        id_map
            .retired_at(&handbook, world.handbook_victim_id)?
            .is_some()
    );
    assert!(Arc::ptr_eq(&world.builder()?.current(), &before));
    assert!(checkpoints_before_retirement.contains_key(&victim));
    assert!(!world.checkpoints()?.load().contains_key(&victim));

    let observation = explicit_recovery(&world, &victim, &control)?;
    assert_eq!(
        observation,
        ExplicitRecoveryObservation {
            victim_raw: false,
            victim_terms: 0,
            control_raw: true,
            control_terms: 1,
            returned_pages: before.pages().len() - 1,
            holder_unchanged: true,
            checkpoints_unchanged: true,
        }
    );
    world.close()
}

#[test]
fn a_failed_render_without_retirement_carries_an_unavailable_root_and_self_heals_a_missing_engine_row()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&handbook, world.handbook_victim_id);
    let control = rooted(&handbook, world.handbook_control_id);

    assert_eq!(search_total(&world, "handbook-victim-term")?, 1);
    assert_eq!(search_total(&world, "handbook-control-term")?, 1);
    world.fail_next_render(None)?;
    let failure = rebuild_failure(&world)?;
    assert_eq!(failure.as_deref(), Some(RENDER_FAILURE));
    let id_map = world.id_map()?;
    assert!(
        id_map
            .retired_at(&handbook, world.handbook_victim_id)?
            .is_none()
    );
    assert!(
        id_map
            .binding_in_root(&handbook, world.handbook_victim_id)?
            .is_some()
    );
    assert!(id_map.retired_unbound_ids()?.is_empty());

    world
        .availability()?
        .mark_unavailable(&handbook, UnavailableCause::Vanished);
    let carried = world.builder()?.rebuild()?;
    let carried_ids = section_ids(&carried, &handbook);
    assert!(carried_ids.contains(&victim));
    assert!(carried_ids.contains(&control));
    let raw = world.provider()?.indexed_state()?;
    assert!(raw.contains_key(&victim));
    assert!(raw.contains_key(&control));

    world.provider()?.delete(std::slice::from_ref(&victim))?;
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(search_total(&world, "handbook-victim-term")?, 0);
    world.update_main_anchor()?;
    world.builder()?.rebuild()?;

    assert!(world.id_map()?.retired_unbound_ids()?.is_empty());
    let raw = world.provider()?.indexed_state()?;
    assert!(raw.contains_key(&victim));
    assert!(raw.contains_key(&control));
    assert_eq!(search_total(&world, "handbook-victim-term")?, 1);
    assert_eq!(search_total(&world, "handbook-control-term")?, 1);
    world.close()
}

#[test]
fn a_successful_retirement_removes_the_stale_row_during_the_same_publication_sync() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);

    fs::remove_file(world.victim_path())?;
    world.builder()?.rebuild()?;
    let retired = IndexSet::from([victim.clone()]);
    assert_eq!(world.publication_retirements().last(), Some(&retired));
    assert_eq!(world.id_map()?.retired_unbound_ids()?, retired);
    assert!(
        world
            .id_map()?
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );

    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 0);
    assert_eq!(
        indexed_keys(&world)?,
        IndexSet::from([
            rooted(&RootName::PRIMARY, world.main_anchor_id),
            rooted(&handbook, world.handbook_anchor_id),
            rooted(&handbook, world.handbook_victim_id),
            rooted(&handbook, world.handbook_control_id),
        ])
    );
    assert_eq!(search_total(&world, "main-anchor-term")?, 1);
    world.close()
}

#[test]
fn retirement_failure_then_unavailable_root_carry_incrementally_removes_only_the_victim()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    let before = world.builder()?.rebuild()?;
    let victim = rooted(&handbook, world.handbook_victim_id);
    let control = rooted(&handbook, world.handbook_control_id);
    fs::remove_file(world.handbook_victim_path())?;
    world.fail_next_render(None)?;
    let failure = rebuild_failure(&world)?;

    assert_eq!(failure.as_deref(), Some(RENDER_FAILURE));
    assert_eq!(world.renderer_failure_count(), 1);
    let id_map = world.id_map()?;
    assert!(
        id_map
            .retired_at(&handbook, world.handbook_victim_id)?
            .is_some()
    );
    assert!(
        id_map
            .binding_in_root(&handbook, world.handbook_victim_id)?
            .is_none()
    );
    assert!(before.page_at(&victim).is_some());
    assert!(before.page_at(&control).is_some());
    assert!(Arc::ptr_eq(&world.builder()?.current(), &before));
    world
        .availability()?
        .mark_unavailable(&handbook, UnavailableCause::Vanished);
    world.update_main_anchor()?;

    let carried = world.builder()?.rebuild()?;
    let carried_ids = section_ids(&carried, &handbook);
    let raw = world.provider()?.indexed_state()?;
    let observation = CarryRecoveryObservation {
        holder_contains_victim: carried_ids.contains(&victim),
        holder_contains_control: carried_ids.contains(&control),
        victim_raw: raw.contains_key(&victim),
        victim_terms: search_total(&world, "handbook-victim-term")?,
        control_raw: raw.contains_key(&control),
        control_terms: search_total(&world, "handbook-control-term")?,
    };
    assert_eq!(
        observation,
        CarryRecoveryObservation {
            holder_contains_victim: true,
            holder_contains_control: true,
            victim_raw: false,
            victim_terms: 0,
            control_raw: true,
            control_terms: 1,
        }
    );
    world.close()
}

#[test]
fn retirement_failure_and_carried_section_recover_through_explicit_rebuild_after_search_outage()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    let before = world.builder()?.rebuild()?;
    let victim = rooted(&handbook, world.handbook_victim_id);
    let control = rooted(&handbook, world.handbook_control_id);
    fs::remove_file(world.handbook_victim_path())?;
    world.fail_next_render(None)?;
    let failure = rebuild_failure(&world)?;

    assert_eq!(failure.as_deref(), Some(RENDER_FAILURE));
    assert_eq!(world.renderer_failure_count(), 1);
    let id_map = world.id_map()?;
    assert!(
        id_map
            .retired_at(&handbook, world.handbook_victim_id)?
            .is_some()
    );
    assert!(
        id_map
            .binding_in_root(&handbook, world.handbook_victim_id)?
            .is_none()
    );
    assert!(before.page_at(&victim).is_some());
    assert!(before.page_at(&control).is_some());
    assert!(Arc::ptr_eq(&world.builder()?.current(), &before));
    world
        .availability()?
        .mark_unavailable(&handbook, UnavailableCause::Vanished);
    world.fail_next_search_publications(1)?;
    world.update_main_anchor()?;
    let carried = world.builder()?.rebuild()?;
    let carried_ids = section_ids(&carried, &handbook);

    assert_eq!(
        carried_ids,
        IndexSet::from([
            victim.clone(),
            control.clone(),
            rooted(&handbook, world.handbook_anchor_id),
        ])
    );
    assert_eq!(
        world.publication_retirements().last(),
        Some(&IndexSet::new())
    );
    let retired = IndexSet::from([victim.clone()]);
    assert_eq!(world.id_map()?.retired_unbound_ids()?, retired);
    assert_eq!(world.search_publication_failure_count(), 1);
    assert_eq!(world.search_publication_failures_remaining(), 0);
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    assert!(search_total(&world, "handbook-victim-term")? > 0);

    let observation = explicit_recovery(&world, &victim, &control)?;
    assert_eq!(
        observation,
        ExplicitRecoveryObservation {
            victim_raw: false,
            victim_terms: 0,
            control_raw: true,
            control_terms: 1,
            returned_pages: before.pages().len() - 1,
            holder_unchanged: true,
            checkpoints_unchanged: true,
        }
    );
    assert_eq!(world.id_map()?.retired_unbound_ids()?, retired);
    world.close()
}

#[test]
fn partial_retired_deletion_commits_one_page_rolls_back_the_late_page_and_retries_durably()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    let docs_body = "甲乙丙丁戊己";
    let handbook_body = "天地玄黃宇宙";
    fs::write(
        world.victim_path(),
        world.page_bytes(
            world.victim_id,
            "Victim",
            &format!("lost-delivery-victim-term {docs_body}"),
        ),
    )?;
    fs::write(
        world.handbook_victim_path(),
        world.page_bytes(
            world.handbook_victim_id,
            "Handbook victim",
            &format!("handbook-victim-term {handbook_body}"),
        ),
    )?;
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let docs_victim = rooted(&RootName::PRIMARY, world.victim_id);
    let handbook_victim = rooted(&handbook, world.handbook_victim_id);
    let initial = world.provider()?.indexed_state()?;
    let control_keys = IndexSet::from([
        rooted(&RootName::PRIMARY, world.main_anchor_id),
        rooted(&handbook, world.handbook_anchor_id),
        rooted(&handbook, world.handbook_control_id),
    ]);
    let mut initial_keys = IndexSet::from([docs_victim.clone(), handbook_victim.clone()]);
    initial_keys.extend(control_keys.iter().cloned());
    assert_eq!(
        initial.keys().cloned().collect::<IndexSet<_>>(),
        initial_keys
    );
    assert_recovery_search(&world, "lost-delivery-victim-term", 1)?;
    assert_recovery_search(&world, "handbook-victim-term", 1)?;
    assert_recovery_search(&world, "乙丙丁", 1)?;
    assert_recovery_search(&world, "地玄黃", 1)?;

    let control_dirty = DirtyPage {
        page_id: world.handbook_control_id,
        path: RootedPath {
            root: handbook.clone(),
            path: TreePath::require("control.md")?,
        },
        expected_hash: "sha256:partial-delete-control".to_owned(),
        stage: Stage::Writing,
    };
    world.dirty_pages()?.mark(
        control_dirty.page_id,
        &control_dirty.path,
        &control_dirty.expected_hash,
        control_dirty.stage,
    )?;
    fs::remove_file(world.victim_path())?;
    fs::remove_file(world.handbook_victim_path())?;
    world.retire(&RootName::PRIMARY, world.victim_id)?;
    world.retire(&handbook, world.handbook_victim_id)?;
    let retired = IndexSet::from([docs_victim.clone(), handbook_victim.clone()]);
    assert_eq!(world.id_map()?.retired_unbound_ids()?, retired);
    let control_bindings = |metadata: &SearchRetirementApplicationMetadata| -> Vec<IdBinding> {
        metadata
            .bindings
            .iter()
            .filter(|binding| control_keys.contains(&rooted(&binding.path.root, binding.id)))
            .cloned()
            .collect()
    };
    let control_checkpoints = |metadata: &SearchRetirementApplicationMetadata| {
        metadata
            .checkpoints
            .iter()
            .filter(|(key, _)| control_keys.contains(*key))
            .map(|(key, url)| (key.clone(), url.clone()))
            .collect::<IndexMap<_, _>>()
    };
    let control_dirty_rows = |metadata: &SearchRetirementApplicationMetadata| {
        metadata
            .dirty_pages
            .iter()
            .filter(|dirty| dirty.page_id == control_dirty.page_id)
            .cloned()
            .collect::<Vec<_>>()
    };
    let metadata_after_proof = world.application_metadata()?;
    assert_eq!(metadata_after_proof.retired, retired);
    assert_eq!(
        metadata_after_proof
            .retired_bindings
            .iter()
            .map(|binding| rooted(&binding.path.root, binding.id))
            .collect::<IndexSet<_>>(),
        retired
    );
    assert_eq!(
        control_bindings(&metadata_after_proof)
            .iter()
            .map(|binding| rooted(&binding.path.root, binding.id))
            .collect::<IndexSet<_>>(),
        control_keys
    );
    assert_eq!(
        control_checkpoints(&metadata_after_proof)
            .into_keys()
            .collect::<IndexSet<_>>(),
        control_keys
    );
    assert_eq!(
        control_dirty_rows(&metadata_after_proof),
        std::slice::from_ref(&control_dirty)
    );

    // The search writer is not reentrant, so staging, the rebuild and the audit read are separate writer
    // calls. Temp triggers live on the writer connection, so they still fire for the rebuild's deletes.
    let staged = (|| -> Fallible<_> {
        let expected_generation =
            world.with_search_writer(|writer| create_partial_delete_triggers(writer, &retired))?;
        world.builder()?.rebuild()?;
        let audit = world.with_search_writer(read_partial_delete_audit)?;
        Ok((expected_generation, audit))
    })();
    world.with_search_writer(drop_partial_delete_triggers)?;
    let (expected_generation, audit) = staged?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].generation, expected_generation);
    let delete_failures = world.delegated_delete_exceptions();
    assert_eq!(delete_failures.len(), 1);
    // Driver message formats differ, so compare SQLite's extended code and the RAISE text itself.
    assert_eq!(
        delete_failures[0].extended_code,
        Some(rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER)
    );
    assert_eq!(
        delete_failures[0].message,
        "late search_page delete failure"
    );

    let first_retired = audit[0].rooted.clone();
    let after_failure = world.provider()?.indexed_state()?;
    let mut expected_after_failure = initial_keys.clone();
    expected_after_failure.shift_remove(&first_retired);
    assert_eq!(
        after_failure.keys().cloned().collect::<IndexSet<_>>(),
        expected_after_failure
    );
    assert_eq!(after_failure.len(), 4);
    let mut survivor = retired.clone();
    survivor.shift_remove(&first_retired);
    for key in survivor.iter().chain(&control_keys) {
        assert_eq!(after_failure.get(key), Some(&initial[key]));
    }
    let survives = |key: &RootedPageId| i64::from(survivor.contains(key));
    assert_recovery_search(&world, "lost-delivery-victim-term", survives(&docs_victim))?;
    assert_recovery_search(&world, "handbook-victim-term", survives(&handbook_victim))?;
    assert_recovery_search(&world, "乙丙丁", survives(&docs_victim))?;
    assert_recovery_search(&world, "地玄黃", survives(&handbook_victim))?;
    assert_recovery_search(&world, "main-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-control-term", 1)?;
    let metadata_after_failure = world.application_metadata()?;
    assert_eq!(
        metadata_after_failure.retired_bindings,
        metadata_after_proof.retired_bindings
    );
    assert_eq!(
        control_bindings(&metadata_after_failure),
        control_bindings(&metadata_after_proof)
    );
    assert_eq!(
        control_checkpoints(&metadata_after_failure),
        control_checkpoints(&metadata_after_proof)
    );
    assert_eq!(
        control_dirty_rows(&metadata_after_failure),
        std::slice::from_ref(&control_dirty)
    );

    world.builder()?.rebuild()?;

    assert_eq!(
        world.publication_retirements().last(),
        Some(&IndexSet::new())
    );
    let after_retry = world.provider()?.indexed_state()?;
    let mut expected_after_retry = initial_keys.clone();
    expected_after_retry.retain(|key| !retired.contains(key));
    assert_eq!(
        after_retry.keys().cloned().collect::<IndexSet<_>>(),
        expected_after_retry
    );
    assert_eq!(after_retry.len(), 3);
    for key in &control_keys {
        assert_eq!(after_retry.get(key), Some(&initial[key]));
    }
    assert_recovery_search(&world, "lost-delivery-victim-term", 0)?;
    assert_recovery_search(&world, "handbook-victim-term", 0)?;
    assert_recovery_search(&world, "乙丙丁", 0)?;
    assert_recovery_search(&world, "地玄黃", 0)?;
    assert_recovery_search(&world, "main-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-control-term", 1)?;
    let metadata_after_retry = world.application_metadata()?;
    assert_eq!(metadata_after_retry.retired, metadata_after_failure.retired);
    assert_eq!(
        metadata_after_retry.retired_bindings,
        metadata_after_failure.retired_bindings
    );
    assert_eq!(
        control_bindings(&metadata_after_retry),
        control_bindings(&metadata_after_failure)
    );
    assert_eq!(
        control_checkpoints(&metadata_after_retry),
        control_checkpoints(&metadata_after_failure)
    );
    assert_eq!(control_dirty_rows(&metadata_after_retry), [control_dirty]);
    world.close()
}

#[test]
fn restored_old_search_rows_survive_failed_delivery_then_explicit_search_only_cleanup() -> TestResult
{
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    let old_state = world.provider()?.indexed_state()?[&victim].clone();
    let expected_clean_keys = IndexSet::from([
        rooted(&RootName::PRIMARY, world.main_anchor_id),
        rooted(&handbook, world.handbook_anchor_id),
        rooted(&handbook, world.handbook_victim_id),
        rooted(&handbook, world.handbook_control_id),
    ]);
    let mut expected_initial_keys = IndexSet::from([victim.clone()]);
    expected_initial_keys.extend(expected_clean_keys.iter().cloned());
    assert_eq!(indexed_keys(&world)?, expected_initial_keys);
    let old_bytes = fs::read(world.victim_path())?;
    let backup = world.data_dir().join("search-old.db");
    let victim_path = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("victim.md")?,
    };

    world.with_stores_closed(|world| {
        clear_empty_search_sidecars(world.search_database_path())?;
        fs::copy(world.search_database_path(), &backup)?;
        Ok(())
    })?;
    fs::remove_file(world.victim_path())?;
    world.retire(&RootName::PRIMARY, world.victim_id)?;
    world.builder()?.rebuild()?;
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    let metadata_before_restore = world.application_metadata()?;
    assert_eq!(indexed_keys(&world)?, expected_clean_keys);

    world.with_stores_closed(|world| {
        clear_empty_search_sidecars(world.search_database_path())?;
        fs::copy(&backup, world.search_database_path())?;
        Ok(())
    })?;

    // No scan has happened after the physical restore: durable app authority is retired while the old
    // search row, its path, hash, and bytes' content are visibly back in the derived store.
    let id_map = world.id_map()?;
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_some()
    );
    assert!(
        id_map
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert_eq!(world.application_metadata()?, metadata_before_restore);
    assert_eq!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .map(|retired| retired.path),
        Some(victim_path.clone())
    );
    assert_eq!(indexed_keys(&world)?, expected_initial_keys);
    assert_eq!(
        world.provider()?.indexed_state()?.get(&victim),
        Some(&old_state)
    );
    assert_eq!(world.content_hash(&old_bytes), old_state.content_hash);
    assert_recovery_search(&world, "lost-delivery-victim-term", 1)?;

    world.fail_next_search_publications(1)?;
    let failure = rebuild_failure(&world)?;
    assert_eq!(failure, None);
    let holder_after_failed_delivery = world.builder()?.current();
    assert!(holder_after_failed_delivery.page_at(&victim).is_none());
    assert_eq!(world.search_publication_failure_count(), 1);
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(indexed_keys(&world)?, expected_initial_keys);
    let metadata_after_failed_delivery = world.application_metadata()?;
    assert_recovery_search(&world, "lost-delivery-victim-term", 1)?;

    assert_eq!(
        holder_after_failed_delivery
            .pages()
            .iter()
            .map(|page| page.rooted())
            .collect::<IndexSet<_>>(),
        expected_clean_keys
    );
    let metadata_before_explicit = world.application_metadata()?;
    assert_eq!(world.builder()?.rebuild_search_index()?, 4);
    assert!(Arc::ptr_eq(
        &world.builder()?.current(),
        &holder_after_failed_delivery
    ));
    assert!(!world.provider()?.indexed_state()?.contains_key(&victim));
    assert_eq!(indexed_keys(&world)?, expected_clean_keys);
    assert_eq!(
        world
            .id_map()?
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .map(|retired| retired.path),
        Some(victim_path)
    );
    assert_recovery_search(&world, "lost-delivery-victim-term", 0)?;
    assert_recovery_search(&world, "main-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-victim-term", 1)?;
    assert_recovery_search(&world, "handbook-control-term", 1)?;
    let metadata_after_explicit = world.application_metadata()?;
    assert_eq!(metadata_after_explicit, metadata_after_failed_delivery);
    assert_eq!(metadata_after_explicit, metadata_before_explicit);
    drop(holder_after_failed_delivery);
    world.close()
}

#[test]
fn a_detached_explicit_root_removes_its_retired_victim_while_carrying_its_unretired_rows()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    let handbook = world.handbook().clone();
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let retired = rooted(&handbook, world.handbook_victim_id);
    let docs_victim = rooted(&RootName::PRIMARY, world.victim_id);
    fs::remove_file(world.handbook_victim_path())?;
    world.retire(&handbook, world.handbook_victim_id)?;
    world.fail_next_delete()?;
    world.builder()?.rebuild()?;
    assert!(world.provider()?.indexed_state()?.contains_key(&retired));
    let id_map = world.id_map()?;
    assert!(
        id_map
            .binding_in_root(&handbook, world.handbook_control_id)?
            .is_some()
    );
    assert!(
        id_map
            .retired_at(&handbook, world.handbook_control_id)?
            .is_none()
    );

    let docs = IndexSet::from([RootName::PRIMARY]);
    world.reopen(Some(&docs))?;
    world.reset_scan_observability();
    let docs_only = world.builder()?.rebuild()?;
    assert_eq!(
        docs_only
            .pages()
            .iter()
            .map(|page| page.root.clone())
            .collect::<IndexSet<_>>(),
        docs
    );
    assert_eq!(
        docs_only
            .sections()
            .iter()
            .map(|section| section.root.clone())
            .collect::<IndexSet<_>>(),
        docs
    );
    assert_eq!(world.scanned_roots_snapshot(), [RootName::PRIMARY]);
    assert_eq!(world.source_roots()?, &docs);
    let expected_keys = IndexSet::from([
        docs_victim,
        rooted(&RootName::PRIMARY, world.main_anchor_id),
        rooted(&handbook, world.handbook_anchor_id),
        rooted(&handbook, world.handbook_control_id),
    ]);
    assert_eq!(
        world
            .command_config(Some(&docs))?
            .roots
            .list()
            .iter()
            .map(|root| root.name.clone())
            .collect::<Vec<_>>(),
        [RootName::PRIMARY]
    );
    assert_eq!(indexed_keys(&world)?, expected_keys);
    assert!(
        world
            .id_map()?
            .binding_in_root(&handbook, world.handbook_victim_id)?
            .is_none()
    );
    assert_eq!(
        world.id_map()?.retired_unbound_ids()?,
        IndexSet::from([retired])
    );
    assert_recovery_search(&world, "lost-delivery-victim-term", 1)?;
    assert_recovery_search(&world, "handbook-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-control-term", 1)?;
    assert_recovery_search(&world, "handbook-victim-term", 0)?;
    let metadata_before_explicit = world.application_metadata()?;
    assert_eq!(world.builder()?.rebuild_search_index()?, 2);
    assert_eq!(indexed_keys(&world)?, expected_keys);
    assert_recovery_search(&world, "lost-delivery-victim-term", 1)?;
    assert_recovery_search(&world, "handbook-anchor-term", 1)?;
    assert_recovery_search(&world, "handbook-control-term", 1)?;
    assert_recovery_search(&world, "handbook-victim-term", 0)?;
    assert_eq!(world.application_metadata()?, metadata_before_explicit);
    world.close()
}

#[test]
fn a_stale_authorized_edit_remains_dirty_until_same_path_reclaim_then_reconciles() -> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    let before = world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    let old_hash = page_hash(&before, &victim)?;
    let old_bytes = fs::read(world.victim_path())?;
    let new_bytes = world.page_bytes(
        world.victim_id,
        "Rewritten victim",
        "targeted-recovery-term",
    );
    assert_eq!(
        world.retire(&RootName::PRIMARY, world.victim_id)?,
        IndexSet::from([victim.clone()])
    );
    world.reset_race_observability()?;

    let outcome = world.pipeline(None)?.write(
        &support::grant_for_tests(),
        &victim_edit(&world, old_hash.clone(), new_bytes.clone())?,
    )?;

    assert!(
        matches!(outcome, WriteOutcome::WrittenButUnindexed { .. }),
        "{outcome:?}"
    );
    assert_eq!(world.provider()?.index_calls(), 0);
    assert_eq!(world.whole_retirement_read_count(), 0);
    assert_eq!(world.point_retirement_read_count(), 1);
    assert_eq!(fs::read(world.victim_path())?, new_bytes);
    let new_hash = world.content_hash(&new_bytes);
    assert_eq!(page_hash(&world.builder()?.current(), &victim)?, new_hash);
    assert_eq!(engine_hash(&world, &victim)?, Some(old_hash));
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 1);
    assert_eq!(search_total(&world, "targeted-recovery-term")?, 0);
    let dirty = world
        .dirty_pages()?
        .get(&victim)?
        .ok_or("the stale edit left no dirty row")?;
    assert_eq!(dirty.path, victim_md()?);
    assert_eq!(dirty.expected_hash, new_hash);
    assert_eq!(dirty.stage, Stage::Writing);

    assert_eq!(
        world
            .id_map()?
            .bind(&victim_md()?, world.victim_id, true, &Supersession::none())?,
        BindOutcome::Bound
    );
    world.pipeline(None)?.reconcile_dirty_pages()?;

    assert_eq!(engine_hash(&world, &victim)?, Some(new_hash));
    assert_eq!(search_total(&world, "targeted-recovery-term")?, 1);
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 0);
    assert!(world.dirty_pages()?.get(&victim)?.is_none());
    assert!(
        world
            .id_map()?
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert_ne!(old_bytes, fs::read(world.victim_path())?);
    world.close()
}

#[test]
fn a_live_targeted_write_surfaces_a_point_authority_failure_and_recovers_without_a_whole_read()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    let before = world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    let old_hash = page_hash(&before, &victim)?;
    let new_bytes = world.page_bytes(
        world.victim_id,
        "Point failure victim",
        "point-recovery-term",
    );
    world.reset_race_observability()?;
    world.fail_next_point_query();

    let outcome = world.pipeline(None)?.write(
        &support::grant_for_tests(),
        &victim_edit(&world, old_hash.clone(), new_bytes.clone())?,
    )?;

    assert!(
        matches!(outcome, WriteOutcome::WrittenButUnindexed { .. }),
        "{outcome:?}"
    );
    assert_eq!(world.whole_retirement_read_count(), 0);
    assert_eq!(world.point_retirement_read_count(), 1);
    assert_eq!(world.provider()?.index_calls(), 0);
    assert_eq!(fs::read(world.victim_path())?, new_bytes);
    let new_hash = world.content_hash(&new_bytes);
    assert_eq!(page_hash(&world.builder()?.current(), &victim)?, new_hash);
    assert_eq!(engine_hash(&world, &victim)?, Some(old_hash));
    let dirty = world
        .dirty_pages()?
        .get(&victim)?
        .ok_or("the failed point read left no dirty row")?;
    assert_eq!(dirty.path, victim_md()?);
    assert_eq!(dirty.expected_hash, new_hash);
    assert_eq!(dirty.stage, Stage::Writing);

    world.pipeline(None)?.reconcile_dirty_pages()?;

    assert_eq!(engine_hash(&world, &victim)?, Some(new_hash));
    assert_eq!(search_total(&world, "point-recovery-term")?, 1);
    assert!(world.dirty_pages()?.get(&victim)?.is_none());
    world.close()
}

#[test]
fn a_proof_from_the_post_cas_hook_clears_the_dirty_row_and_targeted_refusal_does_not_recreate_it()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    let before = world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    let old_hash = page_hash(&before, &victim)?;
    let new_bytes = world.page_bytes(world.victim_id, "Proof after CAS", "proof-hook-term");
    world.reset_race_observability()?;
    let hook = ParkedHistory::new("timed out waiting for the post-CAS proof");
    let pipeline = world.pipeline(Some(hook.clone()))?;
    let edit = victim_edit(&world, old_hash, new_bytes.clone())?;

    // The hook must outlive the world's borrow, so it parks while this thread does the in-hook work: the
    // writer is stopped inside its history hook, after the compare-and-swap and before the targeted reindex.
    let writer = spawn_bounded(move || pipeline.write(&support::grant_for_tests(), &edit));
    let in_hook = hook.entered.wait(TIMEOUT).then(|| -> Fallible<_> {
        let dirty = world.dirty_pages()?.get(&victim)?;
        let bytes_seen = fs::read(world.victim_path())? == new_bytes;
        let applied = world.retire(&RootName::PRIMARY, world.victim_id)?;
        Ok((dirty, bytes_seen, applied))
    });
    hook.release.open();
    // A worker that did not finish may still hold the search writer, which the world's close would wait on.
    let outcome = match writer.join("writer") {
        Ok(written) => written?,
        Err(stuck) => return fail_leaking(world, stuck),
    };
    let (dirty_in_hook, bytes_seen_in_hook, applied) =
        in_hook.ok_or("the history hook never ran")??;

    assert!(
        matches!(outcome, WriteOutcome::WrittenButUnindexed { .. }),
        "{outcome:?}"
    );
    assert!(bytes_seen_in_hook);
    let dirty_in_hook = dirty_in_hook.ok_or("no dirty row inside the history hook")?;
    assert_eq!(dirty_in_hook.path, victim_md()?);
    let new_hash = world.content_hash(&new_bytes);
    assert_eq!(dirty_in_hook.expected_hash, new_hash);
    assert_eq!(dirty_in_hook.stage, Stage::Writing);
    assert_eq!(applied, IndexSet::from([victim.clone()]));
    assert!(world.dirty_pages()?.get(&victim)?.is_none());
    let id_map = world.id_map()?;
    assert!(
        id_map
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_some()
    );
    assert_eq!(world.provider()?.index_calls(), 0);
    assert_eq!(world.whole_retirement_read_count(), 0);
    assert_eq!(world.point_retirement_read_count(), 1);
    assert_eq!(fs::read(world.victim_path())?, new_bytes);
    assert_eq!(page_hash(&world.builder()?.current(), &victim)?, new_hash);

    assert!(world.builder()?.reindex(&victim_md()?).is_err());
    assert!(world.dirty_pages()?.get(&victim)?.is_none());
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 1);
    assert_eq!(search_total(&world, "proof-hook-term")?, 0);
    world.close()
}

#[test]
fn same_path_create_waits_behind_a_gated_old_explicit_swap_and_then_indexes_successfully()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    fs::remove_file(world.victim_path())?;
    world.fail_next_delete()?;
    world.builder()?.rebuild()?;

    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    let id_map = world.id_map()?;
    assert!(
        id_map
            .binding_in_root(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_some()
    );
    assert!(world.builder()?.current().page_at(&victim).is_none());
    assert!(world.provider()?.indexed_state()?.contains_key(&victim));

    let gate = world.arm_next_rebuild_gate()?;
    let new_bytes = world.page_bytes(world.victim_id, "Reclaimed victim", "monitor-new-term");
    let hook = ParkedHistory::new("timed out waiting to release create hook");
    let pipeline = world.pipeline(Some(hook.clone()))?;
    let create = victim_create(&world, new_bytes.clone())?;
    let builder = Arc::clone(world.builder()?);

    let old_rebuild = spawn_bounded(move || builder.rebuild_search_index());
    let entered = gate.wait_until_entered(TIMEOUT);
    let creator =
        spawn_bounded(move || pipeline.create(&support::create_grant_for_tests(), &create));
    // The create ignores its bind outcome, so the hook alone is not proof: read the committed binding while
    // the old explicit swap still holds the builder monitor inside the provider.
    let during_bind = hook.entered.wait(TIMEOUT).then(|| bound_victim(&world));
    let parked = creator_parked_at_builder(&world, &hook, &creator);
    gate.release();
    let completed = gate.wait_until_completed(TIMEOUT);
    let old_rebuild = old_rebuild.join("old explicit swap");
    assert!(entered, "the old explicit swap never reached the provider");
    let (bound_path, retired_during_bind) = during_bind.ok_or("the create never bound")??;
    assert_eq!(bound_path.as_deref(), Some("victim.md"));
    assert!(!retired_during_bind);
    assert!(parked, "the creator did not wait for the builder monitor");
    // A worker that did not finish may still hold the search writer, which the world's close would wait on.
    // The gate completes only after the provider write returns, so a stuck swap is reported before `completed`.
    let old_rebuild = match old_rebuild {
        Ok(rebuilt) => rebuilt,
        Err(stuck) => return fail_leaking(world, stuck),
    };
    assert!(completed);
    old_rebuild?;
    let outcome = match creator.join("creator") {
        Ok(created) => created?,
        Err(stuck) => return fail_leaking(world, stuck),
    };
    let new_hash = world.content_hash(&new_bytes);
    assert!(
        matches!(&outcome, WriteOutcome::Written { new_hash: written, .. } if *written == new_hash),
        "{outcome:?}"
    );

    assert_eq!(fs::read(world.victim_path())?, new_bytes);
    assert_eq!(page_hash(&world.builder()?.current(), &victim)?, new_hash);
    assert_eq!(engine_hash(&world, &victim)?, Some(new_hash));
    assert_eq!(search_total(&world, "monitor-new-term")?, 1);
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 0);
    assert!(
        world
            .dirty_pages()?
            .all()?
            .iter()
            .all(|dirty| dirty.page_id != world.victim_id)
    );
    assert!(
        world
            .id_map()?
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    let events = world.provider_events_snapshot();
    assert_eq!(events.first(), Some(&"old-swap-complete"));
    assert!(events[1..].contains(&"creator-index"), "{events:?}");
    world.close()
}

#[test]
fn a_creator_reclaim_before_whole_set_capture_leaves_the_retained_old_row_until_creator_publication()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    world.establish_retired_victim_with_stale_search()?;
    let old_state = world.provider()?.indexed_state()?[&victim].clone();
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 1);
    world.reset_race_observability()?;
    world.set_record_monitor_events(true)?;

    let query_gate = world.arm_retirement_query_gate();
    let new_bytes = world.page_bytes(world.victim_id, "Before capture", "before-capture-term");
    let hook = ParkedHistory::new("timed out waiting for before-capture release");
    let pipeline = world.pipeline(Some(hook.clone()))?;
    let create = victim_create(&world, new_bytes.clone())?;
    let builder = Arc::clone(world.builder()?);

    let creator =
        spawn_bounded(move || pipeline.create(&support::create_grant_for_tests(), &create));
    let during_bind = hook.entered.wait(TIMEOUT).then(|| bound_victim(&world));
    let old_rebuild = spawn_bounded(move || builder.rebuild_search_index());
    let entered = query_gate.wait_until_entered(TIMEOUT);
    let captured = query_gate.captured().cloned();
    let row_during_capture =
        (|| -> Fallible<_> { Ok(world.provider()?.indexed_state()?.contains_key(&victim)) })();
    query_gate.release();
    let completed = query_gate.wait_until_completed(TIMEOUT);
    let old_rebuild = old_rebuild.join("old explicit swap");
    let (bound_path, retired_during_bind) = during_bind.ok_or("the create never bound")??;
    assert!(bound_path.is_some());
    assert!(!retired_during_bind);
    assert!(
        entered,
        "the old explicit swap never reached its whole read"
    );
    assert_eq!(captured, Some(IndexSet::new()));
    assert!(row_during_capture?);
    assert!(completed);
    // A worker that did not finish may still hold the search writer, which the world's close would wait on.
    // The `indexed_state` read below takes that writer too, so the reads run only once the swap has joined. The
    // creator is not joined on this path either: its history hook is still parked.
    let old_rebuild = match old_rebuild {
        Ok(rebuilt) => rebuilt,
        Err(stuck) => return fail_leaking(world, stuck),
    };
    old_rebuild?;
    let retained_old = world.provider()?.indexed_state()?.get(&victim).cloned();
    assert_eq!(retained_old, Some(old_state));
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 1);
    assert_eq!(search_total(&world, "before-capture-term")?, 0);

    hook.release.open();
    let outcome = match creator.join("creator") {
        Ok(created) => created?,
        Err(stuck) => return fail_leaking(world, stuck),
    };
    let new_hash = world.content_hash(&new_bytes);
    assert_eq!(
        outcome,
        WriteOutcome::Written {
            new_hash: new_hash.clone(),
            commit: None
        }
    );
    assert_eq!(
        world.provider_events_snapshot().first(),
        Some(&"old-swap-complete")
    );
    assert_eq!(engine_hash(&world, &victim)?, Some(new_hash));
    assert_eq!(search_total(&world, "before-capture-term")?, 1);
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 0);
    world.close()
}

#[test]
fn a_post_capture_creator_fails_both_index_attempts_and_dirty_reconciliation_restores_the_reclaimed_page()
-> TestResult {
    let mut world = SearchRetirementWorld::new()?;
    world.observe_roots()?;
    world.builder()?.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, world.victim_id);
    world.establish_retired_victim_with_stale_search()?;
    world.reset_race_observability()?;
    world.set_record_monitor_events(true)?;

    let query_gate = world.arm_retirement_query_gate();
    let new_bytes = world.page_bytes(world.victim_id, "After capture", "after-capture-term");
    let hook = ParkedHistory::new("timed out waiting for post-capture release");
    let pipeline = world.pipeline(Some(hook.clone()))?;
    let create = victim_create(&world, new_bytes.clone())?;
    let builder = Arc::clone(world.builder()?);
    let provider = world.provider()?;

    let old_rebuild = spawn_bounded(move || builder.rebuild_search_index());
    let entered = query_gate.wait_until_entered(TIMEOUT);
    let captured = query_gate.captured().cloned();
    let creator =
        spawn_bounded(move || pipeline.create(&support::create_grant_for_tests(), &create));
    let during_bind = hook.entered.wait(TIMEOUT).then(|| bound_victim(&world));
    let parked = creator_parked_at_builder(&world, &hook, &creator);
    let armed = provider.fail_next_indexes(2);
    query_gate.release();
    let completed = query_gate.wait_until_completed(TIMEOUT);
    let old_rebuild = old_rebuild.join("old explicit swap");
    assert!(
        entered,
        "the old explicit swap never reached its whole read"
    );
    assert_eq!(captured, Some(IndexSet::from([victim.clone()])));
    let (bound_path, retired_during_bind) = during_bind.ok_or("the create never bound")??;
    assert!(bound_path.is_some());
    assert!(!retired_during_bind);
    assert!(parked, "the creator did not wait for the builder monitor");
    armed?;
    assert!(completed);
    // A worker that did not finish may still hold the search writer, which the world's close would wait on.
    let old_rebuild = match old_rebuild {
        Ok(rebuilt) => rebuilt,
        Err(stuck) => return fail_leaking(world, stuck),
    };
    old_rebuild?;
    let outcome = match creator.join("creator") {
        Ok(created) => created?,
        Err(stuck) => return fail_leaking(world, stuck),
    };
    assert!(
        matches!(outcome, WriteOutcome::WrittenButUnindexed { .. }),
        "{outcome:?}"
    );
    assert_eq!(provider.index_calls(), 2);
    let dirty = world
        .dirty_pages()?
        .get(&victim)?
        .ok_or("the failed create left no dirty row")?;
    assert_eq!(dirty.path, victim_md()?);
    assert_eq!(dirty.stage, Stage::Writing);
    let new_hash = world.content_hash(&new_bytes);
    assert_eq!(dirty.expected_hash, new_hash);
    assert_eq!(fs::read(world.victim_path())?, new_bytes);
    assert_eq!(page_hash(&world.builder()?.current(), &victim)?, new_hash);
    assert!(!provider.indexed_state()?.contains_key(&victim));
    assert_eq!(
        world.provider_events_snapshot().get(..5),
        Some(
            &[
                "old-swap-complete",
                "index-attempt",
                "index-failure",
                "index-attempt",
                "index-failure",
            ][..]
        )
    );

    world.pipeline(None)?.reconcile_dirty_pages()?;

    assert_eq!(engine_hash(&world, &victim)?, Some(new_hash));
    assert_eq!(search_total(&world, "after-capture-term")?, 1);
    assert_eq!(search_total(&world, "lost-delivery-victim-term")?, 0);
    assert!(world.dirty_pages()?.get(&victim)?.is_none());
    assert!(
        world
            .id_map()?
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    world.close()
}

#[test]
fn _4096_retired_identities_do_not_cause_no_op_mutations_and_explicit_rebuild_carries_only_live_control_rows()
-> TestResult {
    let content = tempfile::Builder::new()
        .prefix("pb-search-retirement-backlog-content")
        .tempdir()?;
    let search_dir = tempfile::Builder::new()
        .prefix("pb-search-retirement-backlog-search")
        .tempdir()?;
    let final_id = PageId::require("01900000-0000-7000-8000-000000004097")?;
    write_page(
        content.path(),
        "backlog.md",
        &format!("---\nid: {final_id}\ntitle: Backlog\n---\n\n# Backlog\n\nbacklog-live-term.\n"),
    )?;
    let search_db = Arc::new(SearchDb::new(&search_dir.path().join("search.db"))?);
    let counting = Arc::new(CountingProvider::new(Fts5SearchProvider::new(
        search_db.clone(),
    )));
    // The indexer is built before the harness that owns the identity repository, so both reads go through a
    // slot the harness fills while it wires that repository.
    let id_map_slot: Arc<OnceLock<Arc<dyn IdMapRepository>>> = Arc::default();
    let whole_reads = Arc::new(AtomicUsize::new(0));
    let (whole_slot, point_slot, reads) = (
        id_map_slot.clone(),
        id_map_slot.clone(),
        whole_reads.clone(),
    );
    let indexer = Arc::new(SearchIndexer::new(
        counting.clone(),
        SectionSplitter,
        move || {
            reads.fetch_add(1, Ordering::Relaxed);
            connected(&whole_slot)?.retired_unbound_ids()
        },
        move |rooted| connected(&point_slot)?.is_retired_unbound(rooted),
        allow_all_policies([RootName::PRIMARY]),
    ));
    let capture = id_map_slot.clone();
    let harness = IndexHarness::with_options(
        content.path(),
        IndexHarnessOptions {
            content_store: Some(Arc::new(LocalContentStore::new(content.path().to_owned())?)),
            listeners: vec![Arc::new(SyncListener(indexer.clone()))],
            search_indexer: Some(indexer.clone()),
            decorate_id_map: Some(Box::new(move |id_map| {
                let _ = capture.set(id_map.clone());
                id_map
            })),
            ..IndexHarnessOptions::default()
        },
    )?;

    let path = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("backlog.md")?,
    };
    let ids = (1..=4097)
        .map(|counter| PageId::require(&format!("01900000-0000-7000-8000-{counter:012}")))
        .collect::<Result<Vec<_>, _>>()?;
    let (live_id, retired_ids) = ids.split_last().ok_or("no identities were minted")?;
    let expected_retired: IndexSet<_> = retired_ids
        .iter()
        .map(|id| rooted(&RootName::PRIMARY, *id))
        .collect();
    for id in &ids {
        harness
            .id_map
            .bind(&path, *id, true, &Supersession::none())?;
    }

    assert_eq!(harness.id_map.retired_unbound_ids()?, expected_retired);
    assert!(
        harness
            .id_map
            .binding_in_root(&RootName::PRIMARY, *live_id)?
            .is_some()
    );

    harness.builder.rebuild()?;
    let live = rooted(&RootName::PRIMARY, *live_id);
    assert_eq!(harness.id_map.retired_unbound_ids()?, expected_retired);
    assert_eq!(
        harness.builder.current().page_at(&live).map(|page| page.id),
        Some(final_id)
    );
    counting.reset();
    whole_reads.store(0, Ordering::Relaxed);
    indexer.sync(&harness.builder.current())?;
    assert_eq!(whole_reads.load(Ordering::Relaxed), 1);
    assert_eq!(counting.counts(), (0, 0, 0));

    let control_id = PageId::require("01900000-0000-7000-8000-000000004098")?;
    let control = rooted(&RootName::PRIMARY, control_id);
    let control_path = TreePath::require("control.md")?;
    let control_hash = format!("sha256:{}", "c".repeat(64));
    counting.index(&[
        backlog_document(
            ids[0],
            "retired.md",
            &format!("sha256:{}", "r".repeat(64)),
            "backlog-retired-term",
        )?,
        backlog_document(
            control_id,
            &control_path.value(),
            &control_hash,
            "backlog-control-term",
        )?,
    ])?;
    counting.reset();
    whole_reads.store(0, Ordering::Relaxed);
    let accepted = indexer.rebuild(&harness.builder.current())?;

    assert_eq!(accepted, 1);
    assert_eq!(whole_reads.load(Ordering::Relaxed), 1);
    assert_eq!(counting.counts(), (0, 0, 1));
    let state = counting.indexed_state()?;
    assert_eq!(
        state.keys().cloned().collect::<IndexSet<_>>(),
        IndexSet::from([live.clone(), control.clone()])
    );
    assert_eq!(
        state.get(&live).map(|row| row.content_hash.clone()),
        Some(page_hash(&harness.builder.current(), &live)?)
    );
    assert_eq!(
        state.get(&control).map(|row| row.content_hash.clone()),
        Some(control_hash)
    );
    assert_eq!(
        state.get(&control).map(|row| row.path.clone()),
        Some(control_path)
    );
    assert_eq!(counting.search(&query("backlog-live-term"))?.total, 1);
    assert_eq!(counting.search(&query("backlog-retired-term"))?.total, 0);
    assert_eq!(counting.search(&query("backlog-control-term"))?.total, 1);
    let harness_closed = harness.close();
    let search_closed = search_db.close();
    harness_closed?;
    search_closed?;
    Ok(())
}

#[test]
fn sequential_retirement_exclusion_refusal_reclaim_and_targeted_upsert_use_real_callbacks_in_image()
-> TestResult {
    let graph = NativeRetirementGraph::new()?;
    graph.observe_root()?;
    let builder = &graph.local.builder;
    let id_map = &graph.local.id_map;
    let before = builder.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, graph.victim_id);
    let old_hash = page_hash(&before, &victim)?;
    let old_bytes = fs::read(&graph.victim_path)?;
    assert_eq!(graph.retire_victim()?, IndexSet::from([victim.clone()]));
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, graph.victim_id)?
            .is_some()
    );

    graph.seed_surviving_metadata()?;
    let metadata_after_proof = graph.metadata()?;
    let holder_before_explicit = builder.current();
    assert_eq!(builder.rebuild_search_index()?, 1);
    assert!(Arc::ptr_eq(&holder_before_explicit, &builder.current()));
    assert_eq!(graph.metadata()?, metadata_after_proof);
    let state = graph.provider.indexed_state()?;
    assert!(!state.contains_key(&victim));
    let anchor_state = state
        .get(&graph.anchor())
        .ok_or("the anchor has no engine row")?;
    assert_eq!(anchor_state.content_hash, graph.anchor_hash()?);
    assert_eq!(anchor_state.path, TreePath::require("anchor.md")?);
    assert_eq!(graph.provider.search(&query("nativevictimold"))?.total, 0);
    assert_eq!(graph.provider.search(&query("nativeanchor"))?.total, 1);
    assert_eq!(fs::read(&graph.victim_path)?, old_bytes);

    // The JVM refusal is an IllegalStateException; here it is the indexer's typed retired-or-unbound refusal.
    let refusal = builder
        .reindex(&victim_md()?)
        .err()
        .ok_or("a retired page was reindexed")?;
    assert!(
        matches!(
            &refusal,
            ServiceError::Internal(cause)
                if matches!(cause.downcast_ref(), Some(SearchIndexError::RetiredOrUnbound { .. }))
        ),
        "{refusal:?}"
    );
    assert!(refusal.to_string().contains("retired/unbound"), "{refusal}");
    assert!(!graph.provider.indexed_state()?.contains_key(&victim));

    assert_eq!(
        id_map.bind(&victim_md()?, graph.victim_id, true, &Supersession::none())?,
        BindOutcome::Bound
    );
    let reclaimed = builder.reindex(&victim_md()?)?;
    assert_eq!(
        reclaimed.page_at(&victim).map(|page| page.id),
        Some(graph.victim_id)
    );
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, graph.victim_id)?
            .is_none()
    );
    let reclaimed_state = graph
        .provider
        .indexed_state()?
        .get(&victim)
        .cloned()
        .ok_or("the reclaimed page has no engine row")?;
    assert_eq!(reclaimed_state.content_hash, old_hash);
    assert_eq!(reclaimed_state.path, TreePath::require("victim.md")?);
    assert_eq!(graph.provider.search(&query("nativevictimold"))?.total, 1);
    graph.close()
}

#[test]
fn after_capture_reclaim_waits_for_old_swap_then_publishes_through_real_create_in_image()
-> TestResult {
    let graph = NativeRetirementGraph::new()?;
    graph.observe_root()?;
    let builder = &graph.local.builder;
    builder.rebuild()?;
    let victim = rooted(&RootName::PRIMARY, graph.victim_id);
    fs::remove_file(&graph.victim_path)?;
    graph.retire_victim()?;
    graph.provider.faults().fail_next_delete = true;
    builder.rebuild()?;
    assert!(builder.current().page_at(&victim).is_none());
    assert!(graph.provider.indexed_state()?.contains_key(&victim));

    {
        let mut faults = graph.provider.faults();
        faults.events.clear();
        faults.record_events = true;
        faults.mark_next_rebuild_complete = true;
    }
    let query_gate = graph.arm_retirement_query_gate();
    let hook = ParkedHistory::new("timed out waiting for native create release");
    let new_bytes = graph.page_bytes("nativevictimnew");
    let pipeline = graph.local.pipeline(hook.clone());
    let create = CreateIntent {
        page_id: graph.victim_id,
        root: RootName::PRIMARY,
        path: TreePath::require("victim.md")?,
        bytes: new_bytes.clone(),
        author: None,
        committer: None,
    };
    let id_map = &graph.local.id_map;
    let bound_victim = || -> Fallible<_> {
        Ok((
            id_map
                .binding_in_root(&RootName::PRIMARY, graph.victim_id)?
                .is_some(),
            id_map
                .retired_at(&RootName::PRIMARY, graph.victim_id)?
                .is_some(),
        ))
    };

    let swap_builder = Arc::clone(builder);
    let old_rebuild = spawn_bounded(move || swap_builder.rebuild_search_index());
    let entered = query_gate.entered.wait(TIMEOUT);
    let captured_victim = query_gate
        .captured
        .get()
        .is_some_and(|captured| captured.contains(&victim));
    let creator =
        spawn_bounded(move || pipeline.create(&support::create_grant_for_tests(), &create));
    let during_bind = hook.entered.wait(TIMEOUT).then(bound_victim);
    hook.release.open();
    let returned = hook.returned.wait(TIMEOUT);
    thread::sleep(PARK_PROBE);
    // Rust exposes no blocked thread state: the creator's hook returned, yet it neither finished nor indexed
    // while the old swap held the builder monitor.
    let parked = returned
        && !creator.is_finished()
        && !graph.provider.faults().events.contains(&"creator-index");
    query_gate.release.open();
    let completed = query_gate.completed.wait(TIMEOUT);
    let old_rebuild = old_rebuild.join("old explicit swap");
    let created = creator.join("creator");
    assert!(
        entered,
        "the old explicit swap never reached its whole read"
    );
    assert!(captured_victim);
    assert_eq!(during_bind.ok_or("the create never bound")??, (true, false));
    assert!(parked, "the creator did not wait for the builder monitor");
    assert!(completed);
    old_rebuild??;
    let outcome = created??;
    let new_hash = CitationFactory.content_hash(&new_bytes);
    assert_eq!(
        outcome,
        WriteOutcome::Written {
            new_hash: new_hash.clone(),
            commit: None
        }
    );
    let events = graph.provider.faults().events.clone();
    let old_swap = events
        .iter()
        .position(|event| *event == "old-swap-complete")
        .ok_or("the old swap never completed")?;
    assert!(
        events
            .iter()
            .position(|event| *event == "creator-index")
            .is_some_and(|creator| creator > old_swap),
        "{events:?}"
    );
    let current = builder.current();
    let page = current
        .page_at(&victim)
        .ok_or("the created page is not published")?;
    assert_eq!(page.content_hash, new_hash);
    assert_eq!(page.path, TreePath::require("victim.md")?);
    let new_state = graph
        .provider
        .indexed_state()?
        .get(&victim)
        .cloned()
        .ok_or("the created page has no engine row")?;
    assert_eq!(new_state.content_hash, new_hash);
    assert_eq!(new_state.path, TreePath::require("victim.md")?);
    assert_eq!(fs::read(&graph.victim_path)?, new_bytes);
    assert_eq!(graph.provider.search(&query("nativevictimnew"))?.total, 1);
    assert_eq!(graph.provider.search(&query("nativevictimold"))?.total, 0);
    assert!(
        graph
            .local
            .dirty_pages
            .all()?
            .iter()
            .all(|dirty| dirty.page_id != graph.victim_id)
    );
    graph.close()
}

#[test]
fn a_lost_data_dir_boots_clean_fresh_migrated_db_materialized_id_survives_fresh_id_minted_search_answering()
-> TestResult {
    let materialized_id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
    let content = tempfile::Builder::new()
        .prefix("pb-lost-datadir-content")
        .tempdir()?;
    let data = tempfile::Builder::new()
        .prefix("pb-lost-datadir-data")
        .tempdir()?;
    seed_lost_data_dir_tree(content.path(), materialized_id)?;
    let config = PlainbaseConfig::new(
        content.path().to_owned(),
        data.path().to_owned(),
        "127.0.0.1".to_owned(),
        0,
    );

    let boot = BootStack::open(&config)?;
    let snapshot_a = boot.local.builder.rebuild()?;
    boot.pipeline.reconcile_dirty_pages()?;
    let answers_a = capture_answers(&boot.provider)?;
    boot.close()?;
    let ids_a = ids_by_path(&snapshot_a);
    assert_eq!(ids_a.get("deploy-guide.md"), Some(&materialized_id));
    // Guards a silent-empty-search regression: the two boots' answer sets must not both be empty.
    assert!(
        answers_a.iter().any(|answer| answer.total > 0),
        "baseline queries must return hits"
    );
    // `rollback` must span more than one score tier, or the tier-ordering comparison below is vacuous.
    let rollback_tiers = answers_a
        .iter()
        .find(|answer| answer.query == "rollback")
        .map(|answer| {
            answer
                .hits
                .iter()
                .map(|hit| hit.score.to_bits())
                .collect::<HashSet<_>>()
                .len()
        })
        .ok_or("no rollback answer")?;
    assert!(
        rollback_tiers > 1,
        "`rollback` must span >1 score tier to exercise cross-tier ranking"
    );

    fs::remove_dir_all(&config.data_dir)?;
    assert!(!config.data_dir.exists());

    let boot = BootStack::open(&config)?;
    // The lock re-created the directory; the driver created and migrated a fresh app database.
    assert!(config.data_dir.is_dir());
    assert!(config.app_database_path().exists());
    let user_version = boot.local.app_db.autocommit(|connection| {
        Fallible::Ok(connection.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?)
    })?;
    assert_eq!(user_version, DatabaseFactory::SCHEMA_VERSION);

    let snapshot_b = boot.local.builder.rebuild()?;
    boot.pipeline.reconcile_dirty_pages()?;
    let ids_b = ids_by_path(&snapshot_b);
    // The frontmatter id is adopted again; every unmaterialized page mints a fresh one.
    assert_eq!(ids_b.get("deploy-guide.md"), Some(&materialized_id));
    for page in ["report.md", "clone-a.md"] {
        let after = ids_b
            .get(page)
            .ok_or_else(|| format!("boot B did not publish {page}"))?;
        let before = ids_a
            .get(page)
            .ok_or_else(|| format!("boot A did not publish {page}"))?;
        assert_ne!(after, before, "{page} kept its unmaterialized id");
    }
    assert_eq!(
        projected(&capture_answers(&boot.provider)?, &snapshot_b)?,
        projected(&answers_a, &snapshot_a)?
    );
    // Search is fully populated as a side effect of the boot rebuild, with no manual reindex.
    assert_eq!(
        boot.provider
            .indexed_state()?
            .into_keys()
            .collect::<IndexSet<_>>(),
        snapshot_b
            .pages()
            .iter()
            .map(|page| page.rooted())
            .collect::<IndexSet<_>>()
    );
    boot.close()
}

#[test]
fn search_cleanup_observes_every_retained_jdbc_connection() -> TestResult {
    let data = tempfile::Builder::new()
        .prefix("plainbase-ownership")
        .tempdir()?;
    let capture = SearchCloseCapture::default();
    let search = capture.open_search(&data.path().join("search.db"))?;

    assert_eq!(capture.connection_count(), SearchDb::READER_POOL_SIZE + 1);
    assert!(!capture.all_closed());
    capture.close_search(search, SearchDb::close)?;
    assert_eq!(capture.normal_closed(), Some(true));
    assert_eq!(capture.fallback_closed(), Some(true));
    assert!(capture.all_closed());
    assert!(capture.completed());
    // The ownership fixture's own cleanup finds every handle complete and may delete the tree.
    let ownership = OwnershipRecord::search(&capture);
    assert_eq!(ownership.cleanup(), None);
    assert!(ownership.can_delete());
    Ok(())
}

#[test]
fn search_cleanup_preserves_a_retained_reader_omission_after_safe_fallback() -> TestResult {
    let data = tempfile::Builder::new()
        .prefix("plainbase-ownership-search-omission")
        .tempdir()?;
    let capture = SearchCloseCapture::default();
    let search = capture.open_search(&data.path().join("search.db"))?;
    let normal_observed_before_fallback = Mutex::new(None);

    // The database owns its connections, so the omitting close hook cannot close the writer alone as the JVM
    // hook did: it returns success and leaves every retained connection open.
    capture.close_search(search, |_| {
        *normal_observed_before_fallback
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(capture.all_closed());
        Ok(())
    })?;
    assert_eq!(
        normal_observed_before_fallback
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner),
        Some(false)
    );
    assert_eq!(capture.normal_closed(), Some(false));
    assert_eq!(capture.fallback_closed(), Some(true));
    assert!(capture.all_closed());
    assert!(!capture.completed());
    let ownership = OwnershipRecord::search(&capture);
    let cleanup = ownership
        .cleanup()
        .ok_or("cleanup accepted an omitted close")?;
    assert!(
        cleanup.contains("owned search did not prove completion"),
        "{cleanup}"
    );
    assert!(!ownership.can_delete());
    assert!(capture.all_closed());
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct ExplicitRecoveryObservation {
    victim_raw: bool,
    victim_terms: i64,
    control_raw: bool,
    control_terms: i64,
    returned_pages: usize,
    holder_unchanged: bool,
    checkpoints_unchanged: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct CarryRecoveryObservation {
    holder_contains_victim: bool,
    holder_contains_control: bool,
    victim_raw: bool,
    victim_terms: i64,
    control_raw: bool,
    control_terms: i64,
}

#[derive(Debug)]
struct PartialDeleteRecord {
    generation: i64,
    rooted: RootedPageId,
}

fn rooted(root: &RootName, id: PageId) -> RootedPageId {
    RootedPageId {
        root: root.clone(),
        id,
    }
}

fn query(term: &str) -> SearchQuery {
    SearchQuery::new(term.to_owned(), 20, 0)
}

fn search_total(world: &SearchRetirementWorld, term: &str) -> Fallible<i64> {
    Ok(world.provider()?.search(&query(term))?.total)
}

fn indexed_keys(world: &SearchRetirementWorld) -> Fallible<IndexSet<RootedPageId>> {
    Ok(world.provider()?.indexed_state()?.into_keys().collect())
}

fn section_ids(snapshot: &PageIndex, root: &RootName) -> IndexSet<RootedPageId> {
    snapshot
        .section(root)
        .pages
        .iter()
        .map(|page| page.rooted())
        .collect()
}

fn assert_recovery_search(world: &SearchRetirementWorld, term: &str, total: i64) -> TestResult {
    let result = world.provider()?.search(&query(term))?;
    assert_eq!(result.total, total, "search total for {term}");
    assert_eq!(result.hits.is_empty(), total == 0, "search hits for {term}");
    Ok(())
}

/// Runs a full rebuild and reports its failure text: a returned error, or the renderer panic that the fixture
/// uses in place of a thrown renderer exception.
fn rebuild_failure(world: &SearchRetirementWorld) -> Fallible<Option<String>> {
    let builder = world.builder()?;
    Ok(match catch_unwind(AssertUnwindSafe(|| builder.rebuild())) {
        Ok(Ok(_)) => None,
        Ok(Err(failure)) => Some(failure.to_string()),
        Err(panic) => Some(panic.downcast::<String>().map_or_else(
            |_| "rebuild panicked without a text payload".to_owned(),
            |message| *message,
        )),
    })
}

/// Runs the explicit search rebuild and observes the engine, the holder and the checkpoints around it.
fn explicit_recovery(
    world: &SearchRetirementWorld,
    victim: &RootedPageId,
    control: &RootedPageId,
) -> Fallible<ExplicitRecoveryObservation> {
    let holder_before_explicit = world.builder()?.current();
    let checkpoints_before_explicit = world.checkpoints()?.load();
    let returned_pages = world.builder()?.rebuild_search_index()?;
    let raw = world.provider()?.indexed_state()?;
    Ok(ExplicitRecoveryObservation {
        victim_raw: raw.contains_key(victim),
        victim_terms: search_total(world, "handbook-victim-term")?,
        control_raw: raw.contains_key(control),
        control_terms: search_total(world, "handbook-control-term")?,
        returned_pages,
        holder_unchanged: Arc::ptr_eq(&world.builder()?.current(), &holder_before_explicit),
        checkpoints_unchanged: world.checkpoints()?.load() == checkpoints_before_explicit,
    })
}

fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Removes the closed database's sidecars before a physical copy, refusing a WAL that still holds frames.
fn clear_empty_search_sidecars(search_database_path: &Path) -> TestResult {
    let wal = sidecar(search_database_path, "-wal");
    let shm = sidecar(search_database_path, "-shm");
    match fs::metadata(&wal) {
        Ok(metadata) if metadata.len() != 0 => {
            return Err(format!(
                "refusing physical search restore while {} contains {} bytes",
                wal.display(),
                metadata.len()
            )
            .into());
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    remove_if_exists(&wal)?;
    remove_if_exists(&shm)?;
    Ok(())
}

/// Lets the first retired `search_page` delete commit and aborts any later one, recording each committed delete.
/// Returns the active generation whose rows are eligible.
fn create_partial_delete_triggers(
    connection: &Connection,
    victims: &IndexSet<RootedPageId>,
) -> Fallible<i64> {
    connection.execute_batch(
        "CREATE TEMP TABLE partial_delete_eligible(
             generation INTEGER NOT NULL, root TEXT NOT NULL, page_id BLOB NOT NULL,
             PRIMARY KEY(generation, root, page_id));
         CREATE TEMP TABLE partial_delete_audit(
             audit_order INTEGER NOT NULL, generation INTEGER NOT NULL,
             root TEXT NOT NULL, page_id BLOB NOT NULL, PRIMARY KEY(generation, root, page_id));",
    )?;
    let generation: i64 = connection.query_row(
        "SELECT CAST(value AS INTEGER) FROM search_meta WHERE key = 'active_generation'",
        [],
        |row| row.get(0),
    )?;
    // Uncached statements: these temp tables are dropped before the shared writer is used again.
    let mut insert = connection.prepare(
        "INSERT INTO partial_delete_eligible(generation, root, page_id) VALUES (?, ?, ?)",
    )?;
    for rooted in victims {
        insert.execute(rusqlite::params![
            generation,
            rooted.root.value(),
            rooted.id.to_byte_array()
        ])?;
    }
    connection.execute_batch(
        "CREATE TEMP TRIGGER partial_delete_audit_trigger AFTER DELETE ON main.search_page
         WHEN EXISTS (SELECT 1 FROM partial_delete_eligible e WHERE e.generation = OLD.generation
             AND e.root = OLD.root AND e.page_id = OLD.page_id)
         BEGIN INSERT INTO partial_delete_audit(audit_order, generation, root, page_id)
             SELECT COALESCE(MAX(audit_order), 0) + 1, OLD.generation, OLD.root, OLD.page_id
             FROM partial_delete_audit; END;
         CREATE TEMP TRIGGER partial_delete_abort_trigger BEFORE DELETE ON main.search_page
         WHEN EXISTS (SELECT 1 FROM partial_delete_eligible e WHERE e.generation = OLD.generation
             AND e.root = OLD.root AND e.page_id = OLD.page_id)
             AND (SELECT COUNT(*) FROM partial_delete_audit) >= 1
         BEGIN SELECT RAISE(ABORT, 'late search_page delete failure'); END;",
    )?;
    Ok(generation)
}

fn read_partial_delete_audit(connection: &Connection) -> Fallible<Vec<PartialDeleteRecord>> {
    let mut statement = connection.prepare(
        "SELECT generation, root, page_id FROM partial_delete_audit ORDER BY audit_order",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Vec<u8>>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (generation, root, page_id) = row?;
        Ok(PartialDeleteRecord {
            generation,
            rooted: RootedPageId {
                root: RootName::require(&root)?,
                id: PageId::from_byte_array(&page_id)?,
            },
        })
    })
    .collect()
}

fn drop_partial_delete_triggers(connection: &Connection) -> TestResult {
    connection.execute_batch(
        "DROP TRIGGER IF EXISTS partial_delete_abort_trigger;
         DROP TRIGGER IF EXISTS partial_delete_audit_trigger;
         DROP TABLE IF EXISTS partial_delete_audit;
         DROP TABLE IF EXISTS partial_delete_eligible;",
    )?;
    Ok(())
}

fn page_hash(snapshot: &PageIndex, rooted: &RootedPageId) -> Fallible<String> {
    Ok(snapshot
        .page_at(rooted)
        .ok_or_else(|| format!("{rooted:?} is not published"))?
        .content_hash
        .clone())
}

fn engine_hash(world: &SearchRetirementWorld, rooted: &RootedPageId) -> Fallible<Option<String>> {
    Ok(world
        .provider()?
        .indexed_state()?
        .get(rooted)
        .map(|state| state.content_hash.clone()))
}

fn victim_md() -> Fallible<RootedPath> {
    Ok(RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("victim.md")?,
    })
}

fn victim_edit(
    world: &SearchRetirementWorld,
    base_hash: String,
    bytes: Vec<u8>,
) -> Fallible<WriteIntent> {
    Ok(WriteIntent {
        page_id: world.victim_id,
        root: RootName::PRIMARY,
        path: TreePath::require("victim.md")?,
        base_hash,
        bytes,
        author: None,
        committer: None,
    })
}

fn victim_create(world: &SearchRetirementWorld, bytes: Vec<u8>) -> Fallible<CreateIntent> {
    Ok(CreateIntent {
        page_id: world.victim_id,
        root: RootName::PRIMARY,
        path: TreePath::require("victim.md")?,
        bytes,
        author: None,
        committer: None,
    })
}

/// The victim's live binding path and whether a tombstone still holds it.
fn bound_victim(world: &SearchRetirementWorld) -> Fallible<(Option<String>, bool)> {
    let id_map = world.id_map()?;
    let path = id_map
        .binding_in_root(&RootName::PRIMARY, world.victim_id)?
        .map(|binding| binding.path.path.value());
    let retired = id_map
        .retired_at(&RootName::PRIMARY, world.victim_id)?
        .is_some();
    Ok((path, retired))
}

/// Releases the parked history hook and reports whether the creator then waits on the builder monitor: the hook
/// returned, the creator stays unfinished, and its full pass has not scanned yet.
// Rust exposes no blocked thread state, so a bounded non-completion with no scan stands in for it.
fn creator_parked_at_builder<T>(
    world: &SearchRetirementWorld,
    hook: &ParkedHistory,
    creator: &BoundedWorker<T>,
) -> bool {
    world.reset_scan_observability();
    hook.release.open();
    let returned = hook.returned.wait(TIMEOUT);
    thread::sleep(PARK_PROBE);
    returned && !creator.is_finished() && world.scanned_roots_snapshot().is_empty()
}

/// A worker thread joined with a bound, so a deadlock fails the test instead of hanging it.
struct BoundedWorker<T> {
    result: mpsc::Receiver<T>,
    thread: thread::JoinHandle<()>,
}

fn spawn_bounded<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> BoundedWorker<T> {
    let (done, result) = mpsc::channel();
    let thread = thread::spawn(move || {
        // The receiver is gone only when the test has already failed and stopped waiting.
        let _ = done.send(work());
    });
    BoundedWorker { result, thread }
}

impl<T> BoundedWorker<T> {
    /// Whether the thread has ended, by returning or by panicking.
    fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Waits up to the bound for the worker's result; a worker still running or one that panicked fails the test.
    fn join(self, name: &str) -> Fallible<T> {
        self.result
            .recv_timeout(TIMEOUT)
            .map_err(|failure| match failure {
                RecvTimeoutError::Timeout => {
                    format!("the {name} did not finish within {TIMEOUT:?}").into()
                }
                RecvTimeoutError::Disconnected => format!("the {name} panicked").into(),
            })
    }
}

/// Fails the test without closing `owner`: a worker that did not finish may still hold the search writer, and the
/// owner's close would wait for it forever. Only this failure leaks the owner, temp directories included.
fn fail_leaking<O>(owner: O, stuck: Box<dyn Error + Send + Sync>) -> TestResult {
    std::mem::forget(owner);
    Err(stuck)
}

/// A one-shot latch that stays open once opened.
#[derive(Debug, Default)]
struct Latch {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Latch {
    fn open(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    /// Waits through spurious wakes until the latch opens or the timeout passes.
    fn wait(&self, timeout: Duration) -> bool {
        let guard = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let (open, _) = self
            .changed
            .wait_timeout_while(guard, timeout, |open| !*open)
            .unwrap_or_else(PoisonError::into_inner);
        *open
    }
}

/// A history hook that signals entry, then parks until released, as the JVM fixtures' latch hooks do.
#[derive(Debug)]
struct ParkedHistory {
    entered: Latch,
    release: Latch,
    returned: Latch,
    timeout_message: &'static str,
}

impl ParkedHistory {
    fn new(timeout_message: &'static str) -> Arc<Self> {
        Arc::new(Self {
            entered: Latch::default(),
            release: Latch::default(),
            returned: Latch::default(),
            timeout_message,
        })
    }
}

impl WriteHistoryHook for ParkedHistory {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        self.entered.open();
        if !self.release.wait(TIMEOUT) {
            return Err(HistoryError::Other(self.timeout_message.into()));
        }
        self.returned.open();
        Ok(None)
    }
}

fn connected(
    slot: &OnceLock<Arc<dyn IdMapRepository>>,
) -> Result<&Arc<dyn IdMapRepository>, StoreError> {
    slot.get()
        .ok_or_else(|| StoreError::new("the identity repository was never connected"))
}

/// One page-level document in the backlog fixture's shape.
fn backlog_document(id: PageId, path: &str, hash: &str, term: &str) -> Fallible<PageDocuments> {
    let path = TreePath::require(path)?;
    Ok(PageDocuments {
        page_id: id,
        content_hash: hash.to_owned(),
        root: RootName::PRIMARY,
        path: path.clone(),
        sections: vec![SectionDocument {
            page_id: id,
            heading_id: None,
            title: "Backlog fixture".to_owned(),
            heading: None,
            heading_path: Vec::new(),
            body: term.to_owned(),
            tags: Vec::new(),
            owner: None,
            aliases: Vec::new(),
            path,
            status: "active".to_owned(),
        }],
    })
}

/// Counts the mutating calls that reach the real engine.
struct CountingProvider {
    delegate: Fts5SearchProvider,
    index_calls: AtomicUsize,
    delete_calls: AtomicUsize,
    rebuild_calls: AtomicUsize,
}

impl CountingProvider {
    fn new(delegate: Fts5SearchProvider) -> Self {
        Self {
            delegate,
            index_calls: AtomicUsize::new(0),
            delete_calls: AtomicUsize::new(0),
            rebuild_calls: AtomicUsize::new(0),
        }
    }

    fn reset(&self) {
        for calls in [&self.index_calls, &self.delete_calls, &self.rebuild_calls] {
            calls.store(0, Ordering::Relaxed);
        }
    }

    /// Index, delete and rebuild calls since the last reset.
    fn counts(&self) -> (usize, usize, usize) {
        (
            self.index_calls.load(Ordering::Relaxed),
            self.delete_calls.load(Ordering::Relaxed),
            self.rebuild_calls.load(Ordering::Relaxed),
        )
    }
}

impl SearchProvider for CountingProvider {
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        self.index_calls.fetch_add(1, Ordering::Relaxed);
        self.delegate.index(pages)
    }

    fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError> {
        self.delete_calls.fetch_add(1, Ordering::Relaxed);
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
        self.rebuild_calls.fetch_add(1, Ordering::Relaxed);
        self.delegate.rebuild(pages, retired)
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        self.delegate.indexed_state()
    }
}

/// The production search publication listener: sync the published snapshot.
struct SyncListener(Arc<SearchIndexer>);

impl PublicationListener for SyncListener {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        _retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(self.0.sync(snapshot)?)
    }
}

/// The production checkpoint publication listener, which runs before search.
struct CheckpointListener(Arc<SqlDelightPageCheckpointRepository>);

impl PublicationListener for CheckpointListener {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let checkpoints: &dyn PageCheckpointRepository = &*self.0;
        Ok(checkpoints.replace_from(snapshot, retired)?)
    }
}

/// History is off: no commit is recorded.
struct NoHistory;

impl WriteHistoryHook for NoHistory {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Ok(None)
    }
}

fn render(view: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
    Box::new(PulldownRenderer::new(view))
}

type WholeRetirementRead =
    Box<dyn Fn() -> Result<IndexSet<RootedPageId>, StoreError> + Send + Sync>;

/// One local `docs` root over file-backed app and search databases, with the checkpoint and search publication
/// listeners in production order and the same indexer for targeted and explicit search work.
struct LocalGraph {
    app_db: Arc<AppDb>,
    search_db: Arc<SearchDb>,
    store: Arc<LocalContentStore>,
    frontmatter: Arc<FrontmatterReader>,
    id_map: Arc<SqlDelightIdMapRepository>,
    checkpoints: Arc<SqlDelightPageCheckpointRepository>,
    dirty_pages: Arc<SqlDelightDirtyPageRepository>,
    aliases: Arc<UrlAliasRegistry>,
    availability: Arc<RootAvailability>,
    epochs: Arc<ObservationEpoch>,
    builder: Arc<IndexBuilder>,
}

impl LocalGraph {
    fn open(
        content: &Path,
        app_db: Arc<AppDb>,
        search_db: Arc<SearchDb>,
        retirements: Arc<dyn RetirementRepository>,
        provider: Arc<dyn SearchProvider>,
        whole_read: WholeRetirementRead,
    ) -> Fallible<Self> {
        let registry = RootRegistry::of(vec![local_root("docs", content, true)?])?;
        let store = Arc::new(LocalContentStore::new(content.to_owned())?);
        let frontmatter = Arc::new(FrontmatterReader);
        let id_map = Arc::new(SqlDelightIdMapRepository::new(app_db.clone()));
        let checkpoints = Arc::new(SqlDelightPageCheckpointRepository::new(app_db.clone()));
        let dirty_pages = Arc::new(SqlDelightDirtyPageRepository::new(app_db.clone()));
        let aliases = Arc::new(UrlAliasRegistry::new(Arc::new(
            SqlDelightUrlAliasRepository::new(app_db.clone()),
        ))?);
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let epochs = Arc::new(ObservationEpoch::new(
            retirements.clone(),
            Arc::new(RootConvergence::new()),
        ));
        let policies = allow_all_policies([RootName::PRIMARY]);
        let point_ids = id_map.clone();
        let indexer = Arc::new(SearchIndexer::new(
            provider,
            SectionSplitter,
            whole_read,
            move |rooted| point_ids.is_retired_unbound(rooted),
            policies.clone(),
        ));
        let builder = Arc::new(IndexBuilder::new(
            vec![IndexBuilderSource::new(
                registry.primary().clone(),
                store.clone(),
                Arc::new(NoOpHistoryProvider),
            )],
            &|root| {
                registry
                    .rank(root)
                    .map_or(-1, |rank| i32::try_from(rank).unwrap_or(i32::MAX))
            },
            IndexBuilderPorts {
                frontmatter_parser: frontmatter.clone(),
                renderer_factory: Arc::new(render),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: id_map.clone(),
                alias_registry: aliases.clone(),
                checkpoint: checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: registry
                    .roots()
                    .iter()
                    .map(|root| root.name.clone())
                    .collect(),
                listeners: vec![
                    Arc::new(CheckpointListener(checkpoints.clone())),
                    Arc::new(SyncListener(indexer.clone())),
                ],
                page_listeners: Vec::new(),
                search_indexer: Some(indexer),
                availability: availability.clone(),
                retirements,
                limbo: Arc::new(RootLimbo::default()),
                epochs: epochs.clone(),
                bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
                policies,
            },
        )?);
        Ok(Self {
            app_db,
            search_db,
            store,
            frontmatter,
            id_map,
            checkpoints,
            dirty_pages,
            aliases,
            availability,
            epochs,
            builder,
        })
    }

    fn pipeline(&self, history_hook: Arc<dyn WriteHistoryHook>) -> WritePipeline {
        let store: Arc<dyn ContentStore> = self.store.clone();
        WritePipeline::new(WritePipelinePorts {
            stores: Arc::new(move |root| {
                (*root == RootName::PRIMARY)
                    .then(|| store.clone())
                    .ok_or_else(|| MissingRootStore(root.clone()))
            }),
            index_builder: self.builder.clone(),
            citations: CitationFactory,
            frontmatter_parser: self.frontmatter.clone(),
            dirty_pages: self.dirty_pages.clone(),
            id_map: self.id_map.clone(),
            alias_registry: self.aliases.clone(),
            availability: self.availability.clone(),
            history_hook,
            policies: allow_all_policies([RootName::PRIMARY]),
            monitor: Arc::default(),
        })
    }

    /// Closes search before the app database, attempting both.
    fn close(&self) -> TestResult {
        let search = self.search_db.close();
        let app = self.app_db.close();
        search?;
        app?;
        Ok(())
    }
}

/// The single-root wiring graph with real retirement callbacks, a one-shot whole-read gate and provider faults.
struct NativeRetirementGraph {
    local: LocalGraph,
    retirements: Arc<SqlDelightRetirementRepository>,
    provider: Arc<NativeFaultingProvider>,
    query_gate: Arc<Mutex<Option<Arc<NativeWholeGate>>>>,
    victim_id: PageId,
    anchor_id: PageId,
    victim_path: PathBuf,
    anchor_path: PathBuf,
    // Removed last, after both databases have closed.
    _data_dir: TempDir,
}

impl NativeRetirementGraph {
    fn new() -> Fallible<Self> {
        let data_dir = tempfile::Builder::new()
            .prefix("pb-native-retirement-wiring")
            .tempdir()?;
        let content = data_dir.path().join("docs");
        fs::create_dir_all(&content)?;
        let victim_id = PageId::require("05050505-0505-0505-0505-050505050505")?;
        let anchor_id = PageId::require("06060606-0606-0606-0606-060606060606")?;
        write_page(
            &content,
            "victim.md",
            &native_page(victim_id, "Native victim", "nativevictimold"),
        )?;
        write_page(
            &content,
            "anchor.md",
            &native_page(anchor_id, "Native anchor", "nativeanchor"),
        )?;
        let app_db = Arc::new(DatabaseFactory::create_driver(
            &data_dir.path().join("plainbase.db"),
        )?);
        let search_db = Arc::new(SearchDb::new(&data_dir.path().join("search.db"))?);
        let retirements = Arc::new(SqlDelightRetirementRepository::new(app_db.clone()));
        let provider = Arc::new(NativeFaultingProvider {
            delegate: Fts5SearchProvider::new(search_db.clone()),
            faults: Mutex::default(),
        });
        let query_gate: Arc<Mutex<Option<Arc<NativeWholeGate>>>> = Arc::default();
        let whole_ids = SqlDelightIdMapRepository::new(app_db.clone());
        let gate_slot = query_gate.clone();
        let whole_read: WholeRetirementRead = Box::new(move || {
            let retired = whole_ids.retired_unbound_ids()?;
            let gate = gate_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(gate) = gate {
                let _ = gate.captured.set(retired.clone());
                gate.entered.open();
                if !gate.release.wait(TIMEOUT) {
                    return Err(StoreError::new(
                        "timed out waiting for native query release",
                    ));
                }
                gate.completed.open();
            }
            Ok(retired)
        });
        let local = LocalGraph::open(
            &content,
            app_db,
            search_db,
            retirements.clone(),
            provider.clone(),
            whole_read,
        )?;
        Ok(Self {
            local,
            retirements,
            provider,
            query_gate,
            victim_id,
            anchor_id,
            victim_path: content.join("victim.md"),
            anchor_path: content.join("anchor.md"),
            _data_dir: data_dir,
        })
    }

    fn observe_root(&self) -> Result<(), StoreError> {
        self.local.epochs.observing(&RootName::PRIMARY)
    }

    fn anchor(&self) -> RootedPageId {
        rooted(&RootName::PRIMARY, self.anchor_id)
    }

    fn anchor_hash(&self) -> io::Result<String> {
        Ok(CitationFactory.content_hash(&fs::read(&self.anchor_path)?))
    }

    fn page_bytes(&self, body: &str) -> Vec<u8> {
        native_page(self.victim_id, "Native victim", body).into_bytes()
    }

    /// Applies an operator proof for the victim's current binding.
    fn retire_victim(&self) -> Fallible<IndexSet<RootedPageId>> {
        let observation = self.retirements.observation(&RootName::PRIMARY)?;
        let epoch = self.retirements.binding_epoch(&RootName::PRIMARY)?;
        let binding = self
            .local
            .id_map
            .binding_in_root(&RootName::PRIMARY, self.victim_id)?
            .ok_or("the victim has no binding to retire")?;
        let proof = AbsenceProof::accepted(
            RootName::PRIMARY,
            AcceptedSource::Operator,
            observation,
            epoch,
            IndexSet::from([BindingRef {
                path: binding.path.path,
                id: self.victim_id,
            }]),
        )?;
        Ok(self
            .retirements
            .apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?)
    }

    fn arm_retirement_query_gate(&self) -> Arc<NativeWholeGate> {
        let gate = Arc::new(NativeWholeGate::default());
        *self
            .query_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(gate.clone());
        gate
    }

    /// Seeds an anchor checkpoint and dirty row that the explicit search rebuild must leave alone.
    fn seed_surviving_metadata(&self) -> TestResult {
        let anchor_path = TreePath::require("anchor.md")?;
        self.local.checkpoints.replace(&IndexMap::from([(
            self.anchor(),
            Some(anchor_path.clone()),
        )]))?;
        self.local.dirty_pages.mark(
            self.anchor_id,
            &RootedPath {
                root: RootName::PRIMARY,
                path: anchor_path,
            },
            &self.anchor_hash()?,
            Stage::Writing,
        )?;
        Ok(())
    }

    fn metadata(&self) -> Fallible<NativeMetadata> {
        Ok(NativeMetadata {
            bindings: self.local.id_map.bindings()?,
            retired_bindings: self.local.id_map.retired_bindings()?,
            checkpoints: self.local.checkpoints.load(),
            dirty_pages: self.local.dirty_pages.all()?,
            observations: self.retirements.observations()?,
            binding_epoch: self.retirements.binding_epoch(&RootName::PRIMARY)?,
        })
    }

    fn close(&self) -> TestResult {
        self.local.close()
    }
}

fn native_page(id: PageId, title: &str, body: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\n---\n\n# {title}\n\n{body}\n")
}

/// Durable app state the explicit search rebuild must not change.
#[derive(Debug, PartialEq)]
struct NativeMetadata {
    bindings: Vec<IdBinding>,
    retired_bindings: Vec<RetiredBinding>,
    checkpoints: IndexMap<RootedPageId, Option<TreePath>>,
    dirty_pages: Vec<DirtyPage>,
    observations: IndexMap<RootName, ObservationId>,
    binding_epoch: BindingEpoch,
}

/// A one-shot gate on the whole retirement read, after the read has finished.
#[derive(Debug, Default)]
struct NativeWholeGate {
    entered: Latch,
    release: Latch,
    completed: Latch,
    captured: OnceLock<IndexSet<RootedPageId>>,
}

#[derive(Debug, Default)]
struct NativeFaults {
    fail_next_delete: bool,
    record_events: bool,
    mark_next_rebuild_complete: bool,
    events: Vec<&'static str>,
}

/// Records creator indexing and the marked rebuild's completion, and fails one delete before the engine.
struct NativeFaultingProvider {
    delegate: Fts5SearchProvider,
    faults: Mutex<NativeFaults>,
}

impl NativeFaultingProvider {
    fn faults(&self) -> MutexGuard<'_, NativeFaults> {
        self.faults.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SearchProvider for NativeFaultingProvider {
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        self.delegate.index(pages)?;
        let mut faults = self.faults();
        if faults.record_events {
            faults.events.push("creator-index");
        }
        Ok(())
    }

    fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError> {
        if std::mem::take(&mut self.faults().fail_next_delete) {
            return Err(StoreError::new("native setup search delete failure"));
        }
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
        self.delegate.rebuild(pages, retired)?;
        let mut faults = self.faults();
        if std::mem::take(&mut faults.mark_next_rebuild_complete) && faults.record_events {
            faults.events.push("old-swap-complete");
        }
        Ok(())
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        self.delegate.indexed_state()
    }
}

/// One serve-boot lifetime over the seams a lost data directory exercises, in serve order: the data directory
/// lock (which creates a missing directory), the app database (create or migrate), the search engine, then the
/// builder with both production publication listeners, so a rebuild repopulates search as serve does.
struct BootStack {
    local: LocalGraph,
    provider: Arc<Fts5SearchProvider>,
    pipeline: WritePipeline,
    lock: DataDirLock,
}

impl BootStack {
    fn open(config: &PlainbaseConfig) -> Fallible<Self> {
        let lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)?
            .ok_or_else(|| format!("DATA_DIR lock refused: {}", config.data_dir.display()))?;
        let app_db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
        let search_db = Arc::new(SearchDb::new(&config.search_database_path())?);
        let provider = Arc::new(Fts5SearchProvider::new(search_db.clone()));
        let whole_ids = SqlDelightIdMapRepository::new(app_db.clone());
        // Retirement stays at the builder's default: nothing in this drill retires a page.
        let local = LocalGraph::open(
            &config.content_dir,
            app_db,
            search_db,
            Arc::new(NoRetirements),
            provider.clone(),
            Box::new(move || whole_ids.retired_unbound_ids()),
        )?;
        let pipeline = local.pipeline(Arc::new(NoHistory));
        Ok(Self {
            local,
            provider,
            pipeline,
            lock,
        })
    }

    /// Closes search, then the app database, then releases the lock.
    fn close(self) -> TestResult {
        let databases = self.local.close();
        let lock = self.lock.release();
        databases?;
        lock?;
        Ok(())
    }
}

/// The drill tree: `deploy-guide.md` carries a literal `id:`, the other pages have none.
fn seed_lost_data_dir_tree(content: &Path, materialized_id: PageId) -> io::Result<()> {
    write_page(
        content,
        "deploy-guide.md",
        &format!(
            "---\nid: {materialized_id}\ntitle: Deploy Guide\ntags: ops\nowner: platform\n---\n\n\
             # Deploy Guide\n\nRolling deploy checklist.\n\n\
             ## Rollback\n\nRollback restores the previous release.\n"
        ),
    )?;
    // One `rollback` mention here against the guide's heading and body puts the shared query on two pages at
    // different scores, so the tier comparison has cross-tier ranking to check.
    write_page(
        content,
        "report.md",
        "---\ntitle: Quarterly Report\ntags: finance\nowner: treasury\n---\n\n# Quarterly Report\n\n\
         Numbers for the quarter. Rollback procedures are reviewed each quarter.\n",
    )?;
    for clone in ["clone-a.md", "clone-b.md", "clone-c.md"] {
        write_page(
            content,
            clone,
            "---\ntitle: Clone\n---\n\n# Clone\n\ntwin payload.\n",
        )?;
    }
    Ok(())
}

const LOST_DATA_DIR_QUERIES: [&str; 7] = [
    "rolling",
    "deploy",
    "rollback",
    "treasury",
    "twin",
    "deplo",
    "xyzzy-no-such-term",
];

#[derive(Debug)]
struct QueryAnswer {
    query: &'static str,
    total: i64,
    hits: Vec<SearchHit>,
}

fn capture_answers(provider: &Fts5SearchProvider) -> Fallible<Vec<QueryAnswer>> {
    LOST_DATA_DIR_QUERIES
        .iter()
        .map(|&query| {
            let results = provider.search(&SearchQuery::new(query.to_owned(), 50, 0))?;
            Ok(QueryAnswer {
                query,
                total: results.total,
                hits: results.hits,
            })
        })
        .collect()
}

fn ids_by_path(snapshot: &PageIndex) -> HashMap<String, PageId> {
    snapshot
        .pages()
        .iter()
        .map(|page| (page.path.value(), page.id))
        .collect()
}

/// An id-free projection of a hit: everything a lost data directory preserves.
#[derive(Debug, PartialEq, Eq, Hash)]
struct HitFacet {
    path: String,
    heading_id: Option<String>,
    snippet: String,
    highlights: Vec<Highlight>,
}

/// Each answer as its total and score tiers in descending order, each tier the unordered set of id-free facets.
// Only page ids are fresh after the loss and the engine breaks score ties by page id, so only the order inside
// a tie may differ. Scores group by exact bits, as boxed-double equality does on the JVM.
fn projected(answers: &[QueryAnswer], snapshot: &PageIndex) -> Fallible<Vec<ProjectedAnswer>> {
    answers
        .iter()
        .map(|answer| {
            let mut tiers: Vec<(f64, HashSet<HitFacet>)> = Vec::new();
            for hit in &answer.hits {
                let page = snapshot
                    .page_at(&rooted(&RootName::PRIMARY, hit.page_id))
                    .ok_or("a hit names an unpublished page")?;
                let facet = HitFacet {
                    path: page.path.value(),
                    heading_id: hit.heading_id.clone(),
                    snippet: hit.snippet.clone(),
                    highlights: hit.highlights.clone(),
                };
                match tiers
                    .iter_mut()
                    .find(|(score, _)| score.to_bits() == hit.score.to_bits())
                {
                    Some((_, facets)) => {
                        facets.insert(facet);
                    }
                    None => tiers.push((hit.score, HashSet::from([facet]))),
                }
            }
            tiers.sort_by(|(left, _), (right, _)| right.total_cmp(left));
            Ok(ProjectedAnswer {
                query: answer.query,
                total: answer.total,
                tiers,
            })
        })
        .collect()
}

#[derive(Debug, PartialEq)]
struct ProjectedAnswer {
    query: &'static str,
    total: i64,
    tiers: Vec<(f64, HashSet<HitFacet>)>,
}

/// A real search connection that records a successful close.
struct RecordedConnection {
    connection: Connection,
    closed: Arc<AtomicBool>,
}

impl SearchDbConnection for RecordedConnection {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn close(self: Box<Self>) -> Result<(), Arc<StoreError>> {
        let Self { connection, closed } = *self;
        connection.close().map_err(|(_, failure)| {
            Arc::new(StoreError::caused_by(failure.to_string(), failure))
        })?;
        closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// The search half of the serve-ownership capture: it opens search through a recording opener and closes it once
/// through a delegate, then falls back to releasing whatever the delegate left open.
#[derive(Debug, Default)]
struct SearchCloseCapture {
    connections: Mutex<Vec<Arc<AtomicBool>>>,
    invocations: AtomicUsize,
    returned: AtomicUsize,
    failed: AtomicBool,
    normal_closed: Mutex<Option<bool>>,
    fallback_closed: Mutex<Option<bool>>,
}

impl SearchCloseCapture {
    fn open_search(&self, path: &Path) -> Result<SearchDb, StoreError> {
        SearchDb::with_connection_opener(path, |path| {
            let connection = Connection::open(path)
                .map_err(|failure| Arc::new(StoreError::caused_by(failure.to_string(), failure)))?;
            let closed = Arc::new(AtomicBool::new(false));
            self.connections
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(closed.clone());
            Ok(Box::new(RecordedConnection { connection, closed }) as Box<dyn SearchDbConnection>)
        })
    }

    fn connection_count(&self) -> usize {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    fn all_closed(&self) -> bool {
        let connections = self
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        !connections.is_empty()
            && connections
                .iter()
                .all(|closed| closed.load(Ordering::SeqCst))
    }

    /// Runs the close delegate once. Dropping the database is the fallback: it closes every connection the
    /// delegate left open, so an omission is still recorded after every connection ends up closed.
    fn close_search(
        &self,
        search: SearchDb,
        delegate: impl FnOnce(&SearchDb) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        if self.invocations.fetch_add(1, Ordering::SeqCst) != 0 {
            return Ok(());
        }
        let delegated = delegate(&search);
        *self
            .normal_closed
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(self.all_closed());
        drop(search);
        *self
            .fallback_closed
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(self.all_closed());
        match delegated {
            Ok(()) => {
                self.returned.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            Err(failure) => {
                self.failed.store(true, Ordering::SeqCst);
                Err(failure)
            }
        }
    }

    fn normal_closed(&self) -> Option<bool> {
        *self
            .normal_closed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn fallback_closed(&self) -> Option<bool> {
        *self
            .fallback_closed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Completion needs one returned close with no failure, and the delegate itself must have closed everything.
    fn completed(&self) -> bool {
        self.returned.load(Ordering::SeqCst) == 1
            && !self.failed.load(Ordering::SeqCst)
            && self.normal_closed() == Some(true)
    }
}

/// The ownership fixture's completion check over its registered handles.
// The JVM fixture also runs the block on a watchdog thread and retries incomplete handles on cleanup workers. Neither
// test reaches them: the run is synchronous, and a retried close is a no-op once the capture's close has run.
// Nothing in the Rust server interrupts threads, so the fixture's interrupt handling has no counterpart.
struct OwnershipRecord<'capture> {
    handles: Vec<(&'static str, &'capture SearchCloseCapture)>,
}

impl<'capture> OwnershipRecord<'capture> {
    fn search(capture: &'capture SearchCloseCapture) -> Self {
        Self {
            handles: vec![("search", capture)],
        }
    }

    /// The first handle that did not prove completion, as the fixture reports it.
    fn cleanup(&self) -> Option<String> {
        self.handles
            .iter()
            .find(|(_, capture)| !capture.completed())
            .map(|(label, _)| format!("owned {label} did not prove completion"))
    }

    fn can_delete(&self) -> bool {
        self.handles.iter().all(|(_, capture)| capture.completed())
    }
}
