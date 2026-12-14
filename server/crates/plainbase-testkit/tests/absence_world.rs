use std::error::Error;
use std::fs;
use std::sync::Arc;

use plainbase_domain::content::{StoreRead, TreePath};
use plainbase_domain::repository::{IdMapRepository, RetirementRepository};
use plainbase_domain::root::{BreakCause, RootName, RootedPath, UnavailableCause};
use plainbase_domain::search::SearchProvider;
use plainbase_testkit::{AbsenceBuilderOptions, AbsenceWorld, write_page};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

#[test]
fn restart_keeps_the_checkpoint_and_token_but_discards_observation_authority() -> TestResult {
    let main = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    write_page(main.path(), "gone.md", "# Previously observed\n")?;
    write_page(main.path(), "still.md", "# Still here\n")?;
    let mut world = AbsenceWorld::new(main.path(), extra.path())?;
    let docs = RootName::PRIMARY;
    let missing_path = RootedPath {
        root: docs.clone(),
        path: TreePath::require("gone.md")?,
    };

    world.observe(std::slice::from_ref(&docs))?;
    let builder = world.builder(
        world.local_sources(Arc::new(world.extra_store(extra.path())?))?,
        AbsenceBuilderOptions::default(),
    )?;
    let original = builder.rebuild()?;
    assert_eq!(original.pages().len(), 2);
    let checkpoints = world.checkpoints.load();
    assert_eq!(checkpoints.len(), 2);
    let binding = world
        .id_map
        .find(&missing_path)?
        .expect("published page is bound");
    let token = world.retirements.observation(&docs)?;
    assert!(world.epochs().is_open(&docs)?);
    assert!(world.engine.indexed_state()?.is_empty());
    assert!(builder.rebuild_search_index().is_err());
    drop(builder);

    fs::remove_file(main.path().join("gone.md"))?;
    world.restart();

    assert_eq!(
        world.checkpoints.load(),
        checkpoints,
        "restart lost the published checkpoints"
    );
    assert_eq!(world.retirements.observation(&docs)?, token);
    assert!(!world.epochs().is_open(&docs)?);
    let restarted = world.builder(
        world.local_sources(Arc::new(world.extra_store(extra.path())?))?,
        AbsenceBuilderOptions::default(),
    )?;
    for _ in 0..2 {
        assert_eq!(restarted.rebuild()?.pages().len(), 1);
        assert_eq!(world.checkpoints.load(), checkpoints);
        assert_eq!(world.id_map.find(&missing_path)?, Some(binding.clone()));
        assert!(world.id_map.retired_bindings()?.is_empty());
    }
    assert_eq!(world.retirements.observation(&docs)?, token);
    assert!(!world.epochs().is_open(&docs)?);
    drop(restarted);
    world.close()
}

#[test]
fn watched_delete_retires_the_binding_and_updates_checkpoint_and_supplied_search() -> TestResult {
    let main = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    write_page(main.path(), "home.md", "# Main page\n")?;
    write_page(extra.path(), "gone.md", "# Removable page\n")?;
    write_page(extra.path(), "still.md", "# Remaining page\n")?;
    let world = AbsenceWorld::new(main.path(), extra.path())?;
    let extra_name = RootName::require("extra")?;
    world.observe(std::slice::from_ref(&extra_name))?;
    let builder = world.builder(
        world.local_sources(Arc::new(world.extra_store(extra.path())?))?,
        AbsenceBuilderOptions {
            search_indexer: Some(world.indexer.clone()),
            ..AbsenceBuilderOptions::default()
        },
    )?;
    let published = builder.rebuild()?;
    let gone = published
        .pages()
        .iter()
        .find(|page| page.root == extra_name && page.path.name() == "gone.md")
        .expect("extra's page should be published")
        .rooted();
    assert!(world.checkpoints.load().contains_key(&gone));
    assert!(world.engine.indexed_state()?.contains_key(&gone));

    fs::remove_file(extra.path().join("gone.md"))?;
    assert_eq!(builder.rebuild()?.pages().len(), 2);

    assert!(world.id_map.is_retired_unbound(&gone)?);
    assert!(!world.checkpoints.load().contains_key(&gone));
    assert!(!world.engine.indexed_state()?.contains_key(&gone));
    assert_eq!(builder.rebuild_search_index()?, 2);
    drop(builder);
    world.close()
}

#[test]
fn retained_extra_store_reports_a_tree_swap_to_the_restarted_epoch() -> TestResult {
    let main = tempfile::tempdir()?;
    let parent = tempfile::tempdir()?;
    let extra = parent.path().join("extra");
    write_page(&extra, "original.md", "# Original tree\n")?;
    let mut world = AbsenceWorld::new(main.path(), &extra)?;
    let store = Arc::new(world.extra_store(&extra)?);
    let extra_name = RootName::require("extra")?;
    assert!(store.available()?);

    world.restart();
    world.observe(std::slice::from_ref(&extra_name))?;
    let builder = world.builder(
        world.local_sources(store.clone())?,
        AbsenceBuilderOptions::default(),
    )?;
    builder.rebuild()?;
    assert!(world.epochs().is_open(&extra_name)?);
    let token = world.retirements.observation(&extra_name)?;

    // Retain the old directory so its identity cannot be reused for the new tree.
    fs::rename(&extra, parent.path().join("original"))?;
    write_page(&extra, "replacement.md", "# Replacement tree\n")?;
    assert!(store.available()?);

    assert_eq!(world.reported_breaks(), vec![BreakCause::IdentityRebind]);
    assert_ne!(world.retirements.observation(&extra_name)?, token);
    assert!(!world.epochs().is_open(&extra_name)?);
    assert!(store.available()?);
    assert_eq!(world.reported_breaks(), vec![BreakCause::IdentityRebind]);

    fs::rename(&extra, parent.path().join("replacement"))?;
    assert!(matches!(
        store.read_classified(&TreePath::require("replacement.md")?)?,
        StoreRead::RootDown
    ));
    assert_eq!(
        world.availability.current().unavailable()[&extra_name].cause,
        UnavailableCause::Vanished
    );
    drop(builder);
    world.close()
}
