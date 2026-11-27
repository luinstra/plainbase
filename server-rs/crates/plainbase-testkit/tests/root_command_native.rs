//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/RootCommandNativeTest.kt`.
//!
//! The root command round trip crosses the Git process boundary and exercises atomic publication,
//! removal, and configuration parsing from both a candidate string and an installed file.

use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::cli::RootCommand;
use plainbase_config::{
    ConfigLoader, InvocationInputs, ManagedRootsFile, PlainbaseConfig, RootsConfig, RootsOrigin,
};
use plainbase_domain::{kt, root::RootName};
use plainbase_fs::close_file;

#[path = "support/command.rs"]
pub mod command;
use command::NativeCommandOutputCapture;

const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native/readme.md"
));
const NOTES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native/n.md"
));
const OPERATOR: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native/plainbase.toml"
));
const NOTES_BACKUP: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native/notes-roots.conf.bak"
));
const TWO_ROOTS_BACKUP: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native/two-roots.conf.bak"
));

pub fn capture_stdout(block: impl FnOnce(&NativeCommandOutputCapture)) -> String {
    NativeCommandOutputCapture::default().capture_stdout(block)
}

fn write_fixture(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(text.as_bytes());
    written.and(close_file(file))
}

fn run(args: &[OsString], inputs: &InvocationInputs, capture: &NativeCommandOutputCapture) -> i32 {
    RootCommand::run(args, inputs.environment().clone(), &capture.current())
}

fn root_names(roots: &RootsConfig) -> Vec<&str> {
    roots.list().iter().map(|root| root.name.value()).collect()
}

#[test]
fn add_then_list_then_remove_end_to_end_and_the_loader_agrees_at_every_step()
-> Result<(), Box<dyn Error>> {
    let base = tempfile::Builder::new()
        .prefix("pb-root-native")
        .tempdir()?;
    let data = base.path().join("data");
    let content = base.path().join("content");
    let notes = base.path().join("notes");
    fs::create_dir(&data)?;
    fs::create_dir(&content)?;
    fs::create_dir(&notes)?;
    write_fixture(&content.join("readme.md"), README)?;
    write_fixture(&notes.join("n.md"), NOTES)?;

    let inputs = InvocationInputs::capture_for(IndexMap::from([
        ("DATA_DIR".into(), data.display().to_string()),
        ("CONTENT_DIR".into(), content.display().to_string()),
    ]))?;
    let managed = data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    let added = capture_stdout(|capture| {
        assert_eq!(
            run(
                &[
                    "add".into(),
                    "notes".into(),
                    notes.as_os_str().into(),
                    "--editable".into()
                ],
                &inputs,
                capture
            ),
            0
        );
    });
    assert!(managed.try_exists()?);
    assert!(
        added.contains(notes.to_string_lossy().as_ref()),
        "the absolute path must be printed: {added}"
    );
    assert!(added.contains("restart the server to apply"), "{added}");
    let after_add = inputs.load()?.roots;
    assert_eq!(root_names(&after_add), ["docs", "notes"]);
    assert_eq!(
        after_add
            .extras()
            .map(|root| root.editable)
            .collect::<Vec<_>>(),
        [true]
    );
    assert_eq!(after_add.origin, RootsOrigin::Explicit);
    let expected = ConfigLoader::from_env_and_candidate_roots(
        None,
        inputs.environment(),
        inputs.legacy_probe_dir(),
        inputs.cwd(),
    )?;

    let listed = capture_stdout(|capture| {
        assert_eq!(run(&["list".into()], &inputs, capture), 0);
    });
    assert!(listed.contains("notes"), "{listed}");
    assert!(
        listed.contains(PlainbaseConfig::MANAGED_ROOTS_FILE),
        "managed provenance must be shown: {listed}"
    );
    assert!(
        listed.contains("CONTENT_DIR"),
        "the synthesized primary comes from CONTENT_DIR: {listed}"
    );
    assert!(
        listed.contains("/healthz"),
        "live state comes from the running server: {listed}"
    );

    // Removing the last managed file restores the configuration from the operator's inputs alone.
    capture_stdout(|capture| {
        assert_eq!(run(&["remove".into(), "notes".into()], &inputs, capture), 0);
    });
    assert!(!managed.try_exists()?);
    assert_eq!(inputs.load()?, expected);
    Ok(())
}

#[test]
fn removing_the_last_managed_root_with_a_regular_backup_refuses_and_preserves_both_files()
-> Result<(), Box<dyn Error>> {
    let base = tempfile::Builder::new()
        .prefix("pb-root-native-backup")
        .tempdir()?;
    let data = base.path().join("data");
    let content = base.path().join("content");
    let notes = base.path().join("notes");
    fs::create_dir(&data)?;
    fs::create_dir(&content)?;
    fs::create_dir(&notes)?;
    write_fixture(&content.join("readme.md"), README)?;
    write_fixture(&notes.join("n.md"), NOTES)?;

    let inputs = InvocationInputs::capture_for(IndexMap::from([
        ("DATA_DIR".into(), data.display().to_string()),
        ("CONTENT_DIR".into(), content.display().to_string()),
    ]))?;
    let managed = data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    capture_stdout(|capture| {
        assert_eq!(
            run(
                &[
                    "add".into(),
                    "notes".into(),
                    notes.as_os_str().into(),
                    "--editable".into()
                ],
                &inputs,
                capture
            ),
            0
        );
    });
    // A converted installation can retain a backup of its old managed roots.
    let backup = data.join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_BACKUP_FILE);
    write_fixture(
        &backup,
        &NOTES_BACKUP.replace("NOTES_PATH", &notes.display().to_string()),
    )?;
    let live_before = fs::read(&managed)?;
    let backup_before = fs::read(&backup)?;
    let before = inputs.load()?;
    let managed_notes = IndexSet::from([RootName::require("notes")?]);
    assert_eq!(root_names(&before.roots), ["docs", "notes"]);
    assert_eq!(before.roots.managed, managed_notes);

    let mut exit = -1;
    let mut stdout = String::new();
    let stderr = NativeCommandOutputCapture::default().capture_stderr(|capture| {
        stdout = capture.capture_stdout(|capture| {
            exit = run(&["remove".into(), "notes".into()], &inputs, capture);
        });
    });
    // Collect the reload result before asserting the refusal so a failure shows the on-disk outcome too.
    let live_exists_after = managed.try_exists()?;
    let live_after = live_exists_after.then(|| fs::read(&managed)).transpose()?;
    let next_load = inputs.load();
    let next_load_receipt = match &next_load {
        Ok(loaded) => format!(
            "success:{:?}:{:?}",
            loaded.roots.origin,
            root_names(&loaded.roots)
        ),
        Err(failure) => format!("failure:{}", kt::error_chain(failure)),
    };
    let live_bytes_after = live_after
        .as_ref()
        .map_or_else(|| "absent".to_owned(), |bytes| bytes.len().to_string());
    assert_eq!(
        exit, 1,
        "exit={exit}, stdout={stdout}, stderr={stderr}, liveExistsAfter={live_exists_after}, liveBytesAfter={live_bytes_after}, nextLoad={next_load_receipt}"
    );
    assert_eq!(stdout, "");
    assert_eq!(
        kt::lines(&stderr).filter(|line| !line.is_empty()).last(),
        Some(
            "root remove: Resolve the old roots.conf.bak backup before removing the last managed root."
        )
    );
    assert_eq!(live_after.as_deref(), Some(live_before.as_slice()));
    assert_eq!(fs::read(&backup)?, backup_before);
    let loaded = next_load?;
    assert_eq!(root_names(&loaded.roots), ["docs", "notes"]);
    assert_eq!(loaded.roots.managed, managed_notes);
    Ok(())
}

#[test]
fn the_operators_plainbase_conf_is_never_opened_for_writing_asserted_on_the_bytes_under_the_native_image()
-> Result<(), Box<dyn Error>> {
    let base = tempfile::Builder::new()
        .prefix("pb-root-native-untouched")
        .tempdir()?;
    let data = base.path().join("data");
    let content = base.path().join("content");
    let notes = base.path().join("notes");
    let archive = base.path().join("archive");
    fs::create_dir(&data)?;
    fs::create_dir(&content)?;
    fs::create_dir(&notes)?;
    fs::create_dir(&archive)?;
    write_fixture(&content.join("readme.md"), README)?;

    let operator = data.join("plainbase.toml");
    write_fixture(
        &operator,
        &OPERATOR
            .trim_end_matches('\n')
            .replace("CONTENT_PATH", &content.display().to_string()),
    )?;
    let operator_before = fs::read(&operator)?;
    let inputs = InvocationInputs::capture_for(IndexMap::from([(
        "DATA_DIR".into(),
        data.display().to_string(),
    )]))?;
    capture_stdout(|capture| {
        assert_eq!(
            run(
                &["add".into(), "notes".into(), notes.as_os_str().into()],
                &inputs,
                capture
            ),
            0
        );
    });
    capture_stdout(|capture| {
        assert_eq!(
            run(
                &["add".into(), "archive".into(), archive.as_os_str().into()],
                &inputs,
                capture
            ),
            0
        );
    });
    let before = inputs.load()?;
    let managed = data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    let backup = data.join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_BACKUP_FILE);
    let backup_text = TWO_ROOTS_BACKUP
        .replace("NOTES_PATH", &notes.display().to_string())
        .replace("ARCHIVE_PATH", &archive.display().to_string());
    write_fixture(&backup, &backup_text)?;

    let survivors: Vec<_> = before
        .roots
        .list()
        .iter()
        .filter(|root| before.roots.managed.contains(&root.name) && root.name.value() != "notes")
        .cloned()
        .collect();
    let candidate = ManagedRootsFile::serialize(&survivors)?;
    let expected = ConfigLoader::from_env_and_candidate_roots(
        Some(&candidate),
        inputs.environment(),
        inputs.legacy_probe_dir(),
        inputs.cwd(),
    )?;
    capture_stdout(|capture| {
        assert_eq!(run(&["remove".into(), "notes".into()], &inputs, capture), 0);
    });

    assert_eq!(
        fs::read(&operator)?,
        operator_before,
        "`plainbase root` changed the operator's plainbase.toml bytes"
    );
    assert_eq!(inputs.load()?, expected);
    assert!(managed.try_exists()?);
    assert_eq!(
        inputs.load()?.roots.managed,
        IndexSet::from([RootName::require("archive")?])
    );
    Ok(())
}
