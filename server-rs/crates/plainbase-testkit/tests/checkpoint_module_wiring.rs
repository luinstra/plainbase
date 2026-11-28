//! Port of `frameworks/koin/CheckpointModuleWiringTest.kt`.
//!
//! The production graph must register the search and checkpoint listeners. A rebuild without the
//! checkpoint listener looks successful but loses the URL history used to alias moves made while stopped.

use std::error::Error;
use std::fs::{self, File};
use std::io::Write as _;
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{
    IndexRuntimeInputs, ObservedIndexInputs, ServerOpeners, prepare_root_boot_inputs,
};
use plainbase_cli::{
    checkpoint_module, content_module, history_module, index_module, index_support,
    repository_module, search_module,
};
use plainbase_config::ConfigLoader;
use plainbase_domain::root::RootName;
use plainbase_fs::close_file;
use plainbase_lifecycle::ServerResources;

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/checkpoint_module_wiring/docs/widget.md"
));

#[test]
fn the_serve_module_graph_collects_both_publication_listeners_a_rebuild_persists_the_checkpoint() {
    let tree = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let root = tree.path().join("content");
    let data = tree.path().join("data");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::create_dir(&data).unwrap();
    assert_eq!(PAGE.matches("# Widget Catalog\n").count(), 1);
    let mut page = File::create(root.join("docs/widget.md")).unwrap();
    page.write_all(PAGE.as_bytes())
        .and(close_file(page))
        .unwrap();
    let env = IndexMap::from([
        ("CONTENT_DIR".to_owned(), root.to_str().unwrap().to_owned()),
        ("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned()),
    ]);
    let config = ConfigLoader::from_env(&env, tree.path()).unwrap();
    let openers = ServerOpeners::new();
    let boot = prepare_root_boot_inputs(
        &config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .unwrap();
    let mut owner = ServerResources::new();
    let rebuilt = (|| -> Result<_, Box<dyn Error + Send + Sync>> {
        let repositories = repository_module(&config, &mut owner)?;
        let content_repositories = repositories.content_repositories();
        // Content composition arms the prepared store signals against this graph's observation epoch.
        let content = content_module(
            &config,
            &boot,
            content_repositories,
            &*openers.open_object,
            &mut owner,
        )?;
        let history = history_module(&boot.history);
        let search = search_module(
            &config,
            &mut owner,
            Arc::clone(&content_repositories.id_map),
            boot.policies.clone(),
        )?;
        let index = index_module(
            IndexRuntimeInputs {
                registry: Arc::new(boot.registry),
                policies: boot.policies,
                stores: content.stores,
                support: index_support(content_repositories)?,
                retirements: Arc::clone(&content_repositories.retirements),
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
            Some(checkpoint_module(Arc::clone(
                &content_repositories.checkpoints,
            ))),
            None,
        )?;
        assert_eq!(index.builder.publication_listener_count_for_tests(), 2);
        let snapshot = index.builder.rebuild()?;
        let checkpoints = content_repositories.checkpoints.load();
        Ok((snapshot, checkpoints))
    })();
    let shutdown = owner.shutdown();
    let (snapshot, checkpoints) = rebuilt.unwrap();
    assert!(shutdown.is_clean(), "{:?}", shutdown.failures());
    let expected: IndexMap<_, _> = snapshot
        .pages()
        .iter()
        .map(|page| (page.rooted(), page.url_path.clone()))
        .collect();
    assert_eq!(checkpoints, expected);
}
