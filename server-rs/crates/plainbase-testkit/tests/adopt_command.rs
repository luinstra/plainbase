//! The offline adoption command previews, records and materializes page IDs.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use plainbase_cli::cli::{
    AdoptCommand, CommandEventSink, CommandOutputError, ExtraRootNotLocal, WriteIntent,
};
use plainbase_cli::runtime::OfflineStoreOperations;
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin, StorageBackend, StorageConfig};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, StoreError};
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, RootedPath};
use plainbase_fs::{DataDirLock, Marker, close_file};
use plainbase_objectstore::ObjectStoreBuildError;
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use rusqlite::Connection;
use tracing::Level;

#[path = "support/command.rs"]
pub mod command;
#[path = "support/log_capture.rs"]
mod log_capture;
#[path = "support/object.rs"]
pub mod object;

use command::{
    CommandFixtureError, CommandOutputCapture, CommandOutputFixture, FixtureFailure,
    OfflineStoreFixture, Stage0cParentDeadline, probe_data_dir_lock, with_empty_list_endpoint,
    with_list_refusal_endpoint, with_retained_directories,
};
use log_capture::{LogCapture, captured};
use object::ObservedStore;

const TREE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/adopt_command/cli_tree.json"
));
const SECRET: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/adopt_command/secret.md"
));

/// Reads the identity from the same durable app database that adoption just wrote.
pub fn binding(
    config: &PlainbaseConfig,
    root: RootName,
    path: &str,
) -> Result<PageId, CommandFixtureError> {
    let target = RootedPath {
        root,
        path: TreePath::require(path)?,
    };
    let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
    let found = SqlDelightIdMapRepository::new(Arc::clone(&db)).find(&target);
    let closed = db.close();
    let row = found?.ok_or_else(|| io::Error::other(format!("binding missing for {target:?}")))?;
    closed?;
    Ok(row.id)
}

/// Adds a local extra root whose pages must survive the same loss of DATA_DIR as main's.
pub fn with_two_root_cli_tree<T>(
    block: impl FnOnce(&PlainbaseConfig, &Path) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    with_cli_tree(|base| {
        let handbook = tempfile::Builder::new()
            .prefix("pb-cli-handbook")
            .tempdir()?
            .keep();
        with_retained_directories(&[&handbook], || {
            write_tree(&handbook, "handbook", 1)?;
            let local_root = |name, path: &Path| {
                Root::new(
                    name,
                    RootBackend::Local {
                        path: path.to_owned(),
                    },
                    true,
                    HistoryMode::Off,
                )
            };
            let config = PlainbaseConfig {
                roots: Arc::new(RootsConfig::of(
                    vec![
                        local_root(RootName::PRIMARY, &base.content_dir),
                        local_root(RootName::require("handbook")?, &handbook),
                    ],
                    RootsOrigin::Explicit,
                    true,
                    Default::default(),
                )?),
                ..base.clone()
            };
            block(&config, &handbook)
        })
    })
}

/// Two patchable pages and a quoted-frontmatter refusal, with fresh state.
pub fn with_cli_tree<T>(
    block: impl FnOnce(&PlainbaseConfig) -> Result<T, CommandFixtureError>,
) -> Result<T, CommandFixtureError> {
    let content = tempfile::Builder::new()
        .prefix("pb-cli-content")
        .tempdir()?
        .keep();
    let data = tempfile::Builder::new()
        .prefix("pb-cli-data")
        .tempdir()?
        .keep();
    with_retained_directories(&[&content, &data], || {
        write_tree(&content, "main", 3)?;
        let config = PlainbaseConfig::new(content.clone(), data.clone(), "127.0.0.1".to_owned(), 0);
        block(&config)
    })
}

fn write_tree(directory: &Path, name: &str, page_count: usize) -> Result<(), CommandFixtureError> {
    let trees: BTreeMap<String, Vec<(String, String)>> = serde_json::from_str(TREE)?;
    let pages = &trees[name];
    assert_eq!(pages.len(), page_count);
    for (path, bytes) in pages {
        write_page(&directory.join(path), bytes)?;
    }
    Ok(())
}

fn write_page(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(text.as_bytes()).and(close_file(file))
}

pub fn run_adopt(
    args: &[&str],
    config: &PlainbaseConfig,
    capture: &CommandOutputCapture,
) -> Result<i32, CommandFixtureError> {
    AdoptCommand::run(&argv(args), config, &capture.current())
}

pub fn object_config(base: &PlainbaseConfig, endpoint: &str) -> PlainbaseConfig {
    PlainbaseConfig {
        storage: StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some(endpoint.to_owned()),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        },
        ..base.clone()
    }
}

fn adopt_stdout(args: &[&str], config: &PlainbaseConfig) -> String {
    CommandOutputCapture::default().capture_stdout(|capture| {
        assert_eq!(
            run_adopt(args, config, capture).expect("adopt returned an error"),
            0
        );
    })
}

#[test]
fn dry_run_alone_and_unknown_flags_are_usage_errors_exit_2() -> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let capture = CommandOutputCapture::default();
        assert_eq!(
            run_adopt(&["--dry-run"], config, &capture)?,
            2,
            "--dry-run alone"
        );
        assert_eq!(run_adopt(&["--bogus"], config, &capture)?, 2);
        assert_eq!(run_adopt(&["--write-ids", "extra"], config, &capture)?, 2);
        Ok(())
    })
}

#[test]
fn adopt_write_ids_dry_run_lists_the_unmaterialized_and_would_refuse_pages_prints_the_caveat_writes_nothing()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let plain = config.content_dir.join("plain.md");
        let before = fs::read(&plain)?;
        let out = adopt_stdout(&["--write-ids", "--dry-run"], config);

        assert!(out.contains("dry run: nothing was written"), "{out}");
        assert!(out.contains("would materialize 2 page(s):"), "{out}");
        assert!(out.contains("  plain.md"), "{out}");
        assert!(out.contains("  titled.md"), "{out}");
        assert!(out.contains("would refuse 1 page(s):"), "{out}");
        assert!(
            out.contains("refused.md: frontmatter keys and values must be plain unquoted scalars"),
            "{out}"
        );
        assert!(out.contains("NFS/SMB"), "{out}");
        assert!(!out.contains("intent:"), "{out}");
        assert_eq!(fs::read(plain)?, before);
        // A preview of a fresh tree must leave the app database absent too.
        assert!(!config.app_database_path().try_exists()?);
        Ok(())
    })
}

#[test]
fn adopt_write_ids_dry_run_against_an_existing_install_reads_it_without_changing_a_byte()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        adopt_stdout(&["--write-ids"], config);
        let db = config.app_database_path();
        let before = fs::read(&db)?;
        let out = adopt_stdout(&["--write-ids", "--dry-run"], config);

        // Pages already materialized in the existing install must not be listed as pending.
        assert!(out.contains("would materialize 0 page(s):"), "{out}");
        assert!(out.contains("would refuse 1 page(s):"), "{out}");
        assert_eq!(fs::read(db)?, before);
        Ok(())
    })
}

#[test]
fn dry_run_consults_the_existing_id_map_a_pasted_copy_of_a_mapped_id_surfaces_as_duplicate_id()
-> Result<(), CommandFixtureError> {
    const COPY: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/adopt_command/copy.md"
    ));
    with_cli_tree(|config| {
        adopt_stdout(&[], config);
        let mapped_id = binding(config, RootName::PRIMARY, "titled.md")?;
        write_page(
            &config.content_dir.join("copy.md"),
            &COPY.replace("{mapped_id}", &mapped_id.to_string()),
        )?;
        let out = adopt_stdout(&["--write-ids", "--dry-run"], config);

        // An empty stand-in database could not detect a claim on titled.md's map-only identity.
        assert!(
            out.contains(&format!(
                "duplicate_id {mapped_id}: kept by titled.md; copy.md reassigned a fresh id"
            )),
            "{out}"
        );
        Ok(())
    })
}

#[test]
fn adopt_write_ids_intent_logs_then_materializes_a_second_run_reports_zero_writes()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let first = adopt_stdout(&["--write-ids"], config);
        assert!(first.contains("intent: write id"), "{first}");
        assert!(
            first.contains("materialized 2 page(s); 0 already carried their id; 1 refused"),
            "{first}"
        );
        assert!(first.contains("patch_refused refused.md:"), "{first}");
        assert!(first.contains("NFS/SMB"), "{first}");
        assert!(
            compat::decode_to_string(&fs::read(config.content_dir.join("plain.md"))?)
                .contains("id: ")
        );

        let second = adopt_stdout(&["--write-ids"], config);
        assert!(
            second.contains("materialized 0 page(s); 2 already carried their id; 1 refused"),
            "{second}"
        );
        assert!(!second.contains("intent:"), "{second}");
        Ok(())
    })
}

#[test]
fn a_failed_intent_publication_prevents_the_following_page_write() -> Result<(), CommandFixtureError>
{
    with_cli_tree(|config| {
        let plain = config.content_dir.join("plain.md");
        let before = fs::read(&plain)?;
        let fixture = CommandOutputFixture::with_event_sink(|_: &WriteIntent| {
            Err(CommandOutputError::Sink(
                io::Error::other("journal unavailable").into(),
            ))
        });

        assert_eq!(
            AdoptCommand::run(&["--write-ids".into()], config, &fixture.output)?,
            1
        );
        assert_eq!(fs::read(plain)?, before);
        Ok(())
    })
}

fn assert_intent_failure_is_contained(
    sink: impl CommandEventSink + 'static,
    cause: &str,
) -> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let plain = config.content_dir.join("plain.md");
        let titled = config.content_dir.join("titled.md");
        let plain_before = fs::read(&plain)?;
        let titled_before = fs::read(&titled)?;
        let attempts = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&attempts);
        let fixture = CommandOutputFixture::with_event_sink(move |event: &WriteIntent| {
            count.fetch_add(1, Ordering::Relaxed);
            sink.publish(event)
        });
        let logs = LogCapture::new(Level::ERROR, Some("::adopt_command"));

        let exit = tracing::subscriber::with_default(logs.clone(), || {
            AdoptCommand::run(&["--write-ids".into()], config, &fixture.output)
        })?;

        assert_eq!(exit, 1);
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
        assert_eq!(fs::read(plain)?, plain_before);
        assert_eq!(fs::read(titled)?, titled_before);
        assert!(fixture.stdout().is_empty());
        assert_eq!(
            fixture.stderr(),
            "adopt: the pre-write intent could not be published; nothing was written for that intent\n"
        );
        assert_eq!(
            captured(&logs),
            vec![(
                "adopt command event publication failed".to_owned(),
                cause.to_owned()
            )]
        );
        Ok(())
    })
}

#[test]
fn intent_publication_error_is_contained_with_a_single_diagnostic()
-> Result<(), CommandFixtureError> {
    assert_intent_failure_is_contained(
        |_: &WriteIntent| {
            Err(CommandOutputError::Sink(
                io::Error::other("journal unavailable").into(),
            ))
        },
        "journal unavailable",
    )
}

#[test]
fn intent_publication_panic_is_contained_with_a_single_diagnostic()
-> Result<(), CommandFixtureError> {
    assert_intent_failure_is_contained(
        |_: &WriteIntent| panic!("journal panicked"),
        "journal panicked",
    )
}

#[test]
fn decorator_panic_leaves_run_with_its_payload() -> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let fixture = CommandOutputFixture::default();
        let payload = Arc::new(());
        let result = catch_unwind(AssertUnwindSafe(|| {
            AdoptCommand::run_with(
                &["--write-ids".into()],
                config,
                |root, _| {
                    assert_eq!(*root, RootName::PRIMARY);
                    panic_any(Arc::clone(&payload))
                },
                &fixture.output,
                &OfflineStoreOperations::new(),
            )
        }));

        let escaped = result
            .expect_err("the decorator's panic must escape adoption")
            .downcast::<Arc<()>>()
            .expect("the original decorator payload must survive cleanup");
        assert!(Arc::ptr_eq(&escaped, &payload));
        assert!(fixture.stdout().is_empty());
        assert!(fixture.stderr().is_empty());
        DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)?
            .expect("the lock must be released before the caller receives the panic")
            .release()?;
        Ok(())
    })
}

#[test]
fn preview_reports_failed_raw_object_close_beside_the_original_decorator_panic()
-> Result<(), CommandFixtureError> {
    let close_cases = [
        (
            (|| Err(io::Error::other("raw close failed").into()))
                as fn() -> Result<(), CommandFixtureError>,
            "raw close failed",
        ),
        (|| panic!("raw close panicked"), "panic: raw close panicked"),
        (
            || {
                let failure = StoreError::caused_by(
                    "raw close failed",
                    io::Error::other("transport stopped"),
                );
                panic_any(CommandFixtureError::from(failure));
            },
            "panic: raw close failed: transport stopped",
        ),
    ];
    for (close, cause) in close_cases {
        with_cli_tree(|base| {
            // Store construction never contacts the endpoint, and preview never hydrates.
            let config = object_config(base, "http://127.0.0.1:1");
            let fixture = CommandOutputFixture::default();
            let payload = Arc::new(());
            let close_attempts = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&close_attempts);
            let operations = OfflineStoreOperations {
                close_object: Arc::new(move |store| {
                    count.fetch_add(1, Ordering::Relaxed);
                    store.close();
                    close()
                }),
                ..OfflineStoreOperations::new()
            };
            let result = catch_unwind(AssertUnwindSafe(|| {
                AdoptCommand::run_with(
                    &["--write-ids".into(), "--dry-run".into()],
                    &config,
                    |_, _| panic_any(Arc::clone(&payload)),
                    &fixture.output,
                    &operations,
                )
            }));
            let escaped = result
                .expect_err("the decorator's panic must escape adoption")
                .downcast::<Arc<()>>()
                .expect("the original decorator payload must survive cleanup");
            assert!(Arc::ptr_eq(&escaped, &payload));
            assert_eq!(close_attempts.load(Ordering::Relaxed), 1);
            assert_eq!(
                fixture.stderr(),
                format!("adopt: cleanup failed for object store transport: {cause}\n")
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn adopt_argument_acceptance() -> Result<(), CommandFixtureError> {
    let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/adopt_command/arguments.json"
    )))?;
    assert_eq!(cases.len(), 16);
    for case in cases {
        with_cli_tree(|config| {
            let fixture = CommandOutputFixture::default();
            let args: Vec<_> = case["args"]
                .as_array()
                .expect("fixture argv list")
                .iter()
                .map(|arg| OsString::from(arg.as_str().expect("fixture argv token")))
                .collect();
            let expected_exit = case["exit"].as_i64().expect("fixture exit status");
            let exit = AdoptCommand::run(&args, config, &fixture.output)?;
            assert_eq!(i64::from(exit), expected_exit, "{args:?}");
            if exit == 0 {
                let report = case["report"].as_str().unwrap_or("Usage: plainbase adopt");
                let stdout = fixture.stdout();
                assert!(stdout.contains(report), "{args:?}: {stdout}");
                assert!(fixture.stderr().is_empty(), "{args:?}");
            } else {
                assert!(fixture.stdout().is_empty(), "{args:?}");
                assert!(!fixture.stderr().is_empty(), "{args:?}");
                assert!(!config.app_database_path().exists(), "{args:?}");
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn record_and_materialize_refuse_with_exit_1_when_a_server_holds_the_lock_touching_neither_db_nor_files()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let plain = config.content_dir.join("plain.md");
        let before = fs::read(&plain)?;
        let lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)?
            .expect("fresh data directory lock");
        for args in [&[][..], &["--write-ids"][..]] {
            let err = CommandOutputCapture::default().capture_stderr(|capture| {
                assert_eq!(
                    run_adopt(args, config, capture).expect("adopt returned an error"),
                    1
                );
            });
            assert!(
                err.contains(&format!(
                    "adopt: a Plainbase server is holding {}",
                    config.data_dir.display()
                )),
                "{err}"
            );
        }
        // Refusal has to precede both the driver open and the adoption pass.
        assert!(!config.app_database_path().try_exists()?);
        assert_eq!(fs::read(plain)?, before);
        lock.release()?;
        adopt_stdout(&[], config);
        Ok(())
    })
}

#[test]
fn storage_backend_object_is_real_c4_record_materialize_hydrate_the_data_dir_mirror_first_and_fail_fast_actionably_when_the_bucket_is_unreachable_under_the_lock_already_taken_unlike_the_old_outright_refusal_the_db_is_opened_migrated_before_the_hydrate_attempt_preview_never_hydrates_and_stays_lock_free()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let plain = config.content_dir.join("plain.md");
        let before = fs::read(&plain)?;
        with_list_refusal_endpoint(|endpoint, requests| {
            let object = object_config(config, endpoint);
            for args in [&[][..], &["--write-ids"][..]] {
                let err = CommandOutputCapture::default().capture_stderr(|capture| {
                    assert_eq!(
                        run_adopt(args, &object, capture).expect("adopt returned an error"),
                        1
                    );
                });
                assert!(err.contains("adopt: "), "{err}");
                assert!(
                    !err.contains("storage.backend=object is configured but the object backend is not available"),
                    "{err}"
                );
            }
            assert!(requests.load(Ordering::Relaxed) > 0);
            assert!(object.app_database_path().try_exists()?);
            assert_eq!(fs::read(plain)?, before);
            DataDirLock::try_acquire(&object.data_dir, Marker::DataDir)?
                .expect("adopt released the data directory lock")
                .release()?;

            // Preview must leave the derived mirror absent when there is nothing to read from it.
            let mirror = object.data_dir.join("mirror");
            if mirror.try_exists()? {
                fs::remove_dir(&mirror)?;
            }
            let out = adopt_stdout(&["--write-ids", "--dry-run"], &object);
            assert!(out.contains("would materialize 0 page(s):"), "{out}");
            assert!(!mirror.try_exists()?);
            Ok(())
        })
    })
}

#[test]
fn preview_stays_lock_free_adopt_write_ids_dry_run_runs_while_a_server_holds_the_lock()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let lock = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)?
            .expect("fresh data directory lock");
        let out = adopt_stdout(&["--write-ids", "--dry-run"], config);
        assert!(out.contains("dry run: nothing was written"), "{out}");
        lock.release()?;
        Ok(())
    })
}

#[test]
fn plain_adopt_records_identities_without_touching_any_file() -> Result<(), CommandFixtureError> {
    with_cli_tree(|config| {
        let plain = config.content_dir.join("plain.md");
        let before = fs::read(&plain)?;
        let out = adopt_stdout(&[], config);

        assert!(out.contains("adopt: 3 page(s)"), "{out}");
        assert!(
            out.contains("recorded 3 id_map-only identity(ies); 0 page(s) already carry their id"),
            "{out}"
        );
        // The filesystem caveat only applies to the file-writing path.
        assert!(!out.contains("NFS/SMB"), "{out}");
        assert_eq!(fs::read(plain)?, before);
        Ok(())
    })
}

#[test]
fn adopt_write_ids_materializes_ids_in_every_configured_root_not_just_main()
-> Result<(), CommandFixtureError> {
    with_two_root_cli_tree(|config, handbook| {
        let out = adopt_stdout(&["--write-ids"], config);

        // Both roots may contain the same path, so each needs a named report section.
        assert!(out.contains("adopt: root 'docs': 3 page(s)"), "{out}");
        assert!(out.contains("adopt: root 'handbook': 1 page(s)"), "{out}");
        // The extra root's identity must survive losing the data directory.
        assert!(
            compat::decode_to_string(&fs::read(handbook.join("onboarding.md"))?).contains("id: ")
        );
        assert!(out.contains("NFS/SMB"), "{out}");
        assert_eq!(out.split("NFS/SMB").count(), 2, "{out}");
        Ok(())
    })
}

#[test]
fn unavailable_extra_root_refusal_names_the_toml_roots_table() -> Result<(), CommandFixtureError> {
    with_two_root_cli_tree(|config, handbook| {
        fs::remove_dir_all(handbook)?;
        let fixture = CommandOutputFixture::default();
        assert_eq!(AdoptCommand::run(&[], config, &fixture.output)?, 1);
        let stderr = fixture.stderr();
        assert!(
            stderr.contains("adopt: root 'handbook' is not available"),
            "{stderr}"
        );
        assert!(
            stderr.contains("remove the root(s) from the `[roots]` table"),
            "{stderr}"
        );
        Ok(())
    })
}

#[test]
fn object_backed_extra_root_returns_a_typed_refusal() -> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        let root = RootName::require("handbook")?;
        let extra = Root::new(
            root.clone(),
            RootBackend::Object {
                bucket: "handbook".to_owned(),
                prefix: String::new(),
            },
            false,
            HistoryMode::Off,
        );
        let config = PlainbaseConfig {
            roots: Arc::new(RootsConfig::of(
                vec![base.roots.primary().clone(), extra],
                RootsOrigin::Explicit,
                true,
                Default::default(),
            )?),
            ..base.clone()
        };
        let fixture = CommandOutputFixture::default();
        let error = AdoptCommand::run(&[], &config, &fixture.output).unwrap_err();
        assert_eq!(error.downcast_ref(), Some(&ExtraRootNotLocal { root }));
        assert_eq!(
            error.to_string(),
            "extra root 'handbook' must be local-backed"
        );
        Ok(())
    })
}

#[test]
fn local_adopt_keeps_the_declared_root_order_and_excludes_data_dir_nested_in_an_extra()
-> Result<(), CommandFixtureError> {
    with_two_root_cli_tree(|config, handbook| {
        let nested_data = handbook.join("plainbase-data");
        fs::create_dir(&nested_data)?;
        let secret = nested_data.join("secret.md");
        write_page(&secret, SECRET)?;
        let nested_config = PlainbaseConfig {
            data_dir: nested_data,
            ..config.clone()
        };
        let out = adopt_stdout(&["--write-ids"], &nested_config);

        assert!(out.contains("adopt: root 'docs': 3 page(s)"), "{out}");
        assert!(out.contains("adopt: root 'handbook': 1 page(s)"), "{out}");
        assert!(!compat::decode_to_string(&fs::read(secret)?).contains("id: "));
        Ok(())
    })
}

const PREVIEW_ARGS: &[&str] = &["--write-ids", "--dry-run"];
const MUTATING_ARGS: [&[&str]; 2] = [&[], &["--write-ids"]];
const UNUSED_OBJECT_ENDPOINT: &str = "http://127.0.0.1:1";

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn local_adopt_constructs_primary_first_while_reporting_the_declared_root_order()
-> Result<(), CommandFixtureError> {
    with_two_root_cli_tree(|config, handbook| {
        let nested_data = handbook.join("plainbase-data");
        fs::create_dir(&nested_data)?;
        let secret = nested_data.join("secret.md");
        write_page(&secret, SECRET)?;
        let config = PlainbaseConfig {
            data_dir: nested_data,
            roots: Arc::new(RootsConfig::of(
                config.roots.list().iter().rev().cloned().collect(),
                RootsOrigin::Explicit,
                true,
                Default::default(),
            )?),
            ..config.clone()
        };
        let mut fixture = OfflineStoreFixture::default();
        let mut operations = fixture.operations();
        let local_opens = Arc::new(Mutex::new(Vec::new()));
        let observed_opens = Arc::clone(&local_opens);
        let open_local = operations.open_local;
        operations.open_local = Arc::new(move |inputs| {
            observed_opens
                .lock()
                .unwrap()
                .push(inputs.root_name.clone());
            open_local(inputs)
        });
        operations.open_object =
            Arc::new(|_, _, _, _| panic!("OBJECT must not open in LOCAL mode"));
        let decorated = Mutex::new(Vec::new());
        let output = CommandOutputFixture::default();
        assert_eq!(
            AdoptCommand::run_with(
                &argv(&["--write-ids"]),
                &config,
                |name, store| {
                    decorated.lock().unwrap().push(name.clone());
                    Arc::new(ObservedStore::new(store))
                },
                &output.output,
                &operations,
            )?,
            0
        );

        let construction_order = [RootName::PRIMARY, RootName::require("handbook")?];
        assert_eq!(*local_opens.lock().unwrap(), construction_order);
        assert_eq!(*decorated.lock().unwrap(), construction_order);
        let stdout = output.stdout();
        // Only relative position matters, so byte offsets preserve the ordering of these labels.
        let handbook = stdout
            .find("adopt: root 'handbook'")
            .expect("handbook report");
        let docs = stdout.find("adopt: root 'docs'").expect("docs report");
        assert!(handbook < docs, "{stdout}");
        assert!(!compat::decode_to_string(&fs::read(secret)?).contains("id: "));
        fixture.close()?;
        Ok(())
    })
}

struct PreviewConnection(String);

impl PreviewConnection {
    fn observe(operations: &mut OfflineStoreOperations) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let uri = format!(
            "file:plainbase-preview-{}-{}?mode=memory&cache=shared",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let attached = uri.clone();
        let open_read_only_driver = Arc::clone(&operations.open_read_only_driver);
        operations.open_read_only_driver = Arc::new(move |path| {
            let driver = open_read_only_driver(path)?;
            // The marker lives only while the production connection holds this attachment open.
            driver.autocommit::<_, StoreError>(|connection| {
                let arm = || -> rusqlite::Result<()> {
                    connection.execute("ATTACH DATABASE ?1 AS close_probe", [&attached])?;
                    connection.execute("CREATE TABLE close_probe.marker (id INTEGER)", [])?;
                    assert!(Self::marker_exists(&attached)?);
                    Ok(())
                };
                arm().map_err(|err| StoreError::caused_by(err.to_string(), err))
            })?;
            Ok(driver)
        });
        Self(uri)
    }

    fn marker_exists(uri: &str) -> rusqlite::Result<bool> {
        Connection::open(uri)?.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'marker')",
            [],
            |row| row.get(0),
        )
    }

    fn assert_closed(&self, fixture: &OfflineStoreFixture) -> Result<(), CommandFixtureError> {
        assert_eq!(fixture.read_only_opens(), 1);
        assert!(
            !Self::marker_exists(&self.0)?,
            "preview SQLite connection is still open"
        );
        Ok(())
    }
}

fn count_hydration(operations: &mut OfflineStoreOperations) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    operations.hydrate_object = Arc::new(move |_, _| {
        observed.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    calls
}

fn assert_preview_left_no_state(
    config: &PlainbaseConfig,
    fixture: &OfflineStoreFixture,
    hydrate_calls: &AtomicUsize,
) -> Result<(), CommandFixtureError> {
    assert_eq!(hydrate_calls.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.read_only_opens(), 1);
    assert_eq!(fixture.writable_opens(), 0);
    assert!(!config.app_database_path().try_exists()?);
    assert!(!config.data_dir.join("mirror").try_exists()?);
    Ok(())
}

fn assert_client_closed(fixture: &OfflineStoreFixture) {
    let clients = fixture.clients();
    let [client] = clients.as_slice() else {
        panic!("expected exactly one object client, got {clients:?}");
    };
    assert_eq!(client.close_count(), 1);
    client.assert_transport_closed();
}

fn assert_driver_closed(fixture: &OfflineStoreFixture) {
    let drivers = fixture.drivers();
    let [driver] = drivers.as_slice() else {
        panic!("expected exactly one app database driver, got {drivers:?}");
    };
    assert_eq!(driver.close_count(), 1);
}

#[derive(Debug, Default)]
struct CloseLocks {
    client: Arc<Mutex<Vec<&'static str>>>,
    driver: Arc<Mutex<Vec<&'static str>>>,
}

impl CloseLocks {
    fn observe(
        fixture: &OfflineStoreFixture,
        data_dir: &Path,
        parent: Stage0cParentDeadline,
    ) -> Self {
        let locks = Self::default();
        let record = |states: &Arc<Mutex<Vec<_>>>| {
            let states = Arc::clone(states);
            let data_dir = data_dir.to_owned();
            move || {
                // Probe from a fresh process so the answer comes from the filesystem lock.
                let state = probe_data_dir_lock(&data_dir, parent, None)
                    .map_err(|failure| Arc::new(failure) as FixtureFailure)?;
                states.lock().unwrap().push(state);
                Ok(())
            }
        };
        fixture.on_client_close(record(&locks.client));
        fixture.on_driver_close(record(&locks.driver));
        locks
    }

    fn assert_held_until_closed(
        &self,
        data_dir: &Path,
        parent: Stage0cParentDeadline,
    ) -> Result<(), CommandFixtureError> {
        assert_eq!(*self.client.lock().unwrap(), ["HELD"]);
        assert_eq!(*self.driver.lock().unwrap(), ["HELD"]);
        assert_eq!(probe_data_dir_lock(data_dir, parent, None)?, "AVAILABLE");
        Ok(())
    }
}

fn assert_assembly_failure(failure: CommandFixtureError, message: &str) {
    let Some(ObjectStoreBuildError::Assembly(assembly)) = failure.downcast_ref() else {
        panic!("expected an object-store assembly failure, got {failure:?}");
    };
    assert_eq!(compat::error_chain(failure.as_ref()), message);
    assert_eq!(assembly.primary().to_string(), message);
    assert!(assembly.primary().source().is_none());
}

#[test]
fn adopt_closes_a_partially_assembled_object_client_for_both_mutating_entry_modes()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        let config = object_config(base, UNUSED_OBJECT_ENDPOINT);
        for args in MUTATING_ARGS {
            let mut fixture = OfflineStoreFixture::default();
            let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
            let locks = CloseLocks::observe(&fixture, &config.data_dir, parent);
            let mut operations = fixture.operations();
            operations.open_object =
                fixture.open_object_then_fail(|| io::Error::other("store assembly failed").into());
            let output = CommandOutputFixture::default();
            let failure = AdoptCommand::run_with(
                &argv(args),
                &config,
                |_, store| store,
                &output.output,
                &operations,
            )
            .expect_err("partial OBJECT assembly must fail adoption");

            assert_assembly_failure(failure, "store assembly failed");
            assert_client_closed(&fixture);
            assert_driver_closed(&fixture);
            locks.assert_held_until_closed(&config.data_dir, parent)?;
            fixture.close()?;
            assert_client_closed(&fixture);
            assert_driver_closed(&fixture);
        }
        Ok(())
    })
}

#[test]
fn adopt_owns_a_raw_object_store_behind_a_non_closeable_decorated_view()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        let config = object_config(base, UNUSED_OBJECT_ENDPOINT);
        let mut fixture = OfflineStoreFixture::default();
        let mut operations = fixture.operations();
        let connection = PreviewConnection::observe(&mut operations);
        let hydrate_calls = count_hydration(&mut operations);
        let output = CommandOutputFixture::default();
        assert_eq!(
            AdoptCommand::run_with(
                &argv(PREVIEW_ARGS),
                &config,
                |_, store| Arc::new(ObservedStore::new(store)),
                &output.output,
                &operations,
            )?,
            0
        );

        let stdout = output.stdout();
        assert!(stdout.contains("would materialize 0 page(s)"), "{stdout}");
        assert_preview_left_no_state(&config, &fixture, &hydrate_calls)?;
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        fixture.close()?;
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        Ok(())
    })
}

#[test]
fn preview_closes_a_partially_assembled_object_client_before_returning_the_construction_failure()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        let config = object_config(base, UNUSED_OBJECT_ENDPOINT);
        let mut fixture = OfflineStoreFixture::default();
        let mut operations = fixture.operations();
        let connection = PreviewConnection::observe(&mut operations);
        let hydrate_calls = count_hydration(&mut operations);
        operations.open_object = fixture
            .open_object_then_fail(|| io::Error::other("preview store assembly failed").into());
        let output = CommandOutputFixture::default();
        let failure = AdoptCommand::run_with(
            &argv(PREVIEW_ARGS),
            &config,
            |_, store| store,
            &output.output,
            &operations,
        )
        .expect_err("partial OBJECT assembly must fail preview");

        assert_assembly_failure(failure, "preview store assembly failed");
        assert_preview_left_no_state(&config, &fixture, &hydrate_calls)?;
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        fixture.close()?;
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        Ok(())
    })
}

fn assert_decorator_panic_with_close_failure(
    args: &[&str],
    config: &PlainbaseConfig,
    operations: &mut OfflineStoreOperations,
    decoration_failure: &'static str,
    close_failure: &'static str,
) {
    let output = CommandOutputFixture::default();
    let payload = Arc::new(decoration_failure);
    operations.close_object = Arc::new(move |store| {
        store.close();
        Err(io::Error::other(close_failure).into())
    });
    let result = catch_unwind(AssertUnwindSafe(|| {
        AdoptCommand::run_with(
            &argv(args),
            config,
            |_, _| panic_any(Arc::clone(&payload)),
            &output.output,
            operations,
        )
    }));
    let received = result
        .expect_err("the decorator panic must leave adoption")
        .downcast::<Arc<&str>>()
        .expect("the original panic payload must survive cleanup");
    assert!(Arc::ptr_eq(&received, &payload));
    assert_eq!(**received, decoration_failure);
    assert_eq!(
        output.stderr(),
        format!("adopt: cleanup failed for object store transport: {close_failure}\n")
    );
}

#[test]
fn preview_preserves_a_decorator_error_and_suppresses_the_ordinary_raw_close_failure()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        let config = object_config(base, UNUSED_OBJECT_ENDPOINT);
        let mut fixture = OfflineStoreFixture::default();
        let mut operations = fixture.operations();
        let connection = PreviewConnection::observe(&mut operations);
        let hydrate_calls = count_hydration(&mut operations);
        assert_decorator_panic_with_close_failure(
            PREVIEW_ARGS,
            &config,
            &mut operations,
            "preview decoration failed",
            "preview raw close failed",
        );

        assert_preview_left_no_state(&config, &fixture, &hydrate_calls)?;
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        fixture.close()?;
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        Ok(())
    })
}

#[test]
fn preview_closes_its_static_driver_when_raw_object_cleanup_fails()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        let config = object_config(base, UNUSED_OBJECT_ENDPOINT);
        let mut fixture = OfflineStoreFixture::default();
        let mut operations = fixture.operations();
        let connection = PreviewConnection::observe(&mut operations);
        operations.close_object = Arc::new(|store| {
            store.close();
            Err(io::Error::other("preview close failed").into())
        });
        let output = CommandOutputFixture::default();
        let failure = AdoptCommand::run_with(
            &argv(PREVIEW_ARGS),
            &config,
            |_, store| Arc::new(ObservedStore::new(store)),
            &output.output,
            &operations,
        )
        .expect_err("raw close failure must leave an otherwise successful preview");

        assert_eq!(
            compat::error_chain(failure.as_ref()),
            "preview close failed"
        );
        assert!(failure.source().is_none());
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        fixture.close()?;
        connection.assert_closed(&fixture)?;
        assert_client_closed(&fixture);
        assert_driver_closed(&fixture);
        Ok(())
    })
}

#[test]
fn object_adopt_uses_the_default_high_level_store_ignores_content_dir_and_closes_the_raw_store()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        with_empty_list_endpoint(|endpoint| {
            let mut config = object_config(base, endpoint);
            config.content_dir = config.data_dir.join("ignored-content");
            let mut fixture = OfflineStoreFixture::default();
            let mut operations = fixture.production_operations();
            let local_opens = Arc::new(Mutex::new(Vec::new()));
            let seen_local = Arc::clone(&local_opens);
            let open_local = operations.open_local;
            operations.open_local = Arc::new(move |inputs| {
                seen_local.lock().unwrap().push(inputs.root_name.clone());
                open_local(inputs)
            });
            let object_opens = Arc::new(AtomicUsize::new(0));
            let seen_object = Arc::clone(&object_opens);
            let open_object = operations.open_object;
            operations.open_object =
                Arc::new(move |config, ignore_rules, is_dirty, rows_at_start| {
                    seen_object.fetch_add(1, Ordering::SeqCst);
                    open_object(config, ignore_rules, is_dirty, rows_at_start)
                });
            let closes = Arc::new(AtomicUsize::new(0));
            let seen_close = Arc::clone(&closes);
            let close_object = operations.close_object;
            operations.close_object = Arc::new(move |store| {
                seen_close.fetch_add(1, Ordering::SeqCst);
                close_object(store)
            });
            let output = CommandOutputFixture::default();
            assert_eq!(
                AdoptCommand::run_with(
                    &[],
                    &config,
                    |_, store| store,
                    &output.output,
                    &operations
                )?,
                0
            );

            let mirror = config.data_dir.join("mirror");
            let stdout = output.stdout();
            assert!(
                stdout.contains(&format!("adopt: 0 page(s) under {}", mirror.display())),
                "{stdout}"
            );
            assert_eq!(object_opens.load(Ordering::SeqCst), 1);
            assert!(local_opens.lock().unwrap().is_empty());
            let stores = fixture.stores();
            let [store] = stores.as_slice() else {
                panic!("expected exactly one raw object store, got {stores:?}");
            };
            assert_eq!(store.transport_state_for_test(), Some((true, true)));
            assert_eq!(closes.load(Ordering::SeqCst), 1);
            assert_driver_closed(&fixture);
            assert!(config.app_database_path().try_exists()?);
            assert!(mirror.try_exists()?);

            fixture.close()?;
            assert_eq!(closes.load(Ordering::SeqCst), 1);
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

#[test]
fn mutating_adopt_preserves_a_decorator_error_and_suppresses_the_ordinary_raw_close_failure()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        with_empty_list_endpoint(|endpoint| {
            let config = object_config(base, endpoint);
            for args in MUTATING_ARGS {
                let mut fixture = OfflineStoreFixture::default();
                let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
                let locks = CloseLocks::observe(&fixture, &config.data_dir, parent);
                let mut operations = fixture.operations();
                assert_decorator_panic_with_close_failure(
                    args,
                    &config,
                    &mut operations,
                    "decoration failed",
                    "raw close failed",
                );

                assert_client_closed(&fixture);
                assert_driver_closed(&fixture);
                locks.assert_held_until_closed(&config.data_dir, parent)?;
                fixture.close()?;
                assert_client_closed(&fixture);
                assert_driver_closed(&fixture);
            }
            Ok(())
        })
    })
}

#[test]
fn mutating_adopt_propagates_a_raw_object_close_failure_after_driver_cleanup_and_lock_release()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        with_empty_list_endpoint(|endpoint| {
            let config = object_config(base, endpoint);
            let parent = Stage0cParentDeadline::new(Duration::from_secs(30))?;
            let mut fixture = OfflineStoreFixture::default();
            let data_dir = config.data_dir.clone();
            let events = Arc::new(Mutex::new(Vec::new()));
            let observed = Arc::clone(&events);
            let record_close = move |resource| {
                // An independent process observes the OS lock during each close.
                let state = probe_data_dir_lock(&data_dir, parent, None);
                observed.lock().unwrap().push((resource, state));
            };
            let driver_close = record_close.clone();
            fixture.on_driver_close(move || {
                driver_close("driver-close");
                Ok(())
            });
            let mut operations = fixture.operations();
            let close_object = operations.close_object;
            operations.close_object = Arc::new(move |store| {
                record_close("object-close");
                close_object(store)?;
                Err(io::Error::other("raw close failed").into())
            });
            let output = CommandOutputFixture::default();
            let failure =
                AdoptCommand::run_with(&[], &config, |_, store| store, &output.output, &operations)
                    .expect_err("the raw close failure must leave adoption");

            assert_eq!(compat::error_chain(failure.as_ref()), "raw close failed");
            assert!(failure.source().is_none());
            let closes = std::mem::take(&mut *events.lock().unwrap());
            let closes = closes
                .into_iter()
                .map(|(resource, state)| state.map(|state| (resource, state)))
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(closes, [("object-close", "HELD"), ("driver-close", "HELD")]);
            assert_eq!(
                probe_data_dir_lock(&config.data_dir, parent, None)?,
                "AVAILABLE"
            );
            assert_client_closed(&fixture);
            assert_driver_closed(&fixture);
            fixture.close()?;
            assert_client_closed(&fixture);
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

#[test]
fn adopt_closes_the_raw_object_store_when_the_list_endpoint_refuses_hydration()
-> Result<(), CommandFixtureError> {
    with_cli_tree(|base| {
        with_list_refusal_endpoint(|endpoint, requests| {
            let config = object_config(base, endpoint);
            let mut fixture = OfflineStoreFixture::default();
            let output = CommandOutputFixture::default();
            assert_eq!(
                AdoptCommand::run_with(
                    &[],
                    &config,
                    |_, store| store,
                    &output.output,
                    &fixture.operations(),
                )?,
                1
            );
            assert!(requests.load(Ordering::SeqCst) > 0);
            assert_client_closed(&fixture);
            assert_driver_closed(&fixture);
            fixture.close()?;
            assert_client_closed(&fixture);
            assert_driver_closed(&fixture);
            Ok(())
        })
    })
}

#[test]
fn the_same_id_in_two_roots_is_legal_per_root_each_root_keeps_and_materializes_its_own_claim_no_cross_root_steal()
-> Result<(), CommandFixtureError> {
    with_two_root_cli_tree(|config, handbook| {
        let output = CommandOutputCapture::default();
        let extra = RootName::require("handbook")?;
        assert_eq!(run_adopt(&[], config, &output)?, 0);
        // A map-only claim and a frontmatter claim in separate roots are independent.
        let shared = binding(config, extra.clone(), "onboarding.md")?;
        let claimant = config.content_dir.join("claimant.md");
        let template = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/adopt_command/claimant.md"
        ));
        assert_eq!(template.matches("{{id}}").count(), 1);
        write_page(&claimant, &template.replace("{{id}}", &shared.to_string()))?;

        assert_eq!(run_adopt(&["--write-ids"], config, &output)?, 0);

        let expected = format!("id: {shared}");
        assert_eq!(binding(config, RootName::PRIMARY, "claimant.md")?, shared);
        assert!(fs::read_to_string(claimant)?.contains(&expected));
        assert_eq!(binding(config, extra, "onboarding.md")?, shared);
        assert!(fs::read_to_string(handbook.join("onboarding.md"))?.contains(&expected));
        Ok(())
    })
}

#[test]
fn adopt_refuses_exit_1_when_a_configured_root_is_not_available_a_skipped_root_is_a_root_whose_permalinks_die()
-> Result<(), CommandFixtureError> {
    with_two_root_cli_tree(|config, handbook| {
        fs::remove_dir_all(handbook)?;
        let output = CommandOutputFixture::default();
        assert_eq!(
            AdoptCommand::run(&argv(&["--write-ids"]), config, &output.output)?,
            1
        );
        let stderr = output.stderr();
        assert!(
            stderr.contains("adopt: root 'handbook' is not available"),
            "{stderr}"
        );
        assert!(
            stderr.contains("would then cost that root every permalink and citation"),
            "{stderr}"
        );
        // Stopping before the first write avoids leaving the operator a half-adopted corpus.
        assert!(!fs::read_to_string(config.content_dir.join("plain.md"))?.contains("id: "));
        Ok(())
    })
}
