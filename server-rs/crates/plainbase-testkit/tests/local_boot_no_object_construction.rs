//! Boot resolves content and history without opening stores for the unselected backend.

use std::fs;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{RootBootInputs, ServerOpeners, prepare_root_boot_inputs};
use plainbase_cli::{
    ContentModule, content_module, history_module, repository_module, security_module,
};
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_domain::root::RootName;
use plainbase_fs::{DataDirLock, Marker};
use plainbase_lifecycle::ServerResources;
use plainbase_objectstore::{ObjectContentStore, S3ObjectClient};

// OBJECT boot increments these process-wide counters, so it cannot run during the LOCAL delta.
static CONSTRUCTION_TESTS: Mutex<()> = Mutex::new(());

fn temp_data_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("plainbase-boot-construction")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap()
}

fn data_dir_env(data_dir: &Path) -> IndexMap<String, String> {
    IndexMap::from([("DATA_DIR".to_owned(), data_dir.to_str().unwrap().to_owned())])
}

fn resolve_content_and_history(
    config: &PlainbaseConfig,
    openers: &ServerOpeners,
) -> (RootBootInputs, ContentModule) {
    let inputs = prepare_root_boot_inputs(
        config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .unwrap();
    let _lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)
        .unwrap()
        .unwrap();
    let mut owner = ServerResources::new();
    let resolved = (|| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
        let repositories = repository_module(config, &mut owner)?;
        let _security = security_module(Arc::clone(&repositories.api_tokens));
        let content = content_module(
            config,
            &inputs,
            repositories.content_repositories(),
            &*openers.open_object,
            &mut owner,
        )?;
        let history = history_module(&inputs.history);
        Ok((content, Arc::clone(history.providers.primary()?)))
    })();
    let report = owner.shutdown();
    let (content, history) = resolved.unwrap();
    assert!(report.is_clean(), "{:?}", report.failures());
    // Serving must resolve the prepared history provider along with the content store.
    assert!(Arc::ptr_eq(
        &history,
        &inputs.history.by_root[&RootName::PRIMARY].provider()
    ));
    (inputs, content)
}

#[test]
fn local_boot_resolves_content_store_history_provider_without_constructing_object_content_store_or_s3_object_client()
 {
    let _serial = CONSTRUCTION_TESTS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let stores = ObjectContentStore::<S3ObjectClient>::CONSTRUCTIONS;
    let clients = S3ObjectClient::CONSTRUCTIONS;
    let stores_before = stores.load(Ordering::Relaxed);
    let clients_before = clients.load(Ordering::Relaxed);

    let base = temp_data_dir();
    let content_dir = base.path().join("content");
    fs::create_dir(&content_dir).unwrap();
    let mut env = data_dir_env(&base.path().join("state"));
    env.insert(
        "CONTENT_DIR".to_owned(),
        content_dir.to_str().unwrap().to_owned(),
    );
    let config = ConfigLoader::from_env(&env, base.path()).unwrap();
    let (inputs, content) = resolve_content_and_history(&config, &ServerOpeners::new());

    let primary = content.stores.get(&RootName::PRIMARY).unwrap();
    let prepared = &inputs.local_stores[&RootName::PRIMARY];
    assert!(ptr::addr_eq(Arc::as_ptr(primary), Arc::as_ptr(prepared)));
    assert_eq!(stores.load(Ordering::Relaxed), stores_before);
    assert_eq!(clients.load(Ordering::Relaxed), clients_before);
}

#[test]
fn object_boot_resolves_content_store_history_provider_without_constructing_the_content_dir_local_content_store()
 {
    let _serial = CONSTRUCTION_TESTS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let base = temp_data_dir();
    let env = data_dir_env(base.path());
    let mut config = ConfigLoader::from_env(&env, base.path()).unwrap();
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/local_boot_no_object_construction/object-env.tsv"
    ));
    assert_eq!(fixture.lines().count(), 5);
    let mut object_env = env;
    object_env.extend(fixture.lines().map(|line| {
        let (key, value) = line.split_once('\t').unwrap();
        (key.to_owned(), value.to_owned())
    }));
    // Keep the environment-loaded topology and change only the storage configuration.
    config.storage = ConfigLoader::from_env(&object_env, base.path())
        .unwrap()
        .storage;

    let mut openers = ServerOpeners::new();
    let open_local = Arc::clone(&openers.open_local);
    let local_opens = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&local_opens);
    // The object factory builds its own mirror. This opener counts only configured local roots.
    openers.open_local = Arc::new(move |inputs| {
        observed.fetch_add(1, Ordering::Relaxed);
        open_local(inputs)
    });
    let (_, content) = resolve_content_and_history(&config, &openers);

    let primary = content.stores.get(&RootName::PRIMARY).unwrap();
    let object = &content.object.unwrap().store;
    assert!(ptr::addr_eq(Arc::as_ptr(primary), Arc::as_ptr(object)));
    assert_eq!(local_opens.load(Ordering::Relaxed), 0);
}
