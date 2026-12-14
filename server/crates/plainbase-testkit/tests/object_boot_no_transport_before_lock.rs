//! Object history selection and boot gating run before transport construction.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use indexmap::IndexMap;
use plainbase_cli::history_module;
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{ServerOpeners, prepare_root_boot_inputs};
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_objectstore::{ObjectContentStore, S3ObjectClient};

// Neither test starts serving, so unrelated object constructions cannot race these process-wide counters.
#[test]
fn object_git_enabled_true_resolving_history_provider_and_calling_gate_check_constructs_zero_object_content_store_s3_object_client()
 {
    let store = ObjectContentStore::<S3ObjectClient>::CONSTRUCTIONS;
    let client = S3ObjectClient::CONSTRUCTIONS;
    let before = (
        store.load(Ordering::Relaxed),
        client.load(Ordering::Relaxed),
    );

    with_temp_data_dir(|data_dir| {
        let config = object_git_enabled_config(data_dir);
        gate_history_before_lock(&config);
    });

    assert_eq!(
        (
            store.load(Ordering::Relaxed),
            client.load(Ordering::Relaxed)
        ),
        before,
        "(ObjectContentStore, S3ObjectClient) constructions changed before the lock"
    );
}

#[test]
fn object_synthesis_main_has_no_local_path_history_provider_resolves_and_gate_checks_without_throwing()
 {
    with_temp_data_dir(|data_dir| {
        // A config copied from LOCAL still has a path. Real OBJECT synthesis must work without one.
        let config = synthesized_object_config(data_dir);
        gate_history_before_lock(&config);
    });
}

fn gate_history_before_lock(config: &PlainbaseConfig) {
    let openers = ServerOpeners::default();
    let inputs = prepare_root_boot_inputs(
        config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .unwrap();
    let history = history_module(&inputs.history);
    history.providers.primary().unwrap().gate_check().unwrap();
}

fn object_git_enabled_config(data_dir: &Path) -> PlainbaseConfig {
    let mut config =
        ConfigLoader::from_env(&data_dir_env(data_dir), &std::env::current_dir().unwrap()).unwrap();
    let object = synthesized_object_config(data_dir);
    config.storage = object.storage;
    config.git = object.git;
    config
}

fn synthesized_object_config(data_dir: &Path) -> PlainbaseConfig {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/object_boot_no_transport_before_lock/object-env.tsv"
    ));
    assert_eq!(fixture.lines().count(), 6);
    let mut env = data_dir_env(data_dir);
    env.extend(fixture.lines().map(|line| {
        let (key, value) = line.split_once('\t').unwrap();
        (key.to_owned(), value.to_owned())
    }));
    ConfigLoader::from_env(&env, &std::env::current_dir().unwrap()).unwrap()
}

fn data_dir_env(data_dir: &Path) -> IndexMap<String, String> {
    IndexMap::from([("DATA_DIR".to_owned(), data_dir.to_str().unwrap().to_owned())])
}

fn with_temp_data_dir(run: impl FnOnce(&Path)) {
    let data_dir = tempfile::Builder::new()
        .prefix("plainbase-object-boot-no-transport")
        .tempdir()
        .unwrap();
    run(data_dir.path());
}
