//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/SearchRetirementLifecycleNativeTest.kt`.
//!
//! Restore the older search image after successful cleanup so the second real command proves
//! recovery from stale derived state.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::cli::{AdminCommand, ReindexCommand};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, StoreError};
use plainbase_domain::root::{RootName, RootedPageId, RootedPath};
use plainbase_domain::search::{PageSearchState, SearchProvider, SearchQuery};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use plainbase_testkit::write_page;

#[path = "support/command.rs"]
pub mod command;
use command::{CommandFixtureError, CommandOutputFixture};

const VICTIM_ID: &str = "01900000-0000-7000-8000-000000000301";
const ANCHOR_ID: &str = "01900000-0000-7000-8000-000000000302";
const VICTIM_TERM: &str = "native-lifecycle-victim-term";
const ANCHOR_TERM: &str = "native-lifecycle-anchor-term";
const VICTIM_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_retirement_lifecycle_native/victim.md"
));
const ANCHOR_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_retirement_lifecycle_native/anchor.md"
));

#[derive(Debug)]
struct Corpus {
    victim: RootedPageId,
    anchor: RootedPageId,
    victim_path: RootedPath,
    anchor_path: RootedPath,
}

type SearchStates = IndexMap<RootedPageId, PageSearchState>;

#[test]
fn offline_reindex_after_force_retire_removes_stale_victim_while_preserving_app_authority()
-> Result<(), CommandFixtureError> {
    let data = tempfile::Builder::new()
        .prefix("pb-native-search-retirement-lifecycle")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let content = data.path().join("content");
    fs::create_dir(&content)?;
    let config = PlainbaseConfig::new(content, data.path().to_owned(), "127.0.0.1".into(), 0);
    let root = RootName::PRIMARY;
    let corpus = Corpus {
        victim: RootedPageId {
            root: root.clone(),
            id: PageId::require(VICTIM_ID)?,
        },
        anchor: RootedPageId {
            root: root.clone(),
            id: PageId::require(ANCHOR_ID)?,
        },
        victim_path: RootedPath {
            root: root.clone(),
            path: TreePath::require("victim.md")?,
        },
        anchor_path: RootedPath {
            root: root.clone(),
            path: TreePath::require("anchor.md")?,
        },
    };
    let search_path = config.search_database_path();
    let backup_path = data.path().join("search-before-retirement.db");
    let pages = [
        (&corpus.victim_path.path, VICTIM_PAGE),
        (&corpus.anchor_path.path, ANCHOR_PAGE),
    ];
    assert_eq!(pages.len(), 2);
    for (path, bytes) in pages {
        write_page(&config.content_dir, &path.value(), bytes)?;
    }

    assert_reindex(&config, 2)?;
    let initial = read_search(&config, |provider| {
        let states = provider.indexed_state()?;
        assert_eq!(
            states.keys().cloned().collect::<IndexSet<_>>(),
            IndexSet::from([corpus.victim.clone(), corpus.anchor.clone()])
        );
        assert_term(provider, VICTIM_TERM, 1)?;
        assert_term(provider, ANCHOR_TERM, 1)?;
        Ok(states)
    })?;
    assert_eq!(initial[&corpus.victim].path, corpus.victim_path.path);
    assert_eq!(initial[&corpus.anchor].path, corpus.anchor_path.path);

    clear_empty_search_sidecars(&search_path)?;
    fs::copy(&search_path, &backup_path)?;

    fs::remove_file(config.content_dir.join(corpus.victim_path.path.value()))?;
    let output = CommandOutputFixture::default();
    assert_eq!(
        AdminCommand::run(
            &["force-retire".into(), root.value().into(), VICTIM_ID.into()],
            &config,
            &output.output,
            || Ok(Some(config.clone())),
            DatabaseFactory::create_driver,
        )?,
        0
    );
    let root_name = root.value();
    let victim_path = corpus.victim_path.path.value();
    assert_eq!(
        output.stdout(),
        format!(
            "force-retired {VICTIM_ID} in root '{root_name}' (last at {victim_path}); \
         /p/{root_name}/{VICTIM_ID} now answers 410 for a snapshot-absent page. \
         If the file is still present, the next pass reclaims the id at its own (root, path).\n"
        )
    );
    read_authority_and_stale_engine(&config, &corpus, &initial)?;

    assert_reindex(&config, 1)?;
    read_clean_search_and_authority(&config, &corpus, &initial)?;

    clear_empty_search_sidecars(&search_path)?;
    assert!(
        remove_if_exists(&search_path)?,
        "the current search.db must exist before restoring the older image"
    );
    fs::copy(&backup_path, &search_path)?;
    read_restored_stale_search_and_authority(&config, &corpus, &initial)?;

    assert_reindex(&config, 1)?;
    read_clean_search_and_authority(&config, &corpus, &initial)?;
    data.close()?;
    Ok(())
}

fn assert_reindex(config: &PlainbaseConfig, pages: usize) -> Result<(), CommandFixtureError> {
    let output = CommandOutputFixture::default();
    assert_eq!(ReindexCommand::run(&[], config, &output.output)?, 0);
    assert_eq!(
        output.stdout(),
        format!(
            "reindex: rebuilt the search index for {pages} page(s) under {}\n",
            config.content_dir.display()
        )
    );
    Ok(())
}

fn read_authority_and_stale_engine(
    config: &PlainbaseConfig,
    corpus: &Corpus,
    initial: &SearchStates,
) -> Result<(), StoreError> {
    let root = &RootName::PRIMARY;
    with_authority(config, |id_map| {
        assert!(id_map.binding_in_root(root, corpus.victim.id)?.is_none());
        assert_eq!(
            id_map
                .retired_at(root, corpus.victim.id)?
                .map(|row| row.path),
            Some(corpus.victim_path.clone())
        );
        assert_eq!(
            id_map.retired_unbound_ids()?,
            IndexSet::from([corpus.victim.clone()])
        );
        assert!(id_map.is_retired_unbound(&corpus.victim)?);
        assert_eq!(
            id_map
                .binding_in_root(root, corpus.anchor.id)?
                .map(|row| row.path),
            Some(corpus.anchor_path.clone())
        );
        assert!(id_map.retired_at(root, corpus.anchor.id)?.is_none());
        Ok(())
    })?;
    read_search(config, |provider| {
        let states = provider.indexed_state()?;
        assert_eq!(
            states.keys().collect::<IndexSet<_>>(),
            initial.keys().collect::<IndexSet<_>>()
        );
        assert_eq!(states[&corpus.victim], initial[&corpus.victim]);
        assert_eq!(states[&corpus.anchor], initial[&corpus.anchor]);
        assert_term(provider, VICTIM_TERM, 1)?;
        assert_term(provider, ANCHOR_TERM, 1)
    })
}

fn read_clean_search_and_authority(
    config: &PlainbaseConfig,
    corpus: &Corpus,
    initial: &SearchStates,
) -> Result<(), StoreError> {
    let root = &RootName::PRIMARY;
    with_authority(config, |id_map| {
        assert!(id_map.binding_in_root(root, corpus.victim.id)?.is_none());
        assert_eq!(
            id_map
                .retired_at(root, corpus.victim.id)?
                .map(|row| row.path),
            Some(corpus.victim_path.clone())
        );
        assert_eq!(
            id_map.retired_unbound_ids()?,
            IndexSet::from([corpus.victim.clone()])
        );
        assert!(id_map.is_retired_unbound(&corpus.victim)?);
        assert_eq!(
            id_map
                .binding_in_root(root, corpus.anchor.id)?
                .map(|row| row.path.path),
            Some(corpus.anchor_path.path.clone())
        );
        assert!(id_map.retired_at(root, corpus.anchor.id)?.is_none());
        Ok(())
    })?;
    read_search(config, |provider| {
        let states = provider.indexed_state()?;
        assert_eq!(
            states.keys().collect::<IndexSet<_>>(),
            IndexSet::from([&corpus.anchor])
        );
        assert_eq!(states[&corpus.anchor], initial[&corpus.anchor]);
        assert_term(provider, VICTIM_TERM, 0)?;
        assert_term(provider, ANCHOR_TERM, 1)
    })
}

fn read_restored_stale_search_and_authority(
    config: &PlainbaseConfig,
    corpus: &Corpus,
    initial: &SearchStates,
) -> Result<(), StoreError> {
    let root = &RootName::PRIMARY;
    with_authority(config, |id_map| {
        assert!(id_map.binding_in_root(root, corpus.victim.id)?.is_none());
        assert_eq!(
            id_map
                .retired_at(root, corpus.victim.id)?
                .map(|row| row.path.path),
            Some(corpus.victim_path.path.clone())
        );
        assert_eq!(
            id_map.retired_unbound_ids()?,
            IndexSet::from([corpus.victim.clone()])
        );
        assert_eq!(
            id_map
                .binding_in_root(root, corpus.anchor.id)?
                .map(|row| row.path.path),
            Some(corpus.anchor_path.path.clone())
        );
        Ok(())
    })?;
    read_search(config, |provider| {
        let states = provider.indexed_state()?;
        assert_eq!(
            states.keys().collect::<IndexSet<_>>(),
            IndexSet::from([&corpus.victim, &corpus.anchor])
        );
        assert_eq!(states[&corpus.victim], initial[&corpus.victim]);
        assert_eq!(states[&corpus.anchor], initial[&corpus.anchor]);
        assert_term(provider, VICTIM_TERM, 1)?;
        assert_term(provider, ANCHOR_TERM, 1)
    })
}

fn read_search<T>(
    config: &PlainbaseConfig,
    read: impl FnOnce(&Fts5SearchProvider) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let database = Arc::new(SearchDb::new(&config.search_database_path())?);
    let result = read(&Fts5SearchProvider::new(Arc::clone(&database)));
    let close = database.close();
    let value = result?;
    close?;
    Ok(value)
}

fn with_authority<T>(
    config: &PlainbaseConfig,
    read: impl FnOnce(&SqlDelightIdMapRepository) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let database = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
    let result = read(&SqlDelightIdMapRepository::new(Arc::clone(&database)));
    let close = database.close();
    let value = result?;
    close?;
    Ok(value)
}

fn assert_term(provider: &Fts5SearchProvider, term: &str, total: i64) -> Result<(), StoreError> {
    let result = provider.search(&SearchQuery::new(term.into(), 20, 0))?;
    assert_eq!(result.total, total);
    assert_eq!(result.hits.is_empty(), total == 0);
    Ok(())
}

fn clear_empty_search_sidecars(search_path: &Path) -> io::Result<()> {
    let wal = search_path.with_extension("db-wal");
    // An uncheckpointed WAL would make the saved main file an incomplete search generation.
    match fs::metadata(&wal) {
        Ok(metadata) => assert_eq!(
            metadata.len(),
            0,
            "refusing to replace search.db with non-empty search.db-wal ({} bytes)",
            metadata.len()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    remove_if_exists(&wal)?;
    remove_if_exists(&search_path.with_extension("db-shm"))?;
    Ok(())
}

fn remove_if_exists(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
