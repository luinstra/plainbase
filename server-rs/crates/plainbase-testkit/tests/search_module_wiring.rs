//! Port of `server/src/test/kotlin/com/plainbase/frameworks/koin/SearchModuleWiringTest.kt`.
//!
//! The production index collects the search publication listener so a rebuild synchronizes
//! the search engine without the caller invoking the indexer separately.

use std::any::TypeId;
use std::error::Error;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{
    ContentRepositories, IndexRuntimeInputs, ObservedIndexInputs, ServerOpeners,
    prepare_root_boot_inputs,
};
use plainbase_cli::{
    SearchModule, checkpoint_module, content_module, history_module, index_module, index_support,
    repository_module, search_module,
};
use plainbase_config::ConfigLoader;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::Supersession;
use plainbase_domain::root::{RootAvailability, RootName, RootedPath};
use plainbase_domain::search::SearchQuery;
use plainbase_domain::service::SearchIndexError;
use plainbase_fs::LocalContentStore;
use plainbase_guard::ObservedIndexRuntime;
use plainbase_lifecycle::ServerResources;
use plainbase_store::search::Fts5SearchProvider;
use plainbase_testkit::write_page;

type TestError = Box<dyn Error + Send + Sync>;

const SYNC_WIDGET: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_module_wiring/sync/widget.md"
));
const RETIREMENT_WIDGET: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_module_wiring/retirement/widget.md"
));
const RETIREMENT_CONTROL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_module_wiring/retirement/control.md"
));
const ORIGINAL_WIDGET: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_module_wiring/rebind/original/widget.md"
));
const REPLACEMENT_WIDGET: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search_module_wiring/rebind/replacement/widget.md"
));

#[test]
fn rebuild_through_the_production_wiring_syncs_the_search_engine_via_the_publication_listener()
-> Result<(), TestError> {
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let data = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let pages = [("docs/widget.md", SYNC_WIDGET)];
    assert_eq!(pages.len(), 1);
    for (path, bytes) in pages {
        write_page(root.path(), path, bytes)?;
    }

    with_search_graph(root.path(), data.path(), false, |_, _, _, search, index| {
        assert_eq!(index.builder.publication_listener_count_for_tests(), 1);
        assert_eq!(
            search.provider.concrete_type_id_for_tests(),
            TypeId::of::<Fts5SearchProvider>()
        );
        index.builder.rebuild()?;
        let results = search
            .provider
            .search(&SearchQuery::new("sprockets".into(), 10, 0))?;
        assert_eq!(results.total, 1);
        Ok(())
    })
}

#[test]
fn production_search_only_rebuild_uses_shared_durable_retirement_authority_and_leaves_checkpoints_unchanged()
-> Result<(), TestError> {
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let data = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let pages = [
        ("docs/widget.md", RETIREMENT_WIDGET),
        ("docs/control.md", RETIREMENT_CONTROL),
    ];
    assert_eq!(pages.len(), 2);
    for (path, bytes) in pages {
        write_page(root.path(), path, bytes)?;
    }

    with_search_graph(
        root.path(),
        data.path(),
        true,
        |_, _, repositories, search, index| {
            assert_eq!(index.builder.publication_listener_count_for_tests(), 2);
            let before = index.builder.rebuild()?;
            let find_page = |path| {
                let mut matches = before
                    .pages()
                    .iter()
                    .filter(|page| page.path.value() == path);
                let page = matches.next().expect("seeded page is indexed");
                assert!(matches.next().is_none(), "indexed page path occurs twice");
                page
            };
            let victim = find_page("docs/widget.md");
            let control = find_page("docs/control.md");
            let root = RootName::PRIMARY;
            let old_rooted_path = RootedPath {
                root: root.clone(),
                path: victim.path.clone(),
            };
            let checkpoints_before = repositories.checkpoints.load();
            let replacement_id = PageId::require("01900000-0000-7000-8000-000000000201")?;

            repositories.id_map.bind(
                &old_rooted_path,
                replacement_id,
                true,
                &Supersession::none(),
            )?;
            assert!(
                repositories
                    .id_map
                    .binding_in_root(&root, victim.id)?
                    .is_none()
            );
            let retired = repositories
                .id_map
                .retired_at(&root, victim.id)?
                .expect("displaced id is retired");
            assert_eq!(retired.path, old_rooted_path);

            assert_eq!(index.builder.rebuild_search_index()?, 1);
            assert!(Arc::ptr_eq(&index.builder.current(), &before));
            let indexed = search.provider.indexed_state()?;
            let rooted_control = control.rooted();
            assert_eq!(
                indexed.keys().cloned().collect::<IndexSet<_>>(),
                IndexSet::from([rooted_control.clone()])
            );
            let control_state = indexed
                .get(&rooted_control)
                .expect("control remains in search");
            assert_eq!(control_state.content_hash, control.content_hash);
            assert_eq!(control_state.path, control.path);
            assert_eq!(
                search
                    .provider
                    .search(&SearchQuery::new("retirement control term".into(), 10, 0))?
                    .total,
                1
            );
            assert_eq!(
                search
                    .provider
                    .search(&SearchQuery::new("retirement wiring term".into(), 10, 0))?
                    .total,
                0
            );
            assert_eq!(repositories.checkpoints.load(), checkpoints_before);
            assert!(matches!(
                search.indexer.sync_page(victim, &[]),
                Err(SearchIndexError::RetiredOrUnbound { .. })
            ));
            Ok(())
        },
    )
}

#[test]
fn a_prepared_local_rebind_reaches_the_real_graph_epoch_before_a_later_rebuild()
-> Result<(), TestError> {
    let base = tempfile::Builder::new()
        .prefix("plainbase-search-rebind")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let original = base.path().join("content");
    let replacement = base.path().join("replacement");
    let data = base.path().join("data");
    let retained = base.path().join("content-retained");
    fs::create_dir(&original)?;
    fs::create_dir(&replacement)?;
    fs::create_dir(&data)?;
    let pages = [
        (&original, ORIGINAL_WIDGET),
        (&replacement, REPLACEMENT_WIDGET),
    ];
    assert_eq!(pages.len(), 2);
    for (root, bytes) in pages {
        write_page(root, "docs/widget.md", bytes)?;
    }

    with_search_graph(
        &original,
        &data,
        false,
        |store, availability, repositories, _, index| {
            index.builder.rebuild()?;
            let root = RootName::PRIMARY;
            let before = repositories.retirements.observation(&root)?;
            let original_key = file_key(&original)?;

            // Retain the old directory so its identity cannot be reused by the replacement.
            fs::rename(&original, &retained)?;
            fs::rename(&replacement, &original)?;
            assert_ne!(original_key, file_key(&original)?);

            // A prepared-store probe must publish the break before another rebuild has a chance to see it.
            assert!(store.available()?);
            assert_eq!(repositories.retirements.observation(&root)?, before.next());
            assert!(Arc::ptr_eq(&index.availability, availability));
            assert!(availability.current().is_available(&root));
            Ok(())
        },
    )
}

fn with_search_graph(
    root: &Path,
    data: &Path,
    checkpoint: bool,
    run: impl FnOnce(
        &LocalContentStore,
        &Arc<RootAvailability>,
        &ContentRepositories,
        &SearchModule,
        &ObservedIndexRuntime,
    ) -> Result<(), TestError>,
) -> Result<(), TestError> {
    let environment = IndexMap::from([
        (
            "CONTENT_DIR".into(),
            root.to_str().ok_or("fixture path must be UTF-8")?.into(),
        ),
        (
            "DATA_DIR".into(),
            data.to_str().ok_or("fixture path must be UTF-8")?.into(),
        ),
    ]);
    let config = ConfigLoader::from_env(&environment, root)?;
    let openers = ServerOpeners::new();
    let boot = prepare_root_boot_inputs(
        &config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )?;
    let mut owner = ServerResources::new();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let repositories = repository_module(&config, &mut owner)?;
        let repositories = repositories.content_repositories();
        // Production content composition arms the prepared signals against this graph's observation epoch.
        let content = content_module(
            &config,
            &boot,
            repositories,
            &*openers.open_object,
            &mut owner,
        )?;
        let history = history_module(&boot.history);
        let search = search_module(
            &config,
            &mut owner,
            Arc::clone(&repositories.id_map),
            boot.policies.clone(),
        )?;
        let index = index_module(
            IndexRuntimeInputs {
                registry: Arc::new(boot.registry),
                policies: boot.policies,
                stores: content.stores,
                support: index_support(repositories)?,
                retirements: Arc::clone(&repositories.retirements),
                search_indexer: Some(Arc::clone(&search.indexer)),
            },
            ObservedIndexInputs {
                histories: IndexMap::from([(
                    RootName::PRIMARY,
                    Arc::clone(history.providers.primary()?),
                )]),
                availability: content.availability,
                convergence: content.convergence,
                limbo: content.limbo,
                epochs: content.epoch,
                bindings: content.binding_latch,
                listeners: Vec::new(),
                page_listeners: Vec::new(),
            },
            checkpoint.then(|| checkpoint_module(Arc::clone(&repositories.checkpoints))),
            None,
        )?;
        run(
            &boot.local_stores[&RootName::PRIMARY],
            &boot.availability,
            repositories,
            &search,
            &index,
        )
    }));
    let report = owner.shutdown();
    match result {
        Ok(result) => result?,
        Err(panic) => resume_unwind(panic),
    }
    if !report.is_clean() {
        return Err(format!("search module cleanup failed: {:?}", report.failures()).into());
    }
    Ok(())
}

/// Identify the directory itself, so a replacement at the same path has a different key.
pub fn file_key(path: &Path) -> io::Result<(u64, u64)> {
    let metadata = fs::metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}
