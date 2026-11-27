//! Port of `server/src/test/kotlin/com/plainbase/frameworks/cli/AdoptCommandTest.kt`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use plainbase_cli::cli::{
    AdoptCommand, CommandEventSink, CommandOutputError, ExtraRootNotLocal, WriteIntent,
};
use plainbase_cli::runtime::OfflineStoreOperations;
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin, StorageBackend, StorageConfig};
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, StoreError};
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, RootedPath};
use plainbase_fs::{DataDirLock, Marker, close_file};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use tracing::Level;

#[path = "support/command.rs"]
pub mod command;
#[path = "support/log_capture.rs"]
mod log_capture;

use command::{
    CommandFixtureError, CommandOutputCapture, CommandOutputFixture, with_list_refusal_endpoint,
    with_retained_directories,
};
use log_capture::{LogCapture, captured};

const TREE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/adopt_command/cli_tree.json"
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
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    AdoptCommand::run(&args, config, &capture.current())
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
            kt::decode_to_string(&fs::read(config.content_dir.join("plain.md"))?).contains("id: ")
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
                let report = case["report"].as_str().expect("fixture mode report");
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
        assert!(kt::decode_to_string(&fs::read(handbook.join("onboarding.md"))?).contains("id: "));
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
    const SECRET: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/adopt_command/secret.md"
    ));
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
        assert!(!kt::decode_to_string(&fs::read(secret)?).contains("id: "));
        Ok(())
    })
}
