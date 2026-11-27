//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/AdoptCommandNativeTest.kt`.
//!
//! Exercise the real adopt entry with a fresh file-backed database and ordinary content files,
//! so the test covers schema creation, the local store, the patcher, and durable identity rows.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Write;

use plainbase_cli::cli::AdoptCommand;
use plainbase_config::PlainbaseConfig;
use plainbase_fs::close_file;
use plainbase_store::sqldelight::DatabaseFactory;

#[path = "support/command.rs"]
pub mod command;
#[path = "support/db.rs"]
pub mod db;

use command::{CommandFixtureError, NativeCommandOutputCapture};
use db::query_long;

const PAGES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/adopt_command/native_pages.json"
));

#[test]
fn adopt_write_ids_assigns_16_byte_ids_and_a_second_run_performs_zero_writes()
-> Result<(), CommandFixtureError> {
    let content = tempfile::Builder::new()
        .prefix("pb-native-adopt-content")
        .tempdir()?;
    let data = tempfile::Builder::new()
        .prefix("pb-native-adopt-data")
        .tempdir()?;
    let pages: Vec<(&str, String)> = serde_json::from_str(PAGES)?;
    assert_eq!(pages.len(), 2);
    for (page, text) in &pages {
        let mut file = File::create(content.path().join(page))?;
        file.write_all(text.as_bytes()).and(close_file(file))?;
    }
    let config = PlainbaseConfig::new(
        content.path().to_owned(),
        data.path().to_owned(),
        "127.0.0.1".to_owned(),
        0,
    );
    let capture = NativeCommandOutputCapture::default();
    let run = || {
        capture.capture_stdout(|scope| {
            assert_eq!(
                AdoptCommand::run(&[OsString::from("--write-ids")], &config, &scope.current())
                    .expect("adopt returned an error"),
                0
            );
        })
    };

    let first = run();
    assert!(first.contains("intent: write id"), "{first}");
    for (page, _) in &pages {
        assert!(
            fs::read_to_string(content.path().join(page))?.contains("id: "),
            "{page} not materialized"
        );
    }

    // Read the persisted width below the typed ID adapter, which could hide the encoding.
    let database = DatabaseFactory::create_driver(&config.app_database_path())?;
    let counts = database.autocommit::<_, CommandFixtureError>(|connection| {
        Ok((
            query_long(connection, "SELECT count(*) FROM id_map")?,
            query_long(
                connection,
                "SELECT count(*) FROM id_map WHERE length(id) != 16",
            )?,
        ))
    });
    let closed = database.close();
    let (count, wrong_width) = counts?;
    closed?;
    assert_eq!(count, 2);
    assert_eq!(wrong_width, 0);

    // A repeat run must announce no write intent and leave every byte in place.
    let bytes_after_first = pages
        .iter()
        .map(|(page, _)| fs::read(content.path().join(page)))
        .collect::<Result<Vec<_>, _>>()?;
    let second = run();
    assert!(
        !second.contains("intent:"),
        "second adopt run intended a write:\n{second}"
    );
    for ((page, _), before) in pages.iter().zip(bytes_after_first) {
        assert_eq!(
            before,
            fs::read(content.path().join(page))?,
            "{page} changed on the second run"
        );
    }
    content.close()?;
    data.close()?;
    Ok(())
}
