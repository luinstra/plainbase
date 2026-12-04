//! Managed root commands persist additions and removals while preserving operator-owned configuration.

use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_cli::cli::RootCommand;
use plainbase_config::{InvocationInputs, ManagedRootsFile, PlainbaseConfig};
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
use plainbase_fs::{DataDirLock, Marker, close_file};
use tempfile::TempDir;

#[path = "support/command.rs"]
pub mod command;

#[derive(Debug)]
pub struct RootWorld {
    _temporary: TempDir,
    pub base: PathBuf,
    pub state: PathBuf,
    pub content: PathBuf,
    pub env: IndexMap<String, String>,
    pub roots: PathBuf,
}

impl RootWorld {
    pub fn inputs(&self) -> io::Result<InvocationInputs> {
        InvocationInputs::capture_for(self.env.clone())
    }

    pub fn extra(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.base.join(name);
        if !path.try_exists()? {
            fs::create_dir(&path)?;
        }
        Ok(path)
    }

    pub fn add(&self, name: &str) -> io::Result<Vec<OsString>> {
        Ok(vec!["add".into(), name.into(), self.extra(name)?.into()])
    }

    pub fn call(
        &self,
        args: &[OsString],
        environment: Option<IndexMap<String, String>>,
    ) -> RootResult {
        let output = command::CommandOutputFixture::default();
        let status = RootCommand::run(
            args,
            environment.unwrap_or_else(|| self.env.clone()),
            &output.output,
        );
        RootResult {
            status,
            out: output.stdout(),
            err: output.stderr(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootResult {
    pub status: i32,
    pub out: String,
    pub err: String,
}

pub fn root_fixture(
    names: &[&str],
    extra_environment: IndexMap<String, String>,
) -> Result<RootWorld, Box<dyn Error + Send + Sync>> {
    let temporary = tempfile::Builder::new()
        .prefix("pb-enrolled-root")
        .tempdir()?;
    let base = temporary.path().canonicalize()?;
    let state = base.join("state");
    let content = base.join("content");
    fs::create_dir(&state)?;
    fs::create_dir(&content)?;
    let mut env = IndexMap::new();
    for (key, path) in [("DATA_DIR", &state), ("CONTENT_DIR", &content)] {
        let value = path.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("fixture path is not valid UTF-8: {path:?}"),
            )
        })?;
        env.insert(key.to_owned(), value.to_owned());
    }
    env.extend(extra_environment);
    let world = RootWorld {
        _temporary: temporary,
        base,
        roots: state.join(PlainbaseConfig::MANAGED_ROOTS_FILE),
        state,
        content,
        env,
    };
    if !names.is_empty() {
        // Seed an existing topology directly so a setup command cannot mask fixture errors.
        let mut roots = Vec::with_capacity(names.len());
        for name in names {
            let root_name = RootName::of(name).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid root name '{name}'"),
                )
            })?;
            let directory = world.extra(name)?;
            roots.push(Root::new(
                root_name,
                RootBackend::Local { path: directory },
                false,
                HistoryMode::Off,
            ));
        }
        let text = ManagedRootsFile::serialize(&roots)?;
        let mut file = File::create(&world.roots)?;
        let written = file.write_all(text.as_bytes());
        written.and(close_file(file))?;
    }
    Ok(world)
}

#[derive(Debug, PartialEq, Eq)]
pub struct RootFile {
    bytes: Vec<u8>,
    inode: u64,
    permissions: u32,
}

pub fn root_tree(base: &Path) -> io::Result<IndexMap<PathBuf, RootFile>> {
    fn visit(base: &Path, path: &Path, files: &mut IndexMap<PathBuf, RootFile>) -> io::Result<()> {
        // A file link contributes its target's attributes. A directory link must never
        // turn a snapshot of this fixture into a walk of another directory.
        if fs::symlink_metadata(path)?.is_dir() {
            for entry in fs::read_dir(path)? {
                visit(base, &entry?.path(), files)?;
            }
        } else if let Ok(metadata) = fs::metadata(path)
            && metadata.is_file()
        {
            let relative = path.strip_prefix(base).map_err(io::Error::other)?;
            files.insert(
                relative.to_owned(),
                RootFile {
                    bytes: fs::read(path)?,
                    inode: metadata.ino(),
                    permissions: metadata.permissions().mode() & 0o777,
                },
            );
        }
        Ok(())
    }

    let mut files = IndexMap::new();
    visit(base, base, &mut files)?;
    Ok(files)
}

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

const OPERATOR_ROOTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/enrolled_root_command/operator_roots.toml"
));

#[test]
fn add_previews_without_writes_then_stages_pending_before_exact_roots_while_preserving_accepted_authority()
-> TestResult {
    let world = root_fixture(&[], IndexMap::new())?;
    let mut args = world.add("extra")?;
    args.push("--editable".into());
    let added = world.call(&args, None);
    assert_eq!(added.status, 0, "{}", added.err);

    let config = world.inputs()?.load()?;
    let editable: Vec<_> = config
        .roots
        .list()
        .iter()
        .filter(|root| root.name.value() == "extra")
        .map(|root| root.editable)
        .collect();
    assert_eq!(editable, [true]);
    assert_eq!(
        fs::metadata(&world.roots)?.permissions().mode() & 0o777,
        0o600
    );
    Ok(())
}

#[test]
fn remove_preserves_survivor_ordering_and_the_final_managed_file_is_absent_on_repeated_confirmation()
-> TestResult {
    for names in [&["first", "middle", "last"][..], &["middle"][..]] {
        let world = root_fixture(names, IndexMap::new())?;
        let removed = world.call(&["remove".into(), "middle".into()], None);
        assert_eq!(removed.status, 0, "{}", removed.err);

        let expected: Vec<_> = std::iter::once("docs")
            .chain(names.iter().copied().filter(|name| *name != "middle"))
            .collect();
        let config = world.inputs()?.load()?;
        let actual: Vec<_> = config
            .roots
            .list()
            .iter()
            .map(|root| root.name.value())
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(world.roots.try_exists()?, names.len() > 1);
    }
    Ok(())
}

#[test]
fn markers_writer_ownership_readonly_sidecars_and_legacy_review_flags_preserve_their_respective_authority()
-> TestResult {
    let world = root_fixture(&[], IndexMap::new())?;
    let args = world.add("extra")?;
    let lock = DataDirLock::try_acquire(&world.state, Marker::DataDir)?
        .ok_or_else(|| io::Error::other("fixture could not hold plainbase.lock"))?;

    let added = world.call(&args, None);
    assert_eq!(added.status, 0, "{}", added.err);
    let removed = world.call(&["remove".into(), "extra".into()], None);
    assert_eq!(removed.status, 0, "{}", removed.err);
    lock.release()?;
    Ok(())
}

#[test]
fn enrolled_intended_launch_requires_a_clean_boot_and_removal_may_repair_an_unavailable_accepted_root_without_git_init()
-> TestResult {
    let world = root_fixture(&["extra"], IndexMap::new())?;
    fs::remove_dir(world.extra("extra")?)?;

    let removed = world.call(&["remove".into(), "extra".into()], None);
    assert_eq!(removed.status, 0, "{}", removed.err);
    assert!(!world.roots.try_exists()?);
    Ok(())
}

#[test]
fn operator_owned_roots_malformed_review_arguments_and_raw_literal_opt_out_never_cause_enrolled_publication()
-> TestResult {
    let world = root_fixture(&[], IndexMap::new())?;
    let operator = world.state.join("plainbase.toml");
    let text = OPERATOR_ROOTS
        .replace("__CONTENT_PATH__", &serde_json::to_string(&world.content)?)
        .replace(
            "__OPERATOR_PATH__",
            &serde_json::to_string(&world.extra("operator")?)?,
        );
    let mut file = File::create(&operator)?;
    let written = file.write_all(text.as_bytes());
    written.and(close_file(file))?;

    // A normal mutation can create its coordination marker even if it refuses the edit.
    DataDirLock::try_acquire(&world.state, Marker::Roots)?
        .ok_or_else(|| io::Error::other("fixture could not create roots.lock"))?
        .release()?;
    let before = root_tree(&world.base)?;
    let refused = world.call(&["remove".into(), "operator".into()], None);
    assert_eq!(refused.status, 1, "{}", refused.err);
    assert_eq!(root_tree(&world.base)?, before);

    let operator_bytes = fs::read(&operator)?;
    let original = world.inputs()?.load()?;
    let original_order: Vec<_> = original
        .roots
        .list()
        .iter()
        .map(|root| root.name.value())
        .collect();

    let added = world.call(&world.add("extra")?, None);
    assert_eq!(added.status, 0, "{}", added.err);
    assert_eq!(fs::read(&operator)?, operator_bytes);
    let reloaded = world.inputs()?.load()?;
    let actual: Vec<_> = reloaded
        .roots
        .list()
        .iter()
        .map(|root| root.name.value())
        .collect();
    assert_eq!(actual, [original_order.as_slice(), &["extra"]].concat());
    Ok(())
}

#[test]
fn review_flags_after_a_complete_history_option_retain_preview_and_confirmation() -> TestResult {
    let world = root_fixture(&[], IndexMap::new())?;
    let mut args = world.add("extra")?;
    args.extend(["--history".into(), "off".into()]);
    let added = world.call(&args, None);
    assert_eq!(added.status, 0, "{}", added.err);

    let config = world.inputs()?.load()?;
    let history: Vec<_> = config
        .roots
        .list()
        .iter()
        .filter(|root| root.name.value() == "extra")
        .map(|root| root.history)
        .collect();
    assert_eq!(history, [HistoryMode::Off]);
    Ok(())
}
