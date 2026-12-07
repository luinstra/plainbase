//! The offline `root` topology command.
//!
//! Topology changes publish only the managed roots artifact, after the real loader and
//! boot gate validate the candidate over the configuration read under the roots lock.

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser, Subcommand};
use indexmap::IndexMap;
use plainbase_config::{
    ConfigBootInspector, ConfigLoadError, ConfigLoader, InvocationInputs, ManagedRootsFile,
    ManagedRootsSerializeError, PlainbaseConfig, invocation_path,
};
use plainbase_domain::compat;
use plainbase_domain::page::PageId;
use plainbase_domain::root::{HistoryMode, ReservedSegments, Root, RootBackend, RootName};
use plainbase_fs::{DataDirLock, Marker, RealFileAtomics, root_is_traversable};

use crate::boot_gate_for;
use crate::cli::argv::render_command_help;
use crate::cli::{CommandOutput, TailKind, parse_tail};

type CommandFailure = Box<dyn Error + Send + Sync>;

/// Offline topology command. Restart applies the changes.
#[derive(Debug)]
pub struct RootCommand;

impl RootCommand {
    const BLANK_PATH: &str = "root add: the path is empty - an unset shell variable expands to nothing, and the CWD is not a root";

    pub(super) fn help_command() -> clap::Command {
        RootTail::command()
    }

    pub fn run_as_main(args: &[OsString], output: &dyn CommandOutput) -> i32 {
        Self::run_with(args, output, InvocationInputs::capture)
    }

    /// Injects invocation inputs so mutations still load their configuration under the lock.
    pub fn run(
        args: &[OsString],
        env: IndexMap<String, String>,
        output: &dyn CommandOutput,
    ) -> i32 {
        Self::run_with(args, output, || InvocationInputs::capture_for(env))
    }

    fn run_with(
        args: &[OsString],
        output: &dyn CommandOutput,
        capture: impl FnOnce() -> io::Result<InvocationInputs>,
    ) -> i32 {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if let Some(help) = render_command_help(Self::help_command, args) {
                output.result(help.trim_end_matches('\n'), true)?;
                return Ok(0);
            }
            // Argument refusal has no state authority and precedes even invocation path selection.
            let request = match Self::parse(args) {
                Ok(request) => request,
                Err(refusal) => {
                    match refusal {
                        RootParseRefusal::Clap(error) => {
                            output.error(error.to_string().trim_end_matches('\n'))?;
                        }
                        RootParseRefusal::Message(message) => output.error(&message)?,
                        RootParseRefusal::BlankPath => {
                            output.error(Self::BLANK_PATH)?;
                            output.error(&RootTail::command().render_usage().to_string())?;
                        }
                    }
                    return Ok(2);
                }
            };
            Self::execute(request, &capture()?, output)
        }));
        match outcome {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => {
                tracing::error!(error = %compat::error_chain(error.as_ref()), "root failed");
                1
            }
            Err(payload) => {
                let message = payload
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("non-string panic payload");
                tracing::error!(error = %message, "root failed");
                1
            }
        }
    }

    fn execute(
        request: RootArgs,
        inputs: &InvocationInputs,
        output: &dyn CommandOutput,
    ) -> Result<i32, CommandFailure> {
        let RootArgs::Mutating(request) = request else {
            return Self::list(inputs, output);
        };

        // Only the environment locates the lock. Reading a topology before locking would let
        // two individually valid, overlapping adds publish a topology neither checked.
        let data_dir = match ConfigLoader::data_dir_from(
            inputs.environment(),
            inputs.legacy_probe_dir(),
            inputs.cwd(),
        ) {
            Ok(data_dir) => data_dir,
            Err(error) => {
                output.error(&format!("root: {error}"))?;
                return Ok(1);
            }
        };
        let lock = match await_roots_coordination(|| {
            DataDirLock::try_acquire(&data_dir, Marker::Roots)
        }) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                let marker = data_dir.join(Marker::Roots.file_name());
                output.error(&format!(
                    "root: another `plainbase root` command is holding {}",
                    marker.display()
                ))?;
                return Ok(1);
            }
            Err(error) => {
                // When even the state directory cannot be searched, a lock cannot be acquired
                // to reach the loader. Report that observation without reading any config bytes.
                let path = data_dir.join("plainbase.toml");
                if let Err(probe) = fs::symlink_metadata(&path)
                    && probe.kind() != io::ErrorKind::NotFound
                {
                    output.error(&format!("root: {} cannot be read: {probe}", path.display()))?;
                    return Ok(1);
                }
                return Err(error.into());
            }
        };
        let outcome = Self::mutate(request, inputs, output);
        let release = lock.release();
        match outcome {
            Ok(status) => {
                release?;
                Ok(status)
            }
            Err(error) => {
                // Keep an operation failure primary if releasing the lock fails too.
                if let Err(release) = release {
                    tracing::error!(error = %compat::error_chain(&release), "root lock release failed");
                }
                Err(error)
            }
        }
    }

    fn mutate(
        request: RootMutation,
        inputs: &InvocationInputs,
        output: &dyn CommandOutput,
    ) -> Result<i32, CommandFailure> {
        let Some(config) = load("root", output, || inputs.load())? else {
            return Ok(1);
        };
        if config.public {
            output.error("root: cannot change managed roots in public mode")?;
            return Ok(1);
        }
        // Topology and provenance come from the same installed snapshot under the lock.
        let managed = config
            .roots
            .list()
            .iter()
            .filter(|root| config.roots.managed.contains(&root.name))
            .cloned()
            .collect();
        match request {
            RootMutation::Add(request) => Self::add(&config, inputs, managed, request, output),
            RootMutation::Remove { name } => Self::remove(&config, inputs, managed, &name, output),
        }
    }

    fn add(
        config: &PlainbaseConfig,
        inputs: &InvocationInputs,
        mut managed: Vec<Root>,
        request: RootAdd,
        output: &dyn CommandOutput,
    ) -> Result<i32, CommandFailure> {
        let name = &request.name;
        // Only a duplicate in the managed file belongs to the command. The loader owns
        // overlap with the operator file and reports it when loading the candidate.
        if let Some(existing) = managed.iter().find(|root| &root.name == name) {
            let path = existing
                .local_path()
                .map_or_else(|| "null".into(), path_text);
            output.error(&format!(
                "root add: root '{name}' already exists (path: {path})"
            ))?;
            return Ok(1);
        }

        // Normalization can erase a non-UTF-8 component followed by `..`.
        if request.path.to_str().is_none() {
            return Err(ManagedRootsSerializeError::NonUnicodePath { path: request.path }.into());
        }
        // Persist the declared absolute path so launching elsewhere cannot repoint the root.
        let path = invocation_path(&request.path, inputs.cwd());
        // Appending keeps the relative source precedence of every incumbent.
        managed.push(Root::new(
            name.clone(),
            RootBackend::Local { path: path.clone() },
            request.editable,
            request.history,
        ));
        let text = ManagedRootsFile::serialize(&managed)?;
        if !Self::gate(config, inputs, "add", Some(&text), output)? {
            return Ok(1);
        }
        // The lock marker may exist on a refusal. The candidate reaches disk only here.
        let managed_path = config.managed_roots_path();
        ManagedRootsFile::write_atomically(&managed_path, text.as_bytes(), &RealFileAtomics)?;
        output.result(
            &format!(
                "added root '{name}' -> {} (editable = {}, history = {})",
                path.display(),
                request.editable,
                request.history.name().to_ascii_lowercase()
            ),
            true,
        )?;
        output.result(&format!("written to {}", managed_path.display()), true)?;
        output.result("restart the server to apply.", true)?;
        Ok(0)
    }

    fn remove(
        config: &PlainbaseConfig,
        inputs: &InvocationInputs,
        mut managed: Vec<Root>,
        name: &RootName,
        output: &dyn CommandOutput,
    ) -> Result<i32, CommandFailure> {
        if !config.roots.list().iter().any(|root| &root.name == name) {
            output.error(&format!("root remove: no such root '{name}'"))?;
            return Ok(1);
        }
        if !config.roots.managed.contains(name) {
            output.error(&format!(
                "root remove: root '{name}' is declared in plainbase.toml, which `plainbase root` never \
                 writes - remove it there yourself."
            ))?;
            return Ok(1);
        }

        // Filtering keeps the survivors' ranks in relative order.
        managed.retain(|root| &root.name != name);
        let managed_path = config.managed_roots_path();
        let mut keep_empty = false;
        if managed.is_empty() {
            // A legacy backup must be resolved before the last managed root can be removed.
            let backup = config
                .data_dir
                .join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_BACKUP_FILE);
            let Some(backup_exists) = legacy_entry_exists(&backup, output)? else {
                return Ok(1);
            };
            if backup_exists {
                output.error(
                    "root remove: Resolve the old roots.conf.bak backup before removing the last managed root.",
                )?;
                return Ok(1);
            }
            let legacy = config
                .data_dir
                .join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE);
            let Some(legacy_exists) = legacy_entry_exists(&legacy, output)? else {
                return Ok(1);
            };
            // Keep an empty table beside the legacy file so startup cannot fall back to it.
            keep_empty = legacy_exists;
        }
        let text = (keep_empty || !managed.is_empty())
            .then(|| ManagedRootsFile::serialize(&managed))
            .transpose()?;
        if !Self::gate(config, inputs, "remove", text.as_deref(), output)? {
            return Ok(1);
        }
        if let Some(text) = text {
            ManagedRootsFile::write_atomically(&managed_path, text.as_bytes(), &RealFileAtomics)?;
            output.result(
                &format!("removed root '{name}' from {}", managed_path.display()),
                true,
            )?;
        } else {
            ManagedRootsFile::delete(&managed_path)?;
            output.result(
                &format!(
                    "removed root '{name}' (the last CLI-managed root; {} deleted)",
                    managed_path.display()
                ),
                true,
            )?;
        }
        // This command holds only the roots lock and cannot inspect persisted page bindings.
        output.result("restart the server to apply. Then:", true)?;
        output.result(
            "  - its pages keep their id_map / url_alias / page_checkpoint rows and become DETACHED; re-adding the \
             same name revives them, subject to the ADR-0011 D2 supersede rules.",
            true,
        )?;
        output.result(
            "  - IF THAT ROOT HELD EVERY PAGE BINDING IN THIS DATA_DIR, THE NEXT BOOT WILL REFUSE TO SERVE - it reads \
             as a DATA_DIR belonging to a different deployment. Re-add the root, or follow that refusal's remedy.",
            true,
        )?;
        output.result(
            "  - re-adding it later APPENDS its rank, which now decides SOURCE precedence only - per-root identity \
             means no id is taken from another root. Re-adding under a DIFFERENT name is NOT a free rename: every \
             rooted /p/{root}/{id} permalink and agent citation into this root changes with the name.",
            true,
        )?;
        Ok(0)
    }

    fn list(inputs: &InvocationInputs, output: &dyn CommandOutput) -> Result<i32, CommandFailure> {
        // One load is sufficient for lock-free listing because it carries provenance with topology.
        let Some(config) = load("root list", output, || inputs.load())? else {
            return Ok(1);
        };
        let headers = [
            "NAME",
            "PATH",
            "WRITES",
            "HISTORY",
            "DECLARED IN",
            "ON DISK",
        ];
        let mut rows = vec![headers.map(String::from)];
        for root in config.roots.list() {
            let path = root.local_path();
            rows.push([
                root.name.value().to_owned(),
                path.map_or_else(|| "(object)".into(), path_text),
                if root.editable {
                    "editable"
                } else {
                    "read-only"
                }
                .into(),
                root.history.name().to_ascii_lowercase(),
                provenance_of(&config, root).into(),
                on_disk(path).into(),
            ]);
        }
        // UTF-16 width preserves the emitted padding for paths with supplementary characters.
        let mut widths = [0; 6];
        for row in &rows {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = (*width).max(compat::utf16_len(cell));
            }
        }
        for row in rows {
            let cells = row.into_iter().zip(widths).map(|(mut cell, width)| {
                let padding = width - compat::utf16_len(&cell);
                cell.extend(std::iter::repeat_n(' ', padding));
                cell
            });
            let line = cells.collect::<Vec<_>>().join("  ");
            output.result(compat::trim_end(&line), true)?;
        }
        output.result("", true)?;
        output.result(
            "`ON DISK` is what this process can see right now - it is NOT serving state.",
            true,
        )?;
        output.result(
            &format!(
                "For live per-root availability, ask the running server: GET http://{}:{}/healthz",
                config.host, config.port
            ),
            true,
        )?;
        Ok(0)
    }

    fn gate(
        config: &PlainbaseConfig,
        inputs: &InvocationInputs,
        verb: &str,
        text: Option<&str>,
        output: &dyn CommandOutput,
    ) -> Result<bool, CommandFailure> {
        // The loader checks the exact artifact before either boot gate runs. In particular,
        // its object-mode refusal keeps the local gate out of object storage.
        let command = format!("root {verb}");
        let candidate = load(&command, output, || {
            ConfigLoader::from_env_and_candidate_roots(
                text,
                inputs.environment(),
                inputs.legacy_probe_dir(),
                inputs.cwd(),
            )
        })?;
        let Some(candidate) = candidate else {
            return Ok(false);
        };
        let refusals = boot_gate_for(&candidate)?.refusals;
        let baseline = boot_gate_for(config)?.refusals;
        // The same fault can name different paths before and after a topology change.
        // Compare structured keys and retain the candidate's order for diagnostics.
        let mut introduces_refusal = false;
        for refusal in &refusals {
            if !baseline.iter().any(|prior| prior.key() == refusal.key()) {
                output.error(&format!("{command}: {}", refusal.message))?;
                introduces_refusal = true;
            }
        }
        if introduces_refusal {
            return Ok(false);
        }
        for refusal in refusals {
            output.error(&format!(
                "{command}: WARNING: this config already refuses to boot, and this command did not cause it: {}",
                refusal.message
            ))?;
        }
        // An unmounted or mistyped extra can be valid and still serve 503. Carry the
        // server's warnings to the operator on the same stream as a refusal.
        for warning in ConfigBootInspector::roots_warnings(&candidate)? {
            output.error(&format!("{command}: WARNING: {warning}"))?;
        }
        Ok(true)
    }

    fn parse(args: &[OsString]) -> Result<RootArgs, RootParseRefusal> {
        let (leaf, tail) = args
            .split_first()
            .map_or((None, args), |(leaf, tail)| (leaf.to_str(), tail));
        let (leaf, tail, kind) = match leaf {
            Some("add") => (
                leaf,
                tail,
                TailKind::Flagged {
                    native_path: add_path_index(tail)?,
                },
            ),
            Some("remove") => (leaf, tail, TailKind::Flagless),
            Some("list") => (leaf, tail, TailKind::Empty),
            _ => (None, args, TailKind::Flagged { native_path: None }),
        };
        let parsed = parse_tail::<RootTail>(leaf, tail, kind).map_err(RootParseRefusal::Clap)?;
        let request = match parsed.leaf {
            RootLeaf::List => return Ok(RootArgs::List),
            RootLeaf::Remove { name } => RootMutation::Remove {
                name: root_name("remove", &name)?,
            },
            RootLeaf::Add {
                name,
                path,
                editable,
                history,
            } => {
                let name = root_name("add", &name)?;
                if ReservedSegments::is_reserved(&name) {
                    return Err(format!(
                        "root add: '{name}' is a reserved segment - Plainbase owns that top-level URL, or expects to"
                    ).into());
                }
                // Once made absolute a blank path is the working directory, which could
                // otherwise be accidentally served and made editable.
                if path.to_str().is_some_and(compat::is_blank) {
                    return Err(RootParseRefusal::BlankPath);
                }
                RootMutation::Add(RootAdd {
                    name,
                    path: path.into(),
                    editable,
                    history: history.last().copied().unwrap_or(HistoryMode::Off),
                })
            }
        };
        // One common check keeps an environment-selected primary from being frozen in the managed file.
        if request.name() == &RootName::PRIMARY {
            return Err(
                "root: 'docs' is never CLI-managed. Its directory comes from CONTENT_DIR, or from a [roots.docs] table you \
                 wrote yourself in plainbase.toml - freezing the CONTENT_DIR value one command happened to see \
                 would silently repoint docs on every container that boots with a different one.".to_owned().into()
            );
        }
        Ok(RootArgs::Mutating(request))
    }
}

fn load(
    command: &str,
    output: &dyn CommandOutput,
    resolve: impl FnOnce() -> Result<PlainbaseConfig, ConfigLoadError>,
) -> Result<Option<PlainbaseConfig>, CommandFailure> {
    let mut published = Ok(());
    let result = ConfigLoader::load_for_command(
        command,
        |message| published = output.error(&message),
        resolve,
    );
    published?;
    Ok(result?)
}

fn legacy_entry_exists(
    path: &Path,
    output: &dyn CommandOutput,
) -> Result<Option<bool>, CommandFailure> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(true)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Some(false)),
        Err(error) => {
            output.error(&format!(
                "root remove: {} cannot be read: {error}",
                path.display()
            ))?;
            Ok(None)
        }
    }
}

fn path_text(path: &Path) -> String {
    compat::decode_to_string(path.as_os_str().as_encoded_bytes())
}

fn on_disk(path: Option<&Path>) -> &'static str {
    // Use the same read-and-search predicate as the server. The directory check only
    // explains a negative verdict. An object root has no local tree to probe.
    match path {
        None => "n/a",
        Some(path) if root_is_traversable(path) => "present",
        Some(path) if path.is_dir() => "NOT READABLE",
        Some(_) => "NOT PRESENT",
    }
}

fn provenance_of(config: &PlainbaseConfig, root: &Root) -> &'static str {
    // Without an operator roots table, the synthesized primary is the only unmanaged root.
    if config.roots.managed.contains(&root.name) {
        PlainbaseConfig::MANAGED_ROOTS_FILE
    } else if config.roots.primary_declared {
        "plainbase.toml"
    } else {
        "CONTENT_DIR"
    }
}

/// Retries a caller's non-blocking roots lock acquisition within a bounded wait.
pub fn await_roots_coordination(
    mut acquire: impl FnMut() -> io::Result<Option<DataDirLock>>,
) -> io::Result<Option<DataDirLock>> {
    // Let concurrently scripted topology changes serialize. The lifetime server lock
    // has a separate policy and its callers refuse contention immediately.
    let started = Instant::now();
    loop {
        let lock = acquire()?;
        if lock.is_some() || started.elapsed() >= Duration::from_secs(5) {
            return Ok(lock);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn add_path_index(tail: &[OsString]) -> Result<Option<usize>, RootParseRefusal> {
    let mut tokens = tail.iter().enumerate();
    let mut positionals = 0;
    let mut path_index = None;
    while let Some((index, token)) = tokens.next() {
        match token.to_str() {
            Some("--editable") => {}
            Some("--history") => {
                let Some(raw) = tokens.next().map_or(Some(""), |(_, value)| value.to_str()) else {
                    // Let the shared parser diagnose the non-UTF-8 option value.
                    break;
                };
                // The first invalid option wins, even when a positional is missing.
                parse_history(raw)?;
            }
            // Clap accepts attached flag values and can treat unknown flags as a
            // hyphenated path. Refuse both before consulting any state.
            _ if token.as_encoded_bytes().starts_with(b"--") => {
                return Err(format!(
                    "root add: unknown flag '{}'",
                    compat::decode_to_string(token.as_encoded_bytes())
                )
                .into());
            }
            _ => {
                positionals += 1;
                if positionals == 2 {
                    // Only the path keeps its raw bytes for the managed file's diagnostic.
                    path_index = Some(index);
                }
            }
        }
    }
    Ok(path_index)
}

fn parse_history(raw: &str) -> Result<HistoryMode, String> {
    // Only these modes can be constructed through the command.
    match compat::lowercase(raw).as_str() {
        "off" => Ok(HistoryMode::Off),
        "native" => Ok(HistoryMode::Native),
        _ => Err(format!(
            "root add: --history accepts off|native (got '{raw}')"
        )),
    }
}

fn root_name(verb: &str, raw: &str) -> Result<RootName, String> {
    RootName::of(raw).ok_or_else(|| {
        if verb == "add" && PageId::of(raw).is_some() {
            format!("root add: '{raw}' may not look like a page id")
        } else {
            format!(
                "root {verb}: '{raw}' is not a valid root name (a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)*, 2-32 chars)"
            )
        }
    })
}

#[derive(Debug)]
enum RootParseRefusal {
    Clap(clap::Error),
    Message(String),
    BlankPath,
}

impl From<String> for RootParseRefusal {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

#[derive(Debug, Parser)]
#[command(
    bin_name = "plainbase root",
    about = "Manage and inspect content roots."
)]
struct RootTail {
    #[command(subcommand)]
    leaf: RootLeaf,
}

#[derive(Debug, Subcommand)]
enum RootLeaf {
    #[command(about = "Register a local content directory as an extra root.")]
    Add {
        #[arg(allow_hyphen_values = true)]
        name: String,
        #[arg(allow_hyphen_values = true)]
        path: OsString,
        /// Allow editing in this root.
        #[arg(long, overrides_with = "editable")]
        editable: bool,
        /// Set history mode to OFF or NATIVE.
        #[arg(long, value_parser = parse_history)]
        history: Vec<HistoryMode>,
    },
    #[command(about = "Remove a managed extra root from the registry.")]
    Remove { name: String },
    #[command(about = "List configured roots and their status.")]
    List,
}

/// A parsed topology command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootArgs {
    Mutating(RootMutation),
    List,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootMutation {
    Add(RootAdd),
    Remove { name: RootName },
}

impl RootMutation {
    pub fn name(&self) -> &RootName {
        match self {
            Self::Add(request) => &request.name,
            Self::Remove { name } => name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootAdd {
    pub name: RootName,
    pub path: PathBuf,
    pub editable: bool,
    pub history: HistoryMode,
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;
    use crate::cli::{CommandStream, StreamCommandOutput, WriteIntent};

    #[derive(Debug, Deserialize)]
    struct AcceptanceCase {
        argv: Vec<String>,
        #[serde(flatten)]
        expected: Acceptance,
    }

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Acceptance {
        Refused { exit: i32 },
        Parsed { add: ExpectedAdd },
    }

    #[derive(Debug, Deserialize)]
    struct ExpectedAdd {
        name: String,
        path: PathBuf,
        editable: bool,
        history: String,
    }

    fn output() -> StreamCommandOutput {
        StreamCommandOutput::new(
            CommandStream::new(io::sink()),
            CommandStream::new(io::sink()),
            |_: &WriteIntent| Ok(()),
        )
    }

    #[test]
    fn root_argv_acceptance_matches_fixture() {
        let cases: Vec<AcceptanceCase> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_command/arguments.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 17);
        let output = output();
        let mut mismatches = Vec::new();
        for AcceptanceCase { argv, expected } in cases {
            let argv: Vec<_> = argv.into_iter().map(OsString::from).collect();
            match expected {
                Acceptance::Refused { exit } => {
                    let status = RootCommand::run_with(&argv, &output, || {
                        panic!("malformed argv reached invocation capture: {argv:?}");
                    });
                    if status != exit {
                        mismatches.push((argv, status, exit));
                    }
                }
                Acceptance::Parsed { add } => {
                    let parsed = RootCommand::parse(&argv)
                        .unwrap_or_else(|error| panic!("{argv:?}: {error:?}"));
                    let RootArgs::Mutating(RootMutation::Add(actual)) = parsed else {
                        panic!("{argv:?}: expected an add request, got {parsed:?}");
                    };
                    assert_eq!(actual.name.value(), add.name, "{argv:?}");
                    assert_eq!(actual.path, add.path, "{argv:?}");
                    assert_eq!(actual.editable, add.editable, "{argv:?}");
                    assert_eq!(actual.history.name(), add.history, "{argv:?}");
                }
            }
        }
        assert!(mismatches.is_empty(), "{mismatches:?}");
    }
}
