//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/ForceRetireSearchRecoveryTest.kt`.
//!
//! Offline force-retire uses the same durable app and search databases as the two-root graph.
//! Close the graph's stores before running the command so its drivers have exclusive ownership.

use std::error::Error;
use std::fs;
use std::io::Write;
use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_cli::cli::{AdminCommand, ReindexCommand};
use plainbase_domain::repository::{IdMapRepository, StoreError};
use plainbase_domain::root::{RootName, RootedPageId};
use plainbase_domain::search::{PageSearchState, SearchProvider, SearchQuery};
use plainbase_fs::close_file;
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use plainbase_testkit::SearchRetirementWorld;

#[path = "support/command.rs"]
pub mod command;
use command::{CommandFixtureError, CommandOutputFixture};

pub const VICTIM_TERM: &str = "lost-delivery-victim-term";
pub const CHANGED_TERM: &str = "force-retire-changed-victim-term";
pub const MAIN_ANCHOR_TERM: &str = "main-anchor-term";
pub const HANDBOOK_ANCHOR_TERM: &str = "handbook-anchor-term";
pub const HANDBOOK_VICTIM_TERM: &str = "handbook-victim-term";
pub const HANDBOOK_CONTROL_TERM: &str = "handbook-control-term";

#[test]
fn force_retire_absent_victim_survives_startup_recovery_without_a_new_retirement_inference()
-> Result<(), CommandFixtureError> {
    let mut world = SearchRetirementWorld::new()?;
    let victim = rooted_victim(&world);
    let expected = expected_keys(&world);
    let baseline = warm(&world)?;

    fs::remove_file(world.victim_path())?;
    world.with_stores_closed(|world| retire_and_inspect(world, &victim, &baseline.victim_state))?;

    assert!(world.builder()?.current().pages().is_empty());
    let startup = world.builder()?.rebuild()?;
    let pages = startup
        .pages()
        .iter()
        .map(|page| page.rooted())
        .collect::<IndexSet<_>>();
    assert_eq!(pages, expected);
    assert_latest_publication_has_no_retirements(&world);
    assert!(world.id_map()?.retired_unbound_ids()?.contains(&victim));
    assert_absent_after_recovery(&world, &victim, &expected)?;
    world.close()
}

#[test]
fn force_retire_absent_victim_survives_offline_cli_reindex_with_the_exact_four_page_corpus()
-> Result<(), CommandFixtureError> {
    let mut world = SearchRetirementWorld::new()?;
    let victim = rooted_victim(&world);
    let expected = expected_keys(&world);
    let baseline = warm(&world)?;
    fs::remove_file(world.victim_path())?;

    world.with_stores_closed(|world| {
        retire_and_inspect(world, &victim, &baseline.victim_state)?;
        assert_reindex(
            world,
            "reindex: rebuilt the search index for 4 page(s) across 2 roots: docs (1), handbook (3)\n",
        )
    })?;

    assert!(world.builder()?.current().pages().is_empty());
    assert_absent_after_recovery(&world, &victim, &expected)?;
    world.close()
}

#[test]
fn force_retire_present_unchanged_victim_is_reclaimed_by_the_next_startup_pass_at_its_own_path()
-> Result<(), CommandFixtureError> {
    let mut world = SearchRetirementWorld::new()?;
    let victim = rooted_victim(&world);
    let baseline = warm(&world)?;
    world.with_stores_closed(|world| retire_and_inspect(world, &victim, &baseline.victim_state))?;

    let mut expected = expected_keys(&world);
    expected.insert(victim.clone());
    let rebuilt = world.builder()?.rebuild()?;
    let pages = rebuilt
        .pages()
        .iter()
        .map(|page| page.rooted())
        .collect::<IndexSet<_>>();
    assert_eq!(pages, expected);
    assert_latest_publication_has_no_retirements(&world);
    let after = inspect(&world, &victim, VICTIM_TERM)?;
    let provider = world.provider()?.as_ref();
    assert_eq!(
        provider
            .indexed_state()?
            .into_keys()
            .collect::<IndexSet<_>>(),
        expected
    );
    assert_reclaimed(&after, &victim);
    assert_eq!(after.raw.as_ref(), Some(&baseline.victim_state));
    assert_search(provider, VICTIM_TERM, 1)?;
    assert_surviving_searches(provider)?;
    assert_eq!(fs::read(world.victim_path())?, baseline.victim_bytes);
    assert!(!world.id_map()?.retired_unbound_ids()?.contains(&victim));
    world.close()
}

#[test]
fn force_retire_present_changed_victim_is_reclaimed_by_offline_cli_reindex()
-> Result<(), CommandFixtureError> {
    let mut world = SearchRetirementWorld::new()?;
    let victim = rooted_victim(&world);
    let baseline = warm(&world)?;
    let changed_bytes = world.page_bytes(world.victim_id, "Victim changed", CHANGED_TERM);
    let changed_hash = world.content_hash(&changed_bytes);

    world.with_stores_closed(|world| {
        retire_and_inspect(world, &victim, &baseline.victim_state)?;
        let mut file = fs::File::create(world.victim_path())?;
        file.write_all(&changed_bytes).and(close_file(file))?;
        let before_reindex = inspect(world, &victim, VICTIM_TERM)?;
        assert_eq!(before_reindex.raw.as_ref(), Some(&baseline.victim_state));
        assert_eq!(before_reindex.term_hits, 1);

        assert_reindex(
            world,
            "reindex: rebuilt the search index for 5 page(s) across 2 roots: docs (2), handbook (3)\n",
        )
    })?;

    let mut expected = expected_keys(&world);
    expected.insert(victim.clone());
    let provider = world.provider()?.as_ref();
    assert_eq!(
        provider
            .indexed_state()?
            .into_keys()
            .collect::<IndexSet<_>>(),
        expected
    );
    let after = inspect(&world, &victim, CHANGED_TERM)?;
    assert_reclaimed(&after, &victim);
    let raw = after
        .raw
        .as_ref()
        .expect("reclaimed victim has a search row");
    assert_eq!(raw.content_hash, changed_hash);
    assert_eq!(raw.path.value(), "victim.md");
    assert_search(provider, VICTIM_TERM, 0)?;
    assert_search(provider, CHANGED_TERM, 1)?;
    assert!(!world.id_map()?.retired_unbound_ids()?.contains(&victim));
    world.close()
}

fn rooted_victim(world: &SearchRetirementWorld) -> RootedPageId {
    RootedPageId {
        root: RootName::PRIMARY,
        id: world.victim_id,
    }
}

fn retire_and_inspect(
    world: &SearchRetirementWorld,
    victim: &RootedPageId,
    old: &PageSearchState,
) -> Result<(), CommandFixtureError> {
    let config = world.command_config(None)?;
    let output = CommandOutputFixture::default();
    assert_eq!(
        AdminCommand::run(
            &[
                "force-retire".into(),
                "docs".into(),
                world.victim_id.value().into()
            ],
            &config,
            &output.output,
            || Ok(Some(config.clone())),
            DatabaseFactory::create_driver,
        )?,
        0
    );
    assert_eq!(output.stdout(), force_retire_output(world));
    inspect(world, victim, VICTIM_TERM)?.assert_retired(victim, old);
    Ok(())
}

fn assert_reindex(world: &SearchRetirementWorld, summary: &str) -> Result<(), CommandFixtureError> {
    let output = CommandOutputFixture::default();
    assert_eq!(
        ReindexCommand::run(&[], &world.command_config(None)?, &output.output)?,
        0
    );
    assert_eq!(output.stdout(), summary);
    Ok(())
}

fn assert_latest_publication_has_no_retirements(world: &SearchRetirementWorld) {
    let publications = world.publication_retirements();
    assert!(publications.last().unwrap().is_empty());
}

fn assert_absent_after_recovery(
    world: &SearchRetirementWorld,
    victim: &RootedPageId,
    expected: &IndexSet<RootedPageId>,
) -> Result<(), CommandFixtureError> {
    let provider = world.provider()?.as_ref();
    let indexed = provider.indexed_state()?;
    assert_eq!(&indexed.keys().cloned().collect::<IndexSet<_>>(), expected);
    assert!(!indexed.contains_key(victim));
    assert_search(provider, VICTIM_TERM, 0)?;
    assert_surviving_searches(provider)?;
    let id_map = world.id_map()?;
    assert!(id_map.binding_in_root(&victim.root, victim.id)?.is_none());
    assert!(id_map.retired_at(&victim.root, victim.id)?.is_some());
    Ok(())
}

fn assert_surviving_searches(provider: &dyn SearchProvider) -> Result<(), StoreError> {
    for term in [
        MAIN_ANCHOR_TERM,
        HANDBOOK_ANCHOR_TERM,
        HANDBOOK_VICTIM_TERM,
        HANDBOOK_CONTROL_TERM,
    ] {
        assert_search(provider, term, 1)?;
    }
    Ok(())
}

fn assert_reclaimed(after: &OfflineObservation, victim: &RootedPageId) {
    assert_eq!(after.binding_path.as_deref(), Some("victim.md"));
    assert_eq!(after.tombstone_path, None);
    assert_eq!(after.term_hits, 1);
    assert!(!after.retired_ids.contains(victim));
    assert!(!after.point_retired);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmBaseline {
    pub victim_state: PageSearchState,
    pub victim_bytes: Vec<u8>,
}

pub fn warm(world: &SearchRetirementWorld) -> Result<WarmBaseline, Box<dyn Error + Send + Sync>> {
    world.observe_roots()?;
    let victim = rooted_victim(world);
    let mut expected = expected_keys(world);
    expected.insert(victim.clone());
    let snapshot = world.builder()?.rebuild()?;
    let pages: IndexSet<_> = snapshot.pages().iter().map(|page| page.rooted()).collect();
    assert_eq!(pages, expected);

    let provider = world.provider()?.as_ref();
    let raw = provider.indexed_state()?;
    assert_eq!(raw.keys().cloned().collect::<IndexSet<_>>(), expected);
    let victim_state = raw
        .get(&victim)
        .ok_or("victim missing from warm search index")?
        .clone();
    let victim_bytes = fs::read(world.victim_path())?;
    assert_eq!(victim_state.content_hash, world.content_hash(&victim_bytes));
    assert_eq!(victim_state.path.value(), "victim.md");

    let id_map = world.id_map()?;
    let binding = id_map.binding_in_root(&RootName::PRIMARY, world.victim_id)?;
    assert_eq!(
        binding.map(|row| row.path.path.value()).as_deref(),
        Some("victim.md")
    );
    assert!(
        id_map
            .retired_at(&RootName::PRIMARY, world.victim_id)?
            .is_none()
    );
    assert!(id_map.retired_unbound_ids()?.is_empty());
    assert!(!id_map.is_retired_unbound(&victim)?);
    assert_search(provider, VICTIM_TERM, 1)?;
    assert_surviving_searches(provider)?;
    Ok(WarmBaseline {
        victim_state,
        victim_bytes,
    })
}

pub fn assert_search(
    provider: &dyn SearchProvider,
    term: &str,
    total: i64,
) -> Result<(), StoreError> {
    let result = provider.search(&SearchQuery::new(term.to_owned(), 20, 0))?;
    assert_eq!(result.total, total, "search total for {term}");
    assert_eq!(result.hits.is_empty(), total == 0, "search hits for {term}");
    Ok(())
}

pub fn expected_keys(world: &SearchRetirementWorld) -> IndexSet<RootedPageId> {
    IndexSet::from([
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
    ])
}

pub fn force_retire_output(world: &SearchRetirementWorld) -> String {
    let id = world.victim_id;
    format!(
        "force-retired {id} in root 'docs' (last at victim.md); \
         /p/docs/{id} now answers 410 for a snapshot-absent page. If the file is still present, \
         the next pass reclaims the id at its own (root, path).\n"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineObservation {
    pub binding_path: Option<String>,
    pub tombstone_path: Option<String>,
    pub raw: Option<PageSearchState>,
    pub term_hits: i64,
    pub retired_ids: IndexSet<RootedPageId>,
    pub point_retired: bool,
}

impl OfflineObservation {
    pub fn assert_retired(&self, victim: &RootedPageId, old: &PageSearchState) {
        assert_eq!(self.binding_path, None);
        assert_eq!(self.tombstone_path.as_deref(), Some("victim.md"));
        assert_eq!(self.raw.as_ref(), Some(old));
        assert_eq!(self.term_hits, 1);
        assert!(self.retired_ids.contains(victim));
        assert!(self.point_retired);
    }
}

pub fn inspect(
    world: &SearchRetirementWorld,
    victim: &RootedPageId,
    term: &str,
) -> Result<OfflineObservation, StoreError> {
    let app = Arc::new(DatabaseFactory::create_driver(world.app_database_path())?);
    let result = (|| -> Result<_, StoreError> {
        let id_map = SqlDelightIdMapRepository::new(Arc::clone(&app));
        let search = Arc::new(SearchDb::new(world.search_database_path())?);
        let read = (|| -> Result<_, StoreError> {
            let provider = Fts5SearchProvider::new(Arc::clone(&search));
            Ok(OfflineObservation {
                binding_path: id_map
                    .binding_in_root(&victim.root, victim.id)?
                    .map(|row| row.path.path.value()),
                tombstone_path: id_map
                    .retired_at(&victim.root, victim.id)?
                    .map(|row| row.path.path.value()),
                raw: provider.indexed_state()?.get(victim).cloned(),
                term_hits: provider
                    .search(&SearchQuery::new(term.to_owned(), 20, 0))?
                    .total,
                retired_ids: id_map.retired_unbound_ids()?,
                point_retired: id_map.is_retired_unbound(victim)?,
            })
        })();
        let cleanup = search.close();
        let observed = read?;
        cleanup?;
        Ok(observed)
    })();
    let cleanup = app.close();
    let observed = result?;
    cleanup?;
    Ok(observed)
}
