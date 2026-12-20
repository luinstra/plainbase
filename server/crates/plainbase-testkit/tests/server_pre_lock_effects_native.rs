//! Server startup keeps database and application side effects behind the data lock.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_cli::cli::{CommandOutput, CommandOutputError, WriteIntent};
use plainbase_cli::lifecycle::ServerRunControl;
use plainbase_cli::runtime::ServerOpeners;
use plainbase_cli::{exit_code, run_server};
use plainbase_config::{ConfigLoader, PlainbaseConfig};
use plainbase_domain::repository::StoreError;
use plainbase_fs::{DataDirLock, LocalContentStore, Marker, RootFileKey};
use plainbase_objectstore::{ObjectContentStore, S3ObjectClient};
use plainbase_store::search::SearchDb;
use plainbase_testkit::write_page;
use rusqlite::{Connection, OpenFlags};
use rustix::fs::{CWD, RenameFlags, renameat_with};

use support::child::{FixtureWorkers, IN_PROCESS_RUN_DEADLINE, run_server_bounded};
use support::command::{CommandFixtureError, Stage0cParentDeadline};
use support::fake_watch::with_fake_watches;

pub mod support;

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects_native/page.md"
));
const ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects/original.md"
));
const REPLACEMENT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects/replacement.md"
));
const V17_SQL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects/v17.sql"
));
const MIRROR_SENTINEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_pre_lock_effects_native/sentinel.md"
));

#[test]
fn object_absent_database_stays_untouched_under_a_held_lock() -> Result<(), CommandFixtureError> {
    with_native_fixture("object-absent", |content, data| {
        let mirror = data.join("mirror");
        write_page(&mirror, "sentinel.md", MIRROR_SENTINEL)?;
        let mirror_before = native_tree_snapshot(&mirror)?;
        let constructions_before = object_constructions();
        let stats = Arc::new(NativeOpenStats::default());
        let lock = DataDirLock::try_acquire(data, Marker::DataDir)?.expect("fixture lock");
        let config = native_object_config(content, data)?;
        let outcome = run_server(
            &config,
            &NativePreLockOutput,
            &with_fake_watches(native_openers(&stats)),
            native_control(data, &stats),
        );

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        assert_no_app_openers(&stats);
        assert_eq!(object_constructions(), constructions_before);
        assert!(!data.join("plainbase.db").exists());
        native_assert_byte_maps_equal(&mirror_before, &native_tree_snapshot(&mirror)?);
        lock.release()?;
        Ok(())
    })
}

#[test]
fn object_prior_schema_stays_untouched_under_a_held_lock() -> Result<(), CommandFixtureError> {
    with_native_fixture("object-prior", |content, data| {
        let app_db = data.join("plainbase.db");
        native_seed_v17(&app_db)?;
        native_seed_search(&data.join("search.db"))?;
        let app_before = native_file_family(data, "plainbase.db")?;
        let search_before = native_file_family(data, "search.db")?;
        let schema_before = native_v17_signature(&app_db)?;
        let mirror = data.join("mirror");
        write_page(&mirror, "sentinel.md", MIRROR_SENTINEL)?;
        let mirror_before = native_tree_snapshot(&mirror)?;
        let constructions_before = object_constructions();
        let stats = Arc::new(NativeOpenStats::default());
        let lock = DataDirLock::try_acquire(data, Marker::DataDir)?.expect("fixture lock");
        let config = native_object_config(content, data)?;
        let outcome = run_server(
            &config,
            &NativePreLockOutput,
            &with_fake_watches(native_openers(&stats)),
            native_control(data, &stats),
        );

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        assert_no_app_openers(&stats);
        assert_eq!(object_constructions(), constructions_before);
        native_assert_byte_maps_equal(&app_before, &native_file_family(data, "plainbase.db")?);
        native_assert_byte_maps_equal(&search_before, &native_file_family(data, "search.db")?);
        assert_eq!(schema_before, native_v17_signature(&app_db)?);
        native_assert_byte_maps_equal(&mirror_before, &native_tree_snapshot(&mirror)?);
        lock.release()?;
        Ok(())
    })
}

#[test]
fn local_retained_key_swap_refuses_without_opening_the_app() -> Result<(), CommandFixtureError> {
    with_native_swap_fixture("local-swap-refused", |swap, content, data| {
        let constructions_before = object_constructions();
        let stats = Arc::new(NativeOpenStats::default());
        let lock = DataDirLock::try_acquire(data, Marker::DataDir)?.expect("fixture lock");
        let config = native_local_config(content, data)?;
        let outcome = run_server(
            &config,
            &NativePreLockOutput,
            &with_fake_watches(swap.openers(&stats)),
            native_control(data, &stats),
        );

        assert_eq!(exit_code(&outcome), 1, "{outcome:?}");
        native_assert_distinct_keys(swap);
        assert!(swap.observation.lock().unwrap().store.is_some());
        assert_no_app_openers(&stats);
        assert_eq!(object_constructions(), constructions_before);
        lock.release()?;
        Ok(())
    })
}

#[test]
fn local_retained_key_swap_reaches_the_lock_owned_handoff() -> Result<(), CommandFixtureError> {
    with_native_swap_fixture("local-swap-acquired", |swap, content, data| {
        let stats = Arc::new(NativeOpenStats::default());
        let config = native_local_config(content, data)?;
        let outcome = run_server(
            &config,
            &NativePreLockOutput,
            &with_fake_watches(swap.openers(&stats)),
            native_control(data, &stats),
        );

        assert_eq!(exit_code(&outcome), 0, "{outcome:?}");
        native_assert_distinct_keys(swap);
        assert!(swap.observation.lock().unwrap().store.is_some());
        assert_eq!(stats.driver_opens.load(Ordering::Relaxed), 1);
        assert_eq!(stats.driver_closes.load(Ordering::Relaxed), 1);
        assert_eq!(stats.search_opens.load(Ordering::Relaxed), 1);
        assert_eq!(stats.search_closes.load(Ordering::Relaxed), 1);
        Ok(())
    })
}

fn assert_no_app_openers(stats: &NativeOpenStats) {
    assert_eq!(stats.driver_opens.load(Ordering::Relaxed), 0);
    assert_eq!(stats.object_opens.load(Ordering::Relaxed), 0);
    assert_eq!(stats.search_opens.load(Ordering::Relaxed), 0);
}

fn object_constructions() -> (usize, usize) {
    // This test binary has no case that constructs either resource in a successful run.
    (
        ObjectContentStore::<S3ObjectClient>::CONSTRUCTIONS.load(Ordering::Relaxed),
        S3ObjectClient::CONSTRUCTIONS.load(Ordering::Relaxed),
    )
}

#[derive(Debug)]
pub struct NativePreLockOutput;

impl CommandOutput for NativePreLockOutput {
    fn result(&self, _: &str, _: bool) -> Result<(), CommandOutputError> {
        Ok(())
    }

    fn error(&self, _: &str) -> Result<(), CommandOutputError> {
        Ok(())
    }

    fn intent(&self, _: &WriteIntent) -> Result<(), CommandOutputError> {
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct NativeOpenStats {
    pub driver_opens: AtomicUsize,
    pub driver_closes: AtomicUsize,
    pub object_opens: AtomicUsize,
    pub search_opens: AtomicUsize,
    pub search_closes: AtomicUsize,
}

#[derive(Debug, Default)]
pub struct NativeSwapObservation {
    pub store: Option<Arc<LocalContentStore>>,
    pub original_key: Option<RootFileKey>,
    pub replacement_key: Option<RootFileKey>,
}

#[derive(Debug)]
pub struct NativeSwapFixture {
    base: PathBuf,
    replacement: PathBuf,
    pub observation: Arc<Mutex<NativeSwapObservation>>,
}

impl NativeSwapFixture {
    pub fn openers(&self, stats: &Arc<NativeOpenStats>) -> ServerOpeners {
        let defaults = native_openers(stats);
        let open_local = defaults.open_local;
        let retained = self.base.join("original-retained");
        let replacement = self.replacement.clone();
        let observation = Arc::clone(&self.observation);
        ServerOpeners {
            open_local: Arc::new(move |inputs| {
                let path = inputs.root.clone();
                let store = open_local(inputs)?;
                let mut seen = observation.lock().unwrap_or_else(PoisonError::into_inner);
                seen.store = Some(Arc::clone(&store));
                seen.original_key = Some(native_file_key(&path)?);
                // Keep the original inode alive while the populated replacement takes its path.
                renameat_with(CWD, &path, CWD, &retained, RenameFlags::NOREPLACE)?;
                renameat_with(CWD, &replacement, CWD, &path, RenameFlags::NOREPLACE)?;
                seen.replacement_key = Some(native_file_key(&path)?);
                Ok(store)
            }),
            ..defaults
        }
    }
}

pub fn native_openers(stats: &Arc<NativeOpenStats>) -> ServerOpeners {
    let defaults = ServerOpeners::default();
    let driver = Arc::clone(stats);
    let object = Arc::clone(stats);
    let search = Arc::clone(stats);
    ServerOpeners {
        open_driver: Arc::new(move |path| {
            driver.driver_opens.fetch_add(1, Ordering::Relaxed);
            (defaults.open_driver)(path)
        }),
        open_object: Arc::new(move |config, rules, is_dirty, rows| {
            object.object_opens.fetch_add(1, Ordering::Relaxed);
            (defaults.open_object)(config, rules, is_dirty, rows)
        }),
        open_search: Arc::new(move |path| {
            search.search_opens.fetch_add(1, Ordering::Relaxed);
            (defaults.open_search)(path)
        }),
        ..defaults
    }
}

pub fn native_control(data: &Path, stats: &Arc<NativeOpenStats>) -> ServerRunControl {
    let defaults = ServerRunControl::default();
    let driver = Arc::clone(stats);
    let driver_data = data.to_owned();
    let search = Arc::clone(stats);
    let search_data = data.to_owned();
    let object_data = data.to_owned();
    ServerRunControl {
        // These runs observe lock-owned startup and cleanup without starting HTTP.
        start_server: Box::new(|_, _| Ok(())),
        close_driver: Box::new(move |db| {
            native_require_lock_held(&driver_data)
                .map_err(|error| StoreError::caused_by(error.to_string(), error))?;
            driver.driver_closes.fetch_add(1, Ordering::Relaxed);
            (defaults.close_driver)(db)
        }),
        close_object: Box::new(move |store| {
            native_require_lock_held(&object_data)?;
            (defaults.close_object)(store)
        }),
        close_search: Box::new(move |db| {
            native_require_lock_held(&search_data)
                .map_err(|error| StoreError::caused_by(error.to_string(), error))?;
            search.search_closes.fetch_add(1, Ordering::Relaxed);
            (defaults.close_search)(db)
        }),
        ..defaults
    }
}

pub fn native_local_config(content: &Path, data: &Path) -> io::Result<PlainbaseConfig> {
    let mut config = PlainbaseConfig::new(
        content.to_owned(),
        data.to_owned(),
        Ipv4Addr::LOCALHOST.to_string(),
        i32::from(native_free_port()?),
    );
    config.git.enabled = Some(false);
    Ok(config)
}

pub fn native_object_config(
    content: &Path,
    data: &Path,
) -> Result<PlainbaseConfig, CommandFixtureError> {
    let env = IndexMap::from([
        ("CONTENT_DIR".into(), content.display().to_string()),
        ("DATA_DIR".into(), data.display().to_string()),
        ("PLAINBASE_STORAGE_BACKEND".into(), "object".into()),
        (
            "PLAINBASE_S3_ENDPOINT".into(),
            format!("https://127.0.0.1:{}", native_free_port()?),
        ),
        ("PLAINBASE_S3_BUCKET".into(), "docs".into()),
        ("PLAINBASE_S3_ACCESS_KEY_ID".into(), "key".into()),
        ("PLAINBASE_S3_SECRET_ACCESS_KEY".into(), "secret".into()),
        ("PLAINBASE_GIT_ENABLED".into(), "false".into()),
        ("PLAINBASE_HOST".into(), "127.0.0.1".into()),
        ("PLAINBASE_PORT".into(), native_free_port()?.to_string()),
    ]);
    Ok(ConfigLoader::from_env(&env, &std::env::current_dir()?)?)
}

pub fn with_native_fixture(
    prefix: &str,
    block: impl FnOnce(&Path, &Path) -> Result<(), CommandFixtureError> + Send + 'static,
) -> Result<(), CommandFixtureError> {
    with_native_bounded_base(prefix, move |base| {
        let content = base.join("content");
        let data = base.join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        write_page(&content, "index.md", PAGE)?;
        block(&content, &data)
    })
}

pub fn with_native_swap_fixture(
    prefix: &str,
    block: impl FnOnce(&NativeSwapFixture, &Path, &Path) -> Result<(), CommandFixtureError>
    + Send
    + 'static,
) -> Result<(), CommandFixtureError> {
    with_native_bounded_base(prefix, move |base| {
        let content = base.join("content");
        let replacement = base.join("replacement");
        let data = base.join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&replacement)?;
        fs::create_dir(&data)?;
        write_page(&content, "index.md", ORIGINAL)?;
        write_page(&replacement, "index.md", REPLACEMENT)?;
        let swap = NativeSwapFixture {
            base: base.to_owned(),
            replacement,
            observation: Arc::default(),
        };
        block(&swap, &content, &data)
    })
}

pub fn with_native_bounded_base(
    prefix: &str,
    block: impl FnOnce(&Path) -> Result<(), CommandFixtureError> + Send + 'static,
) -> Result<(), CommandFixtureError> {
    let base = tempfile::Builder::new()
        .prefix(&format!("plainbase-prelock-native-{prefix}"))
        .tempdir()?;
    let path = base.path().to_owned();
    let workers = FixtureWorkers::default();
    let outcome = run_server_bounded(&workers, IN_PROCESS_RUN_DEADLINE, move |_| block(&path));
    // The watchdog already waited for cleanup. A survivor may still be using the tree.
    if !workers.await_quiescence(Stage0cParentDeadline::new(Duration::ZERO)?) {
        let _ = base.keep();
    }
    outcome
}

#[derive(Debug, PartialEq, Eq)]
pub struct NativeV17Signature {
    pub user_version: i64,
    pub columns: Vec<String>,
    pub observation: i64,
}

pub fn native_seed_v17(path: &Path) -> rusqlite::Result<()> {
    let connection = Connection::open(path)?;
    connection
        .execute_batch(V17_SQL)
        .and(connection.close().map_err(|(_, error)| error))
}

pub fn native_seed_search(path: &Path) -> Result<(), StoreError> {
    SearchDb::new(path)?.close()
}

pub fn native_v17_signature(path: &Path) -> rusqlite::Result<NativeV17Signature> {
    let connection = native_read_only_sqlite_connection(path)?;
    let signature = (|| {
        let user_version = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let columns = connection
            .prepare("PRAGMA table_info(root_observation)")?
            .query_map([], |row| row.get("name"))?
            .collect::<rusqlite::Result<_>>()?;
        let observation = connection.query_row(
            "SELECT observation_id FROM root_observation WHERE root = 'docs'",
            [],
            |row| row.get(0),
        )?;
        Ok(NativeV17Signature {
            user_version,
            columns,
            observation,
        })
    })();
    let close = connection.close().map_err(|(_, error)| error);
    signature.and_then(|signature| close.map(|()| signature))
}

pub fn native_read_only_sqlite_connection(path: &Path) -> rusqlite::Result<Connection> {
    // A signature probe must never create a missing database or migrate an existing one.
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

pub type NativeFileSnapshot = BTreeMap<PathBuf, Vec<u8>>;

pub fn native_file_family(dir: &Path, stem: &str) -> io::Result<NativeFileSnapshot> {
    let mut snapshot = NativeFileSnapshot::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let name = PathBuf::from(format!("{stem}{suffix}"));
        let path = dir.join(&name);
        if path.exists() {
            snapshot.insert(name, fs::read(path)?);
        }
    }
    Ok(snapshot)
}

pub fn native_tree_snapshot(root: &Path) -> io::Result<NativeFileSnapshot> {
    fn visit(root: &Path, relative: &Path, snapshot: &mut NativeFileSnapshot) -> io::Result<()> {
        let path = root.join(relative);
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            for entry in fs::read_dir(path)? {
                visit(root, &relative.join(entry?.file_name()), snapshot)?;
            }
        } else if metadata.is_file() || (metadata.is_symlink() && path.is_file()) {
            // Read a linked file, but never descend into a linked directory.
            snapshot.insert(relative.to_owned(), fs::read(path)?);
        }
        Ok(())
    }

    let mut snapshot = NativeFileSnapshot::new();
    visit(root, Path::new(""), &mut snapshot)?;
    Ok(snapshot)
}

pub fn native_assert_byte_maps_equal(expected: &NativeFileSnapshot, actual: &NativeFileSnapshot) {
    assert!(expected.keys().eq(actual.keys()), "snapshot paths differ");
    for (path, bytes) in expected {
        assert!(
            actual.get(path) == Some(bytes),
            "snapshot differs at {}",
            path.display()
        );
    }
}

pub fn native_file_key(path: &Path) -> io::Result<RootFileKey> {
    let metadata = fs::metadata(path)?;
    Ok(RootFileKey {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

pub fn native_assert_distinct_keys(swap: &NativeSwapFixture) {
    let seen = swap
        .observation
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let original = seen
        .original_key
        .expect("the fixture recorded the original key");
    let replacement = seen
        .replacement_key
        .expect("the fixture recorded the replacement key");
    assert_ne!(original, replacement);
}

pub fn native_require_lock_held(data: &Path) -> io::Result<()> {
    if let Some(lock) = DataDirLock::try_acquire(data, Marker::DataDir)? {
        lock.release()?;
        return Err(io::Error::other(
            "DATA_DIR lock was released before native resource cleanup",
        ));
    }
    Ok(())
}

pub fn native_free_port() -> io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}
